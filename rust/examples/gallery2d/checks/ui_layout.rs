//! Port of `Horizon.Testing/Checks/UILayoutCheck.cs` (`check-ui-layout`).
//!
//! A grid, something to scroll, a number box and a selector put together in code, and a UI out of the layout files
//! of `Assets/examples/checks/ui` (`menu.layout.hor`, whose list is filled from the template `item.layout.hor`, and `broken.layout.hor`,
//! wrong on purpose), with a scripted pointer playing the part of the person. The whole UI is scaled while it runs.
//!
//! The C# check asserts on exception messages for a part that is not there and a layout that fails. The Rust loader
//! reports with `Option` and `Result`, so the same observations are made on those.

use horizon::prelude::*;
use horizon_ui::compositor::{ModuleId, UiCompositor};
use horizon_ui::layout_script::UiLayout;
use horizon_ui::prelude::*;

use crate::GalleryScene;
use crate::harness::{Script, at, near};
use crate::ui_check::{CheckState, UiCheckScene};

const MENU: &str = include_str!("../../../../Horizon.Testing/Assets/examples/checks/ui/menu.layout.hor");
const ITEM: &str = include_str!("../../../../Horizon.Testing/Assets/examples/checks/ui/item.layout.hor");
const BROKEN: &str =
    include_str!("../../../../Horizon.Testing/Assets/examples/checks/ui/broken.layout.hor");

const SCROLL_ROWS: usize = 12;
const CELLS: usize = 5;
const DESIGN: Vec2 = Vec2::new(1600.0, 900.0);

pub struct LayoutCheck {
    compositor: UiCompositor,
    built: ModuleId,
    loaded: ModuleId,
    grid: WidgetId,
    cells: Vec<WidgetId>,
    scroll: WidgetId,
    rows: Vec<WidgetId>,
    number: WidgetId,
    selector: WidgetId,
    status: WidgetId,
    layout: Option<UiLayout>,
    load_error: Option<String>,
    items: Vec<UiLayout>,
    cell_presses: [u32; CELLS],
    row_presses: [u32; SCROLL_ROWS],
    number_changes: u32,
    go_presses: u32,
    item_pressed: Option<usize>,
    /// The module's widget count before a layout that is going to fail is loaded
    widgets_before: usize,
    failed_load: Option<Result<(), String>>,
    twice: Option<bool>,
}

fn fixed(w: f32, h: f32) -> Style {
    Style {
        size: Vec2::new(w, h),
        min: Vec2::new(w, h),
        max: Vec2::new(w, h),
        ..Style::default()
    }
}

/// How many widgets there are in a UI, whatever they are inside of.
fn widget_count(ui: &Ui) -> usize {
    fn below(ui: &Ui, id: WidgetId) -> usize {
        1 + ui
            .children(id)
            .map_or(0, |c| c.iter().map(|child| below(ui, *child)).sum())
    }
    ui.roots().iter().map(|root| below(ui, *root)).sum()
}

