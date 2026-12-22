//! Policy tests for `horizon::presentation::scaling` covering C# `AdaptiveRenderScaleTests`,
//! `RenderScale720pTests`, `AutomaticRenderScaleTests`, `UpscalerFallbackTests`,
//! `RenderScaleEnvironment`, `RenderScaleStepper`, and CAS/FSR 1/GSR 1 reach contracts.
//!
//! Pure CPU tests: no process environment mutation, no real settings files, no GPU.

use std::collections::HashMap;

use horizon::graphics::effects::CasConstants;
use horizon::pipeline2d::CompositionMode2D;
use horizon::presentation::scaling::{
    AdaptiveRenderScale, AdaptiveRenderScaleController, AdaptiveRenderScaleState,
    AdaptiveScaleAction, CUSTOM_UNAVAILABLE, CUSTOM_UNAVAILABLE_BEYOND_LIMIT, DEFAULT_SHORT_EDGE,
    DensityRenderScale, FEWEST_SHORT_EDGE, RenderScale2D, RenderScaleChoice,
    RenderScaleEnvironment, RenderScaleFrame, RenderScalePlan2D, RenderScalePolicy2D,
    RenderScaleStepper, SMALLEST_RENDER_SCALE, resolve_available_plan,
};
use horizon::presentation::{FrameScalerMode, UpscaleLimit};

const MAX: u32 = 16_384;

fn plan(settings: RenderScale2D, w: u32, h: u32, density: f32) -> RenderScalePlan2D {
    RenderScalePlan2D::compute(settings, [w, h], density, MAX, None)
}

fn near(actual: f32, expected: f32, eps: f32) {
    assert!(
        (actual - expected).abs() <= eps,
        "{actual} is not within {eps} of {expected}"
    );
}

fn near_f64(actual: f64, expected: f64, eps: f64) {
    assert!(
        (actual - expected).abs() <= eps,
        "{actual} is not within {eps} of {expected}"
    );
}

fn map_lookup<'a>(entries: &'a [(&'a str, &'a str)]) -> impl Fn(&str) -> Option<String> + 'a {
    let mut map = HashMap::with_capacity(entries.len());
    for &(k, v) in entries {
        map.insert(k, v);
    }
    move |name| map.get(name).map(|v| (*v).to_owned())
}

fn empty_lookup(_: &str) -> Option<String> {
    None
}

// ============================================================================
// AdaptiveRenderScaleTests
// ============================================================================

#[test]
fn adaptive_invalid_policy_parameters_sanitize_deterministically() {
    let broken = AdaptiveRenderScale {
        target_gpu_ms: f64::NAN,
        min_scale: 0.9,
        max_scale: 0.6,
        initial_scale: Some(f32::INFINITY),
        step: -0.2,
        max_step_down: 0.01,
        max_step_up: f32::NAN,
        scale_down_threshold_ratio: 0.5,
        scale_up_threshold_ratio: 1.5,
        scale_down_samples: 0,
        scale_up_samples: 0,
        scale_down_cooldown_frames: 0,
        scale_up_cooldown_frames: 0,
        smoothing: 2.5,
        max_valid_gpu_ms: -50.0,
    };

    let clean = broken.sanitized();

    assert_eq!(clean.target_gpu_ms, AdaptiveRenderScale::DEFAULT_TARGET_GPU_MS);
    assert_eq!(clean.max_scale, 0.6);
    assert_eq!(clean.min_scale, 0.6);
    assert_eq!(clean.initial_scale, None);
    assert_eq!(clean.resolve_initial_scale(), 0.6);
    assert_eq!(clean.step, AdaptiveRenderScale::DEFAULT_STEP);
    assert!(clean.max_step_down >= clean.step);
    assert!(clean.max_step_up >= clean.step);
    assert!(clean.scale_down_threshold_ratio >= 1.0);
    assert!(clean.scale_up_threshold_ratio < clean.scale_down_threshold_ratio);
    assert!(
        clean.scale_down_threshold_ratio - clean.scale_up_threshold_ratio
            >= AdaptiveRenderScale::MIN_HYSTERESIS_GAP - 1e-9
    );
    assert_eq!(
        clean.scale_down_samples,
        AdaptiveRenderScale::DEFAULT_SCALE_DOWN_SAMPLES
    );
    assert_eq!(
        clean.scale_up_samples,
        AdaptiveRenderScale::DEFAULT_SCALE_UP_SAMPLES
    );
    // Rust stores cooldowns as u32 so 0 is a valid immediate cooldown (unlike C# negative ints).
    assert_eq!(clean.scale_down_cooldown_frames, 0);
    assert_eq!(clean.scale_up_cooldown_frames, 0);
    assert_eq!(clean.smoothing, AdaptiveRenderScale::DEFAULT_SMOOTHING);
    assert!(clean.max_valid_gpu_ms >= clean.scale_down_threshold_ms() * 2.0);
}

#[test]
fn adaptive_for_frame_rate_computes_expected_budgets_and_handles_invalid_inputs() {
    let fps60 = AdaptiveRenderScale::for_frame_rate(60.0, 0.8);
    let fps120 = AdaptiveRenderScale::for_frame_rate(120.0, 0.8);
    let invalid = AdaptiveRenderScale::for_frame_rate(f64::NAN, -1.0);

    near_f64(fps60.target_gpu_ms, 13.333, 0.001);
    near_f64(fps120.target_gpu_ms, 6.667, 0.001);
    near_f64(invalid.target_gpu_ms, 13.333, 0.001);
}

#[test]
fn adaptive_hysteresis_deadband_and_sample_confirmation_prevent_oscillation_and_spike_drops() {
    let policy = AdaptiveRenderScale {
        target_gpu_ms: 10.0,
        scale_down_threshold_ratio: 1.10, // > 11.0 ms
        scale_up_threshold_ratio: 0.85,   // < 8.5 ms
        scale_down_samples: 3,
        scale_up_samples: 4,
        scale_down_cooldown_frames: 0,
        scale_up_cooldown_frames: 0,
        smoothing: 1.0,
        initial_scale: Some(0.80),
        ..AdaptiveRenderScale::default()
    };
    let mut controller = AdaptiveRenderScaleController::new(policy);

    for ms in [8.5, 9.0, 10.0, 10.9, 11.0, 9.5, 8.6] {
        let update = controller.update(ms);
        assert!(!update.changed());
        assert_eq!(update.action, AdaptiveScaleAction::Held);
        assert_eq!(update.scale, 0.80);
    }

    assert_eq!(controller.update(14.0).action, AdaptiveScaleAction::Held);
    assert_eq!(controller.update(14.0).action, AdaptiveScaleAction::Held);
    assert_eq!(controller.state(true).over_budget_streak, 2);

    assert_eq!(controller.update(10.0).action, AdaptiveScaleAction::Held);
    assert_eq!(controller.state(true).over_budget_streak, 0);
    assert_eq!(controller.current_scale(), 0.80);

    assert!(!controller.update(14.0).changed());
    assert!(!controller.update(14.0).changed());
    let dropped = controller.update(14.0);
    assert!(dropped.changed());
    assert_eq!(dropped.action, AdaptiveScaleAction::ScaledDown);
    assert!(dropped.scale < 0.80);
}

