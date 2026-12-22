//! Window state the application changes from anywhere: the quit tracker and the command queue the host
//! drains on its own thread.
//!
//! C# source: `Horizon/Platform/AppQuitTracker.cs`, which has no test of its own in `Horizon.Tests`, so
//! the cases are written from its documented behaviour (and the Rust tracker is a line for line port).
//! The command queue is the Rust host's replacement for calling the window from another thread, which
//! the C# `DesktopWindow` does by posting to the window; its cases pin the order and the mapping.

use horizon::desktop::{
    AppQuitTracker, BackdropKind, BackdropStatus, DesktopCommand, DesktopCommandQueue, ScreenRect,
    WindowBounds, WindowTileKind,
};

// ---------------------------------------------------------------------------------------------------
// Quit or close (AppQuitTracker)
// ---------------------------------------------------------------------------------------------------

#[test]
fn a_quit_that_comes_alone_is_the_applications() {
    let tracker = AppQuitTracker::new();
    assert!(!tracker.take_quit(), "nothing has been asked yet");
    tracker.quit_seen();
    assert!(tracker.take_quit());
}

#[test]
fn a_quit_that_follows_a_window_close_is_the_windows() {
    let tracker = AppQuitTracker::new();
    tracker.window_close_seen();
    tracker.quit_seen();
    assert!(!tracker.take_quit());
}

#[test]
fn the_answer_is_given_once() {
    let tracker = AppQuitTracker::new();
    tracker.quit_seen();
    assert!(tracker.take_quit());
    assert!(!tracker.take_quit(), "it forgets");
}

#[test]
fn a_window_close_that_no_quit_followed_is_forgotten_when_asked() {
    let tracker = AppQuitTracker::new();
    tracker.window_close_seen();
    // Asked at the close of a window that was not the last one: not a quit, and the close is spent
    assert!(!tracker.take_quit());
    // So the next quit that comes alone counts
    tracker.quit_seen();
    assert!(tracker.take_quit());
}

#[test]
fn a_window_close_takes_the_one_quit_it_brings_and_no_more() {
    let tracker = AppQuitTracker::new();
    tracker.window_close_seen();
    tracker.quit_seen();
    // A second quit has no close before it
    tracker.quit_seen();
    assert!(tracker.take_quit());
}

#[test]
fn an_application_quit_waiting_is_not_cancelled_by_a_window_closing_after_it() {
    let tracker = AppQuitTracker::new();
    tracker.quit_seen();
    tracker.window_close_seen();
    tracker.quit_seen();
    assert!(tracker.take_quit());
}

