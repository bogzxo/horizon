//! Pulse System Monitor: the Rust port of `samples/SystemMonitor`.
//!
//! The C# sample's own layout (`Assets/ui/monitor.layout.hor`) and its own `aero_utility` theme over the engine's flat skin,
//! a half-second sampling loop that sleeps in between (`RequestTickIn` is `request_redraw_after` here), a title bar
//! with a menu, a theme selector, window backdrop buttons and the engine's performance overlay (F3), whose two faces
//! are the shared `performance_pill.layout.hor` and `performance_card.layout.hor`.
//!
//! ```text
//! system_monitor [--theme aero_utility|horizon|graphite|light] [--backdrop acrylic|mica|mica_alt|none] [--quit-after SECONDS]
//! ```
//!
//! # What is real, and what the C# showed that Rust cannot
//!
//! Nothing on screen is invented, a figure that nobody measured says `n/a`. The three cards, the chart and the bars
//! read the engine's own diagnostics hub (`EngineDiagnostics`, which the example hands to the scene through the
//! engine's resources) and the operating system, see `system_monitor/metrics.rs`. Where the C# read the .NET runtime
//! this reads the nearest thing Rust has, and says which on the card:
//!
//! | C# | Here |
//! | --- | --- |
//! | Managed GC heap card | **Frame time**, the render loop's measured work per frame. There is no collector and no safe heap counter. |
//! | Process working set card | The current process resident set in MiB via the desktop host. Unavailable readings display n/a. |
//! | `ThreadPool.ThreadCount` card | The logical CPUs the process may use. The work scheduler's counts go in the diagnostics line when one is attached. |
//! | Memory graph, pre-seeded with a sine wave | The same graph, filled only by real readings: resident MiB where it is readable, else frame ms. It starts empty. |
//! | Heap against working set bar | Frame time by engine stage (input, pump, update, ui, draw, submit, present), smoothed ms. |
//! | CPU bar (`0.28 + 0.14 sin`) | The render loop's load, the share of its frame budget a frame uses. |
//! | `GC Collect` button and menu item | `Clear History`: forgets the graph's readings and reads again. Nothing to collect. |
//! | `GC.CollectionCount` line | The work scheduler line, or the CPU count and frames when none is attached. |
//! | Backdrop `Desired` and `WantsAlpha` | `DesktopSnapshot::backdrop_desired` and `backdrop_wants_alpha`, with the selected, requested and frame material kinds. |
//! | Local time in the status bar | UTC. The standard library has no time zone database, and the browser and the desktop must agree. |
//!
//! Not ported (nothing in the Rust UI to bind them to yet): the frosted glass of popups (`PopupGlass`), and
//! `text_scale` follows the layout script's 0.4 skin scale, not the flat skin's 0.15, so the layout's small print is
//! smaller than in C# until the script reads the active skin's scale.

#[path = "system_monitor/metrics.rs"]
mod metrics;
#[path = "system_monitor/theme.rs"]
mod theme;

#[cfg(not(target_arch = "wasm32"))]
#[path = "desktop_support/trace.rs"]
mod desktop_trace;

use std::fmt::Write as _;
use std::sync::Arc;
use std::time::Duration;

use horizon::core::diagnostics::{DiagnosticsSnapshot, EngineDiagnostics};
use horizon::desktop::{BackdropKind, DesktopCommandQueue, DesktopSnapshot};
use horizon::prelude::*;
use horizon::ui::commands::{CommandRegistry, KeyUse};
use horizon::ui::controls::{Button, Label, ProgressBar};
use horizon::ui::diagnostics::{PerformanceDetail, PerformanceFace, PerformanceOverlay};
use horizon::ui::display::{Badge, Graph, Readout, SegmentBar};
use horizon::ui::layout_script::UiLayout;
use horizon::ui::menus::MenuBar;
use horizon::ui::panels::{Collapsible, Panel, StatusBar, window_action};
use horizon::ui::pickers::Selector;
use horizon::ui::theme::Tone;
use horizon::ui::tree_widget::TreeWidget;
use horizon::ui::{Action, Ui, WidgetId};
use metrics::Reading;
use theme::Surfaces;

/// The C# sample's layout, byte for byte.
const LAYOUT: &str = include_str!("../../samples/SystemMonitor/Assets/ui/monitor.layout.hor");
/// How often the monitor reads, and so how long it sleeps in between.
const SAMPLE_EVERY: f32 = 0.5;
/// The longest the monitor sleeps, so a sleeping window still notices its own timer.
const MIN_SLEEP: f32 = 0.05;
/// How many readings the history graph holds.
const HISTORY: usize = 24;
/// How far the overlay sits from the corner of the window.
const OVERLAY_MARGIN: Vec2 = Vec2::new(-16.0, -40.0);

const CMD_SAMPLE: u64 = 1;
const CMD_CLEAR: u64 = 2;
const CMD_QUIT: u64 = 3;
const CMD_OVERLAY: u64 = 4;

/// What the command line said.
struct Args {
    theme: String,
    backdrop: BackdropKind,
    quit_after: f32,
}

