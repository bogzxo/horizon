//! Port of `Horizon.Testing/Host/TestSelectorScene.cs`: the menu you land on.
//!
//! Every example down the left, simplest first under the heading of its level, and on the right whatever there is to
//! say about the one you are on: what it shows, the parts of the engine it is about, where its code is and how to
//! start straight in it. The mouse works, and so do the arrow keys (the UI's focus navigator walks the rows by where
//! they are). It is a UI and nothing else, built from `horizon_ui` widgets in a `1600 x 900` design that is fitted to
//! whatever window it is shown in.

use horizon::graphics_menu::{GraphicsMenu, GraphicsOptions, GraphicsRequest, GraphicsState};
use horizon::prelude::*;
use horizon_ui::compositor::{ModuleId, UiCompositor, UiFit};
use horizon_ui::look::Variant;
use horizon_ui::prelude::*;
use horizon_ui::theme::SurfaceRole;

use crate::catalog::{self, Level, TestDef};

const DESIGN_SIZE: Vec2 = Vec2::new(1600.0, 900.0);
const LIST_WIDTH: f32 = 560.0;
const DETAILS_WIDTH: f32 = 720.0;
const BODY_HEIGHT: f32 = 640.0;
const ROW_HEIGHT: f32 = 42.0;
const ROW_SPACING: f32 = 6.0;
const HEADING_HEIGHT: f32 = 48.0;
const BLURB_HEIGHT: f32 = 22.0;
const WRAP_COLUMNS: usize = 78;

/// What the selector asks the host to do.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Request {
    /// Start the example or check at this index of the catalog.
    Start(usize),
    /// Every check one after the other, the same as `--checks` (the button for a machine with no command line).
    RunChecks,
}

pub struct SelectorScene {
    compositor: UiCompositor,
    module: ModuleId,
    tests: Vec<TestDef>,
    rows: Vec<(WidgetId, usize)>,
    run_button: WidgetId,
    graphics_button: WidgetId,
    graphics: Option<GraphicsMenu>,
    startup: Option<horizon::presentation::RenderScaleChoice>,
    graphics_applied: bool,
    run_checks_button: Option<WidgetId>,
    where_label: WidgetId,
    name_label: WidgetId,
    summary_label: WidgetId,
    shows_label: WidgetId,
    source_label: WidgetId,
    csharp_label: WidgetId,
    command_label: WidgetId,
    shown: Option<usize>,
    focused_first: bool,
    pub request: Option<Request>,
}