#[test]
fn adaptive_signed_error_ema_tracks_positive_and_negative_residuals() {
    let policy = AdaptiveRenderScale {
        target_gpu_ms: 10.0,
        smoothing: 0.25,
        scale_down_samples: 100,
        scale_up_samples: 100,
        scale_down_cooldown_frames: 0,
        scale_up_cooldown_frames: 0,
        initial_scale: Some(0.80),
        ..AdaptiveRenderScale::default()
    };
    let mut controller = AdaptiveRenderScaleController::new(policy);

    // Seed sample sets smoothed = 10.0.
    let seed = controller.update(10.0);
    near_f64(seed.smoothed_gpu_ms, 10.0, 1e-9);

    // Positive signed error (+8.0): smoothed = 10.0 + 0.25 * (18.0 - 10.0) = 12.0.
    let up_err = controller.update(18.0);
    near_f64(up_err.smoothed_gpu_ms, 12.0, 1e-9);
    assert_eq!(controller.state(true).over_budget_streak, 1);
    assert_eq!(controller.state(true).under_budget_streak, 0);

    // Negative signed error (-8.0): smoothed = 12.0 + 0.25 * (4.0 - 12.0) = 10.0.
    let down_err = controller.update(4.0);
    near_f64(down_err.smoothed_gpu_ms, 10.0, 1e-9);
    assert_eq!(controller.state(true).over_budget_streak, 0);
    assert_eq!(controller.state(true).under_budget_streak, 0);

    // Further negative signed error pulls below up-threshold (8.5).
    let under = controller.update(2.0);
    near_f64(under.smoothed_gpu_ms, 8.0, 1e-9);
    assert_eq!(controller.state(true).under_budget_streak, 1);
}

#[test]
fn adaptive_cooldown_blocks_premature_adjustments_and_ignores_stale_samples() {
    let policy = AdaptiveRenderScale {
        target_gpu_ms: 10.0,
        scale_down_threshold_ratio: 1.05,
        scale_up_threshold_ratio: 0.85,
        scale_down_samples: 1,
        scale_up_samples: 1,
        scale_down_cooldown_frames: 3,
        scale_up_cooldown_frames: 6,
        step: 0.05,
        max_step_down: 0.10,
        max_step_up: 0.05,
        smoothing: 1.0,
        initial_scale: Some(1.0),
        ..AdaptiveRenderScale::default()
    };
    let mut controller = AdaptiveRenderScaleController::new(policy);

    let first_drop = controller.update(16.0);
    assert_eq!(first_drop.action, AdaptiveScaleAction::ScaledDown);
    assert_eq!(first_drop.scale, 0.90);

    for _ in 0..3 {
        let cooling = controller.update(25.0);
        assert!(!cooling.changed());
        assert_eq!(cooling.action, AdaptiveScaleAction::Cooldown);
        assert_eq!(cooling.scale, 0.90);
        assert!(!controller.has_valid_sample());
    }

    for _ in 0..3 {
        let cooling_up = controller.update(4.0);
        assert!(!cooling_up.changed());
        assert_eq!(cooling_up.action, AdaptiveScaleAction::Cooldown);
        assert_eq!(cooling_up.scale, 0.90);
        assert!(controller.has_valid_sample());
    }

    let recovered = controller.update(4.0);
    assert!(recovered.changed());
    assert_eq!(recovered.action, AdaptiveScaleAction::ScaledUp);
    assert_eq!(recovered.scale, 0.95);
}

#[test]
fn adaptive_scale_steps_are_bounded_both_down_and_up() {
    let policy = AdaptiveRenderScale {
        target_gpu_ms: 10.0,
        min_scale: 0.5,
        max_scale: 1.0,
        step: 0.05,
        max_step_down: 0.10,
        max_step_up: 0.05,
        scale_down_samples: 1,
        scale_up_samples: 1,
        scale_down_cooldown_frames: 0,
        scale_up_cooldown_frames: 0,
        smoothing: 1.0,
        ..AdaptiveRenderScale::default()
    };
    let mut controller = AdaptiveRenderScaleController::new(policy);

    let heavy_drop = controller.update(80.0);
    assert_eq!(heavy_drop.action, AdaptiveScaleAction::ScaledDown);
    assert_eq!(heavy_drop.scale, 0.90);

    let mild_drop = controller.update(11.0);
    assert_eq!(mild_drop.action, AdaptiveScaleAction::ScaledDown);
    assert_eq!(mild_drop.scale, 0.85);

    let rise = controller.update(1.0);
    assert_eq!(rise.action, AdaptiveScaleAction::ScaledUp);
    assert_eq!(rise.scale, 0.90);
}

#[test]
fn adaptive_manual_bounds_are_strictly_enforced_including_runtime_reconfiguration() {
    let policy = AdaptiveRenderScale {
        target_gpu_ms: 10.0,
        min_scale: 0.65,
        max_scale: 0.85,
        step: 0.05,
        max_step_down: 0.10,
        max_step_up: 0.10,
        scale_down_samples: 1,
        scale_up_samples: 1,
        scale_down_cooldown_frames: 0,
        scale_up_cooldown_frames: 0,
        smoothing: 1.0,
        ..AdaptiveRenderScale::default()
    };
    let mut controller = AdaptiveRenderScaleController::new(policy);
    assert_eq!(controller.current_scale(), 0.85);

    for _ in 0..10 {
        controller.update(40.0);
    }
    assert_eq!(controller.current_scale(), 0.65);
    assert_eq!(controller.update(40.0).action, AdaptiveScaleAction::Held);

    for _ in 0..10 {
        controller.update(2.0);
    }
    assert_eq!(controller.current_scale(), 0.85);
    assert_eq!(controller.update(2.0).action, AdaptiveScaleAction::Held);

    controller.configure(AdaptiveRenderScale {
        max_scale: 0.75,
        ..policy
    });
    assert_eq!(controller.current_scale(), 0.75);

    controller.configure(AdaptiveRenderScale {
        min_scale: 0.80,
        max_scale: 0.90,
        ..policy
    });
    assert_eq!(controller.current_scale(), 0.80);

    controller.configure(AdaptiveRenderScale {
        min_scale: 0.70,
        max_scale: 0.70,
        ..policy
    });
    assert_eq!(controller.current_scale(), 0.70);
    assert_eq!(controller.update(50.0).scale, 0.70);
    assert_eq!(controller.update(1.0).scale, 0.70);
}

