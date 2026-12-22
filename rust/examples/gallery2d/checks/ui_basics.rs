//! Port of `Horizon.Testing/Checks/UIBasicsCheck.cs` (`check-ui`).
//!
//! A HUD pinned to the corners of the screen, a panel built by a layout script (the C# script, word for word, run by
//! `ScriptedLayout` so its handlers are the script's own functions) and a panel built in code, with a scripted
//! pointer working its way through the controls instead of the mouse. Every observation is read off the widgets
//! the UI updated with the script's input.

use horizon::prelude::*;
use horizon_ui::compositor::{ModuleId, UiCompositor};
use horizon_ui::layout_script::read;
use horizon_ui::layout_script::{LayoutOptions, ScriptedLayout};
use horizon_ui::prelude::*;

use crate::GalleryScene;
use crate::harness::{Script, at, near};
use crate::ui_check::{CheckState, UiCheckScene};

/// The script of the C# check's scripted panel, unchanged apart from being a layout file.
const SCRIPT: &str = r#"
#define layout

let panel = compositor.stack({
    color: vec(0.1, 0.12, 0.17, 0.92),
    padding: 24,
    spacing: 16
});

compositor.label({ parent: panel, text: "Built by a script", text_scale: 0.5 });

let pb = compositor.progress_bar({ parent: panel, progress: 0.5 });

let row = compositor.stack({ parent: panel, direction: "horizontal" });

let btnSub = compositor.button({
    parent: row,
    label: "Sub 10%",
    on_pressed: func() {
        pb.progress = pb.progress - 0.1;
        sld.value = pb.progress;
    }
});

let btnAdd = compositor.button({ parent: row, label: "Add 10%" });
btnAdd.on_pressed = func() {
    pb.progress = pb.progress + 0.1;
    sld.value = pb.progress;
};

let sld = compositor.slider({
    parent: panel,
    value: 0.5,
    on_changed: func(value) {
        pb.progress = value;
    }
});

let tgl = compositor.toggle({
    parent: panel,
    anchor: "left",
    label: "Show percentage",
    state: true,
    on_pressed: func(on) {
        pb.show_text = on;
    }
});
"#;

pub struct Basics {
    compositor: UiCompositor,
    hud: ModuleId,
    scripted: ModuleId,
    native: ModuleId,
    layout: Option<ScriptedLayout>,
    load_error: Option<String>,
    health: WidgetId,
    stamina: WidgetId,
    status: WidgetId,
    hurt: WidgetId,
    heal: WidgetId,
    locked: WidgetId,
    show_hud: WidgetId,
    locked_presses: u32,
    /// The bar's progress when a check wants to compare against it later.
    remembered: f32,
    // Parts of the scripted panel, by the names the script gave them
    bar: Option<WidgetId>,
    add: Option<WidgetId>,
    sub: Option<WidgetId>,
    slider: Option<WidgetId>,
    toggle: Option<WidgetId>,
}

