//! The performance overlay as two layouts made in Hex and the code that writes numbers into them: the Rust port of
//! `Horizon.UI/Diagnostics/PerformanceFace.cs`.
//!
//! The faces are layouts (`Horizon/Assets/uix/diagnostics/performance_pill.layout.hor` for the minimal overlay,
//! `performance_card.layout.hor` for the lot and `performance_pass.layout.hor`, one copy for every line of a GPU
//! pass). They are included from there. [`PerformanceFace`] finds the parts by their names and writes what the overlay
//! last read off the engine into them. Where things are, how big and what colour is the layouts' business. What the
//! numbers are, and what colour trouble is, is this file's. A part that is taken out of a layout is listed by
//! [`PerformanceFace::missing`] and its number is not shown, nothing else breaks.
//!
//! Everything that changes is a [`Readout`] whose characters are rewritten in place, the graphs are handed their bars
//! as numbers, and what has to be words (what a rate is counted out of) is made only when it changes.
//!
//! # What is not measured, and so is not shown
//!
//! A figure nobody supplied is `n/a` and never a zero. The Rust engine has these from the C# card but no source for
//! them, which is why they say so:
//!
//! - **Compute dispatches, barriers, pipeline and descriptor-set binds, render-target binds.** wgpu's renderer
//!   counts draws, instances, triangles and bytes uploaded ([`horizon_graphics::RenderStats`]) and nothing else.
//! - **Garbage collections (small, mid, big).** There is no collector. The row is hidden.
//! - **Snapshot interpolation ("n ms behind").** Frames and ticks run on one thread here, there is no snapshot clock
//!   to be behind of. The note is hidden.
//! - **GPU blocks** (the "gpu, 3 blocks" label) and the **total tick count**: nobody counts them. The label says
//!   `gpu`, the tick line `tick n/a`.
//! - **Per-pass nesting deeper than two levels.** A pass with a parent and a grandparent is a part of the grandparent's
//!   cost and has no line of its own.
//!
//! The rows of the GPU list are chosen as the C# does (the dearest top passes, each followed by what it is made of, at
//! most eight lines), but from the passes in the order the host supplied them: a pass is "inside" the one above it that
//! has a smaller `depth`.

use std::fmt::Write as _;

use horizon_core::Color;
use horizon_core::threading::{LoopSlice, LoopState};
use horizon_layout::{Direction, Fill, Layout};

use super::{GpuPassTiming, LoopFigures, PerformanceDetail, PerformanceOverlay, Sample};
use crate::controls::Label;
use crate::display::{Graph, Meter, Readout, SegmentBar};
use crate::layout_script::UiLayout;
use crate::panels::{Divider, Orientation, Panel};
use crate::{Ui, Widget, WidgetId};

/// The minimal overlay, the pill. `performance_pill.layout.hor`.
pub const PILL_SOURCE: &str =
    include_str!("../../../../../Horizon/Assets/uix/diagnostics/performance_pill.layout.hor");
/// The overlay with everything in it, the card. `performance_card.layout.hor`.
pub const CARD_SOURCE: &str =
    include_str!("../../../../../Horizon/Assets/uix/diagnostics/performance_card.layout.hor");
/// One line of a GPU pass, made once for every line the card has room for. `performance_pass.layout.hor`.
pub const PASS_SOURCE: &str =
    include_str!("../../../../../Horizon/Assets/uix/diagnostics/performance_pass.layout.hor");

/// How many times what is usual the top of a graph is. One frame of three hundred milliseconds while a scene loads
/// and twelve seconds of graph are a flat line with a pole in it if the top is the worst there is.
const HEADROOM: f32 = 2.5;
/// How far in a pass that is a part of the one above it sits, and where the chip and the name are.
const PASS_CHIP: f32 = 1.0;
const PASS_NAME: f32 = 15.0;
const PASS_INDENT: f32 = 13.0;
/// How far apart the two columns of the card are when they are stacked.
const COLUMN_GAP: f32 = 6.0;
/// The most lines the list of GPU passes has, and the most top passes among them.
const MAX_ROWS: usize = 8;
const MAX_TOP: usize = 6;

const BRIGHT: Color = Color::rgb(0.96, 0.97, 1.0);
const PLAIN: Color = Color::rgb(0.80, 0.83, 0.90);
const DIM: Color = Color::rgb(0.62, 0.66, 0.75);
const ACCENT: Color = Color::rgb(0.38, 0.62, 1.0);
const GOOD: Color = Color::rgb(0.36, 0.86, 0.55);
const WARN: Color = Color::rgb(1.0, 0.74, 0.30);
const BAD: Color = Color::rgb(1.0, 0.40, 0.42);

/// A part of a layout that may not be there: the layouts are files anybody can edit.
#[derive(Clone, Copy, Debug, Default)]
struct Slot(Option<WidgetId>);

impl Slot {
    fn show(self, ui: &mut Ui, visible: bool) {
        if let Some(id) = self.0 {
            ui.set_visible(id, visible);
        }
    }

    fn with<T: Widget>(self, ui: &mut Ui, write: impl FnOnce(&mut T)) {
        if let Some(id) = self.0
            && let Some(widget) = ui.get_mut::<T>(id)
        {
            write(widget);
        }
    }

    fn readout(self, ui: &mut Ui, write: impl FnOnce(&mut Readout)) {
        self.with(ui, write);
    }
}

/// Finds parts by name and remembers the ones that are not there.
struct Finder<'a> {
    layout: &'a UiLayout,
    file: &'static str,
    missing: &'a mut Vec<String>,
}

impl Finder<'_> {
    fn part(&mut self, name: &str) -> Slot {
        match self.layout.get(name) {
            Some(id) => Slot(Some(id)),
            None => {
                self.missing.push(format!("{}: {name}", self.file));
                Slot(None)
            }
        }
    }
}