impl LayoutCheck {
    fn new() -> Self {
        let mut compositor = UiCompositor::new();
        // A screen the size of the design whatever the window is, so the scaling checked below starts from 1
        compositor.design_size = Some(DESIGN);

        /* 1. A grid, something to scroll, a number box and a selector, put together in code */

        let built = compositor.create_named("built");
        let mut ui = Ui::new();
        let panel = ui.add(Panel::new().with_color(Color::rgba(0.1, 0.12, 0.17, 0.92)));
        ui.set_style(
            panel,
            Style {
                anchor: Origin::Center,
                pivot: Some(Origin::Center),
                padding: Insets::all(20.0),
                layout: Layout::Stack {
                    direction: Direction::Vertical,
                    spacing: 12.0,
                    stretch: false,
                },
                ..Style::default()
            },
        );
        let mut title = Label::new("Grid, scrolling, numbers");
        title.size = 18.0;
        ui.add_child(panel, title);

        let grid = ui.add_child(panel, Group);
        ui.set_style(
            grid,
            Style {
                layout: Layout::Grid {
                    columns: 3,
                    spacing: 6.0,
                },
                ..Style::default()
            },
        );
        let mut cells = Vec::new();
        for i in 0..CELLS {
            let cell = ui.add_child(grid, Button::new(format!("{}", i + 1)));
            ui.set_style(cell, fixed(96.0, 40.0));
            cells.push(cell);
        }

        // More rows than fit, which is the point
        let mut scroll_panel = ScrollPanel::new().with_padding(Insets::all(4.0));
        scroll_panel.backdrop = Panel::new().with_color(Color::rgba(0.03, 0.03, 0.05, 1.0));
        scroll_panel.set_content_height(SCROLL_ROWS as f32 * 36.0 + 8.0);
        let scroll = ui.add_child(panel, scroll_panel);
        ui.set_style(
            scroll,
            Style {
                size: Vec2::new(300.0, 150.0),
                min: Vec2::new(300.0, 150.0),
                max: Vec2::new(300.0, 150.0),
                layout: Layout::Stack {
                    direction: Direction::Vertical,
                    spacing: 4.0,
                    stretch: false,
                },
                ..Style::default()
            },
        );
        let mut rows = Vec::new();
        for i in 0..SCROLL_ROWS {
            let row = ui.add_child(scroll, Button::new(format!("row {}", i + 1)));
            ui.set_style(row, fixed(270.0, 32.0));
            rows.push(row);
        }

        let number = ui.add_child(panel, NumericBox::new(10.0));
        ui.set_style(number, fixed(300.0, 38.0));
        let selector = ui.add_child(panel, Selector::new(["one", "two", "three"]));
        ui.set_style(selector, fixed(300.0, 38.0));

        let mut status_label = Label::new("");
        status_label.size = 14.0;
        let status = ui.add(status_label);
        ui.set_style(
            status,
            Style {
                anchor: Origin::Bottom,
                pivot: Some(Origin::Bottom),
                position: Vec2::new(0.0, -70.0),
                ..Style::default()
            },
        );
        if let Some(m) = compositor.module_mut(built) {
            m.ui = ui;
            m.position = Vec2::new(-380.0, 0.0);
        }

        /* 2. A UI out of layout files: one for the panel, one for the items its list is filled with */

        let loaded = compositor.create_named("loaded");
        let mut ui = Ui::new();
        let mut resolver = |name: &str| -> Result<String, String> {
            match name.trim_start_matches("./") {
                "item.layout.hor" => Ok(ITEM.to_owned()),
                other => Err(format!("no layout file called '{other}'")),
            }
        };
        let (layout, load_error) =
            match UiLayout::load_with_resolver(&mut ui, MENU, "menu.layout.hor", Some(&mut resolver)) {
                Ok(layout) => (Some(layout), None),
                Err(error) => {
                    println!("[check-ui-layout] menu.layout.hor did not load: {error}");
                    (None, Some(error))
                }
            };
        if let Some(m) = compositor.module_mut(loaded) {
            m.ui = ui;
            m.position = Vec2::new(380.0, 0.0);
        }

        let mut check = Self {
            compositor,
            built,
            loaded,
            grid,
            cells,
            scroll,
            rows,
            number,
            selector,
            status,
            layout,
            load_error,
            items: Vec::new(),
            cell_presses: [0; CELLS],
            row_presses: [0; SCROLL_ROWS],
            number_changes: 0,
            go_presses: 0,
            item_pressed: None,
            widgets_before: 0,
            failed_load: None,
            twice: None,
        };
        check.fill_list(3);
        check
    }