impl SelectorScene {
    pub fn new(tests: &[TestDef], last: Option<usize>) -> Self {
        let mut compositor = UiCompositor::new();
        let module = compositor.create_named("selector");
        let mut ui = Ui::new();

        let screen = ui.add(Panel::new());
        ui.set_style(
            screen,
            Style {
                anchor: Origin::Center,
                pivot: Some(Origin::Center),
                fill: Fill::Both,
                padding: Insets::symmetric(40.0, 24.0),
                layout: Layout::Stack {
                    direction: Direction::Vertical,
                    spacing: 14.0,
                    stretch: false,
                },
                ..Style::default()
            },
        );

        let examples = tests.iter().filter(|t| t.level != Level::Checks).count();
        let mut heading = Label::new("Horizon examples");
        heading.size = 30.0;
        ui.add_child(screen, heading);
        let mut sub = Label::new(format!(
            "{examples} of them, simplest first. Each one is a scene you can read, and only leans on the ones above it."
        ));
        sub.size = 14.0;
        sub.color = Some(dim());
        ui.add_child(screen, sub);

        let body = ui.add_child(screen, Group);
        ui.set_style(
            body,
            Style {
                size: Vec2::new(LIST_WIDTH + DETAILS_WIDTH + 140.0, BODY_HEIGHT + 32.0),
                layout: Layout::Stack {
                    direction: Direction::Horizontal,
                    spacing: 20.0,
                    stretch: false,
                },
                ..Style::default()
            },
        );

        /* The list */

        let list_card = ui.add_child(
            body,
            Panel::new()
                .with_surface(SurfaceRole::Panel)
                .with_radius(12.0),
        );
        ui.set_style(
            list_card,
            Style {
                size: Vec2::new(LIST_WIDTH + 56.0, BODY_HEIGHT + 32.0),
                padding: Insets::all(16.0),
                ..Style::default()
            },
        );

        // A scroll panel is told how tall its content is and shows a window onto it
        let mut content_height = 0.0f32;
        let mut heights: Vec<f32> = Vec::new();
        for level in Level::ALL {
            let in_level = tests.iter().filter(|t| t.level == level).count();
            if in_level == 0 {
                continue;
            }
            let h = if heights.is_empty() {
                30.0
            } else {
                HEADING_HEIGHT
            };
            heights.push(h);
            content_height += h + ROW_SPACING + BLURB_HEIGHT + ROW_SPACING;
            content_height += in_level as f32 * (ROW_HEIGHT + ROW_SPACING);
            if level == Level::Checks {
                content_height += ROW_HEIGHT + ROW_SPACING;
            }
        }
        let mut scroll = ScrollPanel::new().with_padding(Insets::new(0.0, 0.0, 24.0, 0.0));
        scroll.wheel_step = ROW_HEIGHT + ROW_SPACING;
        scroll.set_content_height(content_height);
        let scroll_id = ui.add_child(list_card, scroll);
        ui.set_style(
            scroll_id,
            Style {
                size: Vec2::new(LIST_WIDTH + 24.0, BODY_HEIGHT),
                layout: Layout::Stack {
                    direction: Direction::Vertical,
                    spacing: ROW_SPACING,
                    stretch: false,
                },
                ..Style::default()
            },
        );

        let mut rows = Vec::new();
        let mut run_checks_button = None;
        let mut first_level = true;
        for level in Level::ALL {
            if !tests.iter().any(|t| t.level == level) {
                continue;
            }
            let mut title = Label::new(level.name());
            title.size = 22.0;
            title.color = Some(accent());
            let title_id = ui.add_child(scroll_id, title);
            ui.set_style(
                title_id,
                fixed(LIST_WIDTH, if first_level { 30.0 } else { HEADING_HEIGHT }),
            );
            first_level = false;
            let mut blurb = Label::new(level.blurb());
            blurb.size = 12.0;
            blurb.color = Some(dim());
            let blurb_id = ui.add_child(scroll_id, blurb);
            ui.set_style(blurb_id, fixed(LIST_WIDTH, BLURB_HEIGHT));

            for (index, test) in tests.iter().enumerate().filter(|(_, t)| t.level == level) {
                let text = format!(
                    "{}{}",
                    if test.number > 0 {
                        format!("{:02}   {}", test.number, test.name)
                    } else {
                        test.name.to_owned()
                    },
                    if test.unsupported.is_some() {
                        "   (not here)"
                    } else {
                        ""
                    }
                );
                let row = ui.add_child(scroll_id, Button::new(text));
                ui.set_style(row, fixed(LIST_WIDTH, ROW_HEIGHT));
                rows.push((row, index));
            }

            // Every check one after the other, the same as `--checks`
            if level == Level::Checks {
                let all = ui.add_child(scroll_id, Button::new("Run every check"));
                ui.set_style(all, fixed(LIST_WIDTH, ROW_HEIGHT));
                run_checks_button = Some(all);
            }
        }

        /* What there is to say about the one that is picked */

        let details = ui.add_child(
            body,
            Panel::new()
                .with_surface(SurfaceRole::Panel)
                .with_radius(12.0),
        );
        ui.set_style(
            details,
            Style {
                size: Vec2::new(DETAILS_WIDTH + 64.0, BODY_HEIGHT + 32.0),
                padding: Insets::symmetric(32.0, 28.0),
                layout: Layout::Stack {
                    direction: Direction::Vertical,
                    spacing: 10.0,
                    stretch: false,
                },
                ..Style::default()
            },
        );

        let line = |ui: &mut Ui, text: &str, size: f32, color: Option<Color>| {
            let mut label = Label::new(text);
            label.size = size;
            label.color = color;
            let id = ui.add_child(details, label);
            ui.set_style(id, fixed(DETAILS_WIDTH, 0.0));
            id
        };
        let where_label = line(&mut ui, "", 13.0, Some(dim()));
        let name_label = line(&mut ui, "", 28.0, None);
        let summary_label = line(&mut ui, "", 16.0, None);
        line(
            &mut ui,
            "What to look for in the code",
            15.0,
            Some(accent()),
        );
        let shows_label = line(&mut ui, "", 14.0, None);
        line(&mut ui, "Where it is", 15.0, Some(accent()));
        let source_label = line(&mut ui, "", 13.0, None);
        let csharp_label = line(&mut ui, "", 13.0, Some(dim()));
        let command_label = line(&mut ui, "", 13.0, Some(dim()));
        let run = Button::new("Run it").with_variant(Variant::Primary);
        let actions = ui.add_child(details, Group);
        ui.set_style(
            actions,
            Style {
                layout: Layout::Stack {
                    direction: Direction::Horizontal,
                    spacing: 12.,
                    stretch: false,
                },
                ..fixed(DETAILS_WIDTH, 54.)
            },
        );
        let run_button = ui.add_child(actions, run);
        ui.set_style(run_button, fixed(220.0, 54.0));
        let graphics_button = ui.add_child(actions, Button::new("Graphics (F2)"));
        ui.set_style(graphics_button, fixed(200., 54.));

        let mut hint = Label::new(
            "Up and Down or the mouse to pick, Enter or a click to run. Esc comes back here from an example, Page Up and Page Down flick between them.",
        );
        hint.size = 13.0;
        hint.color = Some(dim());
        ui.add_child(screen, hint);

        if let Some(m) = compositor.module_mut(module) {
            m.ui = ui;
            m.design_size = Some(DESIGN_SIZE);
            m.fit = UiFit::Contain;
        }

        let mut scene = Self {
            compositor,
            module,
            tests: tests.to_vec(),
            rows,
            run_button,
            graphics_button,
            graphics: None,
            startup: None,
            graphics_applied: false,
            run_checks_button,
            where_label,
            name_label,
            summary_label,
            shows_label,
            source_label,
            csharp_label,
            command_label,
            shown: None,
            focused_first: false,
            request: None,
        };
        scene.show(last.unwrap_or(0).min(tests.len().saturating_sub(1)));
        scene
    }

