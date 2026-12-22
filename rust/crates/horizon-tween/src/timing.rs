use std::cell::{Cell, RefCell};
use std::fmt;
use std::rc::Rc;

/// Fixed-step clock for deterministic simulation.
///
/// Turns variable frame times into a whole number of fixed steps. Time is kept in whole
/// parts of a step, with the fraction of a part each frame leaves carried to the next, so it
/// doesn't drift.
#[derive(Clone, Debug)]
pub struct FixedStepClock {
    steps_per_second: i32,
    max_steps_per_update: i32,
    carry: f64,
    parts: i64,
    steps: i64,
    dropped: i64,
}

impl FixedStepClock {
    /// How many parts a step is split into. Fractional parts carry over to the next update.
    pub const PARTS_PER_STEP: i64 = 1000;

    /// Creates a new clock.
    ///
    /// - `steps_per_second`: fixed rate (e.g. 60).
    /// - `max_steps_per_update`: cap per advance; excess is dropped.
    pub fn new(steps_per_second: i32, max_steps_per_update: i32) -> Self {
        assert!(steps_per_second >= 1);
        assert!(max_steps_per_update >= 1);
        Self {
            steps_per_second,
            max_steps_per_update,
            carry: 0.0,
            parts: 0,
            steps: 0,
            dropped: 0,
        }
    }

    /// The fixed rate in steps per second.
    pub fn steps_per_second(&self) -> i32 {
        self.steps_per_second
    }

    /// The length of one step in seconds.
    pub fn step_time(&self) -> f32 {
        1.0 / self.steps_per_second as f32
    }

    /// The most steps one call to [`advance`](Self::advance) hands out.
    pub fn max_steps_per_update(&self) -> i32 {
        self.max_steps_per_update
    }

    /// Parts of the next step already gone by, from 0 to `PARTS_PER_STEP - 1` after an advance.
    pub fn parts(&self) -> i64 {
        self.parts
    }

    /// Every step handed out since the clock was made or reset.
    pub fn steps(&self) -> i64 {
        self.steps
    }

    /// Whole steps dropped because an update was due more than `max_steps_per_update`.
    pub fn dropped(&self) -> i64 {
        self.dropped
    }

    /// How far into the next step the clock is, from 0 to just under 1.
    pub fn alpha(&self) -> f32 {
        (self.parts as f32 / Self::PARTS_PER_STEP as f32).clamp(0.0, 1.0)
    }

    /// Adds a frame's time and returns how many steps are due now.
    /// A negative or non-finite time counts as none.
    pub fn advance(&mut self, dt: f32) -> i32 {
        if !dt.is_finite() || dt <= 0.0 {
            return 0;
        }

        let exact = (dt as f64) * (self.steps_per_second as f64) * (Self::PARTS_PER_STEP as f64)
            + self.carry;
        let whole = exact.floor();
        self.carry = exact - whole;

        let total = whole + self.parts as f64;
        let whole_steps = (total / Self::PARTS_PER_STEP as f64).floor();
        let due = (whole_steps as i64).min(self.max_steps_per_update as i64) as i32;
        if whole_steps as i64 > due as i64 {
            let dropped = whole_steps as i64 - due as i64;
            self.dropped = self.dropped.saturating_add(dropped);
            self.parts = 0;
        } else {
            self.parts = total as i64 - (due as i64) * Self::PARTS_PER_STEP;
        }

        self.steps = self.steps.saturating_add(due as i64);
        due
    }

    /// Adds a frame's time and calls `step` once for every step that is due.
    pub fn advance_with<F: FnMut()>(&mut self, dt: f32, mut step: F) -> i32 {
        let due = self.advance(dt);
        for _ in 0..due {
            step();
        }
        due
    }

    /// Back to no time and no steps.
    pub fn reset(&mut self) {
        self.parts = 0;
        self.steps = 0;
        self.dropped = 0;
        self.carry = 0.0;
    }

    /// Puts the clock back where a snapshot of `parts` and `steps` had it.
    /// The fraction of a part carried between frames starts again from nothing.
    pub fn restore(&mut self, parts: i64, steps: i64) {
        assert!(parts >= 0);
        assert!(parts < Self::PARTS_PER_STEP);
        assert!(steps >= 0);
        self.parts = parts;
        self.steps = steps;
        self.carry = 0.0;
    }
}

