//! Engine diagnostics: where a frame's time goes, which part was slow, how the start of a program went, and the live
//! numbers an overlay shows. The port of `Horizon/Core/Diagnostics/*` plus the loop statistics around it.
//!
//! Nothing here invents a number. What the engine measures itself (CPU time per frame and per stage, loop rates, work
//! scheduler counters) is real. What only the host can know (GPU time and passes, draw counters, heap and allocation
//! figures) is `Option` and shows up only after the host *supplied* it, and goes away again if the host stops
//! supplying it. There is no counting allocator here, that needs `unsafe`, which this workspace forbids; a host that
//! has one passes the figures in through [`EngineDiagnostics::supply_allocation`] and [`AllocationLog`].
//!
//! The hooks a host wires, in the order a frame runs:
//!
//! 1. [`FrameProfiler::begin_frame`] first thing in the frame.
//! 2. [`FrameProfiler::stage`] (a guard) or [`FrameProfiler::time`] around input, pumping, update, UI, drawing,
//!    submitting and presenting. Outside a frame, or with profiling off, a stage is one relaxed atomic load.
//! 3. [`FrameProfiler::end_frame`] last. It records the frame into the render [`LoopStatistics`], runs the
//!    [`FrameHook`]s and logs a slow frame.
//!
//! Then once in a while [`EngineDiagnostics::snapshot`] gives one consistent [`DiagnosticsSnapshot`] for the overlay.

use std::borrow::Cow;
use std::collections::{BTreeMap, HashMap};
use std::fmt::{Display, Write as _};
use std::sync::atomic::{AtomicBool, AtomicI64, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError, Weak};
use web_time::{Duration, Instant};

use crate::clock::MonotonicClock;
use crate::logging::{self, LogLevel, LoggerStats};
use crate::threading::{
    LoopSnapshot, LoopState, LoopStatistics, SimulationHost, SimulationLoop, WorkScheduler,
    WorkSchedulerStats,
};

fn locked<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

fn nanos_of(duration: Duration) -> u64 {
    u64::try_from(duration.as_nanos()).unwrap_or(u64::MAX)
}

/// When tracing started to count, the first time anything asked. A host that wants the time of the whole start
/// of the program calls [`StartupTrace::begin`] as the first line of `main`.
fn process_origin() -> Instant {
    static ORIGIN: OnceLock<Instant> = OnceLock::new();
    *ORIGIN.get_or_init(Instant::now)
}

fn env_flag(name: &str) -> bool {
    std::env::var(name).is_ok_and(|v| !v.is_empty() && v != "0")
}

// ---------------------------------------------------------------------------------------------------------------
// SlowRender
// ---------------------------------------------------------------------------------------------------------------

fn slow_threshold() -> &'static AtomicU64 {
    static THRESHOLD: OnceLock<AtomicU64> = OnceLock::new();
    THRESHOLD.get_or_init(|| {
        let ms = std::env::var(SlowRender::ENVIRONMENT_VARIABLE)
            .ok()
            .and_then(|v| v.trim().parse::<f64>().ok())
            .filter(|v| v.is_finite() && *v > 0.0)
            .unwrap_or(0.0);
        AtomicU64::new(ms.to_bits())
    })
}

/// Says which part of a frame was slow, for finding a hitch. Start the program with `HORIZON_LOG_SLOW=20` (or call
/// [`SlowRender::set_threshold_ms`], which is how a browser host passes it in) and every part wrapped in a
/// [`SlowRender::scope`] that takes 20 ms or more is logged with how long, nested ones as well, so the log reads
/// from the inside out down to whatever the time went on. Off (the usual) it costs one atomic load.
///
/// ```ignore
/// let _slow = SlowRender::scope("the thing", "draw");
/// do_the_thing();
/// ```
pub struct SlowRender;

impl SlowRender {
    pub const ENVIRONMENT_VARIABLE: &'static str = "HORIZON_LOG_SLOW";

    /// How long (in milliseconds) a part has to take to be logged, 0 for never.
    pub fn threshold_ms() -> f64 {
        f64::from_bits(slow_threshold().load(Ordering::Relaxed))
    }

    pub fn set_threshold_ms(milliseconds: f64) {
        let ms = if milliseconds.is_finite() && milliseconds > 0.0 {
            milliseconds
        } else {
            0.0
        };
        slow_threshold().store(ms.to_bits(), Ordering::Relaxed);
    }

    pub fn is_on() -> bool {
        Self::threshold_ms() > 0.0
    }

    /// When a part started, `None` while it is off.
    pub fn start() -> Option<Instant> {
        Self::is_on().then(Instant::now)
    }

    /// Logs a part that took longer than the threshold. What it is only becomes text when it was slow.
    /// `doing` is what it took that long to do, `"draw"` unless said, `"set up"` for an initialize.
    pub fn stop(started: Option<Instant>, what: impl Display, doing: &str) {
        let Some(started) = started else {
            return;
        };
        let ms = Instant::now()
            .saturating_duration_since(started)
            .as_secs_f64()
            * 1000.0;
        if ms < Self::threshold_ms() {
            return;
        }
        logging::write(
            LogLevel::Info,
            "horizon::slow",
            format_args!("[Slow] {what} took {ms:.1} ms to {doing}."),
        );
    }

