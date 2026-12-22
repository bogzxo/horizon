//! The render scale policy held against the C# tests it comes from.
//!
//! Each section names the C# test class it ports and keeps that test's expected values as they are
//! written there: `AutomaticRenderScaleTests` (density), `RenderScale720pTests` (short edge),
//! `RenderScalePlanTests` (the plan and CAS reach) and `AdaptiveRenderScaleTests` (the GPU budget
//! controller). What the C# has and Rust does not (environment strings, other upscalers, the
//! `FrameScaler` frame-number bookkeeping) is listed in `docs/coverage/scale-reference.md`.
//!
//! Apart from the opt-in spatial readback, these are CPU tests. `RenderScalePlan2D::compute` and `AdaptiveRenderScaleController`
//! are the exact code `Pipeline2d` runs each frame (`compute_target_layout`,
//! `update_adaptive_scale`), so no device is needed to exercise the policy.
#![cfg(not(target_arch = "wasm32"))]

use horizon::graphics::effects::CasConstants;
use horizon::presentation::{
    AdaptiveRenderScale, AdaptiveRenderScaleController, AdaptiveScaleAction, DEFAULT_SHORT_EDGE,
    DensityRenderScale, FEWEST_SHORT_EDGE, FrameScalerMode, RenderScale2D, RenderScalePlan2D,
    RenderScalePolicy2D, SMALLEST_RENDER_SCALE, UpscaleLimit,
};

const MAX: u32 = 16384;

fn plan(settings: RenderScale2D, w: u32, h: u32, density: f32) -> RenderScalePlan2D {
    RenderScalePlan2D::compute(settings, [w, h], density, MAX, None)
}

fn near(actual: f32, expected: f32, eps: f32) {
    assert!(
        (actual - expected).abs() <= eps,
        "{actual} is not within {eps} of {expected}"
    );
}

fn by_density() -> RenderScale2D {
    RenderScale2D::density(DensityRenderScale::default())
}

// ---- AutomaticRenderScaleTests: density ------------------------------------------------------------------------------

#[test]
fn the_scale_follows_the_surfaces_pixels_and_the_density() {
    let policy = DensityRenderScale::default();
    let cases = [
        // A 1080p laptop at 100% and a small window are not touched
        (1920, 1080, 1.0, 1.0),
        (1366, 768, 1.0, 1.0),
        // A Chromebook's freeform window at 125%
        (1200, 800, 1.25, 1.0),
        // A 10.5 inch tablet at 2560 by 1600 and xhdpi: sqrt(1/1.975) is 0.71, stepped down to 0.70
        (2560, 1600, 2.0, 0.7),
        (1600, 2560, 2.0, 0.7),
        // A 1080 by 2400 phone at density 3: 2/3 rounded down to the step
        (1080, 2400, 3.0, 0.65),
        // A 1440 by 3200 phone at 3.5, by the density and the budget both
        (1440, 3200, 3.5, 0.55),
        // A 720p phone at 2 has nothing to gain
        (720, 1600, 2.0, 1.0),
    ];
    for (w, h, density, expected) in cases {
        let got = policy.scale_for(w, h, density);
        assert!(
            (got - expected).abs() < 0.0005,
            "{w}x{h} at {density}: {got}, expected {expected}"
        );
    }
}

#[test]
fn a_density_change_alone_changes_the_density_plan() {
    let before = plan(by_density(), 1080, 2400, 2.0);
    let after = plan(by_density(), 1080, 2400, 3.0);

    assert_ne!(before, after);
    assert_ne!(before.scene_extent[0], after.scene_extent[0]);
    assert_eq!(before.output_extent, after.output_extent);
}

#[test]
fn turning_the_device_does_not_change_the_scale() {
    let policy = DensityRenderScale::default();
    assert_eq!(
        policy.scale_for(1600, 2560, 2.0),
        policy.scale_for(2560, 1600, 2.0)
    );

    let turned = plan(by_density(), 1600, 2560, 2.0);
    assert_eq!(turned.scene_extent, [1120, 1792]);
}

#[test]
fn a_density_that_is_not_one_is_taken_as_1() {
    let policy = DensityRenderScale::default();
    let one = policy.scale_for(1920, 1080, 1.0);
    for density in [f32::NAN, 0.0, -2.0, f32::INFINITY, f32::NEG_INFINITY] {
        // +inf is not finite, so it is taken as 1 too; -inf and the rest the same
        assert_eq!(
            one,
            policy.scale_for(1920, 1080, density),
            "density {density}"
        );
    }
}

#[test]
fn nothing_brings_it_under_the_minimum_or_over_1() {
    let policy = DensityRenderScale::default();
    assert_eq!(policy.minimum, policy.scale_for(7680, 4320, 8.0));
    assert_eq!(1.0, policy.scale_for(1, 1, 0.5));

    let odd = DensityRenderScale {
        minimum: f32::NAN,
        step: -1.0,
        pixel_budget: 0.0,
        target_density: f32::NAN,
        native_from: 5.0,
    };
    let scale = odd.scale_for(2560, 1600, 2.0);
    assert!(
        (SMALLEST_RENDER_SCALE..=1.0).contains(&scale),
        "an odd policy gave {scale}"
    );
}

#[test]
fn a_manual_scale_wins_over_the_automatic_one_and_native_opts_out() {
    let manual = plan(RenderScale2D::at(0.9), 2560, 1600, 2.0);
    assert_eq!(manual.scene_extent[0], 2304);

    let native = plan(RenderScale2D::native(), 2560, 1600, 3.5);
    assert!(!native.active());
}

// ---- RenderScale720pTests: the short edge ----------------------------------------------------------------------------

#[test]
fn auto_draws_the_short_edge_at_720_and_keeps_the_windows_shape() {
    let cases = [
        // The tablet, either way up
        (2560, 1600, [1152, 720]),
        (1600, 2560, [720, 1152]),
        // A tall phone keeps its shape
        (1080, 2400, [720, 1600]),
        (2400, 1080, [1600, 720]),
        // Every 16 by 9 is exactly 1280 by 720
        (1920, 1080, [1280, 720]),
        (2560, 1440, [1280, 720]),
        (3840, 2160, [1280, 720]),
        (1080, 1920, [720, 1280]),
        // An odd one rounds its long edge to the nearest pixel, 1000 * 720 / 999 is 720.72
        (1000, 999, [721, 720]),
    ];
    for (w, h, scene) in cases {
        let p = plan(RenderScale2D::auto(), w, h, 2.0);
        assert_eq!(p.scene_extent, scene, "{w}x{h}");
        assert_eq!(p.output_extent, [w, h]);
        assert_eq!(p.policy, RenderScalePolicy2D::Automatic);
        assert!(p.active(), "{w}x{h}");
    }
}

