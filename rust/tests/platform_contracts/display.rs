//! Display timing, a monitor's snapshot, and the choice of an exclusive fullscreen video mode.
//!
//! C# sources: `PlatformSharedTypesTests` (`DisplayTimingInfo`, the timing hub's once-per-change
//! publishing) and `Win32DisplayTimingTests` (what a refresh rate is). The Win32 test works the rate out
//! of the display path's rational and the panel's physical range, and winit reports one number, so
//! only the shapes a number can take are ported; see `docs/coverage/platform-contracts.md`. Video mode
//! selection has no C# test: the cases pin the order the Rust selector documents.

use horizon::desktop::{
    DisplayId, DisplayTimingHub, DisplayTimingInfo, MonitorInfo, ScreenRect, VideoModeInfo,
    VideoModeQuery,
};
use std::sync::{Arc, Mutex};

// ---------------------------------------------------------------------------------------------------
// Timing (PlatformSharedTypesTests)
// ---------------------------------------------------------------------------------------------------

#[test]
fn unknown_timing_is_zero_and_not_known() {
    assert_eq!(
        DisplayTimingInfo::UNKNOWN,
        DisplayTimingInfo::new(0.0, 0.0, false)
    );
    assert!(!DisplayTimingInfo::UNKNOWN.is_known());
    assert!(DisplayTimingInfo::new(120.0, 24.0, true).is_known());
}

#[test]
fn a_rate_that_is_not_a_number_or_not_above_zero_is_not_known() {
    for hz in [0.0, -60.0, f64::NAN, f64::INFINITY] {
        assert!(!DisplayTimingInfo::new(hz, 0.0, false).is_known(), "{hz}");
    }
    assert!(DisplayTimingInfo::new(59.94, 59.94, false).is_known());
}

#[test]
fn the_hub_publishes_each_timing_once_per_change() {
    let mut hub = DisplayTimingHub::new();
    assert_eq!(hub.current(), DisplayTimingInfo::UNKNOWN);

    let seen = Arc::new(Mutex::new(Vec::new()));
    let sink = Arc::clone(&seen);
    hub.subscribe(move |timing| sink.lock().expect("lock").push(timing));

    // The first timing is a change from nothing known, the same one again is not
    let promotion = DisplayTimingInfo::new(120.0, 10.0, true);
    assert!(hub.publish(promotion));
    assert!(!hub.publish(promotion));
    assert_eq!(hub.current(), promotion);

    let fixed = DisplayTimingInfo::new(60.0, 60.0, false);
    assert!(hub.publish(fixed));
    assert_eq!(hub.current(), fixed);

    assert_eq!(*seen.lock().expect("lock"), [promotion, fixed]);
}

#[test]
fn publishing_nothing_known_before_anything_is_known_is_no_change() {
    let mut hub = DisplayTimingHub::default();
    assert!(!hub.publish(DisplayTimingInfo::UNKNOWN));
}

#[test]
fn every_subscriber_hears_every_change() {
    let mut hub = DisplayTimingHub::new();
    let first = Arc::new(Mutex::new(0u32));
    let second = Arc::new(Mutex::new(0u32));
    for counter in [&first, &second] {
        let counter = Arc::clone(counter);
        hub.subscribe(move |_| *counter.lock().expect("lock") += 1);
    }
    hub.publish(DisplayTimingInfo::new(60.0, 60.0, false));
    hub.publish(DisplayTimingInfo::new(144.0, 48.0, true));
    assert_eq!(
        (*first.lock().expect("lock"), *second.lock().expect("lock")),
        (2, 2)
    );
}

