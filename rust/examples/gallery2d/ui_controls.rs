//! Port of C# `Horizon.Testing/Examples/Game/UIControlsExample.cs` (`ui-controls`).
//!
//! Loads the reference screen and repeated button templates through the layout runtime.

use horizon::prelude::*;
use horizon_input::{MouseButton, Phase};
use horizon_ui::commands::{MenuItemModel, MenuModel};
use horizon_ui::compositor::{UiCompositor, UiFit};
use horizon_ui::dialogs::color_to_hex;
use horizon_ui::keyboard::dispatch_to_ui_target;
use horizon_ui::layout_script::UiLayout;
use horizon_ui::layout_script::{LayoutOptions, ScriptedLayout};
use horizon_ui::prelude::*;

const GALLERY_HOR: &str = include_str!("../../../Horizon.Testing/Assets/examples/ui/gallery.layout.hor");

const DESIGN_SIZE: Vec2 = Vec2::new(1600.0, 900.0);
const DEFAULT_ROWS: usize = 14;

pub struct UiControlsScene {
    compositor: UiCompositor,
    module_id: horizon_ui::compositor::ModuleId,
    tabs_id: WidgetId,
    // Pick tab
    fruit_id: WidgetId,
    difficulty_id: WidgetId,
    volume_id: WidgetId,
    volume_bar_id: WidgetId,
    lives_id: WidgetId,
    music_id: WidgetId,
    // Colour tab
    swatch_id: WidgetId,
    paint_id: WidgetId,
    // Lists tab
    stage_id: WidgetId,

    row_ids: Vec<WidgetId>,
    cell_ids: Vec<WidgetId>,
    // Text tab
    player_name_id: WidgetId,
    clan_id: WidgetId,
    osk_id: WidgetId,
    // Ask tab
    question_id: WidgetId,
    menu_id: WidgetId,
    dialog_id: Option<WidgetId>,
    ctx_menu_id: WidgetId,
    status_id: WidgetId,
    row_count: usize,
}

/// The parts of the screen the scene drives, by the names of `gallery.layout.hor`.
struct Parts {
    panel_status: WidgetId,
    tabs_id: WidgetId,
    fruit_id: WidgetId,
    difficulty_id: WidgetId,
    volume_id: WidgetId,
    volume_bar_id: WidgetId,
    lives_id: WidgetId,
    music_id: WidgetId,
    swatch_id: WidgetId,
    paint_id: WidgetId,
    stage_id: WidgetId,
    /// Where the rows of the scroll panel go.
    rows_parent: WidgetId,
    cell_ids: Vec<WidgetId>,
    player_name_id: WidgetId,
    clan_id: WidgetId,
    /// Where the on screen keyboard goes.
    keys_parent: WidgetId,
    hover_id: WidgetId,
    question_id: WidgetId,
    menu_id: WidgetId,
}

impl UiControlsScene {
    /// The screen as the layout file `gallery.layout.hor` makes it, the way the C# example loads it. `Err` says why not.
    fn from_hor(ui: &mut Ui) -> Result<(Parts, UiLayout), String> {
        let layout =
            ScriptedLayout::load(ui, GALLERY_HOR, "gallery.layout.hor", LayoutOptions::default())?;
        let part = |name: &str| {
            layout
                .get(name)
                .ok_or_else(|| format!("gallery.layout.hor has no `{name}`"))
        };
        let cell_ids = (1..=6)
            .map(|n| part(&format!("cell_{n}")))
            .collect::<Result<Vec<_>, _>>()?;
        Ok((
            Parts {
                panel_status: part("status")?,
                tabs_id: part("tabs")?,
                fruit_id: part("fruit")?,
                difficulty_id: part("difficulty")?,
                volume_id: part("volume")?,
                volume_bar_id: part("volume_bar")?,
                lives_id: part("lives")?,
                music_id: part("music")?,
                swatch_id: part("swatch")?,
                paint_id: part("paint")?,
                stage_id: part("stage")?,
                rows_parent: part("rows")?,
                cell_ids,
                player_name_id: part("player_name")?,
                clan_id: part("clan")?,
                keys_parent: part("keys")?,
                hover_id: part("hover")?,
                question_id: part("question")?,
                menu_id: part("menu")?,
            },
            layout.layout().clone(),
        ))
    }

