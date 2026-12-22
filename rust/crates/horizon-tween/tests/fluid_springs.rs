use glam::Vec2;
use horizon_tween::{
    UICorners, UIDockMagnifier, UIRubberBand, UISpring, UISpring2D, UISpringPreset,
};

const DT: f32 = 1.0 / 60.0;

fn assert_approx(actual: f32, expected: f32, eps: f32, ctx: &str) {
    assert!(
        (actual - expected).abs() <= eps,
        "{ctx}: expected {expected}, got {actual} (|delta|={}, eps={eps})",
        (actual - expected).abs()
    );
}

#[test]
fn spring_presets_match_calibrated_profiles() {
    // C# FluidMotionTests.UISpringPreset_profiles_and_pixel_epsilon_settling_behave_as_calibrated
    // Smooth (critically damped): no overshoot.
    let mut smooth = UISpring::new(0.0);
    smooth.set_target(1.0);
    let mut max_smooth = 0.0f32;
    let mut smooth_steps = 0usize;
    while smooth.step_preset(DT, UISpringPreset::SMOOTH, 1.0, UISpring::POSITION_EPSILON)
        && smooth_steps < 300
    {
        max_smooth = max_smooth.max(smooth.value());
        smooth_steps += 1;
    }
    assert!(smooth.is_settled());
    assert_approx(smooth.value(), 1.0, 0.0001, "smooth settled value");
    assert!(
        max_smooth <= 1.0001,
        "smooth preset must not overshoot, peaked at {max_smooth}"
    );

    // Snappy settles faster than smooth.
    let mut snappy = UISpring::new(0.0);
    snappy.set_target(1.0);
    let mut snappy_steps = 0usize;
    while snappy.step_preset(DT, UISpringPreset::SNAPPY, 1.0, UISpring::POSITION_EPSILON)
        && snappy_steps < 300
    {
        snappy_steps += 1;
    }
    assert!(snappy.is_settled());
    assert_approx(snappy.value(), 1.0, 0.0001, "snappy settled value");
    assert!(
        snappy_steps < smooth_steps,
        "snappy ({snappy_steps}) should settle faster than smooth ({smooth_steps})"
    );

    // Interactive responds faster in early frames than smooth.
    let mut interactive = UISpring::new(0.0);
    let mut smooth_early = UISpring::new(0.0);
    interactive.set_target(1.0);
    smooth_early.set_target(1.0);
    for _ in 0..3 {
        interactive.step_preset(
            DT,
            UISpringPreset::INTERACTIVE,
            1.0,
            UISpring::POSITION_EPSILON,
        );
        smooth_early.step_preset(DT, UISpringPreset::SMOOTH, 1.0, UISpring::POSITION_EPSILON);
    }
    assert!(
        interactive.value() > smooth_early.value(),
        "interactive ({}) should lead smooth ({}) after 3 frames",
        interactive.value(),
        smooth_early.value()
    );

    // Bouncy overshoots then settles.
    let mut bouncy = UISpring::new(0.0);
    bouncy.set_target(1.0);
    let mut max_bouncy = 0.0f32;
    let mut bouncy_steps = 0usize;
    while bouncy.step_preset(DT, UISpringPreset::BOUNCY, 1.0, UISpring::POSITION_EPSILON)
        && bouncy_steps < 300
    {
        max_bouncy = max_bouncy.max(bouncy.value());
        bouncy_steps += 1;
    }
    assert!(bouncy.is_settled());
    assert_approx(bouncy.value(), 1.0, 0.0001, "bouncy settled value");
    assert!(
        max_bouncy > 1.015,
        "bouncy preset should visibly overshoot 1.0, peaked at {max_bouncy}"
    );
}

#[test]
fn spring_pixel_epsilon_settles_without_changing_target() {
    // C# FluidMotionTests pixel-epsilon case: larger epsilon settles earlier but lands on exact target.
    let mut default_eps = UISpring::new(0.0);
    let mut pixel_eps = UISpring::new(0.0);
    default_eps.set_target(200.0);
    pixel_eps.set_target(200.0);
    let mut default_steps = 0usize;
    let mut pixel_steps = 0usize;
    while default_eps.step_preset(DT, UISpringPreset::SNAPPY, 1.0, UISpring::POSITION_EPSILON)
        && default_steps < 400
    {
        default_steps += 1;
    }
    while pixel_eps.step_preset(DT, UISpringPreset::SNAPPY, 1.0, 0.1) && pixel_steps < 400 {
        pixel_steps += 1;
    }
    assert!(pixel_eps.is_settled());
    assert_approx(
        pixel_eps.value(),
        200.0,
        0.0001,
        "pixel-eps settles to target",
    );
    assert!(
        pixel_steps < default_steps,
        "pixel-epsilon spring ({pixel_steps}) should settle before default epsilon ({default_steps})"
    );
}

