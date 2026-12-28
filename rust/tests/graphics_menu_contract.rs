//! Portable 2D graphics-menu contract tests covering:
//! - Chosen-value semantics (`GraphicsChoicesTests` portable subset)
//! - Adaptive render scale full-bounds HIDL round-trip, C# `adaptiveTargetGpuMs` compatibility,
//!   malformed-input rejection without clobbering, unknown-key preservation, and comment-preserving no-op saves
//! - `Project::load` catalog validation, file-path error context, and explicit 1–96 UTF-8 byte guidance
//! - `Launch` atomic rollback, saved default-equal choice preservation, and pinned values
//! - Runtime capability refresh without rebuilding widgets or moving focus/scroll, unavailable reasons,
//!   preset focus preview without mutating Custom, and `rows::wanted` preserving `Adaptive`
//! - Real pointer, keyboard, and gamepad D-pad interaction + scroll-into-view via `UiCompositor`
//!
//! Pure CPU / isolated `MemoryStorage`: no real user data, no OS input automation, no GPU.

use horizon::desktop::{
    DesktopCapabilities, DisplayId, DisplaySettings, FullscreenMode, MonitorInfo, VideoModeInfo,
};
use horizon::graphics_menu::model::{Preset, Setting, Settings};
use horizon::graphics_menu::rows::{self, GraphicsOptions, GraphicsRequest, GraphicsState};
use horizon::graphics_menu::{Footer, GraphicsMenu};
use horizon::input::{GamepadInput, GamepadSnapshot, InputEvent, InputState, Key, MouseButton};
use horizon::pipeline2d::CompositionMode2D;
use horizon::presentation::{AdaptiveRenderScale, FrameScalerMode, RenderScale2D, RenderScalePolicy2D};
use horizon::ui::compositor::UiCompositor;
use horizon::ui::prelude::{Label, Rect, ScrollPanel, Toggle, WidgetId};

fn mode(width: u32, height: u32, hz: u32) -> VideoModeInfo {
    VideoModeInfo {
        width,
        height,
        bit_depth: 32,
        refresh_rate_millihertz: hz * 1000,
    }
}

fn monitor(index: usize, name: &str, size: [u32; 2], modes: Vec<VideoModeInfo>) -> MonitorInfo {
    MonitorInfo {
        id: DisplayId(index),
        name: Some(name.to_owned()),
        position: [index as i32 * 1920, 0],
        size,
        scale_factor: 1.0,
        refresh_rate_millihertz: Some(60_000),
        is_primary: index == 0,
        video_modes: modes,
    }
}

fn state() -> GraphicsState {
    GraphicsState {
        display: DisplaySettings {
            window_size: [1600, 900],
            ..DisplaySettings::default()
        },
        monitor: DisplayId(0),
        render_scale: RenderScale2D::native(),
        composition: CompositionMode2D::UiOverWorld,
    }
}

const FULL: GraphicsOptions = GraphicsOptions {
    display: true,
    exclusive: true,
};

fn pump(
    compositor: &mut UiCompositor,
    menu: &mut GraphicsMenu,
    input: &InputState,
    viewport: Rect,
    dt: f32,
) -> usize {
    compositor.update(input, viewport, dt);
    let actions = compositor.drain_actions();
    let handled = menu.handle_actions(compositor, &actions);
    menu.update(compositor, dt);
    handled
}

fn key_input(key: Key) -> InputState {
    let mut input = InputState::default();
    input.push(InputEvent::key(key, true));
    input
}

fn click_input(x: f32, y: f32) -> (InputState, InputState) {
    let pos = glam::Vec2::new(x, y);
    let mut down = InputState::default();
    down.push(InputEvent::moved(pos));
    down.push(InputEvent::mouse(MouseButton::Left, true, pos));
    let mut up = InputState::default();
    up.push(InputEvent::moved(pos));
    up.push(InputEvent::mouse(MouseButton::Left, false, pos));
    (down, up)
}

fn gamepad_dpad_input(button: GamepadInput, id: u64) -> InputState {
    let mut input = InputState::default();
    input.push(InputEvent::GamepadState {
        id,
        state: GamepadSnapshot::holding(&[button]),
    });
    input
}

fn find_scroll_panel(ui: &horizon::ui::Ui) -> Option<WidgetId> {
    let mut stack = ui.roots().to_vec();
    while let Some(id) = stack.pop() {
        if ui.get::<ScrollPanel>(id).is_some() {
            return Some(id);
        }
        if let Some(children) = ui.children(id) {
            stack.extend_from_slice(children);
        }
    }
    None
}

fn label_texts(ui: &horizon::ui::Ui) -> Vec<String> {
    let mut texts = Vec::new();
    let mut stack = ui.roots().to_vec();
    while let Some(id) = stack.pop() {
        texts.extend(ui.get::<Label>(id).map(|label| label.text().to_owned()));
        stack.extend_from_slice(ui.children(id).unwrap_or_default());
    }
    texts
}

fn center(bounds: Rect) -> (f32, f32) {
    (bounds.x + bounds.width * 0.5, bounds.y + bounds.height * 0.5)
}

// ============================================================================
// Chosen-value semantics (portable GraphicsChoicesTests subset)
// ============================================================================

