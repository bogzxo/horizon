//! The room a screen leaves for windows, the taskbar's and the menu bar's left out (C#
//! `DesktopWindow.WorkAreaFor`'s source). `winit` 0.30 reports a monitor's whole bounds only, and
//! the work area is Win32's `SystemParametersInfo` / `GetMonitorInfo`, AppKit's `visibleFrame` or
//! the desktop's own, none of them safe to ask here. A host with a source registers a
//! [`WorkAreaProvider`] through [`PlatformWorkArea`]; without one the work area is the monitor.

use super::display::ScreenRect;
use std::sync::{Arc, PoisonError, RwLock};

/// A platform's way to say what a monitor leaves of itself for windows. Called on the window
/// thread.
pub trait WorkAreaProvider: Send + Sync {
    /// The work area of the monitor that fills `monitor` (physical desktop pixels), `None` when it
    /// is not known and the monitor itself stands.
    fn work_area(&self, monitor: ScreenRect) -> Option<ScreenRect>;
}

static PROVIDER: RwLock<Option<Arc<dyn WorkAreaProvider>>> = RwLock::new(None);

/// Where the platform's [`WorkAreaProvider`] is found.
pub struct PlatformWorkArea;

impl PlatformWorkArea {
    /// Registers the provider (replacing any), returning the one it replaced.
    pub fn register(provider: Arc<dyn WorkAreaProvider>) -> Option<Arc<dyn WorkAreaProvider>> {
        PROVIDER
            .write()
            .unwrap_or_else(PoisonError::into_inner)
            .replace(provider)
    }

    pub fn unregister() -> Option<Arc<dyn WorkAreaProvider>> {
        PROVIDER
            .write()
            .unwrap_or_else(PoisonError::into_inner)
            .take()
    }

    /// Whether the work area of a monitor can be told from the monitor.
    #[must_use]
    pub fn is_supported() -> bool {
        PROVIDER
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .is_some()
    }

    /// The work area of the monitor that fills `monitor`, the monitor when no provider knows it or
    /// the provider's answer is not inside it.
    #[must_use]
    pub fn of(monitor: ScreenRect) -> ScreenRect {
        let provider = PROVIDER
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .clone();
        provider
            .and_then(|p| p.work_area(monitor))
            .map(|work| work.intersect(monitor))
            .filter(|work| !work.is_empty())
            .unwrap_or(monitor)
    }
}