#[test]
fn a_window_with_a_short_edge_of_720_or_less_is_never_drawn_bigger() {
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
        assert_eq!(p.scene_extent, [w, h]);
    }
}

#[test]
fn a_window_of_nothing_is_nothing_and_never_divides_by_zero() {
    let none = plan(RenderScale2D::auto(), 0, 0, 2.0);
    assert!(!none.active());
    assert_eq!(none.requested_scale, 1.0);
    assert_eq!(none.scene_extent, [0, 0]);

    let half = plan(RenderScale2D::auto(), 0, 2400, 2.0);
    assert!(!half.active());
    let other_half = plan(RenderScale2D::auto(), 2400, 0, 2.0);
    assert!(!other_half.active());
}

#[test]
fn the_density_does_not_change_720p() {
    for density in [1.0, 2.0, 3.5, f32::NAN, 0.0, -1.0, f32::INFINITY] {
        let p = plan(RenderScale2D::auto(), 2560, 1600, density);
        assert_eq!(p.scene_extent, [1152, 720], "density {density}");
    }
}

#[test]
fn the_tablet_is_720p_and_never_the_old_heuristics_1280_by_800() {
    let p = plan(RenderScale2D::auto(), 2560, 1600, 2.0);

    assert_ne!(p.scene_extent, [1280, 800]);
    near(p.requested_scale, 0.45, 5e-5);
    near(p.effective_scale, 0.45, 5e-5);
}

#[test]
fn cas_past_its_reach_is_still_cas_after_a_stretch_to_half_the_window() {
    // 2560 by 1600 over 1152 by 720 is 4.94 times the area, CAS's header stops at 4
    let p = plan(RenderScale2D::auto(), 2560, 1600, 2.0);
    assert!(!CasConstants::supports_scaling(
        2560.0, 1600.0, 1152.0, 720.0
    ));

    assert_eq!(p.effective_scaler, Some(FrameScalerMode::Cas));
    assert_eq!(p.prepass_extent, Some([1280, 800]));
    assert_eq!(p.fallback, None);

    // What CAS is given is never more than 4 times the area from the window
    let [pw, ph] = p.prepass_extent.expect("a prepass");
    assert!(
        2560.0 * 1600.0 / (f64::from(pw) * f64::from(ph)) <= f64::from(CasConstants::AREA_LIMIT)
    );
}

#[test]
fn within_cas_reach_there_is_no_stretch() {
    for (w, h) in [(1920, 1080), (1080, 2400)] {
        let p = plan(RenderScale2D::auto(), w, h, 2.0);
        assert_eq!(p.effective_scaler, Some(FrameScalerMode::Cas));
        assert_eq!(p.prepass_extent, None, "{w}x{h}");
    }
}

#[test]
fn the_stretch_is_always_within_cas_reach_and_never_smaller_than_the_scene() {
    for (w, h) in [(2561, 1601), (4001, 2999), (7, 5)] {
        let p = plan(RenderScale2D::at(0.25), w, h, 1.0);
        let Some([pw, ph]) = p.prepass_extent else {
            continue;
        };
        let reach = f64::from(w) * f64::from(h) / (f64::from(pw) * f64::from(ph));
        assert!(
            reach <= f64::from(CasConstants::AREA_LIMIT),
            "{w}x{h}: {reach}"
        );
        assert!(
            pw >= p.scene_extent[0] && ph >= p.scene_extent[1],
            "{w}x{h}"
        );
        assert!(pw <= w && ph <= h, "{w}x{h}");
    }
}

#[test]
fn bilinear_past_cas_reach_is_there_when_asked_for_and_says_so() {
    let asked = RenderScale2D::auto().with_beyond_limit(UpscaleLimit::Bilinear);
    let p = plan(asked, 2560, 1600, 2.0);

    assert_eq!(p.effective_scaler, Some(FrameScalerMode::Linear));
    assert_eq!(p.prepass_extent, None);
    assert!(
        p.fallback.is_some_and(|why| why.contains("bilinear")),
        "{:?}",
        p.fallback
    );
}

#[test]
fn another_short_edge_can_be_asked_for() {
    let p = plan(RenderScale2D::short_edge_of(1080), 2560, 1600, 2.0);
    assert_eq!(p.scene_extent, [1728, 1080]);

    let nothing = plan(RenderScale2D::short_edge_of(0), 2560, 1600, 2.0);
    assert_eq!(nothing.scene_extent, [1152, 720]);
    assert_eq!(
        RenderScale2D::short_edge_of(0).sanitized().short_edge,
        DEFAULT_SHORT_EDGE
    );

    // The fewest and the most a short edge can be
    assert_eq!(
        RenderScale2D::short_edge_of(1).sanitized().short_edge,
        FEWEST_SHORT_EDGE
    );
    assert_eq!(
        RenderScale2D::short_edge_of(u32::MAX)
            .sanitized()
            .short_edge,
        16_384
    );
}

#[test]
fn manual_and_native_still_win_over_720p() {
    assert!(!plan(RenderScale2D::native(), 2560, 1600, 2.0).active());
    assert_eq!(
        plan(RenderScale2D::at(0.75), 2560, 1600, 2.0).scene_extent[0],
        1920
    );
}

#[test]
fn density_is_the_old_heuristic_on_request() {
    // The C# reads "density" from the environment; the plan it gets is this one
    let p = plan(by_density(), 2560, 1600, 2.0);
    assert_eq!(p.scene_extent, [1792, 1120]);
    assert_eq!(p.policy, RenderScalePolicy2D::Density);
}

// ---- RenderScalePlanTests --------------------------------------------------------------------------------------------

#[test]
fn the_default_is_native_and_draws_nothing_extra() {
    let fresh = plan(RenderScale2D::default(), 1920, 1080, 1.0);

    assert!(!fresh.active());
    assert_eq!(fresh.scene_extent, [1920, 1080]);
    assert_eq!(fresh.policy, RenderScalePolicy2D::Native);
    assert_eq!(fresh.effective_scale, 1.0);

    // Every number nobody set up is native too, it is sanitized rather than trusted
    let unset = RenderScale2D {
        scale: 0.0,
        short_edge: 0,
        sharpness: f32::NAN,
        ..RenderScale2D::native()
    };
    assert!(!plan(unset, 1920, 1080, 1.0).active());
}

#[test]
fn a_manual_scale_rounds_to_whole_pixels_halves_away_from_zero() {
    let cases = [
        (0.75, 1920, 1080, [1440, 810]),
        (0.5, 1920, 1080, [960, 540]),
        (0.5, 2560, 1600, [1280, 800]),
        (0.7, 2560, 1600, [1792, 1120]),
        (0.5, 1081, 1, [541, 1]),
        (0.25, 3, 3, [1, 1]),
    ];
    for (scale, w, h, scene) in cases {
        let p = plan(RenderScale2D::at(scale), w, h, 1.0);
        assert_eq!(p.scene_extent, scene, "{scale} of {w}x{h}");
        assert_eq!(p.output_extent, [w, h]);
    }
}