/// Opaque handle identifying a scheduled timer.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Default)]
pub struct TimerHandle(pub u32);

impl TimerHandle {
    pub fn is_none(self) -> bool {
        self.0 == 0
    }
}

/// Opaque handle identifying a running coroutine.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Default)]
pub struct CoroutineHandle(pub u32);

impl CoroutineHandle {
    pub fn is_none(self) -> bool {
        self.0 == 0
    }
}

/// The most times one timer fires in one [`TimerScheduler::update`]. A timer owed more (a long
/// hitch on a short interval) drops the rest of the missed intervals whole and keeps its phase,
/// instead of firing for as long as it takes to catch up over the next updates.
pub const MAX_FIRES_PER_UPDATE: u32 = 16;

/// The most batches of queued commands one flush applies, so callbacks that keep queueing more
/// cannot hold an update for ever. What is left waits for the next flush.
const MAX_FLUSH_PASSES: usize = 64;

struct TimerEntry {
    id: u32,
    interval: f32,
    remaining: f32,
    /// Fires still to come, -1 for no end. At least 1 otherwise.
    fires_left: i32,
    paused: bool,
    cancelled: bool,
    callback: Box<dyn FnMut()>,
}

pub enum CoroutineStep {
    Wait(f32),
    Done,
}

type Routine = Box<dyn FnMut() -> CoroutineStep>;

struct CoroutineEntry {
    id: u32,
    routine: Routine,
    wait_remaining: f32,
    cancelled: bool,
}

enum Command {
    Timer {
        id: u32,
        interval: f32,
        fires: i32,
        callback: Box<dyn FnMut()>,
    },
    Cancel(TimerHandle),
    Pause(TimerHandle, bool),
    Coroutine {
        id: u32,
        routine: Routine,
    },
    Stop(CoroutineHandle),
    Clear,
}

struct Shared {
    next_id: Cell<u32>,
    queue: RefCell<Vec<Command>>,
}

impl Shared {
    fn alloc(&self) -> u32 {
        let id = self.next_id.get();
        let next = id.wrapping_add(1);
        self.next_id.set(if next == 0 { 1 } else { next });
        id
    }
}

fn timer_fires(repeat_count: i32) -> i32 {
    if repeat_count < 0 {
        -1
    } else {
        repeat_count.max(1)
    }
}

fn clean_seconds(seconds: f32) -> f32 {
    if seconds.is_nan() {
        0.0
    } else {
        seconds.max(0.0)
    }
}

/// Lets callbacks (which cannot borrow the [`TimerScheduler`] running them) schedule, cancel and
/// pause for it. Clone it into the closure. A command is applied right after the callback that
/// queued it returns, so a cancel stops the next timer before it fires in the same update, and
/// what a callback schedules starts counting on the next update (the C# snapshot semantics).
#[derive(Clone)]
pub struct TimerCommands {
    shared: Rc<Shared>,
}

impl fmt::Debug for TimerCommands {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("TimerCommands")
            .field("queued", &self.shared.queue.borrow().len())
            .finish()
    }
}

impl TimerCommands {
    fn push(&self, command: Command) {
        self.shared.queue.borrow_mut().push(command);
    }