    /// A part timed until the guard is dropped.
    pub fn scope(what: impl Into<Cow<'static, str>>, doing: &'static str) -> SlowScope {
        SlowScope {
            started: Self::start(),
            what: what.into(),
            doing,
        }
    }
}

/// See [`SlowRender::scope`].
#[must_use = "a SlowScope times until it is dropped"]
pub struct SlowScope {
    started: Option<Instant>,
    what: Cow<'static, str>,
    doing: &'static str,
}

impl Drop for SlowScope {
    fn drop(&mut self) {
        SlowRender::stop(self.started, &self.what, self.doing);
    }
}

// ---------------------------------------------------------------------------------------------------------------
// StartupTrace
// ---------------------------------------------------------------------------------------------------------------

/// A step of getting going and how long after the trace began it was done.
#[derive(Clone, Debug, PartialEq)]
pub struct StartupMark {
    pub step: String,
    pub at_ms: f64,
}

static STARTUP_ON: OnceLock<AtomicBool> = OnceLock::new();
static STARTUP_DONE: AtomicBool = AtomicBool::new(false);
static SCENE_READY: AtomicBool = AtomicBool::new(false);
static STARTUP_MARKS: Mutex<Vec<StartupMark>> = Mutex::new(Vec::new());

fn startup_on() -> &'static AtomicBool {
    STARTUP_ON.get_or_init(|| AtomicBool::new(env_flag(StartupTrace::ENVIRONMENT_VARIABLE)))
}

/// Says how long after the program began each step of getting going was done, for finding out where the start
/// goes. Start it with `HORIZON_LOG_STARTUP=1` (or [`StartupTrace::set_enabled`]) and every [`StartupTrace::mark`] is
/// logged with the milliseconds since [`StartupTrace::begin`] (or the first thing that asked), and kept for
/// [`StartupTrace::marks`]. Off (the usual) it costs a load.
///
/// Differs from the C# class in two ways: there is no portable, safe way to ask the OS when the process was made,
/// so the origin is the first call, and the `memory` mode (working set per step) is left out for the same reason.
pub struct StartupTrace;

impl StartupTrace {
    pub const ENVIRONMENT_VARIABLE: &'static str = "HORIZON_LOG_STARTUP";
    /// The most marks kept.
    pub const MOST_MARKS: usize = 256;

    /// Pins the origin to now. Call it first in `main` so the time before the engine starts is counted.
    pub fn begin() {
        let _ = process_origin();
    }

    /// How long ago that was.
    pub fn age() -> Duration {
        process_origin().elapsed()
    }

    pub fn is_on() -> bool {
        startup_on().load(Ordering::Relaxed)
    }

    pub fn set_enabled(on: bool) {
        let _ = process_origin();
        startup_on().store(on, Ordering::Relaxed);
    }

    /// Logs a step with the time since the trace began. From any thread.
    pub fn mark(step: &str) {
        if !Self::is_on() || STARTUP_DONE.load(Ordering::Acquire) {
            return;
        }
        Self::record(step);
    }

    /// The last step, the first frame of a scene shown, which is where the start of a program ends.
    pub fn finish(step: &str) {
        if !Self::is_on() || STARTUP_DONE.swap(true, Ordering::AcqRel) {
            return;
        }
        Self::record(step);
    }

    /// Set once the first scene is set up, the frame after that is the one the start ends with.
    pub fn set_scene_ready(ready: bool) {
        SCENE_READY.store(ready, Ordering::Release);
    }

    pub fn scene_ready() -> bool {
        SCENE_READY.load(Ordering::Acquire)
    }

    pub fn is_finished() -> bool {
        STARTUP_DONE.load(Ordering::Acquire)
    }

    /// Every step marked so far, in order.
    pub fn marks() -> Vec<StartupMark> {
        locked(&STARTUP_MARKS).clone()
    }

    fn record(step: &str) {
        let at_ms = Instant::now()
            .saturating_duration_since(process_origin())
            .as_secs_f64()
            * 1000.0;
        {
            let mut marks = locked(&STARTUP_MARKS);
            if marks.len() < Self::MOST_MARKS {
                marks.push(StartupMark {
                    step: step.to_owned(),
                    at_ms,
                });
            }
        }
        logging::write(
            LogLevel::Info,
            "horizon::startup",
            format_args!("[Startup] {step} at {at_ms:.0} ms."),
        );
    }
}

// ---------------------------------------------------------------------------------------------------------------
// FrameTrace
// ---------------------------------------------------------------------------------------------------------------

/// One frame that went out, see [`FrameTrace`].
#[derive(Clone, Debug, PartialEq)]
pub struct TracedFrame {
    /// When it was drawn, since the trace origin (see [`StartupTrace::begin`]).
    pub at: Duration,
    /// The scene drawn, `None` when a frame drew no scene at all.
    pub scene: Option<String>,
    /// What the traced UI was painted as, `None` when it drew nothing of its own this frame.
    pub tag: Option<String>,
    /// The skin and theme the traced UI was painted in.
    pub skin: Option<String>,
    /// Whether the traced UI drew nothing at all, a frame of the ground and no UI.
    pub empty: bool,
    /// How many times the traced UI had been painted by the list it drew from, -1 when it drew nothing.
    pub painted: i64,
    /// How far a scene transition covered the frame, 0 for not at all, 1 for all of it.
    pub cover: f32,
}

