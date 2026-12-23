//! The parts of a macOS title bar that `winit` has no call for: a bar tall enough for a program's own controls, with
//! the system's three buttons in its middle, and who gets the presses in it.

use objc2::{MainThreadMarker, rc::Retained};
use objc2_app_kit::{NSApplication, NSToolbar, NSWindow, NSWindowToolbarStyle};
use winit::raw_window_handle::{HasWindowHandle, RawWindowHandle};
use winit::window::Window;

fn native(window: &Window) -> Option<Retained<NSWindow>> {
    let main = MainThreadMarker::new()?;
    let RawWindowHandle::AppKit(handle) = window.window_handle().ok()?.as_raw() else {
        return None;
    };
    let view = handle.ns_view.as_ptr().cast_const();
    let windows = NSApplication::sharedApplication(main).windows();
    windows.iter().find(|window| {
        window
            .contentView()
            .is_some_and(|content| Retained::as_ptr(&content).cast() == view)
    })
}

/// Gives the window the compact bar of a Mac program, or takes it away. An empty toolbar makes the bar taller and puts
/// the three buttons in its middle. In full screen it would stay as an empty strip over the content.
pub(super) fn set_compact_bar(window: &Window, on: bool) {
    let (Some(main), Some(native)) = (MainThreadMarker::new(), native(window)) else {
        return;
    };
    if on == native.toolbar().is_some() {
        return;
    }
    native.setToolbar(on.then(|| NSToolbar::new(main)).as_deref());
    native.setToolbarStyle(NSWindowToolbarStyle::UnifiedCompact);
}

/// Whether the system moves the window when its title bar is dragged. While it does, it keeps the presses there.
pub(crate) fn set_movable(window: &Window, movable: bool) {
    if let Some(native) = native(window)
        && native.isMovable() != movable
    {
        native.setMovable(movable);
    }
}