impl Basics {
    fn new() -> Self {
        let mut compositor = UiCompositor::new();

        // 2. Components anchored to the screen rather than placed by hand
        let hud = compositor.create_named("hud");
        let mut ui = Ui::new();
        let health = ui.add(ProgressBar::new(0.75));
        ui.set_style(health, corner(Origin::TopLeft, Vec2::new(24.0, 48.0)));
        let stamina = ui.add(ProgressBar::new(0.4));
        ui.set_style(stamina, corner(Origin::TopRight, Vec2::new(-24.0, 48.0)));
        let mut label = Label::new("");
        label.size = 14.0;
        let status = ui.add(label);
        ui.set_style(status, corner(Origin::Bottom, Vec2::new(0.0, -24.0)));
        set_ui(&mut compositor, hud, ui);

        // 3. A panel from a layout script, the layout of the C# check's HIDL integration
        let scripted = compositor.create_named("scripted");
        let mut ui = Ui::new();
        let mut layout = None;
        let mut load_error = None;
        match ScriptedLayout::load(&mut ui, SCRIPT, "ui_basics.hor", LayoutOptions::default()) {
            Ok(loaded) => layout = Some(loaded),
            Err(error) => {
                println!("[check-ui] the script did not load: {error}");
                load_error = Some(error);
            }
        }
        let part = |name: &str| layout.as_ref().and_then(|l| l.get(name));
        let (bar, add, sub, slider, toggle) = (
            part("pb"),
            part("btnAdd"),
            part("btnSub"),
            part("sld"),
            part("tgl"),
        );
        set_ui(&mut compositor, scripted, ui);
        if let Some(module) = compositor.module_mut(scripted) {
            module.position = Vec2::new(-300.0, 0.0);
        }

        // 4. The same kind of panel made in code
        let native = compositor.create_named("native");
        let mut ui = Ui::new();
        let panel = ui.add(Panel::new().with_color(Color::rgba(0.1, 0.12, 0.17, 0.92)));
        ui.set_style(
            panel,
            Style {
                anchor: Origin::Center,
                pivot: Some(Origin::Center),
                padding: Insets::all(24.0),
                layout: Layout::Stack {
                    direction: Direction::Vertical,
                    spacing: 16.0,
                    stretch: true,
                },
                ..Style::default()
            },
        );
        let mut title = Label::new("Built in Rust");
        title.size = 22.0;
        ui.add_child(panel, title);
        let hurt = ui.add_child(panel, Button::new("Hurt"));
        let heal = ui.add_child(panel, Button::new("Heal"));
        let mut locked_button = Button::new("Locked");
        locked_button.enabled = false;
        let locked = ui.add_child(panel, locked_button);
        let mut toggle_widget = Toggle::new("Show the HUD bars");
        toggle_widget.on = true;
        let show_hud = ui.add_child(panel, toggle_widget);
        set_ui(&mut compositor, native, ui);
        if let Some(module) = compositor.module_mut(native) {
            module.position = Vec2::new(300.0, 0.0);
        }

        Self {
            compositor,
            hud,
            scripted,
            native,
            layout,
            load_error,
            health,
            stamina,
            status,
            hurt,
            heal,
            locked,
            show_hud,
            locked_presses: 0,
            remembered: 0.0,
            bar,
            add,
            sub,
            slider,
            toggle,
        }
    }

    /// Where on a widget of a module a fake pointer goes, in screen pixels. Off the screen when the widget is not
    /// there, so a click on it does nothing and the check that follows says so.
    fn point(&self, module: ModuleId, widget: Option<WidgetId>, x: f32) -> Vec2 {
        widget
            .and_then(|id| {
                let m = self.compositor.module(module)?;
                let bounds = m.ui.bounds(id)?;
                Some(m.to_screen(at(bounds, x, 0.5)))
            })
            .unwrap_or(Vec2::new(-500.0, -500.0))
    }

    fn progress_of(&self, module: ModuleId, id: Option<WidgetId>) -> Option<f32> {
        let bar = read::<ProgressBar>(&self.compositor.module(module)?.ui, id?)?;
        let range = bar.max - bar.min;
        (range != 0.0).then(|| (bar.value - bar.min) / range)
    }

    /// Where the slider is between its ends, 0 to 1 (the C# slider's ends are 0 and 1).
    fn slider_value(&self) -> Option<f32> {
        let slider = read::<Slider>(&self.compositor.module(self.scripted)?.ui, self.slider?)?;
        let range = slider.max - slider.min;
        (range != 0.0).then(|| (slider.value - slider.min) / range)
    }

    fn toggle_on(&self, module: ModuleId, id: Option<WidgetId>) -> Option<bool> {
        Some(read::<Toggle>(&self.compositor.module(module)?.ui, id?)?.on)
    }