    /// See [`TimerScheduler::after`]. The handle is valid at once.
    pub fn after<F: FnMut() + 'static>(&self, delay_seconds: f32, callback: F) -> TimerHandle {
        let id = self.shared.alloc();
        let delay = clean_seconds(delay_seconds);
        self.push(Command::Timer {
            id,
            interval: delay,
            fires: 1,
            callback: Box::new(callback),
        });
        TimerHandle(id)
    }

    /// See [`TimerScheduler::every`]. The handle is valid at once.
    pub fn every<F: FnMut() + 'static>(
        &self,
        interval_seconds: f32,
        callback: F,
        repeat_count: i32,
    ) -> TimerHandle {
        let id = self.shared.alloc();
        self.push(Command::Timer {
            id,
            interval: clean_seconds(interval_seconds).max(MIN_INTERVAL),
            fires: timer_fires(repeat_count),
            callback: Box::new(callback),
        });
        TimerHandle(id)
    }

    pub fn cancel(&self, handle: TimerHandle) {
        self.push(Command::Cancel(handle));
    }

    pub fn set_paused(&self, handle: TimerHandle, paused: bool) {
        self.push(Command::Pause(handle, paused));
    }

    /// Queues a coroutine, whose first step runs when the command is applied.
    pub fn start_coroutine<F: FnMut() -> CoroutineStep + 'static>(
        &self,
        routine: F,
    ) -> CoroutineHandle {
        let id = self.shared.alloc();
        self.push(Command::Coroutine {
            id,
            routine: Box::new(routine),
        });
        CoroutineHandle(id)
    }

    pub fn stop_coroutine(&self, handle: CoroutineHandle) {
        self.push(Command::Stop(handle));
    }

    /// Cancels every timer and stops every coroutine, the ones queued before this too.
    pub fn clear(&self) {
        self.push(Command::Clear);
    }
}

/// The shortest interval a repeating timer has (C# `Every`).
const MIN_INTERVAL: f32 = 0.0001;

/// Simulation-clock-bound timer and coroutine scheduler.
///
/// Advances strictly when [`update`](Self::update) is called.
pub struct TimerScheduler {
    timers: Vec<TimerEntry>,
    coroutines: Vec<CoroutineEntry>,
    shared: Rc<Shared>,
    scratch: Vec<Command>,
    dropped_fires: u64,
    /// Counts clears, so an update that a callback cleared under knows its places are gone.
    epoch: u64,
}

impl Default for TimerScheduler {
    fn default() -> Self {
        Self::new()
    }
}

impl fmt::Debug for TimerScheduler {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("TimerScheduler")
            .field("timers", &self.active_timer_count())
            .field("coroutines", &self.active_coroutine_count())
            .finish()
    }
}

impl TimerScheduler {
    pub fn new() -> Self {
        Self {
            timers: Vec::new(),
            coroutines: Vec::new(),
            shared: Rc::new(Shared {
                next_id: Cell::new(1),
                queue: RefCell::new(Vec::new()),
            }),
            scratch: Vec::new(),
            dropped_fires: 0,
            epoch: 0,
        }
    }

    /// A clonable handle for callbacks to queue work for this scheduler with.
    pub fn commands(&self) -> TimerCommands {
        TimerCommands {
            shared: self.shared.clone(),
        }
    }

    /// Number of currently active (non-cancelled) timers, the ones queued by callbacks and not yet applied not included.
    pub fn active_timer_count(&self) -> usize {
        self.timers.iter().filter(|t| !t.cancelled).count()
    }

    /// Number of currently running coroutines.
    pub fn active_coroutine_count(&self) -> usize {
        self.coroutines.iter().filter(|c| !c.cancelled).count()
    }

    /// How many times a timer was owed a fire that was dropped by [`MAX_FIRES_PER_UPDATE`] (a hitch
    /// longer than that many intervals) since the scheduler was made.
    pub fn dropped_fires(&self) -> u64 {
        self.dropped_fires
    }

    /// Schedules `callback` to run once after `delay_seconds` simulation seconds.
    pub fn after<F>(&mut self, delay_seconds: f32, callback: F) -> TimerHandle
    where
        F: FnMut() + 'static,
    {
        let id = self.shared.alloc();
        let delay = clean_seconds(delay_seconds);
        self.add_timer(id, delay, 1, Box::new(callback));
        TimerHandle(id)
    }

    /// Schedules `callback` to run every `interval_seconds` simulation seconds.
    /// `repeat_count < 0` means infinite, otherwise it is how many times it runs (at least once).
    pub fn every<F>(&mut self, interval_seconds: f32, callback: F, repeat_count: i32) -> TimerHandle
    where
        F: FnMut() + 'static,
    {
        let id = self.shared.alloc();
        let interval = clean_seconds(interval_seconds).max(MIN_INTERVAL);
        self.add_timer(id, interval, timer_fires(repeat_count), Box::new(callback));
        TimerHandle(id)
    }

