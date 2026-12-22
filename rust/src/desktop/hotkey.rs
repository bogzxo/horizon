//! Keys that are heard whatever window is in front ("Ctrl+`", "F12", "Ctrl+Alt+Space"), for a
//! terminal that drops down from the top of the screen on one. Mirrors C# `DesktopWindow`'s
//! `RegisterHotKey` / `UnregisterHotKey` / `TakeHotKey` and `ParseHotKey`.
//!
//! A system-wide key has no safe route in this workspace's dependencies (Windows `RegisterHotKey`
//! is Win32 and `WM_HOTKEY` is heard in the window procedure; macOS and X11 each have their own),
//! so a host registers a [`HotKeyBackend`] through [`PlatformHotKeys`], the way it registers an
//! attention or notification provider. Without one [`HotKeys::register`] answers
//! [`PlatformError::Unsupported`] and [`super::DesktopCapabilities::hot_keys`] says `false`; on
//! Linux and macOS the desktop's own keyboard settings hold such keys, bound to a command that
//! tells the running program, as C# does.
//!
//! The parsing, ids, press counting and wake are portable and live here; only registering with the
//! system belongs to the backend. A press heard on any thread is counted by the backend through the
//! [`HotKeyPresses`] it was given, which wakes the host loop, and a scene asks [`HotKeys::take`]
//! once for each press on its tick.

use super::error::PlatformError;
use crate::WakeHandle;
use std::collections::HashMap;
use std::fmt;
use std::num::NonZeroU32;
use std::str::FromStr;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex, PoisonError, RwLock};

/// What a registered key is asked after by (C# ids are positive integers, -1 is "none").
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct HotKeyId(NonZeroU32);

impl HotKeyId {
    /// The positive number the id is, for a backend that needs one (a Win32 hot key id).
    #[must_use]
    pub const fn get(self) -> u32 {
        self.0.get()
    }
}

impl fmt::Display for HotKeyId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(f)
    }
}

/// The modifier keys held with a [`HotKeyCode`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct HotKeyModifiers {
    pub ctrl: bool,
    pub alt: bool,
    pub shift: bool,
    /// The Windows key, the Super key, Command.
    pub meta: bool,
}

impl HotKeyModifiers {
    /// Whether none is held.
    #[must_use]
    pub const fn is_empty(self) -> bool {
        !(self.ctrl || self.alt || self.shift || self.meta)
    }
}

/// The key that is pressed with the modifiers.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum HotKeyCode {
    /// F1 to F24.
    Function(u8),
    Space,
    Tab,
    Enter,
    Escape,
    PageUp,
    PageDown,
    End,
    Home,
    Left,
    Up,
    Right,
    Down,
    Insert,
    Delete,
    Pause,
    /// A letter (lower case), a digit, or a character the keyboard layout has somewhere (the
    /// backtick, which sits under escape on one layout and elsewhere on another). The backend finds
    /// the key that types it, and fails the registration where there is none.
    Char(char),
}

impl HotKeyCode {
    fn from_name(name: &str) -> Option<Self> {
        let lower = name.to_lowercase();
        if let Some(number) = lower.strip_prefix('f')
            && !number.is_empty()
            && number.bytes().all(|b| b.is_ascii_digit())
        {
            return match number.parse::<u8>() {
                Ok(n @ 1..=24) => Some(Self::Function(n)),
                _ => None,
            };
        }
        let named = match lower.as_str() {
            "space" => Some(Self::Space),
            "tab" => Some(Self::Tab),
            "enter" | "return" => Some(Self::Enter),
            "esc" | "escape" => Some(Self::Escape),
            "pgup" | "pageup" => Some(Self::PageUp),
            "pgdn" | "pagedown" => Some(Self::PageDown),
            "end" => Some(Self::End),
            "home" => Some(Self::Home),
            "left" => Some(Self::Left),
            "up" => Some(Self::Up),
            "right" => Some(Self::Right),
            "down" => Some(Self::Down),
            "ins" | "insert" => Some(Self::Insert),
            "del" | "delete" => Some(Self::Delete),
            "pause" => Some(Self::Pause),
            _ => None,
        };
        if named.is_some() {
            return named;
        }
        let mut chars = name.chars();
        match (chars.next(), chars.next()) {
            (Some(c), None) if !c.is_control() && !c.is_whitespace() => {
                Some(Self::Char(c.to_lowercase().next().unwrap_or(c)))
            }
            _ => None,
        }
    }
}

