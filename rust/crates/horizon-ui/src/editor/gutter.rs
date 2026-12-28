//! The column of marks down the left of the code: breakpoints of every kind, what is wrong with a
//! line, the debugger's arrow and the fix lightbulb, and the presses on them.
//!
//! The editor owns the drawing and the hit testing, the host owns what a press means. A press on
//! the strip is reported through `on_gutter_pressed` or, for a host that cannot lend the editor a
//! closure, `take_gutter_press`. The lightbulb's press goes ahead of the breakpoint strip on its own
//! line, as the C# editor does. A press anywhere else in the gutter still folds.
use std::cell::Cell;
use std::collections::{HashMap, HashSet};

use horizon_tooling::DiagnosticSeverity;

use super::*;
use crate::Theme;
use crate::look::space;
use horizon_graphics::Image;

/// What kind of breakpoint a line has, drawn in the strip in place of a plain dot. Marks combine:
/// a conditional breakpoint that is off is `CONDITIONAL | DISABLED`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct BreakpointMark(u8);

impl BreakpointMark {
    pub const PLAIN: Self = Self(0);
    pub const CONDITIONAL: Self = Self(1);
    pub const LOG: Self = Self(2);
    pub const DISABLED: Self = Self(4);
    /// The program runs and has no code there to stop at.
    pub const UNBOUND: Self = Self(8);

    pub const fn contains(self, other: Self) -> bool {
        other.0 != 0 && self.0 & other.0 == other.0
    }
    pub const fn is_plain(self) -> bool {
        self.0 == 0
    }
}

impl std::ops::BitOr for BreakpointMark {
    type Output = Self;
    fn bitor(self, other: Self) -> Self {
        Self(self.0 | other.0)
    }
}

/// What happened to some lines since the version they are measured against (the last commit, say).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum LineChangeKind {
    Added,
    Modified,
    /// Lines taken out from just before the change's line, which has nothing to colour so it gets
    /// a wedge at its top.
    Deleted,
    /// Lines that are there to show what was taken out (a diff shows them), a bar of the error
    /// colour like added's of the success colour.
    Removed,
}

/// A run of lines that changed, from a line (0 based) for `count` lines, drawn as a bar down the
/// gutter beside them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LineChange {
    pub line: usize,
    pub count: usize,
    pub kind: LineChangeKind,
}

/// Execution heatmap sample for one logical line (a tint over the gutter + a hit-count lane).
///
/// The three public fields stay unchanged so existing struct-literal callers (e.g.
/// `hex/src/app/tools/extras.rs`) continue to compile without modification. Off-thread worker
/// hits are attached via [`LineHeat::with_worker_hits`] and queried via [`LineHeat::worker_hits`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct LineHeat {
    pub line: usize,
    pub count: u64,
    pub allocations: u64,
}

/// Cool-cyan / electric-teal tint for off-thread worker execution in the gutter heatmap.
pub(super) const WORKER_HEAT_COLOR: Color = Color::rgb(0.20, 0.78, 0.92);

fn worker_hits_table() -> &'static std::sync::Mutex<HashMap<(usize, u64, u64), u64>> {
    static TABLE: std::sync::OnceLock<std::sync::Mutex<HashMap<(usize, u64, u64), u64>>> =
        std::sync::OnceLock::new();
    TABLE.get_or_init(|| std::sync::Mutex::new(HashMap::new()))
}

impl LineHeat {
    /// Creates a heatmap sample with optional allocations.
    #[must_use]
    pub const fn new(line: usize, count: u64, allocations: u64) -> Self {
        Self {
            line,
            count,
            allocations,
        }
    }

    /// Attaches an off-thread worker execution count for this sample without breaking existing
    /// struct-literal constructors.
    #[must_use]
    pub fn with_worker_hits(self, worker_hits: u64) -> Self {
        let key = (self.line, self.count, self.allocations);
        if let Ok(mut table) = worker_hits_table().lock() {
            if worker_hits == 0 {
                table.remove(&key);
            } else {
                if table.len() >= 4096 && !table.contains_key(&key) {
                    table.clear();
                }
                table.insert(key, worker_hits);
            }
        }
        self
    }

    /// Returns the off-thread worker execution count recorded for this sample, if any.
    #[must_use]
    pub fn worker_hits(&self) -> u64 {
        let key = (self.line, self.count, self.allocations);
        worker_hits_table()
            .lock()
            .ok()
            .and_then(|table| table.get(&key).copied())
            .unwrap_or(0)
    }
}

/// Visual state of the active execution marker lane and row tint.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum ExecutionMarkerKind {
    #[default]
    Live,
    Rewound,
    Fault,
}

/// Inline trailing runtime value rendered after a line's code text (e.g. `x = 42 -> 43`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InlineLineValue {
    pub line: usize,
    pub text: String,
    pub changed: bool,
}

/// Format compact hit count (`1×`, `48×`, `2.4k×`, `1.2M×`).
fn compact_count(n: u64) -> String {
    if n >= 1_000_000 {
        format!("{:.1}M", n as f64 / 1_000_000.0)
    } else if n >= 1_000 {
        format!("{:.1}k", n as f64 / 1_000.0)
    } else {
        format!("{n}")
    }
}

/// Format hit counts compactly (`1×`, `48×`, `2.4k×`, `1.2M×`).
pub(super) fn format_hit_count(count: u64, allocations: u64) -> String {
    format_hit_count_with_worker(count, allocations, 0)
}

/// Format simulation-thread hit counts alongside optional allocations and off-thread worker hits
/// (e.g. `12× · 4w`, `12× +2a · 4w`, or `4w` when worker-only).
pub(super) fn format_hit_count_with_worker(count: u64, allocations: u64, worker_hits: u64) -> String {
    if count == 0 && allocations == 0 && worker_hits > 0 {
        return format!("{}w", compact_count(worker_hits));
    }
    let mut text = format!("{}×", compact_count(count));
    if allocations > 0 {
        text.push_str(&format!(" +{allocations}a"));
    }
    if worker_hits > 0 {
        text.push_str(&format!(" · {}w", compact_count(worker_hits)));
    }
    text
}

/// What the hit-count lane says of one line, put together when the counts are set so that painting
/// it allocates nothing.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct HeatLabel {
    /// Everything there is to say: `12× +2a · 4w`.
    full: String,
    /// Where the worker hits start in `full`, when simulation hits come before them.
    worker_at: Option<usize>,
    /// The count alone, for a lane that `full` does not fit.
    short: String,
}