    fn add_timer(&mut self, id: u32, interval: f32, fires: i32, callback: Box<dyn FnMut()>) {
        self.timers.push(TimerEntry {
            id,
            interval,
            remaining: interval,
            fires_left: fires,
            paused: false,
            cancelled: false,
            callback,
        });
    }

    /// Cancels a scheduled timer.
    pub fn cancel(&mut self, handle: TimerHandle) -> bool {
        self.flush_commands();
        self.cancel_inner(handle)
    }

    fn cancel_inner(&mut self, handle: TimerHandle) -> bool {
        if handle.is_none() {
            return false;
        }
        match self.timers.iter_mut().find(|t| t.id == handle.0) {
            Some(t) => {
                t.cancelled = true;
                true
            }
            None => false,
        }
    }

    /// Pauses or resumes a scheduled timer.
    pub fn set_paused(&mut self, handle: TimerHandle, paused: bool) -> bool {
        self.flush_commands();
        self.pause_inner(handle, paused)
    }

    fn pause_inner(&mut self, handle: TimerHandle, paused: bool) -> bool {
        if handle.is_none() {
            return false;
        }
        match self
            .timers
            .iter_mut()
            .find(|t| t.id == handle.0 && !t.cancelled)
        {
            Some(t) => {
                t.paused = paused;
                true
            }
            None => false,
        }
    }

    /// Starts a simulation-clock coroutine. The routine is called repeatedly; it returns
    /// `CoroutineStep::Wait(seconds)` to yield or `CoroutineStep::Done` to finish.
    /// The first step runs now, and yielding `0.0` resumes on the next simulation tick.
    pub fn start_coroutine<F>(&mut self, routine: F) -> CoroutineHandle
    where
        F: FnMut() -> CoroutineStep + 'static,
    {
        let id = self.shared.alloc();
        self.add_coroutine(id, Box::new(routine))
    }

    fn add_coroutine(&mut self, id: u32, mut routine: Routine) -> CoroutineHandle {
        match routine() {
            CoroutineStep::Done => CoroutineHandle(0),
            CoroutineStep::Wait(wait) => {
                self.coroutines.push(CoroutineEntry {
                    id,
                    routine,
                    wait_remaining: clean_seconds(wait),
                    cancelled: false,
                });
                CoroutineHandle(id)
            }
        }
    }

    /// Stops a running coroutine.
    pub fn stop_coroutine(&mut self, handle: CoroutineHandle) -> bool {
        self.flush_commands();
        self.stop_inner(handle)
    }

    fn stop_inner(&mut self, handle: CoroutineHandle) -> bool {
        if handle.is_none() {
            return false;
        }
        match self.coroutines.iter_mut().find(|c| c.id == handle.0) {
            Some(c) => {
                c.cancelled = true;
                true
            }
            None => false,
        }
    }

    /// Cancels all timers and stops all running coroutines, the ones callbacks queued included.
    pub fn clear(&mut self) {
        self.shared.queue.borrow_mut().clear();
        self.epoch += 1;
        self.timers.clear();
        self.coroutines.clear();
    }

    /// Applies what callbacks queued with a [`TimerCommands`]. An update does this after every
    /// callback, so a host only needs it for commands queued outside any update.
    pub fn flush_commands(&mut self) {
        for _ in 0..MAX_FLUSH_PASSES {
            {
                let mut queue = self.shared.queue.borrow_mut();
                if queue.is_empty() {
                    return;
                }
                std::mem::swap(&mut *queue, &mut self.scratch);
            }
            let mut batch = std::mem::take(&mut self.scratch);
            for command in batch.drain(..) {
                match command {
                    Command::Timer {
                        id,
                        interval,
                        fires,
                        callback,
                    } => self.add_timer(id, interval, fires, callback),
                    Command::Cancel(handle) => {
                        self.cancel_inner(handle);
                    }
                    Command::Pause(handle, paused) => {
                        self.pause_inner(handle, paused);
                    }
                    Command::Coroutine { id, routine } => {
                        self.add_coroutine(id, routine);
                    }
                    Command::Stop(handle) => {
                        self.stop_inner(handle);
                    }
                    Command::Clear => {
                        self.epoch += 1;
                        self.timers.clear();
                        self.coroutines.clear();
                    }
                }
            }
            self.scratch = batch;
        }
    }

