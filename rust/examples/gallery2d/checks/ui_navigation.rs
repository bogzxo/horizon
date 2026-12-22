//! Port of `Horizon.Testing/Checks/UINavigationCheck.cs` (`check-ui-navigation`).
//!
//! A menu for a gamepad (a column of buttons, a selector, a slider, a toggle, a list box), a grid, text boxes to
//! tab between, a list that scrolls to whatever is selected in it, and a dialog, walked with the keyboard: the
//! script presses real keys and the UI's focus navigator moves where the controls are. The pointer and the
//! navigator are checked to get along, and a hover brings a tooltip up.
//!
use horizon::prelude::*;
use horizon_ui::compositor::{ModuleId, UiCompositor};
use horizon_ui::dialogs::{Dialog, DialogOutcome};
use horizon_ui::lists::{StringListBox, list_box_strings};
use horizon_ui::prelude::*;

use crate::GalleryScene;
use crate::harness::{Script, at, near};
use crate::ui_check::{CheckState, UiCheckScene};

const ROWS: usize = 12;
const STAGES: [&str; 8] = [
    "Dojo", "Harbour", "Rooftop", "Subway", "Temple", "Junkyard", "Arcade", "Bridge",
];
const PLAY_TOOLTIP: &str = "Starts the fight. Hover here long enough and this comes up.";

pub struct NavigationCheck {
    compositor: UiCompositor,
    module: ModuleId,
    wrapped: WidgetId,
    plain: WidgetId,
    wrapped_bounds: Option<Rect>,
    play: WidgetId,
    difficulty: WidgetId,
    volume: WidgetId,
    music: WidgetId,
    quit: WidgetId,
    divider: WidgetId,
    spacer: WidgetId,
    grid: Vec<WidgetId>,
    name: WidgetId,
    clan: WidgetId,
    scroll: WidgetId,
    rows: Vec<WidgetId>,
    stages: WidgetId,
    picked: WidgetId,
    status: WidgetId,
    raised: WidgetId,
    under: WidgetId,
    dialog: Option<WidgetId>,
    play_presses: u32,
    grid_presses: u32,
    asked: u32,
    stage_picks: u32,
    raised_presses: u32,
    under_presses: u32,
    answer: String,
}

fn fixed(w: f32, h: f32) -> Style {
    Style {
        size: Vec2::new(w, h),
        min: Vec2::new(w, h),
        max: Vec2::new(w, if h > 0.0 { h } else { f32::INFINITY }),
        ..Style::default()
    }
}

fn card(spacing: f32) -> Style {
    Style {
        anchor: Origin::Top,
        padding: Insets::all(20.0),
        layout: Layout::Stack {
            direction: Direction::Vertical,
            spacing,
            stretch: false,
        },
        ..Style::default()
    }
}