#[test]
fn scales_that_make_no_sense_are_settled_the_same_way_every_time() {
    let cases = [
        (f32::NAN, 1.0),
        (f32::INFINITY, 1.0),
        (f32::NEG_INFINITY, 1.0),
        (0.0, 1.0),
        (-0.5, 1.0),
        (1e9, 1.0),
        (1.5, 1.0),
        (0.0001, SMALLEST_RENDER_SCALE),
        // C# `float.Epsilon`, the smallest positive subnormal
        (f32::from_bits(1), SMALLEST_RENDER_SCALE),
    ];
    for (asked, used) in cases {
        assert_eq!(
            RenderScale2D::at(asked).sanitized().scale,
            used,
            "asked {asked}"
        );

        let p = plan(RenderScale2D::at(asked), 1280, 720, 1.0);
        assert!(p.scene_extent[0] >= 1 && p.scene_extent[1] >= 1);
        assert_eq!(p, plan(RenderScale2D::at(asked), 1280, 720, 1.0));
    }
}

#[test]
fn sharpness_that_makes_no_sense_is_put_right() {
    let nan = RenderScale2D::at(0.5).with_sharpness(f32::NAN).sanitized();
    assert_eq!(nan.sharpness, 0.0);
    assert_eq!(
        RenderScale2D::at(0.5)
            .with_sharpness(9.0)
            .sanitized()
            .sharpness,
        1.0
    );
    assert_eq!(
        RenderScale2D::at(0.5)
            .with_sharpness(-3.0)
            .sanitized()
            .sharpness,
        0.0
    );
    assert_eq!(
        RenderScale2D::at(0.5)
            .with_sharpness(f32::INFINITY)
            .sanitized()
            .sharpness,
        0.0
    );
}

#[test]
fn a_window_of_nothing_has_a_plan_of_nothing_that_does_nothing() {
    let p = plan(RenderScale2D::at(0.5), 0, 0, 2.0);

    assert!(!p.active());
    assert_eq!(p.scene_extent, [0, 0]);
}

#[test]
fn the_scene_never_outgrows_the_gpu() {
    let p = RenderScalePlan2D::compute(RenderScale2D::at(0.9), [20000, 100], 1.0, 4096, None);
    assert!(p.scene_extent[0] <= 4096);

    let none = RenderScalePlan2D::compute(RenderScale2D::at(0.5), [100, 100], 1.0, 0, None);
    assert_eq!(none.scene_extent, [1, 1]);
}

#[test]
fn cas_upscales_to_four_times_the_area_and_past_that_after_a_stretch() {
    for (scale, stretched) in [(0.5, false), (0.75, false), (0.49, true), (0.25, true)] {
        let p = plan(RenderScale2D::at(scale), 1920, 1080, 1.0);

        assert_eq!(p.effective_scaler, Some(FrameScalerMode::Cas), "{scale}");
        assert_eq!(p.prepass_extent.is_some(), stretched, "{scale}");
        assert_eq!(p.fallback, None, "{scale}");

        let asked = plan(
            RenderScale2D::at(scale).with_beyond_limit(UpscaleLimit::Bilinear),
            1920,
            1080,
            1.0,
        );
        let expected = if stretched {
            FrameScalerMode::Linear
        } else {
            FrameScalerMode::Cas
        };
        assert_eq!(asked.effective_scaler, Some(expected), "{scale}");
        assert_eq!(asked.fallback.is_some(), stretched, "{scale}");
        assert_eq!(asked.prepass_extent, None, "{scale}");
    }
}

#[test]
fn linear_and_point_are_used_as_asked_at_any_scale() {
    for mode in [FrameScalerMode::Linear, FrameScalerMode::Point] {
        let p = plan(
            RenderScale2D::at(0.25).with_scaler(Some(mode)),
            1920,
            1080,
            1.0,
        );

        assert_eq!(p.effective_scaler, Some(mode));
        assert_eq!(p.requested_scaler, Some(mode));
        assert_eq!(p.fallback, None);
        assert_eq!(p.prepass_extent, None);
    }
}

#[test]
fn cas_says_what_its_header_says_about_scaling() {
    // CasSupportScaling is (out area) / (in area) <= 4
    assert!(CasConstants::supports_scaling(1920.0, 1080.0, 960.0, 540.0));
    assert!(CasConstants::supports_scaling(
        1920.0, 1080.0, 1280.0, 720.0
    ));
    assert!(!CasConstants::supports_scaling(
        1920.0, 1080.0, 959.0, 540.0
    ));
    assert!(CasConstants::supports_scaling(
        1920.0, 1080.0, 1920.0, 1080.0
    ));
    // Nothing is not supported rather than a divide by zero
    assert!(!CasConstants::supports_scaling(1920.0, 1080.0, 0.0, 540.0));
    assert!(!CasConstants::supports_scaling(0.0, 1080.0, 960.0, 540.0));
}

#[test]
fn cas_setup_works_out_the_headers_constants() {
    let none = CasConstants::for_sizes(0.0, 960.0, 540.0, 1920.0, 1080.0);
    assert_eq!(none.scale, [0.5, 0.5]);
    assert_eq!(none.offset[0], -0.25);
    assert_eq!(none.peak, -1.0 / 8.0);

    assert_eq!(
        CasConstants::for_sizes(1.0, 960.0, 540.0, 1920.0, 1080.0).peak,
        -1.0 / 5.0
    );
    near(
        CasConstants::for_sizes(0.5, 960.0, 540.0, 1920.0, 1080.0).peak,
        -1.0 / 6.5,
        1e-6,
    );
    assert_eq!(
        CasConstants::for_sizes(7.0, 960.0, 540.0, 1920.0, 1080.0).peak,
        -1.0 / 5.0
    );
    assert_eq!(
        CasConstants::for_sizes(f32::NAN, 960.0, 540.0, 1920.0, 1080.0).peak,
        -1.0 / 8.0
    );
}

// ---- AdaptiveRenderScaleTests ----------------------------------------------------------------------------------------

fn controller(policy: AdaptiveRenderScale) -> AdaptiveRenderScaleController {
    AdaptiveRenderScaleController::new(policy)
}

/// A policy whose only slow parts are the ones a test names.
fn quick(target_ms: f64) -> AdaptiveRenderScale {
    AdaptiveRenderScale {
        target_gpu_ms: target_ms,
        scale_down_samples: 1,
        scale_up_samples: 1,
        scale_down_cooldown_frames: 0,
        scale_up_cooldown_frames: 0,
        smoothing: 1.0,
        ..AdaptiveRenderScale::default()
    }
}