impl Args {
    fn parse(args: impl IntoIterator<Item = String>) -> Self {
        let mut parsed = Self {
            theme: "aero_utility".to_owned(),
            backdrop: BackdropKind::None,
            quit_after: 0.0,
        };
        let mut args = args.into_iter();
        while let Some(arg) = args.next() {
            match arg.as_str() {
                "--theme" => {
                    if let Some(name) = args.next() {
                        parsed.theme = name;
                    }
                }
                "--backdrop" => {
                    if let Some(name) = args.next() {
                        parsed.backdrop = BackdropKind::parse(Some(&name.to_ascii_lowercase()));
                    }
                }
                "--quit-after" => {
                    if let Some(seconds) = args.next().and_then(|text| text.parse::<f32>().ok()) {
                        parsed.quit_after = seconds;
                    }
                }
                _ => {}
            }
        }
        parsed
    }
}

/// The parts of `monitor.layout.hor` the scene works with, found by the names the layout gave them.
struct Parts {
    toolbar_card: WidgetId,
    tree_card: WidgetId,
    metric_cards: [WidgetId; 3],
    chart_card: WidgetId,
    env_section: WidgetId,
    backdrop_section: WidgetId,
    sub_tree: WidgetId,
    heap_label: WidgetId,
    heap_val: WidgetId,
    ws_label: WidgetId,
    ws_val: WidgetId,
    th_label: WidgetId,
    th_val: WidgetId,
    th_badge: WidgetId,
    chart_title: WidgetId,
    load_graph: WidgetId,
    mem_label: WidgetId,
    mem_seg: WidgetId,
    cpu_prog: WidgetId,
    env_info_1: WidgetId,
    env_info_2: WidgetId,
    backdrop_info_1: WidgetId,
    backdrop_info_2: WidgetId,
    btn_acrylic: WidgetId,
    btn_clean: WidgetId,
    btn_mica: WidgetId,
    btn_solid: WidgetId,
    theme_sel: WidgetId,
    gc_btn: WidgetId,
    menu_bar: WidgetId,
    status_bar: WidgetId,
}

impl Parts {
    fn find(layout: &UiLayout) -> Result<Self, String> {
        let part = |name: &str| {
            layout
                .get(name)
                .ok_or_else(|| format!("monitor.layout.hor has no part named `{name}`"))
        };
        Ok(Self {
            toolbar_card: part("toolbar_card")?,
            tree_card: part("tree_card")?,
            metric_cards: [part("heap_card")?, part("ws_card")?, part("th_card")?],
            chart_card: part("chart_card")?,
            env_section: part("env_section")?,
            backdrop_section: part("backdrop_section")?,
            sub_tree: part("sub_tree")?,
            heap_label: part("heap_lbl")?,
            heap_val: part("heap_val")?,
            ws_label: part("ws_lbl")?,
            ws_val: part("ws_val")?,
            th_label: part("th_lbl")?,
            th_val: part("th_val")?,
            th_badge: part("th_badge")?,
            chart_title: part("chart_title")?,
            load_graph: part("load_graph")?,
            mem_label: part("mem_seg_lbl")?,
            mem_seg: part("mem_seg")?,
            cpu_prog: part("cpu_prog")?,
            env_info_1: part("env_info_1")?,
            env_info_2: part("env_info_2")?,
            backdrop_info_1: part("backdrop_info_1")?,
            backdrop_info_2: part("backdrop_info_2")?,
            btn_acrylic: part("btn_acrylic")?,
            btn_clean: part("btn_clean")?,
            btn_mica: part("btn_mica")?,
            btn_solid: part("btn_solid")?,
            theme_sel: part("theme_sel")?,
            gc_btn: part("gc_btn")?,
            menu_bar: part("menu_bar")?,
            status_bar: part("status_bar")?,
        })
    }
}

/// Indexes of the two status bar items.
#[derive(Clone, Copy, Default)]
struct StatusItems {
    backdrop: usize,
    sample: usize,
}

struct MonitorScene {
    ui: Ui,
    parts: Option<Parts>,
    status: StatusItems,
    commands: CommandRegistry,
    face: Option<PerformanceFace>,
    overlay: PerformanceOverlay,
    last_snapshot: Option<DiagnosticsSnapshot>,
    pill_placed: bool,
    card_placed: bool,
    /// The readings of the graph, oldest first. The graph itself keeps its own copy, this is to scale it.
    history: Vec<f32>,
    /// What the graph is a history of, and so its unit.
    history_unit: &'static str,
    active_theme: String,
    requested_backdrop: BackdropKind,
    clean_acrylic: bool,
    backdrop_applied: bool,
    backdrop_dirty: bool,
    sample_timer: f32,
    elapsed: f32,
    sample_index: u64,
    quit_after: f32,
    last_viewport: Vec2,
    /// What went wrong with a theme or a face, shown in the status bar instead of being swallowed.
    problem: Option<String>,
}

