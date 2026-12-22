//! Port of `Horizon.Testing/Checks/UIControlsCheck.cs` (`check-ui-controls`).
//!
//! A dropdown, a slider and a colour picker put together in code and driven by a scripted pointer: the dropdown
//! opens and closes, the slider keeps to its steps and its ends, the colour picker is picked at its square, hue and
//! alpha strips and tells whoever listens. The same controls are then made out of a layout script with the same
//! properties.
//!
//! The card records its start and stagger during real compositor updates.

use horizon::prelude::*;
use horizon_ui::compositor::{ModuleId, UiCompositor};
use horizon_ui::layout_script::UiLayout;
use horizon_ui::lists::{StringDropdown, dropdown_strings};
use horizon_ui::prelude::*;

use crate::GalleryScene;
use crate::harness::{Script, at, near};
use crate::ui_check::{CheckState, UiCheckScene};

const FRUITS: [&str; 12] = [
    "apple",
    "banana",
    "cherry",
    "damson",
    "elderberry",
    "fig",
    "grape",
    "honeydew",
    "kiwi",
    "lemon",
    "mango",
    "nectarine",
];

/// The same controls as the ones built in code, written the way a layout file writes them.
const SCRIPTED_LAYOUT: &str = r#"
#define layout
let pick = compositor.dropdown({ options: ["a", "b", "c"], value: "b", max_rows: 2, visible: false });
let level = compositor.slider({ min: 10, max: 20, step: 2, value: 15, visible: false });
let paint = compositor.color_picker({ color: vec(0.2, 0.4, 0.6, 0.8), show_alpha: false, visible: false });
"#;

const CARD_LAYOUT: &str = r#"
#define layout

let card = compositor.stack({
    color: vec(0.1, 0.12, 0.17, 0.92),
    padding: 20,
    spacing: 10,
    stagger: 0.3,
    intro: "pop",
    intro_time: 0.3
});
let heading = compositor.label({ parent: card, text: "Entrances out of a layout", text_scale: 0.3 });
let first = compositor.button({ parent: card, label: "one", size: vec(260, 0), intro: "slide", intro_time: 0.3, intro_offset: vec(-200, 0) });
let second = compositor.button({ parent: card, label: "two", size: vec(260, 0), intro: "slide", intro_time: 0.3, intro_offset: vec(-200, 0) });
let third = compositor.button({ parent: card, label: "three", size: vec(260, 0), intro: "fade", intro_time: 0.3 });
"#;
pub struct ControlsCheck {
    entrances: Option<UiLayout>,
    started_hidden: bool,
    staggered: bool,
    compositor: UiCompositor,
    controls: ModuleId,
    cards: ModuleId,
    dropdown: WidgetId,
    slider: WidgetId,
    slider_value: WidgetId,
    swatch: WidgetId,
    picker: WidgetId,
    dropdown_changes: u32,
    slider_changes: u32,
    picker_changes: u32,
    scripted: Option<Result<(), String>>,
}