#[derive(Clone, Copy, Debug, Default)]
struct Pill {
    root: Slot,
    numbers: Slot,
    gpu: Slot,
    dot: Slot,
    cap: Slot,
    starting: Slot,
    key: Slot,
    fps: Slot,
    cpu: Slot,
    gpu_ms: Slot,
    spark: Slot,
}

/// The parts of a line of a thread.
#[derive(Clone, Copy, Debug, Default)]
struct ThreadRow {
    row: Slot,
    dot: Slot,
    state: Slot,
    rate: Slot,
    milliseconds: Slot,
    meter: Slot,
    load: Slot,
}

/// The parts of a line of something a thread does every turn.
#[derive(Clone, Copy, Debug, Default)]
struct PartRow {
    row: Slot,
    rate: Slot,
    milliseconds: Slot,
    worst: Slot,
}

/// The parts of a line of a pass of the GPU.
#[derive(Clone, Copy, Debug, Default)]
struct PassRow {
    row: Slot,
    chip: Slot,
    name: Slot,
    milliseconds: Slot,
    share: Slot,
}

#[derive(Clone, Debug)]
struct Card {
    root: WidgetId,
    left: Slot,
    right: Slot,
    middle: Slot,
    /// The card's own padding, top and bottom, read when it was made.
    padding: f32,
    starting: Slot,
    cap: Slot,
    key: Slot,
    cpu_tile: Slot,
    gpu_tile: Slot,
    fps: Slot,
    frame_ms: Slot,
    cpu_load: Slot,
    cpu_ms: Slot,
    cpu_meter: Slot,
    gpu_load: Slot,
    gpu_ms: Slot,
    gpu_meter: Slot,
    frame_graph: Slot,
    tick_graph: Slot,
    low: Slot,
    p99: Slot,
    worst: Slot,
    jitter: Slot,
    stutters: Slot,
    threads_note: Slot,
    render: ThreadRow,
    simulation: ThreadRow,
    logic: PartRow,
    physics: PartRow,
    ticks: Slot,
    waits: Slot,
    late: Slot,
    dropped: Slot,
    tick: Slot,
    gpu_note: Slot,
    gpu_bar: Slot,
    gpu_silent: Slot,
    passes: Vec<PassRow>,
    draws: Slot,
    instances: Slot,
    dispatches: Slot,
    barriers: Slot,
    pipeline_binds: Slot,
    sets: Slot,
    targets: Slot,
    sent: Slot,
    memory_gpu: Slot,
    memory_gpu_label: Slot,
    textures: Slot,
    buffers: Slot,
    pipelines: Slot,
    heap: Slot,
    garbage: Slot,
    by_frames: Slot,
    by_ticks: Slot,
    collections: Slot,
}

/// What the overlay looks like when it is made of layouts, see the module documentation.
pub struct PerformanceFace {
    pill: Pill,
    card: Option<Card>,
    missing: Vec<String>,
    key: String,
    /// How tall the card may be, in its own units. One that would be taller has its two columns side by side.
    pub max_height: f32,
    // The most lines the passes of the GPU have had while this has been up. A card that grows and shrinks by a line
    // whenever a pass comes or goes hops about in its corner.
    rows_held: usize,
    passes: PassScratch,
    durations: Vec<f32>,
    // What the rate of a thread was last said to be out of, the words for it are only made when that changes.
    render_out_of: f64,
    simulation_out_of: f64,
}

impl PerformanceFace {
    /// Makes the pill from `performance_pill.layout.hor`. The card is made the first time it is shown, as in C#.
    pub fn load(ui: &mut Ui) -> Result<Self, String> {
        let layout = UiLayout::load(ui, PILL_SOURCE, "performance_pill.layout.hor")
            .map_err(|error| format!("performance_pill.layout.hor: {error}"))?;
        let mut missing = Vec::new();
        let mut find = Finder {
            layout: &layout,
            file: "performance_pill.layout.hor",
            missing: &mut missing,
        };
        let pill = Pill {
            root: find.part("pill"),
            numbers: find.part("numbers"),
            gpu: find.part("gpu"),
            dot: find.part("dot"),
            cap: find.part("cap"),
            starting: find.part("starting"),
            key: find.part("cap_key"),
            fps: find.part("fps"),
            cpu: find.part("cpu_ms"),
            gpu_ms: find.part("gpu_ms"),
            spark: find.part("spark"),
        };
        Ok(Self {
            pill,
            card: None,
            missing,
            key: String::new(),
            max_height: f32::MAX,
            rows_held: 0,
            passes: PassScratch::default(),
            durations: Vec::new(),
            render_out_of: -1.0,
            simulation_out_of: -1.0,
        })
    }

    /// The minimal overlay's root, the one to place in the screen's corner.
    pub fn pill(&self) -> Option<WidgetId> {
        self.pill.root.0
    }

    /// The card's root once it has been built (the first time [`show`](Self::show) is asked for
    /// [`PerformanceDetail::Full`]).
    pub fn card(&self) -> Option<WidgetId> {
        self.card.as_ref().map(|card| card.root)
    }

    /// The parts the layouts were expected to have and do not, as `file: name`.
    pub fn missing(&self) -> &[String] {
        &self.missing
    }

    /// Forgets what it remembered of the last time it was up, for when the overlay changes what it shows.
    pub fn reset(&mut self) {
        self.rows_held = 0;
    }

    /// Writes the name of the key that gets more on its caps, nothing for no cap at all.
    pub fn set_key(&mut self, ui: &mut Ui, key: &str) {
        key.clone_into(&mut self.key);
        let shown = !key.is_empty();
        self.pill.cap.show(ui, shown);
        self.pill
            .key
            .with(ui, |label: &mut Label| label.set_text(key));
        if let Some(card) = &self.card {
            card.cap.show(ui, shown);
            card.key.with(ui, |label: &mut Label| label.set_text(key));
        }
    }

