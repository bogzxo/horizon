//! Tells the application being quit (Cmd+Q, the Dock's Quit, logout) from its window being closed
//! (the title bar's button). Mirrors C# `Horizon.Platform.AppQuitTracker`.
//!
//! A window closed says so just before the quit that follows it; an application quit comes
//! alone. The host feeds it: [`super::DesktopServices::on_window_event`] reports every
//! `CloseRequested`, and whatever hears the system's quit calls [`AppQuitTracker::quit_seen`].

use std::sync::{Arc, Mutex, PoisonError};

#[derive(Debug, Default)]
struct State {
    close_seen: bool,
    quit_pending: bool,
}

/// Usable from any thread; clones share the state.
#[derive(Clone, Debug, Default)]
pub struct AppQuitTracker {
    state: Arc<Mutex<State>>,
}

impl AppQuitTracker {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The window was asked to close, which is followed by a quit that is not the application's.
    pub fn window_close_seen(&self) {
        self.lock().close_seen = true;
    }

    /// The system's quit came in.
    pub fn quit_seen(&self) {
        let mut state = self.lock();
        // The one a window close brings along with it
        if state.close_seen {
            state.close_seen = false;
        } else {
            state.quit_pending = true;
        }
    }

    /// Whether the application was asked to quit since this was last asked, so what is being
    /// closed now is a quit and not a window. Asked once for each close, it forgets.
    pub fn take_quit(&self) -> bool {
        let mut state = self.lock();
        let quit = state.quit_pending;
        state.quit_pending = false;
        state.close_seen = false;
        quit
    }
}