#[test]
fn invalid_policy_parameters_sanitize_deterministically() {
    // C# also gives negative cooldowns and sample counts; those cannot be written in `u32`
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
        smoothing: 2.5,
        max_valid_gpu_ms: -50.0,
        ..AdaptiveRenderScale::default()
    };

    let clean = broken.sanitized();

    assert_eq!(
        clean.target_gpu_ms,
        AdaptiveRenderScale::DEFAULT_TARGET_GPU_MS
    );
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
    assert_eq!(clean.smoothing, AdaptiveRenderScale::DEFAULT_SMOOTHING);
    assert!(clean.max_valid_gpu_ms >= clean.scale_down_threshold_ms() * 2.0);

    // Settling again changes nothing
    assert_eq!(clean, clean.sanitized());
}

#[test]
fn for_frame_rate_computes_expected_budgets_and_handles_invalid_inputs() {
    // The C# default share of the frame is 0.8
    let fps60 = AdaptiveRenderScale::for_frame_rate(60.0, 0.8);
    let fps120 = AdaptiveRenderScale::for_frame_rate(120.0, 0.8);
    let invalid = AdaptiveRenderScale::for_frame_rate(f64::NAN, -1.0);

    assert!((fps60.target_gpu_ms - 13.333).abs() < 5e-4);
    assert!((fps120.target_gpu_ms - 6.667).abs() < 5e-4);
    assert!((invalid.target_gpu_ms - 13.333).abs() < 5e-4);
}

#[test]
fn hysteresis_deadband_and_sample_confirmation_prevent_oscillation_and_spike_drops() {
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
    let mut c = controller(policy);

    // Samples inside [8.5, 11.0] ms must hold scale without drifting.
    for ms in [8.5, 9.0, 10.0, 10.9, 11.0, 9.5, 8.6] {
        let update = c.update(ms);
        assert!(!update.changed(), "{ms}");
        assert_eq!(update.action, AdaptiveScaleAction::Held, "{ms}");
        assert_eq!(update.scale, 0.80);
    }

    // Two over-budget spikes (< 3 required) followed by an in-band sample reset the streak without scaling down.
    assert_eq!(c.update(14.0).action, AdaptiveScaleAction::Held);
    assert_eq!(c.update(14.0).action, AdaptiveScaleAction::Held);
    assert_eq!(c.state(true).over_budget_streak, 2);

    assert_eq!(c.update(10.0).action, AdaptiveScaleAction::Held);
    assert_eq!(c.state(true).over_budget_streak, 0);
    assert_eq!(c.current_scale(), 0.80);

    // Three consecutive over-budget frames trigger scale down.
    assert!(!c.update(14.0).changed());
    assert!(!c.update(14.0).changed());
    let dropped = c.update(14.0);
    assert!(dropped.changed());
    assert_eq!(dropped.action, AdaptiveScaleAction::ScaledDown);
    assert!(dropped.scale < 0.80);
}

#[test]
fn cooldown_blocks_premature_adjustments_and_ignores_in_flight_stale_samples() {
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
    let mut c = controller(policy);

    // First heavy frame scales down from 1.0 -> 0.90.
    let first_drop = c.update(16.0);
    assert_eq!(first_drop.action, AdaptiveScaleAction::ScaledDown);
    assert_eq!(first_drop.scale, 0.90);

    // Next 3 frames are in settle/down-cooldown: even heavy stale GPU times must not drop scale or seed EMA.
    for _ in 0..3 {
        let cooling = c.update(25.0);
        assert!(!cooling.changed());
        assert_eq!(cooling.action, AdaptiveScaleAction::Cooldown);
        assert_eq!(cooling.scale, 0.90);
        assert!(!c.has_valid_sample());
    }

    // Frames 4..6 are past down-cooldown (3) but still inside up-cooldown (6): fast frames must not scale up yet.
    for _ in 0..3 {
        let cooling_up = c.update(4.0);
        assert!(!cooling_up.changed());
        assert_eq!(cooling_up.action, AdaptiveScaleAction::Cooldown);
        assert_eq!(cooling_up.scale, 0.90);
        assert!(c.has_valid_sample());
    }

    // Frame 7 (after 6 cooldown frames total) is allowed to scale up by at most max_step_up (0.05).
    let recovered = c.update(4.0);
    assert!(recovered.changed());
    assert_eq!(recovered.action, AdaptiveScaleAction::ScaledUp);
    assert_eq!(recovered.scale, 0.95);
}

#[test]
fn scale_steps_are_bounded_both_down_and_up() {
    let policy = AdaptiveRenderScale {
        min_scale: 0.5,
        max_scale: 1.0,
        step: 0.05,
        max_step_down: 0.10,
        max_step_up: 0.05,
        ..quick(10.0)
    };
    let mut c = controller(policy);

    // Extreme overload (80 ms vs 10 ms target) must step down by at most max_step_down (0.10), not jump to 0.50.
    let heavy_drop = c.update(80.0);
    assert_eq!(heavy_drop.action, AdaptiveScaleAction::ScaledDown);
    assert_eq!(heavy_drop.scale, 0.90);

    // Mild overload (11.0 ms vs 10.0 ms target -> ideal ~0.858, raw drop ~0.042) steps down by step (0.05).
    let mild_drop = c.update(11.0);
    assert_eq!(mild_drop.action, AdaptiveScaleAction::ScaledDown);
    assert_eq!(mild_drop.scale, 0.85);

    // Very fast frame (1.0 ms) must step up by at most max_step_up (0.05), not jump straight to 1.0.
    let rise = c.update(1.0);
    assert_eq!(rise.action, AdaptiveScaleAction::ScaledUp);
    assert_eq!(rise.scale, 0.90);
}

