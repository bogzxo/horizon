//! Port of `Horizon.Testing/Checks/UISelfTest.cs`: a scripted pointer and keyboard for testing a UI with nobody at
//! the wheel.
//!
//! You queue up moves, clicks, drags, key presses and checks up front and [`Script`] plays them back one after
//! another as real input events in an [`InputState`], the one the scene then hands to the UI it is checking
//! (`UiCompositor::update`), so the widgets are driven through the same routing a window's input takes.
//!
//! It goes by updates and not by the clock. A UI reacts to the pointer in the update it is handed it, so a move is
//! two updates, a press is one, and a script of a hundred steps is over in a second or two. What does take time (a
//! tooltip making up its mind, a tween) is waited for by the clock with [`Script::settle`], or better, until it has
//! happened with [`Script::wait_for`]. `HORIZON_CHECK_PACE=<n>` slows the lot down for watching.
//!
//! The script is generic over the state `S` its closures look at, which the scene keeps next to the script (not
//! inside it), so a step reads and changes the scene's widgets without the script borrowing them.

use std::collections::VecDeque;

use glam::Vec2;
use horizon_core::Rect;
use horizon_input::{InputEvent, InputState, Key, MouseButton, Scroll};

use crate::report::{CheckTally, TestChecks};

const MOVE_UPDATES: f32 = 2.0;
const PRESS_UPDATES: f32 = 1.0;
const WAIT_UPDATES: f32 = 3.0;

type Target<S> = Box<dyn Fn(&S) -> Vec2>;
type Condition<S> = Box<dyn Fn(&S) -> bool>;

enum Step<S> {
    /// Glides the pointer to a target with the button up or down, for so many updates (or seconds).
    Glide {
        target: Target<S>,
        down: bool,
        duration: f32,
        seconds: bool,
    },
    /// Lets updates or time pass, or waits for something to be the case.
    Wait {
        duration: f32,
        seconds: bool,
        until: Option<Condition<S>>,
    },
    Check {
        name: String,
        check: Condition<S>,
    },
    Skip {
        name: String,
        why: String,
    },
    Run(Box<dyn FnOnce(&mut S)>),
    Key {
        key: Key,
        down: bool,
    },
    Text(String),
    Modifiers(horizon::input::Modifiers),
    Paste(String),
    Scroll(Vec2),
    /// Presses a key until something is the case (at most so many times). The condition is looked at before
    /// every press and after the last one, a frame after the UI was given the key.
    PressUntil {
        key: Key,
        until: Condition<S>,
        max: usize,
        pressed: usize,
        down: bool,
    },
}

/// A fake mouse and keyboard that plays a queue of steps (C# `UISelfTest`).
pub struct Script<S> {
    steps: VecDeque<Step<S>>,
    current: Option<Step<S>>,
    elapsed: f32,
    from: Vec2,
    position: Vec2,
    down: bool,
    sent_position: Vec2,
    sent_down: bool,
    input: InputState,
    checks: TestChecks,
    pace: f32,
    reported: bool,
}

impl<S> Script<S> {
    pub fn new(title: &str) -> Self {
        let pace = std::env::var("HORIZON_CHECK_PACE")
            .ok()
            .and_then(|v| v.trim().parse::<u32>().ok())
            .filter(|n| *n > 0)
            .unwrap_or(1) as f32;
        Self {
            steps: VecDeque::new(),
            current: None,
            elapsed: 0.0,
            from: Vec2::ZERO,
            position: Vec2::ZERO,
            down: false,
            sent_position: Vec2::ZERO,
            sent_down: false,
            input: InputState::default(),
            checks: TestChecks::new(title),
            pace,
            reported: false,
        }
    }

    /// Whether the script has run out, every check made.
    pub fn finished(&self) -> bool {
        self.reported
    }

    pub fn tally(&self) -> CheckTally {
        self.checks.tally(self.reported)
    }

    pub fn checks(&self) -> &TestChecks {
        &self.checks
    }

    /// The input this update's steps made, for the UI under test. Call [`end_frame`](Self::end_frame) once the UI
    /// has been given it.
    pub fn input(&self) -> &InputState {
        &self.input
    }

    pub fn end_frame(&mut self) {
        self.input.end_frame();
    }

    /// Moves to a target and stays there. `seconds` is how long it stays by the clock, for what only happens to a
    /// pointer that keeps still (a tooltip). 0 for only as long as it takes the UI to notice.
    pub fn hover(&mut self, target: impl Fn(&S) -> Vec2 + Clone + 'static, seconds: f32) {
        self.glide(target.clone(), false, MOVE_UPDATES, false);
        self.glide(target, false, MOVE_UPDATES, false);
        if seconds > 0.0 {
            self.settle(seconds);
        }
    }