impl MonitorScene {
    fn new(args: &Args) -> Self {
        let mut commands = CommandRegistry::new();
        commands.declare_menu("Monitor", &["sampling", "app"]);
        commands.declare_menu("View", &["overlay"]);
        let mut add = |path: &str, label: &str, key: &str, icon: &str| {
            commands
                .add_command(path, label, key, icon, KeyUse::BoundWhileTyping, false)
                .unwrap_or_else(|error| panic!("the menu has no place `{path}`: {error}"))
        };
        let sample = add("Monitor/sampling", "Sample Now", "F5", "sync");
        let clear = add("Monitor/sampling", "Clear History", "", "trash");
        let quit = add("Monitor/app", "Quit", "Alt+F4", "");
        let overlay = add("View/overlay", "Performance Overlay", "F3", "pulse");
        debug_assert_eq!(
            (sample, clear, quit, overlay),
            (CMD_SAMPLE, CMD_CLEAR, CMD_QUIT, CMD_OVERLAY),
            "the commands are numbered in the order they are added"
        );
        Self {
            ui: Ui::new(),
            parts: None,
            status: StatusItems::default(),
            commands,
            face: None,
            overlay: {
                let mut overlay = PerformanceOverlay::new();
                overlay.detail = PerformanceDetail::Off;
                overlay
            },
            last_snapshot: None,
            pill_placed: false,
            card_placed: false,
            history: Vec::with_capacity(HISTORY),
            history_unit: "ms",
            active_theme: args.theme.clone(),
            requested_backdrop: args.backdrop,
            clean_acrylic: false,
            backdrop_applied: false,
            backdrop_dirty: true,
            sample_timer: SAMPLE_EVERY,
            elapsed: 0.0,
            sample_index: 0,
            quit_after: args.quit_after,
            last_viewport: Vec2::ZERO,
            problem: None,
        }
    }

    fn parts(&self) -> &Parts {
        self.parts
            .as_ref()
            .expect("the scene is initialized before it is used")
    }

    // ---- building ---------------------------------------------------------------------------------------------

    fn build(&mut self) -> Result<(), String> {
        let layout = UiLayout::load(&mut self.ui, LAYOUT, "Assets/ui/monitor.layout.hor")
            .map_err(|error| format!("monitor.layout.hor: {error}"))?;
        let parts = Parts::find(&layout)?;
        self.fill_tree(parts.sub_tree);

        // The three cards: convert C# `font.size * scale` height px into Rust em px.
        let (heap, ws, threads) = (parts.heap_val, parts.ws_val, parts.th_val);
        for (id, scale) in [(heap, 0.24), (ws, 0.24), (threads, 0.22)] {
            let text_em = skin_text_em(&self.ui, scale);
            let unit_em = skin_text_em(&self.ui, 0.13);
            if let Some(readout) = self.ui.get_mut::<Readout>(id) {
                readout.text_size = text_em;
                readout.unit_size = unit_em;
            }
        }
        set_label(&mut self.ui, parts.heap_label, "Frame Time (render loop)");
        set_label(&mut self.ui, parts.ws_label, "Process Resident Set");
        set_label(&mut self.ui, parts.th_label, "Logical CPUs");
        if let Some(badge) = self.ui.get_mut::<Badge>(parts.th_badge) {
            badge.text = "0.5 s Event-Driven".to_owned();
            badge.icon = "pulse".to_owned();
            badge.tone = Tone::Success;
        }

        // The graph starts empty: it is filled by readings and by nothing else.
        if let Some(graph) = self.ui.get_mut::<Graph>(parts.load_graph) {
            graph.set_bars(HISTORY);
            graph.boxed = true;
            graph.unit = self.history_unit.to_owned();
        }
        set_label(&mut self.ui, parts.chart_title, "Frame time history (2 Hz)");
        set_label(
            &mut self.ui,
            parts.mem_label,
            "Frame time by engine stage (smoothed): input, pump, update, ui, draw, submit, present, other",
        );
        if let Some(progress) = self.ui.get_mut::<ProgressBar>(parts.cpu_prog) {
            progress.show_text = false;
        }
        if let Some(button) = self.ui.get_mut::<Button>(parts.gc_btn) {
            button.label = "Clear History".to_owned();
        }

        if let Some(section) = self.ui.get_mut::<Collapsible>(parts.env_section) {
            section.title = "Runtime Environment".to_owned();
            section.set_expanded(true);
        }
        if let Some(section) = self.ui.get_mut::<Collapsible>(parts.backdrop_section) {
            section.title = "Window Backdrop Diagnostics".to_owned();
            section.set_expanded(true);
        }
        let environment = format!(
            "Horizon {}  |  Platform: {}  |  Build: {}",
            env!("CARGO_PKG_VERSION"),
            metrics::platform(),
            if cfg!(debug_assertions) {
                "debug"
            } else {
                "release"
            },
        );
        set_label(&mut self.ui, parts.env_info_1, &environment);

        let selector = self
            .ui
            .get_mut::<Selector>(parts.theme_sel)
            .ok_or("monitor.layout.hor theme_sel must be a selector")?;
        if !selector.set_value(&self.active_theme) {
            return Err(format!("Unknown monitor theme {}", self.active_theme));
        }

        // The menu and its shortcuts.
        let model = self.commands.build_menu_bar(|_| true, |_| false, |_| true);
        if let Some(bar) = self.ui.get_mut::<MenuBar>(parts.menu_bar) {
            *bar.shortcuts_mut() = self.commands.shortcuts().clone();
            for menu in model.menus {
                bar.add_menu(menu);
            }
        }

        if let Some(bar) = self.ui.get_mut::<StatusBar>(parts.status_bar) {
            self.status = StatusItems {
                backdrop: bar.add("Backdrop: ...", false),
                sample: bar.add("Sampling every 0.5 s through request_redraw_after", true),
            };
        }
        self.parts = Some(parts);

        match PerformanceFace::load(&mut self.ui) {
            Ok(mut face) => {
                face.set_key(&mut self.ui, "F3");
                self.face = Some(face);
            }
            Err(error) => self.problem = Some(error),
        }
        Ok(())
    }