#[test]
fn manual_bounds_are_strictly_enforced_including_runtime_reconfiguration() {
    let policy = AdaptiveRenderScale {
        min_scale: 0.65,
        max_scale: 0.85,
        step: 0.05,
        max_step_down: 0.10,
        max_step_up: 0.10,
        ..quick(10.0)
    };
    let mut c = controller(policy);
    assert_eq!(c.current_scale(), 0.85);

    // Repeated heavy frames clamp at min_scale (0.65) and hold without fake cooldown.
    for _ in 0..10 {
        c.update(40.0);
    }
    assert_eq!(c.current_scale(), 0.65);
    assert_eq!(c.update(40.0).action, AdaptiveScaleAction::Held);

    // Repeated light frames clamp at max_scale (0.85) and never exceed it.
    for _ in 0..10 {
        c.update(2.0);
    }
    assert_eq!(c.current_scale(), 0.85);
    assert_eq!(c.update(2.0).action, AdaptiveScaleAction::Held);

    // Tightening max_scale at runtime immediately clamps the current scale.
    c.configure(AdaptiveRenderScale {
        max_scale: 0.75,
        ..policy
    });
    assert_eq!(c.current_scale(), 0.75);

    // Raising min_scale above the current scale immediately clamps up to the new floor.
    c.configure(AdaptiveRenderScale {
        min_scale: 0.80,
        max_scale: 0.90,
        ..policy
    });
    assert_eq!(c.current_scale(), 0.80);

    // Locking min_scale == max_scale freezes the scale under any load.
    c.configure(AdaptiveRenderScale {
        min_scale: 0.70,
        max_scale: 0.70,
        ..policy
    });
    assert_eq!(c.current_scale(), 0.70);
    assert_eq!(c.update(50.0).scale, 0.70);
    assert_eq!(c.update(1.0).scale, 0.70);
}

#[test]
fn invalid_gpu_samples_are_ignored_without_corrupting_scale_or_smoothing() {
    for bad in [
        f64::NAN,
        f64::INFINITY,
        f64::NEG_INFINITY,
        0.0,
        -1.5,
        1000.0,
    ] {
        let policy = AdaptiveRenderScale {
            smoothing: 0.5,
            max_valid_gpu_ms: 250.0,
            initial_scale: Some(0.80),
            ..quick(10.0)
        };
        let mut c = controller(policy);

        // Seed with a valid in-band sample first.
        c.update(10.0);
        let smoothed_before = c.smoothed_gpu_ms();
        let scale_before = c.current_scale();

        let result = c.update(bad);
        assert!(!result.changed(), "{bad}");
        assert_eq!(result.action, AdaptiveScaleAction::IgnoredInvalid, "{bad}");
        assert_eq!(c.current_scale(), scale_before, "{bad}");
        assert_eq!(c.smoothed_gpu_ms(), smoothed_before, "{bad}");
        assert_eq!(c.state(true).invalid_sample_count, 1, "{bad}");
    }
}

#[test]
fn missing_gpu_timestamps_hold_initial_scale_indefinitely() {
    let mut c = controller(AdaptiveRenderScale::default());

    for _ in 0..100 {
        let update = c.update(0.0);
        assert!(!update.changed());
        assert_eq!(update.action, AdaptiveScaleAction::IgnoredInvalid);
    }

    assert_eq!(c.current_scale(), 1.0);
    assert!(!c.has_valid_sample());
    assert_eq!(c.state(true).invalid_sample_count, 100);
}

#[test]
fn simulated_gpu_workload_converges_smoothly_without_oscillation() {
    // The target is 13.333 ms for 60 fps
    let policy = AdaptiveRenderScale::for_frame_rate(60.0, 0.8);
    let mut c = controller(policy);

    // A GPU workload that costs 24 ms at native (1.0) and scales linearly with pixel area (scale^2).
    // Ideal steady-state scale is around sqrt(13.333 / 24) ~= 0.745.
    let mut first_half = 0;
    let mut second_half = 0;
    for frame in 0..200 {
        let scale = f64::from(c.current_scale());
        let update = c.update(24.0 * scale * scale);
        if update.changed() {
            if frame < 100 {
                first_half += 1;
            } else {
                second_half += 1;
            }
        }
    }

    assert!(first_half > 0);
    assert_eq!(second_half, 0);
    assert!(
        (0.70..=0.80).contains(&c.current_scale()),
        "{}",
        c.current_scale()
    );
}

/// `FrameScaler.StepForTesting` in C# also counts frame numbers and a missing surface; this is the part of it that
/// Rust has, the controller feeding the plan the way `Pipeline2d::compute_target_layout` does.
#[test]
fn the_plan_adapts_follows_the_controller_and_recovers_to_native() {
    let policy = AdaptiveRenderScale {
        min_scale: 0.5,
        max_scale: 1.0,
        step: 0.05,
        max_step_down: 0.10,
        max_step_up: 0.10,
        scale_down_samples: 2,
        scale_up_samples: 2,
        ..quick(10.0)
    };
    let request = RenderScale2D::adaptive_budget(policy, FrameScalerMode::Cas, 0.25);
    let mut c = controller(policy);
    let step = |c: &mut AdaptiveRenderScaleController, ms: f64| {
        c.update(ms);
        RenderScalePlan2D::compute(request, [1920, 1080], 1.0, MAX, Some(c.current_scale()))
    };

    assert!(!c.state(false).active);

    // One heavy frame holds native
    let first = step(&mut c, 18.0);
    assert!(!first.active());
    assert_eq!(first.policy, RenderScalePolicy2D::Adaptive);
    assert!(c.state(true).active);
    assert_eq!(c.state(true).scale, 1.0);

    // The second heavy frame drops to 0.90
    let dropped = step(&mut c, 18.0);
    assert!(dropped.active());
    assert_eq!(dropped.effective_scaler, Some(FrameScalerMode::Cas));
    near(dropped.requested_scale, 0.90, 5e-5);
    assert_eq!(dropped.scene_extent, [1728, 972]);

    // Steady in-band frames change nothing
    let steady_a = step(&mut c, 10.0);
    let steady_b = step(&mut c, 10.0);
    assert_eq!(steady_a, dropped);
    assert_eq!(steady_b, dropped);

    // Two fast frames recover back to native and the scaling pass is off
    step(&mut c, 4.0);
    let recovered = step(&mut c, 4.0);
    assert!(!recovered.active());
    assert_eq!(recovered.scene_extent, [1920, 1080]);
}

#[test]
fn the_plan_clamps_the_adaptive_scale_to_manual_bounds() {
    let request = RenderScale2D::adaptive_budget(
        AdaptiveRenderScale {
            min_scale: 0.6,
            max_scale: 0.8,
            initial_scale: Some(0.75),
            ..AdaptiveRenderScale::default()
        },
        FrameScalerMode::Cas,
        0.0,
    );
    let at = |scale: Option<f32>| {
        RenderScalePlan2D::compute(request, [2000, 1000], 1.0, MAX, scale).scene_extent
    };

    assert_eq!(at(None), [1500, 750]);
    assert_eq!(at(Some(0.25)), [1200, 600]);
    assert_eq!(at(Some(1.0)), [1600, 800]);
    assert_eq!(at(Some(f32::NAN)), [1500, 750]);
    assert_eq!(at(Some(0.0)), [1500, 750]);
    assert_eq!(at(Some(f32::INFINITY)), [1500, 750]);
}

// ---- Beyond the C# cases: every policy over awkward sizes ------------------------------------------------------------