impl HeatLabel {
    const SEPARATOR: &str = " · ";

    fn new(sample: LineHeat, worker_hits: u64) -> Self {
        let full = format_hit_count_with_worker(sample.count, sample.allocations, worker_hits);
        let worker_only = sample.count == 0 && sample.allocations == 0;
        Self {
            worker_at: full.find(Self::SEPARATOR).map(|at| at + Self::SEPARATOR.len()),
            short: if worker_only { full.clone() } else { format_hit_count(sample.count, 0) },
            full,
        }
    }
}

/// How strongly a line's heat tints the gutter: `t` is 0 for the coldest line and 1 for the hottest.
/// Little is enough: windows blend in linear light, where a tint over a dark ground shows at more
/// than twice its alpha, and the counts and line numbers on it have to stay readable.
fn heat_alpha(t: f32) -> f32 {
    0.01 + 0.09 * t * t
}

/// Where `hits` is between nothing and `most`, on a logarithmic scale.
fn heat_ratio(hits: u64, most: u64) -> f32 {
    ((1.0 + hits as f32).ln() / (1.0 + most as f32).ln()).clamp(0.0, 1.0)
}

/// Where the strip of marks starts in from the editor's left edge.
const MARKER_INSET: f32 = 3.;
const MARKER_W: f32 = 18.0;
const TELEMETRY_W: f32 = 44.0;
/// The room kept on either side of the text in the hit-count lane.
const TELEMETRY_PAD: f32 = 3.0;
const NUMBER_GAP: f32 = 8.0;
const FOLD_W: f32 = 16.0;
/// Room after a margin picture.
const PICTURE_GAP: f32 = 4.0;
/// The text size the editor starts at, what `set_most_gutter_scale` is a multiple of.
pub(super) const DEFAULT_FONT_PX: f32 = 14.;

#[derive(Clone, Default)]
pub(super) struct Gutter {
    marks: HashMap<usize, BreakpointMark>,
    action: Option<(usize, bool)>,
    action_bounds: Cell<Option<Rect>>,
    interactive: bool,
    hover: Option<usize>,
    in_gutter: bool,
    pub(super) fold_alpha: f32,
    pressed: Option<usize>,
    action_pressed: bool,
    redraw: bool,
    changes: Vec<LineChange>,
    changed: HashMap<usize, LineChangeKind>,
    deleted: HashSet<usize>,
    change_presses: bool,
    change_pressed: Option<LineChange>,
    diff_numbers: Option<(Vec<u32>, Vec<u32>)>,
    diff_biggest: u32,
    most_scale: f32,
    heat: HashMap<usize, LineHeat>,
    heat_max: u64,
    worker_heat: HashMap<usize, u64>,
    worker_heat_max: u64,
    heat_labels: HashMap<usize, HeatLabel>,
    exec_marker: Option<(usize, ExecutionMarkerKind)>,
    line_values: HashMap<usize, Vec<InlineLineValue>>,
    /// Small pictures the host shows beside lines, in line order.
    pictures: Vec<(usize, Image)>,
}

#[derive(Default)]
pub(super) struct GutterLanes {
    pub(super) width: f32,
    pub(super) number_right: f32,
    pub(super) fold_left: f32,
    telemetry_width: f32,
    picture_width: f32,
}

impl GutterLanes {
    fn telemetry(&self, x: f32, y: f32, height: f32) -> Rect {
        Rect::new(x + MARKER_INSET + MARKER_W, y, self.telemetry_width, height)
    }
}

impl Gutter {
    fn label_heat(&mut self) {
        self.heat_labels.clear();
        for (&line, &sample) in &self.heat {
            let worker_hits = self.worker_heat.get(&line).copied().unwrap_or(0);
            self.heat_labels.insert(line, HeatLabel::new(sample, worker_hits));
        }
    }

    /// Whether the marks that belong to the text are those of another gutter.
    pub(super) fn same_marks(&self, other: &Self) -> bool {
        self.marks == other.marks
            && self.changes == other.changes
            && self.exec_marker == other.exec_marker
            && self.heat == other.heat
            && self.worker_heat == other.worker_heat
            && self.line_values == other.line_values
    }

    pub(super) fn take_marks_of(&mut self, other: &Self) {
        self.marks.clone_from(&other.marks);
        self.changes.clone_from(&other.changes);
        self.changed.clone_from(&other.changed);
        self.deleted.clone_from(&other.deleted);
        self.exec_marker = other.exec_marker;
        self.heat.clone_from(&other.heat);
        self.heat_max = other.heat_max;
        self.worker_heat.clone_from(&other.worker_heat);
        self.worker_heat_max = other.worker_heat_max;
        self.heat_labels.clone_from(&other.heat_labels);
        self.line_values.clone_from(&other.line_values);
        self.redraw = true;
    }

    pub(super) fn ask_redraw(&mut self) {
        self.redraw = true;
    }

    pub(super) fn take_redraw(&mut self) -> bool {
        std::mem::take(&mut self.redraw)
    }
}

impl CodeEditor {
    /// The lines that changed since some version of them, a bar down the gutter between the
    /// numbers and the code: the theme's success colour for added, warning for modified, danger for
    /// removed, and a wedge of danger where lines were taken out. The host works them out and keeps
    /// them up as the text changes, the editor only shows them. Empty for none.
    pub fn set_line_changes(&mut self, changes: Vec<LineChange>) {
        let g = &mut self.gutter;
        g.changed.clear();
        g.deleted.clear();
        for change in &changes {
            if change.kind == LineChangeKind::Deleted {
                g.deleted.insert(change.line);
            } else {
                for line in change.line..change.line.saturating_add(change.count) {
                    g.changed.insert(line, change.kind);
                }
            }
        }
        g.changes = changes;
        g.redraw = true;
    }

    pub fn line_changes(&self) -> &[LineChange] {
        &self.gutter.changes
    }

    /// A diff's two columns of numbers: every line's in the old version and in the new one,
    /// counted from 1 and 0 where the line is not in one of them (a line taken out has no new
    /// number). Without old ones there is one column, for lines that come from elsewhere. `None` for
    /// the one column of the lines' own numbers.
    pub fn set_diff_line_numbers(&mut self, numbers: Option<(Vec<u32>, Vec<u32>)>) {
        let g = &mut self.gutter;
        g.diff_biggest = numbers.as_ref().map_or(0, |(old, new)| {
            old.iter().chain(new).copied().max().unwrap_or(0)
        });
        g.diff_numbers = numbers;
        g.redraw = true;
    }

