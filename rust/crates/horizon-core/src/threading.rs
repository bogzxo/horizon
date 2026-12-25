use std::collections::{HashMap, VecDeque};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError, Weak};
use web_time::{Duration, Instant};

/// Locks a mutex, carrying on with the data if another thread panicked while holding it.
/// Every guarded structure here is left consistent between statements, so poison is not fatal.
fn locked<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// A failure to drive a [`SnapshotClock`] capture.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ClockError {
    /// The frequency was zero or negative.
    InvalidFrequency,
    /// `begin_capture` was called while a capture was open.
    CaptureInProgress,
    /// `end_capture` was called with no open capture.
    NoCapture,
}

impl std::fmt::Display for ClockError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::InvalidFrequency => "clock frequency must be positive",
            Self::CaptureInProgress => "a capture is already in progress",
            Self::NoCapture => "there is no capture to end",
        })
    }
}

impl std::error::Error for ClockError {}

/// What a loop is doing right now.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LoopState {
    /// Not started, or done for good.
    Stopped,
    /// Sleeping until its next turn is due.
    Sleeping,
    /// Held up by another thread.
    Blocked,
    /// Taking a turn.
    Working,
}

/// A tenth of a second of a loop, as recorded by [`LoopStatistics`].
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct LoopSlice {
    pub work_ms: f32,
    pub worst_work_ms: f32,
    pub gap_ms: f32,
    pub worst_gap_ms: f32,
    pub turns: i32,
}

#[derive(Clone, Copy, Debug, Default)]
pub struct LoopTotals {
    pub turns: i64,
    pub bytes: i64,
}

#[derive(Debug)]
struct LoopStatsInner {
    state: LoopState,
    work: [f32; LoopStatistics::HISTORY],
    cursor: usize,
    peak: f32,
    timeline: [LoopSlice; LoopStatistics::TIMELINE],
    timeline_cursor: usize,
    timeline_count: usize,
    slice_clock: f64,
    slice_span: f64,
    slice_work: f64,
    slice_worst_work: f32,
    slice_worst_gap: f32,
    slice_turns: i32,
    rate: f64,
    work_ms: f64,
    peak_work_ms: f64,
    wait_ms: f64,
    jitter_ms: f64,
    late_turns: i64,
    dropped_turns: i64,
    allocated_per_turn: f64,
    total_turns: i64,
    total_allocated_bytes: i64,
    /// Turns whose allocation was measured by somebody. Zero means nobody ever supplied a figure.
    allocation_turns: i64,
    period: f64,
}

impl LoopStatsInner {
    fn new(target_rate: f64) -> Self {
        Self {
            state: LoopState::Stopped,
            work: [0.0; LoopStatistics::HISTORY],
            cursor: 0,
            peak: 0.0,
            timeline: [LoopSlice::default(); LoopStatistics::TIMELINE],
            timeline_cursor: 0,
            timeline_count: 0,
            slice_clock: 0.0,
            slice_span: 0.0,
            slice_work: 0.0,
            slice_worst_work: 0.0,
            slice_worst_gap: 0.0,
            slice_turns: 0,
            rate: 0.0,
            work_ms: 0.0,
            peak_work_ms: 0.0,
            wait_ms: 0.0,
            jitter_ms: 0.0,
            late_turns: 0,
            dropped_turns: 0,
            allocated_per_turn: 0.0,
            total_turns: 0,
            total_allocated_bytes: 0,
            allocation_turns: 0,
            period: if target_rate > 0.0 {
                1.0 / target_rate
            } else {
                0.0
            },
        }
    }
}

/// Everything [`LoopStatistics`] knows about a loop, copied out under one lock so a reader on another thread
/// (an overlay, a log line) sees a consistent picture and the loop is held up once, not a dozen times.
#[derive(Clone, Debug)]
pub struct LoopSnapshot {
    pub name: String,
    pub state: LoopState,
    pub rate: f64,
    pub target_rate: f64,
    pub work_ms: f64,
    pub peak_work_ms: f64,
    pub jitter_ms: f64,
    pub load: f64,
    pub wait_ms: f64,
    pub late_turns: i64,
    pub dropped_turns: i64,
    /// Bytes allocated per second, `None` while nobody has supplied an allocation figure for this loop.
    pub allocated_per_second: Option<f64>,
    /// 99th percentile turn time over the history, in milliseconds.
    pub p99_ms: f64,
    /// Mean of the worst 1% of turns over the history, in milliseconds.
    pub worst_1pct_ms: f64,
    /// Turns in the history that took more than twice the budget.
    pub stutters: i32,
    /// The valid slices only, oldest first, so `timeline.len()` is the number of slices there are.
    pub timeline: Vec<LoopSlice>,
}

impl LoopSnapshot {
    /// Milliseconds one turn may take at the target rate, 0 when the loop has none.
    pub fn budget_ms(&self) -> f64 {
        if self.target_rate > 0.0 {
            1000.0 / self.target_rate
        } else {
            0.0
        }
    }
}

/// Rolling timing/allocation statistics for one loop.
#[derive(Debug)]
pub struct LoopStatistics {
    name: String,
    target_rate: f64,
    inner: Mutex<LoopStatsInner>,
}

impl LoopStatistics {
    pub const HISTORY: usize = 240;
    pub const TIMELINE: usize = 120;
    pub const SLICE: f64 = 0.1;
    const SMOOTHING: f64 = 0.05;

    pub fn new(name: impl Into<String>, target_rate: f64) -> Self {
        Self {
            name: name.into(),
            target_rate,
            inner: Mutex::new(LoopStatsInner::new(target_rate)),
        }
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    pub fn target_rate(&self) -> f64 {
        self.target_rate
    }

    pub fn state(&self) -> LoopState {
        locked(&self.inner).state
    }

    pub fn set_state(&self, state: LoopState) {
        locked(&self.inner).state = state;
    }

    pub fn rate(&self) -> f64 {
        locked(&self.inner).rate
    }

    pub fn work_ms(&self) -> f64 {
        locked(&self.inner).work_ms
    }

    pub fn peak_work_ms(&self) -> f64 {
        locked(&self.inner).peak_work_ms
    }

    pub fn wait_ms(&self) -> f64 {
        locked(&self.inner).wait_ms
    }

    pub fn jitter_ms(&self) -> f64 {
        locked(&self.inner).jitter_ms
    }

    pub fn load(&self) -> f64 {
        let inner = locked(&self.inner);
        if inner.rate > 0.0 {
            inner.work_ms * 0.001 * inner.rate
        } else {
            0.0
        }
    }

    pub fn late_turns(&self) -> i64 {
        locked(&self.inner).late_turns
    }

    pub fn dropped_turns(&self) -> i64 {
        locked(&self.inner).dropped_turns
    }

    pub fn allocated_per_turn(&self) -> f64 {
        locked(&self.inner).allocated_per_turn
    }

    pub fn allocated_per_second(&self) -> f64 {
        let inner = locked(&self.inner);
        inner.allocated_per_turn * inner.rate
    }

    /// Whether anybody has supplied an allocation figure to [`LoopStatistics::record`]. Until then the
    /// allocation numbers are zero because nothing was measured, not because nothing was allocated.
    pub fn allocation_tracked(&self) -> bool {
        locked(&self.inner).allocation_turns > 0
    }

    pub fn allocation_totals(&self) -> LoopTotals {
        let inner = locked(&self.inner);
        LoopTotals {
            turns: inner.total_turns,
            bytes: inner.total_allocated_bytes,
        }
    }

    pub fn note_dropped(&self, turns: i32) {
        let mut inner = locked(&self.inner);
        inner.dropped_turns += i64::from(turns.max(0));
    }

    pub fn record(
        &self,
        work_seconds: f64,
        wait_seconds: f64,
        since_last: f64,
        turns: i32,
        allocated_bytes: i64,
    ) {
        self.record_with(
            work_seconds,
            wait_seconds,
            since_last,
            turns,
            Some(allocated_bytes),
        );
    }

    /// [`LoopStatistics::record`] for a loop whose allocations nobody measures. The allocation figures stay
    /// unreported instead of reading as a measured zero.
    pub fn record_untracked(
        &self,
        work_seconds: f64,
        wait_seconds: f64,
        since_last: f64,
        turns: i32,
    ) {
        self.record_with(work_seconds, wait_seconds, since_last, turns, None);
    }

    /// Records one turn (or `turns` turns folded together). `allocated_bytes` is `None` when it was not measured.
    pub fn record_with(
        &self,
        work_seconds: f64,
        wait_seconds: f64,
        since_last: f64,
        turns: i32,
        allocated_bytes: Option<i64>,
    ) {
        // Clocks can misreport; a negative or non-finite span is no time at all.
        let clean = |seconds: f64| {
            if seconds.is_finite() {
                seconds.max(0.0)
            } else {
                0.0
            }
        };
        let (work_seconds, wait_seconds, since_last) =
            (clean(work_seconds), clean(wait_seconds), clean(since_last));
        let mut inner = locked(&self.inner);
        let turns = turns.max(1);
        inner.total_turns = inner.total_turns.saturating_add(i64::from(turns));
        if let Some(bytes) = allocated_bytes {
            inner.total_allocated_bytes = inner.total_allocated_bytes.saturating_add(bytes);
            inner.allocation_turns = inner.allocation_turns.saturating_add(i64::from(turns));
            inner.allocated_per_turn +=
                (bytes as f64 / turns as f64 - inner.allocated_per_turn) * Self::SMOOTHING;
        }

        let work_ms = work_seconds * 1000.0 / turns as f64;
        inner.period = if inner.period <= 0.0 {
            since_last
        } else {
            inner.period + (since_last - inner.period) * Self::SMOOTHING
        };
        inner.work_ms += (work_ms - inner.work_ms) * Self::SMOOTHING;
        inner.wait_ms += (wait_seconds * 1000.0 - inner.wait_ms) * Self::SMOOTHING;
        inner.jitter_ms +=
            ((since_last - inner.period).abs() * 1000.0 - inner.jitter_ms) * Self::SMOOTHING;
        inner.rate = if inner.period > 0.0 {
            turns as f64 / inner.period
        } else {
            0.0
        };
        if turns > 1 {
            inner.late_turns += i64::from(turns - 1);
        }

        let cursor = inner.cursor;
        let leaving = inner.work[cursor];
        let arriving = work_ms as f32;
        inner.work[cursor] = arriving;
        inner.cursor = (cursor + 1) % Self::HISTORY;
        if arriving >= inner.peak {
            inner.peak = arriving;
        } else if (leaving - inner.peak).abs() <= f32::EPSILON && leaving >= inner.peak {
            inner.peak = 0.0;
            for value in inner.work {
                if value > inner.peak {
                    inner.peak = value;
                }
            }
        }
        inner.peak_work_ms = inner.peak as f64;

        if since_last > 0.0 {
            inner.slice_clock += since_last;
            inner.slice_span += since_last;
            inner.slice_work += work_seconds * 1000.0;
            inner.slice_turns += turns;
            inner.slice_worst_work = inner.slice_worst_work.max(arriving);
            inner.slice_worst_gap = inner.slice_worst_gap.max((since_last * 1000.0) as f32);
            if inner.slice_clock >= Self::SLICE {
                close_slice(&mut inner);
            }
        }
    }

    pub fn instability(&self) -> (f64, f64, i32) {
        let inner = locked(&self.inner);
        Self::instability_of(&inner, self.target_rate)
    }

    fn instability_of(inner: &LoopStatsInner, target_rate: f64) -> (f64, f64, i32) {
        let mut values = [0.0_f32; Self::HISTORY];
        let mut count = 0usize;
        let budget = 1000.0 / if target_rate > 0.0 { target_rate } else { 60.0 };
        let mut stutters = 0i32;
        for value in inner.work {
            if value <= 0.0 {
                continue;
            }
            values[count] = value;
            count += 1;
            if f64::from(value) > budget * 2.0 {
                stutters += 1;
            }
        }
        if count == 0 {
            return (0.0, 0.0, 0);
        }
        values[..count].sort_by(|a, b| a.total_cmp(b));
        let percentile_99 = values[(count - 1).min((count as f64 * 0.99) as usize)] as f64;
        let worst = (count / 100).max(1);
        let mut sum = 0.0f64;
        for value in &values[count - worst..count] {
            sum += f64::from(*value);
        }
        (percentile_99, sum / worst as f64, stutters)
    }

    /// Copies everything out under a single lock. Unlike [`LoopStatistics::copy_timeline`] the timeline holds
    /// only the slices that were really recorded.
    pub fn snapshot(&self) -> LoopSnapshot {
        let inner = locked(&self.inner);
        let (p99_ms, worst_1pct_ms, stutters) = Self::instability_of(&inner, self.target_rate);
        let count = inner.timeline_count.min(Self::TIMELINE);
        let timeline = (0..count)
            .map(|i| {
                inner.timeline
                    [(inner.timeline_cursor + Self::TIMELINE - count + i) % Self::TIMELINE]
            })
            .collect();
        LoopSnapshot {
            name: self.name.clone(),
            state: inner.state,
            rate: inner.rate,
            target_rate: self.target_rate,
            work_ms: inner.work_ms,
            peak_work_ms: inner.peak_work_ms,
            jitter_ms: inner.jitter_ms,
            load: if inner.rate > 0.0 {
                inner.work_ms * 0.001 * inner.rate
            } else {
                0.0
            },
            wait_ms: inner.wait_ms,
            late_turns: inner.late_turns,
            dropped_turns: inner.dropped_turns,
            allocated_per_second: (inner.allocation_turns > 0)
                .then(|| inner.allocated_per_turn * inner.rate),
            p99_ms,
            worst_1pct_ms,
            stutters,
            timeline,
        }
    }

    pub fn copy_timeline(&self, into: &mut [LoopSlice]) -> usize {
        let inner = locked(&self.inner);
        let len = into.len().min(Self::TIMELINE);
        for i in 0..len {
            let idx = (inner.timeline_cursor + Self::TIMELINE - len + i) % Self::TIMELINE;
            into[i] = inner.timeline[idx];
        }
        inner.timeline_count.min(len)
    }

    pub fn copy_history(&self, into: &mut [f32]) {
        let inner = locked(&self.inner);
        let len = into.len().min(Self::HISTORY);
        for i in 0..len {
            into[i] = inner.work[(inner.cursor + i) % Self::HISTORY];
        }
    }
}

fn close_slice(inner: &mut LoopStatsInner) {
    let turns = inner.slice_turns.max(1);
    let slice = LoopSlice {
        work_ms: (inner.slice_work / f64::from(turns)) as f32,
        worst_work_ms: inner.slice_worst_work,
        gap_ms: (inner.slice_span * 1000.0 / f64::from(turns)) as f32,
        worst_gap_ms: inner.slice_worst_gap,
        turns,
    };
    let slices = ((inner.slice_clock / LoopStatistics::SLICE) as i32)
        .clamp(1, LoopStatistics::TIMELINE as i32) as usize;
    for i in 0..slices {
        let value = if i == 0 {
            slice
        } else {
            LoopSlice { turns: 0, ..slice }
        };
        inner.timeline[inner.timeline_cursor] = value;
        inner.timeline_cursor = (inner.timeline_cursor + 1) % LoopStatistics::TIMELINE;
    }
    inner.timeline_count = (inner.timeline_count + slices).min(LoopStatistics::TIMELINE);
    inner.slice_clock = if slices < LoopStatistics::TIMELINE {
        inner.slice_clock - slices as f64 * LoopStatistics::SLICE
    } else {
        0.0
    };
    inner.slice_span = 0.0;
    inner.slice_work = 0.0;
    inner.slice_worst_work = 0.0;
    inner.slice_worst_gap = 0.0;
    inner.slice_turns = 0;
}
/// Fixed-timestep accumulator. Each update adds elapsed time and yields zero or more fixed steps.
#[derive(Clone, Debug)]
pub struct FixedStepAccumulator {
    step_seconds: f64,
    accumulated: f64,
    max_steps: usize,
}

impl FixedStepAccumulator {
    pub fn new(step_seconds: f64) -> Self {
        Self {
            step_seconds: if step_seconds.is_finite() && step_seconds > 0. {
                step_seconds
            } else {
                1. / 60.
            },
            accumulated: 0.0,
            max_steps: usize::MAX,
        }
    }

