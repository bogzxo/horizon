//! Window bounds: work areas on a multi-monitor virtual desktop, the maximised region, tiling, DPI
//! changes, clamping after a monitor goes away, and the saved placement a window is restored from.
//!
//! C# sources: `MaximisedBoundsTests`, `Pass5DesktopPlatformTests` (DPI), and the `DesktopWindow` frame
//! code the `Frame.cs` / `Frame.Windows.cs` helpers live in. Restoring and saving have no C# test of their
//! own (they go through the window); the cases here pin the Rust text format and the clamp rules.

use horizon::desktop::{
    BoundsStore, DEFAULT_MIN_WINDOW_SIZE, PlatformError, ScreenRect, WindowBounds,
    WindowBoundsTracker, WindowTileKind, clamp_bounds_to_monitors, compute_tile_bounds,
    decode_bounds, encode_bounds, maximized_region, scale_from_dpi, scale_from_dpi_wparam,
    try_compute_dpi_suggested_rect, work_area_for,
};
use horizon::secondary::SecondaryWindowBounds;

fn ltrb(left: i32, top: i32, right: i32, bottom: i32) -> ScreenRect {
    ScreenRect::from_ltrb(left, top, right, bottom)
}

/// Two screens side by side as one machine has them, in physical pixels: a 4K one at 150% on the left of
/// the main one, a 1080p at 100%, each with its taskbar's room taken off the bottom, and a third above the
/// main one (the C# `MaximisedBoundsTests.Screens`). Each is (monitor, work area).
fn screens() -> [(ScreenRect, ScreenRect); 3] {
    [
        (ltrb(-3840, -248, 0, 1912), ltrb(-3840, -248, 0, 1840)),
        (ltrb(0, 0, 1920, 1080), ltrb(0, 0, 1920, 1032)),
        (ltrb(0, -1440, 2560, 0), ltrb(0, -1440, 2560, 0)),
    ]
}

// ---------------------------------------------------------------------------------------------------
// Work area and maximised region (MaximisedBoundsTests)
// ---------------------------------------------------------------------------------------------------

#[test]
fn a_maximised_window_shows_its_screens_work_area_and_nothing_on_the_next() {
    // What Windows makes a window maximised on each: its work area grown by the sizing frame, 12 px at
    // 150%, 8 at 100%
    let cases = [
        (ltrb(-3852, -260, 12, 1852), 0),
        (ltrb(-8, -8, 1928, 1040), 1),
        (ltrb(-8, -1448, 2568, 8), 2),
    ];
    let screens = screens();
    for (window, screen) in cases {
        let work = work_area_for(window, &screens);
        assert_eq!(work, screens[screen].1, "work area of {window:?}");

        let region = maximized_region(window, work);
        assert!(!region.is_empty(), "region of {window:?}");
        let shown = ScreenRect::new(
            region.x + window.x,
            region.y + window.y,
            region.width,
            region.height,
        );
        assert_eq!(shown, screens[screen].1, "what {window:?} shows");

        // Not a pixel of what is shown on any other screen. Touching along an edge is no overlap, and
        // `intersect` hands that back as a rectangle with no width or height.
        for (index, (monitor, _)) in screens.iter().enumerate() {
            if index != screen {
                let overlap = shown.intersect(*monitor);
                assert!(
                    overlap.width <= 0 || overlap.height <= 0,
                    "{window:?} shows pixels of screen {index}"
                );
            }
        }
    }
}

#[test]
fn no_region_for_a_window_already_inside_its_work_area_or_off_it() {
    let work = screens()[1].1;
    assert!(maximized_region(ltrb(0, 0, 1920, 1032), work).is_empty());
    assert!(maximized_region(ltrb(5000, 0, 6000, 500), work).is_empty());
}

#[test]
fn the_screen_is_the_one_with_most_of_the_window_or_the_nearest_with_none() {
    let screens = screens();
    assert_eq!(
        work_area_for(ltrb(-100, 100, 900, 700), &screens),
        screens[1].1
    );
    // Just below the main screen, off all of them: the main one is nearest (the 4K one reaches lower, but
    // far to the left)
    assert_eq!(
        work_area_for(ltrb(500, 1100, 800, 1200), &screens),
        screens[1].1
    );
}