    /// The subsystem tree: the same three groups as the C# sample, with what this engine has in each.
    fn fill_tree(&mut self, tree: WidgetId) {
        let Some(widget) = self.ui.get_mut::<TreeWidget>(tree) else {
            return;
        };
        let tree = widget.tree_mut();
        let cpus = metrics::logical_cpus().map_or_else(|| "unknown".to_owned(), |n| n.to_string());
        let cpu_line = format!("Logical CPUs ({cpus})");
        let groups: [(&str, &str, [(&str, &str); 3]); 3] = [
            (
                "Compute & Runtime",
                "cpu",
                [
                    (cpu_line.as_str(), "chip"),
                    ("Work Scheduler (cooperative pump)", "pulse"),
                    ("Event-Driven Redraw (0.5 s)", "clock"),
                ],
            ),
            (
                "Memory",
                "database",
                [
                    ("Process Resident Set", "server"),
                    ("Heap Allocator (not tracked)", "layers"),
                    ("GPU Allocations (not supplied)", "layers"),
                ],
            ),
            (
                "Graphics (wgpu)",
                "sparkle",
                [
                    ("UIX Retained Picture", "window"),
                    ("Window Backdrop (desktop host)", "mirror"),
                    ("Frame Stages (diagnostics hub)", "clock"),
                ],
            ),
        ];
        for (title, icon, children) in groups {
            let group = tree.create_node(title);
            if let Some(node) = tree.node_mut(group) {
                node.icon = icon.to_owned();
                node.expanded = true;
            }
            tree.add_root(group);
            for (text, icon) in children {
                let child = tree.create_node(text);
                if let Some(node) = tree.node_mut(child) {
                    node.icon = icon.to_owned();
                }
                tree.add_child(group, child);
            }
        }
        tree.refresh_visible();
    }

    // ---- reading ----------------------------------------------------------------------------------------------

    /// Reads the engine and the system and shows it, the C# `SampleMetrics`.
    fn sample(&mut self, c: &SceneContext<'_>) {
        self.sample_index += 1;
        self.last_snapshot = c
            .resources
            .get::<Arc<EngineDiagnostics>>()
            .map(|diagnostics| diagnostics.snapshot());
        let reading = Reading::take(self.sample_index, self.last_snapshot.as_ref());
        self.show(&reading);
        self.show_backdrop(c);
        self.show_overlay();
    }