    pub fn diff_line_numbers(&self) -> Option<(&[u32], &[u32])> {
        self.gutter
            .diff_numbers
            .as_ref()
            .map(|(old, new)| (old.as_slice(), new.as_slice()))
    }

    /// The largest scale the gutter's numbers and marks are drawn at, as a multiple of the
    /// editor's default text size, 0 for no limit: zoomed in a long way, the code grows and the
    /// gutter stops at this instead of growing its numbers far past what anybody needs to read.
    pub fn set_most_gutter_scale(&mut self, scale: f32) {
        self.gutter.most_scale = if scale.is_finite() { scale.max(0.) } else { 0. };
        self.gutter.redraw = true;
    }

    pub fn most_gutter_scale(&self) -> f32 {
        self.gutter.most_scale
    }

    /// The changed lines by kind and the lines lost text was taken out before, for the minimap.
    pub(super) fn change_marks(&self) -> (&HashMap<usize, LineChangeKind>, &HashSet<usize>) {
        (&self.gutter.changed, &self.gutter.deleted)
    }

    /// The text size of the gutter's numbers.
    pub(super) fn gutter_px(&self) -> f32 {
        let most = self.gutter.most_scale;
        if most > 0. {
            self.font_px.min(most * DEFAULT_FONT_PX)
        } else {
            self.font_px
        }
    }

    /// How many digits a column of numbers is wide at the least: two keeps files under 100 lines
    /// compact without jumping on early edits.
    pub(super) fn number_digits(&self) -> usize {
        let biggest = if self.gutter.diff_numbers.is_some() {
            self.gutter.diff_biggest as usize
        } else {
            self.biggest_number()
        };
        (biggest.checked_ilog10().unwrap_or(0) as usize + 1).max(2)
    }

    pub(super) fn diff_columns(&self) -> Option<(&[u32], &[u32])> {
        self.diff_line_numbers()
    }

    /// Whether a press on a change's bar or wedge is the host's (`on_change_pressed` or
    /// `take_change_press`) instead of the line's selection and the chevron's fold. Setting
    /// `on_change_pressed` does the same.
    pub fn set_change_presses(&mut self, on: bool) {
        self.gutter.change_presses = on;
    }

    pub fn take_change_press(&mut self) -> Option<LineChange> {
        self.gutter.change_pressed.take()
    }

    /// The marks lines were given by the host (a log point is the one a breakpoint's own fields do
    /// not say). Breakpoints that are off or have a condition are drawn as such without an entry.
    pub fn set_breakpoint_marks(&mut self, marks: HashMap<usize, BreakpointMark>) {
        self.gutter.marks = marks;
        self.gutter.redraw = true;
    }

    pub fn breakpoint_marks(&self) -> &HashMap<usize, BreakpointMark> {
        &self.gutter.marks
    }

    /// The mark a breakpoint on a line is drawn with, plain for a line with none. What the host
    /// said is joined with what the breakpoint itself says (off, a condition).
    pub fn breakpoint_mark(&self, line: usize) -> BreakpointMark {
        let mut mark = self
            .gutter
            .marks
            .get(&line)
            .copied()
            .unwrap_or(BreakpointMark::PLAIN);
        if let Some(bp) = self.services.breakpoints().iter().find(|b| b.line == line) {
            if !bp.enabled {
                mark = mark | BreakpointMark::DISABLED;
            }
            if bp.condition.as_deref().is_some_and(|c| !c.is_empty()) {
                mark = mark | BreakpointMark::CONDITIONAL;
            }
        }
        mark
    }

    /// Whether the strip answers presses and shows the pointer's faint dot. Setting
    /// `on_gutter_pressed` does the same.
    pub fn set_gutter_interactive(&mut self, interactive: bool) {
        self.gutter.interactive = interactive;
        self.gutter.hover = None;
        self.gutter.redraw = true;
    }

    pub fn gutter_interactive(&self) -> bool {
        self.gutter.interactive || self.on_gutter_pressed.is_some()
    }

    /// The line a press on the strip last came from when no `on_gutter_pressed` took it.
    pub fn take_gutter_press(&mut self) -> Option<usize> {
        self.gutter.pressed.take()
    }

    /// The line the lightbulb is drawn on, and whether its fix is the one the server would pick
    /// itself (drawn with a spark). `None` draws nothing. The host keeps it, the caret's line as a
    /// rule, and answers a press with `on_action_pressed` or `take_action_press`.
    pub fn set_action_line(&mut self, line: Option<usize>, preferred: bool) {
        let action = line.map(|l| (l, preferred));
        if self.gutter.action != action {
            self.gutter.action = action;
            self.gutter.redraw = true;
        }
    }

    pub fn action_line(&self) -> Option<usize> {
        self.gutter.action.map(|(line, _)| line)
    }

    pub fn action_preferred(&self) -> bool {
        self.gutter.action.is_some_and(|(_, preferred)| preferred)
    }

    pub fn take_action_press(&mut self) -> bool {
        std::mem::take(&mut self.gutter.action_pressed)
    }

    /// Where the lightbulb was last painted, `None` when it was not (no line, out of sight).
    pub fn action_bounds(&self) -> Option<Rect> {
        self.gutter.action_bounds.get()
    }

    /// The line whose breakpoint strip a point is over, so a right click there can be the
    /// breakpoint's own menu rather than the code's. `None` anywhere else and for a host that has
    /// not asked for presses.
    pub fn breakpoint_line_at(&self, point: Vec2) -> Option<usize> {
        if !self.gutter_interactive() {
            return None;
        }
        let (bounds, font) = self.cache.borrow().painted_view.clone()?;
        self.strip_line(bounds, &font, point)
    }

    /// Whether a point is on the lightbulb, its column of marks on the line it is drawn on.
    pub fn action_at(&self, point: Vec2) -> bool {
        let Some(line) = self.action_line() else {
            return false;
        };
        let Some((bounds, font)) = self.cache.borrow().painted_view.clone() else {
            return false;
        };
        self.strip_line(bounds, &font, point) == Some(line)
    }

    fn mark_side(&self, font: &Font) -> f32 {
        (self.effective_line_height(font) * (self.gutter_px() / self.font_px.max(1.)) * 0.65)
            .round()
            .clamp(8., 16.)
    }

