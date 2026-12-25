//! Lets the thread that draws come before the ones that load, see [`DRAW_FIRST`](crate::trial::DRAW_FIRST).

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