    fn show(&mut self, reading: &Reading) {
        let ui = &mut self.ui;
        let parts = self.parts.as_ref().expect("built");

        write_readout(
            ui,
            parts.heap_val,
            reading.render.map(|r| r.frame_ms),
            2,
            "ms",
        );
        write_readout(
            ui,
            parts.ws_val,
            reading.resident_mib.map(f64::from),
            1,
            "MiB",
        );
        match metrics::logical_cpus() {
            Some(cpus) => {
                if let Some(readout) = ui.get_mut::<Readout>(parts.th_val) {
                    readout.value.clear();
                    let _ = write!(readout.value, "{cpus}");
                    readout.unit.clear();
                    readout.unit.push_str("logical CPUs");
                }
            }
            None => write_readout(ui, parts.th_val, None, 0, ""),
        }

        // What the graph is a history of: resident MiB where that can be read, else the frame time.
        let (value, unit) = match (reading.resident_mib, reading.render) {
            (Some(mb), _) => (Some(mb), "MiB"),
            (None, Some(render)) => (Some(render.frame_ms as f32), "ms"),
            (None, None) => (None, self.history_unit),
        };
        if unit != self.history_unit {
            self.history.clear();
            self.history_unit = unit;
            set_label(
                ui,
                parts.chart_title,
                if unit == "MiB" {
                    "Process resident memory (2 Hz)"
                } else {
                    "Frame time history (2 Hz)"
                },
            );
        }
        if let Some(value) = value.filter(|v| v.is_finite()) {
            if self.history.len() == HISTORY {
                self.history.remove(0);
            }
            self.history.push(value);
        }
        if let Some(graph) = ui.get_mut::<Graph>(parts.load_graph) {
            let newest = self.history.iter().copied().fold(0.0, f32::max);
            graph.unit.clear();
            graph.unit.push_str(self.history_unit);
            graph.top = Graph::round_up((newest * 1.4).max(0.05));
            graph.line = 0.0;
            graph.budget = 0.0;
            graph.clear();
            for (at, value) in self.history.iter().enumerate() {
                graph.set(HISTORY - self.history.len() + at, *value, *value);
            }
            graph.count = self.history.len();
        }

        if let Some(bar) = ui.get_mut::<SegmentBar>(parts.mem_seg) {
            bar.clear();
            let stages = reading.stages.unwrap_or_default();
            let whole: f64 = stages.iter().sum();
            bar.whole = whole as f32;
            for (index, ms) in stages.iter().enumerate() {
                if *ms > 0.0 {
                    bar.add(*ms as f32, SegmentBar::shade(index), Some(index));
                }
            }
        }
        if let Some(progress) = ui.get_mut::<ProgressBar>(parts.cpu_prog) {
            progress.value = reading
                .render
                .map_or(0.0, |render| render.load.clamp(0.0, 1.0) as f32);
        }

        let diagnostics = match reading.work {
            Some(work) => format!(
                "Work scheduler: active={}  running={}  waiting={}  completed={}  failed={}",
                work.active, work.running, work.waiting, work.completed, work.failed
            ),
            None => format!(
                "Work scheduler: not attached to the engine's diagnostics  |  Frames ended: {}",
                reading.frames
            ),
        };
        set_label(ui, parts.env_info_2, &diagnostics);

        let (sample, index) = (self.status.sample, reading.index);
        if let Some(bar) = ui.get_mut::<StatusBar>(parts.status_bar) {
            let text = match reading.render {
                Some(render) => {
                    format!("$(pulse) Sample #{index}  {:.0} fps  ({})", render.fps, clock())
                }
                None => format!("$(pulse) Sample #{index}  ({})", clock()),
            };
            bar.set_text(sample, text);
        }
    }

    /// What the desktop host says of the backdrop, as the C# `WindowsBackdrop` properties.
    fn show_backdrop(&mut self, c: &SceneContext<'_>) {
        let snapshot = c.resources.get::<DesktopSnapshot>();
        let state = snapshot.as_ref().map_or_else(
            || "n/a (no desktop host)".to_owned(),
            |s| format!("{:?}", s.backdrop_status),
        );
        let parts = self.parts.as_ref().expect("built");
        let line_1 = match snapshot.as_ref() {
            Some(s) => {
                let selected = if s.backdrop_selected == s.backdrop_requested {
                    String::new()
                } else {
                    format!(" (selected {:?})", s.backdrop_selected)
                };
                format!(
                    "Requested: {:?}{selected}  |  CleanAcrylic: {}  |  State: {state}",
                    s.backdrop_requested, self.clean_acrylic
                )
            }
            None => format!(
                "Requested: {:?}  |  CleanAcrylic: {}  |  State: {state}",
                self.requested_backdrop, self.clean_acrylic
            ),
        };
        let line_2 = match snapshot.as_ref() {
            Some(s) => format!(
                "Active: {}  |  Desired: {}  |  WantsAlpha: {}  |  Frame: {:?}{}",
                s.backdrop_active,
                s.backdrop_desired,
                s.backdrop_wants_alpha,
                s.backdrop_material,
                if s.backdrop_frame_failed {
                    "  |  refused by the platform"
                } else {
                    ""
                }
            ),
            None => "Active: false  |  Desired / WantsAlpha: n/a (no desktop host)".to_owned(),
        };
        set_label(&mut self.ui, parts.backdrop_info_1, &line_1);
        set_label(&mut self.ui, parts.backdrop_info_2, &line_2);
        let (item, requested) = (self.status.backdrop, self.requested_backdrop);
        if let Some(bar) = self.ui.get_mut::<StatusBar>(parts.status_bar) {
            let text = match &self.problem {
                Some(problem) => format!("Problem: {problem}"),
                None => format!("$(sparkle) Backdrop: {requested:?} ({state})"),
            };
            bar.set_text(item, text);
        }
    }

    /// Writes the overlay's faces from the last snapshot, the pill or the card, whichever is up.
    fn show_overlay(&mut self) {
        if let Some(snapshot) = self.last_snapshot.clone() {
            self.overlay.update_snapshot(snapshot);
        }
        let Some(face) = &mut self.face else {
            return;
        };
        face.max_height = self.last_viewport.y.max(1.0);
        if let Err(error) = face.show(&mut self.ui, &self.overlay) {
            self.problem = Some(error);
        }
        for (id, placed) in [
            (face.pill(), &mut self.pill_placed),
            (face.card(), &mut self.card_placed),
        ] {
            if let (Some(id), false) = (id, *placed) {
                if let Some(style) = self.ui.style_mut(id) {
                    style.anchor = Origin::BottomRight;
                    style.position = OVERLAY_MARGIN;
                    *placed = true;
                }
            }
        }
    }