struct PendingUi {
    tag: Option<String>,
    skin: Option<String>,
    empty: bool,
    painted: i64,
}

struct TraceState {
    frames: Vec<TracedFrame>,
    pending: Option<PendingUi>,
}

static TRACE_ON: AtomicBool = AtomicBool::new(false);
static TRACE_STATE: Mutex<TraceState> = Mutex::new(TraceState {
    frames: Vec::new(),
    pending: None,
});

/// What every frame drawn showed, kept while somebody asks for it: when it went out, which scene was drawn, and what
/// a UI that says what it is put on it. For a test or a tool that wants to know a change on screen went out whole,
/// no frame empty and no frame of one thing painted in another's colours. Off (the usual) it costs a load on the
/// render thread. At most [`FrameTrace::MOST`] frames are kept, the oldest half goes when it is full.
pub struct FrameTrace;

impl FrameTrace {
    pub const MOST: usize = 8192;

    pub fn is_on() -> bool {
        TRACE_ON.load(Ordering::Relaxed)
    }

    pub fn set_enabled(on: bool) {
        TRACE_ON.store(on, Ordering::Relaxed);
        if !on {
            let mut state = locked(&TRACE_STATE);
            state.frames.clear();
            state.pending = None;
        }
    }

    /// A traced UI's part of the frame being drawn. Render thread.
    pub fn ui(painted_as: Option<&str>, skin: Option<&str>, nothing: bool, painted_frame: i64) {
        if !Self::is_on() {
            return;
        }
        locked(&TRACE_STATE).pending = Some(PendingUi {
            tag: painted_as.map(str::to_owned),
            skin: skin.map(str::to_owned),
            empty: nothing,
            painted: painted_frame,
        });
    }

    /// The frame done, with the scene that was drawn in it (`None` for none) and how far it was covered. Render thread.
    pub fn end(scene: Option<&str>, cover: f32) {
        if !Self::is_on() {
            return;
        }
        let at = Instant::now().saturating_duration_since(process_origin());
        let mut state = locked(&TRACE_STATE);
        let ui = state.pending.take();
        let frame = TracedFrame {
            at,
            scene: scene.map(str::to_owned),
            empty: ui.as_ref().is_some_and(|u| u.empty),
            painted: ui.as_ref().map_or(-1, |u| u.painted),
            tag: ui.as_ref().and_then(|u| u.tag.clone()),
            skin: ui.and_then(|u| u.skin),
            cover,
        };
        if state.frames.len() >= Self::MOST {
            state.frames.drain(0..Self::MOST / 2);
        }
        state.frames.push(frame);
    }

    /// Every frame kept since the last time, handed over and forgotten. From any thread.
    pub fn take() -> Vec<TracedFrame> {
        std::mem::take(&mut locked(&TRACE_STATE).frames)
    }
}

// ---------------------------------------------------------------------------------------------------------------
// Frame profiling
// ---------------------------------------------------------------------------------------------------------------

/// A part of a frame the host can time.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum FrameStage {
    /// Reading and routing input and window events.
    Input,
    /// Pumping the work scheduler and other cooperative queues.
    Pump,
    /// Updating the scene and its components.
    Update,
    /// UI layout and painting into a draw list.
    Ui,
    /// Building the draw lists of the world.
    Draw,
    /// Encoding and submitting GPU work.
    Submit,
    /// Presenting. The time here is the program waiting on the display, so it counts as wait and not as CPU work.
    Present,
    /// Anything else worth a number.
    Other,
}

impl FrameStage {
    pub const COUNT: usize = 8;
    pub const ALL: [FrameStage; Self::COUNT] = [
        Self::Input,
        Self::Pump,
        Self::Update,
        Self::Ui,
        Self::Draw,
        Self::Submit,
        Self::Present,
        Self::Other,
    ];

    pub fn index(self) -> usize {
        self as usize
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Input => "input",
            Self::Pump => "pump",
            Self::Update => "update",
            Self::Ui => "ui",
            Self::Draw => "draw",
            Self::Submit => "submit",
            Self::Present => "present",
            Self::Other => "other",
        }
    }
}

/// One frame, measured by a [`FrameProfiler`].
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct FrameReport {
    /// Counts up from 1.
    pub frame: u64,
    /// Begin to end, wall time.
    pub total_ms: f64,
    /// The CPU side of it: `total_ms` less the time spent in [`FrameStage::Present`].
    pub cpu_ms: f64,
    /// How long the program idled: the gap since the previous frame ended plus the present.
    pub wait_ms: f64,
    /// Begin to begin, 0 for the first frame.
    pub since_last_ms: f64,
    /// End to end, 0 for the first frame. The picture before this one was the newest for so long.
    pub interval_ms: f64,
    /// Time per [`FrameStage`], indexed by [`FrameStage::index`].
    pub stage_ms: [f64; FrameStage::COUNT],
    /// What the host said was allocated during the frame, if it said.
    pub allocated_bytes: Option<i64>,
}

impl FrameReport {
    pub fn stage(&self, stage: FrameStage) -> f64 {
        self.stage_ms[stage.index()]
    }

