//! Interactive 2D and UI gallery: the Rust port of the `Horizon.Testing` host, its catalog of examples and its
//! self checks.
//!
//! | Part           | C# reference                                          | Rust                         |
//! |----------------|-------------------------------------------------------|------------------------------|
//! | Host           | `Host/TestHost.cs`                                    | `GalleryApp` here            |
//! | Catalog        | `Host/TestCatalog.cs`, `Host/TestDefinition.cs`       | `catalog.rs`                 |
//! | Selector       | `Host/TestSelectorScene.cs`                           | `selector.rs`                |
//! | Check report   | `Host/CheckReport.cs`, `Host/CheckLog.cs`            | `report.rs`                  |
//! | Scripted input | `Checks/UISelfTest.cs`, `Checks/TestChecks.cs`        | `harness.rs`, `report.rs`    |
//! | Examples       | `Examples/FirstSteps`, `Examples/Game`, `Internals`   | `examples2d.rs`, `sprites.rs`, `ui_layouts.rs`, `ui_controls.rs`, `pacing.rs` |
//! | Checks         | `Checks/UI*Check.cs`                                  | `checks/*.rs`                |
//!
//! # Running
//! - no arguments: the selector, every example and check with what there is to say about it
//! - `--scene <id>` (or a positional id, or one of the ids an example also goes by): straight into an example
//! - `--list`: every id, its level, the C# file it is a port of, and what it cannot do here
//! - `--checks`: every check one after the other, then out, leaving with how many did not hold
//! - `--check <id>`: one check scene, then out, the same way
//! - `--report <file>` / `--report-json <file>`: where the text and JSON of a run of checks are written
//!   (the text is always printed)
//! - `--check-timeout <s>`: how long a check scene gets before it counts as hung and failed (default 120)
//!
//! # Other parameters (unchanged)
//! - `--sprite-count <n>` / `--sprites <n>`: scale sprite load or scroll rows
//! - `--seed <u64>`: deterministic PRNG seed for clouds/bursts/mates/extra sprites
//! - `--resolution <WxH>` / `--width <w>` `--height <h>`: viewport size (default `1600x900`)
//! - `--quit-after <s>` / `--horizon <s>`: deterministic runtime horizon (wired to `CaptureOptions`)
//! - `--ui-cache <on|off>` / `--reuse <on|off>`: toggle retained UI reuse vs per-frame invalidation
//! - `--shot <png> [--after <s>] [--shots <n> --every <s>] [--vsync on|off] [--log-loops <s>]`
//!
//! Keys that work in every example: Esc for the menu, Page Up and Page Down for the one before and after, F1 folds
//! the list of keys away, F10 turns the retained UI cache off and on.
//!
//! # Intended differences from `Horizon.Testing`
//! - A check scene's script is played once per `update` (a frame here, a 240 Hz simulation update in C#). Scripts go
//!   by updates and never by the wall clock, except where they wait for time (`settle`, `wait_for`), so the same
//!   steps run in the same order.
//! - A check lays its UI out in a fixed `1600 x 900` screen whatever the window is, so what it measures does not
//!   depend on the window. The pointer is the script's, the window's does not reach it.
//! - A run of checks gives each scene 120 s by default (`--check-timeout`), where the C# desktop waits for ever.
//! - See docs/coverage/reference.md for the scope and gaps of each port.

#[path = "gallery2d/art.rs"]
mod art;
#[path = "gallery2d/checks/cas_reference.rs"]
mod cas_reference;
#[path = "gallery2d/catalog.rs"]
mod catalog;
#[path = "gallery2d/checks/ui_skins.rs"]
mod check_skins;
#[path = "gallery2d/checks/ui_text.rs"]
mod check_text;
#[cfg(feature = "tool-controls")]
#[path = "gallery2d/documents.rs"]
mod documents;
#[path = "gallery2d/dungeon.rs"]
mod dungeon;
#[path = "gallery2d/examples2d.rs"]
mod examples2d;
#[path = "gallery2d/fluid.rs"]
mod fluid;
#[path = "gallery2d/gpu.rs"]
mod gpu;
#[path = "gallery2d/harness.rs"]
mod harness;
#[path = "gallery2d/lessons.rs"]
mod lessons;
#[path = "gallery2d/pacing.rs"]
mod pacing;
#[path = "gallery2d/physics.rs"]
mod physics;
#[path = "gallery2d/pictures.rs"]
mod pictures;
#[path = "gallery2d/probes.rs"]
mod probes;
#[path = "gallery2d/report.rs"]
mod report;
#[path = "gallery2d/selector.rs"]
mod selector;
#[path = "gallery2d/sprites.rs"]
mod sprites;
#[path = "gallery2d/surface.rs"]
mod surface;
#[cfg(feature = "tool-controls")]
#[path = "gallery2d/terminals.rs"]
mod terminals;
#[path = "gallery2d/town.rs"]
mod town;
#[cfg(feature = "nanite")]
#[path = "gallery2d/scene_view.rs"]
mod scene_view;
#[cfg(feature = "tool-controls")]
#[path = "gallery2d/tool_images.rs"]
mod tool_images;
#[cfg(feature = "tool-controls")]
#[path = "gallery2d/tool_overlay.rs"]
mod tool_overlay;
#[cfg(feature = "tool-controls")]
#[path = "gallery2d/tool_dock.rs"]
mod tool_dock;
#[cfg(feature = "tool-controls")]
#[path = "gallery2d/tool_panes.rs"]
mod tool_panes;
#[cfg(feature = "tool-controls")]
#[path = "gallery2d/chat_views.rs"]
mod chat_views;
#[cfg(feature = "tool-controls")]
#[path = "gallery2d/tool_run.rs"]
mod tool_run;
#[cfg(feature = "tool-controls")]
#[path = "gallery2d/tool_texts.rs"]
mod tool_texts;
#[cfg(feature = "tool-controls")]
#[path = "gallery2d/tool_canvas.rs"]
mod tool_canvas;
#[cfg(feature = "tool-controls")]
#[path = "gallery2d/tool_cards.rs"]
mod tool_cards;
#[cfg(feature = "tool-controls")]
#[path = "gallery2d/tool_start.rs"]
mod tool_start;
#[cfg(feature = "tool-controls")]
#[path = "gallery2d/tool_views.rs"]
mod tool_views;
#[path = "gallery2d/ui_controls.rs"]
mod ui_controls;
#[path = "gallery2d/ui_layouts.rs"]
mod ui_layouts;
#[path = "gallery2d/unsupported.rs"]
mod unsupported;
#[path = "gallery2d/village.rs"]
mod village;
#[path = "gallery2d/weather.rs"]
mod weather;
#[path = "gallery2d/workbench.rs"]
mod workbench;
#[path = "gallery2d/worlds.rs"]
mod worlds;