#[test]
fn clones_share_what_they_have_seen() {
    let tracker = AppQuitTracker::new();
    let listener = tracker.clone();
    listener.quit_seen();
    assert!(tracker.take_quit());
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn the_tracker_can_be_fed_from_another_thread() {
    let tracker = AppQuitTracker::new();
    let feeder = tracker.clone();
    std::thread::spawn(move || feeder.quit_seen())
        .join()
        .expect("the thread ends");
    assert!(tracker.take_quit());
}

// ---------------------------------------------------------------------------------------------------
// The command queue
// ---------------------------------------------------------------------------------------------------

#[test]
fn commands_come_out_in_the_order_they_went_in_and_only_once() {
    let queue = DesktopCommandQueue::new();
    assert!(queue.drain().is_empty());

    queue.set_title("first");
    queue.set_maximized(true);
    queue.toggle_maximized();
    queue.set_minimized(false);
    queue.bring_to_front();

    let drained = queue.drain();
    assert_eq!(drained.len(), 5);
    assert!(matches!(&drained[0], DesktopCommand::SetTitle(title) if title == "first"));
    assert!(matches!(drained[1], DesktopCommand::SetMaximized(true)));
    assert!(matches!(drained[2], DesktopCommand::ToggleMaximized));
    assert!(matches!(drained[3], DesktopCommand::SetMinimized(false)));
    assert!(matches!(drained[4], DesktopCommand::BringToFront));
    assert!(queue.drain().is_empty());
}

#[test]
fn every_handle_to_a_queue_feeds_the_same_one() {
    let queue = DesktopCommandQueue::new();
    let from_a_scene = queue.clone();
    from_a_scene.set_title("from elsewhere");
    queue.set_visible(true);
    assert_eq!(queue.drain().len(), 2);
    assert!(from_a_scene.drain().is_empty());
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn a_queue_can_be_fed_from_many_threads_without_losing_a_command() {
    let queue = DesktopCommandQueue::new();
    let threads: Vec<_> = (0..4)
        .map(|n| {
            let queue = queue.clone();
            std::thread::spawn(move || {
                for i in 0..25 {
                    queue.set_title(format!("{n}-{i}"));
                }
            })
        })
        .collect();
    for thread in threads {
        thread.join().expect("the thread ends");
    }
    let titles: Vec<String> = queue
        .drain()
        .into_iter()
        .filter_map(|command| match command {
            DesktopCommand::SetTitle(title) => Some(title),
            _ => None,
        })
        .collect();
    assert_eq!(titles.len(), 100);
    // Each thread's own commands are in the order that thread sent them
    for n in 0..4 {
        let own: Vec<usize> = titles
            .iter()
            .filter_map(|t| t.strip_prefix(&format!("{n}-")))
            .map(|i| i.parse().expect("a number"))
            .collect();
        assert_eq!(own, (0..25).collect::<Vec<_>>(), "thread {n}");
    }
}

#[test]
fn the_window_state_a_caller_asks_for_is_the_command_the_host_gets() {
    let queue = DesktopCommandQueue::new();
    let bounds = WindowBounds::new(Some([-20, 30]), [900, 700], false);
    queue.set_bounds(bounds);
    queue.tile_window(WindowTileKind::LeftHalf);
    queue.set_min_window_size(Some([640, 400]));
    queue.set_min_window_size(None);
    queue.set_decorations(false);
    queue.set_resizable(true);
    queue.save_bounds();
    queue.clear_saved_bounds();

    let drained = queue.drain();
    assert_eq!(drained.len(), 8);
    assert!(matches!(drained[0], DesktopCommand::SetBounds(b) if b == bounds));
    assert!(matches!(
        drained[1],
        DesktopCommand::TileWindow(WindowTileKind::LeftHalf)
    ));
    assert!(matches!(
        drained[2],
        DesktopCommand::SetMinWindowSize(Some([640, 400]))
    ));
    assert!(matches!(drained[3], DesktopCommand::SetMinWindowSize(None)));
    assert!(matches!(drained[4], DesktopCommand::SetDecorations(false)));
    assert!(matches!(drained[5], DesktopCommand::SetResizable(true)));
    assert!(matches!(drained[6], DesktopCommand::SaveBounds));
    assert!(matches!(drained[7], DesktopCommand::ClearSavedBounds));
}

#[test]
fn a_backdrop_request_carries_its_pause_and_defaults_to_none() {
    let queue = DesktopCommandQueue::new();
    queue.request_backdrop(BackdropKind::Mica);
    queue.request_backdrop_with_pause(BackdropKind::Acrylic, BackdropStatus::EnergySaver);
    queue.set_prefer_sdr_backdrop(true);
    queue.set_backdrop_focus_from_app(true);
    queue.set_clean_acrylic(true);

    let drained = queue.drain();
    assert!(matches!(
        drained[0],
        DesktopCommand::RequestBackdrop {
            kind: BackdropKind::Mica,
            pause: BackdropStatus::Off
        }
    ));
    assert!(matches!(
        drained[1],
        DesktopCommand::RequestBackdrop {
            kind: BackdropKind::Acrylic,
            pause: BackdropStatus::EnergySaver
        }
    ));
    assert!(matches!(
        drained[2],
        DesktopCommand::SetPreferSdrBackdrop(true)
    ));
    assert!(matches!(
        drained[3],
        DesktopCommand::SetBackdropFocusFromApp(true)
    ));
    assert!(matches!(drained[4], DesktopCommand::SetCleanAcrylic(true)));
}

#[test]
fn clipboard_commands_carry_their_payload_untouched() {
    let queue = DesktopCommandQueue::new();
    queue.copy_text("héllo");
    queue.copy_png(vec![137, 80, 78, 71]);
    queue.request_clipboard_text();
    queue.request_clipboard_png();

    let drained = queue.drain();
    assert!(matches!(&drained[0], DesktopCommand::CopyText(text) if text == "héllo"));
    assert!(matches!(&drained[1], DesktopCommand::CopyPng(png) if png == &[137, 80, 78, 71]));
    assert!(matches!(drained[2], DesktopCommand::RequestClipboardText));
    assert!(matches!(drained[3], DesktopCommand::RequestClipboardPng));
}

#[test]
fn a_tiled_window_goes_where_the_tile_is() {
    // What the host does with TileWindow: the work area of the window's screen, cut by the tile's kind
    let work = ScreenRect::new(0, 0, 1920, 1032);
    let queue = DesktopCommandQueue::new();
    queue.tile_window(WindowTileKind::RightHalf);
    let DesktopCommand::TileWindow(kind) = queue.drain().remove(0) else {
        panic!("a tile command");
    };
    assert_eq!(
        horizon::desktop::compute_tile_bounds(work, kind),
        ScreenRect::new(960, 0, 960, 1032)
    );
}
