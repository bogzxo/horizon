use horizon_ui::motion::UIOverscroll;

const STEP: f32 = 1.0 / 60.0;

#[test]
fn uioverscroll_elastic_pull_and_release_settles() {
    let mut o = UIOverscroll::new();
    let mut pos = 100.0f32;
    // Pull past bottom end (most = 100).
    let moved = o.scroll(
        &mut pos, 20.0, 100.0, 400.0, 1.0, true, true, false, STEP, false,
    );
    assert!(moved);
    assert!((pos - 100.0).abs() < 0.001);
    assert!(o.active());
    assert!(o.stretch > 0.0);

    // Release: held=false, gliding=false, then step until settled.
    for _ in 0..240 {
        o.step(STEP, 1.0, false, false);
        if !o.active() {
            break;
        }
    }
    assert!(!o.active());
    assert_eq!(o.shift().y, 0.0);
}

#[test]
fn uioverscroll_absorbs_trailing_momentum_after_bounce() {
    let mut o = UIOverscroll::new();
    let mut pos = 500.0f32;
    let most = 500.0f32;
    let extent = 400.0f32;

    // Hit end during momentum.
    o.scroll(
        &mut pos, 25.0, most, extent, 1.0, true, false, true, STEP, false,
    );
    assert!(o.active());
    o.step(STEP, 1.0, false, true);
    assert!(o.stretch.abs() > 0.0);

    // Trailing momentum events should not re-kick bounce direction repeatedly.
    let mut direction_flips = 0;
    let mut prev_vel_sign = 0.0f32;
    for _ in 0..40 {
        o.scroll(
            &mut pos, 20.0, most, extent, 1.0, true, false, true, STEP, false,
        );
        let before = o.stretch;
        o.step(STEP, 1.0, false, true);
        let vel = o.stretch - before;
        if prev_vel_sign < -0.01 && vel > 0.01 {
            direction_flips += 1;
        }
        if vel.abs() > 0.0001 {
            prev_vel_sign = vel;
        }
    }
    assert_eq!(direction_flips, 0);
}

#[test]
fn uioverscroll_speed_zero_snaps_instantly() {
    let mut o = UIOverscroll::new();
    let mut pos = 100.0f32;
    o.scroll(
        &mut pos, 20.0, 100.0, 400.0, 1.0, true, true, false, STEP, false,
    );
    assert!(o.active());
    o.step(STEP, 0.0, false, false);
    assert!(!o.active());
    assert_eq!(o.shift().y, 0.0);
}