    /// Makes the card from `performance_card.layout.hor` if it is not made yet.
    fn ensure_card(&mut self, ui: &mut Ui) -> Result<(), String> {
        if self.card.is_some() {
            return Ok(());
        }
        let layout = UiLayout::load(ui, CARD_SOURCE, "performance_card.layout.hor")
            .map_err(|error| format!("performance_card.layout.hor: {error}"))?;
        let mut find = Finder {
            layout: &layout,
            file: "performance_card.layout.hor",
            missing: &mut self.missing,
        };
        let root = layout
            .get("card")
            .ok_or_else(|| "performance_card.layout.hor has no element named `card`".to_owned())?;
        let thread = |find: &mut Finder<'_>, name: &str| ThreadRow {
            row: find.part(&format!("{name}_row")),
            dot: find.part(&format!("{name}_dot")),
            state: find.part(&format!("{name}_state")),
            rate: find.part(&format!("{name}_rate")),
            milliseconds: find.part(&format!("{name}_ms")),
            meter: find.part(&format!("{name}_meter")),
            load: find.part(&format!("{name}_load")),
        };
        let part = |find: &mut Finder<'_>, name: &str| PartRow {
            row: find.part(&format!("{name}_row")),
            rate: find.part(&format!("{name}_rate")),
            milliseconds: find.part(&format!("{name}_ms")),
            worst: find.part(&format!("{name}_worst")),
        };
        let mut card = Card {
            root,
            left: find.part("left"),
            right: find.part("right"),
            middle: find.part("middle"),
            padding: 0.0,
            starting: find.part("starting"),
            cap: find.part("cap"),
            key: find.part("cap_key"),
            cpu_tile: find.part("cpu_tile"),
            gpu_tile: find.part("gpu_tile"),
            fps: find.part("fps"),
            frame_ms: find.part("frame_ms"),
            cpu_load: find.part("cpu_load"),
            cpu_ms: find.part("cpu_ms"),
            cpu_meter: find.part("cpu_meter"),
            gpu_load: find.part("gpu_load"),
            gpu_ms: find.part("gpu_ms"),
            gpu_meter: find.part("gpu_meter"),
            frame_graph: find.part("frame_graph"),
            tick_graph: find.part("tick_graph"),
            low: find.part("low"),
            p99: find.part("p99"),
            worst: find.part("worst"),
            jitter: find.part("jitter"),
            stutters: find.part("stutters"),
            threads_note: find.part("threads_note"),
            render: thread(&mut find, "render"),
            simulation: thread(&mut find, "simulation"),
            logic: part(&mut find, "logic"),
            physics: part(&mut find, "physics"),
            ticks: find.part("ticks"),
            waits: find.part("waits"),
            late: find.part("late"),
            dropped: find.part("dropped"),
            tick: find.part("tick"),
            gpu_note: find.part("gpu_note"),
            gpu_bar: find.part("gpu_bar"),
            gpu_silent: find.part("gpu_silent"),
            passes: Vec::new(),
            draws: find.part("device_draws"),
            instances: find.part("device_instances"),
            dispatches: find.part("device_dispatches"),
            barriers: find.part("device_barriers"),
            pipeline_binds: find.part("device_pipelines"),
            sets: find.part("device_sets"),
            targets: find.part("device_targets"),
            sent: find.part("device_sent"),
            memory_gpu: find.part("memory_gpu"),
            memory_gpu_label: find.part("memory_gpu_label"),
            textures: find.part("memory_textures"),
            buffers: find.part("memory_buffers"),
            pipelines: find.part("memory_pipelines"),
            heap: find.part("memory_heap"),
            garbage: find.part("memory_garbage"),
            by_frames: find.part("memory_frames"),
            by_ticks: find.part("memory_ticks"),
            collections: find.part("collections"),
        };

        // A line for every pass there is room for, made once. The ones nobody has a pass for are not shown.
        if let Some(rows) = layout.get("gpu_rows") {
            let lines = layout
                .populate(ui, rows, PASS_SOURCE, MAX_ROWS, None)
                .map_err(|error| format!("performance_pass.layout.hor: {error}"))?;
            let mut pass_missing = Vec::new();
            for line in &lines {
                let mut find = Finder {
                    layout: line,
                    file: "performance_pass.layout.hor",
                    missing: &mut pass_missing,
                };
                card.passes.push(PassRow {
                    row: find.part("pass"),
                    chip: find.part("chip"),
                    name: find.part("name"),
                    milliseconds: find.part("ms"),
                    share: find.part("share"),
                });
            }
            // One line of a missing part is enough, every copy lacks the same one.
            pass_missing.dedup();
            self.missing.extend(pass_missing);
        }

        if let Some(style) = ui.style_mut(root) {
            card.padding = style.padding.vertical();
        }
        ui.set_visible(root, false);
        card.cap.show(ui, !self.key.is_empty());
        let key = self.key.clone();
        card.key.with(ui, |label: &mut Label| label.set_text(key));
        self.card = Some(card);
        Ok(())
    }

    /// Writes what the overlay last read off the engine into whichever of the two is up, and shows that one and
    /// hides the other. Four times a second is often enough for the numbers, the graphs move as often as there is
    /// anything new for them.
    pub fn show(&mut self, ui: &mut Ui, overlay: &PerformanceOverlay) -> Result<(), String> {
        let detail = overlay.detail;
        let sample = overlay.display();
        let full = detail == PerformanceDetail::Full;
        if full {
            self.ensure_card(ui)?;
        }
        self.pill
            .root
            .show(ui, matches!(detail, PerformanceDetail::Compact));
        if let Some(card) = &self.card {
            ui.set_visible(card.root, full);
        }
        match detail {
            PerformanceDetail::Off => return Ok(()),
            PerformanceDetail::Compact => self.show_pill(ui, sample),
            PerformanceDetail::Full => self.show_card(ui, sample),
        }
        self.show_graphs(ui, sample, detail);
        Ok(())
    }

    /// Moves the graphs on, which is all that changes between two readings of the numbers.
    fn show_graphs(&mut self, ui: &mut Ui, sample: &Sample, detail: PerformanceDetail) {
        let frames = Timeline::of(&sample.frame_timeline, sample.frame_timeline_count);
        let frame_top =
            Graph::round_up((frames.usual(true, &mut self.durations) * HEADROOM).max(0.05));
        let budget = sample.frame_budget_ms as f32;
        if detail != PerformanceDetail::Full {
            feed(ui, self.pill.spark, &frames, true, frame_top, 0.0, budget);
            return;
        }
        let Some(card) = &self.card else {
            return;
        };
        // The line is where the frames are meant to stay under, there is none for frames nobody set a limit on.
        let target = sample.render.map_or(0.0, |render| render.target_rate);
        let line = if target > 0.0 { budget } else { 0.0 };
        feed(ui, card.frame_graph, &frames, true, frame_top, line, budget);
        if let Some(simulation) = sample.simulation {
            let ticks = Timeline::of(&sample.tick_timeline, sample.tick_timeline_count);
            let tick_budget = budget_of(simulation.target_rate) as f32;
            let top =
                Graph::round_up((ticks.usual(false, &mut self.durations) * HEADROOM).max(0.05));
            feed(
                ui,
                card.tick_graph,
                &ticks,
                false,
                top,
                tick_budget,
                tick_budget,
            );
        }
    }

    // ---- the pill --------------------------------------------------------------------------------------------

    fn show_pill(&mut self, ui: &mut Ui, s: &Sample) {
        let ready = s.render.is_some();
        let pill = self.pill;
        let health = if ready { health(s) } else { DIM };
        pill.dot
            .with(ui, |dot: &mut Panel| dot.color = Some(health));
        pill.starting.show(ui, !ready);
        pill.numbers.show(ui, ready);
        if !ready {
            return;
        }
        pill.fps.readout(ui, |r| number(r, s.fps.min(9999.0), 0));
        pill.cpu
            .readout(ui, |r| milliseconds(r, s.frame_ms.min(999.0)));
        // A device that doesn't time its frames has nothing to put here.
        pill.gpu.show(ui, s.gpu_supplied);
        if s.gpu_supplied {
            pill.gpu_ms
                .readout(ui, |r| milliseconds(r, s.gpu_frame_ms.min(999.0)));
        }
    }

    // ---- the card --------------------------------------------------------------------------------------------

    fn show_card(&mut self, ui: &mut Ui, s: &Sample) {
        self.arrange(ui);
        let Some(card) = self.card.take() else {
            return;
        };
        let ready = s.render.is_some();
        card.starting.show(ui, !ready);
        for part in [card.fps, card.frame_ms, card.cpu_tile] {
            part.show(ui, ready);
        }
        card.gpu_tile.show(ui, ready && s.gpu_supplied);
        if ready {
            self.show_header(ui, &card, s);
        }
        self.show_frames(ui, &card, s);
        self.show_threads(ui, &card, s);
        self.show_gpu(ui, &card, s);
        show_device(ui, &card, s);
        show_memory(ui, &card, s);
        self.card = Some(card);
    }

    /// Puts the two columns of the card one under the other if the screen is tall enough for that, and side by side
    /// if it is not. The rule between them runs the other way to the way they are stacked.
    fn arrange(&mut self, ui: &mut Ui) {
        let Some(card) = &self.card else {
            return;
        };
        let (Some(left), Some(right), Some(middle)) = (card.left.0, card.right.0, card.middle.0)
        else {
            return;
        };
        let height = |id: WidgetId| ui.bounds(id).map_or(0.0, |bounds| bounds.height);
        let tall = card.padding + (height(left) + COLUMN_GAP) + (height(right) + COLUMN_GAP);
        let wide = tall + COLUMN_GAP > self.max_height;
        let wanted = if wide {
            Direction::Horizontal
        } else {
            Direction::Vertical
        };
        let root = card.root;
        let current = ui.style(root).and_then(|style| match style.layout {
            Layout::Stack { direction, .. } => Some(direction),
            _ => None,
        });
        if current == Some(wanted) {
            return;
        }
        if let Some(style) = ui.style_mut(root)
            && let Layout::Stack { direction, .. } = &mut style.layout
        {
            *direction = wanted;
        }
        if let Some(style) = ui.style_mut(middle) {
            style.fill = if wide {
                Fill::Vertical
            } else {
                Fill::Horizontal
            };
        }
        if let Some(divider) = ui.get_mut::<Divider>(middle) {
            divider.orientation = if wide {
                Orientation::Vertical
            } else {
                Orientation::Horizontal
            };
        }
    }

    fn show_header(&self, ui: &mut Ui, card: &Card, s: &Sample) {
        // White while the frames do what they are meant to, the colour of the trouble they are in when they don't.
        let health = health(s);
        card.fps.readout(ui, |r| {
            number(r, s.fps.min(99999.0), 0);
            r.color = Some(if health == GOOD { BRIGHT } else { health });
        });
        card.frame_ms.readout(ui, |r| {
            r.value.clear();
            let decimals = if s.frame_ms < 99.95 { 2 } else { 1 };
            let _ = write!(r.value, "{:.decimals$} ms per frame", finite(s.frame_ms));
        });
        // Never more than all of a frame, whatever two numbers that are each smoothed their own way come to.
        let render = s.render.map_or(0.0, |render| render.load.min(1.0));
        tile(
            ui,
            card.cpu_load,
            card.cpu_ms,
            card.cpu_meter,
            s.frame_ms,
            render,
        );
        if s.gpu_supplied {
            // The GPU's share of the frame it was given to do it in.
            let budget = if s.frame_budget_ms > 0.0 {
                s.frame_budget_ms
            } else {
                s.frame_ms
            };
            let load = if budget > 0.0 {
                (s.gpu_frame_ms / budget).min(1.0)
            } else {
                0.0
            };
            tile(
                ui,
                card.gpu_load,
                card.gpu_ms,
                card.gpu_meter,
                s.gpu_frame_ms,
                load,
            );
        }
    }

    fn show_frames(&self, ui: &mut Ui, card: &Card, s: &Sample) {
        let budget = s.frame_budget_ms;
        let worst_gap = Timeline::of(&s.frame_timeline, s.frame_timeline_count).worst_gap();
        let jitter = s.render.map_or(0.0, |render| render.jitter_ms);
        // The frame rate of the slowest hundredth of the frames.
        let low = if s.worst_pct_ms > 0.0 {
            1000.0 / s.worst_pct_ms
        } else {
            0.0
        };
        card.low.readout(ui, |r| number(r, low, 0));
        card.p99.readout(ui, |r| number(r, s.p99_ms, 1));
        card.worst.readout(ui, |r| {
            number(r, f64::from(worst_gap), 1);
            r.color = Some(against(f64::from(worst_gap), budget, BRIGHT));
        });
        card.jitter.readout(ui, |r| number(r, jitter, 2));
        card.stutters.readout(ui, |r| {
            count(r, i64::from(s.stutters));
            r.color = Some(if s.stutters > 0 { WARN } else { BRIGHT });
        });
    }

    fn show_threads(&mut self, ui: &mut Ui, card: &Card, s: &Sample) {
        // How far in the past the frames show is a snapshot clock's business, which this engine does not have.
        card.threads_note.show(ui, false);

        let render = s.render.unwrap_or_else(empty_loop);
        thread_line(
            ui,
            &card.render,
            render.state,
            s.fps,
            render.target_rate,
            &mut self.render_out_of,
            s.frame_ms,
            render.load.min(1.0),
            BRIGHT,
            ACCENT,
        );

        card.simulation.row.show(ui, s.simulation.is_some());
        card.ticks.show(ui, s.simulation.is_some());
        if let Some(sim) = s.simulation {
            // Not keeping up is the one thing in here that is always bad news.
            let behind = sim.target_rate > 0.0 && sim.rate < sim.target_rate * 0.97;
            let dropping = sim.dropped_turns > 0;
            let rate = if dropping {
                BAD
            } else if behind {
                WARN
            } else {
                BRIGHT
            };
            let bar = if sim.load >= 1.0 {
                BAD
            } else if sim.load >= 0.8 {
                WARN
            } else {
                ACCENT
            };
            thread_line(
                ui,
                &card.simulation,
                sim.state,
                sim.rate,
                sim.target_rate,
                &mut self.simulation_out_of,
                sim.work_ms,
                sim.load,
                rate,
                bar,
            );
            card.waits.readout(ui, |r| number(r, sim.wait_ms, 2));
            card.late.readout(ui, |r| count(r, sim.late_turns));
            card.dropped.readout(ui, |r| {
                count(r, sim.dropped_turns);
                r.color = Some(if dropping {
                    BAD
                } else if sim.dropped_turns > 0 {
                    WARN
                } else {
                    PLAIN
                });
            });
            // Nobody counts the turns a loop has taken in all, so there is no number to put after "tick".
            card.tick.readout(ui, |r| text(r, "tick: no data"));
        }

        card.logic.row.show(ui, s.logic.is_some());
        if let Some(logic) = s.logic {
            part_line(ui, &card.logic, &logic);
        }
        card.physics.row.show(ui, s.physics.is_some());
        if let Some(physics) = s.physics {
            part_line(ui, &card.physics, &physics);
        }
    }

    /// Writes what the frame cost the GPU, pass by pass. One bar cut up by how much of the frame each of them took
    /// and a line for each under it in the same colour, with what the dearer ones are made of. A pass that is made
    /// of others is those on the bar and, in its own colour, whatever of it they don't account for. The same name is
    /// one line however often the frame did it.
    fn show_gpu(&mut self, ui: &mut Ui, card: &Card, s: &Sample) {
        let rows = self.passes.refresh(&s.passes);
        self.rows_held = card.passes.len().min(self.rows_held.max(rows.len()).max(1));
        let total: f64 = rows
            .iter()
            .filter(|row| row.parent.is_none())
            .map(|row| s.passes[row.index].milliseconds)
            .sum();
        let gpu_ms = if s.gpu_supplied { s.gpu_frame_ms } else { 0.0 };
        let whole = gpu_ms.max(total);

        card.gpu_note.readout(ui, |r| {
            r.value.clear();
            if whole > 0.0 {
                let _ = write!(r.value, "{whole:.2} ms per frame");
            }
        });

        card.gpu_bar.with(ui, |bar: &mut SegmentBar| {
            bar.clear();
            bar.whole = whole as f32;
            if whole <= 0.0 {
                return;
            }
            let mut at = 0;
            while at < rows.len() {
                let row = rows[at];
                at += 1;
                // What it is made of comes straight after it in the lines, and before what is left of it on the bar.
                let mut pieces = 0.0;
                while at < rows.len() && rows[at].parent == Some(row.index) {
                    let piece = rows[at];
                    let ms = s.passes[piece.index].milliseconds;
                    bar.add(
                        ms as f32,
                        SegmentBar::shade(piece.colour),
                        Some(piece.colour),
                    );
                    pieces += ms;
                    at += 1;
                }
                let own = (s.passes[row.index].milliseconds - pieces).max(0.0);
                bar.add(own as f32, SegmentBar::shade(row.colour), Some(row.colour));
            }
        });
        card.gpu_silent.show(ui, rows.is_empty());

        for (line_index, line) in card.passes.iter().enumerate() {
            // A line that is held but has no pass on it keeps its room and shows nothing.
            line.row
                .show(ui, line_index < self.rows_held && !rows.is_empty());
            let row = rows.get(line_index);
            for part in [line.chip, line.name, line.milliseconds, line.share] {
                part.show(ui, row.is_some());
            }
            let Some(row) = row else {
                continue;
            };
            let pass = &s.passes[row.index];
            let own = row.parent.is_none();
            // A chip of its colour on the bar, a bit in for what is a part of the pass above it.
            let indent = if own { 0.0 } else { PASS_INDENT };
            if let Some(id) = line.chip.0 {
                if let Some(style) = ui.style_mut(id) {
                    style.position.x = PASS_CHIP + indent;
                }
                if let Some(chip) = ui.get_mut::<Panel>(id) {
                    chip.color = Some(SegmentBar::shade(row.colour));
                }
            }
            if let Some(id) = line.name.0
                && let Some(style) = ui.style_mut(id)
            {
                style.position.x = PASS_NAME + indent;
            }
            line.name.readout(ui, |r| {
                r.value.clear();
                r.value.push_str(&pass.name);
                if pass.count > 1 {
                    let _ = write!(r.value, "  x{}", pass.count);
                }
                r.color = Some(if own { PLAIN } else { DIM });
            });
            line.milliseconds.readout(ui, |r| {
                number(r, pass.milliseconds, 2);
                r.color = Some(if own { BRIGHT } else { PLAIN });
            });
            line.share.readout(ui, |r| {
                r.value.clear();
                if whole > 0.0 {
                    let _ = write!(r.value, "{:.0}%", pass.milliseconds / whole * 100.0);
                }
                r.color = Some(if own { PLAIN } else { DIM });
            });
        }
    }
}