    pub fn with_max_steps(mut self, max_steps: usize) -> Self {
        self.max_steps = max_steps.max(1);
        self
    }

    pub fn step_seconds(&self) -> f64 {
        self.step_seconds
    }

    pub fn accumulated(&self) -> f64 {
        self.accumulated
    }

    pub fn reset(&mut self) {
        self.accumulated = 0.0;
    }

    /// Adds dt and returns how many fixed steps should run now. Leftover time is preserved.
    pub fn advance(&mut self, dt_seconds: f64) -> usize {
        if !dt_seconds.is_finite() || dt_seconds <= 0.0 {
            return 0;
        }
        // Compute whole steps without an unbounded loop for large deltas or tiny intervals.
        let total = (self.accumulated + dt_seconds).min(f64::MAX);
        let mut whole = (total / self.step_seconds).floor() as usize;
        let remainder = total % self.step_seconds;
        let tolerance = (self.step_seconds * 1e-7).min(1e-9);
        if self.step_seconds - remainder <= tolerance {
            // Division may already have rounded up to the same integer.
            whole = ((total / self.step_seconds).round() as usize).max(whole);
            self.accumulated = 0.;
        } else {
            self.accumulated = remainder;
        }
        whole.min(self.max_steps)
    }

    /// Interpolation alpha for the remaining time after fixed steps.
    pub fn alpha(&self) -> f32 {
        if self.step_seconds <= 0.0 {
            return 1.0;
        }
        (self.accumulated / self.step_seconds).clamp(0.0, 1.0) as f32
    }

    /// As [`alpha`](Self::alpha), for a picture that shows the world so many seconds later than now, or earlier. It never goes
    /// beyond the last two steps, and the steps don't notice.
    pub fn alpha_at(&self, later: f64) -> f32 {
        if self.step_seconds <= 0.0 {
            return 1.0;
        }
        ((self.accumulated + later) / self.step_seconds).clamp(0.0, 1.0) as f32
    }
}

/// Runs an action once per whole fixed interval, preserving leftover time (no substeps).
#[derive(Clone, Debug)]
pub struct IntervalRunnerFixedStep {
    interval: f32,
    timer: f32,
}

impl IntervalRunnerFixedStep {
    pub fn new(interval: f32) -> Self {
        Self {
            interval,
            timer: 0.0,
        }
    }

    pub fn interval(&self) -> f32 {
        self.interval
    }

    pub fn timer(&self) -> f32 {
        self.timer
    }

    pub fn reset(&mut self) {
        self.timer = 0.0;
    }

    /// Updates the runner. Returns `true` once when a full interval has elapsed.
    pub fn update(&mut self, dt: f32) -> bool {
        if !self.interval.is_finite() || self.interval <= 0.0 || !dt.is_finite() || dt <= 0.0 {
            return false;
        }
        self.timer += dt;
        if self.timer >= self.interval {
            // Match C# fixed-step runner: fire once and reset.
            self.timer = 0.0;
            return true;
        }
        false
    }
}

/// Runs an action for every whole interval contained in dt (substepped).
#[derive(Clone, Debug)]
pub struct IntervalRunnerSubstep {
    interval: f32,
    timer: f32,
}

impl IntervalRunnerSubstep {
    pub fn new(interval: f32) -> Self {
        Self {
            interval,
            timer: 0.0,
        }
    }

    pub fn interval(&self) -> f32 {
        self.interval
    }

    pub fn timer(&self) -> f32 {
        self.timer
    }

    pub fn reset(&mut self) {
        self.timer = 0.0;
    }

    /// Updates the runner and invokes `action` once per elapsed interval.
    pub fn update(&mut self, dt: f32, mut action: impl FnMut()) {
        if !self.interval.is_finite() || self.interval <= 0.0 || !dt.is_finite() || dt <= 0.0 {
            return;
        }
        self.timer += dt;
        while self.timer > self.interval {
            self.timer -= self.interval;
            action();
        }
    }

    /// Collects the number of substeps that would run (useful for tests/callers that want counts).
    pub fn advance(&mut self, dt: f32) -> usize {
        let mut count = 0usize;
        self.update(dt, || count += 1);
        count
    }
}
/// How frames present simulation state.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum PresentationMode {
    /// Interpolate between the two snapshots bracketing the presentation time.
    #[default]
    Interpolated,
    /// Present the newest snapshot as-is.
    Latest,
}

/// The pair of published snapshots selected for a rendered frame.
#[derive(Clone, Copy, Debug)]
pub struct RenderFrame {
    pub clock: Option<u64>,
    pub previous_slot: i32,
    pub current_slot: i32,
    pub previous_sequence: i64,
    pub current_sequence: i64,
    pub alpha: f32,
    pub presentation_time: f64,
    pub sim_delta: f32,
    pub real_delta: f32,
    pub mode: PresentationMode,
}

impl Default for RenderFrame {
    fn default() -> Self {
        Self {
            clock: None,
            previous_slot: -1,
            current_slot: -1,
            previous_sequence: 0,
            current_sequence: 0,
            alpha: 1.0,
            presentation_time: 0.0,
            sim_delta: 0.0,
            real_delta: 0.0,
            mode: PresentationMode::Interpolated,
        }
    }
}

impl RenderFrame {
    pub fn has_snapshot(&self) -> bool {
        self.clock.is_some() && self.current_slot >= 0
    }

    pub fn is_decoupled(&self) -> bool {
        self.has_snapshot()
    }

    pub fn interpolating(&self) -> bool {
        self.has_snapshot() && self.previous_slot != self.current_slot && self.alpha < 1.0
    }
}

thread_local! {
    static ACTIVE_FRAME: std::cell::Cell<RenderFrame> = std::cell::Cell::new(RenderFrame::default());
}

pub fn active_render_frame() -> RenderFrame {
    ACTIVE_FRAME.with(|f| f.get())
}

pub fn begin_render_frame(frame: RenderFrame) {
    ACTIVE_FRAME.with(|f| f.set(frame));
}

pub fn end_render_frame() {
    ACTIVE_FRAME.with(|f| f.set(RenderFrame::default()));
}

/// RAII guard for the thread-local active render frame.
#[derive(Debug, Default)]
pub struct RenderFrameScope;

impl RenderFrameScope {
    pub fn begin(frame: RenderFrame) -> Self {
        begin_render_frame(frame);
        Self
    }
}

impl Drop for RenderFrameScope {
    fn drop(&mut self) {
        end_render_frame();
    }
}

#[derive(Clone, Copy, Debug)]
struct CaptureState {
    slot: i32,
    sequence: i64,
}

#[derive(Debug)]
struct ClockInner {
    sequences: [i64; SnapshotClock::SLOTS],
    stamps: [i64; SnapshotClock::SLOTS],
    times: [f64; SnapshotClock::SLOTS],
    latest: i32,
    capturing: i32,
    capture_sequence: i64,
    next_sequence: i64,
    pinned_previous: i32,
    pinned_current: i32,
    interval: f64,
    lag: f64,
    nominal: f64,
    recent: [f64; SnapshotClock::RECENT],
    recent_at: usize,
    recent_peak: f64,
    last_stamp: i64,
    last_frame: i64,
    last_presentation: f64,
    shown_at: f64,
}

impl ClockInner {
    fn new() -> Self {
        Self {
            sequences: [0; SnapshotClock::SLOTS],
            stamps: [0; SnapshotClock::SLOTS],
            times: [0.0; SnapshotClock::SLOTS],
            latest: -1,
            capturing: -1,
            capture_sequence: 0,
            next_sequence: 1,
            pinned_previous: -1,
            pinned_current: -1,
            interval: 0.0,
            lag: 0.0,
            nominal: 0.0,
            recent: [0.0; SnapshotClock::RECENT],
            recent_at: 0,
            recent_peak: 0.0,
            last_stamp: 0,
            last_frame: 0,
            last_presentation: f64::NAN,
            shown_at: f64::NAN,
        }
    }
}

