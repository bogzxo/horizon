//! Port of C# `Horizon.Testing/Examples/Game/UILayoutsExample.cs` (`ui-layouts`).
//!
//! Loads the reference screen and repeated button templates through the layout runtime.

use super::Rng;
use horizon::prelude::*;
use horizon_input::{MouseButton, Phase};
use horizon_ui::commands::{MenuItemModel, MenuModel};
use horizon_ui::compositor::{UiCompositor, UiFit};
use horizon_ui::layout_script::UiLayout;
use horizon_ui::layout_script::{LayoutOptions, ScriptedLayout};
use horizon_ui::prelude::*;

const SETTINGS_HOR: &str = include_str!("../../../Horizon.Testing/Assets/examples/ui/settings.layout.hor");

const DESIGN_SIZE: Vec2 = Vec2::new(1600.0, 900.0);
const INITIAL_MATES: &[&str] = &["Dave", "Shaz", "Big Tony", "Kev"];
const EVERYBODY: &[&str] = &[
    "Dave",
    "Shaz",
    "Big Tony",
    "Kev",
    "Nan",
    "The Cat",
    "Gaz",
    "Bev",
    "Him Upstairs",
];
const BOB_HEIGHT: f32 = 8.0;
const BOB_SPEED: f32 = 2.0;
const MATE: &str = include_str!("../../../Horizon.Testing/Assets/examples/ui/mate.layout.hor");

pub struct UiLayoutsScene {
    compositor: UiCompositor,
    module_id: horizon_ui::compositor::ModuleId,
    tabs_id: WidgetId,
    volume_id: WidgetId,
    music_id: WidgetId,
    quality_id: WidgetId,
    shake_id: WidgetId,
    mates_grid_id: WidgetId,
    hud_id: WidgetId,
    hud_health_id: WidgetId,
    status_id: WidgetId,
    ctx_menu_id: WidgetId,
    mate_ids: Vec<WidgetId>,
    mates: Vec<String>,
    selected_mate: Option<String>,
    stretch: bool,
    show_frame: bool,
    elapsed: f32,
    rng: Rng,
    layout: UiLayout,
    items: Vec<UiLayout>,
    hud_origin: Vec2,
    load_error: Option<String>,
}

/// The parts of the settings screen the scene drives, by the names of `settings.layout.hor`.
struct Parts {
    tabs_id: WidgetId,
    volume_id: WidgetId,
    music_id: WidgetId,
    quality_id: WidgetId,
    shake_id: WidgetId,
    mates_grid_id: WidgetId,
    hud_id: WidgetId,
    hud_health_id: WidgetId,
    status_id: WidgetId,
}

impl UiLayoutsScene {
    /// The screen as the layout file `settings.layout.hor` makes it, the way the C# example loads it. `Err` says why not.
    fn from_hor(ui: &mut Ui) -> Result<(Parts, UiLayout), String> {
        let layout =
            ScriptedLayout::load(ui, SETTINGS_HOR, "settings.layout.hor", LayoutOptions::default())?;
        let part = |name: &str| {
            layout
                .get(name)
                .ok_or_else(|| format!("settings.layout.hor has no `{name}`"))
        };
        Ok((
            Parts {
                tabs_id: part("tabs")?,
                volume_id: part("volume")?,
                music_id: part("music")?,
                quality_id: part("quality")?,
                shake_id: part("shake")?,
                mates_grid_id: part("mates")?,
                hud_id: part("hud")?,
                hud_health_id: part("hud_health")?,
                status_id: part("status")?,
            },
            layout.layout().clone(),
        ))
    }

    pub fn new(seed: u64) -> Result<Self, String> {
        let mut compositor = UiCompositor::new();
        let module_id = compositor.create_named("settings");
        let mut ui = Ui::new();
        let (parts, layout) = Self::from_hor(&mut ui)?;
        let Parts {
            tabs_id,
            volume_id,
            music_id,
            quality_id,
            shake_id,
            mates_grid_id,
            hud_id,
            hud_health_id,
            status_id,
        } = parts;

        let mates: Vec<String> = INITIAL_MATES.iter().map(|s| (*s).to_owned()).collect();
        let hud_origin = ui
            .style(hud_id)
            .ok_or("settings.layout.hor HUD has no style")?
            .position;
        let mut items = Vec::new();
        let mate_ids = bind_mates(&mut ui, &layout, mates_grid_id, &mates, &mut items)?;
        // Mate context menu matching C# Invite / Mute / Block
        let ctx_menu_id = ui.add(ContextMenu::new(mate_menu_model()));
        ui.set_z(ctx_menu_id, 50);

        horizon_ui::panels::sync_tab_pages(&mut ui, tabs_id);

        if let Some(module) = compositor.module_mut(module_id) {
            module.ui = ui;
            module.design_size = Some(DESIGN_SIZE);
            module.fit = UiFit::Contain;
            module.frame_color = Some(Color::rgba(0.35, 0.72, 1.0, 0.6));
        }

        let rng = Rng::new(seed ^ 0xA107_5501);
        let mut scene = Self {
            compositor,
            module_id,
            tabs_id,
            volume_id,
            music_id,
            quality_id,
            shake_id,
            mates_grid_id,
            hud_id,
            hud_health_id,
            status_id,
            ctx_menu_id,
            mate_ids,
            mates,
            selected_mate: None,
            stretch: false,
            show_frame: true,
            elapsed: 0.0,
            rng,
            layout,
            items,
            hud_origin,
            load_error: None,
        };
        scene.refresh_status();
        Ok(scene)
    }