    pub fn new(row_override: Option<usize>) -> Result<Self, String> {
        let mut compositor = UiCompositor::new();
        let module_id = compositor.create_named("gallery");
        let mut ui = Ui::new();
        let row_count = row_override.unwrap_or(DEFAULT_ROWS).clamp(4, 256);
        let (parts, layout) = Self::from_hor(&mut ui)?;
        let Parts {
            panel_status: status_id,
            tabs_id,
            fruit_id,
            difficulty_id,
            volume_id,
            volume_bar_id,
            lives_id,
            music_id,
            swatch_id,
            paint_id,
            stage_id,
            rows_parent,
            cell_ids,
            player_name_id,
            clan_id,
            keys_parent,
            hover_id,
            question_id,
            menu_id,
        } = parts;

        let template = include_str!("../../../Horizon.Testing/Assets/examples/ui/gallery_row.layout.hor");
        let mut row_ids = Vec::with_capacity(row_count);
        for (i, item) in layout
            .populate(&mut ui, rows_parent, template, row_count, None)?
            .into_iter()
            .enumerate()
        {
            let id = item.get("row").ok_or("gallery_row.layout.hor has no row")?;
            ui.get_mut::<Button>(id)
                .ok_or("gallery_row.layout.hor row is not a button")?
                .label = format!("Row {:02}", i + 1);
            row_ids.push(id);
        }
        let scroll_id = layout.get("scroll").ok_or("gallery.layout.hor has no scroll")?;
        ui.get_mut::<ScrollPanel>(scroll_id)
            .ok_or("gallery.layout.hor scroll is not a scroll panel")?
            .set_content_height(row_count as f32 * 36. + 8.);
        // The on screen keyboard goes under the text boxes, and types into the first one
        let mut osk = OnScreenKeyboard::new();
        osk.steal_focus = false;
        let osk_id = ui.add_child(keys_parent, osk);
        ui.set_style(osk_id, fixed_size(660.0, 220.0));

        let ctx_menu_id = ui.add(ContextMenu::new(ask_menu_model()));
        ui.set_z(ctx_menu_id, 50);

        horizon_ui::panels::sync_tab_pages(&mut ui, tabs_id);

        if let Some(module) = compositor.module_mut(module_id) {
            module.ui = ui;
            module.design_size = Some(DESIGN_SIZE);
            module.fit = UiFit::Contain;
        }
        // What rests under the pointer for a moment gets its tooltip from the compositor, the C# `Tooltip`
        compositor.set_tooltip(
            module_id,
            hover_id,
            "A tooltip. Anything can have one, it comes up when the pointer has been still on it for a moment.",
        );

        Ok(Self {
            compositor,
            module_id,
            tabs_id,
            fruit_id,
            difficulty_id,
            volume_id,
            volume_bar_id,
            lives_id,
            music_id,
            swatch_id,
            paint_id,
            stage_id,
            row_ids,
            cell_ids,
            player_name_id,
            clan_id,
            osk_id,
            question_id,
            menu_id,
            dialog_id: None,
            ctx_menu_id,
            status_id,
            row_count,
        })
    }