    pub(super) fn gutter_lanes(&self, font: &Font) -> GutterLanes {
        if !self.line_numbers {
            return GutterLanes::default();
        }
        let debug = !self.gutter.marks.is_empty()
            || !self.services.breakpoints().is_empty()
            || self.execution_line.is_some()
            || self.gutter.exec_marker.is_some()
            || !self.gutter.heat.is_empty()
            || !self.gutter.line_values.is_empty();
        let telemetry_width = if debug { TELEMETRY_W } else { 0.0 };
        let digits = self.number_digits();
        let digits = if self.diff_columns().is_some_and(|(old, _)| !old.is_empty()) {
            digits * 2 + 1
        } else {
            digits
        };
        let number_width = font.measure("0", self.gutter_px()).x * digits as f32;
        let picture_width = if self.gutter.pictures.is_empty() {
            0.0
        } else {
            self.mark_side(font) + PICTURE_GAP
        };
        let number_right =
            MARKER_INSET + MARKER_W + telemetry_width + picture_width + NUMBER_GAP + number_width;
        let fold_left = number_right + 4.0;
        GutterLanes {
            width: fold_left + FOLD_W + super::FOLD_TEXT_GAP,
            number_right,
            fold_left,
            telemetry_width,
            picture_width,
        }
    }

    /// Small pictures shown in the margin beside their lines, one a line at most. Empty takes
    /// them away again.
    pub fn set_line_pictures(&mut self, pictures: &[(usize, Image)]) {
        let g = &mut self.gutter;
        if g.pictures.is_empty() && pictures.is_empty() {
            return;
        }
        g.pictures.clear();
        g.pictures.extend_from_slice(pictures);
        g.pictures.sort_by_key(|(line, _)| *line);
        g.pictures.dedup_by_key(|(line, _)| *line);
        g.redraw = true;
    }

    /// The lines that have a picture in the margin, with it.
    pub fn line_pictures(&self) -> &[(usize, Image)] {
        &self.gutter.pictures
    }

    /// Where the picture of a row at `y` goes, fitted in the lane with its own shape kept.
    fn picture_bounds(&self, x: f32, y: f32, row_h: f32, size: Vec2, lanes: &GutterLanes) -> Rect {
        let side = (lanes.picture_width - PICTURE_GAP).min(row_h).max(1.0);
        let fitted = size * (side / size.x.max(size.y).max(1.0));
        let centre = Vec2::new(
            x + MARKER_INSET + MARKER_W + lanes.telemetry_width + side * 0.5,
            y + row_h * 0.5,
        );
        Rect::from_min_size((centre - fitted * 0.5).round(), fitted)
    }

    /// The line of the row a point is on, when the point is in the strip of marks and the row is a
    /// line of the source (not a lens, a prediction preview or a slot kept for a host widget).
    fn strip_line(&self, bounds: Rect, font: &Font, point: Vec2) -> Option<usize> {
        if !self.line_numbers
            || point.x < bounds.x
            || point.x >= bounds.x + MARKER_INSET + MARKER_W
            || point.y < bounds.y
            || point.y >= bounds.bottom()
        {
            return None;
        }
        let h = self.effective_line_height(font);
        let index = ((point.y - bounds.y + self.scroll.get().y) / h).floor();
        if index < 0. {
            return None;
        }
        let (_, rows) = self.visible_rows_in_window(bounds, font, index as usize, 1);
        let row = rows.first()?;
        if row.block.is_some() || row.preview.is_some() || row.above_lens {
            return None;
        }
        Some(row.line)
    }

    /// A press in the gutter. The lightbulb's goes ahead of the strip's, the strip's ahead of the
    /// chevron and the whole-line press the caller falls back to.
    pub(super) fn press_gutter(&mut self, bounds: Rect, font: &Font, point: Vec2) -> bool {
        let Some(line) = self.strip_line(bounds, font, point) else {
            return false;
        };
        if self.gutter.action.is_some_and(|(l, _)| l == line) {
            match &mut self.on_action_pressed {
                Some(callback) => callback(),
                None => self.gutter.action_pressed = true,
            }
            return true;
        }
        if !self.gutter_interactive() {
            return false;
        }
        match &mut self.on_gutter_pressed {
            Some(callback) => callback(line),
            None => self.gutter.pressed = Some(line),
        }
        true
    }

    pub(super) fn gutter_cursor(&self, bounds: Rect, font: &Font, point: Vec2) -> bool {
        let Some(line) = self.strip_line(bounds, font, point) else {
            return false;
        };
        self.gutter_interactive() || self.action_line() == Some(line)
    }

    pub(super) fn hover_gutter(&mut self, bounds: Rect, font: &Font, point: Vec2) -> bool {
        let gw = self.gutter_width(font);
        let in_gutter = bounds.contains(point) && point.x < bounds.x + gw + 8.0;
        let in_changed = self.gutter.in_gutter != in_gutter;
        self.gutter.in_gutter = in_gutter;
        let hover = if self.gutter_interactive() {
            self.strip_line(bounds, font, point)
        } else {
            None
        };
        (std::mem::replace(&mut self.gutter.hover, hover) != hover) || in_changed
    }

    pub(super) fn tick_fold_alpha(&mut self, dt: f32) -> bool {
        let target = if self.gutter.in_gutter { 1.0 } else { 0.0 };
        let speed = crate::Appearance::motion_speed();
        if speed <= 0.0 {
            let changed = (self.gutter.fold_alpha - target).abs() > 0.001;
            self.gutter.fold_alpha = target;
            return changed;
        }
        let step = dt.max(0.0) * speed / crate::motion::MotionTokens::DEFAULT.fast;
        let next = if target > self.gutter.fold_alpha {
            (self.gutter.fold_alpha + step).min(1.0)
        } else {
            (self.gutter.fold_alpha - step).max(0.0)
        };
        let changed = (next - self.gutter.fold_alpha).abs() > 0.0005;
        self.gutter.fold_alpha = next;
        changed
    }

    /// The worst thing wrong on a line, `Some(true)` for a warning, `Some(false)` for an error. A
    /// hint or a note is no mark at all.
    fn line_mark(&self, line: usize, syntax_error_line: Option<usize>) -> Option<bool> {
        if syntax_error_line == Some(line + 1) {
            return Some(false);
        }
        let mut found = None;
        for d in self.services.diagnostics() {
            if d.range.start.line != line {
                continue;
            }
            match d.severity {
                DiagnosticSeverity::Error => return Some(false),
                DiagnosticSeverity::Warning => found = Some(true),
                _ => {}
            }
        }
        found
    }

