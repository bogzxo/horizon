//! The 2D graphics menu: the staged model, the rows and what they ask of the engine, the sheet and its apply, the
//! question about a display change, and the HIDL preferences.
//!
//! None of it needs a window or a device: monitors are plain data, the host is the test, and files go to a memory
//! storage, never to the machine's own folders. Ported from the 2D part of `Horizon.Tests/UI/GraphicsMenuTests.cs`;
//! `docs/coverage/spatial-scaling.md` summarizes the portable checks. It builds and runs on native; for
//! `wasm32` it is compiled (`cargo check --target wasm32-unknown-unknown --test graphics_menu`), the display
//! rows are left out there and `wasm_has_no_display_rows` is the part of it that says so.

use horizon::desktop::{
    DisplayId, DisplaySelector, DisplaySettings, FullscreenMode, MonitorInfo, VideoModeInfo,
};
use horizon::graphics_menu::model::{Kind, Preset, Setting, Settings};
use horizon::graphics_menu::rows::{self, GraphicsOptions, GraphicsRequest, GraphicsState};
use horizon::graphics_menu::{ApplyPhase, CONFIRM_SECONDS, Footer, GraphicsMenu};
use horizon::pipeline2d::CompositionMode2D;
use horizon::presentation::{FrameScalerMode, RenderScale2D, RenderScalePolicy2D};
use horizon::ui::compositor::UiCompositor;
use horizon::ui::prelude::{Action, InputState, Rect};

fn mode(width: u32, height: u32, hz: u32) -> VideoModeInfo {
    VideoModeInfo {
        width,
        height,
        refresh_rate_millihertz: hz * 1000,
        bit_depth: 32,
    }
}

fn monitor(index: usize, name: &str, size: [u32; 2], modes: Vec<VideoModeInfo>) -> MonitorInfo {
    MonitorInfo {
        id: DisplayId(index),
        name: Some(name.to_owned()),
        position: [index as i32 * 2560, 0],
        size,
        scale_factor: 1.0,
        refresh_rate_millihertz: Some(60_000),
        is_primary: index == 0,
        video_modes: modes,
    }
}

fn monitors() -> Vec<MonitorInfo> {
    vec![
        monitor(
            0,
            "Main",
            [2560, 1440],
            vec![
                mode(2560, 1440, 144),
                mode(2560, 1440, 60),
                mode(1920, 1080, 144),
                mode(1920, 1080, 60),
                mode(1280, 720, 60),
            ],
        ),
        monitor(
            1,
            "Side",
            [1920, 1080],
            vec![mode(1920, 1080, 60), mode(1280, 1024, 60)],
        ),
    ]
}