fn every_policy() -> Vec<(&'static str, RenderScale2D)> {
    vec![
        ("native", RenderScale2D::native()),
        ("manual 0.25", RenderScale2D::at(0.25)),
        ("manual 0.33", RenderScale2D::at(0.33)),
        ("manual 0.5", RenderScale2D::at(0.5)),
        ("manual 0.75", RenderScale2D::at(0.75)),
        ("manual 1", RenderScale2D::at(1.0)),
        ("auto", RenderScale2D::auto()),
        ("short edge 16", RenderScale2D::short_edge_of(16)),
        ("short edge 1080", RenderScale2D::short_edge_of(1080)),
        ("density", by_density()),
        (
            "adaptive",
            RenderScale2D::adaptive_budget(
                AdaptiveRenderScale::default(),
                FrameScalerMode::Cas,
                0.5,
            ),
        ),
        (
            "manual linear",
            RenderScale2D::at(0.3).with_scaler(Some(FrameScalerMode::Linear)),
        ),
        (
            "manual bilinear past cas",
            RenderScale2D::at(0.3).with_beyond_limit(UpscaleLimit::Bilinear),
        ),
    ]
}

const SIZES: [u32; 18] = [
    1, 2, 3, 5, 7, 16, 17, 100, 719, 720, 721, 1080, 1081, 1280, 1920, 2560, 3840, 5000,
];

#[test]
fn every_policy_makes_a_whole_nonempty_scene_no_bigger_than_the_window_or_the_gpu() {
    for (name, settings) in every_policy() {
        for limit in [1, 2, 100, 4096, MAX] {
            for &w in &SIZES {
                for &h in &SIZES {
                    for density in [0.5, 1.0, 2.0, 3.5] {
                        let p = RenderScalePlan2D::compute(settings, [w, h], density, limit, None);
                        let context = format!("{name} {w}x{h} density {density} limit {limit}");
                        assert_eq!(p.output_extent, [w, h], "{context}");
                        for axis in 0..2 {
                            let out = p.output_extent[axis];
                            let scene = p.scene_extent[axis];
                            assert!(scene >= 1, "{context}: {:?}", p.scene_extent);
                            assert!(scene <= out.max(1), "{context}: {:?}", p.scene_extent);
                            assert!(scene <= limit, "{context}: {:?}", p.scene_extent);
                        }
                        assert!(
                            p.effective_scale > 0.0 && p.effective_scale <= 1.0,
                            "{context}: {}",
                            p.effective_scale
                        );
                        assert_eq!(p.active(), p.scene_extent != p.output_extent, "{context}");
                    }
                }
            }
        }
    }
}

#[test]
fn cas_is_never_asked_for_more_than_four_times_the_area() {
    for (name, settings) in every_policy() {
        for &w in &SIZES {
            for &h in &SIZES {
                let p = plan(settings, w, h, 2.0);
                let context = format!("{name} {w}x{h}");
                let [sw, sh] = p.scene_extent;
                let cas = p.effective_scaler == Some(FrameScalerMode::Cas) && p.active();

                if let Some([pw, ph]) = p.prepass_extent {
                    assert!(cas, "{context}: a stretch without CAS");
                    assert!(p.fallback.is_none(), "{context}");
                    assert!(pw >= sw && ph >= sh, "{context}: {pw}x{ph} under {sw}x{sh}");
                    assert!(pw <= w && ph <= h, "{context}: {pw}x{ph} over the window");
                    assert!(
                        CasConstants::supports_scaling(w as f32, h as f32, pw as f32, ph as f32),
                        "{context}: {pw}x{ph}"
                    );
                    assert!(
                        !CasConstants::supports_scaling(w as f32, h as f32, sw as f32, sh as f32),
                        "{context}: the stretch was not needed"
                    );
                } else if cas {
                    assert!(
                        CasConstants::supports_scaling(w as f32, h as f32, sw as f32, sh as f32),
                        "{context}: CAS directly from {sw}x{sh}"
                    );
                }
                if p.fallback.is_some() {
                    assert_eq!(
                        p.effective_scaler,
                        Some(FrameScalerMode::Linear),
                        "{context}"
                    );
                    assert_eq!(p.requested_scaler, Some(FrameScalerMode::Cas), "{context}");
                }
            }
        }
    }
}

#[test]
fn the_short_edge_is_the_short_edge_asked_for_and_never_more_than_the_window_has() {
    for edge in [16, 100, 720, 1080, 4000] {
        for &w in &SIZES {
            for &h in &SIZES {
                let p = plan(RenderScale2D::short_edge_of(edge), w, h, 1.0);
                let short = w.min(h);
                let scene_short = p.scene_extent[0].min(p.scene_extent[1]);
                assert_eq!(scene_short, short.min(edge), "{edge} for {w}x{h}");
                if short > edge {
                    // The shape is kept to within the rounding of the long edge
                    let long = f64::from(w.max(h)) * f64::from(edge) / f64::from(short);
                    let scene_long = f64::from(p.scene_extent[0].max(p.scene_extent[1]));
                    assert!(
                        (scene_long - long).abs() <= 0.5 + 1e-9,
                        "{edge} for {w}x{h}"
                    );
                }
            }
        }
    }
}

#[test]
fn malformed_settings_never_panic_and_make_a_usable_plan() {
    let nasty = [f32::NAN, f32::INFINITY, f32::NEG_INFINITY, -1.0, 0.0, 1e30];
    for &a in &nasty {
        for &b in &nasty {
            let settings = RenderScale2D {
                policy: RenderScalePolicy2D::Adaptive,
                scale: a,
                short_edge: 0,
                fixed_resolution: Some(([0, 0], b)),
                sharpness: b,
                fxaa_relative_threshold: a,
                fxaa_absolute_threshold: b,
                density: DensityRenderScale {
                    target_density: a,
                    pixel_budget: f64::from(b),
                    minimum: b,
                    step: a,
                    native_from: b,
                },
                adaptive: AdaptiveRenderScale {
                    target_gpu_ms: f64::from(a),
                    min_scale: b,
                    max_scale: a,
                    initial_scale: Some(b),
                    step: a,
                    max_step_down: b,
                    max_step_up: a,
                    scale_down_threshold_ratio: f64::from(b),
                    scale_up_threshold_ratio: f64::from(a),
                    smoothing: f64::from(b),
                    max_valid_gpu_ms: f64::from(a),
                    ..AdaptiveRenderScale::default()
                },
                gpu_frame_ms: Some(f64::from(a)),
                ..RenderScale2D::native()
            };
            let clean = settings.sanitized();
            assert!((SMALLEST_RENDER_SCALE..=1.0).contains(&clean.scale));
            assert!((0.0..=1.0).contains(&clean.sharpness));
            assert!(clean.short_edge >= FEWEST_SHORT_EDGE);
            // `gpu_frame_ms` is a sample, not a setting: the controller refuses a bad one, so it is left as given
            let twice = RenderScale2D {
                gpu_frame_ms: None,
                ..clean.sanitized()
            };
            assert_eq!(
                RenderScale2D {
                    gpu_frame_ms: None,
                    ..clean
                },
                twice,
                "sanitizing twice changes it"
            );

            for density in [a, b, 1.0] {
                for (w, h) in [(1920, 1080), (1, 1), (0, 5)] {
                    let p = RenderScalePlan2D::compute(settings, [w, h], density, MAX, Some(a));
                    if w > 0 && h > 0 {
                        assert!(p.scene_extent[0] >= 1 && p.scene_extent[1] >= 1);
                    }
                    assert!(p.effective_scale.is_finite());
                    assert!(p.density.is_finite() && p.density > 0.0);
                }
            }
        }
    }
}

