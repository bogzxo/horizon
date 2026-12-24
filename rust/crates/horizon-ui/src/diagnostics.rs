use std::collections::{BTreeMap, VecDeque};

use glam::Vec2;
use horizon_core::diagnostics::{DiagnosticsSnapshot, EngineDiagnostics, FrameStage};
use horizon_core::threading::{
    LoopSlice, LoopSnapshot, LoopState, LoopStatistics, WorkSchedulerStats,
};
use horizon_core::{Color, Rect};
use horizon_graphics::{Canvas, Font, RenderStats};
use horizon_input::{Event, InputEvent, Key, MouseButton, Phase};

use crate::{EventCtx, Paint, Widget};

mod face;

pub use face::PerformanceFace;

fn clamp01(v: f32) -> f32 {
    v.clamp(0.0, 1.0)
}
fn lerp(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}
fn mix(a: Color, b: Color, t: f32) -> Color {
    let t = clamp01(t);
    Color::rgba(
        lerp(a.r, b.r, t),
        lerp(a.g, b.g, t),
        lerp(a.b, b.b, t),
        lerp(a.a, b.a, t),
    )
}
fn with_a(c: Color, a: f32) -> Color {
    Color::rgba(c.r, c.g, c.b, clamp01(a))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum PerformanceDetail {
    Off,
    #[default]
    Compact,
    Full,
}
impl PerformanceDetail {
    pub fn next(self) -> Self {
        match self {
            Self::Off => Self::Compact,
            Self::Compact => Self::Full,
            Self::Full => Self::Off,
        }
    }
    pub fn is_visible(self) -> bool {
        !matches!(self, Self::Off)
    }
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct GpuPassTiming {
    pub name: String,
    pub milliseconds: f64,
    pub depth: u32,
    /// Number of GPU scopes merged into this row.
    pub count: u32,
}

/// Caller-supplied live diagnostics data. Borrowed/owned values are copied into the overlay sample.
///
/// Figures the host did not measure are shown as `n/a`: a GPU time, GPU memory/object counts, heap and allocation
/// figures count as supplied only when non-zero here (use [`DiagnosticsInput::from_snapshot`] to carry real
/// `Option`s from the engine). The `gc_*` fields are .NET garbage collector counts, kept for API compatibility,
/// there is no collector in Rust and the overlay no longer draws them.
#[derive(Debug, Clone, Default)]
pub struct DiagnosticsInput {
    pub render: Option<LoopStatsSnapshot>,
    pub simulation: Option<LoopStatsSnapshot>,
    pub logic: Option<LoopStatsSnapshot>,
    pub physics: Option<LoopStatsSnapshot>,
    pub render_stats: RenderStats,
    pub gpu_frame_ms: f64,
    pub gpu_passes: Vec<GpuPassTiming>,
    pub gpu_memory_bytes: u64,
    pub textures: u32,
    pub buffers: u32,
    pub pipelines: u32,
    pub heap_bytes: u64,
    pub allocated_bytes_per_sec: f64,
    pub gc_small: u32,
    pub gc_mid: u32,
    pub gc_big: u32,
    /// What the engine measured, when the input comes from an [`EngineDiagnostics`]. Overrides the fields above
    /// that it covers, and says exactly which of them were supplied.
    pub engine: Option<DiagnosticsSnapshot>,
}

impl DiagnosticsInput {
    /// The real engine state of `snapshot`, with `render_stats` taken from the renderer when the host has no
    /// [`horizon_core::diagnostics::FrameCounters`] to supply.
    pub fn from_snapshot(snapshot: DiagnosticsSnapshot) -> Self {
        Self {
            render: snapshot.render.as_ref().map(LoopStatsSnapshot::from),
            simulation: snapshot.simulation.as_ref().map(LoopStatsSnapshot::from),
            logic: snapshot.logic.as_ref().map(LoopStatsSnapshot::from),
            physics: snapshot.physics.as_ref().map(LoopStatsSnapshot::from),
            engine: Some(snapshot),
            ..Self::default()
        }
    }
}

#[derive(Debug, Clone)]
pub struct LoopStatsSnapshot {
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
    /// Bytes per second, 0 when `allocation_tracked` is false.
    pub allocated_per_second: f64,
    /// Whether anybody measured the loop's allocations. False means `allocated_per_second` is not a measurement.
    pub allocation_tracked: bool,
    /// The valid slices, oldest first: `timeline_count` is always how many of `timeline` are real.
    pub timeline: Vec<LoopSlice>,
    pub timeline_count: usize,
    /// 99th percentile, mean of the worst 1% and stutter count from the loop's own turn history, when known.
    pub exact_instability: Option<(f64, f64, i32)>,
}

impl Default for LoopStatsSnapshot {
    fn default() -> Self {
        Self {
            name: String::new(),
            state: LoopState::Stopped,
            rate: 0.0,
            target_rate: 0.0,
            work_ms: 0.0,
            peak_work_ms: 0.0,
            jitter_ms: 0.0,
            load: 0.0,
            wait_ms: 0.0,
            late_turns: 0,
            dropped_turns: 0,
            allocated_per_second: 0.0,
            allocation_tracked: false,
            timeline: Vec::new(),
            timeline_count: 0,
            exact_instability: None,
        }
    }
}

impl From<&LoopSnapshot> for LoopStatsSnapshot {
    fn from(s: &LoopSnapshot) -> Self {
        Self {
            name: s.name.clone(),
            state: s.state,
            rate: s.rate,
            target_rate: s.target_rate,
            work_ms: s.work_ms,
            peak_work_ms: s.peak_work_ms,
            jitter_ms: s.jitter_ms,
            load: s.load,
            wait_ms: s.wait_ms,
            late_turns: s.late_turns,
            dropped_turns: s.dropped_turns,
            allocated_per_second: s.allocated_per_second.unwrap_or(0.0),
            allocation_tracked: s.allocated_per_second.is_some(),
            timeline_count: s.timeline.len(),
            timeline: s.timeline.clone(),
            exact_instability: Some((s.p99_ms, s.worst_1pct_ms, s.stutters)),
        }
    }
}

impl LoopStatsSnapshot {
    /// One lock of the loop's statistics, the timeline holds only slices that were recorded.
    pub fn from_stats(stats: &LoopStatistics) -> Self {
        Self::from(&stats.snapshot())
    }

    pub fn budget_ms(&self) -> f64 {
        if self.target_rate > 0.0 {
            1000.0 / self.target_rate
        } else {
            0.0
        }
    }

    pub fn instability(&self, budget_ms: f64) -> (f64, f64, i32) {
        if let Some(exact) = self.exact_instability {
            return exact;
        }
        // Without the loop's turn history: percentile-99 and worst-1% over the timeline's work/gap values.
        let mut vals: Vec<f32> = self
            .timeline
            .iter()
            .take(self.timeline_count)
            .map(|s| s.work_ms.max(s.gap_ms))
            .filter(|v| *v > 0.0)
            .collect();
        if vals.is_empty() {
            return (0.0, 0.0, 0);
        }
        vals.sort_by(|a, b| a.total_cmp(b));
        let p99 = vals[((vals.len() - 1) as f32 * 0.99) as usize] as f64;
        let worst_n = (vals.len() / 100).max(1);
        let worst = vals[vals.len() - worst_n..]
            .iter()
            .map(|v| *v as f64)
            .sum::<f64>()
            / worst_n as f64;
        let stutters = vals
            .iter()
            .filter(|v| budget_ms > 0.0 && (**v as f64) > budget_ms * 2.0)
            .count() as i32;
        (p99, worst, stutters)
    }
}

#[derive(Debug, Clone, Default)]
pub struct FrameBudget {
    pub target_ms: f64,
    pub cpu_ms: f64,
    pub gpu_ms: f64,
}
impl FrameBudget {
    pub fn over_budget(&self) -> bool {
        self.target_ms > 0.0 && (self.cpu_ms.max(self.gpu_ms) > self.target_ms)
    }
}

#[derive(Debug, Clone, Default)]
pub struct UiPaintEntry {
    pub name: String,
    pub total_ms: f64,
    pub calls: u64,
}
#[derive(Debug, Clone, Default)]
pub struct UiPaintProfile {
    on: bool,
    entries: BTreeMap<String, UiPaintEntry>,
    ticks: u64,
}
impl UiPaintProfile {
    pub fn new() -> Self {
        Self::default()
    }
    pub fn set_enabled(&mut self, on: bool) {
        self.on = on;
    }
    pub fn enabled(&self) -> bool {
        self.on
    }
    pub fn reset(&mut self) {
        self.entries.clear();
        self.ticks = 0;
    }
    pub fn begin_tick(&mut self) {
        if self.on {
            self.ticks += 1;
        }
    }
    pub fn record(&mut self, name: impl Into<String>, ms: f64) {
        if !self.on {
            return;
        }
        let name = name.into();
        let e = self.entries.entry(name.clone()).or_insert(UiPaintEntry {
            name,
            total_ms: 0.0,
            calls: 0,
        });
        e.total_ms += ms.max(0.0);
        e.calls += 1;
    }
    pub fn slowest(&self, limit: usize) -> Vec<UiPaintEntry> {
        let mut v: Vec<_> = self.entries.values().cloned().collect();
        v.sort_by(|a, b| b.total_ms.total_cmp(&a.total_ms));
        v.truncate(limit);
        v
    }
    pub fn ticks(&self) -> u64 {
        self.ticks
    }
}

/// What one loop measured about itself, the numbers the `performance_*.hor` faces write into their lines. A loop
/// nobody supplied is `None` in [`Sample`], never a row of zeros.
#[derive(Debug, Clone, Copy)]
struct LoopFigures {
    state: LoopState,
    rate: f64,
    target_rate: f64,
    work_ms: f64,
    peak_work_ms: f64,
    jitter_ms: f64,
    load: f64,
    wait_ms: f64,
    late_turns: i64,
    dropped_turns: i64,
    /// Bytes per second, `None` when nobody measured the loop's allocations.
    allocated_per_second: Option<f64>,
}

impl LoopFigures {
    fn of(stats: &LoopStatsSnapshot) -> Self {
        Self {
            state: stats.state,
            rate: stats.rate,
            target_rate: stats.target_rate,
            work_ms: stats.work_ms,
            peak_work_ms: stats.peak_work_ms,
            jitter_ms: stats.jitter_ms,
            load: stats.load,
            wait_ms: stats.wait_ms,
            late_turns: stats.late_turns,
            dropped_turns: stats.dropped_turns,
            allocated_per_second: stats
                .allocation_tracked
                .then_some(stats.allocated_per_second),
        }
    }
}

const HISTORY: usize = 240;
const MAX_PASSES: usize = 32;
const MAX_PROFILE_ROWS: usize = 8;

#[derive(Debug, Clone)]
struct Sample {
    fps: f64,
    frame_ms: f64,
    frame_budget_ms: f64,
    render_state: LoopState,
    sim_rate: f64,
    sim_ms: f64,
    sim_budget_ms: f64,
    sim_late: i64,
    sim_dropped: i64,
    gpu_frame_ms: f64,
    render_stats: RenderStats,
    gpu_memory_bytes: u64,
    textures: u32,
    buffers: u32,
    pipelines: u32,
    heap_bytes: u64,
    alloc_per_sec: f64,
    passes: Vec<GpuPassTiming>,
    frame_timeline: Vec<LoopSlice>,
    frame_timeline_count: usize,
    tick_timeline: Vec<LoopSlice>,
    tick_timeline_count: usize,
    p99_ms: f64,
    worst_pct_ms: f64,
    stutters: i32,
    // What was really supplied. Anything false is drawn as n/a, never as a zero.
    gpu_supplied: bool,
    counters_supplied: bool,
    memory_supplied: bool,
    heap_supplied: bool,
    alloc_supplied: bool,
    stage_ms: Option<[f64; FrameStage::COUNT]>,
    work: Option<WorkSchedulerStats>,
    log_dropped: u64,
    slow_frames: u64,
    /// The loops as they measured themselves. `None` is a loop nobody supplied.
    render: Option<LoopFigures>,
    simulation: Option<LoopFigures>,
    logic: Option<LoopFigures>,
    physics: Option<LoopFigures>,
}

impl Default for Sample {
    fn default() -> Self {
        Self {
            fps: 0.0,
            frame_ms: 0.0,
            frame_budget_ms: 0.0,
            render_state: LoopState::Stopped,
            sim_rate: 0.0,
            sim_ms: 0.0,
            sim_budget_ms: 0.0,
            sim_late: 0,
            sim_dropped: 0,
            gpu_frame_ms: 0.0,
            render_stats: RenderStats::default(),
            gpu_memory_bytes: 0,
            textures: 0,
            buffers: 0,
            pipelines: 0,
            heap_bytes: 0,
            alloc_per_sec: 0.0,
            passes: Vec::new(),
            frame_timeline: Vec::new(),
            frame_timeline_count: 0,
            tick_timeline: Vec::new(),
            tick_timeline_count: 0,
            p99_ms: 0.0,
            worst_pct_ms: 0.0,
            stutters: 0,
            gpu_supplied: false,
            counters_supplied: false,
            memory_supplied: false,
            heap_supplied: false,
            alloc_supplied: false,
            stage_ms: None,
            work: None,
            log_dropped: 0,
            slow_frames: 0,
            render: None,
            simulation: None,
            logic: None,
            physics: None,
        }
    }
}

impl Sample {
    fn from_input(input: &DiagnosticsInput) -> Self {
        let mut sample = Self::from_legacy_input(input);
        if let Some(engine) = &input.engine {
            sample.apply_engine(engine);
        }
        sample
    }

    /// What the engine measured and supplied. The values the host did not supply stay unsupplied.
    fn apply_engine(&mut self, engine: &DiagnosticsSnapshot) {
        self.gpu_supplied = false;
        self.counters_supplied = false;
        self.memory_supplied = false;
        self.heap_supplied = false;
        self.alloc_supplied = false;
        self.gpu_frame_ms = 0.0;
        self.passes.clear();
        self.gpu_memory_bytes = 0;
        self.textures = 0;
        self.buffers = 0;
        self.pipelines = 0;
        self.heap_bytes = 0;
        self.alloc_per_sec = 0.0;
        if let Some(gpu) = &engine.gpu {
            if let Some(ms) = gpu.frame_ms {
                self.gpu_frame_ms = ms;
                self.gpu_supplied = true;
            }
            self.passes = gpu
                .passes
                .iter()
                .take(MAX_PASSES)
                .map(|p| GpuPassTiming {
                    name: p.name.clone(),
                    milliseconds: p.milliseconds,
                    depth: p.depth,
                    count: p.count,
                })
                .collect();
            if let Some(bytes) = gpu.memory_bytes {
                self.gpu_memory_bytes = bytes;
                self.memory_supplied = true;
            }
            self.textures = gpu.textures.unwrap_or(0);
            self.buffers = gpu.buffers.unwrap_or(0);
            self.pipelines = gpu.pipelines.unwrap_or(0);
        }
        if let Some(c) = &engine.counters {
            self.render_stats = RenderStats {
                draw_calls: c.draw_calls,
                instances: c.instances,
                triangles: c.triangles,
                upload_bytes: c.upload_bytes,
            };
            self.counters_supplied = true;
        }
        if let Some(a) = &engine.allocation {
            if let Some(bytes) = a.heap_bytes {
                self.heap_bytes = bytes;
                self.heap_supplied = true;
            }
            if let Some(rate) = a.allocated_per_second {
                self.alloc_per_sec = rate;
                self.alloc_supplied = true;
            }
        }
        // The engine's own frame CPU time is what it measured for the frame, prefer it over the loop's average
        // only when there is no render loop to read.
        if engine.render.is_none() {
            if let Some(last) = &engine.last_frame {
                self.frame_ms = last.cpu_ms;
            }
        }
        if engine.frames > 0 {
            self.stage_ms = Some(engine.stage_ms);
        }
        self.work = engine.work;
        self.log_dropped = engine.log.dropped;
        self.slow_frames = engine.slow_frames;
    }

    fn from_legacy_input(input: &DiagnosticsInput) -> Self {
        let (p99_ms, worst_pct_ms, stutters) = input
            .render
            .as_ref()
            .map(|r| {
                let budget = r.budget_ms();
                // Use a local approximation from timeline when LoopStatistics::instability isn't directly available from snapshot.
                r.instability(budget)
            })
            .unwrap_or_default();
        let mut passes = input.gpu_passes.clone();
        if passes.len() > MAX_PASSES {
            passes.truncate(MAX_PASSES);
        }
        let (frame_timeline, frame_timeline_count) = input
            .render
            .as_ref()
            .map(|r| (r.timeline.clone(), r.timeline_count))
            .unwrap_or_default();
        let (tick_timeline, tick_timeline_count) = input
            .simulation
            .as_ref()
            .map(|r| (r.timeline.clone(), r.timeline_count))
            .unwrap_or_default();
        Self {
            fps: input.render.as_ref().map(|r| r.rate).unwrap_or(0.0),
            frame_ms: input.render.as_ref().map(|r| r.work_ms).unwrap_or(0.0),
            frame_budget_ms: input.render.as_ref().map(|r| r.budget_ms()).unwrap_or(0.0),
            render_state: input
                .render
                .as_ref()
                .map(|r| r.state)
                .unwrap_or(LoopState::Stopped),
            sim_rate: input.simulation.as_ref().map(|r| r.rate).unwrap_or(0.0),
            sim_ms: input.simulation.as_ref().map(|r| r.work_ms).unwrap_or(0.0),
            sim_budget_ms: input
                .simulation
                .as_ref()
                .map(|r| r.budget_ms())
                .unwrap_or(0.0),
            sim_late: input.simulation.as_ref().map(|r| r.late_turns).unwrap_or(0),
            sim_dropped: input
                .simulation
                .as_ref()
                .map(|r| r.dropped_turns)
                .unwrap_or(0),
            gpu_frame_ms: input.gpu_frame_ms,
            render_stats: input.render_stats,
            gpu_memory_bytes: input.gpu_memory_bytes,
            textures: input.textures,
            buffers: input.buffers,
            pipelines: input.pipelines,
            heap_bytes: input.heap_bytes,
            alloc_per_sec: input.allocated_bytes_per_sec,
            passes,
            frame_timeline,
            frame_timeline_count,
            tick_timeline,
            tick_timeline_count,
            p99_ms,
            worst_pct_ms,
            stutters,
            // The older inputs carry plain numbers, so zero is read as "not supplied".
            gpu_supplied: input.gpu_frame_ms > 0.0 || !input.gpu_passes.is_empty(),
            counters_supplied: input.render_stats != RenderStats::default(),
            memory_supplied: input.gpu_memory_bytes > 0
                || input.textures > 0
                || input.buffers > 0
                || input.pipelines > 0,
            heap_supplied: input.heap_bytes > 0,
            alloc_supplied: input.allocated_bytes_per_sec > 0.0,
            stage_ms: None,
            work: None,
            log_dropped: 0,
            slow_frames: 0,
            render: input.render.as_ref().map(LoopFigures::of),
            simulation: input.simulation.as_ref().map(LoopFigures::of),
            logic: input.logic.as_ref().map(LoopFigures::of),
            physics: input.physics.as_ref().map(LoopFigures::of),
        }
    }
}

#[derive(Debug, Clone)]
pub struct PerformanceOverlay {
    pub detail: PerformanceDetail,
    pub paused: bool,
    pub show_gpu_passes: bool,
    pass_swipe: horizon_input::SwipeSteps,
    pub toggle_key: Key,
    pub pause_key: Key,
    sample: Sample,
    frozen: Sample,
    frame_history: VecDeque<f32>,
    gpu_history: VecDeque<f32>,
    selected_pass: usize,
    ui_profile: UiPaintProfile,
}

impl Default for PerformanceOverlay {
    fn default() -> Self {
        Self::new()
    }
}

impl PerformanceOverlay {
    pub fn new() -> Self {
        Self {
            detail: PerformanceDetail::Compact,
            paused: false,
            show_gpu_passes: true,
            pass_swipe: horizon_input::SwipeSteps::default(),
            toggle_key: Key::F3,
            pause_key: Key::P,
            sample: Sample::default(),
            frozen: Sample::default(),
            frame_history: VecDeque::with_capacity(HISTORY),
            gpu_history: VecDeque::with_capacity(HISTORY),
            selected_pass: 0,
            ui_profile: UiPaintProfile::new(),
        }
    }

    pub fn ui_profile(&self) -> &UiPaintProfile {
        &self.ui_profile
    }
    pub fn ui_profile_mut(&mut self) -> &mut UiPaintProfile {
        &mut self.ui_profile
    }

    /// Update with live diagnostics. When paused, data is retained but display stays frozen.
    pub fn update(&mut self, input: &DiagnosticsInput) {
        self.sample = Sample::from_input(input);
        if !self.paused {
            self.frozen = self.sample.clone();
            push_bounded(&mut self.frame_history, self.sample.frame_ms as f32);
            if self.sample.gpu_supplied {
                push_bounded(&mut self.gpu_history, self.sample.gpu_frame_ms as f32);
            }
        }
        if self.selected_pass >= self.display().passes.len() && !self.display().passes.is_empty() {
            self.selected_pass = self.display().passes.len() - 1;
        }
    }

    /// Convenience for render/tick loop statistics.
    pub fn update_loops(
        &mut self,
        render: Option<&LoopStatistics>,
        simulation: Option<&LoopStatistics>,
        render_stats: RenderStats,
    ) {
        let mut input = DiagnosticsInput::default();
        input.render = render.map(LoopStatsSnapshot::from_stats);
        input.simulation = simulation.map(LoopStatsSnapshot::from_stats);
        input.render_stats = render_stats;
        self.update(&input);
    }

    /// Reads the engine's own diagnostics hub: real loop timing, frame stages, and whatever the host supplied
    /// (GPU, counters, allocation), with everything unsupplied drawn as `n/a`. Call once per frame or less.
    pub fn update_engine(&mut self, diagnostics: &EngineDiagnostics) {
        self.update_snapshot(diagnostics.snapshot());
    }

    /// [`PerformanceOverlay::update_engine`] for a snapshot taken elsewhere.
    pub fn update_snapshot(&mut self, snapshot: DiagnosticsSnapshot) {
        self.update(&DiagnosticsInput::from_snapshot(snapshot));
    }

    pub fn set_gpu_passes(&mut self, gpu_frame_ms: f64, passes: Vec<GpuPassTiming>) {
        self.sample.gpu_frame_ms = gpu_frame_ms;
        self.sample.gpu_supplied = gpu_frame_ms > 0.0 || !passes.is_empty();
        self.sample.passes = passes;
        if self.sample.passes.len() > MAX_PASSES {
            self.sample.passes.truncate(MAX_PASSES);
        }
        if !self.paused {
            self.frozen.gpu_frame_ms = self.sample.gpu_frame_ms;
            self.frozen.gpu_supplied = self.sample.gpu_supplied;
            self.frozen.passes = self.sample.passes.clone();
        }
    }

    pub fn set_memory(
        &mut self,
        gpu_memory_bytes: u64,
        textures: u32,
        buffers: u32,
        pipelines: u32,
        heap_bytes: u64,
        alloc_per_sec: f64,
    ) {
        self.sample.gpu_memory_bytes = gpu_memory_bytes;
        self.sample.textures = textures;
        self.sample.buffers = buffers;
        self.sample.pipelines = pipelines;
        self.sample.heap_bytes = heap_bytes;
        self.sample.alloc_per_sec = alloc_per_sec;
        self.sample.memory_supplied =
            gpu_memory_bytes > 0 || textures > 0 || buffers > 0 || pipelines > 0;
        self.sample.heap_supplied = heap_bytes > 0;
        self.sample.alloc_supplied = alloc_per_sec > 0.0;
        if !self.paused {
            self.frozen = self.sample.clone();
        }
    }

    fn display(&self) -> &Sample {
        if self.paused {
            &self.frozen
        } else {
            &self.sample
        }
    }

    fn toggle_detail(&mut self) {
        self.detail = self.detail.next();
    }
    fn toggle_pause(&mut self) {
        self.paused = !self.paused;
        if !self.paused {
            self.frozen = self.sample.clone();
        }
    }

    fn selected_pass(&self) -> Option<&GpuPassTiming> {
        self.display().passes.get(self.selected_pass)
    }

    fn health_color(&self, theme: &crate::Theme) -> Color {
        let s = self.display();
        let budget = if s.frame_budget_ms > 0.0 {
            s.frame_budget_ms
        } else {
            16.6667
        };
        let over = s.frame_ms.max(s.gpu_frame_ms) > budget * 1.25 || s.sim_dropped > 0;
        let warn = s.frame_ms.max(s.gpu_frame_ms) > budget || s.stutters > 0 || s.sim_late > 0;
        if over {
            Color::rgb8(230, 92, 92)
        } else if warn {
            Color::rgb8(240, 180, 80)
        } else {
            theme.accent
        }
    }

    fn format_bytes(bytes: u64) -> String {
        const KB: f64 = 1024.0;
        const MB: f64 = 1024.0 * 1024.0;
        const GB: f64 = 1024.0 * 1024.0 * 1024.0;
        let b = bytes as f64;
        if b >= GB {
            format!("{:.2} GB", b / GB)
        } else if b >= MB {
            format!("{:.1} MB", b / MB)
        } else if b >= KB {
            format!("{:.1} KB", b / KB)
        } else {
            format!("{} B", bytes)
        }
    }
}

fn push_bounded(buf: &mut VecDeque<f32>, v: f32) {
    if buf.len() == HISTORY {
        buf.pop_front();
    }
    buf.push_back(if v.is_finite() { v.max(0.0) } else { 0.0 });
}

fn draw_text_clamped(
    canvas: &mut Canvas,
    font: &Font,
    text: &str,
    pos: Vec2,
    size: f32,
    color: Color,
    max_w: f32,
) {
    if max_w <= 4.0 {
        return;
    }
    let mut s = text.to_string();
    if font.measure(&s, size).x > max_w {
        // simple truncation by chars
        let mut out = String::new();
        for ch in text.chars() {
            let mut next = out.clone();
            next.push(ch);
            if font.measure(&(next.clone() + "…"), size).x > max_w {
                break;
            }
            out = next;
        }
        out.push('…');
        s = out;
    }
    let _ = canvas.text(font, &s, pos, size, color);
}

fn draw_bar(canvas: &mut Canvas, rect: Rect, t: f32, color: Color, bg: Color) {
    canvas.rounded_rect(rect, 3.0, bg);
    let w = rect.width * clamp01(t);
    if w > 0.5 {
        canvas.rounded_rect(Rect::new(rect.x, rect.y, w, rect.height), 3.0, color);
    }
}

fn draw_graph(
    canvas: &mut Canvas,
    rect: Rect,
    values: &VecDeque<f32>,
    budget_ms: f32,
    accent: Color,
    muted: Color,
) {
    canvas.rounded_rect(rect, 4.0, with_a(muted, 0.12));
    canvas.stroke_rect(rect, 4.0, 1.0, with_a(muted, 0.35));
    if rect.width <= 4.0 || rect.height <= 4.0 {
        return;
    }
    let max_v = values
        .iter()
        .copied()
        .fold(budget_ms.max(1.0), f32::max)
        .max(1.0);
    let n = values.len().max(1);
    let step = rect.width / HISTORY as f32;
    // budget line
    if budget_ms > 0.0 {
        let y = rect.bottom() - (budget_ms / max_v).clamp(0.0, 1.0) * rect.height;
        canvas.line(
            Vec2::new(rect.x, y),
            Vec2::new(rect.right(), y),
            1.0,
            with_a(Color::rgb8(240, 180, 80), 0.7),
        );
    }
    let start = HISTORY.saturating_sub(n);
    for (i, v) in values.iter().enumerate() {
        let x = rect.x + (start + i) as f32 * step;
        let h = (v / max_v).clamp(0.0, 1.0) * (rect.height - 2.0);
        let y = rect.bottom() - 1.0 - h;
        let c = if budget_ms > 0.0 && *v > budget_ms * 1.25 {
            Color::rgb8(230, 92, 92)
        } else if budget_ms > 0.0 && *v > budget_ms {
            Color::rgb8(240, 180, 80)
        } else {
            accent
        };
        canvas.fill_rect(Rect::new(x, y, (step - 1.0).max(1.0), h.max(1.0)), c);
    }
}

fn draw_histogram(
    canvas: &mut Canvas,
    rect: Rect,
    values: &VecDeque<f32>,
    budget_ms: f32,
    accent: Color,
    muted: Color,
) {
    canvas.rounded_rect(rect, 4.0, with_a(muted, 0.10));
    canvas.stroke_rect(rect, 4.0, 1.0, with_a(muted, 0.35));
    if rect.width <= 4.0 || rect.height <= 4.0 {
        return;
    }
    let bins_n = 12usize;
    let mut bins = [0u32; 12];
    let max_ms = values
        .iter()
        .copied()
        .fold(budget_ms.max(16.0), f32::max)
        .max(1.0);
    for &v in values {
        let idx = ((v / max_ms).clamp(0.0, 0.999) * bins_n as f32) as usize;
        bins[idx.min(bins_n - 1)] += 1;
    }
    let peak = bins.iter().copied().max().unwrap_or(1).max(1);
    let bw = rect.width / bins_n as f32;
    for (i, b) in bins.iter().enumerate() {
        let h = (*b as f32 / peak as f32) * (rect.height - 2.0);
        let x = rect.x + i as f32 * bw;
        let y = rect.bottom() - 1.0 - h;
        let t = (i as f32 + 0.5) / bins_n as f32;
        let c = if t * max_ms > budget_ms * 1.25 {
            Color::rgb8(230, 92, 92)
        } else if t * max_ms > budget_ms {
            Color::rgb8(240, 180, 80)
        } else {
            accent
        };
        if h > 0.0 {
            canvas.fill_rect(Rect::new(x + 1.0, y, (bw - 2.0).max(1.0), h), c);
        }
    }
}

/// A time in milliseconds, or `n/a` when nobody supplied it.
fn ms_or_na(supplied: bool, ms: f64) -> String {
    if supplied {
        format!("{ms:5.2} ms")
    } else {
        "n/a".to_string()
    }
}

fn state_name(state: LoopState) -> &'static str {
    match state {
        LoopState::Stopped => "stopped",
        LoopState::Sleeping => "sleeping",
        LoopState::Blocked => "blocked",
        LoopState::Working => "working",
    }
}

impl Widget for PerformanceOverlay {
    fn measure(&self, _font: &Font, available: Vec2) -> Vec2 {
        match self.detail {
            PerformanceDetail::Off => Vec2::ZERO,
            PerformanceDetail::Compact => Vec2::new(280.0_f32.min(available.x.max(0.0)), 72.0),
            PerformanceDetail::Full => Vec2::new(
                560.0_f32.min(available.x.max(0.0)),
                396.0_f32.min(available.y.max(0.0)),
            ),
        }
    }

    fn paint(&self, ctx: &mut Paint<'_>) {
        if !self.detail.is_visible() {
            return;
        }
        let s = self.display();
        let panel = with_a(mix(ctx.theme.surface, Color::BLACK, 0.15), 0.92);
        let border = with_a(ctx.theme.border, 0.9);
        let text = ctx.theme.text;
        let muted = ctx.theme.muted;
        let accent = ctx.theme.accent;
        let bad = Color::rgb8(230, 92, 92);
        let warn = Color::rgb8(240, 180, 80);

        match self.detail {
            PerformanceDetail::Off => {}
            PerformanceDetail::Compact => {
                let b = ctx.bounds;
                ctx.canvas.rounded_rect(b, 8.0, panel);
                ctx.canvas.stroke_rect(b, 8.0, 1.0, border);
                let dot = self.health_color(ctx.theme);
                ctx.canvas
                    .circle(Vec2::new(b.x + 12.0, b.y + 14.0), 4.0, dot);
                let title = if self.paused {
                    "Performance (paused)"
                } else {
                    "Performance"
                };
                draw_text_clamped(
                    ctx.canvas,
                    ctx.font,
                    title,
                    Vec2::new(b.x + 22.0, b.y + 6.0),
                    13.0,
                    text,
                    b.width - 30.0,
                );
                let line = format!(
                    "FPS {:>5.1}  CPU {:>5.2} ms  GPU {}",
                    s.fps,
                    s.frame_ms,
                    ms_or_na(s.gpu_supplied, s.gpu_frame_ms)
                );
                draw_text_clamped(
                    ctx.canvas,
                    ctx.font,
                    &line,
                    Vec2::new(b.x + 10.0, b.y + 26.0),
                    12.0,
                    text,
                    b.width - 20.0,
                );
                let budget = if s.frame_budget_ms > 0.0 {
                    s.frame_budget_ms as f32
                } else {
                    16.6667
                };
                let graph = Rect::new(b.x + 10.0, b.y + 46.0, b.width - 20.0, b.height - 54.0);
                draw_graph(
                    ctx.canvas,
                    graph,
                    &self.frame_history,
                    budget,
                    accent,
                    muted,
                );
                if ctx.focused {
                    ctx.canvas
                        .stroke_rect(b.expand(1.0), 9.0, 1.0, with_a(accent, 0.7));
                }
            }
            PerformanceDetail::Full => {
                let b = ctx.bounds;
                ctx.canvas.rounded_rect(b, 10.0, panel);
                ctx.canvas.stroke_rect(b, 10.0, 1.0, border);
                ctx.canvas.rounded_rect(
                    Rect::new(b.x, b.y, b.width, 28.0),
                    10.0,
                    with_a(mix(ctx.theme.elevated, accent, 0.08), 0.95),
                );
                let title = format!(
                    "Diagnostics / Performance  [{}]{}",
                    state_name(s.render_state),
                    if self.paused { "  PAUSED" } else { "" }
                );
                draw_text_clamped(
                    ctx.canvas,
                    ctx.font,
                    &title,
                    Vec2::new(b.x + 10.0, b.y + 7.0),
                    13.0,
                    text,
                    b.width - 180.0,
                );
                let hint = format!(
                    "{} detail  {} pause",
                    key_name(self.toggle_key),
                    key_name(self.pause_key)
                );
                draw_text_clamped(
                    ctx.canvas,
                    ctx.font,
                    &hint,
                    Vec2::new(b.right() - 170.0, b.y + 8.0),
                    11.0,
                    muted,
                    160.0,
                );

                let left = Rect::new(
                    b.x + 10.0,
                    b.y + 36.0,
                    (b.width * 0.48).max(180.0),
                    b.height - 46.0,
                );
                let right = Rect::new(
                    left.right() + 10.0,
                    b.y + 36.0,
                    b.right() - left.right() - 20.0,
                    b.height - 46.0,
                );

                // Frame stats
                let budget = if s.frame_budget_ms > 0.0 {
                    s.frame_budget_ms
                } else {
                    16.6667
                };
                let cpu_color = if s.frame_ms > budget * 1.25 {
                    bad
                } else if s.frame_ms > budget {
                    warn
                } else {
                    accent
                };
                let gpu_color = if s.gpu_frame_ms > budget * 1.25 {
                    bad
                } else if s.gpu_frame_ms > budget {
                    warn
                } else {
                    Color::rgb8(120, 200, 255)
                };
                draw_text_clamped(
                    ctx.canvas,
                    ctx.font,
                    &format!(
                        "FPS {:5.1}   frame {:6.2} ms   budget {:5.2} ms",
                        s.fps, s.frame_ms, budget
                    ),
                    Vec2::new(left.x, left.y),
                    12.0,
                    text,
                    left.width,
                );
                draw_text_clamped(
                    ctx.canvas,
                    ctx.font,
                    &format!(
                        "CPU/GPU: {:5.2} ms / {}   p99 {:5.2}  worst1% {:5.2}  stutters {}",
                        s.frame_ms,
                        ms_or_na(s.gpu_supplied, s.gpu_frame_ms),
                        s.p99_ms,
                        s.worst_pct_ms,
                        s.stutters
                    ),
                    Vec2::new(left.x, left.y + 16.0),
                    11.0,
                    muted,
                    left.width,
                );
                draw_bar(
                    ctx.canvas,
                    Rect::new(left.x, left.y + 34.0, left.width, 8.0),
                    (s.frame_ms / budget) as f32,
                    cpu_color,
                    with_a(muted, 0.15),
                );
                if s.gpu_supplied {
                    draw_bar(
                        ctx.canvas,
                        Rect::new(left.x, left.y + 46.0, left.width, 8.0),
                        (s.gpu_frame_ms / budget) as f32,
                        gpu_color,
                        with_a(muted, 0.15),
                    );
                }
                draw_text_clamped(
                    ctx.canvas,
                    ctx.font,
                    "frame history / budget",
                    Vec2::new(left.x, left.y + 62.0),
                    11.0,
                    muted,
                    left.width,
                );
                draw_graph(
                    ctx.canvas,
                    Rect::new(left.x, left.y + 78.0, left.width, 72.0),
                    &self.frame_history,
                    budget as f32,
                    accent,
                    muted,
                );
                draw_text_clamped(
                    ctx.canvas,
                    ctx.font,
                    "frame-time histogram",
                    Vec2::new(left.x, left.y + 156.0),
                    11.0,
                    muted,
                    left.width,
                );
                draw_histogram(
                    ctx.canvas,
                    Rect::new(left.x, left.y + 172.0, left.width, 54.0),
                    &self.frame_history,
                    budget as f32,
                    accent,
                    muted,
                );

                // Simulation / memory block
                let sim_budget = if s.sim_budget_ms > 0.0 {
                    s.sim_budget_ms
                } else {
                    0.0
                };
                let sim_color = if sim_budget > 0.0 && s.sim_ms > sim_budget * 1.25 {
                    bad
                } else if sim_budget > 0.0 && s.sim_ms > sim_budget {
                    warn
                } else {
                    accent
                };
                let mem_y = left.y + 236.0;
                draw_text_clamped(
                    ctx.canvas,
                    ctx.font,
                    &format!(
                        "Sim {:5.1} Hz  {:5.2} ms  budget {:5.2}  late {}  dropped {}",
                        s.sim_rate, s.sim_ms, sim_budget, s.sim_late, s.sim_dropped
                    ),
                    Vec2::new(left.x, mem_y),
                    11.0,
                    text,
                    left.width,
                );
                if sim_budget > 0.0 {
                    draw_bar(
                        ctx.canvas,
                        Rect::new(left.x, mem_y + 16.0, left.width, 7.0),
                        (s.sim_ms / sim_budget) as f32,
                        sim_color,
                        with_a(muted, 0.15),
                    );
                }
                draw_text_clamped(
                    ctx.canvas,
                    ctx.font,
                    &if s.counters_supplied {
                        format!(
                            "RenderStats dc {} inst {} tri {} upload {}",
                            s.render_stats.draw_calls,
                            s.render_stats.instances,
                            s.render_stats.triangles,
                            Self::format_bytes(s.render_stats.upload_bytes)
                        )
                    } else {
                        "RenderStats n/a (not supplied)".to_string()
                    },
                    Vec2::new(left.x, mem_y + 30.0),
                    11.0,
                    muted,
                    left.width,
                );
                draw_text_clamped(
                    ctx.canvas,
                    ctx.font,
                    &if s.memory_supplied {
                        format!(
                            "GPU mem {}  tex {}  buf {}  pipe {}",
                            Self::format_bytes(s.gpu_memory_bytes),
                            s.textures,
                            s.buffers,
                            s.pipelines
                        )
                    } else {
                        "GPU mem n/a (not supplied)".to_string()
                    },
                    Vec2::new(left.x, mem_y + 46.0),
                    11.0,
                    muted,
                    left.width,
                );
                draw_text_clamped(
                    ctx.canvas,
                    ctx.font,
                    &format!(
                        "Heap {}  alloc/s {}",
                        if s.heap_supplied {
                            Self::format_bytes(s.heap_bytes)
                        } else {
                            "n/a".to_string()
                        },
                        if s.alloc_supplied {
                            Self::format_bytes(s.alloc_per_sec.max(0.0) as u64)
                        } else {
                            "n/a".to_string()
                        }
                    ),
                    Vec2::new(left.x, mem_y + 62.0),
                    11.0,
                    muted,
                    left.width,
                );
                let stages_line = match &s.stage_ms {
                    Some(stages) => {
                        let mut line = String::from("Stages ms:");
                        for stage in FrameStage::ALL {
                            let ms = stages[stage.index()];
                            if ms >= 0.005 {
                                line.push_str(&format!(" {} {:.2}", stage.name(), ms));
                            }
                        }
                        if line.ends_with(':') {
                            line.push_str(" none timed");
                        }
                        line
                    }
                    None => "Stages n/a (frame hooks not wired)".to_string(),
                };
                draw_text_clamped(
                    ctx.canvas,
                    ctx.font,
                    &stages_line,
                    Vec2::new(left.x, mem_y + 78.0),
                    11.0,
                    muted,
                    left.width,
                );
                let work_line = match &s.work {
                    Some(w) => format!(
                        "Work {} active, {} waiting, {} awaiting pump, done {} failed {}  slow frames {}",
                        w.active, w.waiting, w.awaiting_pump, w.completed, w.failed, s.slow_frames
                    ),
                    None => format!("Work n/a  slow frames {}", s.slow_frames),
                };
                draw_text_clamped(
                    ctx.canvas,
                    ctx.font,
                    &format!("{work_line}  log drops {}", s.log_dropped),
                    Vec2::new(left.x, mem_y + 94.0),
                    11.0,
                    muted,
                    left.width,
                );

                // Right: GPU passes + UI paint profile
                draw_text_clamped(
                    ctx.canvas,
                    ctx.font,
                    "GPU passes (click to inspect)",
                    Vec2::new(right.x, right.y),
                    12.0,
                    text,
                    right.width,
                );
                let pass_area = Rect::new(right.x, right.y + 18.0, right.width, 170.0);
                ctx.canvas.rounded_rect(pass_area, 4.0, with_a(muted, 0.08));
                ctx.canvas
                    .stroke_rect(pass_area, 4.0, 1.0, with_a(muted, 0.25));
                let row_h = 18.0f32;
                let mut y = pass_area.y + 4.0;
                let total = s
                    .passes
                    .iter()
                    .map(|p| p.milliseconds.max(0.0))
                    .sum::<f64>()
                    .max(0.0001);
                for (i, p) in s.passes.iter().take(MAX_PASSES).enumerate() {
                    if y + row_h > pass_area.bottom() - 2.0 {
                        break;
                    }
                    let selected = i == self.selected_pass;
                    let row = Rect::new(pass_area.x + 2.0, y, pass_area.width - 4.0, row_h - 2.0);
                    if selected {
                        ctx.canvas.rounded_rect(row, 3.0, with_a(accent, 0.18));
                    }
                    let indent = (p.depth.min(6) as f32) * 10.0;
                    let name_w = (row.width * 0.58 - indent).max(30.0);
                    draw_text_clamped(
                        ctx.canvas,
                        ctx.font,
                        &p.name,
                        Vec2::new(row.x + 4.0 + indent, row.y + 2.0),
                        11.0,
                        text,
                        name_w,
                    );
                    let ms = format!("{:>6.3} ms", p.milliseconds);
                    draw_text_clamped(
                        ctx.canvas,
                        ctx.font,
                        &ms,
                        Vec2::new(row.right() - 130.0, row.y + 2.0),
                        11.0,
                        muted,
                        70.0,
                    );
                    draw_bar(
                        ctx.canvas,
                        Rect::new(row.right() - 54.0, row.y + 4.0, 50.0, 8.0),
                        (p.milliseconds / total) as f32,
                        gpu_color,
                        with_a(muted, 0.15),
                    );
                    y += row_h;
                }
                if s.passes.is_empty() {
                    draw_text_clamped(
                        ctx.canvas,
                        ctx.font,
                        "No GPU pass timings supplied.",
                        Vec2::new(pass_area.x + 8.0, pass_area.y + 8.0),
                        11.0,
                        muted,
                        pass_area.width - 16.0,
                    );
                }

                // Inspect
                let inspect = Rect::new(right.x, pass_area.bottom() + 8.0, right.width, 52.0);
                ctx.canvas.rounded_rect(inspect, 4.0, with_a(muted, 0.08));
                ctx.canvas
                    .stroke_rect(inspect, 4.0, 1.0, with_a(muted, 0.25));
                if let Some(p) = self.selected_pass() {
                    draw_text_clamped(
                        ctx.canvas,
                        ctx.font,
                        "Inspect",
                        Vec2::new(inspect.x + 6.0, inspect.y + 4.0),
                        11.0,
                        accent,
                        inspect.width - 12.0,
                    );
                    draw_text_clamped(
                        ctx.canvas,
                        ctx.font,
                        &format!("{}  depth {}  count {}", p.name, p.depth, p.count.max(1)),
                        Vec2::new(inspect.x + 6.0, inspect.y + 20.0),
                        11.0,
                        text,
                        inspect.width - 12.0,
                    );
                    draw_text_clamped(
                        ctx.canvas,
                        ctx.font,
                        &format!(
                            "{:.3} ms  ({:.1}% of GPU)",
                            p.milliseconds,
                            (p.milliseconds / total * 100.0).max(0.0)
                        ),
                        Vec2::new(inspect.x + 6.0, inspect.y + 36.0),
                        11.0,
                        muted,
                        inspect.width - 12.0,
                    );
                } else {
                    draw_text_clamped(
                        ctx.canvas,
                        ctx.font,
                        "Inspect: no pass selected",
                        Vec2::new(inspect.x + 6.0, inspect.y + 6.0),
                        11.0,
                        muted,
                        inspect.width - 12.0,
                    );
                }

                // UI paint profile
                let prof_y = inspect.bottom() + 8.0;
                draw_text_clamped(
                    ctx.canvas,
                    ctx.font,
                    &format!(
                        "UI paint profile (ticks {}) {}",
                        self.ui_profile.ticks(),
                        if self.ui_profile.enabled() {
                            "on"
                        } else {
                            "off"
                        }
                    ),
                    Vec2::new(right.x, prof_y),
                    12.0,
                    text,
                    right.width,
                );
                let mut py = prof_y + 18.0;
                let rows = self.ui_profile.slowest(MAX_PROFILE_ROWS);
                if rows.is_empty() {
                    draw_text_clamped(
                        ctx.canvas,
                        ctx.font,
                        "No profile data.",
                        Vec2::new(right.x, py),
                        11.0,
                        muted,
                        right.width,
                    );
                } else {
                    let total_ms = rows.iter().map(|r| r.total_ms).sum::<f64>().max(0.0001);
                    for r in rows {
                        if py + 16.0 > b.bottom() - 6.0 {
                            break;
                        }
                        draw_text_clamped(
                            ctx.canvas,
                            ctx.font,
                            &r.name,
                            Vec2::new(right.x, py),
                            11.0,
                            text,
                            right.width * 0.55,
                        );
                        draw_text_clamped(
                            ctx.canvas,
                            ctx.font,
                            &format!("{:.3} ms / {} calls", r.total_ms, r.calls),
                            Vec2::new(right.x + right.width * 0.55, py),
                            11.0,
                            muted,
                            right.width * 0.45 - 56.0,
                        );
                        draw_bar(
                            ctx.canvas,
                            Rect::new(right.right() - 52.0, py + 3.0, 48.0, 7.0),
                            (r.total_ms / total_ms) as f32,
                            accent,
                            with_a(muted, 0.15),
                        );
                        py += 16.0;
                    }
                }

                if ctx.focused {
                    ctx.canvas
                        .stroke_rect(b.expand(1.0), 10.0, 1.0, with_a(accent, 0.7));
                }
            }
        }
    }

    fn event(&mut self, ctx: &mut EventCtx, event: &Event) {
        if !self.detail.is_visible() {
            return;
        }
        match &event.event {
            InputEvent::Key {
                key, down: true, ..
            } => {
                if *key == self.toggle_key {
                    self.toggle_detail();
                    ctx.redraw();
                    ctx.consume();
                    return;
                }
                if *key == self.pause_key {
                    self.toggle_pause();
                    ctx.redraw();
                    ctx.consume();
                    return;
                }
                if *key == Key::Up && self.selected_pass > 0 {
                    self.selected_pass -= 1;
                    ctx.redraw();
                    ctx.consume();
                    return;
                }
                if *key == Key::Down {
                    let max = self.display().passes.len().saturating_sub(1);
                    if self.selected_pass < max {
                        self.selected_pass += 1;
                    }
                    ctx.redraw();
                    ctx.consume();
                    return;
                }
            }
            InputEvent::Pointer(p)
                if p.button == MouseButton::Left && matches!(p.phase, Phase::Down) =>
            {
                if ctx.bounds.contains(p.position) {
                    ctx.focus();
                    // select pass row in full mode
                    if self.detail == PerformanceDetail::Full {
                        let b = ctx.bounds;
                        let left = Rect::new(
                            b.x + 10.0,
                            b.y + 36.0,
                            (b.width * 0.48).max(180.0),
                            b.height - 46.0,
                        );
                        let right = Rect::new(
                            left.right() + 10.0,
                            b.y + 36.0,
                            b.right() - left.right() - 20.0,
                            b.height - 46.0,
                        );
                        let pass_area = Rect::new(right.x, right.y + 18.0, right.width, 170.0);
                        if pass_area.contains(p.position) {
                            let idx =
                                ((p.position.y - (pass_area.y + 4.0)) / 18.0).floor() as isize;
                            if idx >= 0 {
                                let idx = idx as usize;
                                if idx < self.display().passes.len() {
                                    self.selected_pass = idx;
                                }
                            }
                            ctx.redraw();
                            ctx.consume();
                            return;
                        }
                    }
                    // compact/full click toggles pause
                    self.toggle_pause();
                    ctx.redraw();
                    ctx.consume();
                }
            }
            InputEvent::Scroll(s) => {
                if ctx.bounds.contains(event.mouse) && self.detail == PerformanceDetail::Full {
                    let dy = s.pixels(ctx.viewport.size()).y;
                    let delta = if s.unit == horizon_input::ScrollUnit::Pixels {
                        -self.pass_swipe.take(dy, 24.0) as isize
                    } else if dy > 0.0 {
                        -1isize
                    } else if dy < 0.0 {
                        1isize
                    } else {
                        0
                    };
                    if delta != 0 {
                        let max = self.display().passes.len().saturating_sub(1) as isize;
                        let next = (self.selected_pass as isize + delta).clamp(0, max.max(0));
                        self.selected_pass = next as usize;
                        ctx.redraw();
                        ctx.consume();
                    }
                }
            }
            _ => {}
        }
    }

    fn focusable(&self) -> bool {
        self.detail.is_visible()
    }
}

fn key_name(key: Key) -> &'static str {
    match key {
        Key::F3 => "F3",
        Key::P => "P",
        Key::Escape => "Esc",
        Key::Space => "Space",
        _ => "Key",
    }
}
