//! How the caret of a code editor looks and moves: its style, the glide it takes to where it went and the quicker
//! stepping of an arrow key that has been held (C# `CodeEditor.CaretStyle`, `CodeEditor.CaretGlide` and
//! `UIKeyboard.FastAfter` / `UIKeyboard.FastRate`).

use std::cell::Cell;
use std::sync::atomic::{AtomicU32, Ordering};

use glam::Vec2;
use horizon_input::{Event, InputEvent, Key};

use super::CodeEditor;

/// How the caret of a code editor is drawn, VS Code's `editor.cursorStyle` (C# `UICaretStyle`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum CaretStyle {
    /// A thin line before the character.
    #[default]
    Line,
    /// A block over the character, the character still written in it.
    Block,
    /// A line under the character.
    Underline,
}

impl CaretStyle {
    /// The style a Hex `cursor_style` setting names: `block`, `underline`, anything else (`line` included) the line,
    /// the way Hex reads it.
    #[must_use]
    pub fn from_setting(said: &str) -> Self {
        match said.trim() {
            "block" => Self::Block,
            "underline" => Self::Underline,
            _ => Self::Line,
        }
    }

    /// The word of a Hex `cursor_style` setting for this style.
    #[must_use]
    pub const fn setting(self) -> &'static str {
        match self {
            Self::Line => "line",
            Self::Block => "block",
            Self::Underline => "underline",
        }
    }
}

/// How an arrow key that is held goes quicker after a while (C# `UIKeyboard.FastAfter` and `FastRate`, Hex's
/// `caret_fast_after` and `caret_fast_rate`). It is shared by every editor, the way the keyboard's is.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FastCaret {
    /// How long an arrow key is held, in seconds, before the caret it moves goes quicker. 0 for never.
    pub after: f32,
    /// How many times a second an arrow key held past `after` moves the caret, at least the usual rate.
    pub rate: f32,
}

impl FastCaret {
    /// What C# starts with: after a second, 80 steps a second.
    pub const DEFAULT: Self = Self {
        after: 1.0,
        rate: 80.0,
    };
}

impl Default for FastCaret {
    fn default() -> Self {
        Self::DEFAULT
    }
}

static FAST_AFTER: AtomicU32 = AtomicU32::new(1.0_f32.to_bits());
static FAST_RATE: AtomicU32 = AtomicU32::new(80.0_f32.to_bits());

/// How many steps one update of a held key takes at most, so a long stall isn't a burst (C# `MOST_REPEATS`).
const MOST_REPEATS: usize = 6;

/// What the editor remembers to draw and move the caret.
#[derive(Clone, Debug)]
pub(super) struct CaretLook {
    /// How long the caret takes to glide to where it went, in seconds (`80ms` default), 0 for it to jump.
    pub glide: f32,
    pub style: CaretStyle,
    /// Where the caret is drawn, from the top left of the code (so it scrolls with it).
    drawn: Cell<Vec2>,
    from: Cell<Vec2>,
    to: Cell<Vec2>,
    /// How far into the glide, in seconds.
    time: Cell<f32>,
    seen: Cell<bool>,
    /// How long the last tick was, for the glide.
    tick: Cell<f32>,
    /// Where the primary caret was drawn last, the middle of its left edge, and how tall its line was.
    point: Cell<Vec2>,
    line_height: Cell<f32>,
    /// The caret key that is held, when it went down and when it was last repeated.
    held: Option<(Key, f64, f64)>,
    /// Set while a repeat is stepped again, so the steps are not themselves multiplied.
    pub replaying: bool,
}

impl Default for CaretLook {
    fn default() -> Self {
        Self {
            glide: 0.08,
            style: CaretStyle::default(),
            drawn: Cell::new(Vec2::ZERO),
            from: Cell::new(Vec2::ZERO),
            to: Cell::new(Vec2::ZERO),
            time: Cell::new(0.0),
            seen: Cell::new(false),
            tick: Cell::new(0.0),
            point: Cell::new(Vec2::ZERO),
            line_height: Cell::new(0.0),
            held: None,
            replaying: false,
        }
    }
}

impl CaretLook {
    /// Where the caret is drawn this paint: it glides from where it was to `wanted` (from the top left of the code)
    /// in the glide's time, quickest at the start, and jumps a long way (a page, the end of the file).
    pub(super) fn glide_to(&self, wanted: Vec2, line_height: f32) -> Vec2 {
        if self.glide <= 0.0
            || !self.seen.get()
            || self.drawn.get().distance(wanted) > line_height * 12.0
        {
            self.drawn.set(wanted);
            self.from.set(wanted);
            self.to.set(wanted);
            self.time.set(self.glide);
        } else {
            if wanted != self.to.get() {
                self.from.set(self.drawn.get());
                self.to.set(wanted);
                self.time.set(self.tick.get().min(self.glide));
            }
            let t = 1.0 - (self.time.get() / self.glide).min(1.0);
            self.drawn
                .set(self.from.get().lerp(self.to.get(), 1.0 - t * t * t));
        }
        self.seen.set(true);
        self.drawn.get()
    }