impl ControlsCheck {
    fn new() -> Self {
        let mut compositor = UiCompositor::new();
        compositor.design_size = Some(Vec2::new(1600.0, 900.0));

        let controls = compositor.create_named("controls");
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
        let mut title = Label::new("Dropdown, slider, colours");
        title.size = 18.0;
        ui.add_child(panel, title);

        // More options than the list shows at once, and a list that opens over what is underneath it
        let mut drop = dropdown_strings(FRUITS);
        drop.set_max_rows(4);
        drop.set_selected(4);
        let dropdown = ui.add_child(panel, drop);
        ui.set_style(dropdown, fixed(300.0, 38.0));

        let mut slider_widget = Slider::new(0.0, 100.0, 20.0);
        slider_widget.min = 0.0;
        slider_widget.max = 100.0;
        slider_widget.step = 5.0;
        slider_widget.value = 20.0;
        let slider = ui.add_child(panel, slider_widget);
        ui.set_style(slider, fixed(300.0, 28.0));

        let mut value_label = Label::new("");
        value_label.size = 13.0;
        let slider_value = ui.add_child(panel, value_label);

        let swatch = ui.add_child(panel, Panel::new().with_color(Color::WHITE));
        ui.set_style(swatch, fixed(300.0, 26.0));
        let picker = ui.add_child(panel, ColorPicker::new(Color::WHITE).with_alpha(true));
        ui.set_style(picker, fixed(300.0, 150.0));
        if let Some(m) = compositor.module_mut(controls) {
            m.ui = ui;
            m.position = Vec2::new(-380.0, 60.0);
        }

        let cards = compositor.create_named("cards");
        if let Some(m) = compositor.module_mut(cards) {
            m.position = Vec2::new(380.0, 0.0);
        }

        let entrances = compositor.module_mut(cards).and_then(|m| {
            UiLayout::load(&mut m.ui, CARD_LAYOUT, "entrances.hor")
                .map_err(|error| eprintln!("entrances.hor: {error}"))
                .ok()
        });
        let mut state = Self {
            entrances,
            started_hidden: false,
            staggered: false,
            compositor,
            controls,
            cards,
            dropdown,
            slider,
            slider_value,
            swatch,
            picker,
            dropdown_changes: 0,
            slider_changes: 0,
            picker_changes: 0,
            scripted: None,
        };
        state.started_hidden = state.visual("first").is_some_and(|v| v.offset.x < -100.)
            && state.visual("third").is_some_and(|v| v.opacity == 0.)
            && state.visual("card").is_some_and(|v| v.zoom == Vec2::ZERO);
        state
    }
    fn visual(&self, part: &str) -> Option<&horizon_ui::visual::Visual> {
        self.ui(self.cards)?
            .visual(self.entrances.as_ref()?.get(part)?)
    }

    fn ui(&self, module: ModuleId) -> Option<&Ui> {
        Some(&self.compositor.module(module)?.ui)
    }

    fn point(&self, widget: WidgetId, x: f32, y: f32) -> Vec2 {
        let m = self.compositor.module(self.controls);
        m.and_then(|m| Some(m.to_screen(at(m.ui.bounds(widget)?, x, y))))
            .unwrap_or(Vec2::new(-500.0, -500.0))
    }

    /// A point of the colour picker's square, hue strip or alpha strip, by fractions of it.
    fn in_picker(&self, area: PickerArea, x: f32, y: f32) -> Vec2 {
        let m = self.compositor.module(self.controls);
        m.and_then(|m| {
            let bounds = m.ui.bounds(self.picker)?;
            let picker = m.ui.get::<ColorPicker>(self.picker)?;
            let rect = match area {
                PickerArea::Shade => picker.shade_bounds(bounds),
                PickerArea::Hue => picker.hue_bounds(bounds),
                PickerArea::Alpha => picker.alpha_bounds(bounds)?,
            };
            Some(m.to_screen(at(rect, x, y)))
        })
        .unwrap_or(Vec2::new(-500.0, -500.0))
    }

    fn slider(&self) -> Option<&Slider> {
        self.ui(self.controls)?.get::<Slider>(self.slider)
    }

    fn popup_row(&self, index: usize) -> Vec2 {
        let target = || {
            let m = self.compositor.module(self.controls)?;
            let bounds = m.ui.bounds(self.dropdown)?;
            let row = self
                .dropdown()?
                .row_bounds(bounds, m.ui.viewport(), index)?;
            Some(m.to_screen(row.center()))
        };
        target().unwrap_or(Vec2::splat(-500.))
    }
    fn dropdown(&self) -> Option<&StringDropdown> {
        self.ui(self.controls)?.get::<StringDropdown>(self.dropdown)
    }

    fn color(&self) -> Option<Color> {
        Some(
            self.ui(self.controls)?
                .get::<ColorPicker>(self.picker)?
                .color(),
        )
    }

    fn swatch_color(&self) -> Option<Color> {
        self.ui(self.controls)?.get::<Panel>(self.swatch)?.color
    }