    pub fn update(&mut self, input: &InputState, viewport: Rect, dt: f32, ui_cache: bool) {
        self.elapsed += dt;

        // Keyboard shortcuts: Q/E tabs, F frame outline, S Contain/Stretch, +/- mates
        let mut tab_delta = 0isize;
        if input.pressed(Key::Q) {
            tab_delta -= 1;
        }
        if input.pressed(Key::E) {
            tab_delta += 1;
        }
        if input.pressed(Key::F) {
            self.show_frame = !self.show_frame;
        }
        if input.pressed(Key::S) {
            self.stretch = !self.stretch;
        }
        let add_mate_key = input.pressed(Key::Equal) || input.pressed(Key::KeypadAdd);
        let rem_mate_key = input.pressed(Key::Minus) || input.pressed(Key::KeypadSubtract);

        let right_click_local = input.events().iter().find_map(|ev| match &ev.event {
            InputEvent::Pointer(p) if p.phase == Phase::Down && p.button == MouseButton::Right => {
                self.compositor.to_local(self.module_id, p.position)
            }
            _ => None,
        });

        let mut actions = Vec::new();
        let mut clicked_mate: Option<String> = None;

        if let Some(module) = self.compositor.module_mut(self.module_id) {
            if !ui_cache {
                module.ui.invalidate();
            }
            module.fit = if self.stretch {
                UiFit::Stretch
            } else {
                UiFit::Contain
            };
            module.frame_color = self.show_frame.then_some(Color::rgba(0.35, 0.72, 1.0, 0.6));

            // Bobbing HUD in design coordinates
            let bob = (self.elapsed * BOB_SPEED).sin() * BOB_HEIGHT;
            if let Some(style) = module.ui.style_mut(self.hud_id) {
                style.position = self.hud_origin + vec2(0., bob);
            }

            if tab_delta != 0 {
                if let Some(tabs) = module.ui.get_mut::<TabPanel>(self.tabs_id) {
                    if tab_delta > 0 {
                        let _ = tabs.next();
                    } else {
                        let _ = tabs.previous();
                    }
                }
            }
            horizon_ui::panels::sync_tab_pages(&mut module.ui, self.tabs_id);

            // Check right-click on mate card
            if let Some(local) = right_click_local {
                let hit = self.mate_ids.iter().enumerate().find_map(|(idx, id)| {
                    let b = module.ui.bounds(*id)?;
                    b.contains(local).then(|| self.mates[idx].clone())
                });
                if let Some(name) = hit {
                    self.selected_mate = Some(name);
                    if let Some(menu) = module.ui.get_mut::<ContextMenu>(self.ctx_menu_id) {
                        menu.open_at(local.x, local.y);
                    }
                }
            }

            for (id, action) in module.ui.drain_actions() {
                actions.push((id, action));
            }
            for (id, action) in &actions {
                if let Some(pos) = self.mate_ids.iter().position(|m| m == id) {
                    if matches!(action, Action::Pressed) {
                        clicked_mate = Some(self.mates[pos].clone());
                    }
                } else if *id == self.ctx_menu_id {
                    if let Action::Command(cmd) = action {
                        let mate = self.selected_mate.as_deref().unwrap_or("mate");
                        let verb = match *cmd {
                            1 => "Invited",
                            2 => "Muted",
                            3 => "Blocked",
                            _ => "Updated",
                        };
                        if let Some(lbl) = module.ui.get_mut::<Label>(self.status_id) {
                            lbl.set_text(format!("{verb} {mate}"));
                        }
                    }
                }
            }
        }

        if add_mate_key {
            self.add_mate();
        }
        if rem_mate_key {
            self.remove_mate();
        }
        if let Some(name) = clicked_mate {
            if let Some(module) = self.compositor.module_mut(self.module_id) {
                if let Some(lbl) = module.ui.get_mut::<Label>(self.status_id) {
                    lbl.set_text(format!("Selected mate: {name}"));
                }
            }
        } else if !actions.is_empty() {
            self.refresh_status();
        }

        self.compositor.update(input, viewport, dt);
    }