    /// The CPU time that no stage claimed, so a host can see how much of its frame it has not timed.
    pub fn unattributed_ms(&self) -> f64 {
        let staged: f64 = FrameStage::ALL
            .iter()
            .filter(|s| **s != FrameStage::Present)
            .map(|s| self.stage(*s))
            .sum();
        (self.cpu_ms - staged).max(0.0)
    }
}

/// Called at the end of every profiled frame, on the thread that ended it, outside every lock of the profiler. Keep
/// it quick, the frame is waiting.
pub trait FrameHook: Send + Sync {
    fn on_frame(&self, _report: &FrameReport) {}

    /// A frame whose CPU time reached the slow threshold. Called at most once per frame, not rate limited
    /// (the log line is).
    fn on_slow_frame(&self, _report: &FrameReport, _threshold_ms: f64) {}
}

struct ProfilerState {
    hooks: Vec<Arc<dyn FrameHook>>,
    smoothed_ms: [f64; FrameStage::COUNT],
    last: Option<FrameReport>,
    slow_frames: u64,
    slow_logged_at: Option<Instant>,
    slow_suppressed: u64,
    /// A moving average of [`FrameReport::interval_ms`].
    usual_ms: f64,
    /// What [`FrameProfiler::tell`] was given in this frame.
    told: String,
}

/// Times the frame and its stages into real, cheap numbers, see the module documentation for the hooks. Safe to share:
/// stage times are summed atomically, so timing from two threads adds CPU time of both, but one frame at a time.
pub struct FrameProfiler {
    enabled: AtomicBool,
    clock: MonotonicClock,
    begun: AtomicI64,
    last_begin: AtomicI64,
    last_end: AtomicI64,
    stage_ns: [AtomicU64; FrameStage::COUNT],
    frames: AtomicU64,
    slow_threshold_bits: AtomicU64,
    hook_count: AtomicUsize,
    /// Frames follow each other without a pause, so one that comes late is worth a line.
    steady: AtomicBool,
    render: Arc<LoopStatistics>,
    state: Mutex<ProfilerState>,
}

impl FrameProfiler {
    /// Slow frames are logged at most this often, the rest are counted into the next line.
    pub const SLOW_LOG_INTERVAL: Duration = Duration::from_millis(250);
    const SMOOTHING: f64 = 0.05;
    /// A frame that takes so many times as long as is usual comes late.
    const LATE: f64 = 1.5;

    /// A profiler whose render loop is named `Render` and aims at `target_fps` (0 for none).
    pub fn new(target_fps: f64) -> Self {
        Self::with_loop(Arc::new(LoopStatistics::new("Render", target_fps)))
    }

    /// A profiler that records into a loop statistics the host already shares.
    pub fn with_loop(render: Arc<LoopStatistics>) -> Self {
        Self {
            enabled: AtomicBool::new(true),
            clock: MonotonicClock::new(),
            begun: AtomicI64::new(0),
            last_begin: AtomicI64::new(0),
            last_end: AtomicI64::new(0),
            stage_ns: [const { AtomicU64::new(0) }; FrameStage::COUNT],
            frames: AtomicU64::new(0),
            slow_threshold_bits: AtomicU64::new(0f64.to_bits()),
            hook_count: AtomicUsize::new(0),
            steady: AtomicBool::new(false),
            render,
            state: Mutex::new(ProfilerState {
                hooks: Vec::new(),
                smoothed_ms: [0.0; FrameStage::COUNT],
                last: None,
                slow_frames: 0,
                slow_logged_at: None,
                slow_suppressed: 0,
                usual_ms: 0.0,
                told: String::new(),
            }),
        }
    }

    /// The statistics of the render loop this profiler feeds.
    pub fn render_loop(&self) -> &Arc<LoopStatistics> {
        &self.render
    }

    pub fn is_enabled(&self) -> bool {
        self.enabled.load(Ordering::Relaxed)
    }

    /// Turns timing on or off. Off, every hook is a load and a branch.
    pub fn set_enabled(&self, on: bool) {
        self.enabled.store(on, Ordering::Relaxed);
        if !on {
            self.begun.store(0, Ordering::Release);
        }
    }

    /// The CPU time in milliseconds that makes a frame slow, 0 to follow [`SlowRender::threshold_ms`].
    pub fn set_slow_frame_ms(&self, milliseconds: f64) {
        let ms = if milliseconds.is_finite() && milliseconds > 0.0 {
            milliseconds
        } else {
            0.0
        };
        self.slow_threshold_bits
            .store(ms.to_bits(), Ordering::Relaxed);
    }

    /// The threshold in force, 0 when slow frames are not being looked for.
    pub fn slow_frame_ms(&self) -> f64 {
        let own = f64::from_bits(self.slow_threshold_bits.load(Ordering::Relaxed));
        if own > 0.0 {
            own
        } else {
            SlowRender::threshold_ms()
        }
    }

    /// Says whether the program draws all the time. Then a frame also counts as slow that spent its time waiting: one that
    /// comes at least the threshold after the last one, and half as late again as is usual. A program that only draws when
    /// something happens waits on purpose.
    pub fn expect_steady(&self, on: bool) {
        self.steady.store(on, Ordering::Relaxed);
    }