    /// Moves to a target, presses and lets go.
    pub fn click(&mut self, target: impl Fn(&S) -> Vec2 + Clone + 'static) {
        self.glide(target.clone(), false, MOVE_UPDATES, false);
        self.glide(target.clone(), true, PRESS_UPDATES, false);
        self.glide(target, false, PRESS_UPDATES, false);
    }

    /// Presses at one place, moves to another with the button held and lets go there. `hold_at_start` is how long
    /// it holds still before it moves, by the clock, for what tells a press from a drag by that.
    pub fn drag(
        &mut self,
        start: impl Fn(&S) -> Vec2 + Clone + 'static,
        end: impl Fn(&S) -> Vec2 + Clone + 'static,
        hold_at_start: f32,
    ) {
        self.glide(start.clone(), false, MOVE_UPDATES, false);
        self.glide(start.clone(), true, PRESS_UPDATES, false);
        if hold_at_start > 0.0 {
            self.steps.push_back(Step::Glide {
                target: Box::new(start),
                down: true,
                duration: hold_at_start,
                seconds: true,
            });
        }
        self.glide(end.clone(), true, MOVE_UPDATES * 2.0, false);
        self.glide(end, false, PRESS_UPDATES, false);
    }

    pub fn cancel_drag(
        &mut self,
        start: impl Fn(&S) -> Vec2 + Clone + 'static,
        end: impl Fn(&S) -> Vec2 + Clone + 'static,
    ) {
        self.glide(start.clone(), false, MOVE_UPDATES, false);
        self.glide(start, true, PRESS_UPDATES, false);
        self.glide(end.clone(), true, MOVE_UPDATES * 2., false);
        self.press(Key::Escape);
        self.glide(end, false, PRESS_UPDATES, false);
    }
    /// Presses a key and lets go of it, a keystroke on the keyboard.
    pub fn press(&mut self, key: Key) {
        self.steps.push_back(Step::Key { key, down: true });
        self.wait_updates(PRESS_UPDATES);
        self.steps.push_back(Step::Key { key, down: false });
        self.wait_updates(PRESS_UPDATES);
    }

    pub fn type_text(&mut self, text: &str) {
        self.steps.push_back(Step::Text(text.into()));
        self.wait_updates(PRESS_UPDATES);
    }
    pub fn chord(&mut self, mods: horizon::input::Modifiers, key: Key) {
        self.steps.push_back(Step::Modifiers(mods));
        self.press(key);
        self.steps.push_back(Step::Modifiers(Default::default()));
    }
    /// Pastes text, as the window would hand over what is on the clipboard.
    pub fn paste(&mut self, text: &str) {
        self.steps.push_back(Step::Paste(text.to_owned()));
        self.wait_updates(PRESS_UPDATES);
    }

    /// Presses a key over and over until something is the case, at most `max` times: for walking round a ring of
    /// tab stops without knowing how many there are.
    pub fn press_until(&mut self, key: Key, until: impl Fn(&S) -> bool + 'static, max: usize) {
        self.steps.push_back(Step::PressUntil {
            key,
            until: Box::new(until),
            max,
            pressed: 0,
            down: false,
        });
    }

    /// Turns the wheel by notches, positive away from the user (up), at wherever the pointer is.
    pub fn scroll(&mut self, notches: f32) {
        self.steps.push_back(Step::Scroll(Vec2::new(0.0, notches)));
        self.wait_updates(PRESS_UPDATES);
    }

    /// Lets a few updates pass, for the UI to lay out again what was just changed.
    pub fn wait(&mut self) {
        self.wait_updates(WAIT_UPDATES);
    }

    /// Lets time pass by the clock, for what takes time whatever the pace, an entrance, a tween, a tooltip.
    pub fn settle(&mut self, seconds: f32) {
        self.steps.push_back(Step::Wait {
            duration: seconds,
            seconds: true,
            until: None,
        });
    }

    /// Queues a condition to test once everything queued before it has played out.
    pub fn check(&mut self, name: &str, check: impl Fn(&S) -> bool + 'static) {
        self.steps.push_back(Step::Check {
            name: name.to_owned(),
            check: Box::new(check),
        });
    }

    /// Queues a check that cannot be made here, with why. Neither passed nor failed and not counted.
    pub fn skip(&mut self, name: &str, why: &str) {
        self.steps.push_back(Step::Skip {
            name: name.to_owned(),
            why: why.to_owned(),
        });
    }