    /// The selector comes back as you left it: this is the row the focus starts on.
    fn focus_row(&mut self, index: usize) {
        let Some(row) = self
            .rows
            .iter()
            .find(|(_, i)| *i == index)
            .map(|(id, _)| *id)
        else {
            return;
        };
        if let Some(module) = self.compositor.module_mut(self.module) {
            module.ui.set_focus(Some(row));
        }
    }

    pub fn update(&mut self, input: &InputState, viewport: Rect, dt: f32) {
        // Only the interactive selector opens preferences. Automated checks
        // have their own presentation and never read or write gallery settings.
        let menu = self
            .graphics
            .get_or_insert_with(|| graphics_menu(&mut self.compositor));
        let consumed = menu.handle_keys(
            &mut self.compositor,
            input.pressed(Key::F2),
            input.pressed(Key::Escape),
        );
        self.compositor.update(input, viewport, dt);
        let actions = self.compositor.drain_actions();
        let modal = menu.wants_input();
        menu.handle_actions(&mut self.compositor, &actions);
        menu.update(&mut self.compositor, dt);
        let _ = menu.take_open_changes();
        self.graphics_applied |= process_graphics(menu, &mut self.compositor);
        if consumed || modal || menu.wants_input() {
            return;
        }

        // Something is selected from the start, which is what lets the arrow keys take over without a click first
        if !self.focused_first {
            self.focused_first = true;
            let first = self.shown.unwrap_or(0);
            self.focus_row(first);
        }

        let mut pressed = Vec::new();
        for (_, id, action) in actions {
            if matches!(action, Action::Pressed) {
                pressed.push(id);
            }
        }
        for id in pressed {
            if id == self.graphics_button {
                self.graphics.as_mut().unwrap().open(&mut self.compositor);
                return;
            } else if id == self.run_button {
                if let Some(index) = self.shown {
                    self.request = Some(Request::Start(index));
                }
            } else if Some(id) == self.run_checks_button {
                self.request = Some(Request::RunChecks);
            } else if let Some((_, index)) = self.rows.iter().find(|(row, _)| *row == id) {
                self.request = Some(Request::Start(*index));
            }
        }

        // The details follow the pointer while it is on a row, and the focus the rest of the time
        let picked = self.compositor.module(self.module).and_then(|module| {
            let ui = &module.ui;
            let at = |id: Option<WidgetId>| {
                id.and_then(|id| {
                    self.rows
                        .iter()
                        .find(|(row, _)| *row == id)
                        .map(|(_, i)| *i)
                })
            };
            at(ui.hovered()).or_else(|| at(ui.focused()))
        });
        if let Some(index) = picked {
            self.show(index);
        }
    }