fn choices_fixture(occlusion: usize, upscaler: usize, exposure: f32) -> Settings {
    Settings::new(
        vec![
            Setting::choice(
                "aoQuality",
                "Ambient occlusion",
                "Lighting",
                ["Authored", "Off", "Contact", "Full"],
                occlusion,
            ),
            Setting::choice(
                "upscaler",
                "Upscaler",
                "Rendering",
                ["Native", "CAS", "FSR"],
                upscaler,
            ),
            Setting::range("exposure", "Exposure", "Lighting", 0.25, 4.0, 0.05, exposure),
        ],
        vec![Preset::new("Ultra", "Full occlusion.").with("aoQuality", &[3.0, 2.0])],
    )
    .unwrap()
}

#[test]
fn untouched_authored_values_are_not_chosen_so_a_new_default_takes_over() {
    let settings = choices_fixture(2, 1, 1.0);
    assert!(settings.chosen_values().is_empty());
    assert_eq!(settings.serialize_chosen(), "");
    assert!(!settings.is_chosen("aoQuality"));
}

#[test]
fn explicit_preset_value_is_chosen_while_untouched_rows_stay_out() {
    let mut settings = choices_fixture(2, 1, 1.0);
    assert!(settings.apply_preset("Ultra").unwrap().is_empty());
    let chosen = settings.chosen_values();
    assert_eq!(chosen.get("aoQuality"), Some(&3.0));
    assert!(!chosen.contains_key("exposure"));
    assert!(settings.is_chosen("aoQuality"));
}

#[test]
fn saved_choice_stays_chosen_even_when_equal_to_default() {
    let mut settings = choices_fixture(2, 0, 1.0);
    settings.mark_chosen("upscaler");
    settings.mark_chosen("exposure");
    let chosen = settings.chosen_values();
    assert_eq!(chosen.len(), 2);
    assert_eq!(chosen.get("upscaler"), Some(&0.0));
    assert_eq!(chosen.get("exposure"), Some(&1.0));

    settings.clear_chosen("exposure");
    assert!(!settings.chosen_values().contains_key("exposure"));
    assert_eq!(settings.chosen_values().get("upscaler"), Some(&0.0));
}

#[test]
fn choice_back_at_default_is_dropped_unless_it_was_saved() {
    let mut settings = choices_fixture(2, 1, 1.0);
    settings.stage("exposure", 2.0).unwrap();
    assert_eq!(settings.chosen_values().get("exposure"), Some(&2.0));
    settings.stage("exposure", 1.0).unwrap();
    assert!(!settings.chosen_values().contains_key("exposure"));

    settings.mark_chosen("exposure");
    settings.stage("exposure", 2.0).unwrap();
    settings.stage("exposure", 1.0).unwrap();
    assert_eq!(settings.chosen_values().get("exposure"), Some(&1.0));
}

#[test]
fn serialized_chosen_values_round_trip_through_parse_and_apply_saved() {
    let mut settings = choices_fixture(2, 1, 1.0);
    settings.stage("exposure", 2.5).unwrap();
    settings.stage("aoQuality", 3.0).unwrap();
    settings.mark_chosen("upscaler");

    let text = settings.serialize_chosen();
    let (parsed, errors) = Settings::parse(&text);
    assert!(errors.is_empty(), "{errors:?}");
    assert_eq!(parsed, settings.chosen_values());

    let mut reloaded = choices_fixture(2, 1, 1.0);
    let apply_errors = reloaded.apply_saved_values(&parsed);
    assert!(apply_errors.is_empty(), "{apply_errors:?}");
    assert_eq!(reloaded.chosen_values(), parsed);
    assert!(reloaded.is_chosen("upscaler"));
}

// ============================================================================
// Prefs persistence: Adaptive full round-trip, malformed protection, sparse keys
// ============================================================================

#[cfg(feature = "assets")]
mod prefs_contract {
    use super::*;
    use horizon::desktop::{MemoryStorage, StorageBackend};
    use horizon::graphics_menu::prefs::{self, GraphicsFiles};
    use std::{io::Write, path::Path, sync::Arc};

    fn put(storage: &Arc<MemoryStorage>, path: &Path, text: &str) {
        let mut file = storage.begin_write(path).unwrap();
        file.write_all(text.as_bytes()).unwrap();
        file.commit().unwrap();
    }

    #[test]
    fn adaptive_policy_and_full_bounds_round_trip_without_collapsing_to_density() {
        let disk = Arc::new(MemoryStorage::new());
        let path = Path::new("cfg/render_scale.hor");
        let adaptive = AdaptiveRenderScale {
            target_gpu_ms: 8.5,
            min_scale: 0.6,
            max_scale: 0.9,
            initial_scale: Some(0.75),
            step: 0.05,
            max_step_down: 0.15,
            max_step_up: 0.1,
            scale_down_threshold_ratio: 1.08,
            scale_up_threshold_ratio: 0.82,
            scale_down_samples: 4,
            scale_up_samples: 15,
            scale_down_cooldown_frames: 5,
            scale_up_cooldown_frames: 24,
            smoothing: 0.3,
            max_valid_gpu_ms: 300.0,
        };
        let scale = RenderScale2D::adaptive_budget(adaptive, FrameScalerMode::Fsr1, 0.25);
        prefs::save_render_scale(&disk, path, &scale, CompositionMode2D::WholeFrameOffscreen)
            .unwrap();

        let text = String::from_utf8(disk.read(path).unwrap()).unwrap();
        assert!(text.contains("\"Adaptive\""), "{text}");
        assert!(!text.contains("\"Density\""), "{text}");
        assert!(text.contains("adaptiveTargetGpuMs"), "{text}");

        let mut problems = Vec::new();
        let (loaded, composition) = prefs::load_render_scale(
            &disk,
            path,
            (RenderScale2D::native(), CompositionMode2D::UiOverWorld),
            &mut problems,
        )
        .unwrap();
        assert!(problems.is_empty(), "{problems:?}");
        assert_eq!(composition, CompositionMode2D::WholeFrameOffscreen);
        assert_eq!(loaded.policy, RenderScalePolicy2D::Adaptive);
        assert_eq!(loaded.scaler_mode, Some(FrameScalerMode::Fsr1));
        assert_eq!(loaded.sharpness, 0.25);
        assert_eq!(loaded.adaptive, adaptive.sanitized());

        // Switching back to Native removes stale adaptive* keys.
        prefs::save_render_scale(
            &disk,
            path,
            &RenderScale2D::native(),
            CompositionMode2D::UiOverWorld,
        )
        .unwrap();
        let cleared = String::from_utf8(disk.read(path).unwrap()).unwrap();
        assert!(!cleared.contains("adaptiveTargetGpuMs"), "{cleared}");
        assert!(!cleared.contains("adaptiveMinScale"), "{cleared}");
    }