    fn is_visible(&self, module: ModuleId, id: WidgetId) -> bool {
        self.compositor
            .module(module)
            .is_some_and(|m| m.ui.is_visible(id))
    }
}

impl CheckState for Basics {
    fn compositor(&mut self) -> &mut UiCompositor {
        &mut self.compositor
    }

    /// What the C# check gives its components as `OnPressed`, read from what the UI raised.
    fn after_update(&mut self, dt: f32) {
        for (module, widget, action) in self.compositor.drain_actions() {
            if module == self.scripted {
                if let (Some(layout), Some(m)) =
                    (self.layout.as_mut(), self.compositor.module_mut(module))
                {
                    layout.dispatch(&mut m.ui, [(widget, action)]);
                }
            } else if module == self.native {
                let pressed = matches!(action, Action::Pressed);
                if widget == self.hurt && pressed {
                    self.nudge_health(-0.25);
                } else if widget == self.heal && pressed {
                    self.nudge_health(0.25);
                } else if widget == self.locked && pressed {
                    self.locked_presses += 1;
                } else if widget == self.show_hud && matches!(action, Action::Changed) {
                    let on = self
                        .toggle_on(self.native, Some(self.show_hud))
                        .unwrap_or(true);
                    if let Some(m) = self.compositor.module_mut(self.hud) {
                        m.ui.set_visible(self.health, on);
                        m.ui.set_visible(self.stamina, on);
                    }
                }
            }
        }
        if let Some(layout) = &mut self.layout {
            if let Some(m) = self.compositor.module_mut(self.scripted) {
                layout.tick(&mut m.ui, dt);
            }
        }

        let over = self.compositor.is_pointer_over_ui();
        let text = if over {
            "The pointer is over the UI"
        } else {
            "The pointer is over the game"
        };
        if let Some(m) = self.compositor.module_mut(self.hud) {
            if let Some(label) = m.ui.get_mut::<Label>(self.status) {
                if label.text() != text {
                    label.set_text(text);
                }
            }
        }
    }

    fn status(&self) -> String {
        self.load_error
            .as_deref()
            .map(|e| format!("the script did not load: {e}"))
            .unwrap_or_default()
    }
}

impl Basics {
    fn nudge_health(&mut self, by: f32) {
        if let Some(m) = self.compositor.module_mut(self.hud) {
            if let Some(bar) = m.ui.get_mut::<ProgressBar>(self.health) {
                let range = bar.max - bar.min;
                bar.value = (bar.value + by * range).clamp(bar.min, bar.max);
            }
        }
    }

    fn health_progress(&self) -> f32 {
        self.progress_of(self.hud, Some(self.health))
            .unwrap_or(f32::NAN)
    }
}

fn corner(anchor: Origin, offset: Vec2) -> Style {
    Style {
        anchor,
        pivot: Some(anchor),
        position: offset,
        size: Vec2::new(240.0, 22.0),
        ..Style::default()
    }
}

fn set_ui(compositor: &mut UiCompositor, module: ModuleId, ui: Ui) {
    if let Some(m) = compositor.module_mut(module) {
        m.ui = ui;
    }
}