#[test]
fn spring_lifecycle_uninitialized_and_reduced_motion() {
    // Default is uninitialized/settled. set_target_value marks initialized without snapping value.
    let mut s = UISpring::default();
    assert!(s.is_settled());
    assert!(!s.initialized());
    s.set_target_value(10.0);
    assert!(s.initialized());
    assert!(!s.is_settled());
    let moved = s.step_preset(DT, UISpringPreset::SNAPPY, 1.0, UISpring::POSITION_EPSILON);
    assert!(moved, "initialized spring should move toward target");
    assert!(
        s.value() > 0.0 && s.value() < 10.0,
        "first step should move from 0 toward 10, got {}",
        s.value()
    );

    // Uninitialized set_target snaps immediately (Rust lifecycle contract).
    let mut snap = UISpring::default();
    snap.set_target(42.0);
    assert!(snap.is_settled());
    assert_approx(snap.value(), 42.0, 0.0001, "uninitialized target snaps");
    assert_approx(
        snap.velocity(),
        0.0,
        0.0001,
        "uninitialized target velocity",
    );

    // Reduced motion / speed scale 0 snaps instantly.
    let mut reduced = UISpring::new(0.0);
    reduced.set_target(42.0);
    let moving = reduced.step_with(DT, 0.26, 0.86, 0.0, UISpring::POSITION_EPSILON);
    assert!(!moving);
    assert!(reduced.is_settled());
    assert_approx(reduced.value(), 42.0, 0.0001, "speed 0 value");
    assert_approx(reduced.velocity(), 0.0, 0.0001, "speed 0 velocity");
}

#[test]
fn spring_retarget_preserves_velocity_and_continuity() {
    // C# AppleSpringsAndSheetsTests.UISpring_preserves_velocity_across_mid_flight_retarget
    let mut spring = UISpring::new(0.0);
    spring.set_target(1.0);
    for _ in 0..4 {
        spring.step(DT, 0.26, 0.86);
    }
    let value_before = spring.value();
    let velocity_before = spring.velocity();
    assert!(
        velocity_before > 0.5,
        "expected moving velocity, got {velocity_before}"
    );

    spring.set_target(0.0);
    assert_approx(
        spring.value(),
        value_before,
        0.0001,
        "retarget preserves value",
    );
    assert_approx(
        spring.velocity(),
        velocity_before,
        0.0001,
        "retarget preserves velocity",
    );

    // Tiny step: positive momentum carries smoothly before reversing toward 0.
    spring.step_with(0.002, 0.26, 0.86, 1.0, UISpring::POSITION_EPSILON);
    assert!(
        spring.value() > value_before,
        "value should continue past retarget momentarily: {} <= {}",
        spring.value(),
        value_before
    );

    for _ in 0..240 {
        if !spring.step(DT, 0.26, 0.86) {
            break;
        }
    }
    assert!(spring.is_settled());
    assert_approx(spring.value(), 0.0, 0.001, "retarget settles at new target");
    assert_approx(spring.velocity(), 0.0, 0.01, "retarget settles velocity");
}

#[test]
fn spring2d_converges_and_corners_concentric() {
    // C# AppleSpringsAndSheetsTests.UISpring2D_converges_and_UICorners_concentric_formula
    let mut spring = UISpring2D::new(Vec2::ZERO);
    spring.set_target(Vec2::new(100.0, -50.0));
    let mut moving = true;
    for _ in 0..300 {
        if !moving {
            break;
        }
        moving = spring.step(DT, 0.22, 0.88);
    }
    assert!(!moving);
    assert!(spring.is_settled());
    assert_approx(spring.value().x, 100.0, 0.01, "spring2d x");
    assert_approx(spring.value().y, -50.0, 0.01, "spring2d y");

    assert_approx(UICorners::concentric(0.0, 4.0), 0.0, 0.0001, "zero outer");
    assert_approx(
        UICorners::concentric(-2.0, 4.0),
        0.0,
        0.0001,
        "negative outer",
    );
    assert_approx(UICorners::concentric(16.0, 4.0), 12.0, 0.0001, "normal");
    assert_approx(
        UICorners::concentric(10.0, 8.0),
        4.0,
        0.0001,
        "min clamp default",
    );
    assert_approx(
        UICorners::concentric_min(10.0, 8.0, 2.0),
        2.0,
        0.0001,
        "min clamp explicit",
    );
    assert_approx(
        UICorners::concentric(16.0, -3.0),
        16.0,
        0.0001,
        "negative inset treated as 0",
    );
}

