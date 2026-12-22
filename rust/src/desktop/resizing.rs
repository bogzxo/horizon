//! Whether the window is being resized right now, for an application that draws a snapshot of
//! the last frame, or holds its own work, while the edge is dragged (C# `IPlatformWindow.IsResizing`,
//! which is the system's live sizing loop on Windows).
//!
//! `winit` does not report the sizing loop, only the sizes it goes through. A window is resizing
//! from a size change until [`RESIZE_SETTLE`] passes with no other, which is as long as a drag of an
//! edge keeps the sizes coming and a short while after the hand lets go.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;
use web_time::Instant;

/// How long after the last size change the window is still taken to be resizing.
pub const RESIZE_SETTLE: Duration = Duration::from_millis(150);

/// Whether the window is resizing, readable from any thread. Published into
/// [`crate::GameEngine::resources`] by [`super::DesktopServices::attach_to_engine`].
#[derive(Clone, Debug, Default)]
pub struct ResizeState(Arc<AtomicBool>);

impl ResizeState {
    #[must_use]
    pub fn is_resizing(&self) -> bool {
        self.0.load(Ordering::Acquire)
    }

    pub(crate) fn set(&self, resizing: bool) {
        self.0.store(resizing, Ordering::Release);
    }
}

/// The time of the last size change, for [`ResizeState`].
#[derive(Clone, Copy, Debug, Default)]
pub struct ResizeTracker {
    last: Option<Instant>,
}

impl ResizeTracker {
    /// The window changed size at `now`.
    pub fn note(&mut self, now: Instant) {
        self.last = Some(now);
    }

    /// Whether the window is resizing at `now`, and when to look again, `None` once it has settled.
    pub fn poll(&mut self, now: Instant) -> (bool, Option<Instant>) {
        let Some(last) = self.last else {
            return (false, None);
        };
        let settled_at = last + RESIZE_SETTLE;
        if now >= settled_at {
            self.last = None;
            (false, None)
        } else {
            (true, Some(settled_at))
        }
    }
}