// ---- the lines of the card -------------------------------------------------------------------------------------

/// What a frame costs one side of the machine, and how much of the frame that is.
fn tile(ui: &mut Ui, share: Slot, cost: Slot, meter: Slot, ms: f64, load: f64) {
    share.readout(ui, |r| {
        r.value.clear();
        let _ = write!(r.value, "{:.0}%", load.clamp(0.0, 9.99) * 100.0);
    });
    cost.readout(ui, |r| milliseconds(r, ms));
    meter.with(ui, |m: &mut Meter| m.value = load.clamp(0.0, 1.0) as f32);
}

/// The line of a thread: what it is doing right now, how often it comes round, what a turn costs it and how much of
/// its time that is. `out_of` is what its rate was last said to be out of, so the words for that are only made when
/// it changes.
#[allow(clippy::too_many_arguments)]
fn thread_line(
    ui: &mut Ui,
    row: &ThreadRow,
    state: LoopState,
    rate: f64,
    target: f64,
    out_of: &mut f64,
    ms: f64,
    load: f64,
    rate_color: Color,
    bar_color: Color,
) {
    let dot = match state {
        LoopState::Working => GOOD,
        LoopState::Sleeping => ACCENT,
        LoopState::Blocked => WARN,
        LoopState::Stopped => DIM,
    };
    row.dot
        .with(ui, |panel: &mut Panel| panel.color = Some(dot));
    row.state.readout(ui, |r| text(r, doing(state)));
    let changed = (target - *out_of).abs() > f64::EPSILON;
    *out_of = target;
    row.rate.readout(ui, |r| {
        if changed {
            r.unit.clear();
            target_unit(&mut r.unit, target);
        }
        number(r, rate, 0);
        r.color = Some(rate_color);
    });
    row.milliseconds.readout(ui, |r| number(r, ms, 2));
    row.meter.with(ui, |m: &mut Meter| {
        m.value = load.clamp(0.0, 1.0) as f32;
        m.color = Some(bar_color);
    });
    row.load.readout(ui, |r| {
        r.value.clear();
        let _ = write!(r.value, "{:.0}%", load.clamp(0.0, 9.99) * 100.0);
    });
}

