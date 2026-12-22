//! The window slid down from the top of the screen and back up out of sight, the quake drop down a
//! terminal has. Mirrors C# `DesktopWindow.Quake`'s `Drop` / `IsDropped` / `StartSlide` /
//! `StepSlide`.
//!
//! [`DropDown`] is the slide's arithmetic and bookkeeping and touches no window: it is told where
//! the screen is and answers the [`DropAction`]s that carry the window along, which
//! [`super::DesktopServices`] performs through `winit` on the host window thread, a step every
//! time round the loop while [`DropDown::next_step`] says there is one due. Where a window cannot
//! say where it is (a Wayland compositor puts it where it puts it) there is no slide: the window is
//! shown in front, as big as it would be, and hidden again.

use super::display::ScreenRect;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;
use web_time::Instant;

/// The share of the screen's height the window takes by default.
pub const DEFAULT_DROP_SHARE: f32 = 0.45;
/// The seconds the slide takes by default.
pub const DEFAULT_DROP_SECONDS: f32 = 0.18;
/// The least the share can be, and the most (all the screen).
const SHARE_RANGE: (f32, f32) = (0.1, 1.0);
/// How often a slide is looked at while there is one (C# looks a thousand times a second).
const STEP_EVERY: Duration = Duration::from_millis(1);

/// What a drop down is asked to do.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DropRequest {
    /// Slide down and show, or up and hide.
    pub down: bool,
    /// How much of the screen's height the window takes, 0.1 to 1.
    pub share: f32,
    /// How long the slide takes, 0 for at once.
    pub seconds: f32,
}

impl DropRequest {
    #[must_use]
    pub const fn down() -> Self {
        Self {
            down: true,
            share: DEFAULT_DROP_SHARE,
            seconds: DEFAULT_DROP_SECONDS,
        }
    }

    #[must_use]
    pub const fn up() -> Self {
        Self {
            down: false,
            ..Self::down()
        }
    }
}

/// Where the window is, for [`DropDown::start`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DropGeometry {
    /// The room on the screen the window is on, physical pixels.
    pub area: ScreenRect,
    /// The least the window can be high, physical pixels.
    pub minimum_height: i32,
    /// Whether the window can say where it is and be put somewhere.
    pub placeable: bool,
    /// Whether the window is maximized, to be restored first.
    pub maximized: bool,
    /// The window's top edge now.
    pub y: i32,
}

/// A thing to do to the window, in order.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DropAction {
    /// Take the window out of maximized.
    Unmaximize,
    /// Give the window this outer size.
    Resize {
        width: i32,
        height: i32,
    },
    /// Put the window's top-left corner here.
    MoveTo {
        x: i32,
        y: i32,
    },
    /// Put the window's top edge here, the left kept.
    MoveY(i32),
    Show,
    Hide,
    /// Put the window in front and give it the keyboard.
    Foreground,
}

#[derive(Clone, Copy, Debug)]
struct Slide {
    started: Instant,
    seconds: f32,
    from: i32,
    to: i32,
    down: bool,
    /// The top edge the window was last put at.
    at: i32,
}

/// The state of a window's drop down.
#[derive(Clone, Copy, Debug, Default)]
pub struct DropDown {
    dropped: bool,
    slide: Option<Slide>,
}

impl DropDown {
    #[must_use]
    pub const fn new() -> Self {
        Self {
            dropped: false,
            slide: None,
        }
    }

    /// Whether the window is down from the top of the screen, as far as the last slide went.
    #[must_use]
    pub const fn is_dropped(&self) -> bool {
        self.dropped
    }

    #[must_use]
    pub const fn is_sliding(&self) -> bool {
        self.slide.is_some()
    }

    /// When the next step is due, `None` with no slide going.
    #[must_use]
    pub fn next_step(&self, now: Instant) -> Option<Instant> {
        self.slide.map(|_| now + STEP_EVERY)
    }

    /// Starts the slide down or up and takes its first step. An empty answer is a window that is
    /// already where it was asked to be.
    pub fn start(
        &mut self,
        request: DropRequest,
        geometry: DropGeometry,
        now: Instant,
    ) -> Vec<DropAction> {
        let down = request.down;
        if down == self.dropped && self.slide.is_none() {
            return Vec::new();
        }
        let mut actions = Vec::new();
        if geometry.maximized {
            actions.push(DropAction::Unmaximize);
        }
        let share = if request.share.is_finite() {
            request.share.clamp(SHARE_RANGE.0, SHARE_RANGE.1)
        } else {
            DEFAULT_DROP_SHARE
        };
        let area = geometry.area;
        let height = ((area.height as f32 * share) as i32).max(geometry.minimum_height);

        if !geometry.placeable {
            if down {
                actions.push(DropAction::Resize {
                    width: area.width,
                    height,
                });
                actions.push(DropAction::Show);
                actions.push(DropAction::Foreground);
            } else {
                actions.push(DropAction::Hide);
            }
            self.slide = None;
            self.dropped = down;
            return actions;
        }

        let hidden_y = area.y.saturating_sub(height);
        let from = if down {
            actions.push(DropAction::Resize {
                width: area.width,
                height,
            });
            actions.push(DropAction::MoveTo {
                x: area.x,
                y: hidden_y,
            });
            actions.push(DropAction::Show);
            actions.push(DropAction::Foreground);
            hidden_y
        } else {
            geometry.y
        };
        let seconds = if request.seconds.is_finite() {
            request.seconds.max(0.0)
        } else {
            DEFAULT_DROP_SECONDS
        };
        self.slide = Some(Slide {
            started: now,
            seconds,
            from,
            to: if down { area.y } else { hidden_y },
            down,
            at: from,
        });
        self.dropped = down;
        actions.extend(self.step(now));
        actions
    }

    /// A step of the slide, every time round the window's loop while one goes. Eased out, fast at
    /// first and slowing into place.
    pub fn step(&mut self, now: Instant) -> Vec<DropAction> {
        let Some(slide) = &mut self.slide else {
            return Vec::new();
        };
        let t = if slide.seconds <= 0.0 {
            1.0
        } else {
            (now.saturating_duration_since(slide.started).as_secs_f32() / slide.seconds)
                .clamp(0.0, 1.0)
        };
        let eased = 1.0 - (1.0 - t).powi(3);
        let y = (slide.from as f32 + (slide.to - slide.from) as f32 * eased).round() as i32;
        let mut actions = Vec::new();
        if slide.at != y {
            slide.at = y;
            actions.push(DropAction::MoveY(y));
        }
        if t >= 1.0 {
            let hide = !slide.down;
            self.slide = None;
            if hide {
                actions.push(DropAction::Hide);
            }
        }
        actions
    }
}

/// Whether the window is dropped, readable from any thread. Published into
/// [`crate::GameEngine::resources`] by [`super::DesktopServices::attach_to_engine`] so a scene can
/// decide, on a key, whether to drop the window down or take it back up.
#[derive(Clone, Debug, Default)]
pub struct DropState(Arc<AtomicBool>);

impl DropState {
    #[must_use]
    pub fn is_dropped(&self) -> bool {
        self.0.load(Ordering::Acquire)
    }

    pub(crate) fn set(&self, dropped: bool) {
        self.0.store(dropped, Ordering::Release);
    }
}