    /// A press on the bar or the wedge of a change, handed to whoever wants it. False when it was
    /// not on one.
    pub(super) fn press_change(&mut self, bounds: Rect, font: &Font, point: Vec2) -> bool {
        if (!self.gutter.change_presses && self.on_change_pressed.is_none())
            || self.gutter.changes.is_empty()
            || !self.line_numbers
        {
            return false;
        }
        let code = self.text_origin_x(bounds, font);
        let zone = self.mono_advance(font) * 0.8;
        if point.x >= code || point.x < code - zone {
            return false;
        }
        let line = self.point_to_position(bounds, font, point).line;
        let Some(change) = self.gutter.changes.iter().copied().find(|c| {
            if c.kind == LineChangeKind::Deleted {
                line == c.line || line + 1 == c.line
            } else {
                line >= c.line && line < c.line.saturating_add(c.count)
            }
        }) else {
            return false;
        };
        match &mut self.on_change_pressed {
            Some(callback) => callback(change),
            None => self.gutter.change_pressed = Some(change),
        }
        true
    }

    /// The bar of a changed line on one of its rows, and the wedge of lines taken out above its
    /// first row. A folded line has the bar of anything changed that is folded away under it.
    pub(super) fn paint_line_change(
        &self,
        canvas: &mut Canvas,
        theme: &Theme,
        code_x: f32,
        y: f32,
        row_h: f32,
        line: usize,
        first_row: bool,
        last_row: bool,
    ) {
        let g = &self.gutter;
        if g.changed.is_empty() && g.deleted.is_empty() {
            return;
        }
        let width = (self.font_px * 0.2).round().max(2.);
        let right = code_x - 1.5;
        let (mut hidden_change, mut hidden_delete) = (false, false);
        if let Some(&(_, end)) = self.folded.iter().find(|&&(start, _)| start == line) {
            for under in line + 1..=end {
                hidden_change |= g.changed.contains_key(&under);
                hidden_delete |= g.deleted.contains(&under);
            }
        }
        let colour = |kind| match kind {
            LineChangeKind::Added => theme.success,
            LineChangeKind::Removed => theme.danger,
            _ => theme.warning(),
        };
        if hidden_change {
            canvas.fill_rect(Rect::new(right - width, y, width, row_h), theme.warning());
        } else if let Some(&kind) = g.changed.get(&line) {
            canvas.fill_rect(Rect::new(right - width, y, width, row_h), colour(kind));
        }
        let half = (row_h * 0.16).round().max(2.);
        let wedge = width * 4.;
        if first_row && (g.deleted.contains(&line) || hidden_delete) {
            canvas.fill_rect(
                Rect::new(right - wedge, y - half, wedge, half * 2.),
                theme.danger,
            );
        }
        // Lines taken out at the very end of the text have no line after them: their wedge is
        // under the last one.
        if last_row
            && line + 1 == self.doc.line_count()
            && g.deleted.contains(&self.doc.line_count())
        {
            canvas.fill_rect(
                Rect::new(right - wedge, y + row_h - half, wedge, half * 2.),
                theme.danger,
            );
        }
    }

    pub(super) fn begin_gutter_paint(&self) {
        self.gutter.action_bounds.set(None);
    }

    /// Sets the per-line execution counts that tint the gutter and fill its hit-count lane.
    pub fn set_line_heat(&mut self, heat: Option<Vec<LineHeat>>) {
        let g = &mut self.gutter;
        g.heat.clear();
        g.heat_max = 0;
        g.worker_heat.clear();
        g.worker_heat_max = 0;
        if let Some(samples) = heat {
            for sample in samples {
                let worker_hits = sample.worker_hits();
                if sample.count > g.heat_max {
                    g.heat_max = sample.count;
                }
                if worker_hits > g.worker_heat_max {
                    g.worker_heat_max = worker_hits;
                }
                if worker_hits > 0 {
                    g.worker_heat.insert(sample.line, worker_hits);
                }
                if sample.count > 0 || sample.allocations > 0 || worker_hits > 0 {
                    g.heat.insert(sample.line, sample);
                }
            }
        }
        g.label_heat();
        g.redraw = true;
    }

    /// Sets off-thread worker hit counts directly by logical line without using `LineHeat`'s
    /// backward-compatible side table.
    pub fn set_line_worker_heat(&mut self, hits: impl IntoIterator<Item = (usize, u64)>) {
        let g = &mut self.gutter;
        g.worker_heat.clear();
        g.worker_heat_max = 0;
        for (line, count) in hits {
            if count > 0 {
                g.worker_heat.insert(line, count);
                if count > g.worker_heat_max {
                    g.worker_heat_max = count;
                }
                g.heat.entry(line).or_insert(LineHeat {
                    line,
                    count: 0,
                    allocations: 0,
                });
            }
        }
        g.label_heat();
        g.redraw = true;
    }

    /// Sets the active execution marker lane arrow & row tint (`Live`, `Rewound`, or `Fault`).
    pub fn set_execution_marker(&mut self, marker: Option<(usize, ExecutionMarkerKind)>) {
        let line = marker.map(|(line, _)| line as u32);
        if self.gutter.exec_marker != marker || self.execution_line != line {
            self.gutter.exec_marker = marker;
            self.execution_line = line;
            self.gutter.redraw = true;
        }
    }

    #[must_use]
    pub fn execution_marker(&self) -> Option<(usize, ExecutionMarkerKind)> {
        self.gutter.exec_marker
    }

    /// Sets inline trailing runtime value ghosts (capped to 3 items per line during paint).
    pub fn set_line_values(&mut self, values: Vec<InlineLineValue>) {
        let g = &mut self.gutter;
        g.line_values.clear();
        for v in values {
            if !v.text.is_empty() {
                g.line_values.entry(v.line).or_default().push(v);
            }
        }
        g.redraw = true;
    }

    /// How large the values behind the lines are written. They are words, not code.
    fn value_px(&self) -> f32 {
        (self.font_px - 1.5).max(10.0)
    }

    /// The values of a line that fit between the end of its code and `right`, with where each begins and how wide it is.
    pub fn line_values_between(
        &self,
        line: usize,
        end: f32,
        right: f32,
    ) -> impl Iterator<Item = (&InlineLineValue, f32, f32)> {
        const MOST: usize = 3;
        let (font, px) = (Font::ui(), self.value_px());
        let values = self.gutter.line_values.get(&line);
        let mut x = end;
        values
            .into_iter()
            .flatten()
            .take(MOST)
            .map_while(move |value| {
                let from = x + space::EDGE;
                let width = font.measure(&value.text, px).x;
                x = from + width;
                (x <= right).then_some((value, from, width))
            })
    }