impl NavigationCheck {
    fn new() -> Self {
        let mut compositor = UiCompositor::new();
        compositor.design_size = Some(Vec2::new(1600.0, 900.0));
        let module = compositor.create_named("navigation");
        let mut ui = Ui::new();
        let panel_color = Color::rgba(0.1, 0.12, 0.17, 0.92);

        let row = ui.add(Group);
        ui.set_style(
            row,
            Style {
                anchor: Origin::Top,
                pivot: Some(Origin::Top),
                position: Vec2::new(0.0, 60.0),
                layout: Layout::Stack {
                    direction: Direction::Horizontal,
                    spacing: 24.0,
                    stretch: false,
                },
                ..Style::default()
            },
        );

        // A column of buttons, a selector, a slider and a toggle. The usual menu
        let menu = ui.add_child(row, Panel::new().with_color(panel_color));
        ui.set_style(menu, card(12.0));
        let mut heading = Label::new("A menu for a gamepad");
        heading.size = 18.0;
        ui.add_child(menu, heading);
        let play = ui.add_child(menu, Button::new("Play"));
        ui.set_style(play, fixed(320.0, 36.0));
        let difficulty = ui.add_child(menu, Selector::new(["Easy", "Normal", "Hard"]));
        ui.set_style(difficulty, fixed(320.0, 44.0));
        let mut volume_widget = Slider::new(0.0, 100.0, 50.0);
        volume_widget.step = 10.0;
        let volume = ui.add_child(menu, volume_widget);
        ui.set_style(volume, fixed(320.0, 28.0));
        let mut music_widget = Toggle::new("Music");
        music_widget.on = true;
        let music = ui.add_child(menu, music_widget);
        ui.set_style(music, fixed(320.0, 36.0));
        let quit = ui.add_child(menu, Button::new("Quit..."));
        ui.set_style(quit, fixed(320.0, 36.0));
        let divider = ui.add_child(menu, Divider::new());
        ui.set_style(divider, fixed(320.0, 2.0));
        let spacer = ui.add_child(menu, Spacer::new(1.0, 20.0));
        let mut stage_title = Label::new("Stage");
        stage_title.size = 14.0;
        ui.add_child(menu, stage_title);
        let stages = ui.add_child(menu, list_box_strings(STAGES));
        ui.set_style(stages, fixed(320.0, 4.0 * 28.0));
        let mut picked_label = Label::new("nothing picked");
        picked_label.size = 12.0;
        let picked = ui.add_child(menu, picked_label);

        // A grid, to show moving goes by where things are rather than down a list
        let right = ui.add_child(row, Group);
        ui.set_style(
            right,
            Style {
                anchor: Origin::Top,
                layout: Layout::Stack {
                    direction: Direction::Vertical,
                    spacing: 12.0,
                    stretch: false,
                },
                ..Style::default()
            },
        );
        let grid_panel = ui.add_child(right, Panel::new().with_color(panel_color));
        ui.set_style(grid_panel, card(10.0));
        let mut grid_title = Label::new("A grid");
        grid_title.size = 18.0;
        ui.add_child(grid_panel, grid_title);
        let grid_box = ui.add_child(grid_panel, Group);
        ui.set_style(
            grid_box,
            Style {
                layout: Layout::Grid {
                    columns: 3,
                    spacing: 8.0,
                },
                ..Style::default()
            },
        );
        let grid: Vec<WidgetId> = (0..6)
            .map(|i| {
                let cell = ui.add_child(grid_box, Button::new(format!("{}", i + 1)));
                ui.set_style(cell, fixed(96.0, 44.0));
                cell
            })
            .collect();

        // Text boxes to tab between, and a list that scrolls to whatever is selected in it
        let fields = ui.add_child(right, Panel::new().with_color(panel_color));
        ui.set_style(fields, card(10.0));
        let mut fields_title = Label::new("Tab between these");
        fields_title.size = 18.0;
        ui.add_child(fields, fields_title);
        let name = ui.add_child(fields, TextBox::new("Dave"));
        ui.set_style(name, fixed(320.0, 40.0));
        let mut clan_box = TextBox::new("");
        clan_box.placeholder = "clan".to_owned();
        let clan = ui.add_child(fields, clan_box);
        ui.set_style(clan, fixed(320.0, 40.0));
        let mut scroll_panel = ScrollPanel::new().with_padding(Insets::all(4.0));
        scroll_panel.backdrop = Panel::new().with_color(Color::rgba(0.03, 0.03, 0.05, 1.0));
        scroll_panel.set_content_height(ROWS as f32 * 34.0 + 8.0);
        let scroll = ui.add_child(fields, scroll_panel);
        ui.set_style(
            scroll,
            Style {
                size: Vec2::new(320.0, 120.0),
                min: Vec2::new(320.0, 120.0),
                max: Vec2::new(320.0, 120.0),
                layout: Layout::Stack {
                    direction: Direction::Vertical,
                    spacing: 4.0,
                    stretch: false,
                },
                ..Style::default()
            },
        );
        let rows: Vec<WidgetId> = (0..ROWS)
            .map(|i| {
                let r = ui.add_child(scroll, Button::new(format!("row {}", i + 1)));
                ui.set_style(r, fixed(290.0, 30.0));
                r
            })
            .collect();

        let text = ui.add_child(row, Panel::new().with_color(panel_color));
        ui.set_style(text, card(10.));
        let about = concat!(
            "This label wraps. Give a label a width and tick wrap, and whatever doesn't fit on a line goes onto the next one, ",
            "broken between words, with the label growing downwards to make room. Nobody has to break lines by hand any more."
        );
        let [wrapped, plain] = [true, false].map(|wrap| {
            ui.add_child(
                text,
                Label::new(if wrap {
                    "Wrapped"
                } else {
                    "Not wrapped, cut off at the panel"
                }),
            );
            let mut label = Label::new(about);
            label.wrap = wrap;
            let id = ui.add_child(text, label);
            ui.set_style(id, fixed(380., 0.));
            id
        });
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

        // Two buttons on top of each other. The first is added last, which would put it on top, but the other says z: 1
        let overlap = ui.add(Panel::new());
        ui.set_style(
            overlap,
            Style {
                anchor: Origin::BottomLeft,
                pivot: Some(Origin::BottomLeft),
                position: Vec2::new(40.0, -60.0),
                size: Vec2::new(260.0, 120.0),
                ..Style::default()
            },
        );
        let under = ui.add_child(overlap, Button::new("added last"));
        ui.set_style(
            under,
            Style {
                anchor: Origin::TopLeft,
                pivot: Some(Origin::TopLeft),
                position: Vec2::new(40.0, 40.0),
                ..fixed(200.0, 60.0)
            },
        );
        let raised = ui.add_child(overlap, Button::new("raised, z: 1"));
        ui.set_style(
            raised,
            Style {
                anchor: Origin::TopLeft,
                pivot: Some(Origin::TopLeft),
                ..fixed(200.0, 60.0)
            },
        );
        ui.set_z(raised, 1);

        if let Some(m) = compositor.module_mut(module) {
            m.ui = ui;
        }
        compositor.set_tooltip(module, play, PLAY_TOOLTIP);
        compositor.set_tooltip(module, difficulty, "Left and right step through these.");

        Self {
            compositor,
            module,
            wrapped,
            plain,
            wrapped_bounds: None,
            play,
            difficulty,
            volume,
            music,
            quit,
            divider,
            spacer,
            grid,
            name,
            clan,
            scroll,
            rows,
            stages,
            picked,
            status,
            raised,
            under,
            dialog: None,
            play_presses: 0,
            grid_presses: 0,
            asked: 0,
            stage_picks: 0,
            raised_presses: 0,
            under_presses: 0,
            answer: String::new(),
        }
    }