    // ---- theme, backdrop and fit ------------------------------------------------------------------------------

    fn apply_theme(&mut self) {
        // The whole pack goes on the `Ui` with its renderer, so the `aero_utility` surface ramps are kept, and the
        // theme under it is the pack's own colours.
        match theme::pack_for(&self.active_theme) {
            Ok(skin) => {
                let theme = skin.resolve_theme();
                self.ui.use_skin(skin, &theme::FlatFiles);
                self.ui.set_theme(theme);
            }
            Err(error) => self.problem = Some(error),
        }
        self.backdrop_dirty = true;
    }

    fn set_backdrop(&mut self, kind: BackdropKind, clean: bool) {
        self.clean_acrylic = clean;
        self.requested_backdrop = kind;
        self.backdrop_dirty = true;
    }

    /// Asks the desktop host for the backdrop and colours the cards for whether it shows through.
    fn apply_backdrop_and_surfaces(&mut self, c: &SceneContext<'_>) {
        self.backdrop_dirty = false;
        let surfaces = Surfaces::of(&self.active_theme, false);
        if let Some(queue) = c.resources.get::<DesktopCommandQueue>() {
            queue.set_prefer_sdr_backdrop(true);
            queue.set_clean_acrylic(self.clean_acrylic);
            queue.set_acrylic_tint(Some(surfaces.acrylic_tint));
            queue.request_backdrop(self.requested_backdrop);
        }
        let active = c
            .resources
            .get::<DesktopSnapshot>()
            .is_some_and(|snapshot| snapshot.backdrop_active);
        self.backdrop_applied = active;

        let surfaces = Surfaces::of(&self.active_theme, active);
        let parts = self.parts.as_ref().expect("built");
        let cards = [parts.toolbar_card, parts.tree_card, parts.chart_card]
            .into_iter()
            .chain(parts.metric_cards);
        for id in cards {
            if let Some(panel) = self.ui.get_mut::<Panel>(id) {
                panel.color = Some(surfaces.card);
                panel.outline = Some(surfaces.border);
            }
        }
        for id in [parts.env_section, parts.backdrop_section] {
            if let Some(section) = self.ui.get_mut::<Collapsible>(id) {
                section.backdrop.color = Some(surfaces.card);
                section.backdrop.outline = Some(surfaces.border);
            }
        }
    }

    /// Sizes the cards to the window the way the C# `FitLayout` does.
    fn fit_layout(&mut self, viewport: Vec2) {
        if viewport.x <= 0.0 || viewport.y <= 0.0 || viewport == self.last_viewport {
            return;
        }
        self.last_viewport = viewport;
        let inner_width = (viewport.x - 28.0).max(600.0);
        // Match monitor.layout.hor: 44 + 34 outer padding, 50 toolbar and 12 gap.
        let inner_height = (viewport.y - 140.0).max(420.0);
        let tree_width = (inner_width * 0.25).clamp(220.0, 280.0);
        let right_width = (inner_width - tree_width - 12.0).max(340.0);
        let card_width = (right_width - 24.0) / 3.0;
        let parts = self.parts.as_ref().expect("built");
        // Keep the two diagnostics sections accessible on shorter displays.
        // Reduce vertical padding and chart height before clipping a section.
        let compact = inner_height < 580.;
        let chart_height = if compact {
            // 96 px of metrics, three 12 px gaps and two 82 px sections.
            (inner_height - 296.).clamp(164., 244.)
        } else {
            244.
        };
        for (id, normal, small) in [
            (parts.env_section, 12., 4.),
            (parts.backdrop_section, 12., 4.),
            (parts.chart_card, 14., 6.),
        ] {
            let pad = if compact { small } else { normal };
            let style = self.ui.style_mut(id).expect("monitor section");
            style.padding.top = pad;
            style.padding.bottom = pad;
        }
        let graph_height = (chart_height - if compact { 116. } else { 136. }).clamp(48., 108.);
        let sizes = [
            (parts.tree_card, Vec2::new(tree_width, inner_height)),
            (
                parts.sub_tree,
                Vec2::new(tree_width - 24.0, inner_height - 54.0),
            ),
            (parts.metric_cards[0], Vec2::new(card_width, 96.0)),
            (parts.metric_cards[1], Vec2::new(card_width, 96.0)),
            (parts.metric_cards[2], Vec2::new(card_width, 96.0)),
            (parts.chart_card, Vec2::new(right_width, chart_height)),
            (
                parts.load_graph,
                Vec2::new(right_width - 28.0, graph_height),
            ),
            (parts.mem_seg, Vec2::new(right_width - 28.0, 16.0)),
            (parts.cpu_prog, Vec2::new(right_width - 28.0, 22.0)),
        ];
        for (id, size) in sizes {
            if let Some(style) = self.ui.style_mut(id) {
                style.size = size;
            }
        }
    }

    // ---- actions ----------------------------------------------------------------------------------------------