#[test]
fn adaptive_invalid_gpu_samples_are_ignored_without_corrupting_state() {
    let policy = AdaptiveRenderScale {
        target_gpu_ms: 10.0,
        scale_down_samples: 1,
        scale_up_samples: 1,
        scale_down_cooldown_frames: 0,
        scale_up_cooldown_frames: 0,
        smoothing: 0.5,
        max_valid_gpu_ms: 250.0,
        initial_scale: Some(0.80),
        ..AdaptiveRenderScale::default()
    };
    let mut controller = AdaptiveRenderScaleController::new(policy);

    controller.update(10.0);
    let smoothed_before = controller.smoothed_gpu_ms();
    let scale_before = controller.current_scale();

    for (idx, bad) in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY, 0.0, -1.5, 1000.0]
        .into_iter()
        .enumerate()
    {
        let result = controller.update(bad);
        assert!(!result.changed(), "bad sample {bad}");
        assert_eq!(result.action, AdaptiveScaleAction::IgnoredInvalid);
        assert_eq!(controller.current_scale(), scale_before);
        assert_eq!(controller.smoothed_gpu_ms(), smoothed_before);
        assert_eq!(controller.state(true).invalid_sample_count, (idx + 1) as u32);
    }
}

#[test]
fn adaptive_missing_gpu_timestamps_hold_initial_scale_indefinitely() {
    let mut controller = AdaptiveRenderScaleController::new(AdaptiveRenderScale::default());

    for _ in 0..100 {
        let update = controller.update(0.0);
        assert!(!update.changed());
        assert_eq!(update.action, AdaptiveScaleAction::IgnoredInvalid);
    }

    assert_eq!(controller.current_scale(), 1.0);
    assert!(!controller.has_valid_sample());
    assert_eq!(controller.state(true).invalid_sample_count, 100);
}

#[test]
fn adaptive_simulated_gpu_workload_converges_smoothly_without_oscillation() {
    let policy = AdaptiveRenderScale::for_frame_rate(60.0, 0.8);
    let mut controller = AdaptiveRenderScaleController::new(policy);

    let mut changes_first_half = 0u32;
    let mut changes_second_half = 0u32;
    for frame in 0..200 {
        let scale = f64::from(controller.current_scale());
        let simulated_ms = 24.0 * scale * scale;
        let update = controller.update(simulated_ms);
        if update.changed() {
            if frame < 100 {
                changes_first_half += 1;
            } else {
                changes_second_half += 1;
            }
        }
    }

    assert!(changes_first_half > 0);
    assert_eq!(changes_second_half, 0);
    assert!((0.70..=0.80).contains(&controller.current_scale()));
}

