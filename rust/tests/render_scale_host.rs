//! Host decisions on the same CPU path used before encoding a presented frame.
use horizon::presentation::*;

fn frame(id: u64, ms: f64) -> RenderScaleFrame {
    RenderScaleFrame::new([1920, 1080], 1., 16384).with_gpu_frame(ms, id)
}

fn adaptive() -> RenderScaleChoice {
    let policy = AdaptiveRenderScale {
        target_gpu_ms: 10.,
        min_scale: 0.5,
        max_scale: 1.,
        step: 0.05,
        max_step_down: 0.10,
        max_step_up: 0.10,
        scale_down_samples: 2,
        scale_up_samples: 2,
        scale_down_cooldown_frames: 0,
        scale_up_cooldown_frames: 0,
        smoothing: 1.,
        ..Default::default()
    };
    RenderScaleChoice::new(RenderScale2D::adaptive_budget(
        policy,
        FrameScalerMode::Fsr1,
        0.25,
    ))
}

#[test]
fn only_distinct_attached_frames_adjust_the_plan() {
    let mut host = RenderScaleHost::default();
    let choice = adaptive();
    assert!(!host.adaptive_state().active);
    let first = host.step(choice, frame(1, 18.));
    assert!(first.changed && !first.plan.active());
    assert_eq!(first.plan.policy, RenderScalePolicy2D::Adaptive);
    assert!(host.adaptive_state().active);
    let before = host.adaptive_state();
    assert!(!host.step(choice, frame(1, 18.)).changed);
    assert!(!host.step(choice, frame(2, 18.).without_surface()).changed);
    assert_eq!(host.adaptive_state(), before);
    let dropped = host.step(choice, frame(3, 18.));
    assert!(dropped.changed && dropped.plan.active());
    assert_eq!(dropped.plan.scene_extent, [1728, 972]);
    assert_eq!(dropped.plan.effective_scaler, Some(FrameScalerMode::Fsr1));
    assert!((dropped.plan.requested_scale - 0.9).abs() < 0.0001);
    for id in [4, 5] {
        assert!(!host.step(choice, frame(id, 10.)).changed);
    }
    let fallback =
        host.step_with_availability(choice, frame(5, 10.), |mode| mode != FrameScalerMode::Fsr1);
    assert_eq!(fallback.plan.scene_extent, [1728, 972]);
    assert_eq!(fallback.plan.requested_scaler, Some(FrameScalerMode::Fsr1));
    assert_eq!(fallback.plan.effective_scaler, Some(FrameScalerMode::Cas));
    assert!(fallback.plan.fallback.is_some());
    host.step(choice, frame(6, 4.));
    let recovered = host.step(choice, frame(7, 4.));
    assert!(!recovered.plan.active());
    assert_eq!(recovered.plan.scene_extent, [1920, 1080]);
    let native = host.step(RenderScaleChoice::native(), frame(8, 25.));
    assert!(!native.plan.active() && !host.adaptive_state().active);
    assert_eq!(native.plan.policy, RenderScalePolicy2D::Native);
    assert_eq!(host.plan(), Some(&native.plan));
}

#[test]
fn missing_times_never_become_fake_fast_frames() {
    let mut host = RenderScaleHost::default();
    let mut choice = adaptive();
    choice.scale.adaptive.initial_scale = Some(0.8);
    for id in 1..=6 {
        host.step(choice, frame(id, 0.));
        assert!(!host.adaptive_state().has_valid_sample);
        assert!((host.adaptive_state().scale - 0.8).abs() < 0.0001);
    }
    choice.scale.gpu_frame_ms = Some(18.);
    host.step(choice, frame(7, 4.));
    assert_eq!(host.adaptive_state().last_gpu_ms, 18.);
    let before = host.adaptive_state();
    host.step(
        choice,
        RenderScaleFrame::new([0, 1080], 2., 16384).with_gpu_frame(18., 8),
    );
    assert_eq!(host.adaptive_state(), before);
}

#[test]
fn automatic_short_edge_uses_physical_pixels_across_dpi_changes() {
    let mut host = RenderScaleHost::default();
    let mobile = RenderScaleEnvironment::startup(None, true, "mobile", |_| None, |m| panic!("{m}"));
    assert_eq!(mobile.scale.policy, RenderScalePolicy2D::Automatic);
    assert_eq!(mobile.scale.sanitized().short_edge, 720);
    for density in [1., 2., 3.5, f32::NAN] {
        let plan = host
            .step(mobile, RenderScaleFrame::new([2560, 1600], density, 16384))
            .plan;
        assert_eq!(plan.scene_extent, [1152, 720]);
        assert_ne!(plan.scene_extent, [1280, 800]);
        assert!((plan.requested_scale - 0.45).abs() < 0.0001);
        assert!((plan.effective_scale - 0.45).abs() < 0.0001);
    }
    let desktop =
        RenderScaleEnvironment::startup(None, false, "desktop", |_| None, |m| panic!("{m}"));
    assert_eq!(desktop.scale.policy, RenderScalePolicy2D::Native);
    assert!(!host.step(desktop, frame(1, 0.)).plan.active());
}