/// Snapshot publication clock. Simulation publishes immutable snapshots; render acquires a pair.
#[derive(Debug)]
pub struct SnapshotClock {
    id: u64,
    frequency: f64,
    inner: Mutex<ClockInner>,
}

static NEXT_CLOCK_ID: AtomicU64 = AtomicU64::new(1);

impl SnapshotClock {
    pub const SLOTS: usize = 4;
    const MARGIN: f64 = 0.0005;
    const INTERVAL_SMOOTHING: f64 = 0.05;
    const LAG_FALL: f64 = 0.02;
    const MOST_LAG: f64 = 0.75;
    const PULL_BACK: f64 = 8.0;
    const PULL_FORWARD: f64 = 1.0;
    const MAX_PULL: f64 = 0.05;
    const SNAP_TICKS: f64 = 4.0;
    const RECENT: usize = 128;

    /// # Panics
    /// When `frequency` is not positive. Use [`SnapshotClock::try_new`] to handle that.
    pub fn new(frequency: i64) -> Self {
        Self::try_new(frequency).expect("frequency must be positive")
    }

    pub fn try_new(frequency: i64) -> Result<Self, ClockError> {
        if frequency <= 0 {
            return Err(ClockError::InvalidFrequency);
        }
        Ok(Self {
            id: NEXT_CLOCK_ID.fetch_add(1, Ordering::Relaxed),
            frequency: frequency as f64,
            inner: Mutex::new(ClockInner::new()),
        })
    }

    pub fn id(&self) -> u64 {
        self.id
    }

    pub fn frequency(&self) -> i64 {
        self.frequency as i64
    }

    fn capture_state(&self) -> Option<CaptureState> {
        let inner = locked(&self.inner);
        if inner.capturing < 0 {
            None
        } else {
            Some(CaptureState {
                slot: inner.capturing,
                sequence: inner.capture_sequence,
            })
        }
    }

    pub fn published(&self) -> i64 {
        let inner = locked(&self.inner);
        if inner.latest < 0 {
            0
        } else {
            inner.sequences[inner.latest as usize]
        }
    }

    pub fn tick_interval(&self) -> f64 {
        locked(&self.inner).interval
    }

    pub fn delay(&self) -> f64 {
        let inner = locked(&self.inner);
        delay_locked(&inner)
    }

    pub fn nominal_interval(&self) -> f64 {
        locked(&self.inner).nominal
    }

    pub fn set_nominal_interval(&self, value: f64) {
        let mut inner = locked(&self.inner);
        inner.nominal = value.max(0.0);
        if inner.nominal > 0.0 {
            inner.interval = inner.nominal;
        }
    }

    /// # Panics
    /// When a capture is already open. Use [`SnapshotClock::try_begin_capture`] to handle that.
    pub fn begin_capture(&self) {
        if let Err(error) = self.try_begin_capture() {
            panic!("{error}");
        }
    }

    pub fn try_begin_capture(&self) -> Result<(), ClockError> {
        let mut inner = locked(&self.inner);
        if inner.capturing >= 0 {
            return Err(ClockError::CaptureInProgress);
        }
        let slot = pick_free(&inner);
        inner.capturing = slot;
        inner.capture_sequence = inner.next_sequence;
        inner.next_sequence += 1;
        inner.sequences[slot as usize] = 0;
        if inner.latest == slot {
            inner.latest = newest_complete(&inner, slot);
        }
        Ok(())
    }

    /// # Panics
    /// When no capture is open. Use [`SnapshotClock::try_end_capture`] to handle that.
    pub fn end_capture(&self, stamp: i64, simulated_time: f64, published_at: i64) {
        if let Err(error) = self.try_end_capture(stamp, simulated_time, published_at) {
            panic!("{error}");
        }
    }

    pub fn try_end_capture(
        &self,
        stamp: i64,
        simulated_time: f64,
        published_at: i64,
    ) -> Result<(), ClockError> {
        let mut inner = locked(&self.inner);
        if inner.capturing < 0 {
            return Err(ClockError::NoCapture);
        }
        let slot = inner.capturing as usize;
        inner.sequences[slot] = inner.capture_sequence;
        inner.stamps[slot] = stamp;
        inner.times[slot] = simulated_time;
        inner.latest = inner.capturing;
        inner.capturing = -1;
        measure(&mut inner, self.frequency, stamp, published_at);
        Ok(())
    }

    pub fn acquire(&self, mode: PresentationMode, now: i64) -> RenderFrame {
        let mut inner = locked(&self.inner);
        // A clock that steps backwards counts as a frame of no time, not of negative time.
        let real_delta = if inner.last_frame == 0 {
            0.0
        } else {
            (now.saturating_sub(inner.last_frame).max(0) as f64 / self.frequency) as f32
        };
        inner.last_frame = now;

        if inner.latest < 0 {
            inner.pinned_previous = -1;
            inner.pinned_current = -1;
            return RenderFrame {
                clock: Some(self.id),
                previous_slot: -1,
                current_slot: -1,
                previous_sequence: 0,
                current_sequence: 0,
                alpha: 1.0,
                presentation_time: 0.0,
                sim_delta: 0.0,
                real_delta,
                mode,
            };
        }

        let mut current = inner.latest;
        let mut previous = current;
        let mut alpha = 1.0f32;

        if mode != PresentationMode::Interpolated {
            inner.shown_at = f64::NAN;
        } else {
            shown(
                &mut inner,
                self.frequency,
                now as f64 / self.frequency,
                real_delta,
            );
            let newest = inner.stamps[current as usize] as f64 / self.frequency;
            if inner.shown_at > newest {
                inner.shown_at = newest;
            }
            previous = before(&inner, current);
            let older = if previous == current {
                current
            } else {
                before(&inner, previous)
            };
            if older != current
                && inner.shown_at < inner.stamps[older as usize] as f64 / self.frequency
            {
                let min_time = inner.stamps[older as usize] as f64 / self.frequency;
                let delay = delay_locked(&inner);
                inner.shown_at = (now as f64 / self.frequency - delay).clamp(min_time, newest);
            }
            if older != previous
                && inner.shown_at < inner.stamps[previous as usize] as f64 / self.frequency
            {
                (previous, current) = (older, previous);
            }
            if previous != current
                && inner.stamps[current as usize] > inner.stamps[previous as usize]
            {
                let from = inner.stamps[previous as usize] as f64 / self.frequency;
                let to = inner.stamps[current as usize] as f64 / self.frequency;
                alpha = (((inner.shown_at - from) / (to - from)) as f32).clamp(0.0, 1.0);
            }
        }

        inner.pinned_previous = previous;
        inner.pinned_current = current;

        let presentation = inner.times[previous as usize]
            + (inner.times[current as usize] - inner.times[previous as usize]) * f64::from(alpha);
        let presentation =
            if inner.last_presentation.is_nan() || presentation >= inner.last_presentation {
                presentation
            } else {
                inner.last_presentation
            };
        let sim_delta = if inner.last_presentation.is_nan() {
            0.0
        } else {
            (presentation - inner.last_presentation) as f32
        };
        inner.last_presentation = presentation;

        RenderFrame {
            clock: Some(self.id),
            previous_slot: previous,
            current_slot: current,
            previous_sequence: inner.sequences[previous as usize],
            current_sequence: inner.sequences[current as usize],
            alpha,
            presentation_time: presentation,
            sim_delta,
            real_delta,
            mode,
        }
    }

    pub fn release(&self) {
        let mut inner = locked(&self.inner);
        inner.pinned_previous = -1;
        inner.pinned_current = -1;
    }

    pub fn sequence_of(&self, slot: usize) -> i64 {
        let inner = locked(&self.inner);
        inner.sequences.get(slot).copied().unwrap_or(0)
    }
}

fn delay_locked(inner: &ClockInner) -> f64 {
    inner.interval + inner.lag + SnapshotClock::MARGIN
}

fn pick_free(inner: &ClockInner) -> i32 {
    let mut best = -1i32;
    for i in 0..SnapshotClock::SLOTS as i32 {
        if i == inner.pinned_previous || i == inner.pinned_current || i == inner.latest {
            continue;
        }
        if best < 0 || inner.sequences[i as usize] < inner.sequences[best as usize] {
            best = i;
        }
    }
    if best >= 0 {
        return best;
    }
    for i in 0..SnapshotClock::SLOTS as i32 {
        if i != inner.pinned_previous && i != inner.pinned_current {
            return i;
        }
    }
    // Unreachable with four slots and two pins; reuse the oldest slot rather than abort a frame.
    inner
        .sequences
        .iter()
        .enumerate()
        .min_by_key(|(_, sequence)| **sequence)
        .map_or(0, |(slot, _)| slot as i32)
}

fn newest_complete(inner: &ClockInner, except: i32) -> i32 {
    let mut newest = -1i32;
    for i in 0..SnapshotClock::SLOTS as i32 {
        if i == except || inner.sequences[i as usize] == 0 {
            continue;
        }
        if newest < 0 || inner.sequences[i as usize] > inner.sequences[newest as usize] {
            newest = i;
        }
    }
    newest
}

fn before(inner: &ClockInner, slot: i32) -> i32 {
    let mut found = slot;
    let slot_seq = inner.sequences[slot as usize];
    for i in 0..SnapshotClock::SLOTS as i32 {
        let seq = inner.sequences[i as usize];
        if i == slot || seq == 0 || seq >= slot_seq {
            continue;
        }
        if found == slot || seq > inner.sequences[found as usize] {
            found = i;
        }
    }
    found
}

fn shown(inner: &mut ClockInner, _frequency: f64, now: f64, real_delta: f32) {
    let target = now - delay_locked(inner);
    let predicted = inner.shown_at + f64::from(real_delta);
    let off = target - predicted;
    let interval = inner.interval.max(1.0 / 240.0);
    if inner.shown_at.is_nan()
        || real_delta <= 0.0
        || off.abs() > SnapshotClock::SNAP_TICKS * interval
    {
        inner.shown_at = target;
        return;
    }
    let pull = off
        * (if off < 0.0 {
            SnapshotClock::PULL_BACK
        } else {
            SnapshotClock::PULL_FORWARD
        } * f64::from(real_delta))
        .min(1.0);
    let most = SnapshotClock::MAX_PULL * f64::from(real_delta);
    inner.shown_at = predicted + pull.clamp(-most, most);
}

fn measure(inner: &mut ClockInner, frequency: f64, stamp: i64, published_at: i64) {
    if inner.last_stamp != 0 && stamp > inner.last_stamp {
        let mut gap = stamp.saturating_sub(inner.last_stamp) as f64 / frequency;
        if inner.nominal > 0.0 {
            gap = gap.clamp(inner.nominal * 0.5, inner.nominal * 2.0);
        } else if inner.interval > 0.0 {
            gap = gap.min(inner.interval * 4.0);
        }
        inner.interval = if inner.interval == 0.0 {
            gap
        } else {
            inner.interval + (gap - inner.interval) * SnapshotClock::INTERVAL_SMOOTHING
        };
    }
    inner.last_stamp = stamp;

    let mut late = (published_at.saturating_sub(stamp) as f64 / frequency).max(0.0);
    if inner.interval > 0.0 {
        late = late.min(inner.interval * SnapshotClock::MOST_LAG);
    }
    let leaving = inner.recent[inner.recent_at];
    inner.recent[inner.recent_at] = late;
    inner.recent_at = (inner.recent_at + 1) % SnapshotClock::RECENT;
    if late >= inner.recent_peak {
        inner.recent_peak = late;
    } else if (leaving - inner.recent_peak).abs() <= f64::EPSILON && leaving >= inner.recent_peak {
        let mut worst = 0.0f64;
        for value in inner.recent {
            if value > worst {
                worst = value;
            }
        }
        inner.recent_peak = worst;
    }
    inner.lag = if inner.recent_peak > inner.lag {
        inner.recent_peak
    } else {
        inner.lag + (inner.recent_peak - inner.lag) * SnapshotClock::LAG_FALL
    };
}
/// A value that can be interpolated between two snapshots.
pub trait Blendable: Copy {
    fn blend(from: Self, to: Self, amount: f32) -> Self;
}