#[test]
fn stepper_adapts_deduplicates_frames_preserves_scale_on_fallback_and_recovers() {
    let mut stepper = RenderScaleStepper::new();
    assert_eq!(stepper.adaptive_state(), AdaptiveRenderScaleState::INACTIVE);
    assert_eq!(stepper.adaptive_state().scale, 1.0);
    assert_eq!(stepper.adaptive_scale(), None);
    assert!(stepper.plan().is_none());

    let policy = AdaptiveRenderScale {
        target_gpu_ms: 10.0,
        min_scale: 0.5,
        max_scale: 1.0,
        step: 0.05,
        max_step_down: 0.10,
        max_step_up: 0.10,
        scale_down_samples: 2,
        scale_up_samples: 2,
        scale_down_cooldown_frames: 0,
        scale_up_cooldown_frames: 0,
        smoothing: 1.0,
        ..AdaptiveRenderScale::default()
    };
    let settings = RenderScale2D::adaptive_budget(policy, FrameScalerMode::Fsr1, 0.25);

    let mut plan_changes = 0u32;

    // Frame 1: first heavy frame holds native (1920x1080); initial plan fires change notification.
    let first = stepper.step(
        settings,
        RenderScaleFrame::new([1920, 1080], 1.0, MAX).with_gpu_frame(18.0, 1),
        |_| true,
    );
    plan_changes += u32::from(first.changed);
    assert!(!first.plan.active());
    assert_eq!(first.plan.policy, RenderScalePolicy2D::Adaptive);
    assert!(stepper.adaptive_state().active);
    assert_eq!(stepper.adaptive_scale(), Some(1.0));
    assert_eq!(plan_changes, 1);

    // Duplicate frame number or missing surface must not advance the controller.
    let dup = stepper.step(
        settings,
        RenderScaleFrame::new([1920, 1080], 1.0, MAX).with_gpu_frame(18.0, 1),
        |_| true,
    );
    plan_changes += u32::from(dup.changed);
    let no_surface = stepper.step(
        settings,
        RenderScaleFrame::new([1920, 1080], 1.0, MAX)
            .with_gpu_frame(18.0, 2)
            .without_surface(),
        |_| true,
    );
    plan_changes += u32::from(no_surface.changed);
    assert_eq!(stepper.adaptive_state().scale, 1.0);
    assert_eq!(plan_changes, 1);

    // Zero-size output must not advance the controller either.
    let zero_size = stepper.step(
        settings,
        RenderScaleFrame::new([0, 0], 1.0, MAX).with_gpu_frame(18.0, 20),
        |_| true,
    );
    assert!(!zero_size.plan.active());
    assert_eq!(stepper.adaptive_state().scale, 1.0);

    // Frame 3: second accepted heavy frame drops to 0.90 with FSR 1.
    let dropped = stepper.step(
        settings,
        RenderScaleFrame::new([1920, 1080], 1.0, MAX).with_gpu_frame(18.0, 3),
        |_| true,
    );
    plan_changes += u32::from(dropped.changed);
    assert!(dropped.plan.active());
    assert_eq!(dropped.plan.effective_scaler, Some(FrameScalerMode::Fsr1));
    near(dropped.plan.requested_scale, 0.90, 1e-4);
    assert_eq!(dropped.plan.scene_extent, [1728, 972]);
    assert_eq!(stepper.adaptive_scale(), Some(0.90));
    assert_eq!(plan_changes, 2);

    // Steady in-band frames do not emit extra plan-changed notifications.
    let steady1 = stepper.step(
        settings,
        RenderScaleFrame::new([1920, 1080], 1.0, MAX).with_gpu_frame(10.0, 4),
        |_| true,
    );
    plan_changes += u32::from(steady1.changed);
    let steady2 = stepper.step(
        settings,
        RenderScaleFrame::new([1920, 1080], 1.0, MAX).with_gpu_frame(10.0, 5),
        |_| true,
    );
    plan_changes += u32::from(steady2.changed);
    assert_eq!(plan_changes, 2);

    // Upscaler fallback preserves the live adaptive scale rather than resetting to 1.0.
    let fallback = resolve_available_plan(
        settings,
        dropped.plan.clone(),
        MAX,
        |mode| mode != FrameScalerMode::Fsr1,
    );
    assert_eq!(fallback.requested_scaler, Some(FrameScalerMode::Fsr1));
    assert_eq!(fallback.effective_scaler, Some(FrameScalerMode::Cas));
    assert_eq!(fallback.scene_extent, [1728, 972]);
    assert!(fallback.fallback.is_some());

    // Two fast frames recover back to native (1.0).
    let rec1 = stepper.step(
        settings,
        RenderScaleFrame::new([1920, 1080], 1.0, MAX).with_gpu_frame(4.0, 6),
        |_| true,
    );
    plan_changes += u32::from(rec1.changed);
    let rec2 = stepper.step(
        settings,
        RenderScaleFrame::new([1920, 1080], 1.0, MAX).with_gpu_frame(4.0, 7),
        |_| true,
    );
    plan_changes += u32::from(rec2.changed);
    assert!(!rec2.plan.active());
    assert_eq!(rec2.plan.scene_extent, [1920, 1080]);
    assert!(rec2.changed);
    assert_eq!(plan_changes, 3);

    // Standalone update_adaptive_scale updates the single backing controller and state snapshot.
    let u1 = stepper.update_adaptive_scale(18.0);
    let u2 = stepper.update_adaptive_scale(18.0);
    assert_eq!(u1.action, AdaptiveScaleAction::Held);
    assert_eq!(u2.action, AdaptiveScaleAction::ScaledDown);
    assert_eq!(stepper.adaptive_state().scale, 0.90);
    assert_eq!(stepper.adaptive_scale(), Some(0.90));

    // Switching back to Native turns off adaptive state cleanly.
    let native = stepper.step(
        RenderScale2D::native(),
        RenderScaleFrame::new([1920, 1080], 1.0, MAX).with_gpu_frame(25.0, 8),
        |_| true,
    );
    assert!(!native.plan.active());
    assert_eq!(native.plan.policy, RenderScalePolicy2D::Native);
    assert!(!stepper.adaptive_state().active);
    assert_eq!(stepper.adaptive_scale(), None);

    // Reset restores inactive defaults and marks the next plan as changed.
    stepper.reset();
    assert_eq!(stepper.adaptive_state(), AdaptiveRenderScaleState::INACTIVE);
    assert!(stepper.plan().is_none());
    let after_reset = stepper.step(
        RenderScale2D::native(),
        RenderScaleFrame::new([1920, 1080], 1.0, MAX),
        |_| true,
    );
    assert!(after_reset.changed);
}

#[test]
fn adaptive_plan_clamps_adaptive_scale_to_manual_bounds() {
    let settings = RenderScale2D::adaptive_budget(
        AdaptiveRenderScale {
            min_scale: 0.6,
            max_scale: 0.8,
            initial_scale: Some(0.75),
            ..AdaptiveRenderScale::default()
        },
        FrameScalerMode::Fsr1,
        0.2,
    );

    let initial = RenderScalePlan2D::compute(settings, [2000, 1000], 1.0, MAX, None);
    assert_eq!(initial.scene_extent, [1500, 750]);

    let too_low = RenderScalePlan2D::compute(settings, [2000, 1000], 1.0, MAX, Some(0.25));
    assert_eq!(too_low.scene_extent, [1200, 600]);

    let too_high = RenderScalePlan2D::compute(settings, [2000, 1000], 1.0, MAX, Some(1.0));
    assert_eq!(too_high.scene_extent, [1600, 800]);

    let bad_scale = RenderScalePlan2D::compute(settings, [2000, 1000], 1.0, MAX, Some(f32::NAN));
    assert_eq!(bad_scale.scene_extent, [1500, 750]);
}

#[test]
fn environment_parses_and_round_trips_adaptive_scale() {
    for (text, expected_ms) in [
        ("adaptive", AdaptiveRenderScale::DEFAULT_TARGET_GPU_MS),
        ("adaptive:12ms", 12.0),
        ("adaptive:8.333ms", 8.333),
        ("ADAPTIVE:16", 16.0),
    ] {
        let parsed = RenderScaleEnvironment::try_scale(text).expect(text);
        assert_eq!(parsed.policy, RenderScalePolicy2D::Adaptive, "{text}");
        near_f64(parsed.adaptive.target_gpu_ms, expected_ms, 0.001);

        let choice = RenderScaleChoice::new(
            parsed.with_scaler(Some(FrameScalerMode::Fsr1)).with_sharpness(0.2),
        );
        let mut problems = Vec::new();
        let back = RenderScaleEnvironment::parse(
            RenderScaleChoice::auto(),
            &RenderScaleEnvironment::format(choice),
            &mut problems,
        );

        assert!(problems.is_empty(), "{text}: {problems:?}");
        assert_eq!(back.sanitized(), choice.sanitized(), "{text}");
    }
}

#[test]
fn environment_rejects_invalid_adaptive_budget_strings() {
    for text in [
        "adaptive:",
        "adaptive:0ms",
        "adaptive:-5ms",
        "adaptive:0.4ms",
        "adaptive:NaN",
        "adaptive:Infinity",
        "adaptive:5000ms",
        "adaptive:fast",
    ] {
        assert_eq!(RenderScaleEnvironment::try_scale(text), None, "{text}");

        let mut problems = Vec::new();
        let unchanged = RenderScaleEnvironment::apply(
            RenderScaleChoice::native(),
            map_lookup(&[(RenderScaleEnvironment::SCALE, text)]),
            &mut problems,
        );

        assert_eq!(problems.len(), 1, "{text}: {problems:?}");
        assert_eq!(unchanged.scale.policy, RenderScalePolicy2D::Native, "{text}");
    }
}

