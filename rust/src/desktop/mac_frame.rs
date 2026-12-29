//! The parts of a macOS title bar that `winit` has no call for: a bar tall enough for a program's own controls, with
//! the system's three buttons in its middle, and who gets the presses in it.

use objc2::{MainThreadMarker, rc::Retained};
use horizon_input::{PreciseScroll, ScrollPhase};
use objc2_app_kit::{NSApplication, NSEvent, NSEventType, NSToolbar, NSWindow, NSWindowToolbarStyle};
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

/// Whether `view` is the address of what the window shows, as [`horizon_macos::Asked::Type`] has it.
pub(crate) fn shows(window: &Window, view: usize) -> bool {
    let handle = window.window_handle().map(|handle| handle.as_raw());
    matches!(handle, Ok(RawWindowHandle::AppKit(handle)) if handle.ns_view.addr().get() == view)
}

/// Where the pointer is over the window, in its pixels. `winit` is silent about it while files are dragged there.
pub(crate) fn pointer(window: &Window) -> Option<winit::dpi::PhysicalPosition<f64>> {
    let native = native(window)?;
    let at = native.contentView()?.convertPoint_fromView(native.mouseLocationOutsideOfEventStream(), None);
    Some(winit::dpi::LogicalPosition::new(at.x, at.y).to_physical(window.scale_factor()))
}

/// Whether a button of the mouse is down now.
pub(crate) fn is_pressed() -> bool {
    NSEvent::pressedMouseButtons() != 0
}

/// How far the mouse itself went with the drag that is being handled, in points. The pointer stops at the edge of the
/// screen and this doesn't. None when the event on its way is another one.
pub(crate) fn dragged() -> Option<glam::DVec2> {
    let event = NSApplication::sharedApplication(MainThreadMarker::new()?).currentEvent()?;
    matches!(event.r#type(), NSEventType::LeftMouseDragged | NSEventType::RightMouseDragged | NSEventType::OtherMouseDragged)
        .then(|| glam::DVec2::new(event.deltaX(), event.deltaY()))
}

/// The phase of the scroll that is being handled, as the system says it. `winit` calls the glide after the fingers
/// are up a touch like the one before it. None when the event on its way is another one.
pub(crate) fn scroll_phase() -> Option<ScrollPhase> {
    let event = NSApplication::sharedApplication(MainThreadMarker::new()?).currentEvent()?;
    (event.r#type() == NSEventType::ScrollWheel)
        .then(|| PreciseScroll::phase_of(event.phase().0 as i64, event.momentumPhase().0 as i64))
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