#[test]
fn rubber_band_clamp_unclamp_symmetry_and_round_trip() {
    // C# FluidMotionTests.UIRubberBand_Clamp_and_Unclamp_enforce_asymptote_symmetry_and_round_trip
    let extent = 400.0f32;
    let coeff = UIRubberBand::DEFAULT_COEFF;
    assert_approx(
        UIRubberBand::clamp(0.0, extent, coeff),
        0.0,
        0.0001,
        "clamp 0",
    );
    assert_approx(
        UIRubberBand::unclamp(0.0, extent, coeff),
        0.0,
        0.0001,
        "unclamp 0",
    );
    assert_approx(
        UIRubberBand::clamp(f32::NAN, extent, coeff),
        0.0,
        0.0001,
        "clamp nan",
    );
    assert_approx(
        UIRubberBand::unclamp(f32::NAN, extent, coeff),
        0.0,
        0.0001,
        "unclamp nan",
    );

    let huge = UIRubberBand::clamp(250_000.0, extent, coeff);
    assert!(
        huge > 390.0 && huge < 400.0,
        "huge pull must be asymptotic below extent: {huge}"
    );

    let d1 = UIRubberBand::clamp(40.0, extent, coeff);
    let d2 = UIRubberBand::clamp(80.0, extent, coeff) - d1;
    assert!(
        d1 > d2 && d2 > 0.0,
        "decreasing marginal give: d1={d1} d2={d2}"
    );

    let pos = UIRubberBand::clamp(120.0, extent, coeff);
    let neg = UIRubberBand::clamp(-120.0, extent, coeff);
    assert_approx(neg, -pos, 0.0001, "odd symmetry");
    assert_approx(
        UIRubberBand::unclamp(pos, extent, coeff),
        120.0,
        0.01,
        "round trip pos",
    );
    assert_approx(
        UIRubberBand::unclamp(neg, extent, coeff),
        -120.0,
        0.01,
        "round trip neg",
    );
}

#[test]
fn dock_magnifier_bounds_peak_and_symmetry() {
    // C# AppleSpringsAndSheetsTests.UIDockMagnifier_ScaleForDistance_respects_cosine_bell_bounds
    let radius = UIDockMagnifier::DEFAULT_RADIUS_PX;
    let boost = UIDockMagnifier::DEFAULT_MAX_BOOST;
    let at_center = UIDockMagnifier::scale_for_distance(0.0, radius, boost);
    let at_edge = UIDockMagnifier::scale_for_distance(radius, radius, boost);
    let beyond = UIDockMagnifier::scale_for_distance(radius + 20.0, radius, boost);
    assert_approx(at_center, 1.0 + boost, 0.0001, "center peak");
    assert_approx(at_edge, 1.0, 0.0001, "edge");
    assert_approx(beyond, 1.0, 0.0001, "beyond radius");

    let left = UIDockMagnifier::scale_for_distance(-24.0, radius, boost);
    let right = UIDockMagnifier::scale_for_distance(24.0, radius, boost);
    assert_approx(left, right, 0.0001, "symmetry");

    // Smooth monotonic falloff from center to edge.
    let d10 = UIDockMagnifier::scale_for_distance(10.0, radius, boost);
    let d34 = UIDockMagnifier::scale_for_distance(34.0, radius, boost);
    let d60 = UIDockMagnifier::scale_for_distance(60.0, radius, boost);
    assert!(
        at_center > d10 && d10 > d34 && d34 > d60 && d60 > 1.0,
        "monotonic falloff: center={at_center} d10={d10} d34={d34} d60={d60}"
    );

    // Disabled/degenerate cases.
    assert_approx(
        UIDockMagnifier::scale_for_distance(0.0, 0.0, boost),
        1.0,
        0.0001,
        "zero radius",
    );
    assert_approx(
        UIDockMagnifier::scale_for_distance(0.0, radius, 0.0),
        1.0,
        0.0001,
        "zero boost",
    );
}