#[test]
fn environment_adaptive_override_preserves_configured_manual_bounds() {
    let configured = RenderScaleChoice::new(RenderScale2D::adaptive_budget(
        AdaptiveRenderScale {
            target_gpu_ms: 13.5,
            min_scale: 0.65,
            max_scale: 0.90,
            ..AdaptiveRenderScale::default()
        },
        FrameScalerMode::Fsr1,
        0.2,
    ));

    let mut problems = Vec::new();
    let overridden = RenderScaleEnvironment::apply(
        configured,
        map_lookup(&[(RenderScaleEnvironment::SCALE, "adaptive:8ms")]),
        &mut problems,
    );

    assert!(problems.is_empty(), "{problems:?}");
    assert_eq!(overridden.scale.policy, RenderScalePolicy2D::Adaptive);
    near_f64(overridden.scale.adaptive.target_gpu_ms, 8.0, 0.001);
    assert_eq!(overridden.scale.adaptive.min_scale, 0.65);
    assert_eq!(overridden.scale.adaptive.max_scale, 0.90);
}

// ============================================================================
// RenderScale720pTests
// ============================================================================

#[test]
fn auto_draws_the_short_edge_at_720_and_keeps_the_windows_shape() {
    let cases = [
        (2560, 1600, 1152, 720),
        (1600, 2560, 720, 1152),
        (1080, 2400, 720, 1600),
        (2400, 1080, 1600, 720),
        (1920, 1080, 1280, 720),
        (2560, 1440, 1280, 720),
        (3840, 2160, 1280, 720),
        (1080, 1920, 720, 1280),
        (1000, 999, 721, 720),
    ];

    for (w, h, sw, sh) in cases {
        let p = plan(RenderScale2D::auto(), w, h, 2.0);
        assert_eq!(p.scene_extent, [sw, sh], "{w}x{h}");
        assert_eq!(p.output_extent, [w, h], "{w}x{h}");
        assert_eq!(p.policy, RenderScalePolicy2D::Automatic);
        assert!(p.active(), "{w}x{h}");
    }
}

#[test]
fn window_with_short_edge_of_720_or_less_is_never_drawn_bigger() {
    for (w, h) in [
        (1280, 720),
        (720, 1600),
        (800, 600),
        (640, 480),
        (1, 5000),
        (5000, 1),
    ] {
        let p = plan(RenderScale2D::auto(), w, h, 3.0);
        assert!(!p.active(), "{w}x{h}");
        assert_eq!(p.scene_extent, [w, h], "{w}x{h}");
    }
}

#[test]
fn window_of_nothing_is_nothing_and_never_divides_by_zero() {
    let none = plan(RenderScale2D::auto(), 0, 0, 2.0);
    assert!(!none.active());
    assert_eq!(none.requested_scale, 1.0);

    let half = plan(RenderScale2D::auto(), 0, 2400, 2.0);
    assert!(!half.active());
}

#[test]
fn density_does_not_change_720p() {
    for density in [1.0, 2.0, 3.5, f32::NAN] {
        let p = plan(RenderScale2D::auto(), 2560, 1600, density);
        assert_eq!(p.scene_extent, [1152, 720], "density {density}");
    }
}

#[test]
fn tablet_is_720p_and_never_old_heuristic_1280_by_800() {
    let p = plan(RenderScale2D::auto(), 2560, 1600, 2.0);
    assert_ne!(p.scene_extent, [1280, 800]);
    near(p.requested_scale, 0.45, 1e-4);
    near(p.effective_scale, 0.45, 1e-4);
}

#[test]
fn cas_and_fsr1_reach_limits_vs_gsr1_direct_scaling() {
    // 2560x1600 over 1152x720 is ~4.94x area (past 4x reach).
    assert!(!CasConstants::supports_scaling(2560.0, 1600.0, 1152.0, 720.0));
    assert!(FrameScalerMode::Cas.has_reach_limit());
    assert!(FrameScalerMode::Fsr1.has_reach_limit());
    assert!(!FrameScalerMode::Gsr1.has_reach_limit());
    assert!(!FrameScalerMode::Linear.has_reach_limit());
    assert!(!FrameScalerMode::Point.has_reach_limit());

    let cas = plan(RenderScale2D::auto(), 2560, 1600, 2.0);
    assert_eq!(cas.effective_scaler, Some(FrameScalerMode::Cas));
    assert_eq!(cas.prepass_extent, Some([1280, 800]));
    assert_eq!(cas.fallback, None);
    let pre = cas.prepass_extent.unwrap();
    assert!(
        (2560.0 * 1600.0) / (f64::from(pre[0]) * f64::from(pre[1]))
            <= f64::from(CasConstants::AREA_LIMIT)
    );

    let fsr_prepass = plan(
        RenderScale2D::auto().with_scaler(Some(FrameScalerMode::Fsr1)),
        2560,
        1600,
        2.0,
    );
    assert_eq!(fsr_prepass.effective_scaler, Some(FrameScalerMode::Fsr1));
    assert_eq!(fsr_prepass.prepass_extent, Some([1280, 800]));
    assert_eq!(fsr_prepass.fallback, None);

    let fsr_bilinear = plan(
        RenderScale2D::auto()
            .with_scaler(Some(FrameScalerMode::Fsr1))
            .with_beyond_limit(UpscaleLimit::Bilinear),
        2560,
        1600,
        2.0,
    );
    assert_eq!(fsr_bilinear.effective_scaler, Some(FrameScalerMode::Linear));
    assert_eq!(fsr_bilinear.prepass_extent, None);
    assert!(fsr_bilinear.fallback.unwrap().contains("FSR 1"));

    // Qualcomm GSR 1 sample: 1240x576 -> 2400x1600 (~5.38x area) runs without prepass or fallback.
    let gsr = plan(
        RenderScale2D::fixed(1240, 576, 1.0)
            .with_scaler(Some(FrameScalerMode::Gsr1))
            .with_beyond_limit(UpscaleLimit::Bilinear),
        2400,
        1600,
        1.0,
    );
    assert_eq!(gsr.effective_scaler, Some(FrameScalerMode::Gsr1));
    assert_eq!(gsr.prepass_extent, None);
    assert_eq!(gsr.fallback, None);
}