    fn add_mate(&mut self) {
        let pick = EVERYBODY
            .iter()
            .find(|name| !self.mates.iter().any(|m| m == *name))
            .copied()
            .unwrap_or_else(|| EVERYBODY[self.rng.next_usize(EVERYBODY.len())]);
        self.mates.push(pick.to_owned());
        self.rebuild_mates();
        self.refresh_status();
    }

    fn remove_mate(&mut self) {
        if !self.mates.is_empty() {
            self.mates.pop();
            self.rebuild_mates();
            self.refresh_status();
        }
    }

    fn rebuild_mates(&mut self) {
        let Some(module) = self.compositor.module_mut(self.module_id) else {
            return;
        };
        match bind_mates(
            &mut module.ui,
            &self.layout,
            self.mates_grid_id,
            &self.mates,
            &mut self.items,
        ) {
            Ok(ids) => {
                self.mate_ids = ids;
                self.load_error = None;
            }
            Err(e) => {
                self.load_error = Some(e);
            }
        }
        module.ui.invalidate();
    }

    fn refresh_status(&mut self) {
        let Some(module) = self.compositor.module_mut(self.module_id) else {
            return;
        };
        let vol = module
            .ui
            .get::<Selector>(self.volume_id)
            .map(|s| s.value().to_owned())
            .unwrap_or_default();
        let music = module
            .ui
            .get::<Toggle>(self.music_id)
            .map(|t| if t.on { "on" } else { "off" })
            .unwrap_or("?");
        let qual = module
            .ui
            .get::<Selector>(self.quality_id)
            .map(|s| s.value().to_owned())
            .unwrap_or_default();
        let shake = module
            .ui
            .get::<Toggle>(self.shake_id)
            .map(|t| if t.on { "on" } else { "off" })
            .unwrap_or("?");
        let fit = if self.stretch { "Stretch" } else { "Contain" };
        let frame = if self.show_frame { "on" } else { "off" };
        if let Some(hp) = module.ui.get_mut::<ProgressBar>(self.hud_health_id) {
            hp.value = match qual.as_str() {
                "Potato" => 0.45,
                "Lovely" => 0.95,
                _ => 0.70,
            };
        }
        let msg = format!(
            "vol={vol} music={music} qual={qual} shake={shake} | mates={} | fit={fit}(S) frame={frame}(F)",
            self.mates.len()
        );
        if let Some(lbl) = module.ui.get_mut::<Label>(self.status_id) {
            lbl.set_text(msg);
        }
    }

    pub fn render_ui(&mut self, frame: &mut Frame) {
        self.compositor.draw(&mut frame.ui_canvas);
    }

    pub fn draw_hud(&self, canvas: &mut Canvas, font: &Font, viewport: Rect, ui_cache: bool) {
        if let Some(error) = &self.load_error {
            let _ = canvas.text(
                font,
                &format!("mate.layout.hor failed to bind: {error}"),
                Vec2::new(16.0, viewport.bottom() - 48.0),
                12.0,
                Color::rgb(1.0, 0.75, 0.4),
            );
        }
        let fit = if self.stretch { "stretch" } else { "contain" };
        let info = format!(
            "ui-layouts [C# UILayoutsExample / settings.layout.hor + mate.layout.hor] | fit: {fit} (S) | frame: {} (F) | mates: {} (+/-) | ui-cache: {}",
            if self.show_frame { "on" } else { "off" },
            self.mates.len(),
            if ui_cache { "on" } else { "off" }
        );
        let _ = canvas.text(
            font,
            &info,
            Vec2::new(16.0, viewport.bottom() - 28.0),
            13.0,
            Color::rgba(0.84, 0.90, 0.98, 0.9),
        );
    }
}

fn mate_menu_model() -> MenuModel {
    let mut m = MenuModel::new("Mate");
    m.add_item(MenuItemModel::action(1, "Invite"));
    m.add_item(MenuItemModel::action(2, "Mute"));
    m.add_separator();
    m.add_item(MenuItemModel::action(3, "Block"));
    m
}

fn bind_mates(
    ui: &mut Ui,
    layout: &UiLayout,
    parent: WidgetId,
    mates: &[String],
    items: &mut Vec<UiLayout>,
) -> Result<Vec<WidgetId>, String> {
    layout.bind(ui, parent, mates, MATE, None, items, |_, _, _, _| {})?;
    items
        .iter()
        .zip(mates)
        .map(|(row, name)| {
            let id = row.get("mate").ok_or("mate.layout.hor has no mate")?;
            ui.get_mut::<Button>(id)
                .ok_or("mate.layout.hor mate is not a button")?
                .label
                .clone_from(name);
            Ok(id)
        })
        .collect()
}