    fn ui(&self) -> &Ui {
        &self.compositor.module(self.module).expect("the module").ui
    }

    fn ui_mut(&mut self) -> Option<&mut Ui> {
        Some(&mut self.compositor.module_mut(self.module)?.ui)
    }

    fn point(&self, widget: WidgetId, x: f32, y: f32) -> Vec2 {
        let m = self.compositor.module(self.module);
        m.and_then(|m| Some(m.to_screen(at(m.ui.bounds(widget)?, x, y))))
            .unwrap_or(Vec2::new(-500.0, -500.0))
    }

    fn focused(&self) -> Option<WidgetId> {
        self.ui().focused()
    }

    fn stage_cursor(&self) -> Option<usize> {
        self.ui().get::<StringListBox>(self.stages)?.cursor()
    }

    /// The row the cursor is on, by its text. A list with no cursor has none.
    fn stage_value(&self) -> Option<String> {
        let list = self.ui().get::<StringListBox>(self.stages)?;
        list.items().get(list.cursor()?).cloned()
    }

    /// The first row shown, from how far the list is scrolled (C# `ListBox.Top`).
    fn stage_top(&self) -> Option<usize> {
        let list = self.ui().get::<StringListBox>(self.stages)?;
        Some((list.scroll_y() / list.row_height()).round() as usize)
    }

    /// How many rows the list shows at once.
    fn stage_shown(&self) -> Option<usize> {
        let list = self.ui().get::<StringListBox>(self.stages)?;
        Some((list.viewport_height() / list.row_height()).floor() as usize)
    }