#[test]
fn within_cas_reach_there_is_no_stretch_and_bilinear_fallback_says_so() {
    for (w, h) in [(1920, 1080), (1080, 2400)] {
        let p = plan(RenderScale2D::auto(), w, h, 2.0);
        assert_eq!(p.effective_scaler, Some(FrameScalerMode::Cas));
        assert_eq!(p.prepass_extent, None);
    }

    for (w, h) in [(2561, 1601), (4001, 2999), (7, 5)] {
        let p = plan(RenderScale2D::at(0.25), w, h, 1.0);
        if let Some(pre) = p.prepass_extent {
            assert!(
                (f64::from(w) * f64::from(h)) / (f64::from(pre[0]) * f64::from(pre[1]))
                    <= f64::from(CasConstants::AREA_LIMIT)
            );
            assert!(pre[0] >= p.scene_extent[0] && pre[1] >= p.scene_extent[1]);
            assert!(pre[0] <= w && pre[1] <= h);
        }
    }

    let bilinear = plan(
        RenderScale2D::auto().with_beyond_limit(UpscaleLimit::Bilinear),
        2560,
        1600,
        2.0,
    );
    assert_eq!(bilinear.effective_scaler, Some(FrameScalerMode::Linear));
    assert_eq!(bilinear.prepass_extent, None);
    assert!(bilinear.fallback.unwrap().contains("bilinear"));
}

#[test]
fn short_edge_floor_default_and_ceiling_are_enforced() {
    let p1080 = plan(RenderScale2D::short_edge_of(1080), 2560, 1600, 2.0);
    assert_eq!(p1080.scene_extent, [1728, 1080]);

    let p0 = plan(RenderScale2D::short_edge_of(0), 2560, 1600, 2.0);
    assert_eq!(p0.scene_extent, [1152, 720]);
    assert_eq!(
        RenderScale2D::short_edge_of(0).sanitized().short_edge,
        DEFAULT_SHORT_EDGE
    );

    assert_eq!(
        RenderScale2D::short_edge_of(1).sanitized().short_edge,
        FEWEST_SHORT_EDGE
    );
    assert_eq!(
        RenderScale2D::short_edge_of(15).sanitized().short_edge,
        FEWEST_SHORT_EDGE
    );
    assert_eq!(
        RenderScale2D::short_edge_of(20_000).sanitized().short_edge,
        16_384
    );

    let floored = plan(RenderScale2D::short_edge_of(4), 1600, 900, 1.0);
    assert_eq!(floored.scene_extent[1], FEWEST_SHORT_EDGE);
}

#[test]
fn manual_and_native_win_over_720p_and_settings_read_short_edge_and_density() {
    assert!(!plan(RenderScale2D::native(), 2560, 1600, 2.0).active());
    assert_eq!(plan(RenderScale2D::at(0.75), 2560, 1600, 2.0).scene_extent[0], 1920);

    for (text, edge) in [("720p", 720u32), ("1080p", 1080u32), ("auto", 720u32)] {
        let parsed = RenderScaleEnvironment::try_scale(text).expect(text);
        assert_eq!(parsed.policy, RenderScalePolicy2D::Automatic, "{text}");
        assert_eq!(parsed.sanitized().short_edge, edge, "{text}");
        let formatted = RenderScaleEnvironment::format(RenderScaleChoice::new(parsed));
        assert!(formatted.contains(&format!("{edge}p")), "{text}: {formatted}");
    }

    let density = RenderScaleEnvironment::try_scale("density").expect("density");
    assert_eq!(density.policy, RenderScalePolicy2D::Density);
    assert_eq!(plan(density, 2560, 1600, 2.0).scene_extent, [1792, 1120]);
}

// ============================================================================
// AutomaticRenderScaleTests & Environment Precedence
// ============================================================================

#[test]
fn density_scale_follows_surface_pixels_and_display_density() {
    let policy = DensityRenderScale::default();
    let cases = [
        (1920, 1080, 1.0, 1.0),
        (1366, 768, 1.0, 1.0),
        (1200, 800, 1.25, 1.0),
        (2560, 1600, 2.0, 0.7),
        (1600, 2560, 2.0, 0.7),
        (1080, 2400, 3.0, 0.65),
        (1440, 3200, 3.5, 0.55),
        (720, 1600, 2.0, 1.0),
    ];

    for (w, h, density, expected) in cases {
        near(policy.scale_for(w, h, density), expected, 5e-4);
    }

    let before = plan(RenderScale2D::density(policy), 1080, 2400, 2.0);
    let after = plan(RenderScale2D::density(policy), 1080, 2400, 3.0);
    assert_ne!(before, after);
    assert_ne!(before.scene_extent[0], after.scene_extent[0]);
    assert_eq!(before.output_extent, after.output_extent);

    assert_eq!(policy.scale_for(1600, 2560, 2.0), policy.scale_for(2560, 1600, 2.0));
    assert_eq!(
        plan(RenderScale2D::density(policy), 1600, 2560, 2.0).scene_extent,
        [1120, 1792]
    );

    let one = policy.scale_for(1920, 1080, 1.0);
    for bad in [f32::NAN, 0.0, -2.0, f32::INFINITY] {
        assert_eq!(policy.scale_for(1920, 1080, bad), one);
    }

    assert_eq!(policy.scale_for(7680, 4320, 8.0), policy.minimum);
    assert_eq!(policy.scale_for(1, 1, 0.5), 1.0);

    let odd = DensityRenderScale {
        minimum: f32::NAN,
        step: -1.0,
        pixel_budget: 0.0,
        target_density: f32::NAN,
        native_from: 5.0,
    };
    let clamped = odd.scale_for(2560, 1600, 2.0);
    assert!((SMALLEST_RENDER_SCALE..=1.0).contains(&clamped));
}

