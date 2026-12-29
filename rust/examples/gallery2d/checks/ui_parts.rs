//! Input and display cases from UIPartsCheck.cs. Keep the display fixture in HIDL.
use crate::{
    GalleryScene,
    harness::{Script, at},
    ui_check::{CheckState, UiCheckScene},
};
use horizon::prelude::*;
use horizon_ui::{
    compositor::{ModuleId, UiCompositor},
    controls::{CheckBox, TextBox},
    dialogs::Dialog,
    display::{Graph, Meter, Readout, SegmentBar},
    pickers::{ArtPicker, SkinOption, SkinPicker},
    prelude::*,
    skin::Skin,
    visual::ResizeEdges as Edge,
};
struct Parts {
    compositor: UiCompositor,
    module: ModuleId,
    panel: WidgetId,
    button: WidgetId,
    start: Vec2,
    drags: usize,
    changes: usize,
    presses: usize,
    selector: Option<WidgetId>,
    game: Ui,
    applied: Option<String>,
    field: WidgetId,
    field_presses: usize,
    dialog: Option<(WidgetId, WidgetId)>,
    ticked: bool,
    answered: bool,
    picker: Option<WidgetId>,
    picked: Option<String>,
    cancelled: usize,
    error: Option<String>,
}
impl Parts {
    fn ui(&self) -> &Ui {
        &self.compositor.module(self.module).unwrap().ui
    }
    fn ui_mut(&mut self) -> &mut Ui {
        &mut self.compositor.module_mut(self.module).unwrap().ui
    }
    fn rect(&self) -> Rect {
        self.ui().bounds(self.panel).unwrap()
    }
    fn grip(&self) -> Edge {
        self.ui().visual(self.panel).unwrap().active_grip()
    }
    fn get<T: Widget + 'static>(&self, name: &str) -> Option<&T> {
        self.ui().get::<T>(self.ui().find(name)?)
    }
}
impl CheckState for Parts {
    fn compositor(&mut self) -> &mut UiCompositor {
        &mut self.compositor
    }
    fn status(&self) -> String {
        self.error.clone().unwrap_or_else(|| {
            format!(
                "{} resizes    {} releases    {} clicks",
                self.changes, self.drags, self.presses
            )
        })
    }
    fn after_update(&mut self, _: f32) {
        let mut dismiss = None;
        for (_, id, action) in self.compositor.drain_actions() {
            match action {
                Action::Custom(a) if id == self.panel && a == "resized" => self.changes += 1,
                Action::Custom(a) if id == self.panel && a == "resize_ended" => self.drags += 1,
                Action::Submitted(name) if Some(id) == self.picker => {
                    self.picked = Some(name);
                    dismiss = Some(id);
                }
                Action::Custom(name) if Some(id) == self.picker && name == "cancelled" => {
                    self.cancelled += 1;
                    dismiss = Some(id);
                }
                Action::Pressed if id == self.field => self.field_presses += 1,
                Action::Changed if self.dialog.is_some_and(|(_, tick)| tick == id) => {
                    self.ticked = true
                }
                Action::Pressed if id == self.button => self.presses += 1,
                _ => {}
            }
        }
        if let Some(id) = self.selector
            && let Some(request) = self
                .ui_mut()
                .get_mut::<SkinPicker>(id)
                .and_then(SkinPicker::take_request)
        {
            let path = crate::art::skin_path(&request.skin);
            match request.apply(&mut self.game, &path, &crate::art::Art) {
                Ok(()) => self.applied = Some(request.skin),
                Err(e) => self.error = Some(e.to_string()),
            }
        }
        if let Some((id, _)) = self.dialog
            && let Some(d) = self.ui().get::<Dialog>(id)
            && !d.is_open()
        {
            self.answered = d.outcome().is_some();
            self.ui_mut().remove(id);
            self.dialog = None;
        }
        if let Some(id) = dismiss {
            self.ui_mut().remove(id);
            self.picker = None;
        }
    }
}
impl Parts {
    fn selector(&self) -> Option<&SkinPicker> {
        self.ui().get(self.selector?)
    }
    fn configure_selector(&mut self) -> Result<(), String> {
        let mut options = Vec::new();
        for name in crate::art::PACKS {
            let path = crate::art::skin_path(name);
            let pack = horizon_ui::skin::SkinPack::load(&path, &crate::art::Art)
                .map_err(|e| e.to_string())?;
            let themes = pack.theme_names().map(str::to_owned).collect();
            let mut opt = SkinOption::new(name, pack.name.as_deref().unwrap_or(name), themes);
            opt.usual_theme = pack.theme_name;
            options.push(opt);
        }
        let mut picker = SkinPicker::new(options);
        picker.set_selection("blocks", Some("blue"));
        picker.commit();
        let ui = self.ui_mut();
        let id = ui.add(picker);
        ui.set_style(
            id,
            Style {
                anchor: Origin::TopLeft,
                pivot: Some(Origin::TopLeft),
                position: vec2(450., 620.),
                size: vec2(560., 130.),
                ..Default::default()
            },
        );
        ui.set_focus(Some(id));
        self.selector = Some(id);
        Ok(())
    }
    fn field_button(&self) -> Rect {
        self.ui()
            .get::<TextBox>(self.field)
            .unwrap()
            .button_bounds(self.ui().bounds(self.field).unwrap())
    }
    fn open_dialog(&mut self) {
        let ui = self.ui_mut();
        let viewport = ui.viewport();
        let d = Dialog::info("Settings", "Choose what to show").with_body_size(vec2(260., 48.));
        let body = d.body_rect(&ui.font, viewport);
        let id = ui.add(d);
        ui.set_style(
            id,
            Style {
                anchor: Origin::TopLeft,
                pivot: Some(Origin::TopLeft),
                size: viewport.size(),
                ..Default::default()
            },
        );
        let tick = ui.add_child(id, CheckBox::new("Show hints"));
        ui.set_style(
            tick,
            Style {
                anchor: Origin::TopLeft,
                pivot: Some(Origin::TopLeft),
                position: vec2(body.x - viewport.x, body.y - viewport.y),
                size: body.size(),
                ..Default::default()
            },
        );
        ui.set_z(id, 80);
        ui.set_modal(id, true);
        self.dialog = Some((id, tick));
    }
    fn dialog_geometry(&self) -> Option<(Rect, Rect, Rect)> {
        let (id, tick) = self.dialog?;
        let ui = self.ui();
        let d = ui.get::<Dialog>(id)?;
        let container = d.effective_container(ui.bounds(id)?, ui.viewport());
        Some((
            d.body_rect(&ui.font, container),
            ui.bounds(tick)?,
            *d.button_rects(&ui.font, container).first()?,
        ))
    }
    fn open_picker(&mut self) {
        self.picked = None;
        let Some(renderer) = self.ui().skin_renderer() else {
            return;
        };
        let Some(pack) = self.ui().skin() else { return };
        let entries = match crate::art::entries(pack, renderer) {
            Ok(entries) => entries,
            Err(e) => {
                self.error = Some(e);
                return;
            }
        };
        let ui = self.ui_mut();
        let id = ui.add(ArtPicker::new(entries).with_current("button"));
        ui.set_style(
            id,
            Style {
                anchor: Origin::Center,
                pivot: Some(Origin::Center),
                size: vec2(760., 510.),
                ..Default::default()
            },
        );
        ui.set_z(id, 80);
        ui.set_modal(id, true);
        self.picker = Some(id);
    }
    fn picker(&self) -> Option<&ArtPicker> {
        self.ui().get(self.picker?)
    }
    fn picker_at(&self, offset: Vec2) -> Vec2 {
        self.picker
            .and_then(|id| self.ui().bounds(id))
            .map_or(Vec2::splat(-500.), |r| vec2(r.x, r.y) + offset)
    }
}
pub fn scene() -> impl GalleryScene {
    let mut compositor = UiCompositor::new();
    compositor.design_size = Some(vec2(1600., 900.));
    let module = compositor.create_named("parts");
    let ui = &mut compositor.module_mut(module).unwrap().ui;
    let panel = ui.add(Panel::new());
    ui.set_style(
        panel,
        Style {
            anchor: Origin::TopLeft,
            pivot: Some(Origin::TopLeft),
            position: vec2(450., 240.),
            size: vec2(300., 200.),
            min: vec2(200., 100.),
            max: vec2(420., 300.),
            ..Default::default()
        },
    );
    ui.visual_mut(panel).unwrap().resizable = Edge::RIGHT | Edge::BOTTOM;
    let button = ui.add_child(panel, Button::new("in the way"));
    ui.set_style(
        button,
        Style {
            anchor: Origin::Right,
            pivot: Some(Origin::Right),
            size: vec2(140., 60.),
            ..Default::default()
        },
    );
    let error=ui.load_layout(r#"let parts = compositor.stack({ anchor: "top_right", pos: vec(-60, -60), padding: 20, spacing: 12, color: vec(0.1, 0.12, 0.17, 0.95), outline: vec(1, 1, 1, 0.4), radius: 8 });
let number = compositor.readout({ parent: parts, size: vec(220, 30), align: "right", text: "12", unit: "ms", text_scale: 0.4, unit_scale: 0.25 });
let meter = compositor.meter({ parent: parts, size: vec(220, 6), value: 0.4 });
let graph = compositor.graph({ parent: parts, size: vec(220, 60), bars: 60, unit: "ms", budget: 2, line: 2 });
let pieces = compositor.segments({ parent: parts, size: vec(220, 10) });
let dragged = compositor.panel({ parent: parts, size: vec(220, 30), color: vec(0.2, 0.2, 0.3, 1), resize: "right, bottom", min_size: vec(100, 20), max_size: vec(300, 60) });"#).err();
    let field = ui.add(TextBox::new("button").with_button("..."));
    ui.set_style(
        field,
        Style {
            anchor: Origin::TopLeft,
            pivot: Some(Origin::TopLeft),
            position: vec2(450., 525.),
            size: vec2(320., 48.),
            ..Default::default()
        },
    );
    let state = Parts {
        selector: None,
        game: Ui::new(),
        applied: None,
        field,
        field_presses: 0,
        dialog: None,
        ticked: false,
        answered: false,
        compositor,
        module,
        panel,
        button,
        error,
        start: Vec2::ZERO,
        drags: 0,
        changes: 0,
        presses: 0,
        picker: None,
        picked: None,
        cancelled: 0,
    };
    let mut t = Script::<Parts>::new("UI parts");
    allocation_checks(&mut t);
    t.wait();
    for (x, y, edge, name) in [
        (0.3, 0.5, Edge::NONE, "middle"),
        (0.993, 0.5, Edge::RIGHT, "right"),
        (0.5, 0.99, Edge::BOTTOM, "bottom"),
        (0.993, 0.99, Edge::RIGHT | Edge::BOTTOM, "corner"),
        (0., 0.5, Edge::NONE, "disabled left"),
    ] {
        t.hover(move |s| at(s.rect(), x, y), 0.1);
        t.check(&format!("active grip at {name}"), move |s| s.grip() == edge);
    }
    for (n, (dx, dy, w, h)) in [
        (60., 0., 360., 200.),
        (400., 0., 420., 200.),
        (-600., 0., 200., 200.),
        (0., 50., 200., 250.),
        (40., -30., 240., 220.),
    ]
    .into_iter()
    .enumerate()
    {
        t.run(move |s| {
            let r = s.rect();
            s.start = vec2(
                if dx == 0. {
                    r.center().x
                } else {
                    r.x + r.width - 2.
                },
                if dy == 0. {
                    r.center().y
                } else {
                    r.y + r.height - 2.
                },
            );
        });
        t.drag(|s| s.start, move |s| s.start + vec2(dx, dy), 0.);
        t.wait();
        t.check(&format!("drag {} clamps to {w} x {h}", n + 1), move |s| {
            (s.rect().size() - vec2(w, h)).abs().max_element() < 0.5
        });
        t.check(
            &format!("drag {} released once without clicking through", n + 1),
            move |s| {
                s.drags == n + 1
                    && s.changes > n
                    && s.presses == 0
                    && !s.ui().visual(s.panel).unwrap().is_resizing()
            },
        );
    }
    t.click(|s| at(s.ui().bounds(s.button).unwrap(), 0.3, 0.5));
    t.check("button still responds away from grip", |s| s.presses == 1);
    t.check("point query includes both corner edges", |s| {
        let r = s.rect();
        s.ui()
            .edges_at(s.panel, at(r, 0.995, 0.995), Edge::ALL, 6., 2.)
            == (Edge::RIGHT | Edge::BOTTOM)
    });
    t.run(|s| {
        let id = s.panel;
        s.ui_mut().visual_mut(id).unwrap().resizable = Edge::NONE;
        s.start = at(s.rect(), 0.992, 0.92);
    });
    t.drag(|s| s.start, |s| s.start + vec2(60., 0.), 0.);
    t.check("disabled edge ignores pointer drag", |s| {
        s.grip() == Edge::NONE && s.drags == 5 && (s.rect().width - 240.).abs() < 0.1
    });
    t.run(|s| {
        let id = s.panel;
        let ui = s.ui_mut();
        ui.begin_resize(id, Edge::RIGHT, vec2(100., 0.));
        ui.drag_resize(id, vec2(113., 0.), 8.);
    });
    t.wait();
    t.check("editor grip snaps a manual drag to the grid", |s| {
        s.ui().is_resizing(s.panel) && s.rect().width > 240. && (s.rect().width % 8.).abs() < 0.01
    });
    t.run(|s| {
        let id = s.panel;
        s.ui_mut().end_resize(id);
    });
    t.wait();
    t.check("editor releases its grip exactly once", |s| {
        !s.ui().is_resizing(s.panel) && s.drags == 6
    });
    t.check("parts layout loaded", |s| s.error.is_none());
    t.check("layout resize limits and edges", |s| {
        s.ui().find("dragged").is_some_and(|id| {
            s.ui()
                .visual(id)
                .is_some_and(|v| v.resizable == Edge::RIGHT | Edge::BOTTOM)
                && s.ui()
                    .style(id)
                    .is_some_and(|v| v.min == vec2(100., 20.) && v.max == vec2(300., 60.))
        })
    });
    t.check("invalid edge rejected", |_| {
        Ui::new()
            .load_layout(r#"let p = compositor.panel({resize:"diagonal"});"#)
            .is_err()
    });
    t.check("readout text and unit", |s| {
        s.get::<Readout>("number")
            .is_some_and(|v| v.value == "12" && v.unit == "ms")
    });
    for (v, places, want) in [(std::f32::consts::PI, 2, "3.14"), (f32::NAN, 0, "0")] {
        t.run(move |s| {
            if let Some(id) = s.ui().find("number")
                && let Some(r) = s.ui_mut().get_mut::<Readout>(id)
            {
                r.set_number(v, places);
            }
        });
        t.check(&format!("readout displays {want}"), move |s| {
            s.get::<Readout>("number").is_some_and(|r| r.value == want)
        });
    }
    t.check("meter fraction", |s| {
        s.get::<Meter>("meter").is_some_and(|m| m.value == 0.4)
    });
    t.check("graph configuration", |s| {
        s.get::<Graph>("graph")
            .is_some_and(|g| g.bars() == 60 && g.unit == "ms" && g.budget == 2. && g.line == 2.)
    });
    t.run(|s| {
        if let Some(id) = s.ui().find("graph")
            && let Some(g) = s.ui_mut().get_mut::<Graph>(id)
        {
            g.top = Graph::round_up(3.71);
            for i in 0..60 {
                g.push(1. + (i as f32 * 0.3).sin(), if i == 40 { 9. } else { 0. });
            }
            g.set(60, 5., 5.);
        }
        if let Some(id) = s.ui().find("pieces")
            && let Some(bar) = s.ui_mut().get_mut::<SegmentBar>(id)
        {
            for i in 0..64 {
                bar.add(1., SegmentBar::shade(i), Some(i));
            }
        }
    });
    t.check("graph top, peak and bounds", |s| {
        s.get::<Graph>("graph").is_some_and(|g| {
            g.top == 5.
                && g.count == 60
                && g.value(40).is_some_and(|(_, p)| p == 9.)
                && g.value(60).is_none()
        })
    });
    t.check("graph rounds across decades", |_| {
        [0.7, 1., 20.8, 160.].map(Graph::round_up) == [0.75, 1., 30., 200.]
    });
    t.run(|s| {
        if let Some(id) = s.ui().find("graph")
            && let Some(g) = s.ui_mut().get_mut::<Graph>(id)
        {
            g.set_bars(30);
        }
    });
    t.check("graph shrinks with its history", |s| {
        s.get::<Graph>("graph")
            .is_some_and(|g| g.bars() == 30 && g.count == 30)
    });
    t.check("segment capacity", |s| {
        s.get::<SegmentBar>("pieces")
            .is_some_and(|b| b.segments().len() == SegmentBar::MAX_SEGMENTS)
    });
    t.check("field button starts on the left", |s| {
        let b = s.field_button();
        let r = s.ui().bounds(s.field).unwrap();
        b.width > 0. && b.x >= r.x && b.right() < r.center().x
    });
    t.click(|s| s.field_button().center());
    t.check("field button presses without typing", |s| {
        s.field_presses == 1 && s.ui().focused() != Some(s.field)
    });
    t.click(|s| at(s.ui().bounds(s.field).unwrap(), 0.7, 0.5));
    t.check("field body takes focus", |s| {
        s.field_presses == 1 && s.ui().focused() == Some(s.field)
    });
    t.run(|s| {
        let id = s.field;
        let ui = s.ui_mut();
        ui.set_focus(None);
        ui.get_mut::<TextBox>(id).unwrap().set_button_on_right(true);
    });
    t.wait();
    t.check("field button can move right", |s| {
        s.field_button().x > s.ui().bounds(s.field).unwrap().center().x
    });
    t.run(|s| {
        match Skin::load_themed(
            &crate::art::skin_path("blocks"),
            &crate::art::Art,
            Some("blue"),
        ) {
            Ok(skin) => {
                skin.apply(s.ui_mut());
                s.open_picker();
            }
            Err(e) => s.error = Some(e.to_string()),
        }
    });
    t.settle(0.3);
    t.check("art picker lists the sheet", |s| {
        s.picker().is_some_and(|p| p.shown().len() > 50)
    });
    t.click(|s| s.picker_at(vec2(60., 30.)));
    t.type_text("button_pill");
    t.wait();
    t.check("typing narrows the art list", |s| {
        s.picker().is_some_and(|p| {
            p.filter() == "button_pill" && (1..=8).contains(&p.shown().len())
        })
    });
    t.click(|s| s.picker_at(vec2(80., 108.)));
    t.wait();
    t.check("tile submits its name and closes", |s| {
        s.picker.is_none()
            && s.picked
                .as_deref()
                .is_some_and(|n| n.starts_with("button_pill"))
    });
    t.run(Parts::open_picker);
    t.settle(0.3);
    t.click(|_| vec2(6., 6.));
    t.wait();
    t.check("outside click cancels without submitting", |s| {
        s.picker.is_none() && s.picked.is_none() && s.cancelled == 1
    });
    t.run(Parts::open_dialog);
    t.wait();
    t.check("dialog body contains its control above the buttons", |s| {
        s.dialog_geometry().is_some_and(|(body, tick, button)| {
            body.height >= 48. && body.contains(tick.center()) && tick.bottom() <= button.y
        })
    });
    t.click(|s| {
        s.dialog_geometry()
            .map_or(Vec2::splat(-500.), |(_, tick, _)| tick.center())
    });
    t.check("dialog checkbox sends change and toggles", |s| {
        s.ticked
            && s.dialog
                .and_then(|(_, tick)| s.ui().get::<CheckBox>(tick))
                .is_some_and(|c| c.checked)
    });
    t.click(|s| at(s.ui().bounds(s.button).unwrap(), 0.3, 0.5));
    t.check("modal blocks the button behind it", |s| {
        s.presses == 1 && s.dialog.is_some()
    });
    t.click(|s| {
        s.dialog_geometry()
            .map_or(Vec2::splat(-500.), |(_, _, button)| button.center())
    });
    t.wait();
    t.check("dialog answer releases the modal", |s| {
        s.dialog.is_none() && s.answered
    });
    t.run(|s| {
        if let Err(e) = s.configure_selector() {
            s.error = Some(e)
        }
    });
    t.wait();
    t.check("picker lists all packs and the current theme", |s| {
        s.selector().is_some_and(|p| {
            p.skins.options().len() == crate::art::PACKS.len()
                && p.selected_skin()
                    .is_some_and(|o| o.name == "blocks" && p.skins.value() == o.title)
                && p.selected_theme() == Some("blue")
        })
    });
    t.press(Key::Right);
    t.wait();
    t.check(
        "stepping the skin applies the request and links its themes",
        |s| {
            s.selector().is_some_and(|p| {
                p.selected_skin().is_some_and(|o| {
                    o.name != "blocks"
                        && s.applied.as_ref() == Some(&o.name)
                        && s.game.skin().is_some()
                        && p.skins.value() == o.title
                        && if o.themes.is_empty() {
                            !p.themes.enabled
                        } else {
                            p.themes.options() == o.themes
                        }
                })
            })
        },
    );
    let packs = crate::art::PACKS;
    let initial = packs.iter().position(|name| *name == "blocks").unwrap();
    for step in 2..=packs.len() {
        let expected = packs[(initial + step) % packs.len()];
        t.press(Key::Right);
        t.wait();
        t.check(&format!("skin cycle applies {expected}"), move |s| {
            s.error.is_none()
                && s.applied.as_deref() == Some(expected)
                && s.selector().is_some_and(|picker| {
                    picker
                        .selected_skin()
                        .is_some_and(|choice| choice.name == expected && !choice.title.is_empty())
                        && s.game.skin().is_some_and(|pack| {
                            pack.theme_name.as_deref() == picker.selected_theme()
                        })
                })
        });
    }
    t.run(|s| {
        if let Some(id) = s.selector {
            let picker = s.ui_mut().get_mut::<SkinPicker>(id).unwrap();
            if picker.set_selection("no_such_skin", None) {
                s.error = Some("unknown skin accepted".into());
            }
        }
    });
    t.check("unknown skin leaves Blocks selected", |s| {
        s.error.is_none()
            && s.selector().is_some_and(|p| {
                p.selected_skin()
                    .is_some_and(|choice| choice.name == "blocks")
            })
    });
    if let Ok(pack) =
        horizon_ui::skin::SkinPack::load(&crate::art::skin_path("blocks"), &crate::art::Art)
    {
        let themes: Vec<_> = pack.theme_names().map(str::to_owned).collect();
        let initial = themes
            .iter()
            .position(|theme| Some(theme) == pack.theme_name.as_ref());
        t.check("Blocks declares a usual theme and alternatives", {
            let valid = initial.is_some() && themes.len() > 1;
            move |_| valid
        });
        if let Some(initial) = initial {
            t.press(Key::Down);
            for step in 1..=themes.len() {
                let expected = themes[(initial + step) % themes.len()].clone();
                t.press(Key::Right);
                t.wait();
                t.check(&format!("theme cycle applies {expected}"), move |s| {
                    s.error.is_none()
                        && s.selector().and_then(SkinPicker::selected_theme)
                            == Some(expected.as_str())
                        && s.game.skin().and_then(|p| p.theme_name.as_deref())
                            == Some(expected.as_str())
                });
            }
        }
    } else {
        t.check("Blocks theme list loaded", |_| false);
    }
    t.run(|s| {
        match Skin::load_themed(
            &crate::art::skin_path("blocks"),
            &crate::art::Art,
            Some("red"),
        ) {
            Ok(skin) => {
                skin.apply(&mut s.game);
                let theme = s.game.skin().and_then(|pack| pack.theme_name.clone());
                if let Some(id) = s.selector {
                    s.ui_mut()
                        .get_mut::<SkinPicker>(id)
                        .unwrap()
                        .set_selection("blocks", theme.as_deref());
                }
            }
            Err(e) => s.error = Some(e.to_string()),
        }
    });
    t.wait();
    t.check("picker displays a host theme change", |s| {
        s.selector()
            .is_some_and(|p| p.selected_theme() == Some("red") && p.themes.value() == "red")
            && s.game.skin().and_then(|p| p.theme_name.as_deref()) == Some("red")
    });
    t.check("local override stays blue", |s| {
        s.ui().skin().and_then(|p| p.theme_name.as_deref()) == Some("blue")
    });
    UiCheckScene::new(state, t)
}

fn allocation_checks(t: &mut Script<Parts>) {
    use horizon::ui::diagnostics::{PerformanceDetail, PerformanceFace, PerformanceOverlay};
    use std::fmt::Write;
    fn observe(t: &mut Script<Parts>, name: &str, run: impl FnOnce()) {
        if let Some(c) = horizon::measure_thread_allocations(run) {
            t.check(
                &format!("{name}: {} allocations, {} bytes", c.count, c.bytes),
                move |_| c.count == 0 && c.bytes == 0,
            );
        } else {
            t.skip(name, "Requires native --features allocation-counts");
        }
    }
    let mut number = Readout::new("1.00", "");
    let mut words = Readout::new(String::with_capacity(64), "");
    number.set_number(1., 2);
    observe(t, "2000 numeric and text readout updates", || {
        for i in 0..2000 {
            number.set_number(i as f32 * 0.37, 2);
            words.value.clear();
            write!(words.value, "frame {i}").unwrap();
            std::hint::black_box((&number, &words));
        }
    });
    let mut ui = Ui::new();
    let mut overlay = PerformanceOverlay::new();
    match PerformanceFace::load(&mut ui) {
        Err(e) => t.check(&format!("overlay load: {e}"), |_| false),
        Ok(mut face) => {
            use horizon::layout::{Direction, Layout};
            overlay.detail = PerformanceDetail::Full;
            let viewport = Rect::new(0., 0., 1600., 900.);
            if let Err(e) = face.show(&mut ui, &overlay) {
                t.check(&format!("overlay card load: {e}"), |_| false);
                return;
            }
            ui.update(&Default::default(), viewport, 0.016);
            for (height, wanted) in [(300., Direction::Horizontal), (5000., Direction::Vertical)] {
                face.max_height = height;
                if let Err(e) = face.show(&mut ui, &overlay) {
                    t.check(&format!("overlay arrange: {e}"), |_| false);
                    return;
                }
                ui.update(&Default::default(), viewport, 0.016);
                let correct = face.card().and_then(|id| ui.style(id)).is_some_and(
                    |style| matches!(style.layout,Layout::Stack{direction,..} if direction==wanted),
                );
                t.check(
                    &format!("performance columns at max height {height}"),
                    move |_| correct,
                );
            }
            let missing = face.missing().to_owned();
            t.check(
                &format!("performance face bindings, missing {missing:?}"),
                move |_| missing.is_empty(),
            );
            let mut cycle = || -> Result<(), String> {
                overlay.detail = PerformanceDetail::Full;
                face.show(&mut ui, &overlay)?;
                overlay.detail = PerformanceDetail::Compact;
                face.show(&mut ui, &overlay)
            };
            if let Err(e) = (0..3).try_for_each(|_| cycle()) {
                t.check(&format!("overlay warmup: {e}"), |_| false);
                return;
            }
            let mut result = Ok(());
            observe(t, "200 overlay full and compact updates", || {
                result = (0..200).try_for_each(|_| cycle());
            });
            if let Err(e) = result {
                t.check(&format!("overlay refresh: {e}"), |_| false);
            }
        }
    }
}