    fn load_scripted(&mut self) {
        let Some(module) = self.compositor.module_mut(self.cards) else {
            return;
        };
        match UiLayout::load(&mut module.ui, SCRIPTED_LAYOUT, "scripted_controls.hor") {
            Ok(layout) => {
                self.scripted = Some(Ok(()));
                let ui = &module.ui;
                let pick = layout
                    .get("pick")
                    .and_then(|id| horizon_ui::layout_script::read::<StringDropdown>(ui, id))
                    .is_some_and(|d| {
                        d.selected_item().map(String::as_str) == Some("b")
                            && d.items().len() == 3
                            && d.max_rows() == 2
                    });
                let level = layout
                    .get("level")
                    .and_then(|id| horizon_ui::layout_script::read::<Slider>(ui, id))
                    .is_some_and(
                        // 15 isn't a step from 10 in twos, the nearest one is
                        |s| {
                            near(s.min, 10.0, 0.0)
                                && near(s.max, 20.0, 0.0)
                                && near(s.value, 16.0, 0.001)
                        },
                    );
                let paint = layout
                    .get("paint")
                    .and_then(|id| horizon_ui::layout_script::read::<ColorPicker>(ui, id))
                    .is_some_and(|p| {
                        let c = p.color();
                        !p.show_alpha
                            && near(c.r, 0.2, 0.001)
                            && near(c.g, 0.4, 0.001)
                            && near(c.b, 0.6, 0.001)
                            && near(c.a, 0.8, 0.001)
                    });
                if !(pick && level && paint) {
                    self.scripted = Some(Err(format!("pick {pick}, level {level}, paint {paint}")));
                }
            }
            Err(error) => self.scripted = Some(Err(error)),
        }
    }
}

#[derive(Clone, Copy)]
enum PickerArea {
    Shade,
    Hue,
    Alpha,
}

fn fixed(w: f32, h: f32) -> Style {
    Style {
        size: Vec2::new(w, h),
        min: Vec2::new(w, h),
        max: Vec2::new(w, h),
        ..Style::default()
    }
}

impl CheckState for ControlsCheck {
    fn compositor(&mut self) -> &mut UiCompositor {
        &mut self.compositor
    }

    fn after_update(&mut self, _dt: f32) {
        self.staggered |= self.visual("first").is_some_and(|v| v.opacity > 0.5)
            && self.visual("third").is_some_and(|v| v.opacity == 0.);
        for (module, widget, action) in self.compositor.drain_actions() {
            if module != self.controls {
                continue;
            }
            if widget == self.dropdown && matches!(action, Action::Selected(_)) {
                self.dropdown_changes += 1;
            } else if widget == self.slider && matches!(action, Action::Changed) {
                self.slider_changes += 1;
            } else if widget == self.picker && matches!(action, Action::Changed) {
                self.picker_changes += 1;
                let color = self.color();
                if let Some(m) = self.compositor.module_mut(self.controls) {
                    if let Some(panel) = m.ui.get_mut::<Panel>(self.swatch) {
                        panel.color = color;
                    }
                }
            }
        }
        let text = self.slider().map(|s| {
            format!(
                "{:.0} of {:.0} to {:.0}, in steps of {:.0}",
                s.value, s.min, s.max, s.step
            )
        });
        if let (Some(text), Some(m)) = (text, self.compositor.module_mut(self.controls)) {
            if let Some(label) = m.ui.get_mut::<Label>(self.slider_value) {
                if label.text() != text {
                    label.set_text(text);
                }
            }
        }
    }
}

