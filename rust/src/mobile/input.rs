//! Keys a phone has that a desktop's key table does not. Touch, the soft keyboard and composition
//! need nothing here: `winit` reports fingers as `WindowEvent::Touch` (the engine keeps each
//! contact once, cancels them all when focus goes, and `InputState::touches` reads them) and the
//! soft keyboard follows `Window::set_ime_allowed`, which the engine's `set_ime` command calls.
//!
//! Back is the one gap. C# `HorizonActivity.OnBackRequested` presses and lets go of Escape, which
//! Horizon.UI's navigator and a game's pause menu take as going back. `winit` reports Android's
//! Back as the logical key `BrowserBack` with no physical key, which `keys.rs` drops.

use super::MobilePlatform;
use winit::event::KeyEvent;
use winit::keyboard::{Key, KeyCode, NamedKey, PhysicalKey};

/// Whether a key is Android's Back (also reported for a desktop keyboard's browser Back key,
/// which is why the remapping below is Android only).
#[must_use]
pub fn is_back(logical: &Key) -> bool {
    matches!(logical, Key::Named(NamedKey::BrowserBack))
}

/// Turns Android's Back into Escape, in place, press and release both, so the engine hears
/// Escape. `true` when it was changed. Does nothing on another platform. The game decides whether
/// Escape leaves (C# `BackQuits` is off by default, a main menu calls exit itself).
pub fn remap_back_to_escape(platform: MobilePlatform, event: &mut KeyEvent) -> bool {
    if platform != MobilePlatform::Android || !is_back(&event.logical_key) {
        return false;
    }
    event.physical_key = PhysicalKey::Code(KeyCode::Escape);
    event.logical_key = Key::Named(NamedKey::Escape);
    event.text = None;
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_browser_back_is_back() {
        assert!(is_back(&Key::Named(NamedKey::BrowserBack)));
        assert!(!is_back(&Key::Named(NamedKey::Escape)));
        assert!(!is_back(&Key::Named(NamedKey::BrowserForward)));
        assert!(!is_back(&Key::Character("b".into())));
    }
}