    fn clear_history(&mut self) {
        self.history.clear();
    }

    fn handle(&mut self, source: WidgetId, action: Action, c: &mut SceneContext<'_>) {
        let parts = self.parts();
        let (acrylic, clean, mica, solid, selector, clear) = (
            parts.btn_acrylic,
            parts.btn_clean,
            parts.btn_mica,
            parts.btn_solid,
            parts.theme_sel,
            parts.gc_btn,
        );
        match action {
            Action::Pressed if source == acrylic => self.set_backdrop(BackdropKind::Acrylic, false),
            Action::Pressed if source == clean => self.set_backdrop(BackdropKind::Acrylic, true),
            Action::Pressed if source == mica => self.set_backdrop(BackdropKind::Mica, false),
            Action::Pressed if source == solid => self.set_backdrop(BackdropKind::None, false),
            Action::Pressed if source == clear => {
                self.clear_history();
                self.sample(c);
            }
            Action::Selected(index) if source == selector => {
                if let Some(name) = theme::names().nth(index) {
                    self.active_theme = name.to_owned();
                    self.apply_theme();
                }
            }
            Action::Command(CMD_SAMPLE) => self.sample(c),
            Action::Command(CMD_CLEAR) => {
                self.clear_history();
                self.sample(c);
            }
            Action::Command(CMD_OVERLAY) => {
                self.overlay.detail = self.overlay.detail.next();
                if let Some(face) = &mut self.face {
                    face.reset();
                }
                self.show_overlay();
            }
            Action::Command(CMD_QUIT) => c.exit(),
            Action::Custom(ref request) if request == window_action::RESTORE => {
                c.commands.set_maximized(false);
            }
            ref other => {
                let _ = c.apply_ui_action(other);
            }
        }
    }
}

impl Scene for MonitorScene {
    fn initialize(&mut self, c: &mut SceneContext<'_>) {
        self.ui.follow_system_appearance(false);
        self.apply_theme();
        if let Err(error) = self.build() {
            panic!("the monitor does not build: {error}");
        }
        // The theme again, now that there is something to colour.
        self.apply_theme();
        self.apply_backdrop_and_surfaces(c);
        // Read once now so the first frame has numbers where numbers can be had, the C# `SampleMetrics` in the constructor.
        self.sample(c);
    }

    fn update(&mut self, c: &mut SceneContext<'_>, dt: f32) {
        c.update_ui(&mut self.ui, dt);
        let actions: Vec<_> = self.ui.drain_actions().collect();
        #[cfg(not(target_arch = "wasm32"))]
        desktop_trace::report(&self.ui, c.input, &actions);
        for (source, action) in actions {
            self.handle(source, action, c);
        }

        if self.quit_after > 0.0 {
            self.elapsed += dt;
            if self.elapsed >= self.quit_after {
                c.exit();
                return;
            }
        }

        self.sample_timer += dt;
        if self.sample_timer >= SAMPLE_EVERY {
            self.sample_timer = 0.0;
            self.sample(c);
        }
        // Wake cleanly in half a second without polling continuously.
        c.commands.request_redraw_after(Duration::from_secs_f32(
            (SAMPLE_EVERY - self.sample_timer).max(MIN_SLEEP),
        ));

        let applied = c
            .resources
            .get::<DesktopSnapshot>()
            .is_some_and(|snapshot| snapshot.backdrop_active);
        if self.backdrop_dirty || applied != self.backdrop_applied {
            self.apply_backdrop_and_surfaces(c);
            c.request_redraw();
        }
        self.fit_layout(Vec2::new(c.viewport.width, c.viewport.height));
    }

    fn draw(&mut self, c: &mut SceneContext<'_>, f: &mut Frame) {
        // Match C# MonitorScene: translucent clear color when a desktop backdrop shows through.
        let base = Surfaces::of(&self.active_theme, false).base;
        if self.backdrop_applied {
            let alpha = if self.requested_backdrop == BackdropKind::Acrylic {
                0.14
            } else {
                0.0
            };
            f.clear_color = Color::rgba(base.r * alpha, base.g * alpha, base.b * alpha, alpha);
        } else {
            f.clear_color = base;
            f.canvas.fill_rect(c.viewport, base);
        }
        f.draw_ui(&mut self.ui);
    }
}

/// Converts a C# `font.size * text_scale` pixel height into Rust em pixels
/// using the active skin's default font size and `horizon::ui::theme::authored_height_to_em`.
fn skin_text_em(ui: &Ui, scale: f32) -> f32 {
    if let Some(size) = ui
        .skin()
        .and_then(|pack| {
            pack.fonts
                .iter()
                .find(|f| f.role == "default")
                .and_then(|f| f.size)
        })
        .filter(|n| *n > 0)
    {
        return horizon::ui::theme::authored_height_to_em(f32::from(size) * scale, &ui.font);
    }
    scale * 14.0 / 0.4
}