#[path = "gallery2d/checks/apple.rs"]
mod check_apple;
#[path = "gallery2d/checks/ui_basics.rs"]
mod check_ui_basics;
#[path = "gallery2d/checks/ui_controls_check.rs"]
mod check_ui_controls;
#[path = "gallery2d/checks/ui_layout.rs"]
mod check_ui_layout;
#[path = "gallery2d/checks/ui_dialogs.rs"]
mod check_ui_dialogs;
#[path = "gallery2d/checks/ui_menus.rs"]
mod check_ui_menus;
#[path = "gallery2d/checks/ui_new_project.rs"]
mod check_ui_new_project;
#[path = "gallery2d/checks/ui_navigation.rs"]
mod check_ui_navigation;
#[path = "gallery2d/checks/ui_parts.rs"]
mod check_ui_parts;
#[path = "gallery2d/checks/ui_check.rs"]
mod ui_check;

use std::collections::VecDeque;

use catalog::{Level, SceneKind, TestDef};
use horizon::prelude::*;
use horizon::{CaptureOptions, FramePacing};
use horizon_graphics::Font;
use horizon_ui::prelude::*;
use horizon_ui::theme::SurfaceRole;
use report::{CheckLog, CheckOutcome, CheckReport, CheckTally};
use selector::{Request, SelectorScene};

/// One line of the list of keys the host shows while an example runs (C# `TestControl`).
#[derive(Clone, Copy, Debug)]
pub struct Control {
    /// The key or button as it should read on screen, e.g. "G" or "Hold right click".
    pub input: &'static str,
    /// What it does, e.g. "toggle gravity".
    pub action: &'static str,
}