impl Blendable for f32 {
    fn blend(from: Self, to: Self, amount: f32) -> Self {
        from + (to - from) * amount
    }
}

impl Blendable for f64 {
    fn blend(from: Self, to: Self, amount: f32) -> Self {
        from + (to - from) * f64::from(amount)
    }
}

#[derive(Clone, Copy, Debug)]
struct SnapshotSlot<T: Copy> {
    value: T,
    written: i64,
    epoch: i32,
}

impl<T: Copy + Default> Default for SnapshotSlot<T> {
    fn default() -> Self {
        Self {
            value: T::default(),
            written: 0,
            epoch: 0,
        }
    }
}

#[derive(Debug)]
struct SnapshotInner<T: Copy> {
    slots: [SnapshotSlot<T>; SnapshotClock::SLOTS],
    epoch: i32,
}

impl<T: Copy + Default> Default for SnapshotInner<T> {
    fn default() -> Self {
        Self {
            slots: [SnapshotSlot::<T>::default(); SnapshotClock::SLOTS],
            epoch: 0,
        }
    }
}

/// Per-slot published snapshot for one value. Publish from simulation, read/lerp from render.
#[derive(Debug)]
pub struct Snapshot<T: Copy + Default> {
    inner: Mutex<SnapshotInner<T>>,
}

impl<T: Copy + Default> Default for Snapshot<T> {
    fn default() -> Self {
        Self::new()
    }
}

impl<T: Copy + Default> Snapshot<T> {
    pub fn new() -> Self {
        Self {
            inner: Mutex::new(SnapshotInner::default()),
        }
    }

    /// Marks the next publish as discontinuous from the previous one.
    pub fn break_continuity(&self) {
        let mut inner = locked(&self.inner);
        inner.epoch = inner.epoch.wrapping_add(1);
    }

    pub fn publish(&self, clock: &SnapshotClock, value: T) -> bool {
        let Some(capture) = clock.capture_state() else {
            return false;
        };
        let slot_idx = capture.slot as usize;
        if slot_idx >= SnapshotClock::SLOTS {
            return false;
        }
        let mut inner = locked(&self.inner);
        inner.slots[slot_idx] = SnapshotSlot {
            value,
            written: capture.sequence,
            epoch: inner.epoch,
        };
        true
    }

    pub fn try_get(&self, frame: RenderFrame) -> Option<T> {
        if !frame.has_snapshot() {
            return None;
        }
        let slot_idx = frame.current_slot as usize;
        if slot_idx >= SnapshotClock::SLOTS {
            return None;
        }
        let inner = locked(&self.inner);
        let slot = inner.slots[slot_idx];
        (slot.written == frame.current_sequence).then_some(slot.value)
    }

    pub fn try_get_pair(&self, frame: RenderFrame) -> Option<SnapshotPair<T>> {
        if !frame.has_snapshot() {
            return None;
        }
        let current_idx = frame.current_slot as usize;
        if current_idx >= SnapshotClock::SLOTS {
            return None;
        }
        let inner = locked(&self.inner);
        let curr = inner.slots[current_idx];
        if curr.written != frame.current_sequence {
            return None;
        }
        let previous_idx = frame.previous_slot as usize;
        if frame.previous_slot != frame.current_slot && previous_idx < SnapshotClock::SLOTS {
            let prev = inner.slots[previous_idx];
            if prev.written == frame.previous_sequence {
                return Some(SnapshotPair {
                    previous: prev.value,
                    current: curr.value,
                    continuous: prev.epoch == curr.epoch,
                });
            }
        }
        Some(SnapshotPair {
            previous: curr.value,
            current: curr.value,
            continuous: frame.previous_slot == frame.current_slot,
        })
    }
}

impl<T: Copy + Default + Blendable> Snapshot<T> {
    pub fn try_blend(&self, frame: RenderFrame) -> Option<T> {
        let pair = self.try_get_pair(frame)?;
        Some(pair.blend(frame.alpha))
    }
}

/// The two snapshots selected for a frame.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SnapshotPair<T: Copy> {
    pub previous: T,
    pub current: T,
    pub continuous: bool,
}

impl<T: Copy + Blendable> SnapshotPair<T> {
    pub fn blend(self, alpha: f32) -> T {
        if self.continuous {
            if alpha >= 1.0 {
                self.current
            } else if alpha <= 0.0 {
                self.previous
            } else {
                T::blend(self.previous, self.current, alpha)
            }
        } else if alpha >= 1.0 {
            self.current
        } else {
            // Discontinuity: hold previous until the frame reaches the new sample.
            // (C# uses previous when alpha < 1 unless there was no previous slot distinction.)
            self.previous
        }
    }
}

#[derive(Debug)]
struct BufferSlot<T> {
    value: T,
    written: i64,
    epoch: i32,
}

/// Per-slot mutable buffer published by simulation and read by render.
/// Access is closure-based to keep borrowing safe in Rust.
#[derive(Debug)]
pub struct SnapshotBuffer<T> {
    inner: Mutex<SnapshotBufferInner<T>>,
}

#[derive(Debug)]
struct SnapshotBufferInner<T> {
    slots: Vec<BufferSlot<T>>,
    epoch: i32,
}

impl<T> SnapshotBuffer<T> {
    pub fn new(mut create: impl FnMut() -> T) -> Self {
        let mut slots = Vec::with_capacity(SnapshotClock::SLOTS);
        for _ in 0..SnapshotClock::SLOTS {
            slots.push(BufferSlot {
                value: create(),
                written: 0,
                epoch: 0,
            });
        }
        Self {
            inner: Mutex::new(SnapshotBufferInner { slots, epoch: 0 }),
        }
    }

    pub fn break_continuity(&self) {
        let mut inner = locked(&self.inner);
        inner.epoch = inner.epoch.wrapping_add(1);
    }

    /// Mutably publishes the capture slot for this clock. Returns false when no capture is active.
    pub fn publish_with<R>(&self, clock: &SnapshotClock, f: impl FnOnce(&mut T) -> R) -> Option<R> {
        let capture = clock.capture_state()?;
        let mut inner = locked(&self.inner);
        let epoch = inner.epoch;
        let slot = inner.slots.get_mut(capture.slot as usize)?;
        slot.written = capture.sequence;
        slot.epoch = epoch;
        Some(f(&mut slot.value))
    }

    /// Reads the current snapshot for a frame.
    pub fn read_current<R>(&self, frame: RenderFrame, f: impl FnOnce(&T) -> R) -> Option<R> {
        if !frame.has_snapshot() {
            return None;
        }
        let inner = locked(&self.inner);
        let slot = inner.slots.get(frame.current_slot as usize)?;
        if slot.written != frame.current_sequence {
            return None;
        }
        Some(f(&slot.value))
    }