#[test]
fn density_is_monotonic_quantized_and_within_its_floor() {
    let policy = DensityRenderScale::default();
    let mut last_by_pixels = 1.0f32;
    for k in 1..=60 {
        // Growing windows at a fixed density never get a bigger scale
        let w = 640 * k;
        let h = 360 * k;
        let scale = policy.scale_for(w, h, 1.0);
        assert!(
            scale <= last_by_pixels + 1e-6,
            "{w}x{h}: {scale} after {last_by_pixels}"
        );
        assert!((policy.minimum..=1.0).contains(&scale), "{w}x{h}: {scale}");
        last_by_pixels = scale;
    }
    let mut last_by_density = 1.0f32;
    for k in 1..=80 {
        // Denser screens at a fixed size never get a bigger scale
        let density = 0.25 * k as f32;
        let scale = policy.scale_for(1920, 1080, density);
        assert!(
            scale <= last_by_density + 1e-6,
            "density {density}: {scale}"
        );
        last_by_density = scale;
        // Quantized to the step unless it is native or the floor
        if scale < 1.0 && scale > policy.minimum {
            let steps = scale / policy.step;
            assert!(
                (steps - steps.round()).abs() < 1e-3,
                "density {density}: {scale}"
            );
        }
    }
}

#[test]
fn a_controller_under_any_load_keeps_to_its_bounds_and_its_cooldowns() {
    let policy = AdaptiveRenderScale {
        target_gpu_ms: 10.0,
        min_scale: 0.4,
        max_scale: 0.95,
        step: 0.05,
        max_step_down: 0.15,
        max_step_up: 0.10,
        scale_down_samples: 2,
        scale_up_samples: 3,
        scale_down_cooldown_frames: 4,
        scale_up_cooldown_frames: 7,
        smoothing: 0.5,
        ..AdaptiveRenderScale::default()
    }
    .sanitized();
    let mut c = controller(policy);
    let mut seed = 0x2545_f491_4f6c_dd1du64;
    let mut next = move || {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        (seed >> 11) as f64 / (1u64 << 53) as f64
    };

    let mut since_change = u32::MAX;
    let mut invalid = 0;
    for frame in 0..20_000 {
        let roll = next();
        let sample = if roll < 0.04 {
            [f64::NAN, 0.0, -3.0, f64::INFINITY, 9_999.0][(next() * 5.0) as usize % 5]
        } else {
            1.0 + next() * 29.0
        };
        let valid = sample.is_finite() && sample > 0.0 && sample <= policy.max_valid_gpu_ms;
        let before = c.current_scale();
        let update = c.update(sample);
        let context = format!("frame {frame}, {sample} ms");

        assert_eq!(update.previous_scale, before, "{context}");
        assert!(
            (policy.min_scale..=policy.max_scale).contains(&update.scale),
            "{context}"
        );
        assert_eq!(update.scale, c.current_scale(), "{context}");
        assert_eq!(
            update.changed(),
            matches!(
                update.action,
                AdaptiveScaleAction::ScaledDown | AdaptiveScaleAction::ScaledUp
            ),
            "{context}"
        );
        let state = c.state(true);
        assert!(
            state.over_budget_streak == 0 || state.under_budget_streak == 0,
            "{context}: both streaks run"
        );
        if !valid {
            invalid += 1;
            assert_eq!(
                update.action,
                AdaptiveScaleAction::IgnoredInvalid,
                "{context}"
            );
            assert!(!update.changed(), "{context}");
        } else if update.changed() {
            let delta = (update.scale - before).abs();
            match update.action {
                AdaptiveScaleAction::ScaledDown => {
                    assert!(update.scale < before, "{context}");
                    assert!(delta <= policy.max_step_down + 1e-4, "{context}: {delta}");
                }
                _ => {
                    assert!(update.scale > before, "{context}");
                    assert!(delta <= policy.max_step_up + 1e-4, "{context}: {delta}");
                }
            }
            // No change inside the settle window, which is the shorter of the two cooldowns
            assert!(
                since_change
                    >= policy
                        .scale_down_cooldown_frames
                        .min(policy.scale_up_cooldown_frames),
                "{context}: changed {since_change} frames after the last change"
            );
            since_change = 0;
            continue;
        }
        if valid {
            since_change = since_change.saturating_add(1);
        }
    }
    assert_eq!(c.state(true).invalid_sample_count, invalid);
}

#[test]
fn reset_forgets_every_sample_and_goes_to_the_initial_scale() {
    let policy = AdaptiveRenderScale {
        initial_scale: Some(0.7),
        ..quick(10.0)
    };
    let mut c = controller(policy);
    assert_eq!(c.current_scale(), 0.7);
    c.update(f64::NAN);
    c.update(40.0);
    assert_ne!(c.current_scale(), 0.7);

    c.reset(policy);
    let state = c.state(true);
    assert_eq!(c.current_scale(), 0.7);
    assert!(!c.has_valid_sample());
    assert_eq!(state.invalid_sample_count, 0);
    assert_eq!(state.over_budget_streak, 0);
    assert_eq!(state.under_budget_streak, 0);
    assert_eq!(state.last_action, AdaptiveScaleAction::None);
}

#[test]
fn set_scale_clamps_to_the_bounds_and_ignores_nonsense() {
    let policy = AdaptiveRenderScale {
        min_scale: 0.5,
        max_scale: 0.9,
        ..quick(10.0)
    };
    let mut c = controller(policy);

    c.set_scale(0.2);
    assert_eq!(c.current_scale(), 0.5);
    c.set_scale(5.0);
    assert_eq!(c.current_scale(), 0.9);
    for bad in [f32::NAN, 0.0, -1.0, f32::NEG_INFINITY] {
        c.set_scale(bad);
        assert_eq!(c.current_scale(), 0.9, "{bad}");
    }
}