/// The line of something a thread does every turn (the logic, the physics).
fn part_line(ui: &mut Ui, row: &PartRow, figures: &LoopFigures) {
    row.rate.readout(ui, |r| number(r, figures.rate, 0));
    row.milliseconds
        .readout(ui, |r| number(r, figures.work_ms, 2));
    row.worst.readout(ui, |r| {
        r.value.clear();
        let _ = write!(r.value, "worst {:.1}", finite(figures.peak_work_ms));
    });
}

/// What the last frame asked of the device, the things that add up when there are too many of them.
fn show_device(ui: &mut Ui, card: &Card, s: &Sample) {
    if s.counters_supplied {
        let stats = s.render_stats;
        card.draws
            .readout(ui, |r| count(r, i64::from(stats.draw_calls)));
        card.instances
            .readout(ui, |r| count(r, i64::from(stats.instances)));
        let (amount, unit) = amount(stats.upload_bytes as f64);
        card.sent.readout(ui, |r| {
            number(
                r,
                amount,
                if stats.upload_bytes < 1024 * 1024 {
                    0
                } else {
                    1
                },
            );
            set_unit(r, unit);
        });
    } else {
        for part in [card.draws, card.instances, card.sent] {
            part.readout(ui, not_available);
        }
    }
    // Nothing in this renderer counts these.
    for part in [
        card.dispatches,
        card.barriers,
        card.pipeline_binds,
        card.sets,
        card.targets,
    ] {
        part.readout(ui, not_available);
    }
}