#[test]
fn a_machine_with_no_screens_has_no_work_area() {
    assert!(work_area_for(ltrb(0, 0, 100, 100), &[]).is_empty());
}

#[test]
fn a_window_split_between_screens_takes_the_one_with_more_of_it() {
    let screens = screens();
    // 300 px on the 4K screen, 700 on the main one
    assert_eq!(
        work_area_for(ltrb(-300, 100, 700, 600), &screens),
        screens[1].1
    );
    // 700 px on the 4K screen, 300 on the main one
    assert_eq!(
        work_area_for(ltrb(-700, 100, 300, 600), &screens),
        screens[0].1
    );
}

// ---------------------------------------------------------------------------------------------------
// Virtual desktop changes: a monitor goes away, or the saved place is off every monitor
// ---------------------------------------------------------------------------------------------------

#[test]
fn a_window_on_a_removed_monitor_comes_back_on_the_nearest_one() {
    // The 4K screen on the left was unplugged
    let remaining = [screens()[1].0, screens()[2].0];
    let on_gone = WindowBounds::new(Some([-3000, 100]), [1000, 700], false);
    let moved = clamp_bounds_to_monitors(on_gone, &remaining, DEFAULT_MIN_WINDOW_SIZE);
    assert_eq!(moved.position, Some([0, 100]));
    assert_eq!(moved.size, [1000, 700]);
    assert!(!moved.maximized);
}

#[test]
fn a_window_larger_than_its_screen_is_cut_to_it() {
    let monitor = [ltrb(0, 0, 1920, 1080)];
    let big = WindowBounds::new(Some([-50, -60]), [3000, 2000], true);
    let fitted = clamp_bounds_to_monitors(big, &monitor, DEFAULT_MIN_WINDOW_SIZE);
    assert_eq!(fitted.position, Some([0, 0]));
    assert_eq!(fitted.size, [1920, 1080]);
    assert!(
        fitted.maximized,
        "the maximised flag is not the clamp's to change"
    );
}

#[test]
fn a_window_partly_off_the_screen_is_slid_back_in() {
    let monitor = [ltrb(0, 0, 1920, 1080)];
    let hanging = WindowBounds::new(Some([1500, 900]), [800, 600], false);
    let slid = clamp_bounds_to_monitors(hanging, &monitor, DEFAULT_MIN_WINDOW_SIZE);
    assert_eq!(slid.position, Some([1120, 480]));
    assert_eq!(slid.size, [800, 600]);
}

#[test]
fn a_window_already_on_a_screen_is_left_where_it_is() {
    let monitors = [screens()[0].0, screens()[1].0];
    let placed = WindowBounds::new(Some([-2000, 300]), [900, 700], false);
    assert_eq!(
        clamp_bounds_to_monitors(placed, &monitors, DEFAULT_MIN_WINDOW_SIZE),
        placed
    );
}

#[test]
fn a_small_size_is_raised_to_the_minimum_with_or_without_screens() {
    let tiny = WindowBounds::new(Some([10, 20]), [100, 100], false);
    let raised = clamp_bounds_to_monitors(tiny, &[], DEFAULT_MIN_WINDOW_SIZE);
    assert_eq!(raised.size, DEFAULT_MIN_WINDOW_SIZE);
    assert_eq!(raised.position, Some([10, 20]));

    // A window whose position the platform never says (Wayland, a browser) keeps no position to invent
    let unplaced = WindowBounds::new(None, [100, 100], false);
    let raised = clamp_bounds_to_monitors(unplaced, &[ltrb(0, 0, 1920, 1080)], [640, 400]);
    assert_eq!(raised.position, None);
    assert_eq!(raised.size, [640, 400]);
}

#[test]
fn the_default_minimum_is_the_title_bars_usable_size() {
    assert_eq!(DEFAULT_MIN_WINDOW_SIZE, [480, 320]);
}

// ---------------------------------------------------------------------------------------------------
// Tiling (DesktopWindow.ComputeTileBounds)
// ---------------------------------------------------------------------------------------------------

