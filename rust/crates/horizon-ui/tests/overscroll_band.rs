//! Scroll boundary cases from UIOverscrollBandTests.cs.
use horizon_ui::motion::{ScrollEase, UIOverscroll};

/// C#: UIOverscrollBandTests.The_band_gives_less_the_further_it_is_pulled_and_undoes
#[test]
fn the_band_gives_less_the_further_it_is_pulled_and_undoes() {
    assert_eq!(UIOverscroll::band(0.0, 600.0), 0.0);
    let near = UIOverscroll::band(50.0, 600.0);
    let far = UIOverscroll::band(500.0, 600.0) - UIOverscroll::band(450.0, 600.0);
    assert!((10.0..=20.0).contains(&near), "near={near}");
    assert!(far < near, "far={far} near={near}");
    assert!(UIOverscroll::band(100000.0, 600.0) < 32.0);
    assert!((UIOverscroll::band(-80.0, 600.0) + UIOverscroll::band(80.0, 600.0)).abs() < 0.001);
    assert!((UIOverscroll::unband(UIOverscroll::band(80.0, 600.0), 600.0) - 80.0).abs() < 0.02);
}

/// C#: UIOverscrollBandTests.Fingers_hold_it_out_past_the_end_and_it_springs_back_when_they_lift
#[test]
fn fingers_hold_it_out_past_the_end_and_it_springs_back_when_they_lift() {
    let mut over = UIOverscroll::new();
    let mut position = 10.0f32;
    // Up by 40 from 10: 10 to the top, 30 into the band (held precise trackpad)
    assert!(over.scroll(
        &mut position,
        -40.0,
        1000.0,
        600.0,
        1.0,
        true,
        true,
        false,
        1.0 / 120.0,
        false
    ));
    assert_eq!(position, 0.0);
    assert!(over.held());
    assert!(
        (-16.0..=-6.0).contains(&over.stretch),
        "stretch={}",
        over.stretch
    );

    // Held still for a while, it stays out.
    let held = over.stretch;
    for _ in 0..60 {
        over.step(1.0 / 120.0, 1.0, true, false);
    }
    assert_eq!(over.stretch, held);

    // Lifted, it goes back to the end.
    for _ in 0..240 {
        over.step(1.0 / 120.0, 1.0, false, false);
    }
    assert!(!over.active());
    assert!(!over.held());
}

/// C#: UIOverscrollBandTests.Moving_back_in_takes_the_stretch_first_then_scrolls
#[test]
fn moving_back_in_takes_the_stretch_first_then_scrolls() {
    let mut over = UIOverscroll::new();
    let mut position = 0.0f32;
    over.scroll(
        &mut position,
        -30.0,
        1000.0,
        600.0,
        1.0,
        true,
        true,
        false,
        1.0 / 120.0,
        false,
    );
    assert_eq!(position, 0.0);
    assert!(over.active());

    // Back down by 50: 30 undoes the pull, 20 scrolls.
    over.scroll(
        &mut position,
        50.0,
        1000.0,
        600.0,
        1.0,
        true,
        true,
        false,
        1.0 / 120.0,
        false,
    );
    assert!((position - 20.0).abs() < 0.01, "position={position}");
    assert!(!over.active());
}

/// C#: UIOverscrollBandTests.A_glide_bounces_off_the_end_once
#[test]
fn a_glide_bounces_off_the_end_once() {
    let mut over = UIOverscroll::new();
    let mut position = 995.0f32;
    assert!(over.scroll(
        &mut position,
        20.0,
        1000.0,
        600.0,
        1.0,
        true,
        false,
        true,
        1.0 / 120.0,
        false
    ));
    assert_eq!(position, 1000.0);
    assert!(over.velocity > 0.0, "velocity={}", over.velocity);

    let velocity = over.velocity;
    // Another glide delta while already bouncing is absorbed (momentum already absorbed).
    over.scroll(
        &mut position,
        15.0,
        1000.0,
        600.0,
        1.0,
        true,
        false,
        true,
        1.0 / 120.0,
        false,
    );
    assert_eq!(over.velocity, velocity);

    let mut furthest = 0.0f32;
    for _ in 0..240 {
        over.step(1.0 / 120.0, 1.0, false, false);
        furthest = furthest.max(over.stretch);
    }
    assert!((0.5..=12.0).contains(&furthest), "furthest={furthest}");
    assert!(!over.active());
}