    /// Adds what happened in the frame that is open to its line in the log, if it turns out to be slow. Ask
    /// [`slow_frame_ms`](Self::slow_frame_ms) first, it is 0 when nobody looks for slow frames.
    pub fn tell(&self, what: &str) {
        let mut state = locked(&self.state);
        if !state.told.is_empty() {
            state.told.push(' ');
        }
        state.told.push_str(what);
    }

    pub fn add_hook(&self, hook: Arc<dyn FrameHook>) {
        let mut state = locked(&self.state);
        state.hooks.push(hook);
        self.hook_count.store(state.hooks.len(), Ordering::Release);
    }

    pub fn clear_hooks(&self) {
        let mut state = locked(&self.state);
        state.hooks.clear();
        self.hook_count.store(0, Ordering::Release);
    }

    /// Frames ended so far.
    pub fn frames(&self) -> u64 {
        self.frames.load(Ordering::Relaxed)
    }

    pub fn last_report(&self) -> Option<FrameReport> {
        locked(&self.state).last
    }

    /// Slow frames seen so far.
    pub fn slow_frames(&self) -> u64 {
        locked(&self.state).slow_frames
    }

    /// Per stage, an exponential moving average over recent frames, in milliseconds.
    pub fn smoothed_stage_ms(&self) -> [f64; FrameStage::COUNT] {
        locked(&self.state).smoothed_ms
    }

    /// First thing in a frame.
    pub fn begin_frame(&self) {
        if !self.is_enabled() {
            return;
        }
        for stage in &self.stage_ns {
            stage.store(0, Ordering::Relaxed);
        }
        self.begun.store(self.clock.ticks(), Ordering::Release);
        self.render.set_state(LoopState::Working);
    }

    /// Whether a frame is open, so stages are being timed.
    pub fn in_frame(&self) -> bool {
        self.begun.load(Ordering::Relaxed) != 0
    }

    /// Times a stage until the guard is dropped. Inert outside a frame.
    pub fn stage(&self, stage: FrameStage) -> StageGuard<'_> {
        StageGuard {
            profiler: self,
            stage,
            started: self.in_frame().then(Instant::now),
        }
    }

    /// Times a closure as a stage.
    pub fn time<R>(&self, stage: FrameStage, work: impl FnOnce() -> R) -> R {
        let _guard = self.stage(stage);
        work()
    }

    /// Adds time the host measured itself to a stage, for work timed somewhere the guard does not reach.
    pub fn add_stage_time(&self, stage: FrameStage, spent: Duration) {
        if self.in_frame() {
            self.stage_ns[stage.index()].fetch_add(nanos_of(spent), Ordering::Relaxed);
        }
    }

    /// Last thing in a frame. Returns the report, `None` if no frame was open or profiling is off.
    pub fn end_frame(&self) -> Option<FrameReport> {
        self.end_frame_with(None)
    }

    /// [`FrameProfiler::end_frame`] with the bytes the host measured as allocated during the frame.
    pub fn end_frame_with(&self, allocated_bytes: Option<i64>) -> Option<FrameReport> {
        let begun = self.begun.swap(0, Ordering::AcqRel);
        if begun == 0 {
            return None;
        }
        let now = self.clock.ticks();
        let total_ns = now.saturating_sub(begun).max(0) as f64;
        let last_begin = self.last_begin.swap(begun, Ordering::AcqRel);
        let last_end = self.last_end.swap(now, Ordering::AcqRel);
        let gap_ns = if last_end == 0 {
            0.0
        } else {
            begun.saturating_sub(last_end).max(0) as f64
        };
        let since_ns = if last_begin == 0 {
            0.0
        } else {
            begun.saturating_sub(last_begin).max(0) as f64
        };

        let mut stage_ms = [0.0; FrameStage::COUNT];
        for (ms, ns) in stage_ms.iter_mut().zip(&self.stage_ns) {
            *ms = ns.load(Ordering::Relaxed) as f64 / 1e6;
        }
        let present_ns = stage_ms[FrameStage::Present.index()] * 1e6;
        let cpu_ns = (total_ns - present_ns).max(0.0);
        let report = FrameReport {
            frame: self.frames.fetch_add(1, Ordering::Relaxed) + 1,
            total_ms: total_ns / 1e6,
            cpu_ms: cpu_ns / 1e6,
            wait_ms: (gap_ns + present_ns) / 1e6,
            since_last_ms: since_ns / 1e6,
            interval_ms: if last_end == 0 { 0.0 } else { (gap_ns + total_ns) / 1e6 },
            stage_ms,
            allocated_bytes,
        };

        self.render.record_with(
            cpu_ns / 1e9,
            (gap_ns + present_ns) / 1e9,
            since_ns / 1e9,
            1,
            allocated_bytes,
        );
        self.render.set_state(LoopState::Sleeping);

        let threshold = self.slow_frame_ms();
        let mut slow = threshold > 0.0 && report.cpu_ms >= threshold;
        let mut log_line = None;
        let hooks = {
            let mut state = locked(&self.state);
            for (smooth, ms) in state.smoothed_ms.iter_mut().zip(report.stage_ms) {
                *smooth = if report.frame == 1 {
                    ms
                } else {
                    *smooth + (ms - *smooth) * Self::SMOOTHING
                };
            }
            state.last = Some(report);
            let usual = state.usual_ms;
            slow |= threshold > 0.0
                && self.steady.load(Ordering::Relaxed)
                && usual > 0.0
                && report.interval_ms >= threshold.max(usual * Self::LATE);
            state.usual_ms = if usual > 0.0 {
                usual + (report.interval_ms - usual) * Self::SMOOTHING
            } else {
                report.interval_ms
            };
            let told = std::mem::take(&mut state.told);
            if slow {
                state.slow_frames += 1;
                let now = Instant::now();
                let due = state
                    .slow_logged_at
                    .is_none_or(|at| now.saturating_duration_since(at) >= Self::SLOW_LOG_INTERVAL);
                if due {
                    log_line = Some(Self::slow_line(&report, usual, &told, state.slow_suppressed));
                    state.slow_logged_at = Some(now);
                    state.slow_suppressed = 0;
                } else {
                    state.slow_suppressed += 1;
                }
            }
            if self.hook_count.load(Ordering::Acquire) > 0 {
                state.hooks.clone()
            } else {
                Vec::new()
            }
        };
        if let Some(line) = log_line {
            logging::write(LogLevel::Info, "horizon::slow", format_args!("{line}"));
        }
        for hook in &hooks {
            hook.on_frame(&report);
            if slow {
                hook.on_slow_frame(&report, threshold);
            }
        }
        Some(report)
    }

    fn slow_line(report: &FrameReport, usual: f64, told: &str, suppressed: u64) -> String {
        let mut stages: Vec<(FrameStage, f64)> = FrameStage::ALL
            .iter()
            .filter(|s| **s != FrameStage::Present)
            .map(|s| (*s, report.stage(*s)))
            .filter(|(_, ms)| *ms >= 0.05)
            .collect();
        stages.sort_by(|a, b| b.1.total_cmp(&a.1));
        let mut line = format!(
            "[Slow] frame {} took {:.1} ms of CPU",
            report.frame, report.cpu_ms
        );
        if !stages.is_empty() {
            line.push_str(" (");
            for (i, (stage, ms)) in stages.iter().enumerate() {
                if i > 0 {
                    line.push_str(", ");
                }
                let _ = write!(line, "{} {:.1}", stage.name(), ms);
            }
            let unattributed = report.unattributed_ms();
            if unattributed >= 0.5 {
                let _ = write!(line, ", untimed {unattributed:.1}");
            }
            line.push(')');
        }
        line.push('.');
        if report.interval_ms > 0.0 {
            let _ = write!(
                line,
                " It came {:.1} ms after the last one, where {usual:.1} is usual, and waited for {:.1}.",
                report.interval_ms, report.wait_ms
            );
        }
        if !told.is_empty() {
            line.push(' ');
            line.push_str(told);
        }
        if suppressed > 0 {
            let _ = write!(line, " {suppressed} more slow frames were not logged.");
        }
        line
    }
}