    pub(super) fn paint_line_values(
        &self,
        canvas: &mut Canvas,
        theme: &Theme,
        line: usize,
        end: f32,
        right: f32,
        y: f32,
        row_h: f32,
    ) {
        let (font, px) = (Font::ui(), self.value_px());
        let y = y + (row_h - font.line_height(px)) * 0.5;
        for (value, x, _) in self.line_values_between(line, end, right) {
            let ink = if value.changed {
                theme.held()
            } else {
                theme.quiet()
            };
            canvas.text(&font, &value.text, Vec2::new(x, y), px, ink);
        }
    }

    /// The marks of one logical line, on its first visual row.
    pub(super) fn paint_gutter_marks(
        &self,
        canvas: &mut Canvas,
        theme: &Theme,
        bounds: Rect,
        font: &Font,
        y: f32,
        row_h: f32,
        line: usize,
        syntax_error_line: Option<usize>,
        lanes: &GutterLanes,
    ) {
        // The heat of the line, a light tint over the whole gutter: from the theme's dim ink over
        // its warning colour to its danger colour, or cyan for off-thread workers. A line that ran
        // on both is half and half.
        let sim_hits = self.gutter.heat.get(&line).map_or(0, |s| s.count);
        let worker_hits = self.gutter.worker_heat.get(&line).copied().unwrap_or(0);
        let sim_tint = (sim_hits > 0).then(|| {
            let t = heat_ratio(sim_hits, self.gutter.heat_max);
            let hue = if t < 0.45 {
                theme.quiet()
            } else if t < 0.8 {
                color_mix(theme.quiet(), theme.warning(), (t - 0.45) / 0.35)
            } else {
                color_mix(theme.warning(), theme.danger, (t - 0.8) / 0.2)
            };
            hue.with_alpha(heat_alpha(t))
        });
        let worker_tint = (worker_hits > 0).then(|| {
            WORKER_HEAT_COLOR.with_alpha(heat_alpha(heat_ratio(worker_hits, self.gutter.worker_heat_max)))
        });
        let tinted = lanes.fold_left + FOLD_W;
        match (sim_tint, worker_tint) {
            (Some(sim), Some(worker)) => {
                let half = tinted * 0.5;
                canvas.fill_rect(Rect::new(bounds.x, y, half, row_h), sim);
                canvas.fill_rect(Rect::new(bounds.x + half, y, tinted - half, row_h), worker);
            }
            (Some(tint), None) | (None, Some(tint)) => {
                canvas.fill_rect(Rect::new(bounds.x, y, tinted, row_h), tint);
            }
            (None, None) => {}
        }

        if let Ok(found) = self
            .gutter
            .pictures
            .binary_search_by_key(&line, |(line, _)| *line)
        {
            let image = &self.gutter.pictures[found].1;
            let at = self.picture_bounds(bounds.x, y, row_h, image.size(), lanes);
            canvas.image(image, at, Color::WHITE);
        }

        let side = self.mark_side(font);
        let slot = Rect::new(
            bounds.x + MARKER_INSET + (MARKER_W - side) * 0.5,
            y + (row_h - side) * 0.5,
            side,
            side,
        );
        let centre = Vec2::new(slot.x + side * 0.5, slot.y + side * 0.5);
        // P0-7 fix: draw breakpoints from BOTH gutter.marks AND services.breakpoints().
        let has_mark = self.gutter.marks.contains_key(&line);
        let breakpoint = has_mark || self.services.breakpoints().iter().any(|b| b.line == line);
        let mark = self.breakpoint_mark(line);
        let action = self.gutter.action.filter(|&(l, _)| l == line);
        let wrong = self.line_mark(line, syntax_error_line);
        let pointing = self.gutter_interactive() && self.gutter.hover == Some(line);
        let red = theme.danger;
        let amber = theme.warning();

        // Lane 2: Breakpoint / conditional / logpoint dot, lightbulb, or diagnostic mark.
        if breakpoint && !mark.is_plain() {
            let colour = if mark.contains(BreakpointMark::UNBOUND) { theme.quiet() } else { red };
            paint_breakpoint_mark(canvas, centre, side, mark, colour, theme.panel());
        } else if let Some((_, preferred)) = action.filter(|_| !breakpoint) {
            paint_lightbulb(canvas, centre, side, preferred, amber);
            self.gutter.action_bounds.set(Some(slot));
        } else if breakpoint || pointing {
            let radius = (side * 0.34).max(2.5);
            let colour = if breakpoint {
                red
            } else {
                red.with_alpha(0.35)
            };
            canvas.circle(centre, radius, colour);
        } else if let Some(warning) = wrong {
            if warning {
                paint_warning(canvas, centre, side, amber, theme.panel());
            } else {
                paint_error(canvas, centre, side, red, theme.panel());
            }
        }

        let exec = self
            .gutter
            .exec_marker
            .filter(|&(l, _)| l == line)
            .map(|(_, k)| k)
            .or_else(|| {
                (self.execution_line.map(|n| n as usize) == Some(line))
                    .then_some(ExecutionMarkerKind::Live)
            });
        if let Some(kind) = exec {
            let arrow_side = if breakpoint {
                // Keep the breakpoint visible around the smaller execution glyph.
                let ring = slot.expand(1.0);
                canvas.rounded_rect(ring, ring.width * 0.5, theme.panel());
                canvas.stroke_rect(ring, ring.width * 0.5, 1.6, red);
                side * 0.70
            } else {
                side
            };
            match kind {
                ExecutionMarkerKind::Live => {
                    paint_exec_arrow(canvas, centre, arrow_side, theme.accent, true)
                }
                ExecutionMarkerKind::Rewound => {
                    paint_exec_arrow(canvas, centre, arrow_side, theme.info(), false)
                }
                ExecutionMarkerKind::Fault => {
                    paint_error(canvas, centre, arrow_side, red, theme.panel())
                }
            }
        }

        let telemetry = lanes.telemetry(bounds.x, y, row_h);
        if telemetry.width > 0.0
            && let Some(label) = self.gutter.heat_labels.get(&line)
        {
            let room = (telemetry.width - 2.0 * TELEMETRY_PAD).max(0.0);
            let mut px = (self.gutter_px() - 2.0).max(9.0);
            let mut text = label.full.as_str();
            let mut worker_at = label.worker_at;
            let mut width = font.measure(text, px).x;
            if width > room {
                (text, worker_at) = (&label.short, None);
                width = font.measure(text, px).x;
            }
            if width > room {
                // Smaller, never cut: half a number reads as another number.
                px = (px * room / width * 2.0).floor().max(2.0) * 0.5;
                width = font.measure(text, px).x;
            }
            let at = Vec2::new(
                telemetry.right() - TELEMETRY_PAD - width,
                y + (row_h - font.line_height(px)) * 0.5,
            );
            canvas.clipped(telemetry, |canvas| match worker_at {
                Some(cut) => {
                    let (sim, worker) = text.split_at(cut);
                    canvas.text(font, sim, at, px, theme.quiet());
                    let worker_x = at.x + font.measure(sim, px).x;
                    canvas.text(font, worker, Vec2::new(worker_x, at.y), px, WORKER_HEAT_COLOR);
                }
                None if sim_hits == 0 && worker_hits > 0 => {
                    canvas.text(font, text, at, px, WORKER_HEAT_COLOR);
                }
                None => {
                    canvas.text(font, text, at, px, theme.quiet());
                }
            });
        }
    }
}