/// Sets what a label says.
fn set_label(ui: &mut Ui, id: WidgetId, text: &str) {
    // HIDL wraps labels with an ink role or weight. Keep the authored style
    // while updating the actual label, including the two diagnostics lines.
    let label = if ui.get::<Label>(id).is_some() {
        ui.get_mut::<Label>(id).unwrap()
    } else {
        &mut ui
            .get_mut::<horizon::ui::layout_script::LayoutStyled<Label>>(id)
            .expect("monitor label")
            .inner
    };
    if label.text() != text {
        label.set_text(text);
    }
}

/// Writes a number into a readout's own characters, `n/a` and no unit when there is none.
fn write_readout(ui: &mut Ui, id: WidgetId, value: Option<f64>, decimals: usize, unit: &str) {
    let Some(readout) = ui.get_mut::<Readout>(id) else {
        return;
    };
    readout.value.clear();
    readout.unit.clear();
    match value.filter(|v| v.is_finite()) {
        Some(value) => {
            let _ = write!(readout.value, "{value:.decimals$}");
            readout.unit.push_str(unit);
        }
        None => readout.value.push_str("n/a"),
    }
}

/// `HH:MM:SS` of the current time of day, in UTC.
fn clock() -> String {
    let seconds = web_time::SystemTime::now()
        .duration_since(web_time::UNIX_EPOCH)
        .map_or(0, |since| since.as_secs())
        % 86_400;
    format!(
        "{:02}:{:02}:{:02} UTC",
        seconds / 3600,
        seconds / 60 % 60,
        seconds % 60
    )
}

fn config(args: &Args) -> EngineConfig {
    let mut config = EngineConfig::new("Pulse System Monitor", 1180, 760);
    // The C# sample runs event-driven, a frame only when something asks for one, unless it is told to quit by itself.
    if args.quit_after <= 0.0 {
        config = config.application();
    }
    // The layout draws its own title bar.
    config.window.decorations = false;
    config.window.vsync = true;
    config.clear_color = Surfaces::of(&args.theme, false).base;
    #[cfg(target_arch = "wasm32")]
    {
        config.window.canvas_id = Some("horizon-canvas".to_owned());
    }
    config
}

fn main() -> Result<(), horizon::RunError> {
    #[cfg(not(target_arch = "wasm32"))]
    let args = Args::parse(std::env::args().skip(1));
    #[cfg(target_arch = "wasm32")]
    let args = Args::parse(std::iter::empty());

    let mut engine = GameEngine::new(config(&args));
    engine.desktop.custom_frame = true;
    engine.desktop.scale_to_display = true;
    engine.desktop.prefer_sdr_backdrop = true;
    engine.desktop.backdrop = args.backdrop;

    engine.run(MonitorScene::new(&args))
}

#[cfg(test)]
mod desktop_layout_tests {
    use super::*;

    #[test]
    fn monitor_sections_stay_in_view_across_samples_and_resize() {
        let args = Args::parse(std::iter::empty());
        let mut engine = GameEngine::new(config(&args));
        engine.resize([1180, 760], 1.);
        engine.start(MonitorScene::new(&args));
        for size in [[1180, 760], [900, 600], [1180, 760]] {
            engine.resize(size, 1.);
            // Let the sections settle, then measure across repeated updates.
            for _ in 0..36 {
                engine.tick(0.016);
            }
            let mut first = None;
            for _ in 0..3 {
                for _ in 0..32 {
                    engine.tick(0.016);
                }
                let scene = engine.scenes.active::<MonitorScene>().unwrap();
                let ui = &scene.ui;
                let parts = scene.parts.as_ref().unwrap();
                let bounds = |id| ui.bounds(id).expect("monitor layout");
                let tree = bounds(parts.tree_card);
                let metrics = bounds(parts.metric_cards[0]);
                let chart = bounds(parts.chart_card);
                let env = bounds(parts.env_section);
                let backdrop = bounds(parts.backdrop_section);
                let status = bounds(parts.status_bar);
                assert!(
                    (tree.y - metrics.y).abs() <= 1.,
                    "{tree:?} beside {metrics:?}"
                );
                assert!(tree.contains_rect(bounds(parts.sub_tree)));
                assert!(tree.bottom() <= status.y);
                assert!(chart.contains_rect(bounds(parts.load_graph)));
                assert!(chart.bottom() <= env.y && env.bottom() <= backdrop.y);
                assert!(
                    backdrop.bottom() <= status.y,
                    "{backdrop:?} above {status:?}"
                );
                for (section, lines) in [
                    (env, [parts.env_info_1, parts.env_info_2]),
                    (backdrop, [parts.backdrop_info_1, parts.backdrop_info_2]),
                ] {
                    for id in lines {
                        let line = bounds(id);
                        assert!(section.contains_rect(line), "{line:?} inside {section:?}");
                    }
                }
                let geometry = [tree, chart, env, backdrop];
                assert_eq!(*first.get_or_insert(geometry), geometry);
                assert!(
                    !ui.get::<ProgressBar>(parts.cpu_prog).unwrap().show_text,
                    "cpu_prog must match C# ShowText = false"
                );
            }
        }
    }
}