#[cfg(panic = "unwind")]
#[test]
fn a_subscriber_that_fails_does_not_keep_the_others_from_hearing() {
    let mut hub = DisplayTimingHub::new();
    hub.subscribe(|_| panic!("subscriber failure"));
    let seen = Arc::new(Mutex::new(Vec::new()));
    let sink = Arc::clone(&seen);
    hub.subscribe(move |timing| sink.lock().expect("lock").push(timing));

    let promotion = DisplayTimingInfo::new(120.0, 10.0, true);
    assert!(hub.publish(promotion));
    assert!(!hub.publish(promotion));
    let regular = DisplayTimingInfo::new(60., 60., false);
    assert!(hub.publish(regular));
    assert_eq!(*seen.lock().expect("lock"), [promotion, regular]);
}

// ---------------------------------------------------------------------------------------------------
// The shapes of a refresh rate (Win32DisplayTimingTests, as far as winit's one number goes)
// ---------------------------------------------------------------------------------------------------

#[test]
fn a_rate_override_is_a_number_from_one_to_a_thousand() {
    for (text, expected) in [
        ("144", Some(144.0)),
        (" 59.94 ", Some(59.94)),
        ("1", Some(1.0)),
        ("1000", Some(1000.0)),
        ("0.5", None),
        ("0", None),
        ("1000.5", None),
        ("-60", None),
        ("fast", None),
        ("", None),
        ("NaN", None),
        ("inf", None),
    ] {
        assert_eq!(
            DisplayTimingInfo::parse_display_hz_override(text),
            expected,
            "{text:?}"
        );
    }
}

fn monitor(position: [i32; 2], size: [u32; 2], millihertz: Option<u32>) -> MonitorInfo {
    MonitorInfo {
        id: DisplayId(0),
        name: Some("Contract monitor".into()),
        position,
        size,
        scale_factor: 1.0,
        refresh_rate_millihertz: millihertz,
        is_primary: true,
        video_modes: Vec::new(),
    }
}

#[test]
fn a_monitors_millihertz_is_its_timing_and_a_fixed_rate() {
    // 60000 / 1001 is 59.94 Hz as the C# test has it, reported by winit in thousandths
    let ntsc = monitor([0, 0], [1920, 1080], Some(59_940));
    assert_eq!(ntsc.refresh_hz(), Some(59.94));
    assert_eq!(
        ntsc.timing_info(),
        DisplayTimingInfo::new(59.94, 59.94, false)
    );

    let fast = monitor([0, 0], [2560, 1440], Some(144_000));
    assert_eq!(
        fast.timing_info(),
        DisplayTimingInfo::new(144.0, 144.0, false)
    );
}

#[test]
fn a_monitor_that_says_no_rate_or_zero_has_unknown_timing() {
    for millihertz in [None, Some(0)] {
        let silent = monitor([0, 0], [1920, 1080], millihertz);
        assert_eq!(silent.refresh_hz(), None, "{millihertz:?}");
        assert_eq!(silent.timing_info(), DisplayTimingInfo::UNKNOWN);
    }
}

#[test]
fn a_monitors_bounds_are_its_position_and_size_on_the_virtual_desktop() {
    assert_eq!(
        monitor([-3840, -248], [3840, 2160], None).bounds_rect(),
        ScreenRect::new(-3840, -248, 3840, 2160)
    );
}

#[test]
fn a_video_modes_rate_and_shape() {
    let mode = VideoModeInfo {
        width: 1920,
        height: 1080,
        refresh_rate_millihertz: 59_940,
        bit_depth: 32,
    };
    assert_eq!(mode.refresh_hz(), 59.94);
    assert!((mode.aspect_ratio() - 16.0 / 9.0).abs() < 1e-6);
    let flat = VideoModeInfo { height: 0, ..mode };
    assert_eq!(flat.aspect_ratio(), 1.0);
}

// ---------------------------------------------------------------------------------------------------
// Choosing a fullscreen mode
// ---------------------------------------------------------------------------------------------------

fn mode(width: u32, height: u32, millihertz: u32, bit_depth: u16) -> VideoModeInfo {
    VideoModeInfo {
        width,
        height,
        refresh_rate_millihertz: millihertz,
        bit_depth,
    }
}