    /// Reads previous/current snapshots for a frame.
    pub fn read_pair<R>(&self, frame: RenderFrame, f: impl FnOnce(&T, &T, bool) -> R) -> Option<R> {
        if !frame.has_snapshot() {
            return None;
        }
        let inner = locked(&self.inner);
        let current = inner.slots.get(frame.current_slot as usize)?;
        if current.written != frame.current_sequence {
            return None;
        }
        let prev_idx = frame.previous_slot as usize;
        if frame.previous_slot != frame.current_slot && prev_idx < inner.slots.len() {
            let prev = &inner.slots[prev_idx];
            if prev.written == frame.previous_sequence {
                return Some(f(&prev.value, &current.value, prev.epoch == current.epoch));
            }
        }
        let continuous = frame.previous_slot == frame.current_slot;
        Some(f(&current.value, &current.value, continuous))
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WorkState {
    Waiting,
    Running,
    Succeeded,
    Failed,
    Cancelled,
}

#[derive(Debug)]
struct WorkItemInner {
    progress: Option<f32>,
    message: String,
    output: Vec<String>,
    state: WorkState,
    error: Option<String>,
    started: Option<Instant>,
    ended: Option<Instant>,
    version: u64,
}

/// A unit of background work with observable progress.
#[derive(Debug)]
pub struct WorkItem {
    key: String,
    title: String,
    cancellable: bool,
    cancel: AtomicBool,
    inner: Mutex<WorkItemInner>,
    done: (Mutex<bool>, Condvar),
}

impl WorkItem {
    fn new(key: String, title: String, cancellable: bool) -> Arc<Self> {
        Arc::new(Self {
            key,
            title,
            cancellable,
            cancel: AtomicBool::new(false),
            inner: Mutex::new(WorkItemInner {
                progress: None,
                message: String::new(),
                output: Vec::new(),
                state: WorkState::Waiting,
                error: None,
                started: None,
                ended: None,
                version: 0,
            }),
            done: (Mutex::new(false), Condvar::new()),
        })
    }

    pub fn key(&self) -> &str {
        &self.key
    }

    pub fn title(&self) -> &str {
        &self.title
    }

    pub fn cancellable(&self) -> bool {
        self.cancellable
    }

    pub fn state(&self) -> WorkState {
        locked(&self.inner).state
    }

    pub fn is_active(&self) -> bool {
        matches!(self.state(), WorkState::Waiting | WorkState::Running)
    }

    pub fn progress(&self) -> Option<f32> {
        locked(&self.inner).progress
    }

    pub fn message(&self) -> String {
        locked(&self.inner).message.clone()
    }

    pub fn error(&self) -> Option<String> {
        locked(&self.inner).error.clone()
    }

    pub fn started(&self) -> Option<Instant> {
        locked(&self.inner).started
    }

    pub fn ended(&self) -> Option<Instant> {
        locked(&self.inner).ended
    }

    pub fn version(&self) -> u64 {
        locked(&self.inner).version
    }

    pub fn output(&self) -> Vec<String> {
        locked(&self.inner).output.clone()
    }

    pub fn is_cancelled(&self) -> bool {
        self.cancel.load(Ordering::Relaxed)
    }

    pub fn cancel(&self) {
        if !self.cancellable || !self.is_active() {
            return;
        }
        self.cancel.store(true, Ordering::Relaxed);
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub fn wait(&self) {
        let (lock, cv) = &self.done;
        let mut done = locked(&lock);
        while !*done {
            done = cv.wait(done).unwrap_or_else(PoisonError::into_inner);
        }
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub fn wait_timeout(&self, timeout: Duration) -> bool {
        let (lock, cv) = &self.done;
        let mut done = locked(&lock);
        let deadline = Instant::now() + timeout;
        while !*done {
            let now = Instant::now();
            if now >= deadline {
                return false;
            }
            let remaining = deadline - now;
            let (next, _timeout) = cv
                .wait_timeout(done, remaining)
                .unwrap_or_else(PoisonError::into_inner);
            done = next;
        }
        true
    }

    fn report(&self, progress: Option<f32>, message: Option<&str>) {
        let mut inner = locked(&self.inner);
        if let Some(fraction) = progress {
            inner.progress = Some(fraction.clamp(0.0, 1.0));
        } else if message.is_none() {
            inner.progress = None;
        }
        if let Some(msg) = message {
            inner.message = msg.to_owned();
        }
        inner.version += 1;
    }

    fn write_line(&self, line: &str) {
        let mut inner = locked(&self.inner);
        inner.output.push(line.to_owned());
        const MOST_OUTPUT: usize = 2000;
        if inner.output.len() > MOST_OUTPUT {
            let drain = inner.output.len() - MOST_OUTPUT;
            inner.output.drain(0..drain);
        }
        inner.version += 1;
    }

    fn begin(&self) {
        let mut inner = locked(&self.inner);
        inner.started = Some(Instant::now());
        inner.state = WorkState::Running;
        inner.version += 1;
    }

    fn finish(&self, state: WorkState, error: Option<String>) {
        {
            let mut inner = locked(&self.inner);
            inner.error = error;
            inner.ended = Some(Instant::now());
            if state == WorkState::Succeeded {
                inner.progress = Some(1.0);
            }
            inner.state = state;
            inner.version += 1;
        }
        let (lock, cv) = &self.done;
        let mut done = locked(&lock);
        *done = true;
        cv.notify_all();
    }
}

#[derive(Clone, Debug)]
pub struct WorkContext {
    item: Arc<WorkItem>,
}

impl WorkContext {
    pub fn is_cancelled(&self) -> bool {
        self.item.is_cancelled()
    }

    pub fn throw_if_cancelled(&self) -> Result<(), Cancelled> {
        if self.is_cancelled() {
            Err(Cancelled)
        } else {
            Ok(())
        }
    }

    pub fn report(&self, progress: f32, message: Option<&str>) {
        self.item.report(Some(progress), message);
    }

    pub fn say(&self, message: &str) {
        self.item.report(None, Some(message));
    }

    pub fn write(&self, line: &str, show: bool) {
        self.item.write_line(line);
        if show && !line.trim().is_empty() {
            let progress = self.item.progress();
            self.item.report(progress, Some(line.trim()));
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Cancelled;

impl std::fmt::Display for Cancelled {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("work cancelled")
    }
}

impl std::error::Error for Cancelled {}

type WorkFn = Box<dyn FnOnce(WorkContext) -> Result<(), WorkError> + Send + 'static>;
type DoneFn = Box<dyn FnOnce(Arc<WorkItem>) + Send + 'static>;

#[derive(Debug)]
pub enum WorkError {
    Cancelled,
    Message(String),
}

impl From<Cancelled> for WorkError {
    fn from(_: Cancelled) -> Self {
        Self::Cancelled
    }
}

impl From<String> for WorkError {
    fn from(value: String) -> Self {
        Self::Message(value)
    }
}

impl From<&str> for WorkError {
    fn from(value: &str) -> Self {
        Self::Message(value.to_owned())
    }
}

struct ScheduledWork {
    item: Arc<WorkItem>,
    work: WorkFn,
}

/// Lifecycle notifications delivered on the pumping thread. The item is live,
/// so even at Added it may already have completed.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum WorkEvent {
    Added,
    Ended,
}

pub type WorkListener = Arc<dyn Fn(WorkEvent, Arc<WorkItem>) + Send + Sync>;

/// What waits for the host's next [`WorkScheduler::pump`].
enum PumpTask {
    /// A completion callback, which belongs on the host's thread.
    Callback(Box<dyn FnOnce() + Send + 'static>),
    /// Work that has no thread to run on (the browser, or a native machine out of threads) and runs from the pump.
    Work(ScheduledWork),
}

#[derive(Default)]
struct SchedulerInner {
    by_key: HashMap<String, Arc<WorkItem>>,
    callbacks: HashMap<String, Vec<DoneFn>>,
    listener: Option<WorkListener>,
    waiting: VecDeque<ScheduledWork>,
    items: Vec<Arc<WorkItem>>,
    running: usize,
    completed: u64,
    failed: u64,
    cancelled: u64,
}

/// Called from whichever thread queued something for the pump, so the host can wake its event loop (the window's
/// `Wake`, a `requestAnimationFrame`) and pump on its own thread. It runs outside every lock of the scheduler but
/// must stay quick and must not call back into the scheduler.
pub type PumpWaker = Arc<dyn Fn() + Send + Sync + 'static>;

/// What one [`WorkPump::pump_budgeted`] call did.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct PumpReport {
    /// Completion callbacks that ran.
    pub callbacks_run: usize,
    /// Pieces of work that ran to the end on the pumping thread (always zero where threads exist, bar a failed spawn).
    pub work_run: usize,
    /// Callbacks or work items that panicked. They are logged and dropped, the rest of the queue still runs.
    pub panicked: usize,
    /// Tasks still queued when the pump stopped, because the budget ran out or something was queued meanwhile.
    pub remaining: usize,
    /// How long the pump took.
    pub elapsed: Duration,
}

impl PumpReport {
    /// Whether the host should pump again soon, without waiting for the waker.
    pub fn more_pending(&self) -> bool {
        self.remaining > 0
    }

    /// Whether the pump found nothing to do.
    pub fn is_idle(&self) -> bool {
        self.callbacks_run == 0 && self.work_run == 0 && self.panicked == 0
    }
}

/// What a [`WorkScheduler`] is doing, from one lock.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct WorkSchedulerStats {
    pub most_at_once: usize,
    /// Work that has been started and has not ended, whether it waits or runs.
    pub active: usize,
    /// Work handed to a thread, or to the pump, and not ended.
    pub running: usize,
    /// Work held back by `most_at_once`.
    pub waiting: usize,
    /// Callbacks and work queued for the next pump.
    pub awaiting_pump: usize,
    pub completed: u64,
    pub failed: u64,
    pub cancelled: u64,
}

/// The interface a host wires to drive a scheduler, native or browser, without caring which one it has.
///
/// - Call [`WorkPump::pump_budgeted`] once a frame on the thread that owns the UI and game state. It runs the
///   completion callbacks and, where there are no threads, work in slices of `budget`.
/// - Pass [`WorkPump::set_waker`] a closure that wakes the event loop, so callbacks are not left waiting for input.
/// - If a report says [`PumpReport::more_pending`], schedule another frame instead of going idle.
pub trait WorkPump: Send + Sync {
    /// Runs completion callbacks and queued work for about `budget`. At least one queued work item runs per call
    /// so a small budget cannot starve the queue, callbacks always run (they are meant to be short).
    fn pump_budgeted(&self, budget: Duration) -> PumpReport;
    /// Whether something is queued for the next pump.
    fn has_pending(&self) -> bool;
    /// Sets or clears the closure called when something is queued for the pump.
    fn set_waker(&self, waker: Option<PumpWaker>);
}

/// Workers to run at once when the caller does not say. The browser has one thread and work
/// there is run cooperatively from [`WorkScheduler::pump`], so it gets one.
fn default_parallelism() -> usize {
    #[cfg(target_arch = "wasm32")]
    {
        1
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        std::thread::available_parallelism()
            .map(|n| n.get().clamp(2, 8))
            .unwrap_or(2)
    }
}

pub struct WorkScheduler {
    most_at_once: AtomicUsize,
    me: Weak<WorkScheduler>,
    inner: Mutex<SchedulerInner>,
    for_ui: Mutex<VecDeque<PumpTask>>,
    waker: Mutex<Option<PumpWaker>>,
    /// See [`set_thread_start`](Self::set_thread_start).
    #[cfg(not(target_arch = "wasm32"))]
    thread_start: Mutex<Option<fn()>>,
}

impl std::fmt::Debug for WorkScheduler {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("WorkScheduler")
            .field("most_at_once", &self.most_at_once())
            .finish_non_exhaustive()
    }
}

impl WorkScheduler {
    const KEPT_ENDED: usize = 30;
    /// Most rounds of "run what was queued, then whatever that queued" one budgeted pump goes through.
    const MOST_ROUNDS: usize = 64;

    pub fn new(most_at_once: usize) -> Arc<Self> {
        let most = if most_at_once > 0 {
            most_at_once
        } else {
            default_parallelism()
        };
        Arc::new_cyclic(|me| Self {
            most_at_once: AtomicUsize::new(most),
            me: me.clone(),
            inner: Mutex::new(SchedulerInner::default()),
            for_ui: Mutex::new(VecDeque::new()),
            waker: Mutex::new(None),
            #[cfg(not(target_arch = "wasm32"))]
            thread_start: Mutex::new(None),
        })
    }

    /// Every thread that begins from now on calls this first, for example to change its priority. The first who says it
    /// is the one who counts.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn set_thread_start(&self, start: fn()) {
        locked(&self.thread_start).get_or_insert(start);
    }

    /// For work of this scheduler that has to wait for other work of it: does the waiting while something else runs in its
    /// place. For a moment afterwards there can be one more at work than allowed.
    pub fn step_aside<T>(self: &Arc<Self>, wait: impl FnOnce() -> T) -> T {
        /// Comes back also when the waiting panics.
        struct Back<'a>(&'a WorkScheduler);
        impl Drop for Back<'_> {
            fn drop(&mut self) {
                locked(&self.0.inner).running += 1;
            }
        }
        let next = {
            let mut inner = locked(&self.inner);
            inner.running -= 1;
            self.next(&mut inner)
        };
        let _back = Back(self);
        if let Some(next) = next {
            self.launch(next);
        }
        wait()
    }

    /// Observe future additions and completions. Already queued events retain their listener.
    pub fn set_listener(&self, listener: Option<WorkListener>) {
        locked(&self.inner).listener = listener;
    }

    pub fn most_at_once(&self) -> usize {
        self.most_at_once.load(Ordering::Relaxed)
    }

    /// Lets more or less run at once from now on, one at least. What runs already runs to its end.
    pub fn set_most_at_once(self: &Arc<Self>, most: usize) {
        self.most_at_once.store(most.max(1), Ordering::Relaxed);
        loop {
            let next = self.next(&mut locked(&self.inner));
            let Some(next) = next else { return };
            self.launch(next);
        }
    }

    pub fn active_count(&self) -> usize {
        locked(&self.inner).by_key.len()
    }

    /// What the scheduler is doing right now, for a diagnostics overlay.
    pub fn stats(&self) -> WorkSchedulerStats {
        let awaiting_pump = locked(&self.for_ui).len();
        let inner = locked(&self.inner);
        WorkSchedulerStats {
            most_at_once: self.most_at_once(),
            active: inner.by_key.len(),
            running: inner.running,
            waiting: inner.waiting.len(),
            awaiting_pump,
            completed: inner.completed,
            failed: inner.failed,
            cancelled: inner.cancelled,
        }
    }

    pub fn find(&self, key: &str) -> Option<Arc<WorkItem>> {
        locked(&self.inner).by_key.get(key).cloned()
    }

    pub fn is_active(&self, key: &str) -> bool {
        self.find(key).is_some()
    }

    pub fn items(&self) -> Vec<Arc<WorkItem>> {
        let inner = locked(&self.inner);
        let mut active: Vec<_> = inner
            .items
            .iter()
            .filter(|i| i.is_active())
            .cloned()
            .collect();
        let mut ended: Vec<_> = inner
            .items
            .iter()
            .filter(|i| !i.is_active())
            .cloned()
            .collect();
        active.reverse();
        ended.reverse();
        active.extend(ended);
        active
    }

    pub fn newest_active(&self) -> Option<Arc<WorkItem>> {
        let inner = locked(&self.inner);
        inner.items.iter().rev().find(|i| i.is_active()).cloned()
    }

    pub fn start(
        self: &Arc<Self>,
        key: impl Into<String>,
        title: impl Into<String>,
        work: impl FnOnce(WorkContext) -> Result<(), WorkError> + Send + 'static,
        done: Option<DoneFn>,
        cancellable: bool,
    ) -> Arc<WorkItem> {
        let key = key.into();
        let title = title.into();
        let mut to_launch: Option<ScheduledWork> = None;
        let item;
        {
            let mut inner = locked(&self.inner);
            if let Some(callback) = done {
                inner
                    .callbacks
                    .entry(key.clone())
                    .or_default()
                    .push(callback);
            }
            if let Some(existing) = inner.by_key.get(&key) {
                return existing.clone();
            } else {
                item = WorkItem::new(key.clone(), title, cancellable);
                inner.by_key.insert(key, item.clone());
                inner.items.push(item.clone());
                trim_items(&mut inner);
                if let Some(listener) = inner.listener.clone() {
                    let added = item.clone();
                    locked(&self.for_ui).push_back(PumpTask::Callback(Box::new(move || {
                        listener(WorkEvent::Added, added);
                    })));
                }
                let scheduled = ScheduledWork {
                    item: item.clone(),
                    work: Box::new(work),
                };
                if inner.running < self.most_at_once() {
                    inner.running += 1;
                    to_launch = Some(scheduled);
                } else {
                    inner.waiting.push_back(scheduled);
                }
            }
        }
        if let Some(scheduled) = to_launch {
            self.launch(scheduled);
        }
        item
    }