    pub(super) fn note_drawn(&self, point: Vec2, line_height: f32) {
        self.point.set(point);
        self.line_height.set(line_height);
    }

    /// Whether the caret is still on its way, so the editor is painted again.
    pub(super) fn gliding(&self) -> bool {
        self.glide > 0.0 && self.seen.get() && self.time.get() < self.glide
    }

    /// Lets time pass. A glide goes on with it also while the caret isn't painted, because the keyboard went somewhere else or
    /// the caret was scrolled away. Otherwise it would never end and keep the window awake.
    pub(super) fn set_tick(&self, dt: f32) {
        self.tick.set(dt.max(0.0));
        self.time.set((self.time.get() + self.tick.get()).min(self.glide));
    }
}

/// Whether a key moves the caret about (arrows, with shift or a word at a time), the ones that speed up.
fn moves_caret(key: Key) -> bool {
    matches!(key, Key::Left | Key::Right | Key::Up | Key::Down)
}

impl CodeEditor {
    /// How the caret is drawn. A modal editor's block in normal mode and its underline in replace mode win over it.
    pub fn set_caret_style(&mut self, style: CaretStyle) {
        self.caret_look.style = style;
    }

    #[must_use]
    pub fn caret_style(&self) -> CaretStyle {
        self.caret_look.style
    }

    /// How long the caret takes to glide to where it went, in seconds, all the way there in that long and quickest at
    /// the start, 0 for it to jump there. It is 0.08 unless set. Only the caret that is drawn glides, typing goes where
    /// the caret is.
    pub fn set_caret_glide(&mut self, seconds: f32) {
        self.caret_look.glide = if seconds.is_finite() {
            seconds.max(0.0)
        } else {
            0.0
        };
    }

    #[must_use]
    pub fn caret_glide(&self) -> f32 {
        self.caret_look.glide
    }

    /// Where the primary caret was drawn last, the middle of its left edge, for something to happen there.
    #[must_use]
    pub fn caret_point(&self) -> Vec2 {
        self.caret_look.point.get()
    }

    /// How tall the line of the primary caret was drawn last, for something put under it.
    #[must_use]
    pub fn caret_line_height(&self) -> f32 {
        self.caret_look.line_height.get()
    }

    /// Sets how an arrow key held goes quicker, for every editor (Hex's `caret_fast_after`, 0 to 3 seconds, and
    /// `caret_fast_rate`, 30 to 200 a second). A value that is not a number is left as it was.
    pub fn set_fast_caret(fast: FastCaret) {
        if fast.after.is_finite() {
            FAST_AFTER.store(fast.after.max(0.0).to_bits(), Ordering::Relaxed);
        }
        if fast.rate.is_finite() {
            FAST_RATE.store(fast.rate.max(0.0).to_bits(), Ordering::Relaxed);
        }
    }

    #[must_use]
    pub fn fast_caret() -> FastCaret {
        FastCaret {
            after: f32::from_bits(FAST_AFTER.load(Ordering::Relaxed)),
            rate: f32::from_bits(FAST_RATE.load(Ordering::Relaxed)),
        }
    }

    /// How many more times than the key's own repeat a caret key held long enough is to be stepped. The system
    /// repeats a key at its own rate, so past `after` seconds each repeat takes the steps that rate has gone
    /// by since the last one, a few at most.
    pub(super) fn fast_caret_repeats(&mut self, event: &Event) -> usize {
        match &event.event {
            InputEvent::Key {
                key,
                down: true,
                repeat,
            } if moves_caret(*key) => {
                if !*repeat {
                    self.caret_look.held = Some((*key, event.time, event.time));
                    return 0;
                }
                let FastCaret { after, rate } = Self::fast_caret();
                let Some((held, since, last)) = self.caret_look.held.as_mut() else {
                    return 0;
                };
                if *held != *key {
                    return 0;
                }
                let elapsed = event.time - *last;
                *last = event.time;
                if after <= 0.0 || rate <= 0.0 || event.time - *since < f64::from(after) {
                    return 0;
                }
                let steps = (elapsed * f64::from(rate)).floor();
                if steps.is_finite() && steps >= 2.0 {
                    (steps as usize).min(MOST_REPEATS) - 1
                } else {
                    0
                }
            }
            InputEvent::Key {
                key, down: false, ..
            } => {
                if self.caret_look.held.is_some_and(|(held, ..)| held == *key) {
                    self.caret_look.held = None;
                }
                0
            }
            InputEvent::Key {
                key, down: true, ..
            } if !key.is_modifier() => {
                self.caret_look.held = None;
                0
            }
            InputEvent::Focus(false) => {
                self.caret_look.held = None;
                0
            }
            _ => 0,
        }
    }
}