#[test]
fn halves_split_the_work_area_and_give_the_odd_pixel_to_the_second() {
    let work = ScreenRect::new(10, 20, 1001, 1033);
    assert_eq!(
        compute_tile_bounds(work, WindowTileKind::LeftHalf),
        ScreenRect::new(10, 20, 500, 1033)
    );
    assert_eq!(
        compute_tile_bounds(work, WindowTileKind::RightHalf),
        ScreenRect::new(510, 20, 501, 1033)
    );
    assert_eq!(
        compute_tile_bounds(work, WindowTileKind::TopHalf),
        ScreenRect::new(10, 20, 1001, 516)
    );
    assert_eq!(
        compute_tile_bounds(work, WindowTileKind::BottomHalf),
        ScreenRect::new(10, 536, 1001, 517)
    );
    assert_eq!(compute_tile_bounds(work, WindowTileKind::Fill), work);
}

#[test]
fn a_half_is_never_thinner_than_a_pixel() {
    let one = ScreenRect::new(5, 6, 1, 1);
    for kind in [
        WindowTileKind::LeftHalf,
        WindowTileKind::RightHalf,
        WindowTileKind::TopHalf,
        WindowTileKind::BottomHalf,
        WindowTileKind::Fill,
    ] {
        assert_eq!(compute_tile_bounds(one, kind), one, "{kind:?}");
    }
}

#[test]
fn a_work_area_with_no_room_tiles_to_nothing_at_its_origin() {
    for work in [
        ScreenRect::new(7, 9, 0, 500),
        ScreenRect::new(7, 9, 500, 0),
        ScreenRect::new(7, 9, -20, 500),
        ScreenRect::new(7, 9, 500, -3),
    ] {
        for kind in [
            WindowTileKind::LeftHalf,
            WindowTileKind::RightHalf,
            WindowTileKind::TopHalf,
            WindowTileKind::BottomHalf,
            WindowTileKind::CenterStage,
            WindowTileKind::Fill,
        ] {
            assert_eq!(
                compute_tile_bounds(work, kind),
                ScreenRect::new(7, 9, 0, 0),
                "{kind:?} in {work:?}"
            );
        }
    }
}

#[test]
fn centre_stage_is_four_fifths_wide_and_86_percent_tall_in_the_middle() {
    // 1920 * 0.80 = 1536, 1080 * 0.86 = 928.8 which rounds up to 929; the 151 px left over split 75 / 76
    assert_eq!(
        compute_tile_bounds(
            ScreenRect::new(0, 0, 1920, 1080),
            WindowTileKind::CenterStage
        ),
        ScreenRect::new(192, 75, 1536, 929)
    );
    // Offset by the work area's origin, which may be on a screen to the left and above
    assert_eq!(
        compute_tile_bounds(
            ScreenRect::new(-3840, -248, 3840, 2088),
            WindowTileKind::CenterStage
        ),
        ScreenRect::new(-3840 + 384, -248 + 146, 3072, 1796)
    );
}

#[test]
fn centre_stage_rounds_half_to_even_as_csharp_does() {
    // 75 * 0.86f is exactly 64.5 in single precision: MathF.Round gives 64, f32::round gives 65
    let stage = compute_tile_bounds(
        ScreenRect::new(100, 50, 100, 75),
        WindowTileKind::CenterStage,
    );
    assert_eq!(stage, ScreenRect::new(110, 55, 80, 64));
}

// ---------------------------------------------------------------------------------------------------
// DPI (Pass5DesktopPlatformTests)
// ---------------------------------------------------------------------------------------------------

fn pack_dpi(x: u32, y: u32) -> usize {
    ((y << 16) | x) as usize
}

#[test]
fn the_dpi_in_a_wparam_is_the_scale_the_window_is_drawn_at() {
    for (x, y, scale) in [
        (96, 96, 1.0),
        (120, 120, 1.25),
        (144, 144, 1.5),
        (192, 192, 2.0),
        // The horizontal one is the one that counts, the vertical one stands in when it is not said
        (0, 144, 1.5),
        (0, 0, 0.0),
    ] {
        assert_eq!(
            scale_from_dpi_wparam(pack_dpi(x, y)),
            scale,
            "dpi {x} x {y}"
        );
        assert_eq!(scale_from_dpi(x, y), scale, "dpi {x} x {y}");
    }
}