    /// Hands work to a thread, or to the pump where there are none. Never call with a scheduler lock held.
    fn launch(self: &Arc<Self>, scheduled: ScheduledWork) {
        #[cfg(not(target_arch = "wasm32"))]
        {
            let scheduler = self.clone();
            let start = *locked(&self.thread_start);
            let slot = Arc::new(Mutex::new(Some(scheduled)));
            let worker = slot.clone();
            let spawned = std::thread::Builder::new()
                .name("horizon-work".into())
                .spawn(move || {
                    if let Some(start) = start {
                        start();
                    }
                    // What waits goes on here, because a new thread costs more than a small read.
                    let mut next = locked(&worker).take();
                    while let Some(scheduled) = next {
                        next = scheduler.run(scheduled);
                    }
                });
            if spawned.is_err() {
                // Out of threads: run it from pump on the caller's thread rather than lose it.
                if let Some(scheduled) = locked(&slot).take() {
                    locked(&self.for_ui).push_back(PumpTask::Work(scheduled));
                    self.wake();
                }
            }
        }
        // Browser targets cannot spawn threads: work runs cooperatively from pump.
        #[cfg(target_arch = "wasm32")]
        {
            locked(&self.for_ui).push_back(PumpTask::Work(scheduled));
            self.wake();
        }
    }

    /// Runs it to its end, and gives what is to run in its place, if something waits.
    #[must_use]
    fn run(&self, scheduled: ScheduledWork) -> Option<ScheduledWork> {
        let ScheduledWork { item, work } = scheduled;
        let result = if item.is_cancelled() {
            Err(WorkError::Cancelled)
        } else {
            item.begin();
            std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                work(WorkContext { item: item.clone() })
            }))
            .unwrap_or_else(|_| Err(WorkError::Message("worker panicked".into())))
        };
        let (state, error) = match result {
            Ok(()) if !item.is_cancelled() => (WorkState::Succeeded, None),
            Ok(()) | Err(WorkError::Cancelled) => (WorkState::Cancelled, None),
            Err(WorkError::Message(message)) => (WorkState::Failed, Some(message)),
        };
        let in_its_place = {
            let mut inner = locked(&self.inner);
            self.finish(&mut inner, item, state, error);
            inner.running -= 1;
            self.next(&mut inner)
        };
        // Item state itself is observable, even without per-item callbacks.
        self.wake();
        in_its_place
    }

    /// Takes the oldest work that waits, if one more may run, and counts it as running.
    fn next(&self, inner: &mut SchedulerInner) -> Option<ScheduledWork> {
        while inner.running < self.most_at_once() {
            let next = inner.waiting.pop_front()?;
            if next.item.is_cancelled() {
                self.finish(inner, next.item, WorkState::Cancelled, None);
                continue;
            }
            inner.running += 1;
            return Some(next);
        }
        None
    }

    /// End an item and enqueue completion callbacks before notifying waiters.
    fn finish(
        &self,
        inner: &mut SchedulerInner,
        item: Arc<WorkItem>,
        state: WorkState,
        error: Option<String>,
    ) {
        inner.by_key.remove(item.key());
        match state {
            WorkState::Succeeded => inner.completed += 1,
            WorkState::Failed => inner.failed += 1,
            WorkState::Cancelled => inner.cancelled += 1,
            WorkState::Waiting | WorkState::Running => {}
        }
        // Publish completion and its callbacks atomically with respect to pump.
        let mut queue = locked(&self.for_ui);
        if let Some(callbacks) = inner.callbacks.remove(item.key()) {
            for callback in callbacks {
                let item = item.clone();
                queue.push_back(PumpTask::Callback(Box::new(move || callback(item))));
            }
        }
        if let Some(listener) = inner.listener.clone() {
            let ended = item.clone();
            queue.push_back(PumpTask::Callback(Box::new(move || {
                listener(WorkEvent::Ended, ended);
            })));
        }
        item.finish(state, error);
    }

    fn wake(&self) {
        let waker = locked(&self.waker).clone();
        if let Some(waker) = waker {
            waker();
        }
    }

    /// Runs a bounded batch. Work queued by a callback runs on the next pump.
    ///
    /// This runs everything that was queued when it was called, however long that takes. Hosts that
    /// must hold a frame budget use [`WorkPump::pump_budgeted`] instead.
    pub fn pump(&self) {
        self.pump_with(Duration::MAX, false);
    }

    fn pump_with(&self, budget: Duration, keep_going: bool) -> PumpReport {
        let started = Instant::now();
        let mut report = PumpReport::default();
        let Some(me) = self.me.upgrade() else {
            return report;
        };
        for _ in 0..Self::MOST_ROUNDS {
            let batch = std::mem::take(&mut *locked(&self.for_ui));
            if batch.is_empty() {
                break;
            }
            let mut deferred = Vec::new();
            for task in batch {
                match task {
                    PumpTask::Callback(callback) => {
                        // One callback that panics must not cost the rest of the batch.
                        if std::panic::catch_unwind(std::panic::AssertUnwindSafe(callback)).is_err()
                        {
                            report.panicked += 1;
                            crate::logging::write(
                                crate::logging::LogLevel::Error,
                                "horizon_core::threading",
                                format_args!("a work scheduler completion callback panicked"),
                            );
                        } else {
                            report.callbacks_run += 1;
                        }
                    }
                    PumpTask::Work(work) => {
                        let spent = Instant::now().saturating_duration_since(started);
                        if report.work_run > 0 && spent >= budget {
                            deferred.push(PumpTask::Work(work));
                        } else {
                            if let Some(next) = me.run(work) {
                                me.launch(next);
                            }
                            report.work_run += 1;
                        }
                    }
                }
            }
            let out_of_time =
                Instant::now().saturating_duration_since(started) >= budget || !deferred.is_empty();
            if !deferred.is_empty() {
                let mut queue = locked(&self.for_ui);
                for task in deferred.into_iter().rev() {
                    queue.push_front(task);
                }
            }
            if !keep_going || out_of_time {
                break;
            }
        }
        report.remaining = locked(&self.for_ui).len();
        report.elapsed = Instant::now().saturating_duration_since(started);
        report
    }

    pub fn cancel_all(&self) {
        let items: Vec<Arc<WorkItem>> = {
            let inner = locked(&self.inner);
            inner.by_key.values().cloned().collect()
        };
        for item in items {
            item.cancel();
        }
    }
}

impl WorkPump for WorkScheduler {
    fn pump_budgeted(&self, budget: Duration) -> PumpReport {
        self.pump_with(budget, true)
    }

    fn has_pending(&self) -> bool {
        !locked(&self.for_ui).is_empty()
    }

    fn set_waker(&self, waker: Option<PumpWaker>) {
        *locked(&self.waker) = waker;
    }
}

fn trim_items(inner: &mut SchedulerInner) {
    let mut ended = inner.items.iter().filter(|i| !i.is_active()).count();
    let mut i = 0usize;
    while i < inner.items.len() && ended > WorkScheduler::KEPT_ENDED {
        if !inner.items[i].is_active() {
            inner.items.remove(i);
            ended -= 1;
        } else {
            i += 1;
        }
    }
}
/// Simulation-thread callback queue. Work posted here runs at the start of the next tick.
#[derive(Default)]
pub struct SimulationContext {
    posted: Mutex<VecDeque<Box<dyn FnOnce() + Send + 'static>>>,
    owner_thread: AtomicU64,
    waker: Mutex<Option<PumpWaker>>,
    resync: AtomicBool,
    deadline: Mutex<Option<f64>>,
}

impl std::fmt::Debug for SimulationContext {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SimulationContext").finish_non_exhaustive()
    }
}

/// A nonzero id unique to the calling thread, for same-thread checks. Counter based, so it
/// needs no `std::thread::current()` and cannot collide.
fn thread_id_u64() -> u64 {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    thread_local! {
        static ID: u64 = NEXT.fetch_add(1, Ordering::Relaxed);
    }
    ID.with(|id| *id)
}

impl SimulationContext {
    pub fn new() -> Arc<Self> {
        Arc::new(Self::default())
    }

    pub fn post(&self, callback: Box<dyn FnOnce() + Send + 'static>) {
        locked(&self.posted).push_back(callback);
        let wake = locked(&self.waker).clone();
        if let Some(wake) = wake {
            wake();
        }
    }

    /// Install the host's wake signal before entering its idle wait.
    pub fn set_waker(&self, wake: Option<PumpWaker>) {
        *locked(&self.waker) = wake;
    }

    /// Run immediately on the owner, otherwise block until the owner drains this post.
    /// Requires a live consumer that is not waiting for the sender. Propagates callback panics.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn send(&self, callback: impl FnOnce() + Send + 'static) {
        if self.is_owner_thread() {
            callback();
            return;
        }
        let (tx, rx) = std::sync::mpsc::channel();
        self.post(Box::new(move || {
            let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(callback));
            let _ = tx.send(result);
        }));
        if let Err(payload) = rx.recv().expect("simulation callback discarded") {
            std::panic::resume_unwind(payload);
        }
    }

    /// From a host callback, discard remaining catch-up ticks after this tick finishes.
    pub fn request_resynchronize(&self) {
        self.resync.store(true, Ordering::Release);
    }

    /// Schedule from a tick callback using absolute seconds on the loop's injected clock.
    /// Each new tick consumes all previous requests before calling the host.
    pub fn request_tick_at(&self, seconds: f64) {
        if seconds.is_finite() {
            let mut deadline = locked(&self.deadline);
            *deadline = Some(deadline.map_or(seconds, |old| old.min(seconds)));
        }
    }

    /// Whether the owner needs a tick to drain posted callbacks.
    pub fn has_pending(&self) -> bool {
        !locked(&self.posted).is_empty()
    }

    /// Runs pending callbacks on the simulation thread. Callbacks posted during drain wait for next tick.
    pub fn run_pending(&self) {
        self.owner_thread.store(thread_id_u64(), Ordering::Relaxed);
        // Take what is queued now under one lock; anything posted by a callback waits a tick.
        let batch = std::mem::take(&mut *locked(&self.posted));
        for callback in batch {
            callback();
        }
    }

    pub fn is_owner_thread(&self) -> bool {
        let owner = self.owner_thread.load(Ordering::Relaxed);
        owner != 0 && owner == thread_id_u64()
    }
}

/// Host callbacks executed by [`SimulationLoop`].
pub trait SimulationHost {
    fn begin_tick(&mut self) {}
    fn update_state(&mut self, _dt: f32) {}
    fn update_physics(&mut self, _dt: f32) {}
    fn end_tick(&mut self, _tick: i64, _stamp: i64, _time: f64) {}
}

/// Fixed-timestep simulation loop. Can be driven manually via `step()` for deterministic tests.
pub struct SimulationLoop<H: SimulationHost> {
    pub host: H,
    context: Arc<SimulationContext>,
    logic_rate: f64,
    physics_rate: f64,
    tick_rate: f64,
    tick_period: f64,
    logic_period: f64,
    physics_period: f64,
    clock: Box<dyn Fn() -> i64 + Send>,
    frequency: f64,
    next: f64,
    logic_owed: f64,
    physics_owed: f64,
    last_tick_at: i64,
    last_logic_at: i64,
    last_physics_at: i64,
    tick: i64,
    time: f64,
    stretch: f64,
    last_stamp: i64,
    last_now: i64,
    max_catch_up: i32,
    pub stretch_when_behind: bool,
    idle_period: f64,
    pub logic: LoopStatistics,
    pub physics: LoopStatistics,
    pub ticks: LoopStatistics,
}

impl<H: SimulationHost> SimulationLoop<H> {
    const DEFAULT_MAX_CATCH_UP: i32 = 4;
    const MAX_STRETCH: f64 = 0.25;
    const DUE_SLACK: f64 = 1e-9;

    pub fn new(
        logic_rate: f64,
        physics_rate: f64,
        host: H,
        clock: Box<dyn Fn() -> i64 + Send>,
        frequency: i64,
    ) -> Self {
        let logic_rate = logic_rate.max(1.0);
        let physics_rate = physics_rate.max(1.0);
        let tick_rate = logic_rate.max(physics_rate);
        Self {
            host,
            context: SimulationContext::new(),
            logic_rate,
            physics_rate,
            tick_rate,
            tick_period: 1.0 / tick_rate,
            logic_period: 1.0 / logic_rate,
            physics_period: 1.0 / physics_rate,
            clock,
            frequency: frequency.max(1) as f64,
            next: f64::NAN,
            logic_owed: 0.0,
            physics_owed: 0.0,
            last_tick_at: 0,
            last_logic_at: 0,
            last_physics_at: 0,
            tick: 0,
            time: 0.0,
            stretch: f64::NAN,
            last_stamp: 0,
            last_now: i64::MIN,
            max_catch_up: Self::DEFAULT_MAX_CATCH_UP,
            stretch_when_behind: false,
            idle_period: 0.05,
            logic: LoopStatistics::new("Logic", logic_rate),
            physics: LoopStatistics::new("Physics", physics_rate),
            ticks: LoopStatistics::new("Simulation", tick_rate),
        }
    }

