//! The lock of the pointer on macOS. The system only stops moving the pointer, wherever it is. A game hears of motion
//! while the pointer is over one of its windows, so the pointer goes to the middle of the window first. It is locked only
//! while the window has the focus. What the game wants is kept apart from that, for it may ask before the focus comes.

use winit::dpi::PhysicalPosition;

type Place = PhysicalPosition<f64>;

/// What the lock needs of a window. Places are in pixels from the top left corner of its content.
pub(crate) trait Hold {
    fn has_focus(&self) -> bool;
    /// Whether a mouse button is down. A drag of the title bar would break off if the pointer went elsewhere.
    fn is_pressed(&self) -> bool;
    /// Where the pointer is, if that is inside the window.
    fn place(&self) -> Option<Place>;
    fn middle(&self) -> Place;
    /// Moves the pointer. This ends a lock, so it can't come after [`lock`](Self::lock).
    fn put(&self, place: Place);
    fn lock(&self) -> bool;
    fn free(&self);
    fn show(&self, visible: bool);
}

#[derive(Debug, Default)]
pub(crate) struct PointerLock {
    is_wanted: bool,
    is_held: bool,
    /// Where the pointer goes when it is given back.
    from: Option<Place>,
    /// The next motion has the way to the middle in it.
    has_jumped: bool,
}

impl PointerLock {
    pub(crate) const fn want(&mut self, on: bool) {
        self.is_wanted = on;
    }

    /// Locks or frees the pointer as the wish and the focus say. Returns whether it is locked.
    pub(crate) fn settle(&mut self, window: &impl Hold) -> bool {
        let holds = self.is_wanted && window.has_focus();
        if holds && !self.is_held && !window.is_pressed() {
            self.from = window.place();
            window.put(window.middle());
            self.is_held = window.lock();
            // Without this a lock that fails would be tried again in each frame, and pull the pointer to the middle.
            self.is_wanted = self.is_held;
            if self.is_held {
                window.show(false);
                self.has_jumped = true;
            }
        } else if !holds && self.is_held {
            self.is_held = false;
            window.free();
            if let Some(place) = self.from.take() {
                window.put(place);
            }
            window.show(true);
        }
        self.is_held
    }

    /// Whether a motion of the mouse counts. The first one after the lock doesn't.
    pub(crate) const fn counts_motion(&mut self) -> bool {
        !std::mem::replace(&mut self.has_jumped, false)
    }
}

#[cfg(target_os = "macos")]
impl Hold for winit::window::Window {
    fn has_focus(&self) -> bool {
        Self::has_focus(self)
    }
    fn is_pressed(&self) -> bool {
        crate::desktop::mac_frame::is_pressed()
    }
    fn place(&self) -> Option<Place> {
        let size = self.inner_size();
        crate::desktop::mac_frame::pointer(self).filter(|at| {
            (0.0..f64::from(size.width)).contains(&at.x) && (0.0..f64::from(size.height)).contains(&at.y)
        })
    }
    fn middle(&self) -> Place {
        let size = self.inner_size();
        Place::new(f64::from(size.width) * 0.5, f64::from(size.height) * 0.5)
    }
    fn put(&self, place: Place) {
        let _ = self.set_cursor_position(place);
    }
    fn lock(&self) -> bool {
        self.set_cursor_grab(winit::window::CursorGrabMode::Locked).is_ok()
    }
    fn free(&self) {
        let _ = self.set_cursor_grab(winit::window::CursorGrabMode::None);
    }
    fn show(&self, visible: bool) {
        self.set_cursor_visible(visible);
    }
}

#[cfg(test)]
mod tests {
    use std::cell::{Cell, RefCell};

    use super::*;

    const MIDDLE: Place = Place::new(400.0, 300.0);
    const OUT: &str = "nowhere";

    /// A window that writes down what is asked of it.
    #[derive(Default)]
    struct Fake {
        focus: Cell<bool>,
        pressed: Cell<bool>,
        pointer: Cell<Option<Place>>,
        calls: RefCell<Vec<String>>,
    }

    impl Fake {
        fn call(&self, what: impl Into<String>) {
            self.calls.borrow_mut().push(what.into());
        }
        fn calls(&self) -> String {
            let calls = self.calls.take();
            if calls.is_empty() { OUT.into() } else { calls.join(", ") }
        }
    }

    impl Hold for Fake {
        fn has_focus(&self) -> bool {
            self.focus.get()
        }
        fn is_pressed(&self) -> bool {
            self.pressed.get()
        }
        fn place(&self) -> Option<Place> {
            self.pointer.get()
        }
        fn middle(&self) -> Place {
            MIDDLE
        }
        fn put(&self, place: Place) {
            self.call(format!("put {} {}", place.x, place.y));
        }
        fn lock(&self) -> bool {
            self.call("lock");
            true
        }
        fn free(&self) {
            self.call("free");
        }
        fn show(&self, visible: bool) {
            self.call(if visible { "show" } else { "hide" });
        }
    }

    #[test]
    fn the_pointer_goes_to_the_middle_before_it_is_locked_and_back_afterwards() {
        let (window, mut lock) = (Fake::default(), PointerLock::default());
        window.focus.set(true);
        window.pointer.set(Some(Place::new(20.0, 30.0)));
        assert!(!lock.settle(&window));
        assert_eq!(window.calls(), OUT, "nobody asked for it");
        lock.want(true);
        assert!(lock.settle(&window) && lock.settle(&window));
        assert_eq!(window.calls(), "put 400 300, lock, hide", "once is enough");
        lock.want(false);
        assert!(!lock.settle(&window));
        assert_eq!(window.calls(), "free, put 20 30, show");
        // From outside of the window it stays in the middle, where a menu can be used.
        window.pointer.set(None);
        lock.want(true);
        lock.settle(&window);
        lock.want(false);
        lock.settle(&window);
        assert_eq!(window.calls(), "put 400 300, lock, hide, free, show");
    }

    #[test]
    fn the_wish_outlives_a_missing_focus() {
        let (window, mut lock) = (Fake::default(), PointerLock::default());
        lock.want(true);
        assert!(!lock.settle(&window));
        assert_eq!(window.calls(), OUT, "another window has the focus");
        window.focus.set(true);
        assert!(lock.settle(&window));
        window.focus.set(false);
        assert!(!lock.settle(&window));
        assert_eq!(window.calls(), "put 400 300, lock, hide, free, show");
        window.focus.set(true);
        assert!(lock.settle(&window));
        assert_eq!(window.calls(), "put 400 300, lock, hide", "the focus is back and the game still wants it");
    }

    #[test]
    fn a_press_is_waited_for_and_the_way_to_the_middle_is_no_look() {
        let (window, mut lock) = (Fake::default(), PointerLock::default());
        window.focus.set(true);
        window.pressed.set(true);
        lock.want(true);
        assert!(!lock.settle(&window) && lock.counts_motion());
        assert_eq!(window.calls(), OUT, "the title bar may be dragged");
        window.pressed.set(false);
        assert!(lock.settle(&window));
        assert!(!lock.counts_motion(), "it has the way to the middle in it");
        assert!(lock.counts_motion());
    }
}