impl std::fmt::Debug for FrameProfiler {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("FrameProfiler")
            .field("enabled", &self.is_enabled())
            .field("frames", &self.frames())
            .finish_non_exhaustive()
    }
}

/// See [`FrameProfiler::stage`].
#[must_use = "a StageGuard times until it is dropped"]
pub struct StageGuard<'a> {
    profiler: &'a FrameProfiler,
    stage: FrameStage,
    started: Option<Instant>,
}

impl Drop for StageGuard<'_> {
    fn drop(&mut self) {
        if let Some(started) = self.started {
            self.profiler.add_stage_time(
                self.stage,
                Instant::now().saturating_duration_since(started),
            );
        }
    }
}

// ---------------------------------------------------------------------------------------------------------------
// Supplied statistics
// ---------------------------------------------------------------------------------------------------------------

/// A GPU pass, or a scope inside one, as the host measured it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct GpuPass {
    pub name: String,
    pub milliseconds: f64,
    pub depth: u32,
    /// How many GPU scopes were merged into this row.
    pub count: u32,
}

/// What the host knows about the GPU. Every figure is optional, only what was measured is `Some`.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct GpuStats {
    pub frame_ms: Option<f64>,
    pub passes: Vec<GpuPass>,
    pub memory_bytes: Option<u64>,
    pub textures: Option<u32>,
    pub buffers: Option<u32>,
    pub pipelines: Option<u32>,
}

/// What a frame submitted, from the renderer's own counters.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct FrameCounters {
    pub draw_calls: u32,
    pub instances: u32,
    pub triangles: u32,
    pub upload_bytes: u64,
}

/// Heap and allocation figures from a host that tracks them.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct AllocationStats {
    pub heap_bytes: Option<u64>,
    pub allocated_per_second: Option<f64>,
    pub allocation_count: Option<u64>,
}

/// Who allocated what, as fed in by a host that can attribute it (a tracking allocator in a crate that allows
/// `unsafe`, or a scene that measures its own buffers). Bounded: past [`AllocationLog::MOST_OWNERS`] distinct
/// (thread, owner) pairs the rest are counted under `(other)`. The C# `AllocationLog` listened to the runtime's GC
/// events, which Rust has none of, so only its exact "in whose update" half exists here.
pub struct AllocationLog {
    inner: Mutex<AllocationInner>,
}

struct AllocationInner {
    since: Instant,
    owners: HashMap<(String, String), u64>,
}