impl fmt::Display for HotKeyCode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Function(n) => write!(f, "F{n}"),
            Self::Space => f.write_str("Space"),
            Self::Tab => f.write_str("Tab"),
            Self::Enter => f.write_str("Enter"),
            Self::Escape => f.write_str("Esc"),
            Self::PageUp => f.write_str("PgUp"),
            Self::PageDown => f.write_str("PgDn"),
            Self::End => f.write_str("End"),
            Self::Home => f.write_str("Home"),
            Self::Left => f.write_str("Left"),
            Self::Up => f.write_str("Up"),
            Self::Right => f.write_str("Right"),
            Self::Down => f.write_str("Down"),
            Self::Insert => f.write_str("Insert"),
            Self::Delete => f.write_str("Delete"),
            Self::Pause => f.write_str("Pause"),
            Self::Char(c) => write!(f, "{}", c.to_uppercase()),
        }
    }
}

/// Why a shortcut was not understood.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum HotKeyParseError {
    #[error("no key")]
    Empty,
    /// A part before the last that is not Ctrl, Alt, Shift or Win.
    #[error("{0:?} is not a modifier")]
    NotAModifier(String),
    #[error("{0:?} is not a key")]
    UnknownKey(String),
}

/// A key and the modifiers held with it, "Ctrl+Shift+F12".
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct HotKey {
    pub modifiers: HotKeyModifiers,
    pub key: HotKeyCode,
}

impl HotKey {
    #[must_use]
    pub const fn new(modifiers: HotKeyModifiers, key: HotKeyCode) -> Self {
        Self { modifiers, key }
    }

    /// "Ctrl+`", "F12", "Ctrl+Alt+Space", "Ctrl++" for the plus. Modifiers are Ctrl (or Control),
    /// Alt, Shift and Win (or Super), in any case and order; the key is last.
    pub fn parse(shortcut: &str) -> Result<Self, HotKeyParseError> {
        let mut parts: Vec<&str> = shortcut.split('+').map(str::trim).collect();
        // A plus as the key is written Ctrl++, which splits into an empty last part.
        if shortcut.ends_with("++") {
            parts.truncate(parts.len().saturating_sub(2));
            parts.push("+");
        }
        let mut modifiers = HotKeyModifiers::default();
        let mut key = None;
        let count = parts.len();
        for (index, part) in parts.into_iter().enumerate() {
            if index + 1 < count {
                match part.to_lowercase().as_str() {
                    "ctrl" | "control" => modifiers.ctrl = true,
                    "alt" => modifiers.alt = true,
                    "shift" => modifiers.shift = true,
                    "win" | "super" => modifiers.meta = true,
                    _ => return Err(HotKeyParseError::NotAModifier(part.to_owned())),
                }
            } else if part.is_empty() {
                return Err(HotKeyParseError::Empty);
            } else {
                key = Some(
                    HotKeyCode::from_name(part)
                        .ok_or_else(|| HotKeyParseError::UnknownKey(part.to_owned()))?,
                );
            }
        }
        key.map(|key| Self { modifiers, key })
            .ok_or(HotKeyParseError::Empty)
    }
}

impl FromStr for HotKey {
    type Err = HotKeyParseError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        Self::parse(s)
    }
}

impl fmt::Display for HotKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let m = self.modifiers;
        for (held, name) in [
            (m.ctrl, "Ctrl"),
            (m.alt, "Alt"),
            (m.shift, "Shift"),
            (m.meta, "Win"),
        ] {
            if held {
                write!(f, "{name}+")?;
            }
        }
        self.key.fmt(f)
    }
}

/// Where a backend counts the presses it hears. Cloneable, safe from any thread.
#[derive(Clone, Default)]
pub struct HotKeyPresses {
    counts: Arc<Mutex<HashMap<HotKeyId, u32>>>,
    wake: Option<WakeHandle>,
}

impl HotKeyPresses {
    /// A key was pressed (one call for each press), heard on any thread: counts it and wakes the
    /// host loop so a scene's tick sees it.
    pub fn press(&self, id: HotKeyId) {
        {
            let mut counts = self.counts.lock().unwrap_or_else(PoisonError::into_inner);
            let count = counts.entry(id).or_insert(0);
            *count = count.saturating_add(1);
        }
        if let Some(wake) = &self.wake {
            wake.nudge();
        }
    }

    /// Whether the key was pressed since it was last asked, once for each press.
    #[must_use]
    pub fn take(&self, id: HotKeyId) -> bool {
        let mut counts = self.counts.lock().unwrap_or_else(PoisonError::into_inner);
        match counts.get_mut(&id) {
            Some(count) if *count > 1 => {
                *count -= 1;
                true
            }
            Some(_) => {
                counts.remove(&id);
                true
            }
            None => false,
        }
    }

    fn forget(&self, id: HotKeyId) {
        self.counts
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(&id);
    }
}

impl fmt::Debug for HotKeyPresses {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("HotKeyPresses").finish_non_exhaustive()
    }
}

/// A platform's way to hear a key whatever window is in front. Calls come from any thread.
pub trait HotKeyBackend: Send + Sync {
    /// Registers the key under `id`. From then on every press is told with
    /// `presses.press(id)`. [`PlatformError::Backend`] says that something else holds the key (C#
    /// logs "something else has it"), [`PlatformError::Unsupported`] that no such key can be had
    /// here (a window with the system's own frame, a layout without the character).
    fn register(
        &self,
        id: HotKeyId,
        key: &HotKey,
        presses: &HotKeyPresses,
    ) -> Result<(), PlatformError>;