#[test]
fn only_the_low_words_of_the_wparam_are_a_dpi() {
    // The high bits of a 64-bit wparam are not part of either word (and are no bits at all on a 32-bit one)
    let noisy = pack_dpi(144, 144) | ((0xABCDu64 << 40) as usize);
    assert_eq!(scale_from_dpi_wparam(noisy), 1.5);
}

#[test]
fn the_dpi_suggested_rect_is_taken_as_it_is_down_to_the_minimum_size() {
    let min = (720, 480);
    let rect = |l, t, r, b| {
        try_compute_dpi_suggested_rect(l, t, r, b, min.0, min.1, false, false, false, false)
    };
    assert_eq!(
        rect(100, 200, 1700, 1100),
        Some(ScreenRect::new(100, 200, 1600, 900))
    );
    // Smaller than the minimum: the minimum, from the same corner
    assert_eq!(
        rect(10, 20, 310, 220),
        Some(ScreenRect::new(10, 20, 720, 480))
    );
}

#[test]
fn no_dpi_suggested_rect_while_the_window_is_not_a_plain_one() {
    let try_with = |maximized, minimized, fullscreen, in_dpi_change| {
        try_compute_dpi_suggested_rect(
            100,
            200,
            1700,
            1100,
            720,
            480,
            maximized,
            minimized,
            fullscreen,
            in_dpi_change,
        )
    };
    assert!(try_with(false, false, false, false).is_some());
    assert_eq!(try_with(true, false, false, false), None, "maximised");
    assert_eq!(try_with(false, true, false, false), None, "minimised");
    assert_eq!(try_with(false, false, true, false), None, "fullscreen");
    assert_eq!(
        try_with(false, false, false, true),
        None,
        "already handling a dpi change"
    );
}

#[test]
fn a_degenerate_dpi_suggested_rect_is_refused() {
    for (l, t, r, b) in [
        (100, 100, 100, 500),
        (100, 500, 500, 100),
        (100, 100, 50, 500),
    ] {
        assert_eq!(
            try_compute_dpi_suggested_rect(l, t, r, b, 720, 480, false, false, false, false),
            None,
            "({l}, {t}, {r}, {b})"
        );
    }
}

#[test]
fn a_new_tracker_has_a_normal_size_to_restore_and_a_minimum_of_at_least_a_pixel() {
    let tracker = WindowBoundsTracker::new([0, 0], true);
    assert_eq!(tracker.min_size(), [1, 1]);
    assert!(tracker.scale_to_display());
    let normal = tracker.normal_bounds();
    assert_eq!(normal.position, None);
    assert_eq!(normal.size, [1280, 720]);
    assert!(!normal.maximized);

    let mut tracker = WindowBoundsTracker::default();
    assert_eq!(tracker.min_size(), DEFAULT_MIN_WINDOW_SIZE);
    assert!(!tracker.scale_to_display());
    tracker.set_min_size([0, 400]);
    assert_eq!(tracker.min_size(), [1, 400]);
    tracker.set_scale_to_display(true);
    assert!(tracker.scale_to_display());
}

// ---------------------------------------------------------------------------------------------------
// Bounds that cross to the secondary window host
// ---------------------------------------------------------------------------------------------------

#[test]
fn bounds_cross_to_the_secondary_window_host_and_back() {
    let bounds = WindowBounds::new(Some([-30, 40]), [800, 600], true);
    let secondary = bounds.to_secondary_bounds();
    assert_eq!(
        secondary,
        SecondaryWindowBounds {
            x: -30,
            y: 40,
            width: 800,
            height: 600,
            maximized: true
        }
    );
    assert_eq!(WindowBounds::from(secondary), bounds);
    assert_eq!(WindowBounds::from_secondary_bounds(secondary), bounds);
}

#[test]
fn a_window_with_no_known_position_goes_to_the_host_at_the_origin() {
    let secondary = WindowBounds::new(None, [640, 480], false).to_secondary_bounds();
    assert_eq!((secondary.x, secondary.y), (0, 0));
    assert!(secondary.is_valid());
}