#[test]
fn environment_startup_precedence_and_warning_notifications() {
    let mut warnings = Vec::new();

    // Platform default: mobile gets Auto (720p), desktop gets Native.
    let phone = RenderScaleEnvironment::startup(None, true, "phone", empty_lookup, |m| {
        warnings.push(m);
    });
    assert_eq!(phone.scale.policy, RenderScalePolicy2D::Automatic);
    assert_eq!(phone.scale.sanitized().short_edge, 720);

    let desktop = RenderScaleEnvironment::startup(None, false, "desktop", empty_lookup, |m| {
        warnings.push(m);
    });
    assert_eq!(desktop.scale.policy, RenderScalePolicy2D::Native);

    // Game configuration overrides platform default.
    let configured = RenderScaleEnvironment::startup(
        Some(RenderScaleChoice::native()),
        true,
        "game",
        empty_lookup,
        |m| warnings.push(m),
    );
    assert_eq!(configured.scale.policy, RenderScalePolicy2D::Native);
    assert!(warnings.is_empty());

    // Environment overrides game configuration, and invalid values emit [name] warnings.
    let overridden = RenderScaleEnvironment::startup(
        Some(RenderScaleChoice::new(RenderScale2D::at(0.75))),
        true,
        "app",
        map_lookup(&[
            (RenderScaleEnvironment::SCALE, "0.5"),
            (RenderScaleEnvironment::UPSCALER, "gsr1"),
            (RenderScaleEnvironment::SHARPNESS, "lots"),
            (RenderScaleEnvironment::COMPOSITION, "whole"),
        ]),
        |m| warnings.push(m),
    );
    assert_eq!(overridden.scale.policy, RenderScalePolicy2D::Manual);
    near(overridden.scale.scale, 0.5, 1e-5);
    assert_eq!(overridden.scale.scaler_mode, Some(FrameScalerMode::Gsr1));
    assert_eq!(overridden.composition, CompositionMode2D::WholeFrameOffscreen);
    assert_eq!(warnings.len(), 1);
    assert!(warnings[0].starts_with("[app] "), "{}", warnings[0]);
    assert!(warnings[0].contains(RenderScaleEnvironment::SHARPNESS));

    assert!(!RenderScaleEnvironment::in_environment(empty_lookup));
    assert!(!RenderScaleEnvironment::in_environment(map_lookup(&[(
        RenderScaleEnvironment::SCALE,
        "",
    )])));
    assert!(RenderScaleEnvironment::in_environment(map_lookup(&[(
        RenderScaleEnvironment::COMPOSITION,
        "whole",
    )])));
}

#[test]
fn environment_scale_upscaler_sharpness_composition_and_file_round_trip() {
    for (text, policy, scale) in [
        ("0.75", RenderScalePolicy2D::Manual, 0.75),
        ("75%", RenderScalePolicy2D::Manual, 0.75),
        (" 0.5 ", RenderScalePolicy2D::Manual, 0.5),
        ("native", RenderScalePolicy2D::Native, 1.0),
        ("off", RenderScalePolicy2D::Native, 1.0),
        ("full", RenderScalePolicy2D::Native, 1.0),
        ("none", RenderScalePolicy2D::Native, 1.0),
        ("1", RenderScalePolicy2D::Native, 1.0),
        ("100%", RenderScalePolicy2D::Native, 1.0),
        ("auto", RenderScalePolicy2D::Automatic, 1.0),
        ("automatic", RenderScalePolicy2D::Automatic, 1.0),
    ] {
        let mut problems = Vec::new();
        let choice = RenderScaleEnvironment::apply(
            RenderScaleChoice::auto(),
            map_lookup(&[(RenderScaleEnvironment::SCALE, text)]),
            &mut problems,
        );
        assert!(problems.is_empty(), "{text}: {problems:?}");
        assert_eq!(choice.scale.policy, policy, "{text}");
        if policy == RenderScalePolicy2D::Manual {
            near(choice.scale.scale, scale, 1e-5);
        }
    }

    for bad in [
        "1.5", "75", "150%", "-1", "-0.0", "0", "0%", "0p", "-720p", "NaN", "Infinity", "half",
        "   ",
    ] {
        let mut problems = Vec::new();
        let choice = RenderScaleEnvironment::apply(
            RenderScaleChoice::auto(),
            map_lookup(&[(RenderScaleEnvironment::SCALE, bad)]),
            &mut problems,
        );
        assert_eq!(problems.len(), 1, "{bad}: {problems:?}");
        assert_eq!(choice.scale.policy, RenderScalePolicy2D::Automatic, "{bad}");
    }

    let mut problems = Vec::new();
    let applied = RenderScaleEnvironment::apply(
        RenderScaleChoice::native(),
        map_lookup(&[
            (RenderScaleEnvironment::SCALE, "0.6"),
            (RenderScaleEnvironment::UPSCALER, "Nearest"),
            (RenderScaleEnvironment::SHARPNESS, "0.4"),
            (RenderScaleEnvironment::COMPOSITION, "whole"),
        ]),
        &mut problems,
    );
    assert!(problems.is_empty());
    assert_eq!(applied.scale.policy, RenderScalePolicy2D::Manual);
    near(applied.scale.scale, 0.6, 1e-5);
    assert_eq!(applied.scale.scaler_mode, Some(FrameScalerMode::Point));
    near(applied.scale.sharpness, 0.4, 1e-5);
    assert_eq!(applied.composition, CompositionMode2D::WholeFrameOffscreen);

    problems.clear();
    let unread = RenderScaleEnvironment::apply(
        RenderScaleChoice::native(),
        map_lookup(&[
            (RenderScaleEnvironment::UPSCALER, "dlss"),
            (RenderScaleEnvironment::SHARPNESS, "lots"),
            (RenderScaleEnvironment::COMPOSITION, "sideways"),
        ]),
        &mut problems,
    );
    assert_eq!(problems.len(), 3, "{problems:?}");
    assert_eq!(unread.scale.scaler_mode, Some(FrameScalerMode::Cas));

    for (alias, expected_mode, expected_custom) in [
        ("cas", FrameScalerMode::Cas, false),
        ("fsr-cas", FrameScalerMode::Cas, false),
        ("gsr1", FrameScalerMode::Gsr1, false),
        ("sgsr1", FrameScalerMode::Gsr1, false),
        ("snapdragon", FrameScalerMode::Gsr1, false),
        ("fsr1", FrameScalerMode::Fsr1, false),
        ("easu", FrameScalerMode::Fsr1, false),
        ("bilinear", FrameScalerMode::Linear, false),
        ("linear", FrameScalerMode::Linear, false),
        ("nearest", FrameScalerMode::Point, false),
        ("pixel", FrameScalerMode::Point, false),
        ("custom", FrameScalerMode::Cas, true),
    ] {
        let mut p = Vec::new();
        let c = RenderScaleEnvironment::apply(
            RenderScaleChoice::native(),
            map_lookup(&[(RenderScaleEnvironment::UPSCALER, alias)]),
            &mut p,
        );
        assert!(p.is_empty(), "{alias}: {p:?}");
        assert_eq!(c.scale.scaler_mode, Some(expected_mode), "{alias}");
        assert_eq!(c.custom_upscaler, expected_custom, "{alias}");
    }

    // Round-trip formatted config including comments, CRLF and duplicate-key last-wins.
    for scale in ["auto", "native", "0.75", "0.33", "density"] {
        let parsed = RenderScaleEnvironment::try_scale(scale).expect(scale);
        let choice = RenderScaleChoice {
            scale: parsed
                .with_scaler(Some(FrameScalerMode::Point))
                .with_sharpness(0.25),
            composition: CompositionMode2D::WholeFrameOffscreen,
            custom_upscaler: false,
        };
        let mut p = Vec::new();
        let back = RenderScaleEnvironment::parse(
            RenderScaleChoice::auto(),
            &RenderScaleEnvironment::format(choice),
            &mut p,
        );
        assert!(p.is_empty(), "{scale}: {p:?}");
        assert_eq!(back.sanitized(), choice.sanitized(), "{scale}");
    }

    let mut p = Vec::new();
    let custom_file = "# comment\r\n\r\n=ignored\r\nHORIZON_RENDER_SCALE=0.5\r\nHORIZON_RENDER_SCALE=0.75\r\nHORIZON_UPSCALER=custom\r\nHORIZON_UPSCALER_SHARPNESS=2.5\r\nHORIZON_RENDER_COMPOSITION=overlay\r\n";
    let parsed = RenderScaleEnvironment::parse(RenderScaleChoice::native(), custom_file, &mut p);
    assert!(p.is_empty(), "{p:?}");
    near(parsed.scale.scale, 0.75, 1e-5);
    assert_eq!(parsed.scale.sharpness, 1.0);
    assert_eq!(parsed.composition, CompositionMode2D::UiOverWorld);
    assert!(parsed.custom_upscaler);
    assert!(RenderScaleEnvironment::format(parsed).contains("HORIZON_UPSCALER=custom"));
}