/// C#: UIOverscrollBandTests.A_log_scrolled_to_its_end_before_it_was_laid_out_scrolls_up_without_stretching
#[test]
fn a_log_scrolled_to_its_end_before_it_was_laid_out_scrolls_up_without_stretching() {
    let mut over = UIOverscroll::new();
    let mut position = f32::MAX;
    assert!(over.scroll(
        &mut position,
        -30.0,
        1000.0,
        600.0,
        1.0,
        true,
        true,
        false,
        1.0 / 120.0,
        false
    ));
    assert_eq!(position, 970.0);
    assert!(!over.active());

    let mut ease = ScrollEase::new();
    ease.wheel(f32::MAX, -48.0, 1000.0);
    let now = ease.step(1000.0, 1.0 / 60.0, 1.0);
    assert!((952.0..1000.0).contains(&now));
    assert_eq!(ease.goal, Some(952.0));
    assert!(!ease.over.active());
}

/// C#: UIOverscrollBandTests.A_bounce_off_the_bottom_overshooting_past_the_top_isnt_caught_by_fingers_scrolling_up
#[test]
fn a_bounce_off_the_bottom_overshooting_past_the_top_isnt_caught_by_fingers_scrolling_up() {
    let mut over = UIOverscroll::new();
    over.stretch = -0.06;
    over.velocity = 1.1;
    let mut position = 1000.0f32; // at bottom while stretch is a tiny top-side overshoot
    assert!(over.scroll(
        &mut position,
        -12.0,
        1000.0,
        600.0,
        1.0,
        true,
        true,
        false,
        1.0 / 120.0,
        false
    ));
    assert_eq!(position, 988.0);
    assert!(!over.active());
}

/// C#: UIOverscrollBandTests.Page_wheel_and_keyboard_stop_the_band_even_with_a_trackpad_phase
#[test]
fn page_wheel_and_keyboard_stop_the_band_even_with_a_trackpad_phase() {
    let mut ease = ScrollEase::new();
    ease.over.stretch = -5.0;
    ease.wheel(0.0, -48.0, 1000.0);
    assert!(!ease.over.active());

    ease.over.stretch = -5.0;
    ease.to(0.0, 1000.0);
    assert!(!ease.over.active());

    let mut over = UIOverscroll::new();
    over.stretch = -5.0;
    let mut position = 2.0f32;
    // page=true means non-elastic even if precise/held trackpad phase.
    assert!(over.scroll(
        &mut position,
        -600.0,
        1000.0,
        600.0,
        1.0,
        true,
        true,
        false,
        1.0 / 120.0,
        true
    ));
    assert_eq!(position, 0.0);
    assert!(!over.active());
}

/// C#: UIOverscrollBandTests.A_turn_with_no_phase_at_an_end_is_for_what_it_is_in
#[test]
fn a_turn_with_no_phase_at_an_end_is_for_what_it_is_in() {
    let mut over = UIOverscroll::new();
    let mut position = 0.0f32;
    // precise wheel but no held/gliding phase at end -> clamp path, cannot move further up.
    assert!(!over.scroll(
        &mut position,
        -10.0,
        1000.0,
        600.0,
        1.0,
        true,
        false,
        false,
        1.0 / 120.0,
        false
    ));
    assert!(!over.active());
    // can move down into content.
    assert!(over.scroll(
        &mut position,
        10.0,
        1000.0,
        600.0,
        1.0,
        true,
        false,
        false,
        1.0 / 120.0,
        false
    ));
    assert_eq!(position, 10.0);
}