pub fn scene() -> impl GalleryScene {
    let state = Basics::new();
    let mut script = Script::<Basics>::new("UI self-test");
    let away = |_: &Basics| Vec2::new(4.0, 896.0);
    let scripted = state.scripted;
    let native = state.native;

    if state.layout.is_none() {
        // Without the script there is nothing of the scripted panel to click. Say so, as a check that failed
        script.check("the layout script loads and its parts are named", |s| {
            s.layout.is_some()
        });
    } else {
        script.check("the layout script loads and its parts are named", |s| {
            s.bar.is_some()
                && s.add.is_some()
                && s.sub.is_some()
                && s.slider.is_some()
                && s.toggle.is_some()
        });
    }

    // Something has to have been laid out before there is anything to click on
    script.hover(away, 0.3);

    script.click(move |s| s.point(scripted, s.add, 0.5));
    script.click(move |s| s.point(scripted, s.add, 0.5));
    script.click(move |s| s.point(scripted, s.sub, 0.5));
    script.check("script buttons: 0.5 + 0.1 + 0.1 - 0.1", |s| {
        s.progress_of(s.scripted, s.bar)
            .is_some_and(|p| near(p, 0.6, 0.001))
    });
    script.check("script handler moved the slider too", |s| {
        s.slider_value().is_some_and(|v| near(v, 0.6, 0.001))
    });

    script.hover(move |s| s.point(scripted, s.add, 0.5), 1.2);
    script.check("hovering marks the button", |s| {
        let Some(m) = s.compositor.module(s.scripted) else {
            return false;
        };
        m.ui.hovered() == s.add && m.ui.captured().is_none()
    });

    // Pressing on a button and letting go somewhere else is not a click
    script.drag(move |s| s.point(scripted, s.add, 0.5), away, 1.2);
    script.check("a press dragged off the button didn't click it", |s| {
        s.progress_of(s.scripted, s.bar)
            .is_some_and(|p| near(p, 0.6, 0.001))
    });
    script.check("the pointer is over the game", |s| {
        !s.compositor.is_pointer_over_ui()
    });

    script.drag(
        move |s| s.point(scripted, s.slider, 0.1),
        move |s| s.point(scripted, s.slider, 0.8),
        0.0,
    );
    script.check("dragging the slider set it", |s| {
        s.slider_value().is_some_and(|v| v > 0.75 && v < 0.85)
    });
    script.check("the slider's script handler set the bar", |s| {
        match (s.progress_of(s.scripted, s.bar), s.slider_value()) {
            (Some(p), Some(v)) => near(p, v, 0.001),
            _ => false,
        }
    });

    script.click(move |s| s.point(scripted, s.toggle, 0.1));
    script.check("the toggle flipped", |s| {
        s.toggle_on(s.scripted, s.toggle) == Some(false)
    });
    script.check("the toggle's handler hid the percentage", |s| {
        s.compositor
            .module(s.scripted)
            .and_then(|m| read::<ProgressBar>(&m.ui, s.bar?))
            .is_some_and(|bar| !bar.show_text)
    });

    script.click(move |s| s.point(native, Some(s.hurt), 0.5));
    script.check("handler in code: 0.75 - 0.25", |s| {
        near(s.health_progress(), 0.5, 0.001)
    });

    script.click(move |s| s.point(native, Some(s.locked), 0.5));
    script.check("a disabled button ignores presses", |s| {
        s.locked_presses == 0
    });
    script.check("the pointer is over the UI", |s| {
        s.compositor.is_pointer_over_ui()
    });

    script.click(move |s| s.point(native, Some(s.show_hud), 0.1));
    script.check("the toggle in code hid the HUD bars", |s| {
        s.toggle_on(s.native, Some(s.show_hud)) == Some(false)
            && !s.is_visible(s.hud, s.health)
            && !s.is_visible(s.hud, s.stamina)
    });

    // A scaled module has to be hit where it is drawn
    script.run(|s| {
        if let Some(m) = s.compositor.module_mut(s.scripted) {
            m.scale = Vec2::splat(1.25);
        }
    });
    script.hover(away, 0.3);
    script.run(|s| {
        s.remembered = s.progress_of(s.scripted, s.bar).unwrap_or(f32::NAN);
    });
    script.click(move |s| s.point(scripted, s.add, 0.5));
    script.check("a scaled module is hit where it is drawn", |s| {
        s.progress_of(s.scripted, s.bar)
            .is_some_and(|p| near(p, (s.remembered + 0.1).min(1.0), 0.002))
    });

    script.run(|s| {
        if let Some(m) = s.compositor.module_mut(s.scripted) {
            m.scale = Vec2::ONE;
        }
    });
    script.hover(away, 0.0);

    UiCheckScene::new(state, script)
}