fn modes() -> Vec<VideoModeInfo> {
    vec![
        mode(1920, 1080, 60_000, 32),  // 0
        mode(1920, 1080, 59_940, 32),  // 1
        mode(1920, 1080, 144_000, 32), // 2
        mode(1920, 1080, 144_000, 24), // 3
        mode(2560, 1440, 60_000, 32),  // 4
        mode(1280, 720, 60_000, 32),   // 5
        mode(1280, 720, 240_000, 16),  // 6
    ]
}

#[test]
fn no_modes_is_no_choice() {
    assert_eq!(VideoModeQuery::desktop_native().select_index(&[]), None);
    assert_eq!(
        VideoModeQuery::resolution(1920, 1080).select_index(&[]),
        None
    );
}

#[test]
fn a_resolution_takes_the_exact_size_at_the_highest_rate_and_the_deeper_colour() {
    // Of the 1920 x 1080 modes, 144 Hz at 32 bits
    assert_eq!(
        VideoModeQuery::resolution(1920, 1080).select_index(&modes()),
        Some(2)
    );
}

#[test]
fn a_refresh_target_takes_the_closest_rate_at_the_exact_size() {
    let query = VideoModeQuery::resolution(1920, 1080).with_refresh_hz(60.0);
    assert_eq!(query.select_index(&modes()), Some(0));
    // 59.94 is nearer to 59.9 than the 60 is
    let ntsc = VideoModeQuery::resolution(1920, 1080).with_refresh_hz(59.9);
    assert_eq!(ntsc.select_index(&modes()), Some(1));
    let fast = VideoModeQuery::resolution(1920, 1080).with_refresh_hz(120.0);
    assert_eq!(fast.select_index(&modes()), Some(2));
}

#[test]
fn a_size_that_is_not_there_takes_the_nearest_one() {
    // 2400 x 1350 is 160 x 90 from 2560 x 1440 and 480 x 270 from 1920 x 1080
    assert_eq!(
        VideoModeQuery::resolution(2400, 1350).select_index(&modes()),
        Some(4)
    );
    // 1300 x 700 is nearest the 1280 x 720 modes, of which the faster one is taken
    assert_eq!(
        VideoModeQuery::resolution(1300, 700).select_index(&modes()),
        Some(6)
    );
}

#[test]
fn an_exact_size_beats_a_nearer_rate() {
    // 144 Hz exists only at 1920 x 1080, but the window asked for 1280 x 720, where 60 Hz is nearer
    // 144 than 240 is
    let query = VideoModeQuery::resolution(1280, 720).with_refresh_hz(144.0);
    assert_eq!(query.select_index(&modes()), Some(5));
}

#[test]
fn a_minimum_depth_leaves_out_the_shallower_modes() {
    let query = VideoModeQuery::resolution(1280, 720).with_refresh_hz(240.0);
    assert_eq!(query.select_index(&modes()), Some(6));
    assert_eq!(query.with_min_bit_depth(24).select_index(&modes()), Some(5));
    assert_eq!(
        VideoModeQuery::resolution(1920, 1080)
            .with_min_bit_depth(32)
            .select_index(&modes()),
        Some(2)
    );
    let impossible = VideoModeQuery::desktop_native().with_min_bit_depth(64);
    assert_eq!(impossible.select_index(&modes()), None);
}

#[test]
fn the_desktop_native_query_takes_the_highest_rate() {
    assert_eq!(
        VideoModeQuery::desktop_native().select_index(&modes()),
        Some(6)
    );
}

#[test]
fn the_same_modes_and_query_always_choose_the_same_mode() {
    let twins = vec![mode(800, 600, 60_000, 32), mode(800, 600, 60_000, 32)];
    let query = VideoModeQuery::resolution(800, 600);
    assert_eq!(query.select_index(&twins), Some(0));
    assert_eq!(query.select_index(&twins), Some(0));
}