    /// What a program does with a container that has a template: make the items, then fill them in. Items that are
    /// already there are kept and filled in again, the ones that are not wanted any more go.
    fn fill_list(&mut self, count: usize) {
        let Some(layout) = &self.layout else {
            return;
        };
        let Some(container) = layout.get("list") else {
            return;
        };
        let Some(module) = self.compositor.module_mut(self.loaded) else {
            return;
        };
        let data: Vec<usize> = (0..count).collect();
        let mut resolver = |name: &str| -> Result<String, String> {
            match name.trim_start_matches("./") {
                "item.layout.hor" => Ok(ITEM.to_owned()),
                other => Err(format!("no layout file called '{other}'")),
            }
        };
        let result = layout.bind(
            &mut module.ui,
            container,
            &data,
            ITEM,
            Some(&mut resolver),
            &mut self.items,
            |ui, item, index, _| {
                if let Some(caption) = item.get("caption") {
                    if let Some(label) = ui.get_mut::<Label>(caption) {
                        label.set_text(format!("item {} of {count}", index + 1));
                    }
                }
            },
        );
        if let Err(error) = result {
            println!("[check-ui-layout] filling the list failed: {error}");
            self.load_error.get_or_insert(error);
        }
    }

    fn point(&self, module: ModuleId, widget: Option<WidgetId>, x: f32, y: f32) -> Vec2 {
        widget
            .and_then(|id| {
                let m = self.compositor.module(module)?;
                let bounds = m.ui.bounds(id)?;
                Some(m.to_screen(at(bounds, x, y)))
            })
            .unwrap_or(Vec2::new(-500.0, -500.0))
    }

    fn bounds(&self, module: ModuleId, id: WidgetId) -> Option<Rect> {
        self.compositor.module(module)?.ui.bounds(id)
    }

    fn scroll_panel(&self) -> Option<&ScrollPanel> {
        self.compositor
            .module(self.built)?
            .ui
            .get::<ScrollPanel>(self.scroll)
    }

    fn selector_value(&self) -> Option<String> {
        let s = self
            .compositor
            .module(self.built)?
            .ui
            .get::<Selector>(self.selector)?;
        Some(s.value().to_owned())
    }

    fn stepper(&self, up: bool) -> Vec2 {
        let target = || {
            let m = self.compositor.module(self.built)?;
            let n = m.ui.get::<NumericBox>(self.number)?;
            let (inc, dec) = n.stepper_bounds(m.ui.bounds(self.number)?);
            Some(m.to_screen(if up { inc.center() } else { dec.center() }))
        };
        target().unwrap_or(Vec2::splat(-500.))
    }
    fn number_value(&self) -> Option<f64> {
        Some(
            self.compositor
                .module(self.built)?
                .ui
                .get::<NumericBox>(self.number)?
                .value,
        )
    }

    fn item_widget(&self, index: usize, name: &str) -> Option<WidgetId> {
        self.items.get(index)?.get(name)
    }
}

impl CheckState for LayoutCheck {
    fn compositor(&mut self) -> &mut UiCompositor {
        &mut self.compositor
    }

    fn after_update(&mut self, _dt: f32) {
        for (module, widget, action) in self.compositor.drain_actions() {
            let pressed = matches!(action, Action::Pressed);
            if module == self.built {
                if pressed {
                    if let Some(i) = self.cells.iter().position(|c| *c == widget) {
                        self.cell_presses[i] += 1;
                    }
                    if let Some(i) = self.rows.iter().position(|r| *r == widget) {
                        self.row_presses[i] += 1;
                    }
                }
                if widget == self.number && matches!(action, Action::Changed) {
                    self.number_changes += 1;
                }
            } else if module == self.loaded && pressed {
                if Some(widget) == self.layout.as_ref().and_then(|l| l.get("go")) {
                    self.go_presses += 1;
                }
                if let Some(i) = self
                    .items
                    .iter()
                    .position(|item| item.get("row") == Some(widget))
                {
                    self.item_pressed = Some(i);
                }
            }
        }
        if let Some(root) = self.compositor.module(self.built) {
            let frame = root.frame();
            let text = format!(
                "UI scale {:.2}, laid out for {:.0} x {:.0}",
                self.compositor.ui_scale(),
                frame.width,
                frame.height
            );
            if let Some(m) = self.compositor.module_mut(self.built) {
                if let Some(label) = m.ui.get_mut::<Label>(self.status) {
                    if label.text() != text {
                        label.set_text(text);
                    }
                }
            }
        }
    }

