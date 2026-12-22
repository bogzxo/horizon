//! UISkinsCheck.cs. Reuse one panel while changing its pack and theme.
use crate::{
    GalleryScene,
    harness::Script,
    ui_check::{CheckState, UiCheckScene},
};
use horizon::{
    layout::Style,
    prelude::*,
    ui::{
        Action, WidgetId,
        compositor::{ModuleId, UiCompositor},
        controls::{Button, Slider},
        skin::{Skin, SkinPack, SkinState},
    },
};

const WANTED: &[&str] = &[
    "button",
    "button_hover",
    "button_pressed",
    "button_flat",
    "button_flat_hover",
    "button_outline",
    "panel",
    "panel_window",
    "check_on",
    "check_off",
    "slider_knob",
    "bar_frame",
    "bar_fill",
    "key",
    "selector",
    "arrow_up",
    "arrow_down",
    "arrow_left",
    "arrow_right",
    "heart",
    "xbox_a",
    "ps_cross",
    "key_w",
    "mouse_left",
];
const ICONS: &[&str] = &[
    "pad_a",
    "pad_b",
    "dpad",
    "heart",
    "star",
    "check",
    "lock",
    "up",
    "mouse_left",
];
const SIZED: &[&str] = &[
    "up",
    "down",
    "left",
    "right",
    "stick_up",
    "stick_left",
    "mouse_left",
    "mouse_right",
    "pad_a",
    "heart",
    "dpad",
];
struct Skins {
    compositor: UiCompositor,
    module: ModuleId,
    button: WidgetId,
    controls: Vec<WidgetId>,
    panel: WidgetId,
    pressed: usize,
    loaded: bool,
    status: String,
}
impl CheckState for Skins {
    fn compositor(&mut self) -> &mut UiCompositor {
        &mut self.compositor
    }
    fn after_update(&mut self, _: f32) {
        for (m, id, a) in self.compositor.drain_actions() {
            if m == self.module && id == self.button && matches!(a, Action::Pressed) {
                self.pressed += 1;
            }
        }
    }
    fn status(&self) -> String {
        self.status.clone()
    }
}
impl Skins {
    fn art_issues(&self, dimensions: bool) -> Vec<String> {
        let ui = &self.compositor.module(self.module).unwrap().ui;
        let (Some(pack), Some(renderer)) = (ui.skin(), ui.skin_renderer()) else {
            return vec!["missing skin renderer".into()];
        };
        let mut issues = Vec::new();
        let icon = |name: &'static str| renderer.icon(pack, name, "");
        if dimensions {
            for &name in SIZED {
                if let (Some(sprite), Some(&line)) = (
                    icon(name),
                    pack.icon_heights.get(pack.resolve_icon(name, "")),
                ) && line > 0.
                    && sprite.source.height / line > 1.35
                {
                    issues.push(format!(
                        "{name} spans {:.2} lines",
                        sprite.source.height / line
                    ));
                }
            }
        } else if pack.sheet.is_some() {
            for &name in WANTED {
                if renderer
                    .resolve_pack_name(pack, name, SkinState::Normal)
                    .is_none()
                {
                    issues.push(name.to_owned());
                }
            }
            for &name in ICONS {
                if icon(name).is_none() {
                    issues.push(format!("icon {name}"));
                }
            }
        }
        issues
    }
    fn button_center(&self) -> Option<Vec2> {
        let m = self.compositor.module(self.module)?;
        Some(m.to_screen(m.ui.bounds(self.button)?.center()))
    }
}
pub fn scene() -> impl GalleryScene {
    let mut compositor = UiCompositor::new();
    compositor.design_size = Some(vec2(1600., 900.));
    let module = compositor.create_named("skins");
    let ui = &mut compositor.module_mut(module).unwrap().ui;
    use horizon::ui::{
        controls::{Label, ProgressBar, TextBox},
        lists::dropdown_strings,
        panels::Panel,
        pickers::Selector,
    };
    let panel = ui.add(Panel::new());
    ui.set_style(
        panel,
        Style {
            size: vec2(520., 660.),
            anchor: Origin::Center,
            pivot: Some(Origin::Center),
            ..Default::default()
        },
    );
    let button = ui.add_child(panel, Button::new("Try this skin"));
    let slider = ui.add_child(panel, Slider::new(0., 1., 0.4));
    let controls = vec![
        ui.add_child(
            panel,
            Label::new("[icon:pad_a] jump   [icon:key_w] walk   [icon:heart] lives"),
        ),
        ui.add_child(
            panel,
            Label::new("[icon:up][icon:down][icon:left][icon:right] move   [icon:mouse_left] fire"),
        ),
        button,
        slider,
        ui.add_child(panel, ProgressBar::new(0.6)),
        ui.add_child(panel, TextBox::new("something typed")),
        ui.add_child(panel, Selector::new(["one", "two", "three"])),
        ui.add_child(panel, dropdown_strings(["first", "second"])),
    ];
    for (i, &id) in controls.iter().enumerate() {
        let y = (i as f32 - 3.5) * 74.;
        ui.set_style(
            id,
            Style {
                size: vec2(420., 54.),
                anchor: Origin::Center,
                pivot: Some(Origin::Center),
                position: vec2(0., y),
                ..Default::default()
            },
        );
    }
    let mut script = Script::<Skins>::new("UI skins");
    let fs = crate::art::Art;
    for name in [
        "adventure",
        "dead_revolver",
        "dragon",
        "flat",
        "ink",
        "kenney",
        "retro_windows",
        "scifi",
    ] {
        let path = format!("Assets/uix/{name}/skin.hor");
        let pack = match SkinPack::load(&path, &fs) {
            Ok(p) => p,
            Err(e) => {
                script.check(&format!("{name} could not load: {e}"), |_| false);
                continue;
            }
        };
        let metadata = pack.name.as_deref().is_some_and(|n| !n.trim().is_empty())
            && (pack.themes.is_empty()
                || pack
                    .theme_name
                    .as_ref()
                    .is_some_and(|theme| pack.themes.contains_key(theme)));
        script.check(
            &format!("{name} has a title and valid default theme"),
            move |_| metadata,
        );
        let mut themes: Vec<_> = pack.theme_names().map(str::to_owned).collect();
        if let Some(default) = pack.theme_name {
            if !themes.contains(&default) {
                themes.push(default);
            }
        }
        let has_themes = !themes.is_empty();
        script.check(&format!("{name} declares a theme"), move |_| has_themes);
        for theme in themes {
            let what = format!("{name} / {theme}");
            let path = path.clone();
            let label = what.clone();
            script.run(move |s| {
                s.pressed = 0;
                s.loaded = false;
                match Skin::load_themed(&path, &crate::art::Art, Some(&theme)) {
                    Ok(skin) => {
                        let ui = &mut s.compositor.module_mut(s.module).unwrap().ui;
                        skin.apply(ui);
                        s.loaded = ui
                            .skin()
                            .is_some_and(|p| p.theme_name.as_deref() == Some(theme.as_str()));
                        s.status = label;
                    }
                    Err(e) => {
                        s.status = format!("{label}  {e}");
                        eprintln!("{}", s.status);
                    }
                }
            });
            script.wait();
            script.check(&format!("{what} selected"), |s| s.loaded);
            for (label, dimensions) in [
                ("regions and icon bindings", false),
                ("icons fit 1.35 lines", true),
            ] {
                script.check(&format!("{what} {label}"), move |s| {
                    let issues = s.art_issues(dimensions);
                    if !issues.is_empty() {
                        eprintln!("{} {label}: {}", s.status, issues.join(", "));
                    }
                    s.loaded && issues.is_empty()
                });
            }
            script.check(
                &format!("{what} resolves button art or a colour palette"),
                |s| {
                    let ui = &s.compositor.module(s.module).unwrap().ui;
                    s.loaded
                        && ui.skin().is_some_and(|p| {
                            if p.sheet.is_some() {
                                ui.skin_renderer().is_some_and(|r| {
                                    [SkinState::Normal, SkinState::Hover, SkinState::Pressed]
                                        .iter()
                                        .all(|&state| r.resolve("button", state).is_some())
                                })
                            } else {
                                !p.tokens.colors.is_empty()
                            }
                        })
                },
            );
            script.check(&format!("{what} has nonempty controls"), |s| {
                let ui = &s.compositor.module(s.module).unwrap().ui;
                let Some(panel) = ui.bounds(s.panel) else {
                    return false;
                };
                s.loaded
                    && panel.width < 1600.
                    && s.controls.iter().all(|&id| {
                        ui.bounds(id).is_some_and(|b| {
                            b.width > 8.
                                && b.height > 8.
                                && b.x >= panel.x
                                && b.y >= panel.y
                                && b.right() <= panel.right()
                                && b.bottom() <= panel.bottom()
                        })
                    })
            });
            script.check(&format!("{what} text stands out against the panel"), |s| {
                let theme = s.compositor.module(s.module).unwrap().ui.theme;
                let light = |c: Color| 0.299 * c.r + 0.587 * c.g + 0.114 * c.b;
                s.loaded && (light(theme.text) - light(theme.surface)).abs() > 0.25
            });
            script.click(|s| s.button_center().unwrap_or(Vec2::splat(-500.)));
            script.check(
                &format!("{what} button responds at its drawn position"),
                |s| s.loaded && s.pressed == 1,
            );
        }
    }
    UiCheckScene::new(
        Skins {
            compositor,
            module,
            button,
            controls,
            panel,
            pressed: 0,
            loaded: false,
            status: String::new(),
        },
        script,
    )
}