/// What the GPU is holding and what the process has allocated.
fn show_memory(ui: &mut Ui, card: &Card, s: &Sample) {
    if s.memory_supplied {
        let (value, unit) = amount(s.gpu_memory_bytes as f64);
        card.memory_gpu.readout(ui, |r| {
            number(r, value, 1);
            set_unit(r, unit);
        });
    } else {
        card.memory_gpu.readout(ui, not_available);
    }
    card.memory_gpu_label.readout(ui, |r| text(r, "gpu"));

    let counted = s.memory_supplied || s.textures > 0 || s.buffers > 0 || s.pipelines > 0;
    for (part, value) in [
        (card.textures, s.textures),
        (card.buffers, s.buffers),
        (card.pipelines, s.pipelines),
    ] {
        part.readout(ui, |r| {
            if counted {
                count(r, i64::from(value));
            } else {
                not_available(r);
            }
        });
    }

    if s.heap_supplied {
        let (value, unit) = amount(s.heap_bytes as f64);
        card.heap.readout(ui, |r| {
            number(r, value, 1);
            set_unit(r, unit);
        });
    } else {
        card.heap.readout(ui, not_available);
    }
    let rate_of = |ui: &mut Ui, part: Slot, bytes: Option<f64>| {
        part.readout(ui, |r| match bytes {
            Some(bytes) => {
                let (value, unit) = per_second(bytes);
                number(r, value, 0);
                set_unit(r, unit);
            }
            None => not_available(r),
        });
    };
    rate_of(
        ui,
        card.garbage,
        s.alloc_supplied.then_some(s.alloc_per_sec),
    );
    rate_of(
        ui,
        card.by_frames,
        s.render.and_then(|render| render.allocated_per_second),
    );
    rate_of(
        ui,
        card.by_ticks,
        s.simulation.and_then(|sim| sim.allocated_per_second),
    );
    // There is no collector to count the collections of.
    card.collections.show(ui, false);
}