#[test]
fn an_inactive_state_is_the_inactive_state_whatever_the_controller_did() {
    let mut c = controller(AdaptiveRenderScale::default());
    c.update(80.0);
    c.update(f64::NAN);
    let state = c.state(false);
    assert!(!state.active);
    assert_eq!(state.scale, 1.0);
    assert_eq!(state.invalid_sample_count, 0);
    assert_eq!(state.last_action, AdaptiveScaleAction::None);
}

#[test]
fn spatial_reach_fallback_and_resize_follow_the_selected_mode() {
    for mode in [FrameScalerMode::Fsr1, FrameScalerMode::Gsr1] {
        let scale = RenderScale2D::at(0.25)
            .with_scaler(Some(mode))
            .with_sharpness(0.65);
        for (w, h) in [(1920, 1080), (1153, 767), (1920, 1080)] {
            let scaled = plan(scale, w, h, 1.);
            assert_eq!(scaled.requested_scaler, Some(mode));
            assert_eq!(scaled.effective_scaler, Some(mode));
            assert_eq!(scaled.sharpness, 0.65);
            assert_eq!(
                scaled.prepass_extent.is_some(),
                mode == FrameScalerMode::Fsr1
            );
            let fallback = plan(scale.with_beyond_limit(UpscaleLimit::Bilinear), w, h, 1.);
            assert_eq!(fallback.prepass_extent, None);
            assert_eq!(
                fallback.effective_scaler,
                Some(if mode == FrameScalerMode::Fsr1 {
                    FrameScalerMode::Linear
                } else {
                    mode
                })
            );
        }
        let half = plan(
            RenderScale2D::at(0.5).with_scaler(Some(mode)),
            1920,
            1080,
            1.,
        );
        assert_eq!(half.prepass_extent, None);
        assert_eq!(half.effective_scaler, Some(mode));
    }
}

#[allow(dead_code)]
#[path = "adapter_paths/support.rs"]
mod spatial_adapter;

#[test]
#[ignore = "requires HORIZON_GPU_TEST=1 and a real graphics adapter"]
fn spatial_offscreen_readback() {
    use horizon::{
        graphics::{
            Canvas, Color, Rect, RenderTarget, Renderer2D, effects::FrameScaler,
        },
        pipeline2d::{CompositionMode2D, FrameInput2D, Pipeline2D},
        presentation::Presentation2D,
    };
    let gpu=spatial_adapter::gpu();
    pollster::block_on(async {
        let source = gpu.target(16, 12).unwrap();
        let mut renderer = Renderer2D::offscreen(&gpu);
        let mut pattern = Canvas::new();
        pattern.fill_rect(Rect::new(7., 0., 9., 12.), Color::rgba(0.85, 0.9, 0.6, 0.7));
        pattern.fill_rect(Rect::new(3., 5., 10., 2.), Color::rgba(0.15, 0.4, 0.8, 0.9));
        renderer
            .render(&source, &pattern, Some(Color::rgba(0.2, 0.3, 0.25, 0.4)))
            .unwrap();
        let mut pipe = Pipeline2D::new(&gpu, RenderTarget::FORMAT);
        for mode in [FrameScalerMode::Fsr1, FrameScalerMode::Gsr1] {
            let mut scaler = FrameScaler::new(mode);
            for [w, h] in [[30, 21], [64, 48], [31, 23]] {
                let out = gpu.target(w, h).unwrap();
                let mut linear = FrameScaler::new(FrameScalerMode::Linear);
                linear.render_scaled(&gpu, &source, &out).unwrap();
                let reference = out.read_rgba(&gpu).await.unwrap();
                scaler.sharpness = 0.;
                scaler.render_scaled(&gpu, &source, &out).unwrap();
                let mild = out.read_rgba(&gpu).await.unwrap();
                scaler.sharpness = 1.;
                scaler.render_scaled(&gpu, &source, &out).unwrap();
                let sharp = out.read_rgba(&gpu).await.unwrap();
                assert_ne!(sharp, reference, "{mode:?} has no effect");
                if w < 64 || mode == FrameScalerMode::Gsr1 {
                    for (a, b) in sharp.chunks_exact(4).zip(reference.chunks_exact(4)) {
                        assert!(a[3].abs_diff(b[3]) <= 1, "{mode:?} alpha {a:?} {b:?}");
                        if mode == FrameScalerMode::Gsr1 {
                            for channel in 0..3 {
                                assert!(a[channel].abs_diff(b[channel]) <= 24);
                            }
                        }
                    }
                }
                if w == 64 && mode == FrameScalerMode::Fsr1 {
                    scaler.beyond_limit = UpscaleLimit::Bilinear;
                    scaler.render_scaled(&gpu, &source, &out).unwrap();
                    assert_eq!(out.read_rgba(&gpu).await.unwrap(), reference);
                    scaler.beyond_limit = UpscaleLimit::Prepass;
                }
                assert_ne!(mild, sharp, "{mode:?} sharpness inactive at {w}x{h}");
                scaler.release_targets();
            }
            for composition in [
                CompositionMode2D::UiOverWorld,
                CompositionMode2D::WholeFrameOffscreen,
            ] {
                let mut presentation = Presentation2D::default();
                presentation.render_scale = RenderScale2D::at(0.5).with_scaler(Some(mode));
                presentation.composition = composition;
                pipe.apply_presentation(&presentation);
                for [w, h] in [[80, 60], [128, 96]] {
                    let out = gpu.target(w, h).unwrap();
                    let mut world = Canvas::new();
                    let mut ui = Canvas::new();
                    world.fill_rect(
                        Rect::new(0., 0., w as f32, h as f32),
                        Color::rgb8(64, 128, 192),
                    );
                    ui.fill_rect(Rect::new(0., 0., 24., 24.), Color::GREEN);
                    let stats = pipe
                        .render_target(&out, 1., FrameInput2D::new(&world).with_ui(&ui))
                        .unwrap();
                    assert_eq!(stats.target_extent, [w / 2, h / 2]);
                    assert_eq!(pipe.last_scale_plan().unwrap().effective_scaler, Some(mode));
                    let pixels = out.read_rgba(&gpu).await.unwrap();
                    for (x, y, want) in [(10, 10, [0u8, 255, 0]), (w / 2, h / 2, [64u8, 128, 192])]
                    {
                        let i = ((y * w + x) * 4) as usize;
                        let got = &pixels[i..i + 3];
                        assert!(
                            got.iter().zip(want).all(|(a, b)| a.abs_diff(b) <= 3),
                            "{mode:?} {composition:?}: {got:?} vs {want:?}"
                        );
                    }
                    pipe.reset_device(&gpu, RenderTarget::FORMAT);
                }
            }
        }
    });
}