    pub fn context(&self) -> Arc<SimulationContext> {
        self.context.clone()
    }

    pub fn tick(&self) -> i64 {
        self.tick
    }

    pub fn time(&self) -> f64 {
        self.time
    }

    pub fn tick_rate(&self) -> f64 {
        self.tick_rate
    }

    pub fn logic_rate(&self) -> f64 {
        self.logic_rate
    }

    pub fn physics_rate(&self) -> f64 {
        self.physics_rate
    }

    pub fn request_resynchronize(&mut self) {
        self.context.request_resynchronize();
    }

    /// Maximum idle wait in seconds, initially 50 ms. The host owns the wait.
    pub fn set_idle_period(&mut self, seconds: f64) {
        self.idle_period = seconds.max(0.0);
    }

    pub fn request_tick_in(&self, seconds: f64) {
        if seconds.is_finite() && seconds >= 0.0 {
            self.context
                .request_tick_at((self.clock)() as f64 / self.frequency + seconds);
        }
    }

    pub fn idle_wait_seconds(&self) -> f64 {
        let deadline = *locked(&self.context.deadline);
        deadline.map_or(self.idle_period, |at| {
            (at - (self.clock)() as f64 / self.frequency).clamp(0.0, self.idle_period)
        })
    }

    pub fn resynchronize(&mut self) {
        self.next = f64::NAN;
        self.stretch = f64::NAN;
    }

    pub fn set_max_catch_up(&mut self, max_catch_up: i32) {
        self.max_catch_up = max_catch_up.max(1);
    }

    /// Runs due ticks, up to max catch-up. Returns number of ticks executed.
    pub fn step(&mut self) -> i32 {
        if self.context.resync.swap(false, Ordering::AcqRel) {
            self.next = f64::NAN;
            self.stretch = f64::NAN;
        }
        let now = (self.clock)();
        // A clock that jumps backwards would leave `next` far in the future and stall the loop.
        if now < self.last_now {
            self.next = f64::NAN;
            self.stretch = f64::NAN;
        }
        self.last_now = now;
        let period = self.tick_period * self.frequency;
        if self.next.is_nan() {
            self.next = now as f64;
        }
        let behind = now as f64 - self.next;

        if self.stretch_when_behind && behind >= period && self.tick > 0 {
            self.stretch = ((now.saturating_sub(self.last_stamp) as f64) / self.frequency)
                .clamp(self.tick_period, Self::MAX_STRETCH.max(self.tick_period));
            self.next = now as f64;
            self.make_tick(now);
            if !self.next.is_nan() {
                self.next = now as f64 + period;
            }
            return 1;
        }

        let due = 1 + ((behind / period).floor() as i32).clamp(0, self.max_catch_up - 1);
        if behind > period * f64::from(self.max_catch_up) {
            let dropped = (behind / period) as i64 - i64::from(self.max_catch_up - 1);
            self.ticks
                .note_dropped(dropped.clamp(0, i64::from(i32::MAX)) as i32);
            self.next = now as f64 - period * f64::from(self.max_catch_up - 1);
        }

        let first = self.next;
        let mut ran = 0i32;
        for i in 0..due {
            let stamp = first as i64 + ((period * f64::from(i)) as i64);
            self.make_tick(stamp);
            ran += 1;
            if self.next.is_nan() {
                return ran;
            }
        }
        self.next += period * f64::from(due);
        ran
    }

    fn make_tick(&mut self, stamp: i64) {
        *locked(&self.context.deadline) = None;
        let started = (self.clock)();
        self.ticks.set_state(LoopState::Blocked);
        self.host.begin_tick();
        let waited = (self.clock)().saturating_sub(started).max(0);
        self.ticks.set_state(LoopState::Working);
        self.context.run_pending();

        let length = if self.stretch.is_nan() {
            self.tick_period
        } else {
            self.stretch
        };
        self.stretch = f64::NAN;
        self.last_stamp = stamp;

        self.tick += 1;
        self.time += length;
        self.logic_owed += length;
        self.physics_owed += if self.stretch_when_behind && length > self.tick_period {
            length.min(self.physics_period)
        } else {
            length
        };

        let logic_due = self.logic_owed + Self::DUE_SLACK >= self.logic_period;
        let physics_due = self.physics_owed + Self::DUE_SLACK >= self.physics_period;

        if logic_due || physics_due {
            let phase_start = (self.clock)();
            if logic_due {
                let dt = self.logic_owed as f32;
                self.logic_owed = 0.0;
                self.host.update_state(dt);
                let after = (self.clock)();
                let since = self.since_last_logic(phase_start, dt as f64);
                self.logic.record_untracked(
                    (after.saturating_sub(phase_start) as f64) / self.frequency,
                    0.0,
                    since,
                    1,
                );
            }

            if physics_due {
                let physics_start = (self.clock)();
                let mut steps = 0i32;
                while self.physics_owed + Self::DUE_SLACK >= self.physics_period {
                    self.physics_owed -= self.physics_period;
                    self.host.update_physics(self.physics_period as f32);
                    steps += 1;
                }
                if steps > 0 {
                    let after = (self.clock)();
                    let since = self.since_last_physics(physics_start, self.physics_period);
                    self.physics.record_untracked(
                        (after.saturating_sub(physics_start) as f64) / self.frequency,
                        0.0,
                        since,
                        steps,
                    );
                }
            }
        }

        self.host.end_tick(self.tick, stamp, self.time);
        if self.context.resync.swap(false, Ordering::AcqRel) {
            self.resynchronize();
        }
        let ended = (self.clock)();
        let since = self.since_last_tick(started, self.tick_period);
        self.ticks.record_untracked(
            (ended.saturating_sub(started).saturating_sub(waited).max(0) as f64) / self.frequency,
            (waited as f64) / self.frequency,
            since,
            1,
        );
    }

    fn since_last_tick(&mut self, now: i64, first: f64) -> f64 {
        let since = if self.last_tick_at == 0 {
            first
        } else {
            now.saturating_sub(self.last_tick_at) as f64 / self.frequency
        };
        self.last_tick_at = now;
        since
    }
    fn since_last_logic(&mut self, now: i64, first: f64) -> f64 {
        let since = if self.last_logic_at == 0 {
            first
        } else {
            now.saturating_sub(self.last_logic_at) as f64 / self.frequency
        };
        self.last_logic_at = now;
        since
    }
    fn since_last_physics(&mut self, now: i64, first: f64) -> f64 {
        let since = if self.last_physics_at == 0 {
            first
        } else {
            now.saturating_sub(self.last_physics_at) as f64 / self.frequency
        };
        self.last_physics_at = now;
        since
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(not(target_arch = "wasm32"))]
    use std::sync::Barrier;
    use std::sync::atomic::AtomicI64;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::{Arc, Mutex};

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn work_that_waits_goes_on_in_the_thread_that_is_free() {
        let scheduler = WorkScheduler::new(1);
        let gate = Arc::new(Barrier::new(2));
        let threads = Arc::new(Mutex::new(vec![]));
        let mut items = vec![];
        for number in 0..20 {
            let (gate, threads) = (gate.clone(), threads.clone());
            let work = move |_| {
                if number == 0 {
                    gate.wait();
                }
                locked(&threads).push(std::thread::current().id());
                // One that panics leaves the thread to the others.
                assert!(number != 7);
                Ok(())
            };
            items.push(scheduler.start(number.to_string(), "Work", work, None, false));
        }
        gate.wait();
        items.iter().for_each(|item| while item.is_active() { std::thread::yield_now() });
        let threads = locked(&threads);
        assert_eq!(threads.len(), 20);
        assert!(threads.iter().all(|thread| *thread == threads[0]));
        assert_eq!(scheduler.stats().failed, 1);
    }

    #[test]
    fn loop_statistics_records_and_reports() {
        let stats = LoopStatistics::new("Logic", 60.0);
        stats.set_state(LoopState::Working);
        assert_eq!(stats.state(), LoopState::Working);
        stats.record(0.010, 0.001, 1.0 / 60.0, 1, 128);
        stats.record(0.020, 0.000, 1.0 / 60.0, 1, 64);
        assert!(stats.work_ms() > 0.0);
        assert!(stats.peak_work_ms() >= stats.work_ms());
        assert!(stats.rate() > 0.0);
        assert_eq!(stats.allocation_totals().turns, 2);
        assert_eq!(stats.allocation_totals().bytes, 192);
        let (p99, worst, stutters) = stats.instability();
        assert!(p99 >= 10.0);
        assert!(worst >= p99);
        assert!(stutters >= 0);
        let mut history = [0.0f32; LoopStatistics::HISTORY];
        stats.copy_history(&mut history);
        assert!(history.iter().any(|v| *v > 0.0));
    }

    #[test]
    fn loop_statistics_timeline_slices() {
        let stats = LoopStatistics::new("Sim", 120.0);
        // Ten seconds of ticks at 120 Hz, matching PerformanceOverlayTests.
        for _ in 0..1200 {
            stats.record(0.001, 0.0, 1.0 / 120.0, 1, 0);
        }
        let mut timeline = [LoopSlice::default(); LoopStatistics::TIMELINE];
        let filled = stats.copy_timeline(&mut timeline);
        assert!((98..=100).contains(&filled));
        for slice in &timeline[timeline.len() - filled..] {
            assert!((12..=13).contains(&slice.turns));
            assert!((slice.work_ms - 1.0).abs() < 1e-5);
            assert!((slice.gap_ms - 1000. / 120.).abs() < 1e-5);
        }
    }

    #[test]
    fn fixed_step_accumulator_preserves_leftover_and_caps_catchup() {
        let mut acc = FixedStepAccumulator::new(1.0 / 60.0).with_max_steps(4);
        let steps = acc.advance(0.1); // way behind
        assert_eq!(steps, 4);
        assert!(acc.accumulated() < 1.0 / 60.0);
        let mut acc2 = FixedStepAccumulator::new(0.01);
        assert_eq!(acc2.advance(0.025), 2);
        assert!((acc2.accumulated() - 0.005).abs() < 1e-6);
        assert!(acc2.alpha() > 0.49 && acc2.alpha() < 0.51);
    }

    #[test]
    fn fixed_step_handles_invalid_rates_and_large_debt() {
        let mut clock = FixedStepAccumulator::new(f64::NAN).with_max_steps(3);
        assert_eq!(clock.advance(1. / 60.), 1);
        assert_eq!(clock.advance(1e15), 3);
        assert!((0.0..1.0).contains(&clock.alpha()));
        let mut tiny = FixedStepAccumulator::new(1e-12);
        assert_eq!(tiny.advance(1e-13), 0);
        assert_eq!(tiny.advance(9e-13), 1);
    }
    #[test]
    fn interval_runners_match_fixed_and_substep_semantics() {
        let mut fixed = IntervalRunnerFixedStep::new(0.1);
        assert!(!fixed.update(0.05));
        assert!(fixed.update(0.05));
        // C# fixed runner resets to zero when it fires.
        assert_eq!(fixed.timer(), 0.0);
        assert!(!fixed.update(0.09));

        let mut sub = IntervalRunnerSubstep::new(0.1);
        let mut count = 0;
        sub.update(0.25, || count += 1);
        assert_eq!(count, 2);
        assert!((sub.timer() - 0.05).abs() < 1e-6);
        // Test strict > with identical operands. Subtracting 0.1 twice from
        // 0.25 leaves slightly more than 0.05 in binary single precision.
        sub.reset();
        assert_eq!(sub.advance(0.1), 0);
        assert_eq!(sub.advance(0.001), 1);
    }