// ---- writing numbers -------------------------------------------------------------------------------------------

fn finite(value: f64) -> f64 {
    if value.is_finite() { value } else { 0.0 }
}

/// A number in the characters the readout already has.
fn number(readout: &mut Readout, value: f64, decimals: usize) {
    readout.value.clear();
    let _ = write!(readout.value, "{:.decimals$}", finite(value));
}

fn count(readout: &mut Readout, value: i64) {
    readout.value.clear();
    let _ = write!(readout.value, "{value}");
}

/// Milliseconds with one digit less after the point once they are two digits before it.
fn milliseconds(readout: &mut Readout, value: f64) {
    number(readout, value, if value < 99.95 { 2 } else { 1 });
}

fn text(readout: &mut Readout, words: &str) {
    if readout.value != words {
        readout.value.clear();
        readout.value.push_str(words);
    }
}

fn set_unit(readout: &mut Readout, unit: &str) {
    if readout.unit != unit {
        readout.unit.clear();
        readout.unit.push_str(unit);
    }
}

/// What a figure that nobody measured says. Never a zero.
fn not_available(readout: &mut Readout) {
    text(readout, "n/a");
}

/// A number of bytes in whatever it is best counted in.
fn amount(bytes: f64) -> (f64, &'static str) {
    const KB: f64 = 1024.0;
    const MB: f64 = KB * 1024.0;
    const GB: f64 = MB * 1024.0;
    if bytes < MB {
        (bytes / KB, "KB")
    } else if bytes < GB {
        (bytes / MB, "MB")
    } else {
        (bytes / GB, "GB")
    }
}

/// A number of bytes a second in whatever it is best counted in.
fn per_second(bytes: f64) -> (f64, &'static str) {
    if bytes < 1024.0 * 1024.0 * 10.0 {
        (bytes / 1024.0, "KB/s")
    } else {
        (bytes / (1024.0 * 1024.0), "MB/s")
    }
}

fn target_unit(unit: &mut String, target: f64) {
    if target <= 0.0 {
        unit.push_str("/s");
    } else {
        let _ = write!(unit, "/{target:.0}");
    }
}

/// What a thread is up to, in a word. Sleeping is waiting for its next turn to be due, which is a thread with time
/// to spare.
fn doing(state: LoopState) -> &'static str {
    match state {
        LoopState::Working => "working",
        LoopState::Sleeping => "sleeping",
        LoopState::Blocked => "blocked",
        LoopState::Stopped => "stopped",
    }
}

fn budget_of(target_rate: f64) -> f64 {
    if target_rate > 0.0 {
        1000.0 / target_rate
    } else {
        0.0
    }
}

fn empty_loop() -> LoopFigures {
    LoopFigures {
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
        allocated_per_second: None,
    }
}

/// The colour of how the frames are doing against what they are meant to do, sixty a second if nobody said.
fn health(s: &Sample) -> Color {
    let target = s.render.map_or(0.0, |render| render.target_rate);
    let wanted = if target > 0.0 { target } else { 60.0 };
    if s.fps >= wanted * 0.95 {
        GOOD
    } else if s.fps >= wanted * 0.5 {
        WARN
    } else {
        BAD
    }
}

/// The colour of something that took so long against what it may take.
fn against(milliseconds: f64, budget: f64, fine: Color) -> Color {
    if budget <= 0.0 || milliseconds <= budget {
        fine
    } else if milliseconds <= budget * 2.0 {
        WARN
    } else {
        BAD
    }
}

// ---- graphs ----------------------------------------------------------------------------------------------------

/// The valid slices of a loop's timeline, oldest first.
struct Timeline<'a>(&'a [LoopSlice]);

impl<'a> Timeline<'a> {
    fn of(slices: &'a [LoopSlice], valid: usize) -> Self {
        Self(&slices[..valid.min(slices.len())])
    }