#[test]
fn bounds_are_valid_when_they_have_a_size_and_have_a_rect_when_they_have_a_place() {
    assert!(WindowBounds::new(None, [1, 1], false).is_valid());
    assert!(!WindowBounds::new(None, [0, 100], false).is_valid());
    assert!(!WindowBounds::new(None, [100, 0], false).is_valid());
    assert_eq!(
        WindowBounds::new(Some([3, 4]), [5, 6], false).as_rect(),
        Some(ScreenRect::new(3, 4, 5, 6))
    );
    assert_eq!(WindowBounds::new(None, [5, 6], false).as_rect(), None);
    assert_eq!(
        WindowBounds::new(Some([3, 4]), [0, 6], false).as_rect(),
        None
    );
}

// ---------------------------------------------------------------------------------------------------
// The saved placement: text form
// ---------------------------------------------------------------------------------------------------

#[test]
fn saved_bounds_read_back_as_they_were_written() {
    for bounds in [
        WindowBounds::new(Some([-1280, 40]), [1280, 720], false),
        WindowBounds::new(Some([0, 0]), [800, 600], true),
        WindowBounds::new(None, [1024, 768], false),
        WindowBounds {
            scale_factor: 1.5,
            ..WindowBounds::new(Some([10, 20]), [300, 400], false)
        },
    ] {
        let text = encode_bounds(&bounds);
        assert_eq!(
            decode_bounds(&text).expect("text just encoded decodes"),
            bounds,
            "{text}"
        );
    }
}

#[test]
fn the_position_is_left_out_of_the_text_when_it_is_not_known() {
    let text = encode_bounds(&WindowBounds::new(None, [1024, 768], false));
    assert!(!text.contains("x="), "{text}");
    assert!(!text.contains("y="), "{text}");
    assert!(text.contains("width=1024"));
    assert!(text.contains("height=768"));
}

#[test]
fn newer_files_with_keys_this_one_does_not_know_still_load() {
    let text = "colour=blue\r\n  x = -5 \r\ny=6\r\n\r\nwidth=700\r\nheight=500\r\nmaximized=true\r\nnote\r\n";
    let bounds = decode_bounds(text).expect("loads");
    assert_eq!(bounds.position, Some([-5, 6]));
    assert_eq!(bounds.size, [700, 500]);
    assert!(bounds.maximized);
    assert_eq!(bounds.scale_factor, 1.0);
}

#[test]
fn a_position_needs_both_coordinates() {
    let bounds = decode_bounds("x=5\nwidth=700\nheight=500\n").expect("loads");
    assert_eq!(bounds.position, None);
}

#[test]
fn saved_bounds_that_cannot_be_understood_are_refused() {
    for (text, why) in [
        ("", "nothing"),
        ("width=700\n", "no height"),
        ("height=500\n", "no width"),
        ("width=0\nheight=500\n", "no width to speak of"),
        ("width=700\nheight=0\n", "no height to speak of"),
        ("width=-700\nheight=500\n", "negative width"),
        ("width=wide\nheight=500\n", "a word for the width"),
        ("x=left\nwidth=700\nheight=500\n", "a word for x"),
        (
            "width=700\nheight=500\nmaximized=maybe\n",
            "maximised is not a bool",
        ),
        ("width=700\nheight=500\nscale=0\n", "scale zero"),
        ("width=700\nheight=500\nscale=-1\n", "scale below zero"),
        ("width=700\nheight=500\nscale=NaN\n", "scale not a number"),
        ("width=700\nheight=500\nscale=inf\n", "scale not finite"),
    ] {
        match decode_bounds(text) {
            Err(PlatformError::Invalid { .. }) => {}
            other => panic!("{why}: expected an invalid-data error, got {other:?}"),
        }
    }
}

// ---------------------------------------------------------------------------------------------------
// The saved placement: where it is kept
// ---------------------------------------------------------------------------------------------------

mod store {
    use super::*;
    use crate::support::StorageScope;
    use horizon::desktop::{MemoryStorage, PlatformStorage};
    use std::sync::Arc;

    fn in_memory() -> StorageScope {
        StorageScope::install(Arc::new(Arc::new(MemoryStorage::new())))
    }