    #[test]
    fn snapshot_clock_interpolates_between_previous_and_current() {
        let clock = SnapshotClock::new(1000);
        clock.set_nominal_interval(0.01);
        let snap = Snapshot::<f32>::new();

        // First publish at t=0.
        clock.begin_capture();
        assert!(snap.publish(&clock, 0.0));
        clock.end_capture(0, 0.0, 0);
        let frame0 = clock.acquire(PresentationMode::Latest, 0);
        assert_eq!(snap.try_get(frame0), Some(0.0));

        // Second publish at t=10ms.
        clock.begin_capture();
        assert!(snap.publish(&clock, 10.0));
        clock.end_capture(10, 0.01, 10);

        let frame = clock.acquire(PresentationMode::Interpolated, 15);
        assert!(frame.has_snapshot());
        assert!(frame.interpolating() || frame.alpha == 1.0);
        let pair = snap.try_get_pair(frame).expect("pair");
        assert!(pair.continuous);
        assert_eq!(pair.previous, 0.0);
        assert_eq!(pair.current, 10.0);
        let blended = snap.try_blend(frame).expect("blend");
        assert!(blended >= 0.0 && blended <= 10.0);

        // Release pins so simulation can reuse slots safely.
        clock.release();
    }

    #[test]
    fn snapshot_break_makes_discontinuity() {
        let clock = SnapshotClock::new(1000);
        clock.set_nominal_interval(0.01);
        let snap = Snapshot::<f32>::new();

        clock.begin_capture();
        snap.publish(&clock, 1.0);
        clock.end_capture(0, 0.0, 0);
        clock.begin_capture();
        snap.break_continuity();
        snap.publish(&clock, 100.0);
        clock.end_capture(10, 0.01, 10);

        let frame = clock.acquire(PresentationMode::Interpolated, 15);
        let pair = snap.try_get_pair(frame).expect("pair");
        assert!(!pair.continuous);
        // Before alpha reaches 1.0, discontinuity should hold previous.
        if frame.alpha < 1.0 {
            assert_eq!(snap.try_blend(frame), Some(1.0));
        } else {
            assert_eq!(snap.try_blend(frame), Some(100.0));
        }
    }

    #[test]
    fn snapshot_buffer_publish_and_read_pair() {
        let clock = SnapshotClock::new(1000);
        clock.set_nominal_interval(0.01);
        let buf = SnapshotBuffer::new(Vec::<i32>::new);

        clock.begin_capture();
        let wrote = buf.publish_with(&clock, |v| {
            v.clear();
            v.extend([1, 2, 3]);
            v.len()
        });
        assert_eq!(wrote, Some(3));
        clock.end_capture(0, 0.0, 0);

        clock.begin_capture();
        buf.publish_with(&clock, |v| {
            v.push(4);
        });
        clock.end_capture(10, 0.01, 10);

        let frame = clock.acquire(PresentationMode::Latest, 10);
        let current = buf.read_current(frame, |v| v.clone()).expect("current");
        // Every slot has independent storage, not a copy of the last frame.
        assert_eq!(current, vec![4]);
        clock.release();
        let frame = clock.acquire(PresentationMode::Interpolated, 15);
        let (prev_len, cur_len, continuous) = buf
            .read_pair(frame, |p, c, cont| (p.len(), c.len(), cont))
            .expect("pair");
        assert_eq!((prev_len, cur_len, continuous), (3, 1, true));
    }

    #[test]
    fn snapshot_buffer_break_marks_discontinuity() {
        let clock = SnapshotClock::new(1000);
        clock.set_nominal_interval(0.01);
        let buf = SnapshotBuffer::new(|| 0i32);
        clock.begin_capture();
        buf.publish_with(&clock, |v| *v = 1);
        clock.end_capture(0, 0.0, 0);
        clock.begin_capture();
        buf.break_continuity();
        buf.publish_with(&clock, |v| *v = 2);
        clock.end_capture(10, 0.01, 10);
        let frame = clock.acquire(PresentationMode::Interpolated, 15);
        let continuous = buf.read_pair(frame, |_p, _c, cont| cont).expect("pair");
        assert!(!continuous);
    }

    #[test]
    #[cfg(target_arch = "wasm32")]
    fn work_scheduler_browser_pump_deduplicates_and_completes_once() {
        let scheduler = WorkScheduler::new(1);
        let callbacks = Arc::new(AtomicUsize::new(0));
        let count = callbacks.clone();
        let first = scheduler.start("a", "a", |_| panic!("cancelled before pumping"), None, true);
        let duplicate = scheduler.start("a", "duplicate", |_| Ok(()), None, true);
        assert!(Arc::ptr_eq(&first, &duplicate));
        let second = scheduler.start(
            "b",
            "b",
            |_| Ok(()),
            Some(Box::new(move |_| {
                count.fetch_add(1, Ordering::Relaxed);
            })),
            true,
        );
        assert_eq!(scheduler.stats().waiting, 1);
        first.cancel();
        scheduler.pump();
        scheduler.pump();
        assert_eq!(first.state(), WorkState::Cancelled);
        assert_eq!(second.state(), WorkState::Succeeded);
        assert_eq!(callbacks.load(Ordering::Relaxed), 1);
        assert_eq!(scheduler.active_count(), 0);
    }
    #[test]
    #[cfg(not(target_arch = "wasm32"))]
    fn work_scheduler_runs_bounded_and_pumps_callbacks() {
        let scheduler = WorkScheduler::new(1);
        let active_max = Arc::new(AtomicUsize::new(0));
        let active_now = Arc::new(AtomicUsize::new(0));
        let barrier = Arc::new(Barrier::new(2));

        let b1 = barrier.clone();
        let max1 = active_max.clone();
        let now1 = active_now.clone();
        let item1 = scheduler.start(
            "a",
            "A",
            move |ctx| {
                let n = now1.fetch_add(1, Ordering::SeqCst) + 1;
                max1.fetch_max(n, Ordering::SeqCst);
                ctx.report(0.5, Some("working"));
                b1.wait();
                now1.fetch_sub(1, Ordering::SeqCst);
                Ok(())
            },
            None,
            true,
        );

        let max2 = active_max.clone();
        let now2 = active_now.clone();
        let done_called = Arc::new(AtomicBool::new(false));
        let done_called2 = done_called.clone();
        let item2 = scheduler.start(
            "b",
            "B",
            move |_ctx| {
                let n = now2.fetch_add(1, Ordering::SeqCst) + 1;
                max2.fetch_max(n, Ordering::SeqCst);
                now2.fetch_sub(1, Ordering::SeqCst);
                Ok(())
            },
            Some(Box::new(move |_item| {
                done_called2.store(true, Ordering::SeqCst);
            })),
            true,
        );

        // While first is blocked on barrier, second should be waiting (bounded to 1).
        assert!(item1.is_active());
        // item2 may be waiting or not started running yet; bound is enforced by max counter.
        barrier.wait();
        item1.wait();
        item2.wait();
        // pump done callbacks
        for _ in 0..100 {
            scheduler.pump();
            if done_called.load(Ordering::SeqCst) {
                break;
            }
            std::thread::yield_now();
        }
        assert!(done_called.load(Ordering::SeqCst));
        assert_eq!(item1.state(), WorkState::Succeeded);
        assert_eq!(item2.state(), WorkState::Succeeded);
        assert_eq!(active_max.load(Ordering::SeqCst), 1);
        assert_eq!(scheduler.active_count(), 0);
    }

    #[test]
    #[cfg(not(target_arch = "wasm32"))]
    fn work_scheduler_dedupes_by_key_and_cancels() {
        let scheduler = WorkScheduler::new(1);
        let barrier = Arc::new(Barrier::new(2));
        let b = barrier.clone();
        let (entered, started) = std::sync::mpsc::channel();
        let first = scheduler.start(
            "same",
            "first",
            move |ctx| {
                entered.send(()).unwrap();
                b.wait();
                ctx.throw_if_cancelled().map_err(WorkError::from)?;
                Ok(())
            },
            None,
            true,
        );
        started.recv_timeout(Duration::from_secs(10)).unwrap();
        let second = scheduler.start("same", "second", |_ctx| Ok(()), None, true);
        assert!(Arc::ptr_eq(&first, &second));
        first.cancel();
        barrier.wait();
        first.wait();
        assert_eq!(first.state(), WorkState::Cancelled);
        scheduler.pump();
    }

    #[test]
    fn simulation_context_runs_only_current_batch() {
        let ctx = SimulationContext::new();
        let order = Arc::new(Mutex::new(Vec::new()));
        let order1 = order.clone();
        let ctx1 = ctx.clone();
        ctx.post(Box::new(move || {
            order1.lock().unwrap().push(1);
            let order2 = order1.clone();
            ctx1.post(Box::new(move || {
                order2.lock().unwrap().push(2);
            }));
        }));
        ctx.run_pending();
        assert_eq!(*order.lock().unwrap(), vec![1]);
        ctx.run_pending();
        assert_eq!(*order.lock().unwrap(), vec![1, 2]);
    }

    #[derive(Default)]
    struct TestHost {
        begins: i32,
        states: Vec<f32>,
        physics: Vec<f32>,
        ends: Vec<(i64, i64, f64)>,
    }
    impl SimulationHost for TestHost {
        fn begin_tick(&mut self) {
            self.begins += 1;
        }
        fn update_state(&mut self, dt: f32) {
            self.states.push(dt);
        }
        fn update_physics(&mut self, dt: f32) {
            self.physics.push(dt);
        }
        fn end_tick(&mut self, tick: i64, stamp: i64, time: f64) {
            self.ends.push((tick, stamp, time));
        }
    }

    #[test]
    fn simulation_loop_fixed_timestep_and_catchup() {
        let now = Arc::new(AtomicI64::new(0));
        let now_clone = now.clone();
        let clock = Box::new(move || now_clone.load(Ordering::SeqCst));
        let mut sim = SimulationLoop::new(60.0, 120.0, TestHost::default(), clock, 1000);
        sim.set_max_catch_up(4);

        // First step initializes.
        assert_eq!(sim.step(), 1);
        assert_eq!(sim.host.begins, 1);
        assert_eq!(sim.host.ends.len(), 1);

        // Advance 50ms: at 120hz tick (8.333ms) this would be many ticks but capped at 4.
        now.store(50, Ordering::SeqCst);
        let ran = sim.step();
        assert_eq!(ran, 4);
        assert_eq!(sim.host.ends.len(), 5);
        assert!(sim.ticks.dropped_turns() >= 1);
        // Physics should have run (possibly multiple times per tick).
        assert!(!sim.host.physics.is_empty());
        assert!(!sim.host.states.is_empty());
    }

    #[test]
    fn simulation_loop_resync_drops_debt() {
        let now = Arc::new(AtomicI64::new(0));
        let now_clone = now.clone();
        let mut sim = SimulationLoop::new(
            60.0,
            60.0,
            TestHost::default(),
            Box::new(move || now_clone.load(Ordering::SeqCst)),
            1000,
        );
        sim.step();
        now.store(1000, Ordering::SeqCst); // very behind
        sim.request_resynchronize();
        let ran = sim.step();
        assert_eq!(ran, 1);
        let dropped_before = sim.ticks.dropped_turns();
        now.store(1016, Ordering::SeqCst);
        let _ = sim.step();
        // no huge drop storm after resync
        assert!(sim.ticks.dropped_turns() <= dropped_before + 1);
    }

    #[test]
    fn simulation_loop_stretch_when_behind_uses_elapsed_time() {
        let now = Arc::new(AtomicI64::new(0));
        let now_clone = now.clone();
        let mut sim = SimulationLoop::new(
            60.0,
            60.0,
            TestHost::default(),
            Box::new(move || now_clone.load(Ordering::SeqCst)),
            1000,
        );
        sim.stretch_when_behind = true;
        sim.step(); // t=0
        now.store(100, Ordering::SeqCst); // 100ms behind
        let ran = sim.step();
        assert_eq!(ran, 1);
        // logic dt should be stretched (clamped to MAX_STRETCH 0.25)
        let dt = *sim.host.states.last().unwrap();
        assert!((dt - 0.1).abs() < 1e-5);
        assert_eq!(sim.host.physics.len(), 2);
    }
}