    pub fn apply_graphics(&mut self, frame: &mut Frame) {
        // Scene effects and check overrides are per-frame. Keep the original
        // engine choice separate so returning from a demo cannot overwrite it.
        let startup = *self
            .startup
            .get_or_insert_with(|| frame.presentation.scale_choice());
        frame.presentation = Default::default();
        if let Some(menu) = &self.graphics
            && (self.graphics_applied
                || startup == horizon::presentation::RenderScaleChoice::native())
        {
            frame.presentation.render_scale = menu.running().render_scale;
            frame.presentation.composition = menu.running().composition;
            frame.presentation.custom_upscaler = false;
        } else {
            frame.presentation = std::mem::take(&mut frame.presentation).with_scale_choice(startup);
        }
    }

    pub fn resume(&mut self, last: Option<usize>) {
        if let Some(index) = last {
            self.show(index);
            self.focus_row(index);
        }
        self.request = None;
    }

    pub fn draw(&mut self, canvas: &mut Canvas) {
        self.compositor.draw(canvas);
    }

    /// Fills the right hand side in for an entry.
    fn show(&mut self, index: usize) {
        if self.shown == Some(index) {
            return;
        }
        let Some(test) = self.tests.get(index).copied() else {
            return;
        };
        self.shown = Some(index);
        let where_text = if test.number > 0 {
            format!("{}, number {}", test.level.name(), test.number)
        } else {
            "A check, it runs by itself".to_owned()
        };
        let summary = match test.unsupported {
            Some(why) => format!("{}\n\nIt can't run here, {why}", wrap(test.summary)),
            None => wrap(test.summary),
        };
        let texts = [
            (self.where_label, where_text),
            (self.name_label, test.name.to_owned()),
            (self.summary_label, summary),
            (self.shows_label, wrap(&test.shows.join("     "))),
            (
                self.source_label,
                format!("examples/gallery2d/{}", test.source),
            ),
            (
                self.csharp_label,
                if test.cs_ref.is_empty() {
                    "nothing, it is new".to_owned()
                } else {
                    format!("Horizon.Testing/{}", test.cs_ref)
                },
            ),
            (self.command_label, catalog::how_to_start(test.id)),
        ];
        if let Some(module) = self.compositor.module_mut(self.module) {
            for (id, text) in texts {
                if let Some(label) = module.ui.get_mut::<Label>(id) {
                    label.set_text(text);
                }
            }
            module.ui.invalidate();
        }
    }
}

/// Breaks text at words so a label that does not wrap on its own stays inside the card.
fn wrap(text: &str) -> String {
    let mut out = String::with_capacity(text.len() + 8);
    let mut line = 0usize;
    for word in text.split_whitespace() {
        let len = word.chars().count();
        if line > 0 && line + 1 + len > WRAP_COLUMNS {
            out.push('\n');
            line = 0;
        } else if line > 0 {
            out.push(' ');
            line += 1;
        }
        out.push_str(word);
        line += len;
    }
    out
}

fn dim() -> Color {
    Color::rgba(0.62, 0.68, 0.78, 1.0)
}

fn accent() -> Color {
    Color::rgba(0.42, 0.68, 1.0, 1.0)
}

fn fixed(w: f32, h: f32) -> Style {
    Style {
        size: Vec2::new(w, h),
        min: Vec2::new(w, h),
        max: Vec2::new(w, if h > 0.0 { h } else { f32::INFINITY }),
        ..Style::default()
    }
}