    #[test]
    fn nothing_saved_yet_is_not_an_error() {
        let _storage = in_memory();
        assert_eq!(BoundsStore::new("Contracts").load().expect("loads"), None);
    }

    #[test]
    fn bounds_saved_in_one_run_are_the_ones_restored_in_the_next() {
        let _storage = in_memory();
        let saved = WindowBounds {
            scale_factor: 1.25,
            ..WindowBounds::new(Some([-1920, 30]), [1600, 900], true)
        };
        BoundsStore::new("Contracts").save(&saved).expect("saves");

        // A second store for the same program is the next run
        assert_eq!(
            BoundsStore::new("Contracts").load().expect("loads"),
            Some(saved)
        );
        // And another program's bounds are its own
        assert_eq!(BoundsStore::new("Other").load().expect("loads"), None);
    }

    #[test]
    fn a_save_replaces_the_one_before_and_a_clear_takes_it_away() {
        let _storage = in_memory();
        let store = BoundsStore::new("Contracts");
        store
            .save(&WindowBounds::new(Some([1, 2]), [300, 400], false))
            .expect("saves");
        let newer = WindowBounds::new(None, [500, 600], true);
        store.save(&newer).expect("saves again");
        assert_eq!(store.load().expect("loads"), Some(newer));

        store.clear().expect("clears");
        assert_eq!(store.load().expect("loads"), None);
        // Nothing to clear is not an error
        store.clear().expect("clears nothing");
    }

    #[test]
    fn bounds_with_no_size_are_not_worth_saving() {
        let _storage = in_memory();
        let store = BoundsStore::new("Contracts");
        let kept = WindowBounds::new(Some([1, 2]), [300, 400], false);
        store.save(&kept).expect("saves");
        assert!(matches!(
            store.save(&WindowBounds::new(Some([0, 0]), [0, 0], false)),
            Err(PlatformError::Invalid { .. })
        ));
        assert_eq!(store.load().expect("loads"), Some(kept));
    }

    #[test]
    fn a_file_that_is_not_bounds_is_an_error_the_program_can_carry_on_from() {
        let _storage = in_memory();
        let store = BoundsStore::new("Contracts");
        let path = store.path().expect("path");
        PlatformStorage::write_string(&path, "not a window at all").expect("writes");
        let error = store.load().expect_err("refused");
        assert!(!error.is_not_found());
        assert!(matches!(error, PlatformError::Invalid { .. }));
    }

    #[test]
    fn the_file_is_in_the_programs_state_folder() {
        let _storage = in_memory();
        let store = BoundsStore::new("Contracts");
        assert_eq!(store.app(), "Contracts");
        let path = store.path().expect("path");
        assert_eq!(
            path.parent(),
            Some(
                PlatformStorage::state("Contracts")
                    .expect("state")
                    .as_path()
            )
        );
        assert_eq!(
            path.file_name().and_then(|n| n.to_str()),
            Some("window-bounds.txt")
        );
    }

    #[test]
    fn a_program_name_that_would_leave_its_folder_is_refused() {
        let _storage = in_memory();
        assert!(BoundsStore::new("../elsewhere").path().is_err());
        assert!(BoundsStore::new("").load().is_err());
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn bounds_survive_on_disk_through_the_real_disk_storage() {
        use crate::support::{RootedDisk, TempTree};

        let tree = TempTree::new("bounds");
        let _storage = StorageScope::install(Arc::new(RootedDisk::new(tree.path())));
        let store = BoundsStore::new("Contracts");
        let saved = WindowBounds::new(Some([-30, 40]), [1280, 720], true);
        store.save(&saved).expect("saves");

        let file = store.path().expect("path");
        assert!(file.starts_with(tree.path()), "{file:?}");
        let folder = file.parent().expect("folder");
        assert_eq!(tree.names_in(folder), ["window-bounds.txt"]);
        let on_disk = std::fs::read_to_string(&file).expect("reads");
        assert_eq!(on_disk, encode_bounds(&saved));
        assert_eq!(store.load().expect("loads"), Some(saved));

        store.clear().expect("clears");
        assert!(tree.names_in(folder).is_empty());
        assert_eq!(store.load().expect("loads"), None);
    }
}
