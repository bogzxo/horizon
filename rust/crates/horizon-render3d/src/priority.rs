//! Which threads come first when the computer is busy: the one that draws before the ones that load, see
//! [`DRAW_FIRST`](crate::trial::DRAW_FIRST), and those that compile for a later scene after all of them.

/// Gives the calling thread the priority that the switch says, when that has changed. Both are of the ordinary kind. The
/// threads of the sound are before them, and one thread that comes first leaves all other cores to those that load.
pub(crate) fn follow() {
    #[cfg(windows)]
    {
        use std::cell::Cell;
        use thread_priority::{ThreadPriority, WinAPIThreadPriority as Of, set_current_thread_priority};
        thread_local!(static NOW: Cell<u32> = const { Cell::new(0) });
        let wanted = crate::trial::DRAW_FIRST.get() as u32;
        if NOW.replace(wanted) != wanted {
            let of = match wanted {
                0 => Of::Normal,
                1 => Of::AboveNormal,
                _ => Of::Highest,
            };
            if let Err(why) = set_current_thread_priority(ThreadPriority::Os(of.into())) {
                horizon_core::log_warning!("The thread that draws keeps its priority: {why:?}.");
            }
        }
    }
}

/// For a thread that compiles. What is made `ahead` for a later scene comes after everything else, as nobody waits for it. What a scene
/// waits for keeps its priority, or it would take three times as long beside a build. Linux and macOS share the cores out by themselves, so
/// it only counts on Windows.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn behind(ahead: bool) {
    #[cfg(not(windows))]
    let _ = ahead;
    #[cfg(windows)]
    if crate::trial::COMPILE_BEHIND.get() > if ahead { 0.0 } else { 1.0 } {
        use thread_priority::{ThreadPriority, WinAPIThreadPriority, set_current_thread_priority};
        _ = set_current_thread_priority(ThreadPriority::Os(WinAPIThreadPriority::BelowNormal.into()));
    }
}