#[test]
fn custom_fallback_changes_are_observable_without_overwriting_the_choice() {
    let mut host = RenderScaleHost::default();
    let mut choice = RenderScaleChoice::new(RenderScale2D::at(0.75));
    host.step(choice, frame(1, 0.));
    choice.custom_upscaler = true;
    let step = host.step(choice, frame(2, 0.));
    assert!(step.changed);
    assert_eq!(step.plan.fallback, Some(CUSTOM_UNAVAILABLE));
    assert_eq!(step.plan.effective_scaler, Some(FrameScalerMode::Cas));
    assert!(!host.step(choice, frame(3, 0.)).changed);
    choice.scale.scale = 0.3;
    choice.scale.beyond_limit = UpscaleLimit::Bilinear;
    let far = host.step(choice, frame(4, 0.));
    assert_eq!(far.plan.effective_scaler, Some(FrameScalerMode::Linear));
    assert_eq!(far.plan.fallback, Some(CUSTOM_UNAVAILABLE_BEYOND_LIMIT));
    assert!(choice.custom_upscaler);
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn startup_override_then_menu_choice_survives_ticks_and_resize() {
    use horizon::{
        EngineConfig, GameEngine,
        graphics_menu::rows::{self, GraphicsRequest, GraphicsState},
    };
    use std::{env, process::Command};
    const CHILD: &str = "HORIZON_SCALE_HOST_TEST";
    if env::var(CHILD).as_deref() != Ok("child") {
        let result = Command::new(env::current_exe().unwrap())
            .args([
                "--exact",
                "startup_override_then_menu_choice_survives_ticks_and_resize",
                "--nocapture",
            ])
            .env(CHILD, "child")
            .env_remove("HORIZON_INPUT_SCRIPT")
            .env(RenderScaleEnvironment::SCALE, "75%")
            .env(RenderScaleEnvironment::UPSCALER, "custom")
            .env(RenderScaleEnvironment::SHARPNESS, "bad")
            .env(RenderScaleEnvironment::COMPOSITION, "whole")
            .output()
            .unwrap();
        assert!(
            result.status.success() && String::from_utf8_lossy(&result.stdout).contains("1 passed"),
            "{result:?}"
        );
        let warning = String::from_utf8_lossy(&result.stderr);
        assert_eq!(
            warning
                .matches("[scale-test] HORIZON_UPSCALER_SHARPNESS")
                .count(),
            1,
            "{warning}"
        );
        return;
    }
    let configured = RenderScaleChoice::new(RenderScale2D::at(0.5).with_sharpness(0.4));
    let mut engine = GameEngine::new_with_render_scale(
        EngineConfig::new("scale-test", 1920, 1080),
        Some(configured),
    );
    let initial = engine.tick(0.016).presentation.scale_choice();
    assert_eq!(initial.scale.scale, 0.75);
    assert_eq!(initial.scale.sharpness, 0.4);
    assert!(initial.custom_upscaler);
    assert_eq!(initial.composition, CompositionMode2D::WholeFrameOffscreen);
    let from = GraphicsState {
        render_scale: initial.scale,
        composition: initial.composition,
        ..Default::default()
    };
    let to = GraphicsState {
        render_scale: RenderScale2D::at(0.5).with_scaler(Some(FrameScalerMode::Point)),
        composition: CompositionMode2D::UiOverWorld,
        ..Default::default()
    };
    let requests = rows::requests(&from, &to);
    let [
        GraphicsRequest::Scene {
            render_scale,
            composition,
        },
    ] = requests.as_slice()
    else {
        panic!("expected scene-only menu change")
    };
    engine.set_presentation(
        engine
            .frame()
            .presentation
            .clone()
            .with_render_scale(*render_scale)
            .with_composition(*composition),
    );
    for size in [[1920, 1080], [1280, 720], [1920, 1080]] {
        engine.resize(size, 2.);
        let selected = engine.tick(0.016).presentation.scale_choice();
        assert_eq!(selected.scale, to.render_scale);
        assert_eq!(selected.composition, to.composition);
        assert!(!selected.custom_upscaler);
    }
}