    /// Lets the key go. Safe to call for an id that is not held.
    fn unregister(&self, id: HotKeyId);
}

static BACKEND: RwLock<Option<Arc<dyn HotKeyBackend>>> = RwLock::new(None);

/// Where the platform's [`HotKeyBackend`] is found.
pub struct PlatformHotKeys;

impl PlatformHotKeys {
    /// Registers the backend (replacing any), returning the one it replaced. Keys held through the
    /// one before stay with it until they are let go.
    pub fn register(backend: Arc<dyn HotKeyBackend>) -> Option<Arc<dyn HotKeyBackend>> {
        BACKEND
            .write()
            .unwrap_or_else(PoisonError::into_inner)
            .replace(backend)
    }

    pub fn unregister() -> Option<Arc<dyn HotKeyBackend>> {
        BACKEND
            .write()
            .unwrap_or_else(PoisonError::into_inner)
            .take()
    }

    #[must_use]
    pub fn current() -> Option<Arc<dyn HotKeyBackend>> {
        BACKEND
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    /// Whether a backend is registered, so a key can be had for everywhere.
    #[must_use]
    pub fn is_supported() -> bool {
        Self::current().is_some()
    }
}

struct Held {
    key: HotKey,
    backend: Arc<dyn HotKeyBackend>,
}

/// The keys a program holds for everywhere. Cloneable, safe from any thread; published into
/// [`crate::GameEngine::resources`] by [`super::DesktopServices::attach_to_engine`].
#[derive(Clone, Default)]
pub struct HotKeys {
    presses: HotKeyPresses,
    last: Arc<AtomicU32>,
    held: Arc<Mutex<HashMap<HotKeyId, Held>>>,
}

impl HotKeys {
    #[must_use]
    pub fn new(wake: Option<WakeHandle>) -> Self {
        Self {
            presses: HotKeyPresses {
                counts: Arc::default(),
                wake,
            },
            ..Self::default()
        }
    }

    /// Whether a key can be had for everywhere here.
    #[must_use]
    pub fn is_supported(&self) -> bool {
        PlatformHotKeys::is_supported()
    }

    /// Registers a key that is heard whatever window is in front, "Ctrl+`", "F12". The id to ask
    /// [`Self::take`] with. An error says why not, a shortcut that makes no sense, no backend, or
    /// another program holding the key already.
    pub fn register(&self, shortcut: &str) -> Result<HotKeyId, PlatformError> {
        let key = HotKey::parse(shortcut)
            .map_err(|error| PlatformError::invalid("hot key", format!("{shortcut:?}: {error}")))?;
        self.register_key(key)
    }

    /// [`Self::register`] for a key that is already understood.
    pub fn register_key(&self, key: HotKey) -> Result<HotKeyId, PlatformError> {
        let backend = PlatformHotKeys::current().ok_or(PlatformError::Unsupported {
            feature: "hot key",
            reason: "no hot key backend is registered for this platform",
        })?;
        let id = loop {
            let next = self.last.fetch_add(1, Ordering::Relaxed).wrapping_add(1);
            // 0 is no id; the counter wrapping onto a key still held is a lifetime away
            if let Some(non_zero) = NonZeroU32::new(next).map(HotKeyId)
                && !self.lock().contains_key(&non_zero)
            {
                break non_zero;
            }
        };
        backend.register(id, &key, &self.presses)?;
        self.lock().insert(id, Held { key, backend });
        Ok(id)
    }

    /// A key registered with [`Self::register`] let go of. Presses not yet taken are forgotten.
    pub fn unregister(&self, id: HotKeyId) {
        let held = self.lock().remove(&id);
        self.presses.forget(id);
        if let Some(held) = held {
            held.backend.unregister(id);
        }
    }

    /// Lets every key go.
    pub fn unregister_all(&self) {
        let ids: Vec<HotKeyId> = self.lock().keys().copied().collect();
        for id in ids {
            self.unregister(id);
        }
    }

    /// Whether a registered key was pressed since it was last asked, once for each press.
    #[must_use]
    pub fn take(&self, id: HotKeyId) -> bool {
        self.presses.take(id)
    }

    /// The keys held and what they are, in id order.
    #[must_use]
    pub fn registered(&self) -> Vec<(HotKeyId, HotKey)> {
        let mut keys: Vec<_> = self.lock().iter().map(|(id, h)| (*id, h.key)).collect();
        keys.sort_by_key(|(id, _)| *id);
        keys
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, HashMap<HotKeyId, Held>> {
        self.held.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl fmt::Debug for HotKeys {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("HotKeys")
            .field("registered", &self.registered())
            .finish()
    }
}