fn color_mix(a: Color, b: Color, t: f32) -> Color {
    let t = t.clamp(0.0, 1.0);
    Color::rgba(
        a.r + (b.r - a.r) * t,
        a.g + (b.g - a.g) * t,
        a.b + (b.b - a.b) * t,
        a.a + (b.a - a.a) * t,
    )
}

fn paint_exec_arrow(canvas: &mut Canvas, c: Vec2, side: f32, colour: Color, filled: bool) {
    let w = (side * 0.48).max(4.0);
    let h = (side * 0.40).max(3.5);
    let p0 = Vec2::new(c.x - w * 0.6, c.y - h);
    let p1 = Vec2::new(c.x + w * 0.85, c.y);
    let p2 = Vec2::new(c.x - w * 0.6, c.y + h);
    if filled {
        canvas.fill_triangle(p0, p1, p2, colour);
    } else {
        canvas.stroke_polyline(&[p0, p1, p2], 1.4, colour, true);
    }
}

fn paint_breakpoint_mark(
    canvas: &mut Canvas,
    c: Vec2,
    side: f32,
    mark: BreakpointMark,
    colour: Color,
    cut: Color,
) {
    let r = side * 0.4;
    let off = mark.contains(BreakpointMark::DISABLED) || mark.contains(BreakpointMark::UNBOUND);
    let ring = (side * 0.1).max(1.2);
    if mark.contains(BreakpointMark::LOG) {
        let diamond = [
            Vec2::new(c.x, c.y - r * 1.1),
            Vec2::new(c.x + r * 1.1, c.y),
            Vec2::new(c.x, c.y + r * 1.1),
            Vec2::new(c.x - r * 1.1, c.y),
        ];
        if off {
            canvas.stroke_polyline(&diamond, ring, colour, true);
        } else {
            canvas.fill_convex_polygon(&diamond, colour);
        }
        return;
    }
    if off {
        canvas.stroke_rect(Rect::new(c.x - r, c.y - r, r * 2., r * 2.), r, ring, colour);
    } else {
        canvas.circle(c, r, colour);
    }
    if mark.contains(BreakpointMark::CONDITIONAL) {
        let ink = if off { colour } else { cut };
        let w = r * 0.9;
        let gap = r * 0.28;
        for dy in [-gap, gap] {
            canvas.line(
                Vec2::new(c.x - w * 0.5, c.y + dy),
                Vec2::new(c.x + w * 0.5, c.y + dy),
                (side * 0.09).max(1.),
                ink,
            );
        }
    }
}

fn paint_error(canvas: &mut Canvas, c: Vec2, side: f32, colour: Color, cut: Color) {
    let r = side * 0.42;
    canvas.circle(c, r, colour);
    let d = r * 0.4;
    let w = (side * 0.1).max(1.);
    canvas.line(c + Vec2::new(-d, -d), c + Vec2::new(d, d), w, cut);
    canvas.line(c + Vec2::new(-d, d), c + Vec2::new(d, -d), w, cut);
}

fn paint_warning(canvas: &mut Canvas, c: Vec2, side: f32, colour: Color, cut: Color) {
    let h = side * 0.44;
    canvas.fill_triangle(
        Vec2::new(c.x, c.y - h),
        Vec2::new(c.x - h * 1.1, c.y + h * 0.85),
        Vec2::new(c.x + h * 1.1, c.y + h * 0.85),
        colour,
    );
    let w = (side * 0.1).max(1.);
    canvas.line(
        Vec2::new(c.x, c.y - h * 0.25),
        Vec2::new(c.x, c.y + h * 0.3),
        w,
        cut,
    );
    canvas.circle(Vec2::new(c.x, c.y + h * 0.58), w * 0.6, cut);
}