fn process_graphics(menu: &mut GraphicsMenu, compositor: &mut UiCompositor) -> bool {
    let mut applied = false;
    for request in menu.take_requests() {
        let result = match request {
            GraphicsRequest::Scene {
                render_scale,
                composition,
            } => Ok(GraphicsState {
                render_scale,
                composition,
                ..menu.running().clone()
            }),
            GraphicsRequest::Display(_) => {
                Err("Display changes are unavailable in the gallery.".into())
            }
        };
        applied |= result.is_ok();
        menu.report(compositor, result);
    }
    applied
}

#[cfg(feature = "assets")]
fn install_launch(
    compositor: &mut UiCompositor,
    launch: horizon::graphics_menu::launch::Launch,
) -> GraphicsMenu {
    let mut menu = GraphicsMenu::new(
        compositor,
        GraphicsState::default(),
        Vec::new(),
        GraphicsOptions::default(),
    );
    match launch.install(&mut menu) {
        Ok(resolution) => {
            if !resolution.pinned.is_empty() || !resolution.inactive.is_empty() {
                eprintln!(
                    "[Graphics] Temporary keys {:?}, inactive {:?}",
                    resolution.pinned, resolution.inactive
                );
            }
            menu.apply_staged();
            process_graphics(&mut menu, compositor);
        }
        Err(error) => eprintln!("[Graphics] {error}. Keeping defaults without saving."),
    }
    menu
}

#[cfg(all(feature = "assets", not(test)))]
impl SelectorScene {
    pub fn prepare_launch(&mut self, preset: Option<&str>, values: &str) {
        use horizon::{
            desktop::PlatformStorage,
            graphics_menu::{
                launch::{FILE_NAME, Launch},
                prefs,
            },
        };
        let storage = PlatformStorage::current();
        let root = std::env::current_dir().unwrap_or_default();
        let explicit = preset.is_some()
            || !values.is_empty()
            || storage.exists(&root.join(FILE_NAME))
            || [
                "HORIZON_GAME_GRAPHICS_ROOT",
                "HORIZON_GAME_GRAPHICS_PRESET",
                "HORIZON_GAME_GRAPHICS_VALUES",
            ]
            .iter()
            .any(|k| std::env::var(k).is_ok_and(|v| !v.trim().is_empty()));
        let result = (|| -> Result<_, String> {
            let (legacy, _) = prefs::default_paths("HorizonGallery2D")?;
            let path = legacy.with_file_name("graphics.hor");
            if !explicit && !storage.exists(&path) {
                return Ok(None);
            }
            let mut launch = Launch::load(storage.clone(), root, path.clone(), preset, values)?;
            // Keep the original render_scale.hor intact. Seed sparse edits once
            // from the old file, only when it actually existed.
            if !storage.exists(&path) && storage.exists(&legacy) {
                let mut warnings = Vec::new();
                let mut state = GraphicsState::default();
                (state.render_scale, state.composition) = prefs::load_render_scale(
                    storage.as_ref(),
                    legacy,
                    (state.render_scale, state.composition),
                    &mut warnings,
                )?;
                for warning in warnings {
                    eprintln!("[Graphics] {warning}");
                }
                launch.import_scene(&state);
            }
            Ok(Some(launch))
        })();
        self.graphics = match result {
            Ok(None) => None,
            Ok(Some(launch)) => {
                self.graphics_applied = explicit;
                Some(install_launch(&mut self.compositor, launch))
            }
            Err(error) => {
                eprintln!("[Graphics] {error}. Keeping defaults without saving.");
                Some(GraphicsMenu::new(
                    &mut self.compositor,
                    GraphicsState::default(),
                    Vec::new(),
                    GraphicsOptions::default(),
                ))
            }
        };
    }
}