pub fn scene() -> impl GalleryScene {
    let state = ControlsCheck::new();
    let mut script = Script::<ControlsCheck>::new("UI controls self-test");
    let away = |_: &ControlsCheck| Vec2::new(4.0, 896.0);

    script.hover(away, 0.3);

    /* Entrances, which started the moment the layout was loaded */

    script.check("intro: the card loads with its entrances hidden", |s| {
        s.started_hidden
    });
    script.settle(1.5);
    script.check("intro: first button appears while the third waits", |s| {
        s.staggered
    });
    script.check("intro: controls settle in place", |s| {
        ["card", "first", "second", "third"].iter().all(|name| {
            s.visual(name)
                .is_some_and(|v| v.opacity == 1. && v.offset == Vec2::ZERO && v.zoom == Vec2::ONE)
        })
    });
    script.check("intro: card and buttons retain their entrance types", |s| {
        use horizon_ui::visual::Intro;
        s.visual("card").is_some_and(|v| v.intro == Intro::Pop)
            && s.visual("first").is_some_and(|v| v.intro == Intro::Slide)
            && s.visual("third").is_some_and(|v| v.intro == Intro::Fade)
    });
    /* The dropdown */

    script.check("dropdown: shut, it shows what is chosen", |s| {
        s.dropdown().is_some_and(|d| {
            !d.is_open() && d.selected_item().map(String::as_str) == Some("elderberry")
        })
    });
    script.click(|s| s.point(s.dropdown, 0.5, 0.5));
    script.check("dropdown: a click opens its list", |s| {
        s.dropdown().is_some_and(StringDropdown::is_open)
    });
    script.check(
        "dropdown: popup below the control includes the chosen row",
        |s| {
            let Some(ui) = s.ui(s.controls) else {
                return false;
            };
            let (Some(d), Some(b)) = (s.dropdown(), ui.bounds(s.dropdown)) else {
                return false;
            };
            d.list_bounds(b, ui.viewport())
                .is_some_and(|r| r.y >= b.bottom())
                && 4 >= d.first_visible()
                && 4 < d.first_visible() + d.max_rows()
        },
    );
    script.click(|s| s.point(s.dropdown, 0.5, 0.5));
    script.check(
        "dropdown: pressing the dropdown itself closes the list and changes nothing",
        |s| {
            s.dropdown().is_some_and(|d| {
                !d.is_open() && d.selected_item().map(String::as_str) == Some("elderberry")
            }) && s.dropdown_changes == 0
        },
    );
    script.click(|s| s.point(s.dropdown, 0.5, 0.5));
    script.press(Key::Down);
    script.press(Key::Enter);
    script.check(
        "dropdown: the keys walk the list and Enter chooses, which closes it",
        |s| {
            s.dropdown().is_some_and(|d| {
                !d.is_open() && d.selected_item().map(String::as_str) == Some("fig")
            }) && s.dropdown_changes == 1
        },
    );
    script.click(|s| s.point(s.dropdown, 0.5, 0.5));
    script.click(away);
    script.check(
        "dropdown: pressing anywhere else closes the list and changes nothing",
        |s| {
            s.dropdown().is_some_and(|d| {
                !d.is_open() && d.selected_item().map(String::as_str) == Some("fig")
            }) && s.dropdown_changes == 1
        },
    );
    script.click(|s| s.point(s.dropdown, 0.5, 0.5));
    script.hover(|s| s.popup_row(1), 0.);
    for _ in 0..FRUITS.len() {
        script.scroll(-1.);
    }
    script.check("dropdown: scrolling reaches the last page", |s| {
        s.dropdown().is_some_and(|d| {
            d.first_visible() > 0 && d.first_visible() + d.max_rows() == FRUITS.len()
        })
    });
    script.click(|s| s.popup_row(2));
    script.check(
        "dropdown: a scrolled row selects the displayed item without moving the slider",
        |s| {
            s.dropdown().is_some_and(|d| {
                !d.is_open()
                    && d.selected_item().map(String::as_str) == Some(FRUITS[FRUITS.len() - 4 + 2])
            }) && s.dropdown_changes == 2
                && s.slider_changes == 0
        },
    );

    /* The slider */

    script.click(|s| s.point(s.slider, 0.5, 0.5));
    script.check("slider: halfway along is halfway between its ends", |s| {
        s.slider().is_some_and(|sl| {
            sl.value == 50. && near((sl.value - sl.min) / (sl.max - sl.min), 0.5, 0.001)
        }) && s.slider_changes > 0
    });
    script.click(|s| s.point(s.slider, 0.62, 0.5));
    script.check("slider: the value keeps to its steps", |s| {
        s.slider()
            .is_some_and(|sl| sl.value % 5.0 == 0.0 && (55.0..=70.0).contains(&sl.value))
    });
    script.drag(
        |s| s.point(s.slider, 0.5, 0.5),
        |s| s.point(s.slider, 1.2, 0.5),
        0.0,
    );
    script.check("slider: dragging past the end stops at the end", |s| {
        s.slider().is_some_and(|sl| sl.value == 100.0)
    });
    script.drag(
        |s| s.point(s.slider, 0.9, 0.5),
        |s| s.point(s.slider, -0.2, 0.5),
        0.0,
    );
    script.check("slider: and at the start", |s| {
        s.slider().is_some_and(|sl| sl.value == 0.0)
    });

    /* The colour picker */

    script.click(|s| s.in_picker(PickerArea::Shade, 0.96, 0.04));
    script.check(
        "colour: the corner of the square is the hue at its fullest",
        |s| {
            s.color()
                .is_some_and(|c| c.r > 0.85 && c.g < 0.15 && c.b < 0.15 && c.a == 1.0)
                && s.picker_changes >= 1
        },
    );
    script.click(|s| s.in_picker(PickerArea::Hue, 0.34, 0.5));
    script.check("colour: the strip next to it picks the hue", |s| {
        s.color()
            .is_some_and(|c| c.r < 0.15 && c.g > 0.85 && c.b < 0.3)
    });
    script.drag(
        |s| s.in_picker(PickerArea::Shade, 0.9, 0.1),
        |s| s.in_picker(PickerArea::Shade, 0.02, 0.02),
        0.0,
    );
    script.check(
        "colour: towards the other side of the square it washes out",
        |s| {
            s.color()
                .is_some_and(|c| c.r > 0.85 && c.g > 0.85 && c.b > 0.85)
        },
    );
    script.click(|s| s.in_picker(PickerArea::Shade, 0.9, 0.1));
    script.check(
        "colour: without losing the hue on the way through white",
        |s| {
            s.color()
                .is_some_and(|c| c.r < 0.25 && c.g > 0.8 && c.b < 0.35)
        },
    );
    script.click(|s| s.in_picker(PickerArea::Alpha, 0.5, 0.5));
    script.check("colour: the last strip is how solid it is", |s| {
        s.color().is_some_and(|c| near(c.a, 0.5, 0.06))
    });
    script.check("colour: whoever listens hears about every change", |s| {
        s.color() == s.swatch_color() && s.picker_changes >= 5
    });
    script.run(|s| {
        if let Some(m) = s.compositor.module_mut(s.controls) {
            if let Some(p) = m.ui.get_mut::<ColorPicker>(s.picker) {
                p.set_color(Color::rgba(0.2, 0.4, 0.6, 0.8));
            }
        }
    });
    script.check("colour: a colour that is set comes back the same", |s| {
        s.color().is_some_and(|c| {
            near(c.r, 0.2, 0.002)
                && near(c.g, 0.4, 0.002)
                && near(c.b, 0.6, 0.002)
                && near(c.a, 0.8, 0.002)
        }) && s.picker_changes < 100
    });

    script.check("colour: RGB survives conversion through HSV", |_| {
        let (h, s, v) = horizon_ui::dialogs::rgb_to_hsv(0.9, 0.3, 0.1);
        let rgb = horizon_ui::dialogs::hsv_to_rgb(h, s, v);
        Vec3::from_array(rgb).distance(vec3(0.9, 0.3, 0.1)) < 0.001
    });
    /* The same controls out of a layout */

    script.run(|s| s.load_scripted());
    script.check(
        "layout: a script makes them with the same properties",
        |s| match &s.scripted {
            Some(Ok(())) => true,
            Some(Err(error)) => {
                println!("[UI controls self-test] the layout did not hold: {error}");
                false
            }
            None => false,
        },
    );
    script.hover(away, 0.2);

    UiCheckScene::new(state, script)
}