    fn status(&self) -> String {
        self.load_error
            .as_deref()
            .map(|e| format!("a layout did not load: {e}"))
            .unwrap_or_default()
    }
}

pub fn scene() -> impl GalleryScene {
    let state = LayoutCheck::new();
    let mut script = Script::<LayoutCheck>::new("UI layout self-test");
    let away = |_: &LayoutCheck| Vec2::new(4.0, 896.0);
    let built = state.built;
    let loaded = state.loaded;

    // Something has to have been laid out before there is anything to check
    script.hover(away, 0.3);

    /* The grid */

    script.check("grid: cells follow each other to the right", |s| {
        match (s.bounds(s.built, s.cells[0]), s.bounds(s.built, s.cells[1])) {
            (Some(a), Some(b)) => near(b.x, a.right() + 6.0, 0.5) && near(b.y, a.y, 0.5),
            _ => false,
        }
    });
    script.check(
        "grid: the fourth cell starts a row of its own under the first",
        |s| match (s.bounds(s.built, s.cells[0]), s.bounds(s.built, s.cells[3])) {
            (Some(a), Some(d)) => near(d.x, a.x, 0.5) && near(d.y, a.bottom() + 6.0, 0.5),
            _ => false,
        },
    );
    script.check("grid: as big as three cells by two with the gaps", |s| {
        s.bounds(s.built, s.grid).is_some_and(|g| {
            near(g.width, 3.0 * 96.0 + 2.0 * 6.0, 0.5) && near(g.height, 2.0 * 40.0 + 6.0, 0.5)
        })
    });

    script.click(move |s| s.point(built, Some(s.cells[4]), 0.5, 0.5));
    script.check("grid: a cell is pressed where it is", |s| {
        s.cell_presses[4] == 1 && s.cell_presses[3] == 0
    });

    /* Scaling the whole UI */

    script.check(
        "scale: a window the size of the design is a scale of 1",
        |s| {
            let frame = s.compositor.module(s.built).map(|m| m.frame());
            near(s.compositor.ui_scale(), 1.0, 0.001)
                && frame
                    .is_some_and(|f| near(f.width, DESIGN.x, 0.5) && near(f.height, DESIGN.y, 0.5))
        },
    );

    script.run(|s| s.compositor.scale = 1.5);
    script.hover(away, 0.3);
    script.check("scale: bigger means less room to lay out in", |s| {
        let frame = s.compositor.module(s.built).map(|m| m.frame());
        near(s.compositor.ui_scale(), 1.5, 0.001)
            && frame.is_some_and(|f| near(f.width, DESIGN.x / 1.5, 1.0))
    });
    script.check("scale: the layout itself doesn't change", |s| {
        near(
            s.bounds(s.built, s.cells[0]).map_or(0.0, |b| b.width),
            96.0,
            0.5,
        ) && near(
            s.bounds(s.built, s.grid).map_or(0.0, |b| b.width),
            3.0 * 96.0 + 2.0 * 6.0,
            0.5,
        )
    });
    script.check("scale: a point of the layout and back", |s| {
        let Some(m) = s.compositor.module(s.built) else {
            return false;
        };
        let point = Vec2::new(123.0, -45.0);
        m.to_local(m.to_screen(point)).distance(point) < 0.01
            && m.to_screen(Vec2::ZERO)
                .distance(m.position * m.unit_scale())
                < 0.01
    });

    script.click(move |s| s.point(built, Some(s.cells[1]), 0.5, 0.5));
    script.check("scale: a UI drawn bigger is hit where it is drawn", |s| {
        s.cell_presses[1] == 1
    });

    script.run(|s| s.compositor.scale = 0.75);
    script.hover(away, 0.3);
    script.click(move |s| s.point(built, Some(s.cells[2]), 0.5, 0.5));
    script.check("scale: and one drawn smaller", |s| {
        s.cell_presses[2] == 1 && near(s.compositor.ui_scale(), 0.75, 0.001)
    });

    // A design half the size of the window: everything twice as big, and exactly the design's room
    script.run(|s| {
        s.compositor.scale = 1.0;
        s.compositor.design_size = Some(DESIGN / 2.0);
    });
    script.hover(away, 0.3);
    script.check(
        "scale: a design half the window's size is drawn twice as big",
        |s| {
            let frame = s.compositor.module(s.built).map(|m| m.frame());
            near(s.compositor.ui_scale(), 2.0, 0.001)
                && frame.is_some_and(|f| near(f.width, 800.0, 0.5) && near(f.height, 450.0, 0.5))
        },
    );
    script.run(|s| s.compositor.design_size = Some(DESIGN));
    script.hover(away, 0.3);

    /* Scrolling */

    script.check("scroll: there is more than fits", |s| {
        s.scroll_panel()
            .is_some_and(|p| p.max_offset() > 100.0 && p.offset() == 0.0)
    });

    script.click(move |s| s.point(built, Some(s.rows[0]), 0.5, 0.5));
    script.check("scroll: a row that is in view is pressed", |s| {
        s.row_presses[0] == 1
    });

    // The last row is laid out below the panel, where it is cut off: there is nothing there to press
    script.click(move |s| s.point(built, Some(s.rows[SCROLL_ROWS - 1]), 0.5, 0.5));
    script.check(
        "scroll: a row that is cut off isn't there for the pointer",
        |s| s.row_presses[SCROLL_ROWS - 1] == 0,
    );

    script.hover(move |s| s.point(built, Some(s.scroll), 0.4, 0.5), 0.2);
    script.scroll(-2.0);
    script.hover(move |s| s.point(built, Some(s.scroll), 0.4, 0.5), 0.3);
    script.check("scroll: the wheel moves what is under the pointer", |s| {
        s.scroll_panel()
            .is_some_and(|p| near(p.offset(), 2.0 * p.wheel_step, 0.5))
    });

    script.hover(away, 0.2);
    script.scroll(-2.0);
    script.hover(away, 0.3);
    script.check(
        "scroll: and nothing when the pointer is somewhere else",
        |s| {
            s.scroll_panel()
                .is_some_and(|p| near(p.offset(), 2.0 * p.wheel_step, 0.5))
        },
    );

    // Dragging the bar all the way down. It is along the right edge, inside of the padding
    let bar_at = move |from_top: f32| {
        move |s: &LayoutCheck| {
            let Some(m) = s.compositor.module(built) else {
                return Vec2::new(-500.0, -500.0);
            };
            let (Some(panel), Some(bounds)) = (s.scroll_panel(), s.bounds(built, s.scroll)) else {
                return Vec2::new(-500.0, -500.0);
            };
            let content = bounds.inset(panel.padding);
            m.to_screen(Vec2::new(
                content.right() - 3.0,
                content.y + content.height * from_top,
            ))
        }
    };
    script.drag(bar_at(0.3), bar_at(1.2), 0.0);
    script.check(
        "scroll: dragging the bar to the bottom shows the end",
        |s| {
            s.scroll_panel()
                .is_some_and(|p| near(p.offset(), p.max_offset(), 1.0))
        },
    );

    script.click(move |s| s.point(built, Some(s.rows[SCROLL_ROWS - 1]), 0.5, 0.5));
    script.check("scroll: the last row can be pressed now", |s| {
        s.row_presses[SCROLL_ROWS - 1] == 1
    });
    script.check(
        "scroll: and the first one is the one that is cut off",
        |s| match (s.bounds(s.built, s.rows[0]), s.bounds(s.built, s.scroll)) {
            (Some(row), Some(scroll)) => row.bottom() < scroll.y + 1.0,
            _ => false,
        },
    );

    /* The number box and the selector */

    script.drag(
        move |s| s.point(built, Some(s.number), 0.2, 0.5),
        move |s| s.point(built, Some(s.number), 0.9, 0.5),
        0.0,
    );
    script.check("number box: dragging across it changes the number", |s| {
        s.number_value().is_some_and(|v| v > 10.0) && s.number_changes > 0
    });
    script.check("number box shows the dragged value", |s| {
        s.compositor
            .module(s.built)
            .and_then(|m| m.ui.get::<NumericBox>(s.number))
            .is_some_and(|n| {
                n.text()
                    .parse::<f64>()
                    .is_ok_and(|v| (v - n.value).abs() < 0.01)
            })
    });

    let before = std::rc::Rc::new(std::cell::Cell::new(f64::NAN));
    let save = before.clone();
    script.run(move |s| save.set(s.number_value().unwrap_or(f64::NAN)));
    script.click(|s| s.stepper(true));
    let previous = before.clone();
    script.check("number box up arrow increments", move |s| {
        s.number_value().is_some_and(|v| v > previous.get())
    });
    script.click(|s| s.stepper(false));
    script.check("number box down arrow restores the value", move |s| {
        s.number_value()
            .is_some_and(|v| (v - before.get()).abs() < 0.001)
    });
    script.click(move |s| s.point(built, Some(s.selector), 0.9, 0.5));
    script.check("selector: the right half moves on", |s| {
        s.selector_value().as_deref() == Some("two")
    });
    script.click(move |s| s.point(built, Some(s.selector), 0.1, 0.5));
    script.click(move |s| s.point(built, Some(s.selector), 0.1, 0.5));
    script.check("selector: the left half goes back, around the end", |s| {
        s.selector_value().as_deref() == Some("three")
    });

    /* Layout files */

    script.check("layout: menu.layout.hor loads", |s| s.layout.is_some());
    script.check("layout: its parts are there by name", |s| {
        s.layout.as_ref().is_some_and(|l| {
            l.parts.len() == 4
                && l.get("list").is_some()
                && l.roots.len() == 1
                && Some(l.roots[0]) == l.get("box")
        })
    });
    script.check("layout: a container is filled from its template", |s| {
        let children = s
            .layout
            .as_ref()
            .and_then(|l| l.get("list"))
            .and_then(|list| {
                s.compositor
                    .module(s.loaded)?
                    .ui
                    .children(list)
                    .map(<[_]>::len)
            });
        children == Some(3) && s.items.len() == 3
    });
    script.check(
        "layout: every item has parts of its own under the same names",
        |s| {
            let caption = |i: usize| s.item_widget(i, "caption");
            let text = |i: usize| -> Option<String> {
                let id = caption(i)?;
                Some(
                    horizon_ui::layout_script::read::<Label>(
                        &s.compositor.module(s.loaded)?.ui,
                        id,
                    )?
                    .text()
                    .to_owned(),
                )
            };
            let list = s.layout.as_ref().and_then(|l| l.get("list"));
            let parent_of_row = s
                .item_widget(1, "row")
                .and_then(|row| s.compositor.module(s.loaded)?.ui.parent(row));
            caption(0).is_some()
                && caption(0) != caption(1)
                && text(2).as_deref() == Some("item 3 of 3")
                && parent_of_row.is_some()
                && parent_of_row == list
        },
    );
    script.check(
        "layout: the names of an item don't leak into the module",
        |s| {
            s.layout
                .as_ref()
                .is_some_and(|l| !l.parts.contains_key("row") && !l.parts.contains_key("caption"))
        },
    );

    script.click(move |s| s.point(loaded, s.item_widget(1, "row"), 0.5, 0.5));
    script.check(
        "layout: pressing an item reaches the handler it was given",
        |s| s.item_pressed == Some(1),
    );

    script.click(move |s| {
        s.point(
            loaded,
            s.layout.as_ref().and_then(|l| l.get("go")),
            0.5,
            0.5,
        )
    });
    script.check("layout: so does a part of the layout itself", |s| {
        s.go_presses == 1
    });

    script.run(|s| s.fill_list(1));
    script.hover(away, 0.3);
    script.check(
        "layout: filling a container again replaces what was in it",
        |s| {
            let list = s.layout.as_ref().and_then(|l| l.get("list"));
            let children = list.and_then(|id| {
                s.compositor
                    .module(s.loaded)?
                    .ui
                    .children(id)
                    .map(<[_]>::len)
            });
            let caption = s.item_widget(0, "caption").and_then(|id| {
                Some(
                    horizon_ui::layout_script::read::<Label>(
                        &s.compositor.module(s.loaded)?.ui,
                        id,
                    )?
                    .text()
                    .to_owned(),
                )
            });
            children == Some(1) && caption.as_deref() == Some("item 1 of 1")
        },
    );

    script.run(|s| s.load_twice());
    script.check(
        "layout: the same file loads twice without the two getting in each other's way",
        |s| s.twice == Some(true),
    );
    script.run(|s| s.try_broken());
    script.check(
        "layout: one that fails says why",
        |s| matches!(&s.failed_load, Some(Err(e)) if e.contains("no_such_property")),
    );
    script.check("layout: and leaves nothing behind", |s| {
        s.compositor
            .module(s.loaded)
            .is_some_and(|m| widget_count(&m.ui) == s.widgets_before)
    });
    script.check(
        "layout: asking for a part that isn't there gives nothing",
        |s| {
            s.layout
                .as_ref()
                .is_some_and(|l| l.get("nowhere").is_none())
        },
    );
    script.check(
        "layout: and so does asking for one as the wrong thing",
        |s| {
            let heading = s.layout.as_ref().and_then(|l| l.get("heading"));
            heading.is_some_and(|id| {
                s.compositor.module(s.loaded).is_some_and(|m| {
                    horizon_ui::layout_script::read::<Button>(&m.ui, id).is_none()
                        && horizon_ui::layout_script::read::<Label>(&m.ui, id).is_some()
                })
            })
        },
    );

    script.run(|s| s.fill_list(3));
    script.hover(away, 0.0);

    UiCheckScene::new(state, script)
}