    /// The middle of a row as the list draws it now, `row` counted from the first one shown, a half for the middle.
    fn stage_row_point(&self, row: f32) -> Vec2 {
        let (Some(list), Some(m)) = (
            self.ui().get::<StringListBox>(self.stages),
            self.compositor.module(self.module),
        ) else {
            return Vec2::new(-500.0, -500.0);
        };
        match m.ui.bounds(self.stages) {
            Some(b) => m.to_screen(Vec2::new(
                b.x + b.width * 0.5,
                b.y + row * list.row_height(),
            )),
            None => Vec2::new(-500.0, -500.0),
        }
    }

    fn describe(&self, id: WidgetId) -> String {
        let ui = self.ui();
        if let Some(button) = ui.get::<Button>(id) {
            format!("the {} button", button.label)
        } else if ui.get::<Selector>(id).is_some() {
            "the selector".to_owned()
        } else if ui.get::<Slider>(id).is_some() {
            "the slider".to_owned()
        } else if ui.get::<Toggle>(id).is_some() {
            "the toggle".to_owned()
        } else if ui.get::<TextBox>(id).is_some() {
            "a text box".to_owned()
        } else {
            "something".to_owned()
        }
    }

    fn open_dialog(&mut self) {
        self.asked += 1;
        let dialog = Dialog::confirm(
            "Quit?",
            "Leaving now loses the round. The dialog takes the keys and the pointer until it is answered, escape is the last button.",
            "Quit",
            "Stay",
        );
        if let Some(ui) = self.ui_mut() {
            let id = ui.add(dialog);
            ui.set_modal(id, true);
            ui.set_z(id, 80);
            self.dialog = Some(id);
        }
    }

    fn dialog_outcome(&self) -> Option<DialogOutcome> {
        self.ui().get::<Dialog>(self.dialog?)?.outcome().cloned()
    }

    fn dialog_open(&self) -> bool {
        self.dialog
            .and_then(|id| self.ui().get::<Dialog>(id))
            .is_some_and(Dialog::is_open)
    }
}

impl CheckState for NavigationCheck {
    fn compositor(&mut self) -> &mut UiCompositor {
        &mut self.compositor
    }

    fn after_update(&mut self, _dt: f32) {
        for (module, widget, action) in self.compositor.drain_actions() {
            if module != self.module {
                continue;
            }
            let pressed = matches!(action, Action::Pressed);
            if pressed && widget == self.play {
                self.play_presses += 1;
            } else if pressed && widget == self.quit {
                self.open_dialog();
            } else if pressed && widget == self.raised {
                self.raised_presses += 1;
            } else if pressed && widget == self.under {
                self.under_presses += 1;
            } else if pressed && self.grid.contains(&widget) {
                self.grid_presses += 1;
            } else if widget == self.stages {
                let stage = self
                    .ui()
                    .get::<StringListBox>(self.stages)
                    .and_then(|l| Some(l.items().get(l.cursor()?)?.clone()));
                match action {
                    Action::Selected(_) | Action::Changed => {
                        if let Some(stage) = stage {
                            let id = self.picked;
                            if let Some(ui) = self.ui_mut() {
                                if let Some(label) = ui.get_mut::<Label>(id) {
                                    label.set_text(format!("stage: {stage}"));
                                }
                            }
                        }
                    }
                    Action::Submitted(_) | Action::Pressed => self.stage_picks += 1,
                    _ => {}
                }
            } else if Some(widget) == self.dialog {
                if let Some(outcome) = self.dialog_outcome() {
                    self.answer = match outcome {
                        DialogOutcome::Choice { label, .. } => label.to_lowercase(),
                        DialogOutcome::Cancelled => "stay".to_owned(),
                    };
                    if !self.dialog_open() {
                        if let Some(id) = self.dialog.take() {
                            if let Some(ui) = self.ui_mut() {
                                ui.remove(id);
                            }
                        }
                    }
                }
            }
        }
        let text = self
            .focused()
            .map(|id| format!("on {}", self.describe(id)))
            .unwrap_or_else(|| "nothing selected".to_owned());
        let status = self.status;
        if let Some(ui) = self.ui_mut() {
            if let Some(label) = ui.get_mut::<Label>(status) {
                if label.text() != text {
                    label.set_text(text);
                }
            }
        }
    }
}