/// What the host drives: an example or a check, one `Scene2D` app's worth of hooks without the engine's types in the
/// way. The host builds a fresh one every time an entry is started (C# `TestDefinition.Create`).
pub trait GalleryScene {
    #[cfg(not(target_arch = "wasm32"))]
    fn file_hovered(&mut self, _pointer: Vec2, _files: usize) {}
    #[cfg(not(target_arch = "wasm32"))]
    fn file_dropped(&mut self, _pointer: Vec2, _path: &std::path::Path) {}
    fn restore(&mut self, _ctx: &mut Scene2DContext<'_>) {}
    fn return_to_menu(&self) -> bool {
        false
    }

    fn fixed_update(&mut self, _dt: f32) {}
    fn update(&mut self, ctx: &mut Scene2DContext<'_>, dt: f32, ui_cache: bool);
    fn render_world(&mut self, _ctx: &mut Scene2DContext<'_>, _frame: &mut Frame) {}
    fn render_ui(&mut self, ctx: &mut Scene2DContext<'_>, frame: &mut Frame, ui_cache: bool);
    fn clear_color(&self) -> Color {
        Color::rgba(0.055, 0.067, 0.09, 1.0)
    }
    /// The keys and buttons the scene reacts to, listed on screen by the host (C# `ITestControls`).
    fn controls(&self) -> Vec<Control> {
        Vec::new()
    }
    /// For a scene that checks something by itself and can say how it went (C# `ISelfCheck`).
    fn tally(&self) -> Option<CheckTally> {
        None
    }
    /// Whether the scene wants a frame after this one. Scenes that animate always do.
    fn wants_redraw(&self) -> bool {
        true
    }
}

/// Deterministic SplitMix64 PRNG so `--seed` reproduces sprite/UI layouts cleanly.
#[derive(Clone, Copy, Debug)]
pub struct Rng {
    state: u64,
}

impl Rng {
    pub fn new(seed: u64) -> Self {
        Self {
            state: seed ^ 0x9E37_79B9_7F4A_7C15,
        }
    }

    pub fn next_u64(&mut self) -> u64 {
        self.state = self.state.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.state;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    pub fn next_f32(&mut self) -> f32 {
        ((self.next_u64() >> 40) as f32) / ((1u32 << 24) as f32)
    }

    pub fn range_f32(&mut self, min: f32, max: f32) -> f32 {
        min + (max - min) * self.next_f32()
    }

    pub fn next_usize(&mut self, bound: usize) -> usize {
        if bound == 0 {
            0
        } else {
            (self.next_u64() as usize) % bound
        }
    }
}

pub fn ease_out_quad(t: f32) -> f32 {
    #[cfg(feature = "effects")]
    {
        horizon::tween::ease(horizon::tween::Easing::OutQuad, t)
    }
    #[cfg(not(feature = "effects"))]
    {
        let u = 1.0 - t.clamp(0.0, 1.0);
        1.0 - u * u
    }
}

pub fn ease_out_cubic(t: f32) -> f32 {
    #[cfg(feature = "effects")]
    {
        horizon::tween::ease(horizon::tween::Easing::OutCubic, t)
    }
    #[cfg(not(feature = "effects"))]
    {
        let u = 1.0 - t.clamp(0.0, 1.0);
        1.0 - u * u * u
    }
}

pub fn ease_out_back(t: f32) -> f32 {
    #[cfg(feature = "effects")]
    {
        horizon::tween::ease(horizon::tween::Easing::OutBack, t)
    }
    #[cfg(not(feature = "effects"))]
    {
        const C1: f32 = 1.70158;
        const C3: f32 = C1 + 1.0;
        let x = t.clamp(0.0, 1.0) - 1.0;
        1.0 + C3 * x * x * x + C1 * x * x
    }
}

/// What the command line asked for.
#[derive(Clone, Debug)]
pub struct GalleryOptions {
    /// The id an entry was asked for by. `None` shows the selector.
    pub scene: Option<String>,
    pub menu_open: bool,
    pub sprite_count: Option<usize>,
    pub seed: u64,
    pub width: u32,
    pub height: u32,
    pub ui_cache: bool,
    pub quit_after: Option<f64>,
    pub list_only: bool,
    /// `--checks`: every check, then out.
    pub run_checks: bool,
    /// `--check <id>`: one check, then out.
    pub run_check: Option<String>,
    pub report_path: Option<String>,
    pub report_json_path: Option<String>,
    pub check_timeout: f32,
    pub graphics_preset: Option<String>,
    pub graphics_values: String,
}

impl Default for GalleryOptions {
    fn default() -> Self {
        Self {
            scene: None,
            menu_open: false,
            sprite_count: None,
            seed: 0x5EED_2D01,
            width: 1600,
            height: 900,
            ui_cache: true,
            quit_after: None,
            list_only: false,
            run_checks: false,
            run_check: None,
            report_path: None,
            report_json_path: None,
            check_timeout: 120.0,
            graphics_preset: None,
            graphics_values: String::new(),
        }
    }
}

impl GalleryOptions {
    fn from_env_and_args() -> Self {
        #[cfg_attr(target_arch = "wasm32", allow(unused_mut))]
        let mut opts = Self::default();
        #[cfg(not(target_arch = "wasm32"))]
        {
            let args: Vec<String> = std::env::args().skip(1).collect();
            let mut i = 0;
            while i < args.len() {
                let arg = args[i].as_str();
                let next = args.get(i + 1).map(String::as_str);
                match arg {
                    "--list" => opts.list_only = true,
                    "--menu" => opts.menu_open = true,
                    "--graphics-preset" | "--graphics-values" => {
                        let value = next
                            .filter(|s| !s.trim().is_empty() && !s.starts_with("--"))
                            .unwrap_or_else(|| {
                                eprintln!("{arg} requires a value");
                                std::process::exit(2)
                            });
                        if arg == "--graphics-preset" {
                            opts.graphics_preset = Some(value.to_owned());
                        } else {
                            opts.graphics_values.push_str(value);
                            opts.graphics_values.push(';');
                        }
                        i += 1;
                    }
                    "--checks" => opts.run_checks = true,
                    "--check" => {
                        opts.run_check = Some(
                            next.unwrap_or_else(|| {
                                eprintln!("--check requires an id");
                                std::process::exit(2)
                            })
                            .to_owned(),
                        );
                        i += 1;
                    }
                    "--report" | "--report-json" => {
                        let path = next
                            .filter(|s| !s.is_empty() && !s.starts_with("--"))
                            .unwrap_or_else(|| {
                                eprintln!("{arg} requires a file path");
                                std::process::exit(2)
                            });
                        if arg == "--report" {
                            opts.report_path = Some(path.to_owned());
                        } else {
                            opts.report_json_path = Some(path.to_owned());
                        }
                        i += 1;
                    }
                    "--check-timeout" => {
                        opts.check_timeout = next
                            .and_then(|s| s.parse::<f32>().ok())
                            .filter(|s| s.is_finite() && *s > 0.)
                            .unwrap_or_else(|| {
                                eprintln!("--check-timeout requires positive finite seconds");
                                std::process::exit(2)
                            });
                        i += 1;
                    }
                    "--scene" => {
                        if let Some(val) = next {
                            if val.eq_ignore_ascii_case("menu") {
                                opts.menu_open = true;
                            } else {
                                opts.scene = Some(val.to_owned());
                            }
                            i += 1;
                        }
                    }
                    "--sprite-count" | "--sprites" => {
                        if let Some(n) = next.and_then(|v| v.parse::<usize>().ok()) {
                            opts.sprite_count = Some(n);
                            i += 1;
                        }
                    }
                    "--seed" => {
                        opts.seed = next.and_then(parse_u64).unwrap_or_else(|| {
                            eprintln!("--seed requires a decimal or hex u64");
                            std::process::exit(2)
                        });
                        i += 1;
                    }
                    "--resolution" | "--res" => {
                        if let Some((w, h)) = next.and_then(parse_resolution) {
                            opts.width = w;
                            opts.height = h;
                            i += 1;
                        }
                    }
                    "--width" => {
                        if let Some(w) = next.and_then(|v| v.parse::<u32>().ok()) {
                            opts.width = w.max(320);
                            i += 1;
                        }
                    }
                    "--height" => {
                        if let Some(h) = next.and_then(|v| v.parse::<u32>().ok()) {
                            opts.height = h.max(240);
                            i += 1;
                        }
                    }
                    "--quit-after" | "--horizon" => {
                        if let Some(sec) = next.and_then(|v| v.parse::<f64>().ok()) {
                            if sec > 0.0 {
                                opts.quit_after = Some(sec);
                            }
                            i += 1;
                        }
                    }
                    "--ui-cache" | "--reuse" => {
                        if let Some(flag) = next.and_then(parse_switch) {
                            opts.ui_cache = flag;
                            i += 1;
                        }
                    }
                    // The flags of `CaptureOptions` carry a value, which is not a scene id
                    "--shot" | "--after" | "--shots" | "--every" | "--vsync" | "--log-loops" => {
                        i += 1;
                    }
                    other => {
                        if !other.starts_with('-') {
                            opts.scene = Some(other.to_owned());
                        }
                    }
                }
                i += 1;
            }
        }
        opts
    }

    fn build_capture(&self) -> CaptureOptions {
        let mut capture = CaptureOptions::from_env();
        #[cfg(not(target_arch = "wasm32"))]
        {
            let args: Vec<String> = std::env::args().skip(1).collect();
            capture = capture.with_args(&args);
        }
        if let Some(sec) = self.quit_after {
            capture = capture.quit_after(sec);
        }
        capture
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn parse_u64(raw: &str) -> Option<u64> {
    let trimmed = raw.trim();
    if let Some(hex) = trimmed
        .strip_prefix("0x")
        .or_else(|| trimmed.strip_prefix("0X"))
    {
        u64::from_str_radix(hex, 16).ok()
    } else {
        trimmed.parse::<u64>().ok()
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn parse_resolution(raw: &str) -> Option<(u32, u32)> {
    let (w, h) = raw.split_once('x').or_else(|| raw.split_once('X'))?;
    let width = w.trim().parse::<u32>().ok()?.max(320);
    let height = h.trim().parse::<u32>().ok()?.max(240);
    Some((width, height))
}

#[cfg(not(target_arch = "wasm32"))]
fn parse_switch(raw: &str) -> Option<bool> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "on" | "1" | "true" => Some(true),
        "off" | "0" | "false" => Some(false),
        _ => None,
    }
}

/// Makes a fresh scene for an entry, every time it is started. One that cannot run here is the screen that says
/// why (C# `UnsupportedScene`).
fn layout_scene<T: GalleryScene + 'static>(
    result: Result<T, String>,
    name: &'static str,
) -> Box<dyn GalleryScene> {
    match result {
        Ok(scene) => Box::new(scene),
        Err(e) => {
            eprintln!("[{name}] {e}");
            Box::new(unsupported::UnsupportedScene::new(name, e))
        }
    }
}
fn create_scene(test: &TestDef, opts: &GalleryOptions) -> Box<dyn GalleryScene> {
    if let Some(why) = test.unsupported {
        return Box::new(unsupported::UnsupportedScene::new(test.name, why));
    }
    match test.kind {
        SceneKind::Lighting | SceneKind::Post | SceneKind::Scale => {
            Box::new(worlds::Lights::new(test.kind, opts.seed))
        }
        SceneKind::Pads => Box::new(lessons::Pads::new()),
        SceneKind::Tracks => Box::new(lessons::Tracks::new()),
        SceneKind::Tour => layout_scene(lessons::Tour::new(opts.seed), test.name),
        SceneKind::Fluid => Box::new(fluid::Basins::new(opts.seed)),
        SceneKind::Hive => Box::new(workbench::Hive::new(opts.seed)),
        SceneKind::Village => layout_scene(village::Village::new(opts.seed), test.name),
        SceneKind::Dungeon => layout_scene(dungeon::DungeonEntry::new(), test.name),
        SceneKind::Street => layout_scene(town::Town::new(opts.seed), test.name),
        SceneKind::Town => Box::new(workbench::Town::new()),
        SceneKind::Sparks => Box::new(workbench::Sparks::new(opts.seed)),
        SceneKind::Touch => Box::new(workbench::Panel::new(false)),
        SceneKind::Skins => Box::new(workbench::Panel::new(true)),
        SceneKind::Shell => Box::new(workbench::Shell::new()),
        #[cfg(feature = "tool-controls")]
        SceneKind::Terminals => Box::new(terminals::Terminals::new()),
        #[cfg(feature = "tool-controls")]
        SceneKind::Documents => Box::new(documents::Documents::new()),
        #[cfg(not(feature = "tool-controls"))]
        SceneKind::Terminals | SceneKind::Documents => Box::new(unsupported::UnsupportedScene::new(
            test.name,
            "Build the gallery with `--features tool-controls`, a finished game leaves these controls out.",
        )),
        SceneKind::CheckSkins => Box::new(check_skins::scene()),
        SceneKind::CheckText => Box::new(check_text::scene()),
        SceneKind::CheckPhysics => Box::new(physics::Physics::new()),
        SceneKind::CheckParticles => Box::new(gpu::Check::new(opts.seed)),
        SceneKind::CheckMap => Box::new(probes::Probe::new(test.kind, opts.seed, test.name)),
        SceneKind::CheckSurface => Box::new(surface::Surface::new()),
        SceneKind::CheckPipeline
        | SceneKind::CheckScale
        | SceneKind::CheckQuality
        | SceneKind::CheckCrt => Box::new(pictures::Pictures::new(test.kind)),
        SceneKind::Quickstart => Box::new(examples2d::Quickstart::new()),
        SceneKind::Sprites => layout_scene(
            sprites::SpritesScene::new(opts.seed, opts.sprite_count),
            test.name,
        ),
        SceneKind::Shapes => Box::new(examples2d::Shapes::new(opts.seed)),
        SceneKind::Input => layout_scene(examples2d::InputExample::new(), test.name),
        SceneKind::Camera => Box::new(examples2d::CameraExample::new()),
        SceneKind::UiBasics => layout_scene(examples2d::UiBasics::new(), test.name),
        SceneKind::UiLayouts => layout_scene(ui_layouts::UiLayoutsScene::new(opts.seed), test.name),
        SceneKind::UiControls => layout_scene(
            ui_controls::UiControlsScene::new(opts.sprite_count),
            test.name,
        ),
        #[cfg(feature = "tool-controls")]
        SceneKind::ToolCanvas => Box::new(tool_canvas::ToolCanvas::new()),
        #[cfg(feature = "tool-controls")]
        SceneKind::ToolCards => Box::new(tool_cards::ToolCards::new()),
        #[cfg(feature = "tool-controls")]
        SceneKind::ToolStart => Box::new(tool_start::ToolStart::new()),
        #[cfg(feature = "tool-controls")]
        SceneKind::ToolViews => Box::new(tool_views::ToolViews::new()),
        #[cfg(feature = "tool-controls")]
        SceneKind::ChatViews => Box::new(chat_views::ChatViews::new()),
        #[cfg(feature = "tool-controls")]
        SceneKind::ToolTexts => Box::new(tool_texts::ToolTexts::new()),
        #[cfg(feature = "tool-controls")]
        SceneKind::ToolImages => Box::new(tool_images::ToolImages::new()),
        #[cfg(feature = "tool-controls")]
        SceneKind::ToolOverlay => Box::new(tool_overlay::ToolOverlay::new()),
        #[cfg(feature = "tool-controls")]
        SceneKind::ToolPanes => Box::new(tool_panes::ToolPanes::new()),
        #[cfg(feature = "tool-controls")]
        SceneKind::ToolDock => Box::new(tool_dock::ToolDock::new()),
        #[cfg(feature = "tool-controls")]
        SceneKind::ToolRun => Box::new(tool_run::ToolRun::new()),
        #[cfg(feature = "nanite")]
        SceneKind::SceneView => Box::new(scene_view::SceneViewPage::new()),
        #[cfg(not(feature = "nanite"))]
        SceneKind::SceneView => Box::new(unsupported::UnsupportedScene::new(
            test.name,
            "Build the gallery with `--features nanite`, a game in 2D leaves the renderer for 3D out.",
        )),
        #[cfg(not(feature = "tool-controls"))]
        SceneKind::ChatViews
        | SceneKind::ToolCanvas
        | SceneKind::ToolCards
        | SceneKind::ToolStart
        | SceneKind::ToolViews
        | SceneKind::ToolTexts
        | SceneKind::ToolImages
        | SceneKind::ToolOverlay
        | SceneKind::ToolPanes
        | SceneKind::ToolDock
        | SceneKind::ToolRun => Box::new(unsupported::UnsupportedScene::new(
            test.name,
            "Build the gallery with `--features tool-controls`, a finished game leaves these controls out.",
        )),
        SceneKind::Pacing => Box::new(pacing::PacingScene::new(opts.seed, opts.sprite_count)),
        SceneKind::CheckDialogs => Box::new(check_ui_dialogs::scene()),
        SceneKind::CheckMenus => Box::new(check_ui_menus::scene()),
        SceneKind::CheckNewProject => Box::new(check_ui_new_project::scene()),
        SceneKind::CheckParts => Box::new(check_ui_parts::scene()),
        SceneKind::CheckApple => Box::new(check_apple::scene()),
        SceneKind::CheckUi => Box::new(check_ui_basics::scene()),
        SceneKind::CheckUiLayout => Box::new(check_ui_layout::scene()),
        SceneKind::CheckUiControls => Box::new(check_ui_controls::scene()),
        SceneKind::CheckUiNavigation => Box::new(check_ui_navigation::scene()),
    }
}

impl GalleryScene for sprites::SpritesScene {
    fn update(&mut self, ctx: &mut Scene2DContext<'_>, dt: f32, _ui_cache: bool) {
        sprites::SpritesScene::update(self, ctx.input, dt);
    }
    fn render_world(&mut self, ctx: &mut Scene2DContext<'_>, frame: &mut Frame) {
        sprites::SpritesScene::render_world(self, ctx, frame);
    }
    fn render_ui(&mut self, ctx: &mut Scene2DContext<'_>, frame: &mut Frame, ui_cache: bool) {
        self.draw_hud(&mut frame.ui_canvas, &Font::ui(), ctx.viewport, ui_cache);
    }
    fn clear_color(&self) -> Color {
        sprites::SKY_COLOR
    }
    fn controls(&self) -> Vec<Control> {
        [
            ("Space / A", "burst"),
            ("F / Y", "flip the large blob"),
            ("N / X", "next animation"),
        ]
        .into_iter()
        .map(|(input, action)| Control { input, action })
        .collect()
    }
}

impl GalleryScene for ui_layouts::UiLayoutsScene {
    fn update(&mut self, ctx: &mut Scene2DContext<'_>, dt: f32, ui_cache: bool) {
        ui_layouts::UiLayoutsScene::update(self, ctx.input, ctx.viewport, dt, ui_cache);
    }
    fn render_ui(&mut self, ctx: &mut Scene2DContext<'_>, frame: &mut Frame, ui_cache: bool) {
        ui_layouts::UiLayoutsScene::render_ui(self, frame);
        self.draw_hud(&mut frame.ui_canvas, &Font::ui(), ctx.viewport, ui_cache);
    }
    fn controls(&self) -> Vec<Control> {
        vec![
            Control {
                input: "Q / E",
                action: "previous / next page",
            },
            Control {
                input: "Right click",
                action: "a mate, for their menu",
            },
            Control {
                input: "F",
                action: "show what the layout is made for",
            },
            Control {
                input: "S",
                action: "keep its shape / stretch it out",
            },
            Control {
                input: "+ / -",
                action: "more mates, fewer mates",
            },
        ]
    }
}

impl GalleryScene for ui_controls::UiControlsScene {
    fn update(&mut self, ctx: &mut Scene2DContext<'_>, dt: f32, ui_cache: bool) {
        ui_controls::UiControlsScene::update(self, ctx.input, ctx.viewport, dt, ui_cache);
        if self.needs_redraw() || !ui_cache {
            ctx.request_redraw();
        }
    }
    fn render_ui(&mut self, ctx: &mut Scene2DContext<'_>, frame: &mut Frame, ui_cache: bool) {
        ui_controls::UiControlsScene::render_ui(self, frame);
        self.draw_hud(&mut frame.ui_canvas, &Font::ui(), ctx.viewport, ui_cache);
    }
    fn controls(&self) -> Vec<Control> {
        vec![
            Control {
                input: "Q / E",
                action: "previous / next page",
            },
            Control {
                input: "Tab",
                action: "next control",
            },
            Control {
                input: "Right click",
                action: "the menu on the Ask page",
            },
        ]
    }
    fn wants_redraw(&self) -> bool {
        false
    }
}

impl GalleryScene for pacing::PacingScene {
    fn fixed_update(&mut self, dt: f32) {
        pacing::PacingScene::fixed_update(self, dt);
    }
    fn update(&mut self, ctx: &mut Scene2DContext<'_>, dt: f32, _ui_cache: bool) {
        pacing::PacingScene::update(self, ctx, dt);
    }
    fn render_world(&mut self, ctx: &mut Scene2DContext<'_>, frame: &mut Frame) {
        pacing::PacingScene::render_world(self, ctx, frame);
    }
    fn render_ui(&mut self, ctx: &mut Scene2DContext<'_>, frame: &mut Frame, ui_cache: bool) {
        self.render_ui_overlay(ctx, frame);
        self.draw_hud(&mut frame.ui_canvas, &Font::ui(), ctx.viewport, ui_cache);
    }
    fn clear_color(&self) -> Color {
        Color::rgba(0.04, 0.048, 0.07, 1.0)
    }
}

/// The widgets laid over every example: the strip (the example before, the menu, the example after, the cache, the
/// keys), what is running, and the card with the keys the example reacts to.
struct Chrome {
    ui: Ui,
    strip: WidgetId,
    prev: WidgetId,
    menu: WidgetId,
    next: WidgetId,
    cache: WidgetId,
    keys: WidgetId,
    number: WidgetId,
    title: WidgetId,
    level: WidgetId,
    card: WidgetId,
    card_inputs: WidgetId,
    card_actions: WidgetId,
}

fn pill_style(w: f32, h: f32) -> Style {
    Style {
        size: Vec2::new(w, h),
        min: Vec2::new(w, h),
        max: Vec2::new(w, h),
        ..Style::default()
    }
}

impl Chrome {
    fn new(ui_cache: bool) -> Self {
        let mut ui = Ui::new();
        let strip = ui.add(
            Panel::new()
                .with_color(Color::rgba(0.05, 0.065, 0.095, 0.92))
                .with_outline(Color::rgba(0.24, 0.30, 0.42, 0.85)),
        );
        ui.set_style(
            strip,
            Style {
                anchor: Origin::TopLeft,
                fill: Fill::Horizontal,
                min: Vec2::new(0.0, 36.0),
                max: Vec2::new(f32::INFINITY, 36.0),
                padding: Insets::symmetric(10.0, 4.0),
                layout: Layout::Stack {
                    direction: Direction::Horizontal,
                    spacing: 8.0,
                    stretch: false,
                },
                ..Style::default()
            },
        );
        ui.set_z(strip, 90);

        let button = |ui: &mut Ui, text: &str, w: f32| {
            let id = ui.add_child(strip, Button::new(text));
            ui.set_style(id, pill_style(w, 26.0));
            id
        };
        let prev = button(&mut ui, "<", 34.0);
        let menu = button(&mut ui, "Menu (Esc)", 96.0);
        let next = button(&mut ui, ">", 34.0);
        let cache = button(&mut ui, cache_label(ui_cache), 138.0);
        let keys = button(&mut ui, "Keys (F1)", 90.0);

        let label = |ui: &mut Ui, size: f32, color: Option<Color>| {
            let mut l = Label::new("");
            l.size = size;
            l.color = color;
            ui.add_child(strip, l)
        };
        let number = label(&mut ui, 15.0, Some(Color::rgba(0.42, 0.68, 1.0, 1.0)));
        let title = label(&mut ui, 15.0, None);
        let level = label(&mut ui, 12.0, Some(Color::rgba(0.62, 0.68, 0.78, 1.0)));

        // Halfway up the right edge, which is where the examples have the least going on
        let card = ui.add(
            Panel::new()
                .with_surface(SurfaceRole::Raised)
                .with_radius(12.0)
                .with_outline(Color::rgba(0.36, 0.56, 0.88, 0.6)),
        );
        ui.set_style(
            card,
            Style {
                anchor: Origin::Right,
                pivot: Some(Origin::Right),
                margin: Insets::all(16.0),
                padding: Insets::symmetric(16.0, 14.0),
                layout: Layout::Stack {
                    direction: Direction::Horizontal,
                    spacing: 16.0,
                    stretch: false,
                },
                ..Style::default()
            },
        );
        ui.set_z(card, 80);
        let mut inputs = Label::new("");
        inputs.size = 13.0;
        inputs.color = Some(Color::rgba(0.42, 0.68, 1.0, 1.0));
        let card_inputs = ui.add_child(card, inputs);
        let mut actions = Label::new("");
        actions.size = 13.0;
        let card_actions = ui.add_child(card, actions);
        ui.set_visible(card, false);
        ui.set_visible(strip, false);

        Self {
            ui,
            strip,
            prev,
            menu,
            next,
            cache,
            keys,
            number,
            title,
            level,
            card,
            card_inputs,
            card_actions,
        }
    }

    fn set_text(&mut self, id: WidgetId, text: impl Into<String>) {
        if let Some(label) = self.ui.get_mut::<Label>(id) {
            label.set_text(text);
        }
    }
}

fn cache_label(on: bool) -> &'static str {
    if on {
        "Cache: ON (F10)"
    } else {
        "Cache: OFF (F10)"
    }
}

/// Running every check one after the other (C# `TestHost.RunChecks`).
struct ChecksRun {
    left: VecDeque<usize>,
    report: CheckReport,
    /// The entry being judged, and how long it has been up.
    current: Option<(usize, f32)>,
    exit: bool,
}

enum View {
    Selector,
    Scene(usize),
}

struct GalleryApp {
    opts: GalleryOptions,
    tests: Vec<TestDef>,
    view: View,
    last_pick: Option<usize>,
    selector: SelectorScene,
    active: Option<Box<dyn GalleryScene>>,
    #[cfg(not(target_arch = "wasm32"))]
    hovering_files: usize,
    chrome: Chrome,
    keys_visible: bool,
    run: Option<ChecksRun>,
    pacing_dirty: bool,
    leaving: bool,
}

fn platform_name() -> String {
    #[cfg(target_arch = "wasm32")]
    {
        "browser (wasm32)".to_owned()
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        format!("{} {}", std::env::consts::OS, std::env::consts::ARCH)
    }
}

impl GalleryApp {
    fn new(opts: GalleryOptions) -> Self {
        let tests = catalog::tests();
        let selector = SelectorScene::new(&tests, None);
        let chrome = Chrome::new(opts.ui_cache);
        let mut app = Self {
            opts,
            tests,
            view: View::Selector,
            last_pick: None,
            selector,
            active: None,
            #[cfg(not(target_arch = "wasm32"))]
            hovering_files: 0,
            chrome,
            keys_visible: true,
            run: None,
            pacing_dirty: false,
            leaving: false,
        };
        app.start_requested();
        #[cfg(all(feature = "assets", not(test)))]
        if !app.opts.run_checks
            && app.opts.run_check.is_none()
            && !matches!(app.view,View::Scene(i) if app.tests[i].level==Level::Checks)
        {
            app.selector.prepare_launch(
                app.opts.graphics_preset.as_deref(),
                &app.opts.graphics_values,
            );
        }
        app
    }

    /// What the command line asked to start with, which is the selector when it did not say.
    fn start_requested(&mut self) {
        if self.opts.run_checks {
            self.run_checks(true);
        } else if let Some(id) = self.opts.run_check.clone() {
            match catalog::find(&self.tests, &id).filter(|i| self.tests[*i].level == Level::Checks)
            {
                Some(index) => {
                    let mut queue = VecDeque::new();
                    queue.push_back(index);
                    self.begin_run(queue, true);
                }
                None => {
                    println!(
                        "There's no check called '{id}'. {}",
                        self.ids(Some(Level::Checks))
                    );
                }
            }
        } else if let Some(id) = self.opts.scene.clone() {
            match catalog::find(&self.tests, &id) {
                Some(index) => self.start(index),
                None => println!("There's no example called '{id}'. {}", self.ids(None)),
            }
        } else if self.opts.menu_open {
            self.show_selector();
        }
    }

    fn ids(&self, level: Option<Level>) -> String {
        let ids: Vec<&str> = self
            .tests
            .iter()
            .filter(|t| level.is_none_or(|l| t.level == l))
            .map(|t| t.id)
            .collect();
        format!("There are {}.", ids.join(", "))
    }

    /// Starts an example or check: a fresh scene, as C# `TestHost.Switch` makes one.
    fn start(&mut self, index: usize) {
        let Some(test) = self.tests.get(index).copied() else {
            return;
        };
        self.active = Some(create_scene(&test, &self.opts));
        self.view = View::Scene(index);
        self.last_pick = Some(index);
        self.pacing_dirty = true;
        self.refresh_chrome();
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn drop_uncovered(&self, at: Vec2) -> bool {
        let ui = &self.chrome.ui;
        ![self.chrome.strip, self.chrome.card]
            .into_iter()
            .any(|id| ui.is_visible(id) && ui.bounds(id).is_some_and(|bounds| bounds.contains(at)))
    }
    #[cfg(not(target_arch = "wasm32"))]
    fn refresh_drag(&mut self, at: Vec2) {
        let count = if self.drop_uncovered(at) {
            self.hovering_files
        } else {
            0
        };
        if let Some(scene) = &mut self.active {
            scene.file_hovered(at, count);
        }
    }
    fn show_selector(&mut self) {
        #[cfg(not(target_arch = "wasm32"))]
        {
            self.hovering_files = 0;
        }
        self.active = None;
        self.view = View::Selector;
        self.selector.resume(self.last_pick);
        self.chrome.ui.set_visible(self.chrome.strip, false);
        self.chrome.ui.set_visible(self.chrome.card, false);
        self.chrome.ui.invalidate();
    }

    fn step(&mut self, by: isize) {
        let Some(index) = (match self.view {
            View::Scene(i) => Some(i),
            View::Selector => None,
        }) else {
            return;
        };
        let len = self.tests.len() as isize;
        let next = (index as isize + by).rem_euclid(len) as usize;
        self.start(next);
    }

    /// The strip's labels and the card of keys, for what is running.
    fn refresh_chrome(&mut self) {
        let View::Scene(index) = self.view else {
            return;
        };
        let test = self.tests[index];
        let controls = self
            .active
            .as_ref()
            .map(|s| s.controls())
            .unwrap_or_default();
        let chrome = &mut self.chrome;
        chrome.set_text(
            chrome.number,
            if test.number > 0 {
                format!("{:02}", test.number)
            } else {
                String::new()
            },
        );
        chrome.set_text(chrome.title, test.name);
        chrome.set_text(chrome.level, test.level.name());
        chrome.set_text(
            chrome.card_inputs,
            controls
                .iter()
                .map(|c| c.input)
                .collect::<Vec<_>>()
                .join("\n"),
        );
        chrome.set_text(
            chrome.card_actions,
            controls
                .iter()
                .map(|c| c.action)
                .collect::<Vec<_>>()
                .join("\n"),
        );
        // Gallery controls would contribute pixels to the readback assertions.
        let show = !matches!(
            test.kind,
            SceneKind::CheckPipeline
                | SceneKind::CheckScale
                | SceneKind::CheckQuality
                | SceneKind::CheckCrt
                | SceneKind::CheckSurface
        );
        chrome.ui.set_visible(chrome.strip, show);
        chrome.ui.set_visible(
            chrome.card,
            show && self.keys_visible && !controls.is_empty(),
        );
        chrome.ui.invalidate();
    }

    fn toggle_keys(&mut self) {
        self.keys_visible = !self.keys_visible;
        self.refresh_chrome();
    }

    fn toggle_ui_cache(&mut self) {
        self.opts.ui_cache = !self.opts.ui_cache;
        let label = cache_label(self.opts.ui_cache);
        if let Some(btn) = self.chrome.ui.get_mut::<Button>(self.chrome.cache) {
            btn.label = label.to_owned();
        }
        self.chrome.ui.invalidate();
    }

    /// Every check there is, one after the other. `exit` closes the window once they are done.
    fn run_checks(&mut self, exit: bool) {
        let queue: VecDeque<usize> = catalog::runnable_checks(&self.tests).into();
        self.begin_run(queue, exit);
    }

    fn begin_run(&mut self, mut left: VecDeque<usize>, exit: bool) {
        // The ones that cannot run here are in the report with why, so the totals never quietly leave them out
        let mut report = CheckReport::new(platform_name(), self.opts.seed);
        for test in self
            .tests
            .iter()
            .filter(|t| t.level == Level::Checks && t.unsupported.is_some())
        {
            report.add(CheckOutcome {
                id: test.id.to_owned(),
                count: 0,
                failed: 0,
                skipped: 0,
                seconds: 0.0,
                observations: Vec::new(),
                passes: Vec::new(),
                failures: Vec::new(),
                skips: Vec::new(),
                note: Some(format!(
                    "unsupported here, {}",
                    test.unsupported.unwrap_or("")
                )),
            });
        }
        CheckLog::take();
        let first = left.pop_front();
        self.run = Some(ChecksRun {
            left,
            report,
            current: None,
            exit,
        });
        match first {
            Some(index) => {
                self.start(index);
                if let Some(run) = &mut self.run {
                    run.current = Some((index, 0.0));
                }
            }
            None => self.finish_run(),
        }
    }

    /// Sees whether the running check has finished, and moves on to the next or leaves if it has (C# `JudgeCheck`).
    fn judge_check(&mut self, dt: f32) {
        let timeout = self.opts.check_timeout;
        let tally = self.active.as_ref().and_then(|s| s.tally());
        let Some(run) = &mut self.run else {
            return;
        };
        let Some((index, seconds)) = run.current else {
            return;
        };
        let seconds = seconds + dt;
        run.current = Some((index, seconds));
        let finished = tally.is_some_and(|t| t.finished);
        let timed_out = !finished && seconds > timeout;
        if !finished && !timed_out {
            return;
        }

        let (observations, passes, mut failures, skips) = CheckLog::take();
        let id = self.tests[index].id;
        let t = tally.unwrap_or_default();
        let (mut count, mut failed, skipped) = (t.count, t.failed, t.skipped);
        let mut note = None;
        if finished && count == 0 {
            count = 1;
            failed = 1;
            failures.push(format!("{id}: no assertions evaluated"));
        }
        if timed_out {
            // What it made so far counts, and never finishing is one more that did not hold
            let text = format!("never finished within {timeout:.0} s");
            count += 1;
            failed += 1;
            failures.push(format!("{id}: {text}"));
            note = Some(text);
        }
        println!(
            "[Checks] {id}, {} of {count} held{}{}.",
            count - failed,
            if skipped > 0 {
                format!(", {skipped} skipped")
            } else {
                String::new()
            },
            note.as_ref().map(|n| format!(", {n}")).unwrap_or_default()
        );
        run.report.add(CheckOutcome {
            id: id.to_owned(),
            count,
            failed,
            skipped,
            seconds: f64::from(seconds),
            observations,
            passes,
            failures,
            skips,
            note,
        });
        match run.left.pop_front() {
            Some(next) => {
                self.start(next);
                if let Some(run) = &mut self.run {
                    run.current = Some((next, 0.0));
                }
            }
            None => self.finish_run(),
        }
    }

    fn finish_run(&mut self) {
        let Some(run) = self.run.take() else {
            return;
        };
        println!(
            "[Checks] {} of {} checks passed.",
            run.report.passed(),
            run.report.count()
        );
        #[cfg(target_arch = "wasm32")]
        web_report(
            if run.report.failed() > 0 || run.report.count() == 0 {
                "failed"
            } else if run.report.skipped() > 0 {
                "incomplete"
            } else {
                "passed"
            },
            &run.report.to_json(),
        );
        report::publish_final(run.report);
        if run.exit {
            self.leaving = true;
        } else {
            self.show_selector();
        }
    }
}

impl Scene2DApp for GalleryApp {
    // Native hosts report one hover per file, then cancellation or individual drops.
    // Browser file_dropped_data has no native path and stays unhandled.
    #[cfg(not(target_arch = "wasm32"))]
    fn file_hovered(&mut self, ctx: &mut Scene2DContext<'_>, path: Option<std::path::PathBuf>) {
        self.hovering_files = if path.is_some() {
            self.hovering_files.saturating_add(1)
        } else {
            0
        };
        self.refresh_drag(ctx.input.mouse);
        ctx.request_redraw();
    }
    #[cfg(not(target_arch = "wasm32"))]
    fn file_dropped(&mut self, ctx: &mut Scene2DContext<'_>, path: std::path::PathBuf) {
        self.hovering_files = 0;
        let at = ctx.input.mouse;
        self.refresh_drag(at);
        if self.drop_uncovered(at)
            && let Some(scene) = &mut self.active
        {
            scene.file_dropped(at, &path);
        }
        ctx.request_redraw();
    }
    fn fixed_update(&mut self, _ctx: &mut Scene2DContext<'_>, dt: f32) {
        if let Some(scene) = &mut self.active {
            scene.fixed_update(dt);
        }
    }

    fn update(&mut self, ctx: &mut Scene2DContext<'_>, dt: f32) {
        if self.leaving {
            if let Some(scene) = self.active.as_mut() {
                scene.restore(ctx);
            }
            ctx.commands.exit();
            return;
        }
        if self.pacing_dirty {
            self.pacing_dirty = false;
            ctx.commands.set_frame_pacing(FramePacing::Smooth);
        }

        let surface_active = |app: &Self| matches!(app.view,View::Scene(n) if app.tests[n].kind==SceneKind::CheckSurface);
        let was_surface = surface_active(self);
        if self.run.is_none()
            && [Key::Escape, Key::PageUp, Key::PageDown]
                .iter()
                .any(|&key| ctx.input.pressed(key))
        {
            if let Some(scene) = self.active.as_mut() {
                scene.restore(ctx);
            }
        }
        // Keys that work in every example
        if ctx.input.pressed(Key::Escape) && self.run.is_none() {
            match self.view {
                View::Scene(_) => self.show_selector(),
                View::Selector => {}
            }
        }
        if let View::Scene(_) = self.view {
            if self.run.is_none() && ctx.input.pressed(Key::PageUp) {
                self.step(-1);
            } else if self.run.is_none() && ctx.input.pressed(Key::PageDown) {
                self.step(1);
            }
            if ctx.input.pressed(Key::F1) {
                self.toggle_keys();
            }
        }
        if ctx.input.pressed(Key::F10) {
            self.toggle_ui_cache();
        }

        // The strip
        if !self.opts.ui_cache {
            self.chrome.ui.invalidate();
        }
        self.chrome.ui.update(ctx.input, ctx.viewport, dt);
        let actions: Vec<_> = self.chrome.ui.drain_actions().collect();
        for (id, action) in actions {
            if self.run.is_some() || !matches!(action, Action::Pressed) {
                continue;
            }
            if id == self.chrome.cache {
                self.toggle_ui_cache();
            } else if id == self.chrome.menu {
                self.show_selector();
            } else if id == self.chrome.prev {
                self.step(-1);
            } else if id == self.chrome.next {
                self.step(1);
            } else if id == self.chrome.keys {
                self.toggle_keys();
            }
        }
        if self.chrome.ui.needs_redraw() {
            ctx.request_redraw();
        }

        match self.view {
            View::Selector => {
                self.selector.update(ctx.input, ctx.viewport, dt);
                match self.selector.request.take() {
                    Some(Request::Start(index)) => self.start(index),
                    Some(Request::RunChecks) => self.run_checks(false),
                    None => {}
                }
                ctx.request_redraw();
            }
            View::Scene(_) => {
                let ui_cache = self.opts.ui_cache;
                let mut redraw = true;
                if let Some(scene) = &mut self.active {
                    scene.update(ctx, dt, ui_cache);
                    redraw = scene.wants_redraw();
                }
                #[cfg(not(target_arch = "wasm32"))]
                if self.hovering_files != 0 {
                    self.refresh_drag(ctx.input.mouse);
                }
                if redraw {
                    ctx.request_redraw();
                }
                if self.run.is_none() && self.active.as_ref().is_some_and(|s| s.return_to_menu()) {
                    self.show_selector();
                }
                if self
                    .run
                    .as_ref()
                    .and_then(|r| r.current)
                    .is_some_and(|(_, elapsed)| elapsed + dt >= self.opts.check_timeout)
                {
                    if let Some(scene) = self.active.as_mut() {
                        scene.restore(ctx);
                    }
                }
                self.judge_check(dt);
            }
        }
        // A timeout or menu change can drop a check with a detach still queued.
        if was_surface && !surface_active(self) {
            ctx.commands.surface(horizon::SurfaceCommand::Reattach);
        }
    }

    fn render_world(&mut self, ctx: &mut Scene2DContext<'_>, frame: &mut Frame) {
        if matches!(self.view,View::Scene(i) if self.tests[i].level==Level::Checks) {
            frame.presentation = Default::default();
        } else {
            self.selector.apply_graphics(frame);
        }
        match (&self.view, &mut self.active) {
            (View::Scene(_), Some(scene)) => {
                frame.clear_color = scene.clear_color();
                // Scene2D already transformed the canvas. Each example owns its own camera.
                let undo = ctx.camera.transform(ctx.viewport).inverse();
                frame.transformed(undo, |frame| scene.render_world(ctx, frame));
            }
            _ => frame.clear_color = Color::rgba(0.055, 0.067, 0.09, 1.0),
        }
    }

    fn render_ui(&mut self, ctx: &mut Scene2DContext<'_>, frame: &mut Frame) {
        match (&self.view, &mut self.active) {
            (View::Scene(_), Some(scene)) => {
                scene.render_ui(ctx, frame, self.opts.ui_cache);
                frame.draw_ui(&mut self.chrome.ui);
            }
            _ => self.selector.draw(&mut frame.ui_canvas),
        }
    }
}

fn print_list(tests: &[TestDef]) {
    for test in tests {
        let aliases = if test.aliases.is_empty() {
            String::new()
        } else {
            format!(", also {}", test.aliases.join(", "))
        };
        let unsupported = test
            .unsupported
            .map(|why| format!(" [not here: {why}]"))
            .unwrap_or_default();
        let file = if test.cs_ref.is_empty() { test.source } else { test.cs_ref };
        println!("{} ({}, {file}{aliases}){unsupported}", test.id, test.level.name());
    }
}

/// Writes the report where it was asked for and says how it went, once the engine has stopped.
#[cfg(not(target_arch = "wasm32"))]
fn finish(opts: &GalleryOptions) -> ! {
    let code = match report::take_final() {
        Some(report) => {
            let mut io_failed = false;
            let text = report.to_text();
            print!("{text}");
            if let Some(path) = &opts.report_path {
                if let Err(error) = std::fs::write(path, &text) {
                    io_failed = true;
                    eprintln!("Couldn't write the report to {path}: {error}");
                }
            }
            if let Some(path) = &opts.report_json_path {
                if let Err(error) = std::fs::write(path, report.to_json()) {
                    io_failed = true;
                    eprintln!("Couldn't write the JSON report to {path}: {error}");
                }
            }
            // As C#: what the process leaves with is how many did not hold, up to what an exit code holds
            i32::try_from(report.failed().max(usize::from(io_failed))).unwrap_or(i32::MAX)
        }
        None => {
            eprintln!("Check run ended without a final report");
            1
        }
    };
    std::process::exit(code)
}

#[cfg(target_arch = "wasm32")]
fn web_report(state: &str, content: &str) {
    if let Some(report) = web_sys::window()
        .and_then(|w| w.document())
        .and_then(|doc| doc.get_element_by_id("horizon-report"))
    {
        report.set_text_content(Some(content));
        if let Err(err) = report.set_attribute("data-state", state) {
            web_sys::console::error_1(&err);
        }
    } else {
        web_sys::console::error_1(&content.into());
    }
}
#[cfg(target_arch = "wasm32")]
fn web_options(mut options: GalleryOptions) -> Result<GalleryOptions, String> {
    let el = web_sys::window()
        .and_then(|w| w.document())
        .and_then(|d| d.get_element_by_id("horizon-canvas"))
        .ok_or("Missing horizon-canvas")?;
    options.scene = el.get_attribute("data-scene");
    options.run_check = el.get_attribute("data-check");
    options.run_checks = el.has_attribute("data-checks");
    if [
        options.scene.is_some(),
        options.run_check.is_some(),
        options.run_checks,
    ]
    .into_iter()
    .filter(|v| *v)
    .count()
        > 1
    {
        return Err("Choose one of scene, check or checks.".into());
    }
    if let Some(seed) = el.get_attribute("data-seed") {
        options.seed = match seed.strip_prefix("0x") {
            Some(hex) => u64::from_str_radix(hex, 16),
            None => seed.parse(),
        }
        .map_err(|_| format!("Invalid seed {seed}"))?;
    }
    if let Some(id) = options.scene.as_ref().or(options.run_check.as_ref()) {
        let tests = catalog::tests();
        let index = catalog::find(&tests, id).ok_or_else(|| format!("Unknown gallery ID {id}"))?;
        if options.run_check.is_some() && tests[index].level != Level::Checks {
            return Err(format!("{id} is not a check"));
        }
    }
    Ok(options)
}
fn main() -> Result<(), horizon::RunError> {
    let opts = GalleryOptions::from_env_and_args();
    #[cfg(target_arch = "wasm32")]
    let opts = match web_options(opts) {
        Ok(opts) => opts,
        Err(error) => {
            web_report("error", &error);
            return Ok(());
        }
    };
    if opts.list_only {
        print_list(&catalog::tests());
        return Ok(());
    }

    let checking = opts.run_checks || opts.run_check.is_some();
    #[cfg(not(target_arch = "wasm32"))]
    if let Some(id) = &opts.run_check {
        let tests = catalog::tests();
        if !catalog::find(&tests, id)
            .is_some_and(|i| tests[i].level == Level::Checks && tests[i].unsupported.is_none())
        {
            eprintln!("Unknown or unavailable check {id}");
            std::process::exit(2);
        }
    }
    let capture = opts.build_capture();
    let mut config = EngineConfig::new("Horizon Gallery 2D", opts.width, opts.height);
    config.physics_hz = if checking { 240 } else { 120 };
    config.window.vsync = false;
    #[cfg(target_arch = "wasm32")]
    {
        config.window.canvas_id = Some("horizon-canvas".into());
        web_report("running", "");
    }
    config.clear_color = Color::rgba(0.055, 0.067, 0.09, 1.0);

    let report_opts = opts.clone();
    let scene = Scene2D::new(GalleryApp::new(opts), &config);
    let mut engine = GameEngine::new(config).with_capture(capture);
    horizon::sound::install(&mut engine, horizon::sound::AudioConfig::auto());
    let result = engine.run(gpu::GalleryHost(scene));
    #[cfg(not(target_arch = "wasm32"))]
    if checking {
        result?;
        finish(&report_opts);
    }
    let _ = &report_opts;
    result
}