impl LayoutCheck {
    /// Loads the file a second time into the same UI, notes whether the two are apart, and takes the second away.
    fn load_twice(&mut self) {
        let (Some(layout), Some(module)) = (
            self.layout.as_ref(),
            self.compositor.module_mut(self.loaded),
        ) else {
            return;
        };
        let mut resolver = |name: &str| -> Result<String, String> {
            match name.trim_start_matches("./") {
                "item.layout.hor" => Ok(ITEM.to_owned()),
                other => Err(format!("no layout file called '{other}'")),
            }
        };
        self.twice = Some(
            match UiLayout::load_with_resolver(
                &mut module.ui,
                MENU,
                "menu.layout.hor",
                Some(&mut resolver),
            ) {
                Ok(again) => {
                    let separate = again.get("go").is_some() && again.get("go") != layout.get("go");
                    for root in &again.roots {
                        module.ui.remove(*root);
                    }
                    separate
                }
                Err(_) => false,
            },
        );
    }

    /// Loads `broken.hor`, which is wrong on purpose, and notes how it went.
    fn try_broken(&mut self) {
        let Some(module) = self.compositor.module_mut(self.loaded) else {
            return;
        };
        self.widgets_before = widget_count(&module.ui);
        self.failed_load = Some(UiLayout::load(&mut module.ui, BROKEN, "broken.layout.hor").map(|_| ()));
    }
}