pub fn scene() -> impl GalleryScene {
    let state = NavigationCheck::new();
    let mut script = Script::<NavigationCheck>::new("UI navigation self-test");
    let away = |_: &NavigationCheck| Vec2::new(4.0, 896.0);

    script.hover(away, 0.3);

    /* Wrapping */
    script.run(|s| s.wrapped_bounds = s.ui().bounds(s.wrapped));
    script.wait();
    script.check("wrap: arranged bounds stay fixed across idle frames", |s| {
        s.wrapped_bounds
            .is_some_and(|r| r.width > 0. && r.height > 0. && Some(r) == s.ui().bounds(s.wrapped))
    });

    script.check(
        "wrap: narrow label grows vertically and keeps every line inside",
        |s| {
            let ui = s.ui();
            let (Some(label), Some(bounds)) = (ui.get::<Label>(s.wrapped), ui.bounds(s.wrapped))
            else {
                return false;
            };
            let (Some(plain), Some(other)) = (ui.get::<Label>(s.plain), ui.bounds(s.plain)) else {
                return false;
            };
            let layout = label.text_layout(&Font::ui(), bounds.width);
            crate::report::CheckLog::observe(format!(
                "wrap: {:?}, {} lines, plain {:?}",
                bounds,
                layout.lines.len(),
                other
            ));
            label.line_count(&Font::ui(), bounds.width) == layout.lines.len()
                && layout.lines.len() > 3
                && plain.line_count(&Font::ui(), other.width) == 1
                && (bounds.width - 380.).abs() < 0.1
                && bounds.height > other.height * 3.
                && bounds.height + 0.1 >= layout.size.y
                && layout.lines.iter().all(|l| l.width <= bounds.width + 0.01)
        },
    );
    script.check("wrap: long words break without losing characters", |_| {
        let mut label = Label::new("supercalifragilisticexpialidocious");
        label.wrap = true;
        let layout = label.text_layout(&Font::ui(), 60.);
        layout.lines.len() > 1
            && layout.lines.iter().all(|line| line.width <= 60.01)
            && layout
                .lines
                .iter()
                .map(|line| "supercalifragilisticexpialidocious".get(line.range.clone()))
                .collect::<Option<String>>()
                .as_deref()
                == Some("supercalifragilisticexpialidocious")
    });
    /* Walking the menu, with the keys */

    // Something is selected from the start, which is what lets the keys take over without a click first
    script.run(|s| {
        if let Some(ui) = s.ui_mut() {
            ui.focus_first();
        }
    });
    script.wait();
    script.check("nav: the first control is selected from the start", |s| {
        s.ui().navigation_selection() == Some(s.play)
    });
    script.press(Key::Down);
    script.check("nav: down goes to the selector under the button", |s| {
        s.ui().navigation_selection() == Some(s.difficulty)
    });
    script.press(Key::Right);
    script.check(
        "nav: right steps the selector rather than leaving it",
        |s| {
            s.ui()
                .get::<Selector>(s.difficulty)
                .is_some_and(|sel| sel.value() == "Normal")
                && s.ui().navigation_selection() == Some(s.difficulty)
        },
    );
    script.press(Key::Down);
    script.press(Key::Right);
    script.press(Key::Right);
    script.check("nav: the slider slides by its step", |s| {
        s.ui().navigation_selection() == Some(s.volume)
            && s.ui()
                .get::<Slider>(s.volume)
                .is_some_and(|sl| near(sl.value, 70.0, 0.5))
    });
    script.press(Key::Down);
    script.press(Key::Enter);
    script.check("nav: confirming flips a toggle", |s| {
        s.ui().navigation_selection() == Some(s.music)
            && s.ui().get::<Toggle>(s.music).is_some_and(|t| !t.on)
    });
    script.press(Key::Up);
    script.press(Key::Up);
    script.press(Key::Up);
    script.press(Key::Enter);
    script.check("nav: and presses a button", |s| {
        s.ui().navigation_selection() == Some(s.play) && s.play_presses == 1
    });
    script.press(Key::Up);
    script.check("nav: up from the top comes round to the bottom", |s| {
        s.ui().navigation_selection() == Some(s.stages)
    });

    /* A grid, where moving goes by where things are */

    script.run(|s| {
        let cell = s.grid[0];
        if let Some(ui) = s.ui_mut() {
            ui.set_focus(Some(cell));
        }
    });
    script.press(Key::Right);
    script.check("nav: right in a grid goes to the next cell", |s| {
        s.ui().navigation_selection() == Some(s.grid[1])
    });
    script.press(Key::Down);
    script.check(
        "nav: down in a grid goes to the cell under it, not the next one along",
        |s| s.ui().navigation_selection() == Some(s.grid[4]),
    );
    script.press(Key::Left);
    script.check("nav: and left goes back along the row", |s| {
        s.ui().navigation_selection() == Some(s.grid[3])
    });
    script.press(Key::Enter);
    script.check("nav: a cell is pressed like any button", |s| {
        s.grid_presses == 1
    });

    /* A list that scrolls to whatever is selected in it */

    script.run(|s| {
        let last = s.rows[ROWS - 1];
        if let Some(ui) = s.ui_mut() {
            ui.set_focus(Some(last));
        }
    });
    script.hover(away, 0.3);
    script.check(
        "nav: selecting a row out of sight scrolls it into view",
        |s| {
            let Some(panel) = s.ui().get::<ScrollPanel>(s.scroll) else {
                return false;
            };
            let (Some(row), Some(area)) =
                (s.ui().bounds(s.rows[ROWS - 1]), s.ui().bounds(s.scroll))
            else {
                return false;
            };
            panel.offset() > 100.0 && row.y >= area.inset(panel.padding).y - 1.0
        },
    );
    script.run(|s| {
        let first = s.rows[0];
        if let Some(ui) = s.ui_mut() {
            ui.set_focus(Some(first));
        }
    });
    script.hover(away, 0.3);
    script.check("nav: and back up for the first one", |s| {
        s.ui()
            .get::<ScrollPanel>(s.scroll)
            .is_some_and(|p| near(p.offset(), 0.0, 0.5))
    });
    script.click(|s| s.point(s.grid[5], 0.5, 0.5));
    script.check(
        "nav: the pointer and the keys get along, a click presses a cell",
        |s| s.grid_presses == 2,
    );
    script.check(
        "nav: clicking a cell transfers focus but preserves navigation selection",
        |s| s.ui().navigation_selection() == Some(s.rows[0]) && s.ui().focused() == Some(s.grid[5]),
    );
    /* Text boxes */

    script.run(|s| {
        let name = s.name;
        if let Some(ui) = s.ui_mut() {
            ui.set_keyboard_focus(None);
            ui.set_navigation_selection(Some(name));
        }
    });
    script.press(Key::Enter);
    script.check("nav: confirming the selected text box starts typing", |s| {
        s.focused() == Some(s.name)
    });
    script.press(Key::Tab);
    script.check("tab: the focus moves to the next text box", |s| {
        // Every button, list and toggle is a tab stop too, so the next stop is not the clan box unless it is next in order
        let order = s.ui().focusable_order();
        let (Some(name), Some(clan)) = (
            order.iter().position(|id| *id == s.name),
            order.iter().position(|id| *id == s.clan),
        ) else {
            return false;
        };
        let next = order[(name + 1) % order.len()];
        s.focused() == Some(next) && clan < order.len()
    });
    script.run(|s| {
        let clan = s.clan;
        if let Some(ui) = s.ui_mut() {
            ui.set_focus(Some(clan));
        }
    });
    script.press_until(Key::Tab, |s| s.focused() == Some(s.name), 64);
    script.check("tab: and round to the first", |s| {
        s.focused() == Some(s.name) && s.ui().focusable_order().len() > 2
    });
    script.run(|s| {
        let clan = s.clan;
        if let Some(ui) = s.ui_mut() {
            ui.set_focus(Some(clan));
        }
    });
    script.paste("Dead Revolvers\nsecond line is dropped");
    script.check(
        "paste: a text box takes the first line of what is pasted",
        |s| {
            s.ui()
                .get::<TextBox>(s.clan)
                .is_some_and(|t| t.text() == "Dead Revolvers")
        },
    );
    script.run(|s| {
        if let Some(ui) = s.ui_mut() {
            ui.set_focus(None);
        }
    });

    /* A list box, a divider and a spacer */

    script.check("list: the first item is chosen from the start", |s| {
        s.stage_cursor() == Some(0) && s.stage_value().as_deref() == Some("Dojo")
    });
    script.check(
        "divider and spacer: the divider spans the column and the spacer is 20 high",
        |s| {
            let ui = s.ui();
            match (ui.bounds(s.divider), ui.bounds(s.play), ui.bounds(s.spacer)) {
                (Some(d), Some(p), Some(sp)) => {
                    near(d.width, p.width, 1.0) && near(sp.height, 20.0, 0.5)
                }
                _ => false,
            }
        },
    );
    script.check(
        "divider and spacer: the list sits below the divider by at least the spacer",
        |s| {
            let ui = s.ui();
            match (
                ui.bounds(s.divider),
                ui.bounds(s.spacer),
                ui.bounds(s.stages),
            ) {
                (Some(d), Some(sp), Some(l)) => {
                    sp.y >= d.y + d.height - 0.5 && l.y - (d.y + d.height) >= sp.height
                }
                _ => false,
            }
        },
    );
    script.run(|s| {
        let stages = s.stages;
        if let Some(ui) = s.ui_mut() {
            ui.set_focus(Some(stages));
        }
    });
    script.press(Key::Down);
    script.press(Key::Down);
    script.check(
        "list: down walks the rows rather than leaving the list",
        |s| {
            s.focused() == Some(s.stages)
                && s.stage_cursor() == Some(2)
                && s.stage_value().as_deref() == Some("Rooftop")
        },
    );
    for _ in 0..4 {
        script.press(Key::Down);
    }
    script.settle(0.5);
    script.check("list: and scrolls so the chosen row stays in sight", |s| {
        crate::report::CheckLog::observe(format!(
            "list reveal: cursor {:?}, first row {:?}, visible {:?}, scroll {:?}",
            s.stage_cursor(),
            s.stage_top(),
            s.stage_shown(),
            s.ui().get::<StringListBox>(s.stages).map(|l| l.scroll_y())
        ));
        s.stage_cursor() == Some(6) && s.stage_top() == Some(3) && s.stage_shown() == Some(4)
    });
    script.press(Key::Down);
    script.press(Key::Down);
    script.check("list: past the last row the press leaves the list", |s| {
        s.stage_cursor() == Some(7) && s.focused() != Some(s.stages)
    });
    script.run(|s| {
        let stages = s.stages;
        if let Some(ui) = s.ui_mut() {
            ui.set_focus(Some(stages));
        }
    });
    script.press(Key::Enter);
    script.check("list: confirming picks the chosen row", |s| {
        s.stage_picks == 1
            && s.ui()
                .get::<Label>(s.picked)
                .is_some_and(|l| l.text() == "stage: Bridge")
    });
    script.press(Key::Home);
    script.settle(0.5);
    script.check("list: home goes back to the first row at the top", |s| {
        s.stage_cursor() == Some(0) && s.stage_top() == Some(0)
    });
    script.hover(|s| s.stage_row_point(2.0), 0.1);
    script.scroll(-1.0);
    script.settle(0.5);
    // A notch of the wheel goes three rows in C# (`ListBox.WHEEL_ROWS`), not the one it used to
    script.check("list: the wheel scrolls it by three rows a notch", |s| {
        crate::report::CheckLog::observe(format!(
            "wheel: cursor {:?}, first row {:?}, visible rows {:?}, scroll and row height {:?}",
            s.stage_cursor(),
            s.stage_top(),
            s.stage_shown(),
            s.ui()
                .get::<StringListBox>(s.stages)
                .map(|l| (l.scroll_y(), l.row_height()))
        ));
        s.stage_top() == Some(3)
    });
    // Whatever the wheel left, the second row shown is a row and a half down from the top of the list
    script.click(|s| s.stage_row_point(1.5));
    script.check("list: a click on a row chooses it", |s| {
        let shown_second = s.stage_top().map(|t| t + 1);
        shown_second.is_some()
            && s.stage_cursor() == shown_second
            && s.stage_value().as_deref() == shown_second.and_then(|i| STAGES.get(i).copied())
    });

    /* Tooltips */

    script.hover(|s| s.point(s.play, 0.5, 0.5), 1.0);
    script.check("tooltip: resting on a button brings its tooltip up", |s| {
        s.compositor.tooltip_shown() == Some((s.module, s.play))
            && s.compositor.tooltip_text() == Some(PLAY_TOOLTIP)
    });
    script.hover(|s| s.point(s.music, 0.5, 0.5), 0.1);
    script.check("tooltip: and moving off takes it down", |s| {
        s.compositor.tooltip_shown().is_none()
    });

    /* The dialog */

    script.run(|s| {
        let quit = s.quit;
        if let Some(ui) = s.ui_mut() {
            ui.set_focus(Some(quit));
        }
    });
    script.press(Key::Enter);
    script.wait();
    script.check("dialog: comes up over the module", |s| {
        s.dialog_open() && s.asked == 1
    });
    script.check("dialog: takes the keys with it", |s| {
        s.dialog.is_some_and(|d| s.ui().is_modal(d))
    });
    script.press(Key::Up);
    script.click(|s| s.point(s.play, 0.5, 0.5));
    script.check("dialog: nothing behind it can be clicked", |s| {
        s.play_presses == 1 && s.dialog_open()
    });
    script.press(Key::Escape);
    script.wait();
    script.check("dialog: escape picks the last answer and closes it", |s| {
        !s.dialog_open() && s.dialog.is_none() && s.answer == "stay"
    });
    script.check("dialog: focus goes back to the button that asked", |s| {
        s.focused() == Some(s.quit)
    });
    script.run(|s| {
        let quit = s.quit;
        if let Some(ui) = s.ui_mut() {
            ui.set_focus(Some(quit));
        }
    });
    script.press(Key::Enter);
    script.wait();
    script.press(Key::Enter);
    script.wait();
    script.check(
        "dialog: confirming on its first button picks that answer",
        |s| s.answer == "quit" && !s.dialog_open() && s.asked == 2,
    );
    script.click(|s| s.point(s.quit, 0.5, 0.5));
    script.wait();
    script.check("dialog reopened for the pointer", |s| {
        s.dialog_open() && s.asked == 3
    });
    script.click(|s| {
        let target = || {
            let m = s.compositor.module(s.module)?;
            let id = s.dialog?;
            let d = m.ui.get::<Dialog>(id)?;
            let container = d.effective_container(m.ui.bounds(id)?, m.ui.viewport());
            Some(m.to_screen(d.button_rects(&Font::ui(), container).get(1)?.center()))
        };
        target().unwrap_or(Vec2::splat(-500.))
    });
    script.wait();
    script.check(
        "dialog: clicking Stay closes and records the second answer",
        |s| s.asked == 3 && s.answer == "stay" && !s.dialog_open(),
    );

    /* Z offsets */

    script.click(|s| s.point(s.raised, 0.8, 0.2));
    script.check(
        "z: a raised component gets the pointer before the sibling drawn over it",
        |s| s.raised_presses == 1 && s.under_presses == 0,
    );
    script.click(|s| s.point(s.under, 0.8, 0.9));
    script.check(
        "z: and the sibling still gets it where they don't overlap",
        |s| s.under_presses == 1,
    );

    script.run(|s| {
        let play = s.play;
        if let Some(ui) = s.ui_mut() {
            ui.set_focus(Some(play));
        }
    });
    script.hover(away, 0.2);

    UiCheckScene::new(state, script)
}