#[test]
fn custom_upscaler_unavailable_reports_fallback_honestly() {
    let mut problems = Vec::new();
    let choice = RenderScaleEnvironment::apply(
        RenderScaleChoice::new(RenderScale2D::at(0.75)),
        map_lookup(&[(RenderScaleEnvironment::UPSCALER, "custom")]),
        &mut problems,
    );
    assert!(problems.is_empty());
    assert!(choice.custom_upscaler);

    let p = choice.plan([1920, 1080], 1.0, MAX, None);
    assert_eq!(p.effective_scaler, Some(FrameScalerMode::Cas));
    assert_eq!(p.fallback, Some(CUSTOM_UNAVAILABLE));

    let empty = choice.plan([0, 0], 1.0, MAX, None);
    assert_eq!(empty.effective_scaler, Some(FrameScalerMode::Cas));
    assert_eq!(empty.fallback, Some(CUSTOM_UNAVAILABLE));

    let mut beyond = choice;
    beyond.scale.scale = 0.3;
    beyond.scale.beyond_limit = UpscaleLimit::Bilinear;
    let far = beyond.plan([1920, 1080], 1.0, MAX, None);
    assert_eq!(far.effective_scaler, Some(FrameScalerMode::Linear));
    assert_eq!(far.fallback, Some(CUSTOM_UNAVAILABLE_BEYOND_LIMIT));
}

// ============================================================================
// UpscalerFallbackTests
// ============================================================================

#[test]
fn missing_variant_uses_cas_and_preserves_requested_setting() {
    for missing in [
        FrameScalerMode::Fsr1,
        FrameScalerMode::Gsr1,
        FrameScalerMode::Point,
    ] {
        let settings = RenderScale2D::auto().with_scaler(Some(missing));
        let requested = RenderScalePlan2D::compute(settings, [2560, 1600], 2.0, MAX, None);
        let actual = resolve_available_plan(settings, requested, MAX, |mode| mode != missing);

        assert_eq!(actual.requested_scaler, Some(missing));
        assert_eq!(settings.scaler_mode, Some(missing));
        assert_eq!(actual.effective_scaler, Some(FrameScalerMode::Cas));
        assert_eq!(actual.scene_extent[1], 720);
        assert!(actual.prepass_extent.is_some());
        assert!(actual.fallback.is_some());
    }
}

#[test]
fn missing_cas_uses_bilinear_without_an_unneeded_prepass() {
    let settings = RenderScale2D::auto().with_scaler(Some(FrameScalerMode::Fsr1));
    let requested = RenderScalePlan2D::compute(settings, [2560, 1600], 2.0, MAX, None);
    let actual = resolve_available_plan(settings, requested, MAX, |mode| {
        mode == FrameScalerMode::Linear
    });

    assert_eq!(actual.effective_scaler, Some(FrameScalerMode::Linear));
    assert_eq!(actual.prepass_extent, None);
    assert_eq!(actual.requested_scaler, Some(FrameScalerMode::Fsr1));
    assert!(actual.fallback.is_some());
}

#[test]
fn no_working_pass_disables_redirection_native_never_probes_and_missing_prepass_recovers() {
    let settings = RenderScale2D::at(0.5).with_scaler(Some(FrameScalerMode::Fsr1));
    let requested = RenderScalePlan2D::compute(settings, [1600, 900], 1.0, MAX, None);
    let none = resolve_available_plan(settings, requested, MAX, |_| false);
    assert!(!none.active());
    assert_eq!(none.prepass_extent, None);
    assert_eq!(none.requested_scaler, Some(FrameScalerMode::Fsr1));
    assert!(none.fallback.unwrap().contains("native"));

    let native_settings = RenderScale2D::native();
    let native_plan = RenderScalePlan2D::compute(native_settings, [1600, 900], 1.0, MAX, None);
    let untouched = resolve_available_plan(native_settings, native_plan.clone(), MAX, |_| {
        panic!("native probed a scaler")
    });
    assert_eq!(untouched, native_plan);

    let auto = RenderScale2D::auto();
    let auto_plan = RenderScalePlan2D::compute(auto, [2560, 1600], 2.0, MAX, None);
    let no_prepass = resolve_available_plan(auto, auto_plan, MAX, |mode| {
        mode != FrameScalerMode::Linear
    });
    assert!(!no_prepass.active());
}