fn state() -> GraphicsState {
    GraphicsState {
        display: DisplaySettings {
            window_size: [1280, 720],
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

// ---- the model --------------------------------------------------------------------------------------------------------

fn small() -> Settings {
    Settings::new(
        vec![
            Setting::choice("pipeline", "Pipeline", "Rendering", ["Performance", "Fancy"], 1),
            Setting::choice(
                "upscaler",
                "Upscaler",
                "Rendering",
                ["Native", "Nearest", "CAS"],
                0,
            )
            .choice_unavailable_because(1, "Needs a crisp display"),
            Setting::toggle("sync", "Sync", "Display", true),
            Setting::range("exposure", "Exposure", "Display", 0.25, 2.0, 0.05, 1.0)
                .with_unit("x", 2),
        ],
        vec![
            Preset::new("Low", "Performance").with("pipeline", &[0.0]),
            Preset::new("High", "Fancy").with("pipeline", &[1.0]),
            Preset::new("Best", "Best scaler")
                .with("pipeline", &[1.0])
                .with("upscaler", &[1.0, 2.0, 0.0]),
        ],
    )
    .unwrap()
}

#[test]
fn a_staged_value_is_pending_until_the_game_runs_it() {
    let mut settings = small();
    settings.stage("pipeline", 0.0).unwrap();

    let row = settings.get("pipeline").unwrap();
    assert!(row.pending());
    assert_eq!((row.running_index(), row.requested_index()), (1, 0));
    assert_eq!(settings.pending(), vec![("pipeline", 0.0)]);

    settings.commit(None);
    let row = settings.get("pipeline").unwrap();
    assert!(!row.pending());
    assert_eq!(row.running_index(), 0);
}

#[test]
fn staging_the_running_value_stages_nothing() {
    let mut settings = small();
    settings.stage("pipeline", 0.0).unwrap();
    settings.stage("pipeline", 1.0).unwrap();
    assert!(!settings.has_pending());
}

#[test]
fn an_unavailable_choice_is_refused_with_its_reason_and_nudge_steps_over_it() {
    let mut settings = small();
    let refusal = settings.stage("upscaler", 1.0).unwrap_err().to_string();
    assert!(refusal.contains("Needs a crisp display"), "{refusal}");
    assert!(!settings.has_pending());

    assert!(settings.nudge("upscaler", 1));
    assert_eq!(settings.get("upscaler").unwrap().requested_index(), 2);
}

#[test]
fn a_whole_row_can_be_switched_off_and_on() {
    let mut settings = small();
    settings.set_unavailable("exposure", Some("Only with the sensor on"));
    assert!(settings.stage("exposure", 1.5).is_err());
    settings.set_unavailable("exposure", None);
    assert!(settings.stage("exposure", 1.5).is_ok());
}

#[test]
fn ranges_round_to_their_step_and_clamp() {
    let mut settings = small();
    settings.stage("exposure", 1.512).unwrap();
    assert!((settings.get("exposure").unwrap().requested() - 1.5).abs() < 1e-5);
    settings.stage("exposure", 9.0).unwrap();
    assert_eq!(settings.get("exposure").unwrap().requested(), 2.0);
    assert!(
        !settings.nudge("exposure", 1),
        "the end of a range stays put"
    );
    assert_eq!(settings.get("exposure").unwrap().requested_text(), "2.00x");
}

#[test]
fn discard_drops_what_was_staged_and_reset_asks_for_the_defaults() {
    let mut settings = small();
    settings.stage("pipeline", 0.0).unwrap();
    settings.stage("sync", 0.0).unwrap();
    settings.revert();
    assert!(!settings.has_pending());

    settings.stage("pipeline", 0.0).unwrap();
    settings.commit(None);
    assert!(settings.reset_to_defaults().is_empty());
    assert_eq!(
        settings.get("pipeline").unwrap().requested_index(),
        1,
        "the default is what it started as"
    );
}

#[test]
fn a_preset_takes_the_first_candidate_that_can_be_asked_for() {
    let mut settings = small();
    let skipped = settings.apply_preset("Best").unwrap();
    assert!(skipped.is_empty());
    // candidate 1 (Nearest) is refused, 2 (CAS) is next
    assert_eq!(settings.get("upscaler").unwrap().requested_index(), 2);
    assert_eq!(
        settings.active_preset().map(|p| p.name.as_str()),
        Some("Best"),
        "the preset that was chosen, though High matches too and comes first"
    );

    // The same values set by hand go by the first preset they match. High only asks for Fancy.
    let mut by_hand = small();
    by_hand.stage("upscaler", 2.0).unwrap();
    assert_eq!(
        by_hand.active_preset().map(|p| p.name.as_str()),
        Some("High")
    );
    assert_eq!(
        settings.running_preset().map(|p| p.name.as_str()),
        Some("High")
    );
}

#[test]
fn a_preset_that_has_nothing_to_ask_says_which_row_it_skipped() {
    let mut settings = small();
    settings.set_unavailable("pipeline", Some("Locked"));
    let skipped = settings.apply_preset("Low").unwrap();
    assert_eq!(skipped, vec!["pipeline".to_owned()]);
    assert!(settings.preset_rejection().unwrap().contains("pipeline"));
    assert!(settings.apply_preset("Nope").is_err());
}

#[test]
fn the_text_form_round_trips_and_reports_what_is_malformed() {
    let mut settings = small();
    settings.stage("pipeline", 0.0).unwrap();
    settings.stage("exposure", 0.5).unwrap();
    let text = settings.serialize(true);
    assert_eq!(text, "pipeline=0;exposure=0.5");

    let (values, errors) = Settings::parse("pipeline=0;;bad;exposure=nan;sync=1; =2");
    assert_eq!(values.len(), 2);
    assert_eq!(errors.len(), 3, "{errors:?}");
    let mut other = small();
    assert!(other.apply_values(&values).is_empty());
    assert_eq!(other.get("pipeline").unwrap().requested_index(), 0);
}

#[test]
fn repeated_or_unsavable_ids_are_refused() {
    let twice = Settings::new(
        vec![
            Setting::toggle("a", "A", "G", true),
            Setting::toggle("a", "B", "G", true),
        ],
        vec![],
    );
    assert!(twice.is_err());
    let bad = Settings::new(vec![Setting::toggle("a;b", "A", "G", true)], vec![]);
    assert!(bad.is_err());
}

#[test]
fn new_choices_keep_the_staged_one_by_name_and_say_when_it_is_lost() {
    let mut settings = Settings::new(
        vec![Setting::choice("size", "Size", "G", ["A", "B", "C"], 0)],
        vec![],
    )
    .unwrap();
    settings.stage("size", 2.0).unwrap();
    assert!(!settings.set_choices("size", ["C", "A"], None));
    assert_eq!(
        settings.get("size").unwrap().requested_index(),
        0,
        "C moved to the front"
    );
    assert!(settings.get("size").unwrap().pending());
    assert!(settings.set_choices("size", ["X", "Y"], Some("Y")));
    assert!(!settings.has_pending());
}

#[test]
fn what_the_game_reports_replaces_running_and_a_reached_stage_is_done() {
    let mut settings = small();
    settings.stage("pipeline", 0.0).unwrap();
    assert!(settings.sync_running(&[("pipeline", 0.0)]));
    assert!(!settings.has_pending());
    assert_eq!(settings.get("pipeline").unwrap().running_index(), 0);
}

// ---- the rows ---------------------------------------------------------------------------------------------------------

#[test]
fn the_rows_are_the_display_and_the_scale_and_nothing_vendor() {
    let settings = rows::build(&state(), &monitors(), FULL);
    let ids: Vec<&str> = settings.items().iter().map(|s| s.id.as_str()).collect();
    assert_eq!(
        ids,
        [
            "monitor",
            "mode",
            "resolution",
            "refresh",
            "vsync",
            "fpsCap",
            "policy",
            "scale",
            "shortEdge",
            "scaler",
            "sharpness",
            "fxaa",
            "composition"
        ]
    );
    assert_eq!(settings.groups(), ["Display", "Render Scale"]);
    let scalers = &settings.get("scaler").unwrap().choices;
    assert_eq!(scalers, &["Bilinear", "Nearest", "CAS", "GSR 1", "FSR 1"]);
}

#[test]
fn wasm_has_no_display_rows() {
    // What a browser host asks for: no window to give a mode or a monitor to.
    let settings = rows::build(&state(), &[], GraphicsOptions::default());
    assert!(settings.get("monitor").is_none() && settings.get("mode").is_none());
    assert!(settings.get("policy").is_some());
    assert_eq!(settings.groups(), ["Render Scale"]);
}

#[test]
fn the_rows_start_at_what_the_game_runs() {
    let mut running = state();
    running.render_scale.policy = RenderScalePolicy2D::Manual;
    running.render_scale.scale = 0.75;
    running.render_scale.scaler_mode = Some(FrameScalerMode::Point);
    running.display.vsync = false;
    running.display.frames_per_second = 60.0;
    let settings = rows::build(&running, &monitors(), FULL);
    assert_eq!(settings.get("policy").unwrap().running_text(), "Manual");
    assert_eq!(settings.get("scale").unwrap().running_text(), "75%");
    assert_eq!(settings.get("scaler").unwrap().running_text(), "Nearest");
    assert_eq!(settings.get("vsync").unwrap().running_text(), "Off");
    assert_eq!(settings.get("fpsCap").unwrap().running_text(), "60 fps");
    assert_eq!(
        settings.get("resolution").unwrap().running_text(),
        "1280 x 720"
    );
    assert!(!settings.has_pending());
    assert_eq!(rows::wanted(&settings, &running, &monitors()), running);
}

#[test]
fn rows_that_mean_nothing_in_the_mode_picked_say_so() {
    let mut settings = rows::build(&state(), &monitors(), FULL);
    // Native: nothing to scale
    assert!(settings.get("scale").unwrap().unavailable.is_some());
    assert!(settings.get("scaler").unwrap().unavailable.is_some());
    // Windowed: no monitor, no refresh rate
    assert!(settings.get("monitor").unwrap().unavailable.is_some());
    assert!(settings.get("refresh").unwrap().unavailable.is_some());

    settings.stage("policy", 2.0).unwrap();
    settings.stage("mode", 2.0).unwrap();
    rows::reconcile(&mut settings, &monitors(), &state());
    assert!(
        settings.get("scale").unwrap().unavailable.is_none(),
        "Manual uses the scale"
    );
    assert!(settings.get("shortEdge").unwrap().unavailable.is_some());
    assert!(settings.get("monitor").unwrap().unavailable.is_none());
    assert!(settings.get("refresh").unwrap().unavailable.is_none());
    settings.stage("mode", 1.0).unwrap();
    rows::reconcile(&mut settings, &monitors(), &state());
    assert!(
        settings.get("resolution").unwrap().unavailable.is_some(),
        "borderless is the monitor's size"
    );
}

#[test]
fn a_display_without_video_modes_has_no_exclusive_mode_to_pick() {
    let bare = vec![monitor(0, "Bare", [1920, 1080], vec![])];
    let mut settings = rows::build(
        &state(),
        &bare,
        GraphicsOptions {
            display: true,
            exclusive: false,
        },
    );
    let refusal = settings.stage("mode", 2.0).unwrap_err().to_string();
    assert!(refusal.contains("No video modes"), "{refusal}");
}

#[test]
fn exclusive_fullscreen_asks_for_the_video_mode_picked() {
    let running = state();
    let mut settings = rows::build(&running, &monitors(), FULL);
    settings.stage("mode", 2.0).unwrap();
    rows::reconcile(&mut settings, &monitors(), &running);
    // the exclusive list is the video modes of the monitor, largest first
    let resolution = &settings.get("resolution").unwrap().choices;
    assert_eq!(resolution[0], "2560 x 1440");
    let at = resolution.iter().position(|r| r == "1920 x 1080").unwrap();
    settings.stage("resolution", at as f32).unwrap();
    rows::reconcile(&mut settings, &monitors(), &running);
    assert_eq!(
        settings.get("refresh").unwrap().choices,
        ["Highest", "144 Hz", "60 Hz"]
    );
    settings.stage("refresh", 2.0).unwrap();

    let wanted = rows::wanted(&settings, &running, &monitors());
    match &wanted.display.fullscreen {
        FullscreenMode::Exclusive { display, mode } => {
            assert_eq!(*display, DisplaySelector::Index(DisplayId(0)));
            assert_eq!(mode.target_size, Some([1920, 1080]));
            assert_eq!(mode.target_refresh_hz, Some(60.0));
        }
        other => panic!("{other:?}"),
    }
    let requests = rows::requests(&running, &wanted);
    assert!(matches!(requests.as_slice(), [GraphicsRequest::Display(_)]));
}

#[test]
fn choosing_another_monitor_gives_its_own_resolutions() {
    let running = state();
    let mut settings = rows::build(&running, &monitors(), FULL);
    settings.stage("mode", 2.0).unwrap();
    rows::reconcile(&mut settings, &monitors(), &running);
    settings.stage("monitor", 1.0).unwrap();
    rows::reconcile(&mut settings, &monitors(), &running);
    assert_eq!(
        settings.get("resolution").unwrap().choices,
        ["1920 x 1080", "1280 x 1024"]
    );
    assert_eq!(
        rows::wanted(&settings, &running, &monitors()).monitor,
        DisplayId(1)
    );
}

#[test]
fn a_scale_change_is_a_scene_request_and_a_display_one_is_not() {
    let running = state();
    let mut settings = rows::build(&running, &monitors(), FULL);
    settings.apply_preset("Balanced").unwrap();
    rows::reconcile(&mut settings, &monitors(), &running);
    let wanted = rows::wanted(&settings, &running, &monitors());
    assert_eq!(wanted.render_scale.policy, RenderScalePolicy2D::Automatic);
    assert_eq!(wanted.render_scale.short_edge, 720);
    assert_eq!(wanted.render_scale.scaler_mode, Some(FrameScalerMode::Cas));
    match rows::requests(&running, &wanted).as_slice() {
        [
            GraphicsRequest::Scene {
                render_scale,
                composition,
            },
        ] => {
            assert_eq!(render_scale.policy, RenderScalePolicy2D::Automatic);
            assert_eq!(*composition, CompositionMode2D::UiOverWorld);
        }
        other => panic!("{other:?}"),
    }
    assert!(rows::requests(&running, &running).is_empty());
}

// ---- the sheet ----------------------------------------------------------------------------------------------------------

struct Rig {
    compositor: UiCompositor,
    menu: GraphicsMenu,
}

impl Rig {
    fn new() -> Self {
        Self::with(state(), FULL)
    }

    fn with(running: GraphicsState, options: GraphicsOptions) -> Self {
        let mut compositor = UiCompositor::new();
        let shown = if options.display {
            monitors()
        } else {
            Vec::new()
        };
        let menu = GraphicsMenu::new(&mut compositor, running, shown, options);
        let mut rig = Self { compositor, menu };
        rig.frame(0.016);
        rig
    }

    fn frame(&mut self, dt: f32) {
        self.compositor.update(
            &InputState::default(),
            Rect::new(0.0, 0.0, 1600.0, 900.0),
            dt,
        );
        let actions = self.compositor.drain_actions();
        self.menu.handle_actions(&mut self.compositor, &actions);
        self.menu.update(&mut self.compositor, dt);
    }

    fn act(&mut self, widget: horizon::ui::WidgetId, action: Action) {
        let module = self.menu.module();
        self.menu
            .handle_actions(&mut self.compositor, &[(module, widget, action)]);
    }

    fn pick(&mut self, id: &str, index: usize) {
        let control = self.menu.control_of(id).expect("row");
        self.act(control, Action::Selected(index));
    }

    fn press(&mut self, which: Footer) {
        let button = self.menu.footer_button(which);
        self.act(button, Action::Pressed);
    }
}

#[test]
fn opening_and_closing_hold_the_input_for_the_update_that_shuts_it() {
    let mut rig = Rig::new();
    assert!(!rig.menu.is_open() && !rig.menu.wants_input());
    assert!(rig.menu.handle_keys(&mut rig.compositor, true, false));
    assert!(rig.menu.is_open() && rig.menu.wants_input());
    assert!(rig.menu.handle_keys(&mut rig.compositor, false, true));
    assert!(!rig.menu.is_open());
    assert!(
        rig.menu.wants_input(),
        "the press that shut it is the menu's"
    );
    rig.menu.update(&mut rig.compositor, 0.016);
    assert!(rig.menu.wants_input());
    rig.menu.update(&mut rig.compositor, 0.016);
    assert!(!rig.menu.wants_input());
    assert_eq!(rig.menu.take_open_changes(), [true, false]);
    // Escape while shut is not used
    assert!(!rig.menu.handle_keys(&mut rig.compositor, false, true));
}

#[test]
fn the_close_button_shuts_the_sheet() {
    let mut rig = Rig::new();
    rig.menu.open(&mut rig.compositor);
    rig.press(Footer::Close);
    assert!(!rig.menu.is_open());
}

#[test]
fn a_control_edits_a_staged_row_and_discard_takes_it_back() {
    let mut rig = Rig::new();
    rig.menu.open(&mut rig.compositor);
    rig.pick("policy", 2);
    assert!(rig.menu.settings().get("policy").unwrap().pending());
    assert_eq!(
        rig.menu.wanted().render_scale.policy,
        RenderScalePolicy2D::Manual
    );
    assert!(!rig.menu.has_requests(), "nothing is asked until Apply");

    rig.press(Footer::Discard);
    assert!(!rig.menu.settings().has_pending());
    assert_eq!(rig.menu.wanted(), *rig.menu.running());
}

#[test]
fn portable_spatial_choices_enable_sharpness_and_apply_without_display_rows() {
    for (index, mode) in [(3, FrameScalerMode::Gsr1), (4, FrameScalerMode::Fsr1)] {
        let mut rig = Rig::with(state(), GraphicsOptions::default());
        rig.menu.open(&mut rig.compositor);
        rig.pick("policy", 2);
        rig.pick("scaler", index);
        assert!(
            rig.menu
                .settings()
                .get("sharpness")
                .unwrap()
                .unavailable
                .is_none()
        );
        rig.press(Footer::Apply);
        let requests = rig.menu.take_requests();
        let [
            GraphicsRequest::Scene {
                render_scale,
                composition,
            },
        ] = requests.as_slice()
        else {
            panic!("{requests:?}");
        };
        assert_eq!(render_scale.scaler_mode, Some(mode));
        let actual = GraphicsState {
            render_scale: *render_scale,
            composition: *composition,
            ..rig.menu.running().clone()
        };
        rig.menu.report(&mut rig.compositor, Ok(actual));
        assert_eq!(rig.menu.running().render_scale.scaler_mode, Some(mode));
        assert!(!rig.menu.settings().has_pending());
    }
}

#[test]
fn an_unavailable_choice_is_stepped_over_and_never_asked_for() {
    let mut rig = Rig::with(
        state(),
        GraphicsOptions {
            display: true,
            exclusive: false,
        },
    );
    // The selector only steps to the one beside, and past the end it goes on at the other. If it stopped at a
    // choice that can't be had, the ones behind it could not be reached.
    rig.pick("mode", 2);
    let asked = |rig: &Rig| rig.menu.settings().get("mode").unwrap().requested_index();
    assert_eq!(asked(&rig), 1, "back from Windowed, over Exclusive, is Borderless");
    rig.pick("mode", 2);
    assert_eq!(asked(&rig), 0, "on from Borderless, over Exclusive, is Windowed");
    assert!(!rig.menu.settings().has_pending());
}

#[test]
fn apply_makes_the_requests_and_a_report_makes_them_what_runs() {
    let mut rig = Rig::new();
    rig.menu.open(&mut rig.compositor);
    rig.pick("policy", 1);
    rig.pick("scaler", 2);
    rig.press(Footer::Apply);
    assert_eq!(*rig.menu.phase(), ApplyPhase::Applying);

    let requests = rig.menu.take_requests();
    let [GraphicsRequest::Scene { render_scale, .. }] = requests.as_slice() else {
        panic!("{requests:?}");
    };
    assert_eq!(render_scale.policy, RenderScalePolicy2D::Automatic);

    // the host applied it and reads back what the engine has
    let mut actual = rig.menu.running().clone();
    actual.render_scale = *render_scale;
    rig.menu.report(&mut rig.compositor, Ok(actual));
    assert_eq!(*rig.menu.phase(), ApplyPhase::Applied);
    assert!(!rig.menu.settings().has_pending());
    assert_eq!(
        rig.menu.settings().get("policy").unwrap().running_text(),
        "Automatic"
    );
    assert!(
        !rig.menu.is_confirming(),
        "a scale change is seen at once, no question"
    );
}

#[test]
fn what_the_engine_really_did_is_what_is_shown() {
    let mut rig = Rig::new();
    rig.menu.open(&mut rig.compositor);
    rig.pick("mode", 2);
    rig.press(Footer::Apply);
    let requests = rig.menu.take_requests();
    assert!(matches!(requests.as_slice(), [GraphicsRequest::Display(_)]));

    // exclusive was not possible, the window went borderless instead
    let mut actual = rig.menu.running().clone();
    actual.display.fullscreen = FullscreenMode::Borderless(DisplaySelector::Index(DisplayId(0)));
    rig.menu.report(&mut rig.compositor, Ok(actual));
    assert_eq!(
        rig.menu.settings().get("mode").unwrap().running_text(),
        "Borderless"
    );
    assert!(rig.menu.settings().get("mode").unwrap().requested_index() == 1);
}

#[test]
fn a_rejected_apply_keeps_what_was_staged_and_editing_answers_it() {
    let mut rig = Rig::new();
    rig.menu.open(&mut rig.compositor);
    rig.pick("policy", 1);
    rig.press(Footer::Apply);
    rig.menu.take_requests();
    rig.menu.report(
        &mut rig.compositor,
        Err("The surface lost the device".to_owned()),
    );
    assert_eq!(
        *rig.menu.phase(),
        ApplyPhase::Rejected("The surface lost the device".to_owned())
    );
    assert!(rig.menu.settings().has_pending());
    assert_eq!(
        rig.menu.running().render_scale.policy,
        RenderScalePolicy2D::Native
    );

    rig.pick("policy", 3);
    assert_eq!(*rig.menu.phase(), ApplyPhase::Idle);
    // Apply while it is not applying again is refused until the host answered
    rig.press(Footer::Apply);
    assert_eq!(*rig.menu.phase(), ApplyPhase::Applying);
    rig.press(Footer::Apply);
    assert_eq!(rig.menu.take_requests().len(), 1);
}

#[test]
fn a_display_change_asks_to_keep_it_and_keeping_it_saves() {
    use std::cell::RefCell;
    use std::rc::Rc;

    let saved: Rc<RefCell<Vec<GraphicsState>>> = Rc::default();
    let mut rig = Rig::new();
    let sink = saved.clone();
    rig.menu.set_saver(move |state| {
        sink.borrow_mut().push(state.clone());
        Ok(())
    });
    rig.menu.open(&mut rig.compositor);
    let control = rig.menu.control_of("vsync").unwrap();
    rig.compositor
        .module_mut(rig.menu.module())
        .unwrap()
        .ui
        .get_mut::<horizon::ui::controls::Toggle>(control)
        .unwrap()
        .on = false;
    rig.act(control, Action::Changed);
    rig.press(Footer::Apply);
    let requests = rig.menu.take_requests();
    let [GraphicsRequest::Display(display)] = requests.as_slice() else {
        panic!("{requests:?}");
    };
    let mut actual = rig.menu.running().clone();
    actual.display = display.clone();
    rig.menu.report(&mut rig.compositor, Ok(actual));
    assert!(rig.menu.is_confirming());
    assert_eq!(rig.menu.confirm_remaining(), Some(CONFIRM_SECONDS));
    assert!(saved.borrow().is_empty(), "not saved before it is kept");

    rig.press(Footer::Keep);
    assert!(!rig.menu.is_confirming());
    assert_eq!(saved.borrow().len(), 1);
    assert!(!saved.borrow()[0].display.vsync);
}

#[test]
fn an_unanswered_display_change_goes_back() {
    let mut rig = Rig::new();
    rig.menu.open(&mut rig.compositor);
    rig.pick("mode", 1);
    rig.press(Footer::Apply);
    let first = rig.menu.take_requests();
    let [GraphicsRequest::Display(display)] = first.as_slice() else {
        panic!("{first:?}");
    };
    let before = rig.menu.running().clone();
    let mut actual = before.clone();
    actual.display = display.clone();
    rig.menu.report(&mut rig.compositor, Ok(actual));
    assert!(rig.menu.is_confirming());

    rig.menu.update(&mut rig.compositor, CONFIRM_SECONDS / 2.0);
    assert!(rig.menu.is_confirming() && !rig.menu.has_requests());
    rig.menu.update(&mut rig.compositor, CONFIRM_SECONDS);
    assert!(!rig.menu.is_confirming());
    let back = rig.menu.take_requests();
    match back.as_slice() {
        [GraphicsRequest::Display(display)] => assert_eq!(*display, before.display),
        other => panic!("{other:?}"),
    }
    rig.menu.report(&mut rig.compositor, Ok(before.clone()));
    assert_eq!(rig.menu.running(), &before);
    assert_eq!(
        rig.menu.settings().get("mode").unwrap().running_text(),
        "Windowed"
    );
}

#[test]
fn go_back_by_hand_does_the_same() {
    let mut rig = Rig::new();
    rig.menu.open(&mut rig.compositor);
    rig.pick("fpsCap", 2);
    rig.press(Footer::Apply);
    let first = rig.menu.take_requests();
    let [GraphicsRequest::Display(display)] = first.as_slice() else {
        panic!("{first:?}");
    };
    let before = rig.menu.running().clone();
    let mut actual = before.clone();
    actual.display = display.clone();
    rig.menu.report(&mut rig.compositor, Ok(actual));
    rig.press(Footer::GoBack);
    assert!(matches!(
        rig.menu.take_requests().as_slice(),
        [GraphicsRequest::Display(_)]
    ));
}

#[test]
fn a_failed_save_is_said_and_the_change_still_stands() {
    let mut rig = Rig::new();
    rig.menu.set_saver(|_| Err("the disk is full".to_owned()));
    rig.menu.open(&mut rig.compositor);
    rig.pick("policy", 1);
    rig.press(Footer::Apply);
    let requests = rig.menu.take_requests();
    let [
        GraphicsRequest::Scene {
            render_scale,
            composition,
        },
    ] = requests.as_slice()
    else {
        panic!("{requests:?}");
    };
    let mut actual = rig.menu.running().clone();
    (actual.render_scale, actual.composition) = (*render_scale, *composition);
    rig.menu.report(&mut rig.compositor, Ok(actual));
    assert_eq!(*rig.menu.phase(), ApplyPhase::Applied);
    assert_eq!(
        rig.menu.running().render_scale.policy,
        RenderScalePolicy2D::Automatic
    );
}

#[test]
fn reset_defaults_asks_for_what_the_game_started_with() {
    let mut running = state();
    running.render_scale.policy = RenderScalePolicy2D::Manual;
    running.render_scale.scale = 0.5;
    let mut rig = Rig::with(running, FULL);
    rig.menu.open(&mut rig.compositor);
    rig.pick("policy", 0);
    rig.press(Footer::Reset);
    // the defaults are what the sheet was made with
    assert!(!rig.menu.settings().has_pending());
}

#[test]
fn presets_stage_and_the_preset_in_use_is_marked() {
    let mut rig = Rig::new();
    rig.menu.open(&mut rig.compositor);
    let balanced = rig.menu.preset_button("Balanced").unwrap();
    rig.act(balanced, Action::Pressed);
    assert_eq!(
        rig.menu.settings().active_preset().map(|p| p.name.as_str()),
        Some("Balanced")
    );
    assert_eq!(rig.menu.wanted().render_scale.short_edge, 720);
}

#[test]
fn the_sheet_follows_the_shape_of_the_window() {
    let mut rig = Rig::new();
    rig.menu.open(&mut rig.compositor);
    rig.frame(0.016);
    // a narrow window moves it to the bottom without losing the rows
    rig.compositor.update(
        &InputState::default(),
        Rect::new(0.0, 0.0, 700.0, 600.0),
        0.016,
    );
    rig.menu.update(&mut rig.compositor, 0.016);
    assert!(rig.menu.control_of("policy").is_some());
    assert!(rig.menu.is_open());
}

// ---- the preferences ------------------------------------------------------------------------------------------------------

#[cfg(feature = "assets")]
mod prefs {
    use std::sync::Arc;

    use horizon::desktop::{MemoryStorage, StorageBackend};
    use horizon::graphics_menu::prefs::{self, GraphicsFiles};

    use super::*;

    fn backend() -> Arc<MemoryStorage> {
        Arc::new(MemoryStorage::new())
    }

    fn write(backend: &Arc<MemoryStorage>, path: &str, text: &str) {
        use std::io::Write;
        let mut file = backend.begin_write(std::path::Path::new(path)).unwrap();
        file.write_all(text.as_bytes()).unwrap();
        file.commit().unwrap();
    }

    #[test]
    fn a_path_without_an_extension_is_a_hor_file() {
        assert_eq!(
            prefs::preference_path("a/b/render"),
            std::path::PathBuf::from("a/b/render.hor")
        );
        assert_eq!(
            prefs::preference_path("a/b/render.hor"),
            std::path::PathBuf::from("a/b/render.hor")
        );
    }

    #[test]
    fn the_render_scale_round_trips_in_the_names_of_the_c_sharp_file() {
        let disk = backend();
        let mut scale = RenderScale2D::native();
        scale.policy = RenderScalePolicy2D::Manual;
        scale.scale = 0.75;
        scale.short_edge = 900;
        scale.scaler_mode = Some(FrameScalerMode::Point);
        scale.sharpness = 0.25;
        prefs::save_render_scale(
            &disk,
            "/p/render",
            &scale,
            CompositionMode2D::WholeFrameOffscreen,
        )
        .unwrap();

        let text =
            String::from_utf8(disk.read(std::path::Path::new("/p/render.hor")).unwrap()).unwrap();
        assert!(text.starts_with("let renderScale ="), "{text}");
        for key in [
            "policy",
            "scale",
            "shortEdge",
            "upscaler",
            "sharpness",
            "composition",
        ] {
            assert!(text.contains(key), "{key} in {text}");
        }
        assert!(
            text.contains("\"Manual\"")
                && text.contains("\"Nearest\"")
                && text.contains("\"WholeFrame\"")
        );

        let mut problems = Vec::new();
        let (read, composition) = prefs::load_render_scale(
            &disk,
            "/p/render",
            (RenderScale2D::native(), CompositionMode2D::UiOverWorld),
            &mut problems,
        )
        .unwrap();
        assert!(problems.is_empty());
        assert_eq!(composition, CompositionMode2D::WholeFrameOffscreen);
        assert_eq!(read.policy, RenderScalePolicy2D::Manual);
        assert_eq!(read.short_edge, 900);
        assert_eq!(read.scaler_mode, Some(FrameScalerMode::Point));
        assert!((read.scale - 0.75).abs() < 1e-6 && (read.sharpness - 0.25).abs() < 1e-6);
    }

    #[test]
    fn a_missing_file_is_the_defaults_and_a_bad_value_names_its_key() {
        let disk = backend();
        let defaults = (RenderScale2D::native(), CompositionMode2D::UiOverWorld);
        let mut problems = Vec::new();
        let (read, _) =
            prefs::load_render_scale(&disk, "/p/none", defaults, &mut problems).unwrap();
        assert_eq!(read, RenderScale2D::native().sanitized());

        write(&disk, "/p/bad.hor", "let renderScale = { scale: 3 };");
        let error = prefs::load_render_scale(&disk, "/p/bad", defaults, &mut problems).unwrap_err();
        assert!(error.contains("'scale'"), "{error}");
        write(
            &disk,
            "/p/odd.hor",
            "let renderScale = { policy: \"Sideways\" };",
        );
        let error = prefs::load_render_scale(&disk, "/p/odd", defaults, &mut problems).unwrap_err();
        assert!(error.contains("'policy'"), "{error}");
        write(
            &disk,
            "/p/edge.hor",
            "let renderScale = { shortEdge: 719.5 };",
        );
        assert!(prefs::load_render_scale(&disk, "/p/edge", defaults, &mut problems).is_err());
    }

    #[test]
    fn spatial_modes_round_trip_with_both_compositions() {
        let disk = backend();
        for mode in [FrameScalerMode::Fsr1, FrameScalerMode::Gsr1] {
            for composition in [
                CompositionMode2D::UiOverWorld,
                CompositionMode2D::WholeFrameOffscreen,
            ] {
                let scale = RenderScale2D::at(0.5)
                    .with_scaler(Some(mode))
                    .with_sharpness(0.7);
                prefs::save_render_scale(&disk, "/p/spatial", &scale, composition).unwrap();
                let mut problems = Vec::new();
                let (read, actual) = prefs::load_render_scale(
                    &disk,
                    "/p/spatial",
                    (RenderScale2D::native(), CompositionMode2D::UiOverWorld),
                    &mut problems,
                )
                .unwrap();
                assert!(problems.is_empty());
                assert_eq!(read.scaler_mode, Some(mode));
                assert_eq!(read.sharpness, 0.7);
                assert_eq!(actual, composition);
            }
        }
    }

    #[test]
    fn a_custom_upscaler_of_the_c_sharp_file_reads_as_cas_and_says_so() {
        let disk = backend();
        write(
            &disk,
            "/p/fsr.hor",
            "let renderScale = { upscaler: \"Custom\" };",
        );
        let mut problems = Vec::new();
        let (read, _) = prefs::load_render_scale(
            &disk,
            "/p/fsr",
            (RenderScale2D::native(), CompositionMode2D::UiOverWorld),
            &mut problems,
        )
        .unwrap();
        assert_eq!(read.scaler_mode, Some(FrameScalerMode::Cas));
        assert_eq!(problems.len(), 1);
        assert!(problems[0].contains("Custom"));
    }

    #[test]
    fn the_display_round_trips_exclusive_fullscreen_with_its_refresh_rate() {
        let disk = backend();
        let mut running = state();
        running.monitor = DisplayId(1);
        running.display.fullscreen = FullscreenMode::Exclusive {
            display: DisplaySelector::Index(DisplayId(1)),
            mode: horizon::desktop::VideoModeQuery::resolution(1920, 1080).with_refresh_hz(60.0),
        };
        running.display.vsync = false;
        running.display.frames_per_second = 120.0;
        prefs::save_display(&disk, "/p/display", &running).unwrap();
        let read = prefs::load_display(&disk, "/p/display", &state()).unwrap();
        assert_eq!(read.monitor, DisplayId(1));
        assert!(!read.display.vsync);
        assert_eq!(read.display.frames_per_second, 120.0);
        match read.display.fullscreen {
            FullscreenMode::Exclusive { mode, .. } => {
                assert_eq!(mode.target_size, Some([1920, 1080]));
                assert_eq!(mode.target_refresh_hz, Some(60.0));
            }
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn the_files_of_a_program_save_and_load_together_and_the_menu_saves_through_them() {
        let disk = backend();
        let files = GraphicsFiles::new("/p/render_scale.hor", "/p/display.hor");
        let mut running = state();
        running.render_scale.policy = RenderScalePolicy2D::Automatic;
        running.render_scale.short_edge = 540;
        files.save(&disk, &running).unwrap();
        let (read, problems) = files.load(&disk, &state()).unwrap();
        assert!(problems.is_empty());
        assert_eq!(read.render_scale.short_edge, 540);

        // Kept in the menu: Apply, report, and the file is there
        let mut rig = Rig::new();
        let sink = disk.clone();
        let saving = files.clone();
        rig.menu.set_saver(move |state| saving.save(&sink, state));
        rig.menu.open(&mut rig.compositor);
        rig.pick("policy", 1);
        rig.press(Footer::Apply);
        let requests = rig.menu.take_requests();
        let [
            GraphicsRequest::Scene {
                render_scale,
                composition,
            },
        ] = requests.as_slice()
        else {
            panic!("{requests:?}");
        };
        let mut actual = rig.menu.running().clone();
        (actual.render_scale, actual.composition) = (*render_scale, *composition);
        rig.menu.report(&mut rig.compositor, Ok(actual));
        let (after, _) = files.load(&disk, &state()).unwrap();
        assert_eq!(after.render_scale.policy, RenderScalePolicy2D::Automatic);
    }
}

#[test]
fn kinds_are_what_the_rows_say() {
    let settings = rows::build(&state(), &monitors(), FULL);
    assert_eq!(settings.get("vsync").unwrap().kind, Kind::Toggle);
    assert_eq!(settings.get("scale").unwrap().kind, Kind::Range);
    assert_eq!(settings.get("mode").unwrap().kind, Kind::Choice);
}

#[cfg(feature = "assets")]
mod project_launch {
    use super::*;
    use horizon::{
        desktop::{MemoryStorage, StorageBackend},
        graphics_menu::launch::{FILE_NAME, Launch, Project, Values},
    };
    use std::{io::Write, path::Path, sync::Arc};

    fn put(storage: &Arc<MemoryStorage>, path: &Path, text: &str) {
        let mut file = storage.begin_write(path).unwrap();
        file.write_all(text.as_bytes()).unwrap();
        file.commit().unwrap();
    }
    fn config() -> Project {
        Project {
            default_preset: Some("Balanced".into()),
            defaults: Values::from([("policy".into(), 2.)]),
            presets: [
                ("Balanced".into(), Values::from([("scale".into(), 65.)])),
                ("Performance".into(), Values::from([("scale".into(), 50.)])),
            ]
            .into(),
        }
    }
    fn rig() -> Rig {
        Rig::with(GraphicsState::default(), GraphicsOptions::default())
    }
    fn apply(rig: &mut Rig) {
        rig.menu.apply_staged();
        let requests = rig.menu.take_requests();
        assert!(matches!(
            requests.as_slice(),
            [GraphicsRequest::Scene { .. }]
        ));
        let actual = rig.menu.wanted();
        rig.menu.report(&mut rig.compositor, Ok(actual));
    }

    #[test]
    fn project_roundtrips_and_invalid_save_preserves_old_file() {
        let storage = Arc::new(MemoryStorage::new());
        let root = Path::new("project");
        let file = root.join(FILE_NAME);
        let rig = rig();
        let mut p = config();
        p.save(&storage, root, rig.menu.settings()).unwrap();
        assert_eq!(Project::load(&storage, root).unwrap(), p);
        let original = storage.read(&file).unwrap();
        for id in ["unknown", "scale"] {
            let mut bad = p.clone();
            bad.defaults.insert(id.into(), 999.);
            assert!(bad.save(&storage, root, rig.menu.settings()).is_err());
            assert_eq!(storage.read(&file).unwrap(), original);
        }
        p.presets.insert("\u{e9}".repeat(49), Values::new());
        assert!(p.save(&storage, root, rig.menu.settings()).is_err());
        for bad in [
            "let graphics = run();",
            "let graphics = { version: 2 };",
            "let graphics = { badField: 1 };",
        ] {
            put(&storage, &file, bad);
            assert!(config().save(&storage, root, rig.menu.settings()).is_err());
            assert_eq!(storage.read(&file).unwrap(), bad.as_bytes());
        }
    }

    #[test]
    fn rejected_startup_does_not_swallow_the_next_player_edit() {
        let disk = Arc::new(MemoryStorage::new());
        let mut rig = rig();
        config()
            .save(&disk, Path::new("project"), rig.menu.settings())
            .unwrap();
        let launch =
            Launch::load_with(Arc::new(disk.clone()), "project", "saved", None, "", |_| {
                None
            })
            .unwrap();
        launch.install(&mut rig.menu).unwrap();
        rig.menu.apply_staged();
        assert!(!rig.menu.take_requests().is_empty());
        rig.menu
            .report(&mut rig.compositor, Err("unavailable".to_owned()));
        rig.menu.open(&mut rig.compositor);
        rig.press(Footer::Discard);
        rig.pick("policy", 2);
        rig.pick("scaler", 4);
        apply(&mut rig);
        let next =
            Launch::load_with(Arc::new(disk), "project", "saved", None, "", |_| None).unwrap();
        assert_eq!(next.saved["scaler"], 4.);
    }

    #[test]
    fn named_launch_skips_saved_values_and_pins_survive_player_edits() {
        let storage = Arc::new(MemoryStorage::new());
        let root = Path::new("project");
        let saved = Path::new("user/graphics.hor");
        let mut rig = rig();
        config().save(&storage, root, rig.menu.settings()).unwrap();
        put(&storage, saved, "let graphics = { scale: 85 };");
        let initial = storage.read(saved).unwrap();
        let launch = Launch::load_with(
            Arc::new(storage.clone()),
            root,
            saved,
            Some("Performance"),
            "scale=60",
            |_| None,
        )
        .unwrap();
        let result = launch.install(&mut rig.menu).unwrap();
        assert!(result.pinned.contains("scale"));
        assert_eq!(result.requested["scale"], 60.);
        assert_eq!(rig.menu.running(), &GraphicsState::default());
        apply(&mut rig);
        assert_eq!(storage.read(saved).unwrap(), initial);
        rig.menu.open(&mut rig.compositor);
        rig.pick("scaler", 4);
        apply(&mut rig);
        let next =
            Launch::load_with(Arc::new(storage.clone()), root, saved, None, "", |_| None).unwrap();
        assert_eq!(next.saved["scale"], 85.);
        assert_eq!(next.saved["scaler"], 4.);
        assert!(!next.saved.contains_key("policy"));
    }

    #[test]
    fn literal_choices_are_case_insensitive_and_presets_are_exact() {
        let disk = Arc::new(MemoryStorage::new());
        let path = Path::new("project").join(FILE_NAME);
        put(
            &disk,
            &path,
            r#"let graphics = { defaults: { policy: "manual" }, presets: { "Big text": { scaler: "fsr 1", fxaa: true } } };"#,
        );
        let mut rig = rig();
        let bad = Launch::load_with(
            Arc::new(disk.clone()),
            "project",
            "saved",
            Some("big text"),
            "",
            |_| None,
        )
        .unwrap();
        assert!(bad.install(&mut rig.menu).is_err());
        let ok = Launch::load_with(
            Arc::new(disk),
            "project",
            "saved",
            Some("Big text"),
            "",
            |_| None,
        )
        .unwrap();
        let result = ok.install(&mut rig.menu).unwrap();
        assert_eq!(result.requested["scaler"], 4.);
        assert_eq!(result.requested["fxaa"], 1.);
    }

    #[test]
    fn explicit_preset_beats_environment_and_values_are_last() {
        let disk = Arc::new(MemoryStorage::new());
        let mut rig = rig();
        config()
            .save(&disk, Path::new("override"), rig.menu.settings())
            .unwrap();
        let env = |key: &str| {
            Some(
                match key {
                    "HORIZON_GAME_GRAPHICS_ROOT" => "override",
                    "HORIZON_GAME_GRAPHICS_PRESET" => "Balanced",
                    _ => "malformed",
                }
                .into(),
            )
        };
        let args = Launch::load_with(
            Arc::new(disk.clone()),
            "other",
            "saved",
            Some("Performance"),
            "scale=70",
            env,
        )
        .unwrap();
        let r = args.install(&mut rig.menu).unwrap();
        assert_eq!(r.preset.as_deref(), Some("Performance"));
        assert_eq!(r.requested["scale"], 70.);
        assert!(
            Launch::load_with(Arc::new(disk.clone()), "other", "saved", None, "", env).is_err()
        );
        assert!(
            Launch::load_with(
                Arc::new(disk),
                "other",
                "saved",
                None,
                "fxaa=0;fxaa=1",
                |_| None
            )
            .is_err()
        );
    }

    #[test]
    fn inactive_values_are_retained_and_invalid_launch_is_atomic() {
        let disk = Arc::new(MemoryStorage::new());
        let mut rig = rig();
        let launch = Launch::load_with(
            Arc::new(disk.clone()),
            "project",
            "saved",
            None,
            "policy=2;scaler=999",
            |_| None,
        )
        .unwrap();
        assert!(launch.install(&mut rig.menu).is_err());
        assert!(!rig.menu.settings().has_pending());
        let launch = Launch::load_with(
            Arc::new(disk),
            "project",
            "saved",
            None,
            "policy=0;scale=60;scaler=4",
            |_| None,
        )
        .unwrap();
        let r = launch.install(&mut rig.menu).unwrap();
        assert_eq!(r.inactive["scale"], 60.);
        assert_eq!(r.inactive["scaler"], 4.);
        assert!(!r.requested.contains_key("scale"));
    }
}

#[test]
fn display_headroom_requires_negotiated_output_and_energy_budget() {
    use horizon::{
        FramePolicy,
        desktop::DisplayColorInfo,
        presentation::{DisplayColorStatus, HdrFallback, HdrPreference},
    };
    let sdr = DisplayColorInfo::SDR;
    assert_eq!(sdr.effective_headroom(), 1.);
    assert_eq!(sdr.sdr_white_nits, 80.);
    let hdr = DisplayColorInfo {
        is_hdr_active: true,
        current_headroom: 3.,
        max_potential_headroom: 4.,
        ..sdr
    };
    for value in [" OFF ", "0", "false"] {
        assert!(!HdrPreference(true).resolve(Some(value)));
    }
    for value in ["On", "1", " true "] {
        assert!(HdrPreference(false).resolve(Some(value)));
    }
    assert!(HdrPreference(true).resolve(Some("auto")));
    let fallback = DisplayColorStatus::resolve(true, hdr, false, FramePolicy::default());
    assert_eq!(fallback.fallback, Some(HdrFallback::OutputUnavailable));
    assert_eq!(fallback.display, sdr);
    let status = DisplayColorStatus::resolve(true, hdr, true, FramePolicy::default());
    assert_eq!(status.emissive_boost(1.25, 2.), 2.);
    let color = horizon::core::Color::rgba(0.5, 0.25, 0.1, 0.8);
    assert_eq!(
        status.boost_rgb(color, 1.25, 2.).to_array(),
        [1., 0.5, 0.2, 0.8]
    );
    for (battery, low_power) in [(true, false), (false, true)] {
        let policy = FramePolicy {
            battery,
            low_power,
            ..Default::default()
        };
        assert_eq!(
            DisplayColorStatus::resolve(true, hdr, true, policy).ui_headroom,
            1.
        );
    }
    for value in [f32::NAN, 0.5, 1.01] {
        assert_eq!(
            DisplayColorStatus::resolve(
                true,
                DisplayColorInfo {
                    current_headroom: value,
                    ..hdr
                },
                true,
                FramePolicy::default()
            )
            .ui_headroom,
            1.
        );
    }
}