fn paint_lightbulb(canvas: &mut Canvas, c: Vec2, side: f32, preferred: bool, colour: Color) {
    let r = side * 0.27;
    let bulb = Vec2::new(c.x, c.y - side * 0.1);
    canvas.circle(bulb, r, colour);
    let base = Rect::new(c.x - r * 0.6, bulb.y + r * 0.9, r * 1.2, side * 0.2);
    canvas.rounded_rect(base, 1., colour);
    if preferred {
        // The spark of the fix the server would pick itself.
        let w = (side * 0.08).max(1.);
        let from = Vec2::new(c.x + r * 1.1, bulb.y - r * 1.1);
        canvas.line(from, from + Vec2::new(side * 0.16, -side * 0.16), w, colour);
        canvas.line(from, from + Vec2::new(side * 0.2, 0.), w, colour);
        canvas.line(from, from + Vec2::new(0., -side * 0.2), w, colour);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn debug_lanes_keep_text_fixed_across_execution_and_telemetry_updates() {
        let mut editor = CodeEditor::new("one\ntwo\nthree");
        let font = Font::mono();
        let bounds = Rect::new(40.0, 20.0, 800.0, 600.0);
        let inactive_x = editor.text_origin_x(bounds, &font);
        editor.set_execution_line(Some(0));
        let debug_x = editor.text_origin_x(bounds, &font);
        assert!(debug_x > inactive_x);
        editor.set_execution_line(Some(1));
        assert_eq!(editor.text_origin_x(bounds, &font), debug_x);

        editor.services_mut().toggle_breakpoint(1);
        editor.set_execution_marker(None);
        assert_eq!(editor.text_origin_x(bounds, &font), debug_x);
        editor.set_line_heat(Some(vec![LineHeat {
            line: 2,
            count: u64::MAX,
            allocations: u64::MAX,
        }]));
        editor.set_execution_marker(Some((2, ExecutionMarkerKind::Rewound)));
        assert_eq!(editor.text_origin_x(bounds, &font), debug_x);

        let lanes = editor.gutter_lanes(&font);
        let telemetry = lanes.telemetry(bounds.x, bounds.y, 24.0);
        let number_left = bounds.x + lanes.number_right
            - font.measure("0", editor.gutter_px()).x * editor.number_digits() as f32;
        assert_eq!(telemetry.width, TELEMETRY_W);
        assert!((number_left - telemetry.right() - NUMBER_GAP).abs() < 0.001);

        editor.set_line_heat(None);
        editor.set_execution_line(None);
        assert_eq!(editor.text_origin_x(bounds, &font), debug_x);
        editor.services_mut().toggle_breakpoint(1);
        assert_eq!(editor.text_origin_x(bounds, &font), inactive_x);
    }

    #[test]
    fn worker_hits_format_and_render_in_gutter_heat_lane() {
        let plain = LineHeat {
            line: 0,
            count: 12,
            allocations: 0,
        };
        assert_eq!(plain.worker_hits(), 0);
        assert_eq!(format_hit_count_with_worker(12, 0, 0), "12×");
        assert_eq!(format_hit_count_with_worker(12, 0, 4), "12× · 4w");
        assert_eq!(format_hit_count_with_worker(12, 2, 4), "12× +2a · 4w");
        assert_eq!(format_hit_count_with_worker(0, 0, 1500), "1.5k w".replace(" ", ""));

        let mixed = LineHeat {
            line: 0,
            count: 12,
            allocations: 0,
        }
        .with_worker_hits(4);
        assert_eq!(mixed.worker_hits(), 4);
        let worker_only = LineHeat {
            line: 1,
            count: 0,
            allocations: 0,
        }
        .with_worker_hits(7);
        assert_eq!(worker_only.worker_hits(), 7);

        let mut editor = CodeEditor::new("a\nb\nc");
        editor.set_line_heat(Some(vec![mixed, worker_only]));
        assert_eq!(editor.gutter.heat_max, 12);
        assert_eq!(editor.gutter.worker_heat_max, 7);
        assert_eq!(editor.gutter.worker_heat.get(&0), Some(&4));
        assert_eq!(editor.gutter.worker_heat.get(&1), Some(&7));

        let cleared = worker_only.with_worker_hits(0);
        assert_eq!(cleared.worker_hits(), 0);
        let _ = mixed.with_worker_hits(0);

        let mut canvas = Canvas::new();
        let font = Font::mono();
        let theme = Theme::dark();
        let bounds = Rect::new(0.0, 0.0, 600.0, 200.0);
        let lanes = editor.gutter_lanes(&font);
        editor.paint_gutter_marks(&mut canvas, &theme, bounds, &font, 0.0, 20.0, 0, None, &lanes);
        editor.paint_gutter_marks(&mut canvas, &theme, bounds, &font, 20.0, 20.0, 1, None, &lanes);
        assert_eq!(lanes.telemetry_width, TELEMETRY_W);
    }

    #[test]
    fn heat_labels_are_ready_before_painting_and_have_a_short_form() {
        let mut editor = CodeEditor::new("a\nb\nc");
        editor.set_line_heat(Some(vec![LineHeat::new(0, 10, 10), LineHeat::new(1, 2400, 0)]));
        editor.set_line_worker_heat([(1, 3), (2, 7)]);
        let label = |line: usize| editor.gutter.heat_labels[&line].clone();
        assert_eq!((label(0).full.as_str(), label(0).short.as_str()), ("10× +10a", "10×"));
        let mixed = label(1);
        assert_eq!((mixed.full.as_str(), mixed.short.as_str()), ("2.4k× · 3w", "2.4k×"));
        assert_eq!(&mixed.full[mixed.worker_at.unwrap()..], "3w");
        assert_eq!((label(2).full.as_str(), label(2).worker_at), ("7w", None));
        editor.set_line_heat(None);
        assert!(editor.gutter.heat_labels.is_empty());
    }

    #[test]
    fn heat_tints_lightly_and_more_for_hotter_lines() {
        assert_eq!(heat_ratio(50, 50), 1.0);
        let ratios = [1, 10, 50].map(|hits| heat_ratio(hits, 50));
        assert!(ratios.is_sorted());
        for t in ratios {
            assert!((0.01..=0.1001).contains(&heat_alpha(t)), "{t}");
        }
        assert!(heat_ratio(u64::MAX, u64::MAX).is_finite());
    }

    #[test]
    fn values_behind_a_line_stand_apart_and_end_where_the_room_does() {
        let mut code = CodeEditor::new("a = b;\n");
        let value = |text: &str| InlineLineValue {
            line: 0,
            text: text.to_owned(),
            changed: false,
        };
        code.set_line_values(vec![value("a = 1"), value("b = 2"), value("c = 3"), value("d = 4")]);
        let places: Vec<_> = code.line_values_between(0, 100.0, 1000.0).collect();
        assert_eq!(places.len(), 3, "no more than that on one line");
        assert_eq!(places[0].1, 100.0 + space::EDGE);
        assert_eq!(places[1].1, places[0].1 + places[0].2 + space::EDGE);
        let [first, second] = [0, 1].map(|at| places[at].1 + places[at].2);
        assert_eq!(code.line_values_between(0, 100.0, second + 1.0).count(), 2);
        // None is cut, and what lies between two of them isn't there without the second.
        for right in [first + 1.0, first + space::EDGE, second - 1.0] {
            assert_eq!(code.line_values_between(0, 100.0, right).count(), 1, "{right}");
        }
        assert_eq!(code.line_values_between(0, 100.0, first - 1.0).count(), 0);
        assert_eq!(code.line_values_between(1, 100.0, 1000.0).count(), 0);
    }

    #[test]
    fn margin_pictures_get_a_lane_of_their_own_only_while_there_are_some() {
        let mut editor = CodeEditor::new("a\nb\nc");
        let font = Font::inter();
        let without = editor.gutter_lanes(&font).number_right;
        let picture = Image::from_rgba(2, 2, vec![255; 16], horizon_graphics::Filter::Nearest)
            .expect("a picture");
        editor.set_line_pictures(&[(2, picture.clone()), (0, picture)]);
        assert_eq!(editor.line_pictures()[0].0, 0);
        assert!(editor.gutter_lanes(&font).number_right > without);
        editor.set_line_pictures(&[]);
        assert_eq!(editor.gutter_lanes(&font).number_right, without);
    }
}