    #[test]
    fn adaptive_csharp_minimal_file_loads_with_defaults_for_missing_bounds() {
        let disk = Arc::new(MemoryStorage::new());
        let path = Path::new("cfg/render_scale.hor");
        put(
            &disk,
            path,
            r#"let renderScale = { policy: "Adaptive", adaptiveTargetGpuMs: 11.5 };"#,
        );
        let mut problems = Vec::new();
        let (loaded, _) = prefs::load_render_scale(
            &disk,
            path,
            (RenderScale2D::native(), CompositionMode2D::UiOverWorld),
            &mut problems,
        )
        .unwrap();
        assert!(problems.is_empty());
        assert_eq!(loaded.policy, RenderScalePolicy2D::Adaptive);
        assert_eq!(loaded.adaptive.target_gpu_ms, 11.5);
        assert_eq!(loaded.adaptive.min_scale, AdaptiveRenderScale::DEFAULT_MIN_SCALE);
        assert_eq!(loaded.adaptive.max_scale, AdaptiveRenderScale::DEFAULT_MAX_SCALE);
    }

    #[test]
    fn malformed_render_scale_and_display_are_rejected_without_clobbering() {
        let disk = Arc::new(MemoryStorage::new());
        let rs_path = Path::new("cfg/render_scale.hor");
        for (bad, key) in [
            (r#"let renderScale = { scale: "oops" };"#, "scale"),
            (r#"let renderScale = { adaptiveSmoothing: 0 };"#, "adaptiveSmoothing"),
            (r#"let renderScale = { adaptiveMaxValidGpuMs: -5 };"#, "adaptiveMaxValidGpuMs"),
            (r#"let renderScale = { adaptiveScaleDownSamples: 2.5 };"#, "adaptiveScaleDownSamples"),
            (r#"let renderScale = { adaptiveInitialScale: "bad" };"#, "adaptiveInitialScale"),
        ] {
            put(&disk, rs_path, bad);
            let before = disk.read(rs_path).unwrap();
            let mut problems = Vec::new();
            let load_err = prefs::load_render_scale(
                &disk,
                rs_path,
                (RenderScale2D::native(), CompositionMode2D::UiOverWorld),
                &mut problems,
            )
            .unwrap_err();
            assert!(load_err.contains(key), "{bad}: {load_err}");
            let save_err = prefs::save_render_scale(
                &disk,
                rs_path,
                &RenderScale2D::native(),
                CompositionMode2D::UiOverWorld,
            )
            .unwrap_err();
            assert!(save_err.contains("cfg/render_scale.hor"), "{save_err}");
            assert_eq!(disk.read(rs_path).unwrap(), before, "must not clobber {bad}");
        }

        let disp_path = Path::new("cfg/display.hor");
        let bad_disp = "let display = { width: false };";
        put(&disk, disp_path, bad_disp);
        let before = disk.read(disp_path).unwrap();
        let err = prefs::load_display(&disk, disp_path, &state()).unwrap_err();
        assert!(err.contains("width"), "{err}");
        assert!(prefs::save_display(&disk, disp_path, &state()).is_err());
        assert_eq!(disk.read(disp_path).unwrap(), before);
    }

    #[test]
    fn unknown_keys_survive_save_and_noop_save_keeps_comments_verbatim() {
        let disk = Arc::new(MemoryStorage::new());
        let path = Path::new("cfg/render_scale.hor");
        let authored = "// Keep my comment.\nlet renderScale = {\n    futureFlag: true,\n    composition: \"NativeOverlay\",\n    sharpness: 0,\n    upscaler: \"Cas\",\n    shortEdge: 720,\n    scale: 1,\n    policy: \"Native\"\n};\n";
        put(&disk, path, authored);
        let before = disk.read(path).unwrap();

        // No-op save with keys in a different order retains comments byte-for-byte.
        prefs::save_render_scale(
            &disk,
            path,
            &RenderScale2D::native(),
            CompositionMode2D::UiOverWorld,
        )
        .unwrap();
        assert_eq!(disk.read(path).unwrap(), before);

        // Modifying a known value preserves the unknown `futureFlag` key.
        prefs::save_render_scale(
            &disk,
            path,
            &RenderScale2D::at(0.75),
            CompositionMode2D::WholeFrameOffscreen,
        )
        .unwrap();
        let after = String::from_utf8(disk.read(path).unwrap()).unwrap();
        assert!(after.contains("futureFlag: true"), "{after}");
        assert!(after.contains("\"Manual\""), "{after}");
        assert!(after.contains("\"WholeFrame\""), "{after}");

        let files = GraphicsFiles::new(path, Path::new("cfg/display.hor"));
        let mut s = state();
        s.render_scale = RenderScale2D::at(0.75);
        s.composition = CompositionMode2D::WholeFrameOffscreen;
        let (loaded, problems) = files.load(&disk, &state()).unwrap();
        assert!(problems.is_empty());
        assert_eq!(loaded.render_scale.policy, RenderScalePolicy2D::Manual);
        assert_eq!(loaded.composition, CompositionMode2D::WholeFrameOffscreen);
    }
}

// ============================================================================
// Project::load validation, file context, UTF-8 byte guidance, Launch chosen
// ============================================================================

#[cfg(feature = "assets")]
mod launch_contract {
    use super::*;
    use horizon::desktop::{MemoryStorage, StorageBackend};
    use horizon::graphics_menu::launch::{FILE_NAME, Launch, Project, Values};
    use std::{io::Write, path::Path, sync::Arc};

    fn put(storage: &Arc<MemoryStorage>, path: &Path, text: &str) {
        let mut file = storage.begin_write(path).unwrap();
        file.write_all(text.as_bytes()).unwrap();
        file.commit().unwrap();
    }

    #[test]
    fn project_load_validates_catalog_and_reports_file_and_utf8_byte_guidance() {
        let disk = Arc::new(MemoryStorage::new());
        let root = Path::new("project");
        let path = root.join(FILE_NAME);

        // Unknown catalog key rejected on load with file path context.
        put(&disk, &path, r#"let graphics = { defaults: { bogus: 1 } };"#);
        let err = Project::load(&disk, root).unwrap_err();
        assert!(err.contains(FILE_NAME), "{err}");
        assert!(err.contains("bogus"), "{err}");

        // Unknown defaultPreset rejected on load with file path context.
        put(
            &disk,
            &path,
            r#"let graphics = { defaultPreset: "Missing", presets: {} };"#,
        );
        let err = Project::load(&disk, root).unwrap_err();
        assert!(err.contains(FILE_NAME), "{err}");
        assert!(err.contains("Missing"), "{err}");

        // Valid 96 UTF-8 byte preset name loads; 98-byte name fails with explicit guidance.
        let valid_96 = "\u{e9}".repeat(48);
        put(
            &disk,
            &path,
            &format!(r#"let graphics = {{ presets: {{ "{valid_96}": {{ scale: 65 }} }} }};"#),
        );
        let ok = Project::load(&disk, root).unwrap();
        assert!(ok.presets.contains_key(&valid_96));

        let too_long_98 = format!("{valid_96}a");
        put(
            &disk,
            &path,
            &format!(r#"let graphics = {{ presets: {{ "{too_long_98}": {{ scale: 65 }} }} }};"#),
        );
        let err = Project::load(&disk, root).unwrap_err();
        assert!(err.contains(FILE_NAME), "{err}");
        assert!(err.contains("1–96 UTF-8 bytes"), "{err}");
        assert!(err.contains(&too_long_98), "{err}");

        // Valid display-only key loads even without display options passed to load().
        put(&disk, &path, r#"let graphics = { defaults: { vsync: true } };"#);
        let with_display = Project::load(&disk, root).unwrap();
        assert_eq!(with_display.defaults["vsync"], 1.0);
        let _ = Values::new();
    }

    #[test]
    fn launch_marks_loaded_saved_defaults_as_chosen_and_reports_saved_file_context() {
        let disk = Arc::new(MemoryStorage::new());
        let root = Path::new("project");
        let saved_path = Path::new("user/saved_graphics.hor");

        put(&disk, saved_path, "let graphics = { fxaa: true };");
        let mut compositor = UiCompositor::new();
        let mut menu = GraphicsMenu::new(&mut compositor, state(), vec![], GraphicsOptions::default());

        let launch = Launch::load_with(
            Arc::new(disk.clone()),
            root,
            saved_path,
            None,
            "",
            |_| None,
        )
        .unwrap();
        launch.install(&mut menu).unwrap();
        assert!(menu.settings().is_chosen("fxaa"));

        // Malformed saved file names the saved file path on load.
        put(&disk, saved_path, "let graphics = { fxaa: [1] };");
        let err = Launch::load_with(
            Arc::new(disk.clone()),
            root,
            saved_path,
            None,
            "",
            |_| None,
        )
        .err()
        .expect("expected malformed saved error");
        assert!(err.contains("saved_graphics.hor"), "{err}");
        assert_eq!(disk.read(saved_path).unwrap(), b"let graphics = { fxaa: [1] };");

        // Out-of-range numeric saved value fails cleanly on install without mutating running state.
        put(&disk, saved_path, "let graphics = { fxaa: 123 };");
        let bad_range = Launch::load_with(
            Arc::new(disk.clone()),
            root,
            saved_path,
            None,
            "",
            |_| None,
        )
        .unwrap();
        assert!(bad_range.install(&mut menu).is_err());
    }
}

// ============================================================================
// Runtime capability refresh, Adaptive preservation in wanted(), UI interaction
// ============================================================================

#[test]
fn rows_wanted_preserves_adaptive_policy_when_editing_other_settings() {
    let mut running = state();
    running.render_scale = RenderScale2D::adaptive_budget(
        AdaptiveRenderScale {
            target_gpu_ms: 9.0,
            min_scale: 0.6,
            max_scale: 0.9,
            ..AdaptiveRenderScale::default()
        },
        FrameScalerMode::Fsr1,
        0.3,
    );
    let mut settings = rows::build(&running, &[], GraphicsOptions::default());
    settings.stage(rows::SHARPNESS, 0.4).unwrap();
    let next = rows::wanted(&settings, &running, &[]);
    assert_eq!(next.render_scale.policy, RenderScalePolicy2D::Adaptive);
    assert_eq!(next.render_scale.adaptive.target_gpu_ms, 9.0);
    assert_eq!(next.render_scale.adaptive.min_scale, 0.6);
    assert_eq!(next.render_scale.adaptive.max_scale, 0.9);
    assert_eq!(next.render_scale.sharpness, 0.4);
}

#[test]
fn runtime_capability_refresh_updates_unavailable_reasons_without_rebuilding_or_losing_focus() {
    let running = state();
    let monitors = vec![monitor(0, "Main", [1920, 1080], vec![mode(1920, 1080, 60)])];
    let mut compositor = UiCompositor::new();
    let mut menu = GraphicsMenu::new(&mut compositor, running.clone(), monitors.clone(), FULL);
    menu.open(&mut compositor);
    let viewport = Rect::new(0.0, 0.0, 1280.0, 720.0);
    pump(&mut compositor, &mut menu, &InputState::default(), viewport, 0.016);

    let mode_widget = menu.control_of(rows::MODE).unwrap();
    let refresh_widget = menu.control_of(rows::REFRESH).unwrap();
    compositor
        .module_mut(menu.module())
        .unwrap()
        .ui
        .set_focus(Some(mode_widget));
    assert!(menu.settings().get(rows::REFRESH).unwrap().unavailable.is_some());
    assert!(
        menu.settings()
            .get(rows::MODE)
            .unwrap()
            .choice_unavailable[2]
            .is_none()
    );

    // Lose exclusive capability at runtime (e.g. display driver drops video modes).
    let no_modes = vec![monitor(0, "Main", [1920, 1080], vec![])];
    let downgraded = GraphicsOptions::detect(
        &DesktopCapabilities {
            borderless_fullscreen: true,
            ..DesktopCapabilities::default()
        },
        &no_modes,
    );
    assert!(!downgraded.exclusive);
    menu.set_monitors(&mut compositor, no_modes);
    menu.set_options(&mut compositor, downgraded);

    assert_eq!(menu.control_of(rows::MODE), Some(mode_widget));
    assert_eq!(menu.control_of(rows::REFRESH), Some(refresh_widget));
    assert_eq!(
        compositor.module(menu.module()).unwrap().ui.focused(),
        Some(mode_widget)
    );
    let mode_row = menu.settings().get(rows::MODE).unwrap();
    assert!(mode_row.choice_unavailable[2].is_some());
    assert!(menu.settings().clone().stage(rows::MODE, 2.0).is_err());
    let _ = FullscreenMode::Windowed;
}

#[test]
fn pointer_click_toggles_vsync_and_applies_via_actual_ui_compositor() {
    let running = state();
    let monitors = vec![monitor(0, "Main", [1920, 1080], vec![mode(1920, 1080, 60)])];
    let mut compositor = UiCompositor::new();
    let mut menu = GraphicsMenu::new(&mut compositor, running, monitors, FULL);
    menu.open(&mut compositor);
    let viewport = Rect::new(0.0, 0.0, 1280.0, 800.0);
    pump(&mut compositor, &mut menu, &InputState::default(), viewport, 0.016);
    pump(&mut compositor, &mut menu, &InputState::default(), viewport, 0.016);

    let vsync = menu.control_of(rows::VSYNC).unwrap();
    let before_on = compositor
        .module(menu.module())
        .unwrap()
        .ui
        .get::<Toggle>(vsync)
        .unwrap()
        .on;
    let bounds = compositor
        .module(menu.module())
        .unwrap()
        .ui
        .bounds(vsync)
        .expect("vsync bounds");
    let scroll_bounds = compositor
        .module(menu.module())
        .and_then(|m| find_scroll_panel(&m.ui).and_then(|id| m.ui.bounds(id)));
    let (x, y) = center(bounds);
    let (down, up) = click_input(x, y);
    let h1 = pump(&mut compositor, &mut menu, &down, viewport, 0.016);
    let h2 = pump(&mut compositor, &mut menu, &up, viewport, 0.016);
    assert!(
        h1 + h2 > 0,
        "expected click on vsync toggle to be handled; bounds={bounds:?} scroll={scroll_bounds:?}"
    );

    let after_on = compositor
        .module(menu.module())
        .unwrap()
        .ui
        .get::<Toggle>(vsync)
        .unwrap()
        .on;
    assert_ne!(before_on, after_on);
    assert!(menu.settings().get(rows::VSYNC).unwrap().pending());

    let apply = menu.footer_button(Footer::Apply);
    let apply_bounds = compositor
        .module(menu.module())
        .unwrap()
        .ui
        .bounds(apply)
        .expect("apply bounds");
    let (ax, ay) = center(apply_bounds);
    let (ad, au) = click_input(ax, ay);
    pump(&mut compositor, &mut menu, &ad, viewport, 0.016);
    pump(&mut compositor, &mut menu, &au, viewport, 0.016);
    let requests = menu.take_requests();
    assert!(matches!(requests.as_slice(), [GraphicsRequest::Display(_)]));
}

#[test]
fn keyboard_and_gamepad_navigation_visit_rows_scroll_into_view_and_preview_presets() {
    let running = state();
    let monitors = vec![monitor(0, "Main", [1920, 1080], vec![mode(1920, 1080, 60)])];
    let mut compositor = UiCompositor::new();
    let mut menu = GraphicsMenu::new(&mut compositor, running, monitors, FULL);
    menu.open(&mut compositor);
    let viewport = Rect::new(0.0, 0.0, 960.0, 380.0);
    pump(&mut compositor, &mut menu, &InputState::default(), viewport, 0.016);

    // Connect a gamepad so D-pad events route through UiCompositor -> FocusNavigator.
    let mut connect = InputState::default();
    connect.push(InputEvent::GamepadConnected {
        id: 1,
        name: "TestPad".to_owned(),
    });
    pump(&mut compositor, &mut menu, &connect, viewport, 0.016);

    // Tab until we land on a preset button: preview shows without staging Custom.
    let balanced = menu.preset_button("Balanced").unwrap();
    let mut saw_balanced = false;
    for _ in 0..10 {
        pump(&mut compositor, &mut menu, &key_input(Key::Tab), viewport, 0.016);
        if compositor.module(menu.module()).unwrap().ui.focused() == Some(balanced) {
            saw_balanced = true;
            break;
        }
    }
    assert!(saw_balanced, "Tab should reach Balanced preset button");
    assert!(!menu.settings().has_pending(), "focus preview must not stage preset");
    assert_eq!(
        menu.preview_preset(&compositor).map(|p| p.name.as_str()),
        Some("Balanced")
    );

    // Keep stepping with Tab and Gamepad DPadDown until the sheet scrolls down.
    let mut visited: Vec<WidgetId> = Vec::new();
    for step in 0..18 {
        let input = if step % 2 == 0 {
            key_input(Key::Tab)
        } else {
            gamepad_dpad_input(GamepadInput::DPadDown, 1)
        };
        pump(&mut compositor, &mut menu, &input, viewport, 0.016);
        if let Some(id) = compositor.module(menu.module()).unwrap().ui.focused() {
            visited.push(id);
        }
    }
    assert!(visited.len() >= 4);

    // Verify scroll panel scrolled off 0 on a short viewport to keep focused row visible.
    let max_offset = {
        let ui = &compositor.module(menu.module()).unwrap().ui;
        find_scroll_panel(ui)
            .and_then(|id| ui.get::<ScrollPanel>(id))
            .map(|sp| sp.offset().max(sp.offset_goal()))
            .unwrap_or(0.0)
    };
    assert!(
        max_offset > 0.0,
        "expected ScrollPanel to scroll focused row into view on 960x380 viewport, got {max_offset}"
    );
}

#[test]
fn adaptive_policy_is_exposed_at_index_4_preserving_existing_indices() {
    let mut running = state();
    let adaptive = AdaptiveRenderScale {
        target_gpu_ms: 9.5,
        min_scale: 0.6,
        max_scale: 0.9,
        ..AdaptiveRenderScale::default()
    };
    running.render_scale = RenderScale2D::adaptive_budget(adaptive, FrameScalerMode::Fsr1, 0.25);

    let mut settings = rows::build(&running, &[], GraphicsOptions::default());
    let policy = settings.get(rows::POLICY).unwrap();
    assert_eq!(policy.choices.len(), 5);
    assert_eq!(policy.choices[0], "Native");
    assert_eq!(policy.choices[1], "Automatic");
    assert_eq!(policy.choices[2], "Manual");
    assert_eq!(policy.choices[3], "By display density");
    assert_eq!(policy.choices[4], "Adaptive");
    assert_eq!(policy.running_index(), 4);

    // Under Adaptive: Scale/ShortEdge are unavailable; Scaler, Sharpness and Composition stay enabled.
    assert!(settings.get(rows::SCALE).unwrap().unavailable.is_some());
    assert!(settings.get(rows::SHORT_EDGE).unwrap().unavailable.is_some());
    assert!(settings.get(rows::SCALER).unwrap().unavailable.is_none());
    assert!(settings.get(rows::SHARPNESS).unwrap().unavailable.is_none());
    assert!(settings.get(rows::COMPOSITION).unwrap().unavailable.is_none());

    // Switching away to Density (index 3) and back to Adaptive (index 4) works cleanly.
    settings.stage(rows::POLICY, 3.0).unwrap();
    rows::reconcile(&mut settings, &[], &running);
    assert_eq!(
        rows::wanted(&settings, &running, &[]).render_scale.policy,
        RenderScalePolicy2D::Density
    );
    settings.stage(rows::POLICY, 4.0).unwrap();
    rows::reconcile(&mut settings, &[], &running);
    let wanted = rows::wanted(&settings, &running, &[]);
    assert_eq!(wanted.render_scale.policy, RenderScalePolicy2D::Adaptive);
    assert_eq!(wanted.render_scale.adaptive.target_gpu_ms, 9.5);
    assert_eq!(wanted.render_scale.adaptive.min_scale, 0.6);
    assert_eq!(wanted.render_scale.adaptive.max_scale, 0.9);
}

#[test]
fn down_tab_shift_tab_and_up_visit_every_control_in_reading_order_and_scroll() {
    let running = state();
    let monitors = vec![monitor(0, "Main", [1920, 1080], vec![mode(1920, 1080, 60)])];
    let mut compositor = UiCompositor::new();
    let mut menu = GraphicsMenu::new(&mut compositor, running, monitors, FULL);
    menu.open(&mut compositor);
    let viewport = Rect::new(0.0, 0.0, 1280.0, 420.0);
    pump(&mut compositor, &mut menu, &InputState::default(), viewport, 0.016);
    pump(&mut compositor, &mut menu, &InputState::default(), viewport, 0.016);

    let order = compositor
        .module(menu.module())
        .unwrap()
        .ui
        .focusable_order();
    assert!(order.len() >= 10, "expected >= 10 focusable controls, got {}", order.len());

    // Tab visits every focusable control in exact reading order and wraps to the start.
    let mut visited = Vec::with_capacity(order.len() + 1);
    for _ in 0..=order.len() {
        pump(&mut compositor, &mut menu, &key_input(Key::Tab), viewport, 0.016);
        let current = compositor
            .module(menu.module())
            .unwrap()
            .ui
            .focused()
            .expect("expected focused control");
        visited.push(current);
    }
    assert_eq!(&visited[..order.len()], order.as_slice());
    assert_eq!(visited[0], visited[order.len()]);

    // Shift+Tab and Up each go back one control (Modifiers BEFORE Key::Tab!).
    let mut shift_tab = InputState::default();
    shift_tab.push(InputEvent::Modifiers(horizon::input::Modifiers {
        shift: true,
        ..horizon::input::Modifiers::default()
    }));
    shift_tab.push(InputEvent::key(Key::Tab, true));
    let before = compositor.module(menu.module()).unwrap().ui.focused().unwrap();
    pump(&mut compositor, &mut menu, &key_input(Key::Tab), viewport, 0.016);
    let after_one = compositor.module(menu.module()).unwrap().ui.focused().unwrap();
    assert_ne!(before, after_one);
    pump(&mut compositor, &mut menu, &shift_tab, viewport, 0.016);
    assert_eq!(compositor.module(menu.module()).unwrap().ui.focused(), Some(before));

    pump(&mut compositor, &mut menu, &key_input(Key::Down), viewport, 0.016);
    let after_down = compositor.module(menu.module()).unwrap().ui.focused().unwrap();
    pump(&mut compositor, &mut menu, &key_input(Key::Up), viewport, 0.016);
    let after_up = compositor.module(menu.module()).unwrap().ui.focused().unwrap();
    assert_ne!(after_down, after_up);
}

#[test]
fn selector_left_and_right_end_clicks_step_over_an_unavailable_choice_and_say_why() {
    let running = state();
    let monitors = vec![monitor(0, "Main", [1920, 1080], vec![])];
    let no_exclusive = GraphicsOptions {
        display: true,
        exclusive: false,
    };
    let mut compositor = UiCompositor::new();
    let mut menu = GraphicsMenu::new(&mut compositor, running, monitors, no_exclusive);
    menu.open(&mut compositor);
    let viewport = Rect::new(0.0, 0.0, 1280.0, 900.0);
    pump(&mut compositor, &mut menu, &InputState::default(), viewport, 0.016);
    pump(&mut compositor, &mut menu, &InputState::default(), viewport, 0.016);

    // Click right end then left end of POLICY selector (Native -> Automatic -> Native).
    let policy = menu.control_of(rows::POLICY).unwrap();
    let bounds = compositor
        .module(menu.module())
        .unwrap()
        .ui
        .bounds(policy)
        .expect("policy bounds");
    let scroll_bounds = compositor
        .module(menu.module())
        .and_then(|m| find_scroll_panel(&m.ui).and_then(|id| m.ui.bounds(id)));
    let right = (bounds.x + bounds.width - 20.0, bounds.y + bounds.height * 0.5);
    let left = (bounds.x + 20.0, bounds.y + bounds.height * 0.5);
    let (rd, ru) = click_input(right.0, right.1);
    let h1 = pump(&mut compositor, &mut menu, &rd, viewport, 0.016);
    let h2 = pump(&mut compositor, &mut menu, &ru, viewport, 0.016);
    assert_eq!(
        menu.settings().get(rows::POLICY).unwrap().requested_index(),
        1,
        "right click missed: right={right:?} bounds={bounds:?} scroll={scroll_bounds:?} handled=({h1},{h2})"
    );

    let (ld, lu) = click_input(left.0, left.1);
    pump(&mut compositor, &mut menu, &ld, viewport, 0.016);
    pump(&mut compositor, &mut menu, &lu, viewport, 0.016);
    assert_eq!(menu.settings().get(rows::POLICY).unwrap().requested_index(), 0);

    // One step left of Windowed is Exclusive, which this monitor has no modes for. The menu goes on to Borderless
    // and the row says why.
    let mode_widget = menu.control_of(rows::MODE).unwrap();
    assert!(menu.settings().get(rows::MODE).unwrap().choice_unavailable[2].is_some());
    let bounds = compositor.module(menu.module()).unwrap().ui.bounds(mode_widget).expect("mode bounds");
    let (down, up) = click_input(bounds.x + 20.0, bounds.y + bounds.height * 0.5);
    pump(&mut compositor, &mut menu, &down, viewport, 0.016);
    pump(&mut compositor, &mut menu, &up, viewport, 0.016);
    assert_eq!(menu.settings().get(rows::MODE).unwrap().requested_index(), 1);
    pump(&mut compositor, &mut menu, &InputState::default(), viewport, 0.016);
    let texts = label_texts(&compositor.module(menu.module()).unwrap().ui);
    assert!(
        texts.iter().any(|t| t.starts_with("Exclusive is unavailable.") && t.ends_with("Selected Borderless.")),
        "{texts:?}"
    );
}

#[test]
fn gamepad_bumpers_cycle_presets_and_keyboard_gamepad_is_suppressed() {
    let running = state();
    let mut compositor = UiCompositor::new();
    let mut menu = GraphicsMenu::new(&mut compositor, running, vec![], GraphicsOptions::default());
    menu.open(&mut compositor);
    let viewport = Rect::new(0.0, 0.0, 1280.0, 800.0);
    pump(&mut compositor, &mut menu, &InputState::default(), viewport, 0.016);

    // Connect a real gamepad and cycle Native -> Balanced -> Fast -> Native with RB, then LB back to Fast.
    let mut connect = InputState::default();
    connect.push(InputEvent::GamepadConnected {
        id: 7,
        name: "Pad".to_owned(),
    });
    pump(&mut compositor, &mut menu, &connect, viewport, 0.016);

    let mut rb = InputState::default();
    rb.gamepads.connect(7, "Pad");
    rb.push(InputEvent::GamepadState {
        id: 7,
        state: GamepadSnapshot::holding(&[GamepadInput::RightBumper]),
    });
    assert!(menu.handle_gamepad(&mut compositor, &rb));
    assert_eq!(
        menu.settings().active_preset().map(|p| p.name.as_str()),
        Some("Balanced")
    );
    assert_eq!(
        compositor.module(menu.module()).unwrap().ui.focused(),
        menu.preset_button("Balanced")
    );

    let mut rb2 = InputState::default();
    rb2.gamepads.connect(7, "Pad");
    rb2.push(InputEvent::GamepadState {
        id: 7,
        state: GamepadSnapshot::holding(&[GamepadInput::RightBumper]),
    });
    assert!(menu.handle_gamepad(&mut compositor, &rb2));
    assert_eq!(
        menu.settings().active_preset().map(|p| p.name.as_str()),
        Some("Performance")
    );

    let mut lb = InputState::default();
    lb.gamepads.connect(7, "Pad");
    lb.push(InputEvent::GamepadState {
        id: 7,
        state: GamepadSnapshot::holding(&[GamepadInput::LeftBumper]),
    });
    assert!(menu.handle_gamepad(&mut compositor, &lb));
    assert_eq!(
        menu.settings().active_preset().map(|p| p.name.as_str()),
        Some("Balanced")
    );

    // Keyboard-backed virtual gamepad must NOT trigger bumper preset cycling.
    let mut kb_input = InputState::default();
    kb_input.gamepads.connect(99, "Keyboard");
    kb_input.push(InputEvent::key(Key::E, true));
    let kb_snapshot = kb_input.clone();
    kb_input
        .gamepads
        .by_id_mut(99)
        .unwrap()
        .from_keyboard(&kb_snapshot, &[(Key::E, GamepadInput::RightBumper)]);
    assert!(!menu.handle_gamepad(&mut compositor, &kb_input));
    assert_eq!(
        menu.settings().active_preset().map(|p| p.name.as_str()),
        Some("Balanced")
    );
}

#[test]
fn footer_buttons_never_overlap_and_stay_inside_sheet_across_sizes() {
    let running = state();
    let monitors = vec![monitor(0, "Main", [1920, 1080], vec![mode(1920, 1080, 60)])];
    let mut compositor = UiCompositor::new();
    let mut menu = GraphicsMenu::new(&mut compositor, running, monitors, FULL);
    menu.open(&mut compositor);

    for (w, h) in [
        (1600.0, 900.0),
        (1280.0, 800.0),
        (800.0, 600.0),
        (533.0, 300.0),
        (360.0, 640.0),
        (300.0, 240.0),
    ] {
        let viewport = Rect::new(0.0, 0.0, w, h);
        pump(&mut compositor, &mut menu, &InputState::default(), viewport, 0.016);
        pump(&mut compositor, &mut menu, &InputState::default(), viewport, 0.016);

        let ui = &compositor.module(menu.module()).unwrap().ui;
        let sheet_id = ui.roots()[0];
        let sheet = ui.bounds(sheet_id).expect("sheet bounds");
        let buttons = [
            ("Reset", menu.footer_button(Footer::Reset)),
            ("Discard", menu.footer_button(Footer::Discard)),
            ("Apply", menu.footer_button(Footer::Apply)),
            ("Close", menu.footer_button(Footer::Close)),
        ];
        let rects: Vec<_> = buttons
            .iter()
            .map(|(name, id)| (*name, ui.bounds(*id).expect("footer button bounds")))
            .collect();

        for (i, (name, r)) in rects.iter().enumerate() {
            assert!(
                r.x >= sheet.x - 0.5
                    && r.x + r.width <= sheet.x + sheet.width + 0.5
                    && r.y >= sheet.y - 0.5
                    && r.y + r.height <= sheet.y + sheet.height + 0.5,
                "{w}x{h}: {name} at {r:?} escapes sheet {sheet:?}"
            );
            for (oname, o) in &rects[i + 1..] {
                let apart = r.x + r.width <= o.x + 0.5
                    || o.x + o.width <= r.x + 0.5
                    || r.y + r.height <= o.y + 0.5
                    || o.y + o.height <= r.y + 0.5;
                assert!(apart, "{w}x{h}: {name} at {r:?} overlaps {oname} at {o:?}");
            }
        }
    }
}