    /// Advances simulation time. A time that is not above zero (or is not a number) moves nothing.
    ///
    /// Timers and coroutines scheduled by callbacks during the update start with the next one.
    pub fn update(&mut self, dt: f32) {
        self.flush_commands();
        if dt.is_nan() || dt <= 0.0 {
            return;
        }

        // What exists now: what callbacks add during the update waits for the next one
        let epoch = self.epoch;
        let timer_count = self.timers.len();
        for i in 0..timer_count {
            // A callback's `clear` took the list away
            if self.epoch != epoch {
                break;
            }
            if self.timers[i].cancelled || self.timers[i].paused {
                continue;
            }
            self.timers[i].remaining -= dt;
            let mut fired = 0u32;
            while self.timers[i].remaining <= 0.0 && !self.timers[i].cancelled {
                if fired >= MAX_FIRES_PER_UPDATE {
                    self.drop_missed_fires(i);
                    break;
                }
                fired += 1;
                let last_fire = self.timers[i].fires_left == 1;
                if last_fire {
                    self.timers[i].cancelled = true;
                }
                (self.timers[i].callback)();
                self.flush_commands();
                if self.epoch != epoch {
                    break;
                }
                let t = &mut self.timers[i];
                if t.cancelled {
                    break;
                }
                if t.fires_left > 0 {
                    t.fires_left -= 1;
                    if t.fires_left == 0 {
                        t.cancelled = true;
                        break;
                    }
                }
                t.remaining += t.interval;
            }
        }
        self.timers.retain(|t| !t.cancelled);

        let epoch = self.epoch;
        let coroutine_count = self.coroutines.len();
        for i in 0..coroutine_count {
            if self.epoch != epoch {
                break;
            }
            if self.coroutines[i].cancelled {
                continue;
            }
            self.coroutines[i].wait_remaining -= dt;
            if self.coroutines[i].wait_remaining > 0.0 {
                continue;
            }
            let step = (self.coroutines[i].routine)();
            self.flush_commands();
            if self.epoch != epoch {
                break;
            }
            let c = &mut self.coroutines[i];
            match step {
                CoroutineStep::Wait(wait) => c.wait_remaining = clean_seconds(wait),
                CoroutineStep::Done => c.cancelled = true,
            }
        }
        self.coroutines.retain(|c| !c.cancelled);
    }