    pub fn update(&mut self, input: &InputState, viewport: Rect, dt: f32, ui_cache: bool) {
        let typing_in_textbox = self
            .compositor
            .module(self.module_id)
            .and_then(|m| m.ui.focused())
            .is_some_and(|f| f == self.player_name_id || f == self.clan_id);

        let mut tab_delta = 0isize;
        if !typing_in_textbox {
            if input.pressed(Key::Q) {
                tab_delta -= 1;
            }
            if input.pressed(Key::E) {
                tab_delta += 1;
            }
        }

        let right_click_local = input.events().iter().find_map(|ev| match &ev.event {
            InputEvent::Pointer(p) if p.phase == Phase::Down && p.button == MouseButton::Right => {
                self.compositor.to_local(self.module_id, p.position)
            }
            _ => None,
        });

        let mut status_update: Option<String> = None;
        let mut open_dialog = false;

        if let Some(module) = self.compositor.module_mut(self.module_id) {
            if !ui_cache {
                module.ui.invalidate();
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

            // Sync Slider -> ProgressBar & ColorPicker -> Swatch
            let slider_val = module
                .ui
                .get::<Slider>(self.volume_id)
                .map(|s| s.value)
                .unwrap_or(40.0);
            if let Some(bar) = module.ui.get_mut::<ProgressBar>(self.volume_bar_id) {
                bar.value = (slider_val / 100.0).clamp(0.0, 1.0);
                bar.label = Some(format!("{:.0}%", slider_val));
            }
            let picked = module
                .ui
                .get::<ColorPicker>(self.paint_id)
                .map(|p| p.color());
            if let Some(c) = picked {
                if let Some(swatch) = module.ui.get_mut::<Panel>(self.swatch_id) {
                    swatch.color = Some(c);
                }
            }

            // Route OnScreenKeyboard virtual keys to active textbox (default player_name)
            let osk_events = module
                .ui
                .get_mut::<OnScreenKeyboard>(self.osk_id)
                .map(|k| k.drain_events())
                .unwrap_or_default();
            if !osk_events.is_empty() {
                let target = match module.ui.focused() {
                    Some(id) if id == self.clan_id => self.clan_id,
                    _ => self.player_name_id,
                };
                let _ = dispatch_to_ui_target::<TextBox>(&mut module.ui, target, &osk_events);
            }

            // Right click on Ask->menu button
            if let Some(local) = right_click_local {
                if module
                    .ui
                    .bounds(self.menu_id)
                    .is_some_and(|b| b.contains(local))
                {
                    if let Some(menu) = module.ui.get_mut::<ContextMenu>(self.ctx_menu_id) {
                        menu.open_at(local.x, local.y);
                    }
                }
            }

            // Drain actions
            let drained: Vec<_> = module.ui.drain_actions().collect();
            for (id, action) in drained {
                if id == self.fruit_id {
                    if let Some(dd) = module.ui.get::<Dropdown<String>>(self.fruit_id) {
                        if let Some(item) = dd.selected_item() {
                            status_update = Some(format!("Fruit: {item}"));
                        }
                    }
                } else if id == self.difficulty_id {
                    if let Some(s) = module.ui.get::<Selector>(self.difficulty_id) {
                        status_update = Some(format!("Difficulty: {}", s.value()));
                    }
                } else if id == self.volume_id {
                    status_update = Some(format!("Volume: {slider_val:.0}%"));
                } else if id == self.lives_id {
                    if let Some(n) = module.ui.get::<NumericBox>(self.lives_id) {
                        status_update = Some(format!("Lives: {}", n.value));
                    }
                } else if id == self.music_id {
                    if let Some(t) = module.ui.get::<Toggle>(self.music_id) {
                        status_update = Some(format!("Music: {}", if t.on { "on" } else { "off" }));
                    }
                } else if id == self.paint_id {
                    if let Some(c) = picked {
                        status_update = Some(format!("Colour: {}", color_to_hex(c)));
                    }
                } else if id == self.stage_id {
                    if let Some(lb) = module.ui.get::<ListBox<String>>(self.stage_id) {
                        if let Some(&idx) = lb.selected_indices().first() {
                            if let Some(item) = lb.items().get(idx) {
                                status_update = Some(format!("Stage: {item}"));
                            }
                        }
                    }
                } else if let Some(pos) = self.row_ids.iter().position(|r| *r == id) {
                    if matches!(action, Action::Pressed) {
                        status_update = Some(format!("Row {:02} clicked", pos + 1));
                    }
                } else if let Some(pos) = self.cell_ids.iter().position(|c| *c == id) {
                    if matches!(action, Action::Pressed) {
                        status_update = Some(format!("Grid cell {} clicked", pos + 1));
                    }
                } else if id == self.player_name_id || id == self.clan_id {
                    if let Some(tb) = module.ui.get::<TextBox>(id) {
                        status_update = Some(format!("Text: \"{}\"", tb.text()));
                    }
                } else if id == self.question_id && matches!(action, Action::Pressed) {
                    open_dialog = true;
                } else if id == self.ctx_menu_id {
                    if let Action::Command(cmd) = action {
                        status_update = Some(match cmd {
                            1 => "Menu: Copy".to_owned(),
                            2 => "Menu: Duplicate".to_owned(),
                            3 => "Menu: Reset".to_owned(),
                            _ => "Menu action".to_owned(),
                        });
                    }
                } else if Some(id) == self.dialog_id {
                    let answer = module
                        .ui
                        .get::<Dialog>(id)
                        .and_then(|d| d.outcome().map(|o| format!("{o:?}")))
                        .unwrap_or_else(|| format!("{action:?}"));
                    status_update = Some(format!("Dialog outcome: {answer}"));
                    if module.ui.get::<Dialog>(id).is_some_and(|d| !d.is_open()) {
                        module.ui.remove(id);
                        self.dialog_id = None;
                    }
                }
            }

            if open_dialog && self.dialog_id.is_none() {
                let d = Dialog::confirm(
                    "Ask me something",
                    "Confirm applying gallery preset?",
                    "Sure",
                    "Cancel",
                )
                .with_mode(DialogMode::Modal);
                let did = module.ui.add(d);
                module.ui.set_modal(did, true);
                module.ui.set_z(did, 80);
                self.dialog_id = Some(did);
            }

            if let Some(msg) = status_update {
                if let Some(lbl) = module.ui.get_mut::<Label>(self.status_id) {
                    lbl.set_text(msg);
                }
            }
        }

        self.compositor.update(input, viewport, dt);
    }

    pub fn needs_redraw(&self) -> bool {
        self.compositor.needs_redraw()
    }

    pub fn render_ui(&mut self, frame: &mut Frame) {
        self.compositor.draw(&mut frame.ui_canvas);
    }

    pub fn draw_hud(&self, canvas: &mut Canvas, font: &Font, viewport: Rect, ui_cache: bool) {
        let info = format!(
            "ui-controls [C# UIControlsExample / gallery.layout.hor] | scroll rows: {} | Q/E tabs | ui-cache: {}",
            self.row_count,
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

fn ask_menu_model() -> MenuModel {
    let mut m = MenuModel::new("Actions");
    m.add_item(MenuItemModel::action(1, "Copy"));
    m.add_item(MenuItemModel::action(2, "Duplicate"));
    m.add_separator();
    m.add_item(MenuItemModel::action(3, "Reset"));
    m
}

fn fixed_size(w: f32, h: f32) -> Style {
    Style {
        size: Vec2::new(w, h),
        min: Vec2::new(w, h),
        max: Vec2::new(w, h),
        ..Style::default()
    }
}