impl AllocationLog {
    pub const MOST_OWNERS: usize = 512;

    pub fn new() -> Self {
        Self {
            inner: Mutex::new(AllocationInner {
                since: Instant::now(),
                owners: HashMap::new(),
            }),
        }
    }

    /// Notes that `owner` (a system, a scene, a component type) allocated `bytes` on `thread`.
    pub fn record(&self, thread: &str, owner: &str, bytes: u64) {
        let mut inner = locked(&self.inner);
        let key = (thread.to_owned(), owner.to_owned());
        if inner.owners.len() >= Self::MOST_OWNERS && !inner.owners.contains_key(&key) {
            let other = (thread.to_owned(), "(other)".to_owned());
            let entry = inner.owners.entry(other).or_insert(0);
            *entry = entry.saturating_add(bytes);
        } else {
            let entry = inner.owners.entry(key).or_insert(0);
            *entry = entry.saturating_add(bytes);
        }
    }

    /// What was recorded since the last report, so much a second per thread and the owners most of it went to.
    /// Starts counting again.
    pub fn report(&self, top_owners: usize) -> String {
        let (owners, seconds) = {
            let mut inner = locked(&self.inner);
            let now = Instant::now();
            let seconds = now
                .saturating_duration_since(inner.since)
                .as_secs_f64()
                .max(0.001);
            inner.since = now;
            (std::mem::take(&mut inner.owners), seconds)
        };
        if owners.is_empty() {
            return "No allocations recorded.".to_owned();
        }
        let mut by_thread: BTreeMap<String, Vec<(String, u64)>> = BTreeMap::new();
        for ((thread, owner), bytes) in owners {
            by_thread.entry(thread).or_default().push((owner, bytes));
        }
        let mut threads: Vec<(String, u64, Vec<(String, u64)>)> = by_thread
            .into_iter()
            .map(|(thread, owners)| {
                let total = owners.iter().map(|(_, b)| *b).sum();
                (thread, total, owners)
            })
            .collect();
        threads.sort_by_key(|(_, total, _)| std::cmp::Reverse(*total));
        let mut text = String::from("Allocating (recorded, to the byte):");
        for (thread, total, mut owners) in threads {
            owners.sort_by_key(|(_, b)| std::cmp::Reverse(*b));
            let _ = write!(
                text,
                " {thread} {:.1} KB/s [",
                total as f64 / seconds / 1024.0
            );
            for (i, (owner, bytes)) in owners.iter().take(top_owners.max(1)).enumerate() {
                if i > 0 {
                    text.push_str(", ");
                }
                let _ = write!(text, "{owner} {:.1}", *bytes as f64 / seconds / 1024.0);
            }
            text.push(']');
        }
        text
    }
}

impl Default for AllocationLog {
    fn default() -> Self {
        Self::new()
    }
}

// ---------------------------------------------------------------------------------------------------------------
// The hub
// ---------------------------------------------------------------------------------------------------------------

/// Which of the loops a host feeds from outside the profiler.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LoopKind {
    Simulation,
    Logic,
    Physics,
}

enum LoopSource {
    None,
    Live(Arc<LoopStatistics>),
    Published(Box<LoopSnapshot>),
}

impl LoopSource {
    fn snapshot(&self) -> Option<LoopSnapshot> {
        match self {
            Self::None => None,
            Self::Live(stats) => Some(stats.snapshot()),
            Self::Published(snapshot) => Some((**snapshot).clone()),
        }
    }
}

struct HubState {
    simulation: LoopSource,
    logic: LoopSource,
    physics: LoopSource,
    gpu: Option<(Instant, GpuStats)>,
    counters: Option<(Instant, FrameCounters)>,
    allocation: Option<(Instant, AllocationStats)>,
    scheduler: Option<Weak<WorkScheduler>>,
    last_publish: Option<Instant>,
}

/// One consistent picture of the engine for an overlay or a log line, see [`EngineDiagnostics::snapshot`].
#[derive(Clone, Debug)]
pub struct DiagnosticsSnapshot {
    pub uptime: Duration,
    pub profiling: bool,
    /// Frames ended so far.
    pub frames: u64,
    /// `None` until a frame was ended.
    pub render: Option<LoopSnapshot>,
    pub simulation: Option<LoopSnapshot>,
    pub logic: Option<LoopSnapshot>,
    pub physics: Option<LoopSnapshot>,
    pub last_frame: Option<FrameReport>,
    /// Smoothed time per [`FrameStage`] in milliseconds, all zero until a frame was ended.
    pub stage_ms: [f64; FrameStage::COUNT],
    pub slow_frames: u64,
    /// The next four are `Some` only while the host keeps supplying them.
    pub counters: Option<FrameCounters>,
    pub gpu: Option<GpuStats>,
    pub allocation: Option<AllocationStats>,
    pub work: Option<WorkSchedulerStats>,
    pub log: LoggerStats,
}

/// The hub a host owns and wires: it owns the [`FrameProfiler`], collects the loops that run elsewhere, the stats
/// the host supplies and the work scheduler, and hands the overlay one [`DiagnosticsSnapshot`] at a time.
pub struct EngineDiagnostics {
    /// The frame hooks, see the module documentation.
    pub frames: FrameProfiler,
    started: Instant,
    state: Mutex<HubState>,
}