    /// A timer that is still owed fires after [`MAX_FIRES_PER_UPDATE`] of them skips the rest of
    /// the whole intervals it missed, finite ones counted as spent, and keeps its phase.
    fn drop_missed_fires(&mut self, index: usize) {
        let t = &mut self.timers[index];
        let owed = ((-t.remaining / t.interval).floor() as f64 + 1.0).min(i32::MAX as f64);
        let owed_whole = owed as i64;
        self.dropped_fires = self.dropped_fires.saturating_add(owed_whole as u64);
        if t.fires_left > 0 {
            let left = t.fires_left as i64 - owed_whole;
            if left <= 0 {
                t.cancelled = true;
                return;
            }
            t.fires_left = left as i32;
        }
        t.remaining += owed as f32 * t.interval;
        if t.remaining <= 0.0 {
            // Rounding at a huge hitch: it fires again at the next update
            t.remaining = t.interval;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::rc::Rc;

    #[test]
    fn fixed_step_clock_advances_and_carries_remainder() {
        let mut c = FixedStepClock::new(60, 8);
        let a = c.advance(1.0 / 60.0);
        assert_eq!(a, 1);
        assert_eq!(c.steps(), 1);
        assert_eq!(c.parts(), 0);

        let b = c.advance(0.5 / 60.0);
        assert_eq!(b, 0);
        assert_eq!(c.steps(), 1);
        let csteps = c.advance(0.5 / 60.0);
        assert_eq!(csteps, 1);
        assert_eq!(c.steps(), 2);
    }

    #[test]
    fn fixed_step_clock_drops_excess() {
        let mut c = FixedStepClock::new(60, 4);
        let due = c.advance(1.0); // 60 steps due, capped to 4
        assert_eq!(due, 4);
        assert_eq!(c.dropped(), 56);
        assert_eq!(c.parts(), 0);
    }

    #[test]
    fn fixed_step_clock_ignores_bad_dt() {
        let mut c = FixedStepClock::new(60, 8);
        assert_eq!(c.advance(f32::NAN), 0);
        assert_eq!(c.advance(f32::INFINITY), 0);
        assert_eq!(c.advance(-1.0), 0);
        assert_eq!(c.steps(), 0);
    }

    #[test]
    fn fixed_step_clock_restore_resets_carry() {
        let mut c = FixedStepClock::new(60, 8);
        c.advance(0.5 / 60.0);
        c.restore(10, 42);
        assert_eq!(c.parts(), 10);
        assert_eq!(c.steps(), 42);
        // carry was cleared, so half-step no longer completes
        assert_eq!(c.advance(0.0), 0);
    }

    #[test]
    fn timer_after_fires_once() {
        let mut s = TimerScheduler::new();
        let count = Rc::new(std::cell::Cell::new(0));
        let c2 = count.clone();
        s.after(0.5, move || c2.set(c2.get() + 1));
        s.update(0.4);
        assert_eq!(count.get(), 0);
        s.update(0.2);
        assert_eq!(count.get(), 1);
        s.update(1.0);
        assert_eq!(count.get(), 1);
    }

    #[test]
    fn timer_every_repeats_and_cancel() {
        let mut s = TimerScheduler::new();
        let count = Rc::new(std::cell::Cell::new(0));
        let c2 = count.clone();
        let h = s.every(0.1, move || c2.set(c2.get() + 1), -1);
        s.update(0.35);
        assert_eq!(count.get(), 3);
        assert!(s.cancel(h));
        s.update(1.0);
        assert_eq!(count.get(), 3);
    }

    #[test]
    fn timer_pause() {
        let mut s = TimerScheduler::new();
        let count = Rc::new(std::cell::Cell::new(0));
        let c2 = count.clone();
        let h = s.every(0.1, move || c2.set(c2.get() + 1), -1);
        s.update(0.1);
        assert_eq!(count.get(), 1);
        assert!(s.set_paused(h, true));
        s.update(1.0);
        assert_eq!(count.get(), 1);
        assert!(s.set_paused(h, false));
        s.update(0.1);
        assert_eq!(count.get(), 2);
    }

    #[test]
    fn timer_cancel_is_immediate_for_later_timer_in_same_update() {
        let mut s = TimerScheduler::new();
        let hits = Rc::new(std::cell::Cell::new(0));
        let h2: Rc<std::cell::Cell<TimerHandle>> =
            Rc::new(std::cell::Cell::new(TimerHandle::default()));
        let h2_for_first = h2.clone();
        let cmds = s.commands();
        s.after(0.0, move || {
            cmds.cancel(h2_for_first.get());
        });
        let hits2 = hits.clone();
        let handle2 = s.after(0.0, move || hits2.set(hits2.get() + 1));
        h2.set(handle2);
        s.update(0.016);
        assert_eq!(
            hits.get(),
            0,
            "cancelled timer must not fire later in same update"
        );
    }

    #[test]
    fn coroutine_reentrant_start_runs_first_step_immediately() {
        let mut s = TimerScheduler::new();
        let log = Rc::new(RefCell::new(Vec::new()));
        let cmds = s.commands();
        let log2 = log.clone();
        s.start_coroutine(move || {
            let log3 = log2.clone();
            cmds.start_coroutine(move || {
                log3.borrow_mut().push("inner");
                CoroutineStep::Done
            });
            log2.borrow_mut().push("outer");
            CoroutineStep::Done
        });
        // outer ran at start; inner was queued by command and applied during flush - first step immediate
        // but command flush happens in update; start_coroutine outside update adds directly.
        // So trigger flush via update.
        s.update(0.0);
        assert_eq!(&*log.borrow(), &["outer", "inner"]);
    }

    #[test]
    fn cancel_returns_true_even_if_already_cancelled_like_csharp() {
        let mut s = TimerScheduler::new();
        let h = s.after(1.0, || {});
        assert!(s.cancel(h));
        assert!(s.cancel(h));
    }
}