    /// Queues something to do once everything queued before it has played out.
    pub fn run(&mut self, action: impl FnOnce(&mut S) + 'static) {
        self.steps.push_back(Step::Run(Box::new(action)));
    }

    fn wait_updates(&mut self, updates: f32) {
        self.steps.push_back(Step::Wait {
            duration: updates * self.pace,
            seconds: false,
            until: None,
        });
    }

    /// Targets are functions rather than points because a component's bounds are not known until the UI has been
    /// laid out, which is well after the script is written.
    fn glide(
        &mut self,
        target: impl Fn(&S) -> Vec2 + 'static,
        down: bool,
        updates: f32,
        seconds: bool,
    ) {
        self.steps.push_back(Step::Glide {
            target: Box::new(target),
            down,
            duration: updates * self.pace,
            seconds,
        });
    }

    /// Plays the script on by an update, `dt` seconds long. Once per update, before the UI is updated.
    pub fn update(&mut self, state: &mut S, dt: f32) {
        if self.current.is_none() {
            match self.steps.pop_front() {
                Some(next) => {
                    self.current = Some(next);
                    self.elapsed = 0.0;
                    self.from = self.position;
                }
                None => {
                    self.report();
                    return;
                }
            }
        }
        let Some(step) = self.current.take() else {
            return;
        };

        match step {
            Step::Run(action) => action(state),
            Step::Check { name, check } => {
                let held = check(state);
                self.checks.check(&name, held);
            }
            Step::Skip { name, why } => self.checks.skip(&name, &why),
            Step::Key { key, down } => self.input.push(InputEvent::key(key, down)),
            Step::Text(text) => self.input.push(InputEvent::Text(text)),
            Step::Modifiers(mods) => self.input.push(InputEvent::Modifiers(mods)),
            Step::Paste(text) => self.input.push(InputEvent::Paste(text)),
            Step::PressUntil {
                key,
                until,
                max,
                mut pressed,
                down,
            } => {
                if down {
                    self.input.push(InputEvent::key(key, false));
                    pressed += 1;
                    self.current = Some(Step::PressUntil {
                        key,
                        until,
                        max,
                        pressed,
                        down: false,
                    });
                } else if !until(state) && pressed < max {
                    self.input.push(InputEvent::key(key, true));
                    self.current = Some(Step::PressUntil {
                        key,
                        until,
                        max,
                        pressed,
                        down: true,
                    });
                }
            }
            Step::Scroll(delta) => self.input.push(InputEvent::Scroll(Scroll::lines(delta))),
            Step::Wait {
                duration,
                seconds,
                until,
            } => {
                self.elapsed += if seconds { dt } else { 1.0 };
                let reached = until.as_ref().is_some_and(|until| until(state));
                if self.elapsed < duration && !reached {
                    self.current = Some(Step::Wait {
                        duration,
                        seconds,
                        until,
                    });
                }
            }
            Step::Glide {
                target,
                down,
                duration,
                seconds,
            } => {
                self.elapsed += if seconds { dt } else { 1.0 };
                let progress = if duration <= 0.0 {
                    1.0
                } else {
                    (self.elapsed / duration).min(1.0)
                };
                self.position = self.from.lerp(target(state), progress);
                self.down = down;
                self.send_pointer();
                if progress < 1.0 {
                    self.current = Some(Step::Glide {
                        target,
                        down,
                        duration,
                        seconds,
                    });
                }
            }
        }
    }

    /// Turns where the pointer is and whether its button is down into the events a window would have sent.
    fn send_pointer(&mut self) {
        if self.position != self.sent_position {
            self.sent_position = self.position;
            self.input.push(InputEvent::moved(self.position));
        }
        if self.down != self.sent_down {
            self.sent_down = self.down;
            self.input.push(InputEvent::mouse(
                MouseButton::Left,
                self.down,
                self.position,
            ));
        }
    }

    fn report(&mut self) {
        if !self.reported {
            self.reported = true;
            self.checks.report();
        }
    }
}

/// A point inside a rectangle, `x` and `y` as fractions of its width and height from the top left. The target of
/// most steps: `script.click(move |s| at(s.bounds_of(id), 0.5, 0.5))`.
pub fn at(rect: Rect, x: f32, y: f32) -> Vec2 {
    Vec2::new(rect.x + rect.width * x, rect.y + rect.height * y)
}

/// Whether two numbers are within `within` of each other (C# `Near`).
pub fn near(a: f32, b: f32, within: f32) -> bool {
    (a - b).abs() <= within
}