impl EngineDiagnostics {
    /// Supplied stats older than this are no longer shown: the host stopped supplying them, and an old number
    /// presented as current is a made up one.
    pub const SUPPLY_STALE: Duration = Duration::from_secs(2);
    /// [`EngineDiagnostics::publish_simulation`] ignores calls closer together than this.
    pub const MIN_PUBLISH_INTERVAL: Duration = Duration::from_millis(50);

    pub fn new(target_fps: f64) -> Self {
        Self::with_profiler(FrameProfiler::new(target_fps))
    }

    pub fn with_profiler(frames: FrameProfiler) -> Self {
        Self {
            frames,
            started: Instant::now(),
            state: Mutex::new(HubState {
                simulation: LoopSource::None,
                logic: LoopSource::None,
                physics: LoopSource::None,
                gpu: None,
                counters: None,
                allocation: None,
                scheduler: None,
                last_publish: None,
            }),
        }
    }

    /// Reads a loop that lives behind an `Arc` the host shares (a render thread's statistics, say).
    pub fn set_loop(&self, kind: LoopKind, stats: Arc<LoopStatistics>) {
        let mut state = locked(&self.state);
        let slot = match kind {
            LoopKind::Simulation => &mut state.simulation,
            LoopKind::Logic => &mut state.logic,
            LoopKind::Physics => &mut state.physics,
        };
        *slot = LoopSource::Live(stats);
    }

    /// Copies the statistics of a [`SimulationLoop`] out, from its own thread. [`SimulationLoop`] owns its statistics
    /// by value, so the loop's thread publishes a snapshot and the overlay's thread reads it. Ignored (returns
    /// `false`) if the last one was less than [`EngineDiagnostics::MIN_PUBLISH_INTERVAL`] ago, so calling it every
    /// tick is fine.
    pub fn publish_simulation<H: SimulationHost>(&self, sim: &SimulationLoop<H>) -> bool {
        {
            let mut state = locked(&self.state);
            let now = Instant::now();
            if state
                .last_publish
                .is_some_and(|at| now.saturating_duration_since(at) < Self::MIN_PUBLISH_INTERVAL)
            {
                return false;
            }
            state.last_publish = Some(now);
        }
        // The loop's own locks are taken outside the hub's.
        let ticks = Box::new(sim.ticks.snapshot());
        let logic = Box::new(sim.logic.snapshot());
        let physics = Box::new(sim.physics.snapshot());
        let mut state = locked(&self.state);
        state.simulation = LoopSource::Published(ticks);
        state.logic = LoopSource::Published(logic);
        state.physics = LoopSource::Published(physics);
        true
    }

    /// Shows the scheduler's counters. Held weakly.
    pub fn attach_scheduler(&self, scheduler: &Arc<WorkScheduler>) {
        locked(&self.state).scheduler = Some(Arc::downgrade(scheduler));
    }

    /// GPU figures the host measured (timestamp queries, allocator reports).
    pub fn supply_gpu(&self, stats: GpuStats) {
        locked(&self.state).gpu = Some((Instant::now(), stats));
    }

    /// What the renderer says the last frame submitted.
    pub fn supply_counters(&self, counters: FrameCounters) {
        locked(&self.state).counters = Some((Instant::now(), counters));
    }

    /// Heap and allocation figures from a host that tracks them.
    pub fn supply_allocation(&self, stats: AllocationStats) {
        locked(&self.state).allocation = Some((Instant::now(), stats));
    }

    /// Everything, copied out. Takes the hub's lock once and each loop's lock once.
    pub fn snapshot(&self) -> DiagnosticsSnapshot {
        let frames = self.frames.frames();
        let (simulation, logic, physics, gpu, counters, allocation, scheduler) = {
            let state = locked(&self.state);
            let now = Instant::now();
            let fresh = |at: Instant| now.saturating_duration_since(at) <= Self::SUPPLY_STALE;
            (
                state.simulation.snapshot(),
                state.logic.snapshot(),
                state.physics.snapshot(),
                state
                    .gpu
                    .as_ref()
                    .filter(|(at, _)| fresh(*at))
                    .map(|(_, v)| v.clone()),
                state.counters.filter(|(at, _)| fresh(*at)).map(|(_, v)| v),
                state
                    .allocation
                    .filter(|(at, _)| fresh(*at))
                    .map(|(_, v)| v),
                state.scheduler.as_ref().and_then(Weak::upgrade),
            )
        };
        DiagnosticsSnapshot {
            uptime: Instant::now().saturating_duration_since(self.started),
            profiling: self.frames.is_enabled(),
            frames,
            render: (frames > 0).then(|| self.frames.render_loop().snapshot()),
            simulation,
            logic,
            physics,
            last_frame: self.frames.last_report(),
            stage_ms: self.frames.smoothed_stage_ms(),
            slow_frames: self.frames.slow_frames(),
            counters,
            gpu,
            allocation,
            work: scheduler.map(|s| s.stats()),
            log: logging::logger().stats(),
        }
    }
}

impl std::fmt::Debug for EngineDiagnostics {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("EngineDiagnostics")
            .field("frames", &self.frames)
            .finish_non_exhaustive()
    }
}