    /// What a turn usually took (or how far apart they came), the slice in the middle once they are put in order.
    /// Not the average: a scene that took a third of a second to load is five slices of three hundred milliseconds,
    /// and the average of those and a hundred and fifteen slices of one and a half is nothing a frame ever took.
    fn usual(&self, gaps: bool, values: &mut Vec<f32>) -> f32 {
        values.clear();
        values.extend(
            self.0
                .iter()
                .map(|slice| if gaps { slice.gap_ms } else { slice.work_ms })
                .filter(|value| *value > 0.0),
        );
        if values.is_empty() {
            return 0.0;
        }
        let middle = values.len() / 2;
        *values.select_nth_unstable_by(middle, f32::total_cmp).1
    }

    /// The longest any frame in the timeline was kept waiting.
    fn worst_gap(&self) -> f32 {
        self.0
            .iter()
            .map(|slice| slice.worst_gap_ms)
            .fold(0.0, f32::max)
    }
}

/// Hands a graph the timeline of a loop, a bar for every slice. `gaps` is whether it is how far apart the turns came
/// that is drawn (the frames, as the eye gets them) or how long they worked for (the ticks, against their budget).
fn feed(
    ui: &mut Ui,
    graph: Slot,
    timeline: &Timeline<'_>,
    gaps: bool,
    top: f32,
    line: f32,
    budget: f32,
) {
    graph.with(ui, |graph: &mut Graph| {
        let bars = graph.bars();
        let slices = timeline.0;
        // More slices than there is room for: the newest ones.
        let slices = &slices[slices.len().saturating_sub(bars)..];
        graph.count = slices.len();
        graph.top = top;
        graph.line = line;
        graph.budget = budget;
        let first = bars - slices.len();
        for (offset, slice) in slices.iter().enumerate() {
            if gaps {
                graph.set(first + offset, slice.gap_ms, slice.worst_gap_ms);
            } else {
                graph.set(first + offset, slice.work_ms, slice.worst_work_ms);
            }
        }
    });
}

// ---- the lines of the GPU --------------------------------------------------------------------------------------

/// A line of the list of GPU passes: which pass, which pass it is a part of and the colour on the bar.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Row {
    index: usize,
    parent: Option<usize>,
    colour: usize,
}

/// Reuse storage across samples. Only the capacities survive a refresh.
#[derive(Default)]
struct PassScratch {
    parents: Vec<Option<usize>>,
    indices: Vec<usize>,
    tops: Vec<usize>,
    rows: Vec<Row>,
}

impl PassScratch {
    fn refresh(&mut self, passes: &[GpuPassTiming]) -> &[Row] {
        let Self {
            parents,
            indices,
            tops,
            rows,
        } = self;
        parents.clear();
        indices.clear();
        tops.clear();
        rows.clear();
        // The nearest shallower scope is the parent, even if depths skip levels.
        for (index, pass) in passes.iter().enumerate() {
            while indices
                .last()
                .is_some_and(|&i| passes[i].depth >= pass.depth)
            {
                indices.pop();
            }
            if indices.is_empty() {
                tops.push(index);
            }
            parents.push(indices.last().copied());
            indices.push(index);
        }
        // Tie-break by capture order without the temporary buffer of a stable sort.
        let by_cost = |&a: &usize, &b: &usize| {
            passes[b]
                .milliseconds
                .total_cmp(&passes[a].milliseconds)
                .then(a.cmp(&b))
        };
        tops.sort_unstable_by(by_cost);
        for (colour, &top) in tops.iter().take(MAX_TOP).enumerate() {
            if rows.len() == MAX_ROWS {
                break;
            }
            rows.push(Row {
                index: top,
                parent: None,
                colour,
            });
            indices.clear();
            indices.extend((0..passes.len()).filter(|&i| parents[i] == Some(top)));
            indices.sort_unstable_by(by_cost);
            for &index in indices.iter().take(MAX_ROWS - rows.len()) {
                rows.push(Row {
                    index,
                    parent: Some(top),
                    colour,
                });
            }
        }
        rows
    }
}

#[cfg(test)]
mod refresh_tests {
    use super::*;

    #[test]
    fn ranking_refreshes_ties_children_and_empty_frames() {
        let mut scratch = PassScratch::default();
        let mut passes =
            [(0, 3.), (1, 2.), (2, 1.), (1, 2.), (0, 3.)].map(|(depth, milliseconds)| {
                GpuPassTiming {
                    depth,
                    milliseconds,
                    ..Default::default()
                }
            });
        let order = |rows: &[Row]| rows.iter().map(|row| row.index).collect::<Vec<_>>();
        assert_eq!(order(scratch.refresh(&passes)), [0, 1, 3, 4]);
        passes[4].milliseconds = 4.;
        passes[3].milliseconds = 2.5;
        let rows = scratch.refresh(&passes);
        assert_eq!(order(rows), [4, 0, 3, 1]);
        assert_eq!(rows[2].parent, Some(0));
        assert_eq!(rows[2].colour, rows[1].colour);
        assert!(scratch.refresh(&[]).is_empty());
    }

    #[test]
    fn timeline_scratch_only_uses_the_current_valid_samples() {
        let mut values = Vec::new();
        let slices = [1., 0., 3., 7., 100.].map(|gap_ms| LoopSlice {
            gap_ms,
            work_ms: gap_ms / 2.,
            ..Default::default()
        });
        assert_eq!(Timeline::of(&slices, 4).usual(true, &mut values), 3.);
        assert_eq!(Timeline::of(&slices, 1).usual(false, &mut values), 0.5);
        assert_eq!(Timeline::of(&slices, 0).usual(true, &mut values), 0.);
    }
}