fn graphics_menu(compositor: &mut UiCompositor) -> GraphicsMenu {
    #[cfg(all(feature = "assets", not(test)))]
    {
        use horizon::{desktop::PlatformStorage, graphics_menu::prefs};
        if let Ok((path, _)) = prefs::default_paths("HorizonGallery2D") {
            let disk = PlatformStorage::current();
            let mut state = GraphicsState::default();
            let mut warnings = Vec::new();
            match prefs::load_render_scale(
                disk.as_ref(),
                &path,
                (state.render_scale, state.composition),
                &mut warnings,
            ) {
                Ok((scale, composition)) => {
                    state.render_scale = scale;
                    state.composition = composition;
                }
                Err(error) => {
                    eprintln!("[Graphics] {error}. Keeping defaults without saving.");
                    return GraphicsMenu::new(
                        compositor,
                        state,
                        Vec::new(),
                        GraphicsOptions::default(),
                    );
                }
            }
            for warning in warnings {
                eprintln!("[Graphics] {warning}");
            }
            let mut menu =
                GraphicsMenu::new(compositor, state, Vec::new(), GraphicsOptions::default());
            menu.set_saver(move |state| {
                prefs::save_render_scale(
                    disk.as_ref(),
                    &path,
                    &state.render_scale,
                    state.composition,
                )
            });
            return menu;
        }
    }
    GraphicsMenu::new(
        compositor,
        GraphicsState::default(),
        Vec::new(),
        GraphicsOptions::default(),
    )
}

#[cfg(test)]
#[test]
fn gallery_graphics_sheet_applies_the_selected_scaler_and_survives_resume() {
    use horizon::{graphics_menu::Footer, input::InputEvent, presentation::FrameScalerMode};
    let mut selector = SelectorScene::new(&catalog::tests(), None);
    // Construct the menu without a disk saver, leaving real preferences alone.
    selector.graphics = Some(GraphicsMenu::new(
        &mut selector.compositor,
        GraphicsState::default(),
        Vec::new(),
        GraphicsOptions::default(),
    ));
    let screen = Rect::new(0., 0., 1600., 900.);
    let mut input = InputState::default();
    selector.update(&input, screen, 0.016);
    let mut frame = Frame::default();
    frame.presentation.render_scale.scaler_mode = Some(FrameScalerMode::Cas);
    frame.presentation.custom_upscaler = true;
    selector.apply_graphics(&mut frame);
    assert!(frame.presentation.custom_upscaler);
    input.push(InputEvent::key(Key::F2, true));
    selector.update(&input, screen, 0.016);
    input.end_frame();
    let menu = selector.graphics.as_mut().unwrap();
    assert!(menu.is_open());
    for (id, index) in [("policy", 2), ("scaler", 4)] {
        let action = (
            menu.module(),
            menu.control_of(id).unwrap(),
            Action::Selected(index),
        );
        menu.handle_actions(&mut selector.compositor, &[action]);
    }
    let apply = (
        menu.module(),
        menu.footer_button(Footer::Apply),
        Action::Pressed,
    );
    menu.handle_actions(&mut selector.compositor, &[apply]);
    selector.update(&input, screen, 0.016);
    input.push(InputEvent::key(Key::Escape, true));
    selector.update(&input, screen, 0.016);
    assert!(!selector.graphics.as_ref().unwrap().is_open());
    assert!(selector.request.is_none());
    selector.resume(Some(0));
    selector.apply_graphics(&mut frame);
    assert!(!frame.presentation.custom_upscaler);
    assert_eq!(
        frame.presentation.render_scale.scaler_mode,
        Some(FrameScalerMode::Fsr1)
    );
}

#[cfg(all(test, feature = "assets"))]
#[test]
fn gallery_graphics_sheet_loads_disposable_project_without_writing_pins() {
    use horizon::{
        desktop::{MemoryStorage, StorageBackend},
        graphics_menu::launch::Launch,
        presentation::FrameScalerMode,
    };
    use std::{path::Path, sync::Arc};
    let disk = Arc::new(MemoryStorage::new());
    let launch = Launch::load_with(
        Arc::new(disk.clone()),
        "project",
        "graphics.hor",
        None,
        "policy=2;scale=65;scaler=4",
        |_| None,
    )
    .unwrap();
    let mut compositor = UiCompositor::new();
    let menu = install_launch(&mut compositor, launch);
    assert_eq!(
        menu.running().render_scale.scaler_mode,
        Some(FrameScalerMode::Fsr1)
    );
    assert_eq!(menu.running().render_scale.scale, 0.65);
    assert!(!disk.exists(Path::new("graphics.hor")));
}
