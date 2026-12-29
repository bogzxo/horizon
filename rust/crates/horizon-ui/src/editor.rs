mod blocks;
mod completion;
pub use blocks::{BlankRows, BlockSpace};
mod annotations;
mod gutter;
mod heads;
mod pulse;
mod swatches;
mod text_drag;
mod peek;
mod rooms;
mod scroll_bars;
mod scrub;
pub use peek::{PeekAnswer, PeekPart, PeekPlace, PeekView};
pub use rooms::{ROOM_MAX_SHARE, ROOM_OWNER};
pub use scrub::{SCRUB_PUBLISHES_PER_SECOND, ScrubbedNumber};
pub use annotations::{AgentHint, JumpMarker};
pub use gutter::{BreakpointMark, LineChange, LineChangeKind};
pub use heads::LineHead;
pub use horizon_syntax::HidlSwatch;
pub use swatches::SwatchPick;
use pulse::MatchPulse;
mod caret;
mod clipboard;
mod folding;
mod hosting;
mod inlays;
mod links;
mod marks;
mod modal;
mod prediction;
mod reading;
mod shaped;
mod trail;
mod twin;
mod unusual;
pub use marks::SymbolMark;
pub use caret::{CaretStyle, FastCaret};
pub(crate) use inlays::InlaySource;
pub use modal::{ModalDialect, ModalMode};
mod find_bar;
mod languages;
mod overlays;
use folding::{FoldLine, Folder, Folds, FoldsBy};
use languages::Selection;
pub(crate) use overlays::map_semantic_kind;

use std::cell::{OnceCell, RefCell};
use std::ops::Range;
use std::sync::Arc;

use glam::Vec2;
use horizon_core::{Color, Rect};
use horizon_graphics::{Canvas, Font, TextOptions, TextWrap};
use horizon_input::{Event, InputEvent, Key, MouseButton, Phase, ScrollPhase, ScrollUnit};
use horizon_syntax::{
    BracketScope, FoldRange, Highlighter, Language, LanguageRegistry, SemanticIndex,
    SharedHighlightResult, SyntaxSpan, TextEdit as SyntaxTextEdit, TextMateHighlighter,
};
use horizon_text::{BoxCorner, Continues, PairRules, TextDocument, TextPosition};
use unicode_segmentation::UnicodeSegmentation;

use crate::accessibility::{AccessNode, Role};
use crate::commands::CaretReach;
use crate::look::parts;
use crate::scratch::{Digits, Scratch};
use crate::{Cursor, EventCtx, Paint, Widget};

use self::find_bar::{FindAction, FindField, FindState};
pub use self::gutter::{ExecutionMarkerKind, InlineLineValue, LineHeat};
pub use self::hosting::{FoldingRange, InlineHint, LineHighlight, RangeHighlight};
pub use self::links::{DEFINITION_BESIDE, GO_TO_DEFINITION, OPEN_ADDRESS};
pub use self::overlays::{CodeLensItem, WhitespaceMode};
use self::overlays::{
    BRACKETS_SEEN, LensHitRect, compute_bracket_pair, compute_bracket_scope,
    follow_edits, merged_line_spans, minimap_rect, minimap_rect_for_content, paint_bracket_match,
    paint_indent_guides, paint_lenses_for_line, paint_minimap, paint_rulers, paint_span_modifiers,
    paint_todo_highlights, paint_whitespace, rebuild_minimap_bars, sync_semantic_index,
    MinimapBar, MinimapCacheKey,
};

/// Breathing room between the fold chevron column and the first column of text.
const FOLD_TEXT_GAP: f32 = 6.0;
/// Above this line count, initial open lexes only the visible viewport plus lookahead.
const LARGE_FILE_LINES: usize = 1_500;
/// A screen of them. The rest is read behind the frames.
const INITIAL_HIGHLIGHT_WINDOW: usize = 100;
const HIGHLIGHT_LOOKAHEAD: usize = 200;
/// How many lines are read between two looks at the clock.
const READ_ON_LINES: usize = 50;
/// How many lines a frame looks for folds in, and measures the width of.
const LINES_A_FRAME: usize = 16_384;
/// How many seconds after the last scrolled or edited frame the reading goes on.
const READ_ON_REST: f32 = 0.1;
/// What a frame spends on the colours below an edit that changed them, such as one that opens a comment.
#[cfg(not(target_arch = "wasm32"))]
const READ_BEHIND_TIME: std::time::Duration = std::time::Duration::from_millis(1);
/// The most lines below an edit that get their new colours with it because they are on screen.
const GLIMPSE_LINES: usize = 1_000;

/// The columns a wrapped row of a line shows, and the part of the preedit text in it.
type WrapSlice = (usize, usize, Option<Range<usize>>);

crate::scratch::pooled!(VisualRow, WrapSlice);

#[derive(Clone, Debug)]
struct VisualRow {
    block: Option<Range<usize>>,
    line: usize,
    ime: Option<Range<usize>>,
    above_lens: bool,
    preview: Option<(usize, usize)>,
    start_col: usize,
    end_col: usize,
    is_last_row_of_line: bool,
    wrapped: bool,
}

#[derive(Default)]
struct EditorCache {
    font_id: usize,
    font_px_bits: u32,
    tab_size: usize,
    width_key: Option<(usize, u32, usize, u64)>,
    widths: Vec<f32>,
    /// How wide every character of plain text is, when they are all equally wide.
    cell: Option<f32>,
    wrap_ime: Option<(TextPosition, String)>,
    wrap_inlays: u64,
    max_width_version: u64,
    max_line_px: f32,
    /// How many lines `max_line_px` is the longest of. A long file is measured over several frames.
    widths_read: usize,
    lines_read_before: (usize, usize),

    folds_version: u64,
    folds_native_rev: u64,
    folds_language: Option<(Language, FoldsBy)>,
    folds: Folds,
    fold_lines: Vec<FoldLine>,
    /// Counts what changed in `fold_lines` or in the ranges of a server.
    folds_change: u64,
    /// Whether `folds` are only moved along since then.
    folds_stale: bool,
    folder: Folder,
    /// How many lines were looked at because of the folds.
    #[cfg(test)]
    fold_lines_seen: usize,
    /// How many of `fold_lines` were read. Frames read those of a long file piece by piece.
    folds_read: usize,

    semantic_index: SemanticIndex,
    rich_semantic_spans: overlays::RichSemanticSpans,
    semantic_version: u64,
    semantic_doc_version: u64,
    painted_versions: Option<(u64, u64)>,

    bracket_version: u64,
    bracket_caret: TextPosition,
    bracket_language: Option<Language>,
    /// How many lines had colours, without which a bracket in a string counts.
    bracket_read: usize,
    bracket_pair: Option<(TextPosition, TextPosition)>,
    bracket_scope: Option<BracketScope>,

    wrap_version: u64,
    wrap_width_bits: u32,
    wrap_counts: Vec<usize>,

    lens_hits: Vec<LensHitRect>,
    minimap_rows: Vec<usize>,
    minimap_bars: Vec<MinimapBar>,
    minimap_key: Option<MinimapCacheKey>,
    painted_view: Option<(Rect, Font)>,
}

impl EditorCache {
    /// The range that folds under a line. Of several that begin in it the first one does.
    fn fold_from(&self, line: usize) -> Option<FoldRange> {
        let at = self.folds.ranges.partition_point(|fold| fold.start < line);
        self.folds.ranges.get(at).copied().filter(|fold| fold.start == line)
    }
}

/// A caret that a jump brought into view.
#[derive(Clone, Copy)]
struct Revealed {
    caret: TextPosition,
    scroll: Vec2,
    view: Vec2,
    margin: f32,
    /// Rows came in or went since, perhaps above it.
    has_moved: bool,
}

/// A place in the text and how far it is from the top of the view, as long as nothing else scrolls.
#[derive(Clone, Copy)]
struct KeptPlace {
    at: TextPosition,
    from_top: f32,
    scroll: Vec2,
}

/// The range the wheel zooms the text of an editor within.
/// How high a row of code is by itself, taken times the size of its text.
pub const LINE_SPACING: f32 = 1.5;
const MIN_ZOOM_FONT: f32 = 8.0;
const MAX_ZOOM_FONT: f32 = 48.0;

pub struct CodeEditor {
    pub read_only: bool,
    /// Whether a text longer than the view scrolls on until its last line is at the top.
    pub scroll_past_end: bool,
    pub line_numbers: bool,
    pub highlight: bool,
    pub check_syntax: bool,
    /// Whether what is wrong with a line is written after its text. The line is tinted when it is not.
    pub problem_text: bool,
    pub background: Option<Color>,
    syntax_error: RefCell<Option<(u64, Option<horizon_hidl::Error>)>>,
    doc: TextDocument,
    blocks: RefCell<blocks::Blocks>,
    annotations: annotations::Annotations,
    gutter: gutter::Gutter,
    heads: heads::Heads,
    swatches: swatches::Swatches,
    room: rooms::Room,
    scrub: scrub::Scrub,
    hosting: hosting::Hosting,
    marks: marks::Marks,
    trail: trail::Trail,
    pub on_agent_hint_dismissed: Option<Box<dyn FnMut(&str)>>,
    /// A press on the strip of marks at the left of the gutter, with the line it was on.
    pub on_gutter_pressed: Option<Box<dyn FnMut(usize)>>,
    /// A press on the lightbulb the host asked for with `set_action_line`.
    pub on_action_pressed: Option<Box<dyn FnMut()>>,
    /// A press on the bar or the wedge of a change in the gutter, given the change.
    pub on_change_pressed: Option<Box<dyn FnMut(LineChange)>>,
    /// A press on the swatch of a colour written in the code, to pick another. Hand the new
    /// colour to `replace_swatch_color`.
    pub on_swatch_pressed: Option<Box<dyn FnMut(HidlSwatch)>>,
    execution_line: Option<u32>,
    language: Language,
    registry: LanguageRegistry,
    selection: Selection,
    registry_version: u64,
    plain_text: bool,
    folds_by: FoldsBy,
    highlighter: Highlighter,
    /// Empty until something asks for it, so an editor that is told its language after it is made reads its text
    /// once and not also as Rust.
    syntax: OnceCell<Syntax>,
    font_px: f32,
    /// How high a row is, taken times the size of the text.
    line_spacing: f32,
    /// The size the wheel zoomed to that the host has not taken.
    zoomed_font_px: Option<f32>,
    /// What a swipe has zoomed of the next pixel of font size.
    zoom_pixels: f32,
    scroll: std::cell::Cell<Vec2>,
    scroll_ease_y: crate::motion::SmoothScroll,
    /// A jump moved the caret and the next tick with a size brings it into view.
    reveal_pending: bool,
    /// How many pixels at the top of the view something lies over for the pending jump.
    reveal_below: f32,
    /// Which part of the view at its top and at its bottom isn't good enough for the pending jump.
    reveal_margin: f32,
    /// What the last jump left, so that the caret stays in view when a panel opens or rows come in above it.
    revealed: Option<Revealed>,
    scroll_dirty: bool,
    previous_scroll: std::cell::Cell<Vec2>,
    /// The whole place of the editor when it was painted last, with the room of the find bar.
    find_whole: std::cell::Cell<Option<Rect>>,
    /// What the next paint puts back to its place in the view, after the size of the text changed.
    kept_place: std::cell::Cell<Option<KeptPlace>>,
    /// Where the last frame stood in which version of the text, and the seconds since either changed.
    rested_at: Option<(Vec2, u64)>,
    rested: f32,
    match_pulse: Option<MatchPulse>,
    blink: f32,
    caret_visible: bool,
    dragging: bool,
    /// Where the pointer was last while text is chosen with it, and the keys held then.
    drag_at: Option<(Vec2, horizon_input::Modifiers)>,
    drag_anchor: Option<TextPosition>,
    /// Where a box starts that is drawn with this drag, which can be to the right of a line's end.
    drag_corner: Option<BoxCorner>,
    text_drag: Option<text_drag::TextDrag>,
    drag_word: Option<(TextPosition, TextPosition)>,
    minimap_dragging: bool,
    /// The thumb of a scroll bar that the pointer holds.
    held_bar: Option<scroll_bars::Held>,
    background_image: Option<horizon_graphics::Image>,
    background_opacity: f32,
    last_click_time: f64,
    last_click_pos: Vec2,
    click_count: u32,
    find: FindState,
    pub sticky_scroll: bool,
    folding: bool,
    folded: Vec<(usize, usize)>,
    /// The state of the editor whose text this one shows, see `follow`.
    followed: Option<twin::Followed>,
    external_folds_dirty: bool,
    snippet: Option<crate::snippets::SnippetSession>,
    services: crate::editor_services::EditorServices,
    completion_available: Option<Box<dyn Fn() -> bool>>,
    request_carets: Option<(u64, Vec<horizon_text::TextSelection>)>,

    // Editor view/editing features synced with C# CodeEditor.
    tab_size: usize,
    tab_moves_focus: bool,
    word_wrap: bool,
    wrap_width_hint: Option<f32>,
    minimap: bool,
    rulers: Vec<usize>,
    whitespace: WhitespaceMode,
    caret_look: caret::CaretLook,
    last_hit: Option<(u64, TextPosition, horizon_graphics::Affinity)>,
    paragraph_direction: std::cell::Cell<Option<(u64, usize, bool)>>,
    code_font: RefCell<Option<(Font, Font)>>,
    font_features: horizon_graphics::FontFeatures,
    split_ligatures_at_caret: bool,
    indent_guides: bool,
    bracket_scope_guides: bool,
    column_selection: bool,
    highlight_todos: bool,
    unicode_highlight: bool,
    in_a_field: bool,
    linked_editing: bool,
    continues_lines: bool,
    lenses: Vec<CodeLensItem>,
    /// The lines with a row of lenses over them, in order. Every line of a text is asked about when rows are counted.
    lines_under_lenses: Vec<usize>,
    hovered_lens: Option<usize>,
    /// What a click with Ctrl would lead to at the pointer, and what it was when the button went down.
    link: Option<links::CodeLink>,
    pressed_link: Option<links::CodeLink>,
    last_clicked_lens: Option<CodeLensItem>,

    // Active IME composition preedit text & UTF-8 selection/caret range.
    pub on_prediction_ended: Option<Box<dyn FnMut(bool)>>,
    pub on_prediction_typed_through: Option<Box<dyn FnMut()>>,
    pub prediction_takes_tab: bool,
    prediction_subtle: bool,
    prediction_peeking: bool,
    prediction: Option<prediction::Prediction>,
    modal: modal::Modal,
    composition_text: String,
    composition_cursor: Option<Range<usize>>,

    // Lazily updated caches for bounded per-frame paint & hit-testing.
    cache: RefCell<EditorCache>,
}

/// What the text was read as.
struct Syntax {
    /// `None` when the language has no grammar and `lexed` is used.
    textmate: Option<TextMateHighlighter>,
    lexed: SharedHighlightResult,
    truncated_lines: Vec<usize>,
    /// The version of the document that was read.
    version: u64,
    /// The lines read since somebody last took them, whether or not they came out different.
    fresh: RefCell<FreshLines>,
    /// Reads the rest of a long file.
    reader: reading::Reader,
    /// The lines on screen that the rest hasn't come to yet.
    glimpse: reading::HeldGlimpse,
}

/// Two stretches of lines, because the rest of a long file is read far away from the edits. One
/// stretch from the caret to there would be most of the file.
#[derive(Clone, Default)]
struct FreshLines([Range<usize>; 2]);

impl FreshLines {
    fn all() -> Self {
        Self([0..usize::MAX, 0..0])
    }
    fn add(&mut self, lines: Range<usize>) {
        if lines.is_empty() {
            return;
        }
        let join = |a: &Range<usize>, b: &Range<usize>| a.start.min(b.start)..a.end.max(b.end);
        let [a, b] = &mut self.0;
        if (*a).is_empty() {
            *a = lines;
        } else if (*b).is_empty() {
            *b = lines;
        } else if join(a, &lines).len() - a.len() <= join(b, &lines).len() - b.len() {
            *a = join(a, &lines);
        } else {
            *b = join(b, &lines);
        }
        // Lines in both would be looked at twice.
        if !(*b).is_empty() && a.start <= b.end && b.start <= a.end {
            self.0 = [join(a, b), 0..0];
        }
    }
    fn is_empty(&self) -> bool {
        self.0.iter().all(Range::is_empty)
    }
    /// Makes room for lines that moved by up to `by`.
    fn widen(&mut self, by: usize) {
        for lines in &mut self.0 {
            if !(*lines).is_empty() {
                *lines = lines.start.saturating_sub(by)..lines.end.saturating_add(by);
            }
        }
        let [a, b] = std::mem::take(&mut self.0);
        self.add(a);
        self.add(b);
    }
}

impl Syntax {
    fn new(textmate: Option<TextMateHighlighter>, version: u64) -> Self {
        Self {
            textmate,
            lexed: SharedHighlightResult {
                lines: Vec::new(),
                states: Vec::new(),
            },
            truncated_lines: Vec::new(),
            version,
            fresh: RefCell::new(FreshLines::all()),
            reader: Default::default(),
            glimpse: Default::default(),
        }
    }
    fn mark_fresh(&mut self, lines: Range<usize>) {
        self.fresh.get_mut().add(lines);
    }
    fn mark_all_fresh(&mut self) {
        *self.fresh.get_mut() = FreshLines::all();
    }
    /// Reads on until `end`, for a file whose text wasn't read all at once.
    fn read_through(&mut self, doc: &TextDocument, end: usize) {
        let Some(tm) = self.textmate.as_mut() else {
            return;
        };
        let before = tm.lexed_line_count();
        let read = tm.ensure_through(doc.lines(), end);
        let after = tm.lexed_line_count();
        // More read than was added means it began at the top again.
        if before + read == after {
            self.mark_fresh(before..after);
        } else {
            self.mark_all_fresh();
        }
    }
    /// How far the grammar has read, everything when there is none.
    fn lines_read(&self) -> usize {
        self.textmate
            .as_ref()
            .map_or(usize::MAX, TextMateHighlighter::lexed_line_count)
    }
    /// Whether lines still have the colours of before an edit.
    fn is_behind(&self) -> bool {
        self.first_behind().is_some()
    }
    /// Gives the lines up to `line` their new colours.
    fn read_behind_through(&mut self, doc: &TextDocument, line: usize) {
        while let Some(first) = self.first_behind().filter(|first| *first <= line) {
            self.read_behind(doc, line + 1 - first);
        }
    }
    fn first_behind(&self) -> Option<usize> {
        self.textmate.as_ref().and_then(TextMateHighlighter::first_behind)
    }
    /// Reads up to `most` of those lines.
    fn read_behind(&mut self, doc: &TextDocument, most: usize) {
        if let Some(read) = self.textmate.as_mut().and_then(|tm| tm.read_behind(doc.lines(), most)) {
            self.mark_fresh(read);
        }
    }
    /// Reads the lines of an edit and what it changes below them as far as `enough`.
    fn read_edit(&mut self, doc: &TextDocument, edit: SyntaxTextEdit, enough: usize) {
        let Some(tm) = self.textmate.as_mut() else {
            return;
        };
        let before = tm.lexed_line_count();
        let read = tm.read_edit_fast(doc.lines(), doc.version(), edit, enough);
        let after = tm.lexed_line_count();
        // Below what was read so far the edit changes nothing that is known.
        if edit.start_line >= before && read == 0 && after == before {
            return;
        }
        if before + edit.new_end_line != after + edit.old_end_line {
            self.mark_all_fresh();
            return;
        }
        // What was marked before the edit may have moved with it.
        let moved = edit.new_end_line.abs_diff(edit.old_end_line);
        if moved != 0 {
            self.fresh.get_mut().widen(moved);
        }
        self.mark_fresh(edit.start_line..edit.start_line + read);
    }
    fn read_all(&mut self, highlighter: &Highlighter, doc: &TextDocument) {
        self.mark_all_fresh();
        self.forget_ahead();
        if let Some(tm) = self.textmate.as_mut() {
            let lines = doc.lines();
            let window = if lines.len() > LARGE_FILE_LINES {
                INITIAL_HIGHLIGHT_WINDOW
            } else {
                lines.len()
            };
            tm.read_window(lines, doc.version(), window);
            self.lexed.lines = Vec::new();
            self.lexed.states = Vec::new();
        } else {
            self.lexed = highlighter.highlight_shared_lines(doc.lines());
        }
        self.sync_truncated();
        self.version = doc.version();
    }
    /// Drops what was read ahead, for a text that is read from the top again.
    fn forget_ahead(&mut self) {
        self.reader = Default::default();
        self.glimpse = Default::default();
    }
    fn sync_truncated(&mut self) {
        match &self.textmate {
            Some(tm) if tm.has_truncated_lines() => self.truncated_lines = tm.truncated_lines(),
            _ => self.truncated_lines.clear(),
        }
    }
    fn line(&self, line: usize) -> &[SyntaxSpan] {
        if let Some(tm) = &self.textmate {
            tm.span_at(line)
        } else {
            self.lexed.line(line).unwrap_or(&[])
        }
    }
}

impl CodeEditor {
    pub fn new(text: impl Into<String>) -> Self {
        let mut doc = TextDocument::from_text(&text.into());
        doc.move_to(TextPosition::new(0, 0), false);
        let language = Language::Rust;
        Self::apply_language_comments(&mut doc, language);
        let registry = LanguageRegistry::new();
        let highlighter = Highlighter::new(language).with_fence_delegation(true);
        let mut services = crate::editor_services::EditorServices::new();
        services.set_defer_snippet_expansion(true);
        services.set_paint_semantic_underlines(false);
        services.set_paint_breakpoint_dots(false);
        services.set_tab_width(4.0);
        Self {
            doc,
            blocks: Default::default(),
            annotations: Default::default(),
            gutter: Default::default(),
            heads: Default::default(),
            swatches: Default::default(),
            room: Default::default(),
            scrub: Default::default(),
            marks: Default::default(),
            trail: Default::default(),
            hosting: Default::default(),
            on_agent_hint_dismissed: None,
            on_gutter_pressed: None,
            on_action_pressed: None,
            on_change_pressed: None,
            on_swatch_pressed: None,
            execution_line: None,
            language,
            registry_version: registry.version(),
            selection: Selection::Builtin(language),
            plain_text: false,
            folds_by: FoldsBy::of(Some(language), None),
            registry,
            highlighter,
            syntax: OnceCell::new(),
            read_only: false,
            scroll_past_end: false,
            line_numbers: true,
            highlight: true,
            check_syntax: false,
            problem_text: false,
            background: None,
            background_image: None,
            background_opacity: 0.16,
            syntax_error: RefCell::new(None),
            font_px: 14.0,
            line_spacing: LINE_SPACING,
            zoomed_font_px: None,
            zoom_pixels: 0.0,
            scroll: Default::default(),
            reveal_pending: false,
            reveal_below: 0.,
            reveal_margin: 0.,
            revealed: None,
            scroll_ease_y: crate::motion::SmoothScroll::with_omega(
                crate::motion::ScrollEase::CODE_EDITOR_OMEGA,
            ),
            scroll_dirty: false,
            previous_scroll: Default::default(),
            find_whole: Default::default(),
            kept_place: Default::default(),
            rested_at: None,
            rested: f32::INFINITY,
            match_pulse: None,
            blink: 0.0,
            caret_visible: true,
            dragging: false,
            drag_at: None,
            drag_anchor: None,
            drag_corner: None,
            text_drag: None,
            drag_word: None,
            minimap_dragging: false,
            held_bar: None,
            last_click_time: -1.0,
            last_click_pos: Vec2::splat(-9999.0),
            click_count: 0,
            find: FindState::default(),
            sticky_scroll: true,
            folding: true,
            folded: Vec::new(),
            followed: None,
            external_folds_dirty: false,
            snippet: None,
            services,
            completion_available: None,
            request_carets: None,
            tab_size: 4,
            tab_moves_focus: false,
            word_wrap: false,
            wrap_width_hint: None,
            minimap: true,
            rulers: Vec::new(),
            whitespace: WhitespaceMode::None,
            caret_look: Default::default(),
            last_hit: None,
            paragraph_direction: Default::default(),
            code_font: RefCell::new(None),
            font_features: horizon_graphics::FontFeatures::plain(),
            split_ligatures_at_caret: true,
            indent_guides: true,
            bracket_scope_guides: true,
            column_selection: false,
            highlight_todos: true,
            unicode_highlight: false,
            in_a_field: false,
            linked_editing: true,
            continues_lines: true,
            lenses: Vec::new(),
            lines_under_lenses: Vec::new(),
            hovered_lens: None,
            link: None,
            pressed_link: None,
            last_clicked_lens: None,
            on_prediction_ended: None,
            on_prediction_typed_through: None,
            prediction_takes_tab: true,
            prediction_subtle: false,
            prediction_peeking: false,
            prediction: None,
            modal: Default::default(),
            composition_text: String::new(),
            composition_cursor: None,
            cache: RefCell::new(EditorCache::default()),
        }
    }

    pub(crate) fn restore_script_state(&self) -> impl FnOnce(&mut Self) + use<> {
        let execution_line = self.execution_line;
        let blocks = self.blocks.borrow().clone();
        let annotations = self.annotations.clone();
        let gutter = self.gutter.clone();
        let heads = self.heads.clone();
        let doc = self.doc.clone();
        let (font, read_only, numbers, highlight, check, bg) = (
            self.font_px,
            self.read_only,
            self.line_numbers,
            self.highlight,
            self.check_syntax,
            self.background,
        );
        move |e| {
            e.execution_line = execution_line;
            e.blocks.replace(blocks);
            e.annotations = annotations;
            e.gutter = gutter;
            e.heads = heads;
            e.doc = doc;
            e.font_px = font;
            e.read_only = read_only;
            e.line_numbers = numbers;
            e.highlight = highlight;
            e.check_syntax = check;
            e.background = bg;
            e.syntax_error.replace(None);
            e.rehighlight_full();
        }
    }
    pub fn font_size(&self) -> f32 {
        self.font_px
    }
    /// The caret stays where it is in the view, or the text at the top when the caret isn't there.
    pub fn set_font_size(&mut self, px: f32) {
        let px = px.max(1.0);
        if px == self.font_px {
            return;
        }
        self.keep_place();
        let y = self.scroll.get().y;
        self.scroll_ease_y.set_offset(y, y);
        self.font_px = px;
    }

    #[must_use]
    pub fn line_spacing(&self) -> f32 {
        self.line_spacing
    }

    /// How high a row is, taken times the size of the text, from 1 to 3 and [`LINE_SPACING`] by itself. It is never lower than
    /// the letters are. The view stays where it is, as with [`Self::set_font_size`].
    pub fn set_line_spacing(&mut self, spacing: f32) {
        let spacing = if spacing.is_finite() { spacing.clamp(1.0, 3.0) } else { LINE_SPACING };
        if spacing == self.line_spacing {
            return;
        }
        self.keep_place();
        let y = self.scroll.get().y;
        self.scroll_ease_y.set_offset(y, y);
        self.line_spacing = spacing;
    }

    /// The next paint puts the text back to where it is in the view now, whatever comes in above it.
    fn keep_place(&self) {
        let kept = self.kept_place.get();
        if kept.is_none_or(|kept| kept.scroll != self.scroll.get())
            && let Some((bounds, font)) = self.painted()
        {
            self.kept_place.set(Some(self.place_to_keep(bounds, &font)));
        }
    }

    fn place_to_keep(&self, bounds: Rect, font: &Font) -> KeptPlace {
        let (row, scroll) = (self.effective_line_height(font), self.scroll.get());
        let from_top =
            |at: TextPosition| self.visual_row_of_pos(bounds, font, at) as f32 * row - scroll.y;
        let caret = self.doc.caret();
        let y = from_top(caret);
        let seen = y > -row && y < bounds.height && !self.is_line_folded_hidden(caret.line);
        let (at, from_top) = if seen {
            (caret, y)
        } else {
            let top = self.hit_position(bounds, font, Vec2::new(bounds.x, bounds.y));
            (top.0, from_top(top.0))
        };
        KeptPlace {
            at,
            from_top,
            scroll,
        }
    }

    /// After the size changed, a row at the lower edge is shown whole.
    fn put_place_back(&self, bounds: Rect, font: &Font) {
        let kept = self.kept_place.take();
        let Some(kept) = kept.filter(|kept| kept.scroll == self.scroll.get()) else {
            return;
        };
        let row = self.effective_line_height(font);
        let y = self.visual_row_of_pos(bounds, font, kept.at) as f32 * row;
        let from_top = kept.from_top.min(bounds.height - row);
        let max = self.max_scroll(bounds, font);
        let next = Vec2::new(self.scroll.get().x, y - from_top).clamp(Vec2::ZERO, max);
        self.scroll.set(next);
        self.previous_scroll.set(next);
    }

    /// The size the wheel last zoomed the text to, once, for a host to keep and give to its
    /// other editors.
    pub fn take_zoomed_font_size(&mut self) -> Option<f32> {
        self.zoomed_font_px.take()
    }

    /// Ctrl with the wheel: a pixel of font size for a notch, or for every forty pixels swiped.
    fn zoom_by_wheel(
        &mut self,
        ctx: &mut EventCtx,
        bounds: Rect,
        font: &Font,
        scroll: &horizon_input::Scroll,
    ) {
        let steps = match scroll.unit {
            ScrollUnit::Lines => scroll.delta.y.signum() * scroll.delta.y.abs().max(1.0),
            _ => scroll.pixels(bounds.size()).y / 40.0,
        };
        self.zoom_text(ctx, bounds, font, steps);
    }

    /// Makes the font larger by so many pixels, whole ones as soon as they have come together.
    /// The text at the top of the view stays at the top.
    fn zoom_text(&mut self, ctx: &mut EventCtx, bounds: Rect, font: &Font, steps: f32) {
        ctx.consume();
        self.zoom_pixels += steps;
        let whole = self.zoom_pixels.trunc();
        self.zoom_pixels -= whole;
        let size = (self.font_px + whole).clamp(MIN_ZOOM_FONT, MAX_ZOOM_FONT);
        if whole == 0.0 || size == self.font_px {
            return;
        }
        let row = self.effective_line_height(font);
        let into_row = (self.scroll.get().y / row).fract();
        let top = self.hit_position(bounds, font, Vec2::new(bounds.x, bounds.y)).0;
        let at_start = self.scroll.get().y < 0.5;
        self.font_px = size;
        self.zoomed_font_px = Some(size);
        let max = self.max_scroll(bounds, font);
        let y = if at_start {
            0.0
        } else {
            let rows = self.visual_row_of_pos(bounds, font, top) as f32 + into_row;
            (rows * self.effective_line_height(font)).clamp(0.0, max.y)
        };
        let next = Vec2::new(self.scroll.get().x.min(max.x), y);
        self.scroll.set(next);
        self.scroll_ease_y.set_offset(next.y, max.y);
        // The old place was for the old size: nothing moves between the two.
        self.previous_scroll.set(next);
        self.update_ime_area(ctx, bounds, font);
        ctx.redraw();
    }

    /// The first parser error for this document version, without running the script.
    pub fn syntax_error(&self) -> Option<horizon_hidl::Error> {
        if !self.check_syntax {
            return None;
        }
        let version = self.doc.version();
        let mut cached = self.syntax_error.borrow_mut();
        if cached.as_ref().is_none_or(|(v, _)| *v != version) {
            *cached = Some((version, horizon_hidl::check_syntax(&self.doc.text()).err()));
        }
        cached.as_ref().and_then(|(_, e)| e.clone())
    }

    pub fn document(&self) -> &TextDocument {
        &self.doc
    }
    pub fn document_mut(&mut self) -> &mut TextDocument {
        self.external_folds_dirty = true;
        self.sync_blocks();
        self.prepare_inlays();
        &mut self.doc
    }
    pub fn selections(&self) -> Vec<horizon_text::TextSelection> {
        self.doc.selections()
    }
    pub fn caret_position(&self) -> TextPosition {
        self.doc.caret()
    }
    /// Zero-based logical source line supplied by the debugger. Resume or detach with None.
    pub fn set_execution_line(&mut self, line: Option<u32>) {
        self.set_execution_marker(line.map(|line| (line as usize, ExecutionMarkerKind::Live)));
    }

    pub fn execution_line(&self) -> Option<u32> {
        self.execution_line
    }

    pub fn set_text(&mut self, text: impl Into<String>) {
        self.annotations = Default::default();
        self.execution_line = None;
        self.set_modal_dialect(self.modal_dialect());
        self.clear_prediction();
        self.services.close_completions();
        self.services.set_inline_completion(None);
        self.snippet = None;
        self.services.set_inlays(Vec::new());
        self.doc.set_text(text.into());
        self.scroll.set(Vec2::ZERO);
        self.previous_scroll.set(Vec2::ZERO);
        self.kept_place.set(None);
        self.match_pulse = None;
        self.folded.clear();
        self.composition_text.clear();
        self.composition_cursor = None;
        self.find.invalidate_matches();
        self.rehighlight_full();
    }
    pub fn insert_text(&mut self, text: &str) {
        self.prepare_inlays();
        if self.read_only {
            return;
        }
        self.edit_linked(|doc| doc.insert(text));
        self.sync_snippet_after_edit();
        self.reconcile_folds();
        self.ensure_highlight();
    }
    pub fn apply_edit(&mut self, edit: &horizon_text::TextEdit) {
        self.prepare_inlays();
        if self.read_only {
            return;
        }
        self.doc.apply_text_edit(edit);
        self.refresh_prediction();
        self.services.cancel_stale(&self.doc);
        self.sync_snippet_after_edit();
        self.reconcile_folds();
        self.ensure_highlight();
    }

    pub fn language(&self) -> Language {
        self.language
    }

    pub fn is_using_textmate(&self) -> bool {
        self.syntax().textmate.is_some()
    }

    pub fn registry(&self) -> &LanguageRegistry {
        &self.registry
    }

    pub fn registry_mut(&mut self) -> &mut LanguageRegistry {
        &mut self.registry
    }

    /// Inspect the active scope and unsupported patterns of a supplied grammar.
    pub fn textmate_highlighter(&self) -> Option<&TextMateHighlighter> {
        self.syntax().textmate.as_ref()
    }
    /// Sorted, zero-based rows where the grammar exhausted its work budget.
    pub fn truncated_syntax_lines(&mut self) -> &[usize] {
        self.ensure_highlight();
        &self.syntax().truncated_lines
    }

    /// Syntax spans for the current document, before semantic overlays.
    pub fn syntax_spans(&mut self, line: usize) -> &[SyntaxSpan] {
        self.ensure_highlight();
        self.syntax();
        if let Some(syntax) = self.syntax.get_mut()
            && syntax
                .textmate
                .as_ref()
                .is_some_and(|tm| line >= tm.lexed_line_count())
        {
            syntax.read_through(&self.doc, line + HIGHLIGHT_LOOKAHEAD);
        }
        if let Some(syntax) = self.syntax.get_mut() {
            syntax.read_behind_through(&self.doc, line);
        }
        self.line_spans(line)
    }

    /// Advances lazy syntax highlighting through `end_line` (+ lookahead) on large files.
    pub fn ensure_highlight_through(&mut self, end_line: usize) {
        self.syntax();
        if let Some(syntax) = self.syntax.get_mut()
            && let Some(tm) = syntax.textmate.as_ref()
            && end_line >= tm.lexed_line_count()
        {
            syntax.read_through(&self.doc, end_line + HIGHLIGHT_LOOKAHEAD);
            syntax.sync_truncated();
        }
        if let Some(syntax) = self.syntax.get_mut().filter(|syntax| syntax.version == self.doc.version()) {
            syntax.read_behind_through(&self.doc, end_line);
        }
    }
    /// Optional bottom-right corner background image / sticker drawn behind the code.
    pub fn set_background_image(&mut self, image: Option<horizon_graphics::Image>) {
        self.background_image = image;
    }

    /// Opacity (`0.0..=1.0`) of the corner background image set via [`Self::set_background_image`].
    pub fn set_background_opacity(&mut self, opacity: f32) {
        self.background_opacity = opacity.clamp(0.0, 1.0);
    }

    pub fn set_textmate_highlighter(&mut self, tm: Option<TextMateHighlighter>) {
        self.selection = Selection::Manual;
        self.plain_text = false;
        self.folds_by = FoldsBy::of(Some(self.language), None);
        self.replace_grammar(tm);
        self.invalidate_highlight_dependents();
        self.rehighlight_full();
    }

    pub fn set_textmate_grammar_json(
        &mut self,
        json: &str,
    ) -> Result<(), horizon_syntax::textmate::GrammarError> {
        let scope = self.registry.register_tmlanguage_json(json)?;
        self.select_syntax(Selection::Scope(scope));
        Ok(())
    }

    /// Shows the find bar and gives it the keyboard. With `replace` it is in the lower field when what is selected says already
    /// what to look for.
    pub fn open_find(&mut self, replace: bool) {
        if self.find.open {
            // A selection may take the place of what is in the box.
            self.find.note(false);
        } else {
            self.find.go_on();
            self.show_find(true);
        }
        self.find.focused = true;
        self.find.focus = FindField::Query;
        self.find.error = None;
        if self.doc.has_selection() {
            let sel = self.doc.selected_text();
            if sel.contains('\n') {
                self.find.in_selection = true;
                self.find.selection_scope =
                    Some((self.doc.selection_start(), self.doc.selection_end()));
            } else if !sel.is_empty() {
                self.find.query.set_text(sel);
                self.find.in_selection = false;
                self.find.selection_scope = None;
                // What is looked for is known, what comes in its place isn't.
                if replace && !self.read_only {
                    self.find.focus = FindField::Replace;
                }
            }
        }
        // What is there is easy to type over.
        self.find.query.select_all();
        self.find.replace.select_all();
        self.find.invalidate_matches();
        self.find.sync_matches(&self.doc);
    }
    /// What is looked for and what it is replaced with, as the find bar has them.
    pub fn find_texts(&self) -> (&str, &str) {
        (self.find.query.text(), self.find.replace.text())
    }
    pub fn is_find_open(&self) -> bool {
        self.find.open
    }
    /// Whether the keyboard is in the find bar rather than in the text.
    pub fn is_find_focused(&self) -> bool {
        self.find.open && self.find.focused
    }
    /// Takes the keyboard out of the find bar and leaves the bar open.
    pub fn focus_text(&mut self) {
        self.find.focused = false;
    }
    pub fn close_find(&mut self) {
        if self.find.open {
            self.find.note(false);
            self.show_find(false);
        }
        self.find.focused = false;
        self.find.error = None;
    }

    /// The text begins below the bar. What is read stays where it is on the screen for that, only the first lines of a text
    /// move, and a row with the caret that would go under the bar.
    fn show_find(&mut self, open: bool) {
        let view = self.find_whole.get().zip(self.painted());
        let before = view.as_ref().map_or(0.0, |(whole, _)| self.find.room(*whole, self.read_only));
        self.find.open = open;
        let Some((whole, (bounds, font))) = view else { return };
        let by = self.find.room(whole, self.read_only) - before;
        let from = self.scroll_pixels();
        if by == 0.0 || from <= 0.0 {
            return;
        }
        let caret = self.visual_row_of_pos(bounds, &font, self.doc.caret()) as f32 * self.effective_line_height(&font) - from;
        let by = if (0.0..by).contains(&caret) { caret } else { by };
        let to = Vec2::new(self.scroll.get().x, (from + by).max(0.0).round());
        self.scroll_ease_y.set_offset(to.y, to.y);
        self.scroll.set(to);
        self.previous_scroll.set(to);
        self.kept_place.set(None);
        self.scroll_dirty = true;
    }

    /// What is left for the text in the place `whole` of the editor, below the find bar while that is open. This is what every
    /// function that asks for the bounds of the text means.
    pub fn text_bounds(&self, whole: Rect) -> Rect {
        let room = self.find.room(whole, self.read_only);
        Rect::new(whole.x, whole.y + room, whole.width, whole.height - room)
    }

    /// The find bar lies over the text instead of moving it down. For a text that stays level with others beside it.
    pub fn set_find_over_text(&mut self, over: bool) {
        self.find.floats = over;
    }

    pub fn find_next(&mut self, forward: bool) -> bool {
        self.perform_find(forward)
    }
    /// Selects all matches of the search and gives the keyboard to the text. The one that is selected already, or the next one,
    /// gets the main caret.
    pub fn select_all_matches(&mut self) -> bool {
        if self.find.query.is_empty() {
            return false;
        }
        self.find.note(false);
        let options = self.find_options();
        let mut found = if self.find.in_selection && self.find.selection_scope.is_some() {
            self.scoped_matches().iter().map(|edit| (edit.start, edit.end)).collect()
        } else {
            self.doc.find_all(self.find.query.text(), options)
        };
        self.find.error = self.doc.find_error().map(str::to_owned);
        if found.is_empty() {
            return false;
        }
        let here = self.doc.selection_start();
        let main = found.remove(found.iter().position(|(start, _)| *start >= here).unwrap_or(0));
        let selection = |(start, end)| horizon_text::TextSelection::new(end, start);
        self.doc.set_selections(selection(main), found.into_iter().map(selection));
        self.reveal_caret_if_folded();
        self.focus_text();
        true
    }
    pub fn replace_next(&mut self) -> bool {
        self.perform_replace()
    }
    pub fn replace_all(&mut self) -> usize {
        self.perform_replace_all()
    }

    /// Issue a token for a producer that may return after the caret or document has moved.
    pub fn begin_completion_request(&mut self) -> u64 {
        let request = self.services.begin_completion_request(&self.doc);
        self.request_carets = Some((request, self.doc.extra_carets().to_vec()));
        request
    }
    pub fn complete_request(
        &mut self,
        request: u64,
        items: Vec<crate::editor_services::CompletionItem>,
    ) -> bool {
        self.request_carets
            .as_ref()
            .is_some_and(|(id, _)| *id == request)
            && self.completion_current()
            && self.services.complete_request(&self.doc, request, items)
    }
    pub fn accept_completion_at(&mut self, index: usize) -> bool {
        self.prepare_inlays();
        if !self.completion_current() || !self.services.accept_completion_at(&mut self.doc, index) {
            return false;
        }
        self.request_carets = None;
        self.snippet = None;
        self.sync_snippet_after_edit();
        self.refresh_prediction();
        self.reconcile_folds();
        self.ensure_highlight();
        true
    }
    pub fn services(&self) -> &crate::editor_services::EditorServices {
        if let Some(source) = &self.services.inlay_source {
            source.resolve(&self.doc);
        }
        &self.services
    }
    pub fn services_mut(&mut self) -> &mut crate::editor_services::EditorServices {
        self.sync_inlays();
        self.services.semantic_context_version = Some(self.doc.version());
        &mut self.services
    }
    /// What the variables of a snippet can say of the file and the world, also for those that are suggested.
    pub fn set_snippet_context(&mut self, context: crate::snippets::SnippetContext) {
        self.services.snippet_context = context;
    }
    pub fn snippet_context(&self) -> &crate::snippets::SnippetContext {
        &self.services.snippet_context
    }
    pub fn insert_snippet(&mut self, snippet: &str) {
        self.prepare_inlays();
        if self.read_only {
            return;
        }
        let context = &self.services.snippet_context;
        let session = crate::snippets::SnippetSession::start(&mut self.doc, snippet, context);
        self.snippet = if session.is_active() {
            Some(session)
        } else {
            None
        };
        self.reconcile_folds();
        self.ensure_highlight();
    }
    pub fn has_active_snippet(&self) -> bool {
        self.snippet.as_ref().is_some_and(|s| s.is_active())
    }
    pub fn snippet_session(&self) -> Option<&crate::snippets::SnippetSession> {
        self.snippet.as_ref()
    }

    /// Vertical viewport offset in logical pixels, shared by painting and hits.
    pub fn scroll_pixels(&self) -> f32 {
        self.scroll.get().y
    }

    /// Scroll without moving the selection. A request made before the first
    /// layout is clamped when the viewport becomes available.
    pub fn set_scroll_pixels(&mut self, y: f32) {
        if !y.is_finite() {
            return;
        }
        let mut y = y.max(0.);
        if let Some((bounds, font)) = self.cache.get_mut().painted_view.clone() {
            y = y.min(self.max_scroll(bounds, &font).y);
        }
        if self.scroll_pixels() != y {
            if !self.scroll_dirty {
                self.previous_scroll.set(self.scroll.get());
            }
            self.scroll.get_mut().y = y;
            self.scroll_dirty = true;
            self.cache.get_mut().lens_hits.clear();
            self.annotations.begin_paint();
        }
    }

    pub fn word_wrap(&self) -> bool {
        self.word_wrap
    }
    /// Set the text width to wrap against while the enclosing viewport is resizing.
    pub fn set_wrap_width_hint(&mut self, width: Option<f32>) {
        self.wrap_width_hint = width.filter(|w| w.is_finite() && *w > 0.0);
    }

    /// The text width available in a viewport after reserving the gutter and minimap.
    pub fn wrap_width_for_viewport(&self, bounds: Rect, font: &Font) -> f32 {
        self.text_area_width(bounds, &self.editor_font(font))
    }

    fn wrap_width(&self, bounds: Rect, font: &Font) -> f32 {
        self.wrap_width_hint
            .unwrap_or_else(|| self.text_area_width(bounds, font))
    }

    pub fn set_word_wrap(&mut self, enabled: bool) {
        if self.word_wrap != enabled {
            self.word_wrap = enabled;
            if enabled {
                self.scroll.get_mut().x = 0.0;
            }
            self.cache.borrow_mut().wrap_version = u64::MAX;
        }
    }
    pub fn minimap(&self) -> bool {
        self.minimap
    }
    pub fn set_minimap(&mut self, enabled: bool) {
        self.minimap = enabled;
    }
    pub fn rulers(&self) -> &[usize] {
        &self.rulers
    }
    pub fn set_rulers(&mut self, rulers: Vec<usize>) {
        self.rulers = rulers;
    }
    pub fn whitespace(&self) -> WhitespaceMode {
        self.whitespace
    }
    pub fn set_whitespace(&mut self, mode: WhitespaceMode) {
        self.whitespace = mode;
    }
    pub fn ligatures(&self) -> bool {
        self.font_features.joins_characters()
    }
    pub fn set_ligatures(&mut self, enabled: bool) {
        self.set_font_features(if enabled {
            horizon_graphics::FontFeatures::ligated()
        } else {
            horizon_graphics::FontFeatures::plain()
        });
    }
    pub fn font_features(&self) -> &horizon_graphics::FontFeatures {
        &self.font_features
    }
    /// Replace the editor's shaping policy, including any custom OpenType tags.
    pub fn set_font_features(&mut self, features: horizon_graphics::FontFeatures) {
        if self.font_features != features {
            self.font_features = features;
            *self.code_font.get_mut() = None;
            let cache = self.cache.get_mut();
            cache.width_key = None;
            cache.wrap_counts.clear();
        }
    }
    pub fn split_ligatures_at_caret(&self) -> bool {
        self.split_ligatures_at_caret
    }
    pub fn set_split_ligatures_at_caret(&mut self, enabled: bool) {
        self.split_ligatures_at_caret = enabled;
    }
    pub fn indent_guides(&self) -> bool {
        self.indent_guides
    }
    pub fn set_indent_guides(&mut self, enabled: bool) {
        self.indent_guides = enabled;
    }
    /// Whether a drag, and Shift with an arrow key, selects a box of text without another key.
    pub fn column_selection(&self) -> bool {
        self.column_selection
    }
    pub fn set_column_selection(&mut self, enabled: bool) {
        self.column_selection = enabled;
    }
    pub fn bracket_scope_guides(&self) -> bool {
        self.bracket_scope_guides
    }
    pub fn set_bracket_scope_guides(&mut self, enabled: bool) {
        self.bracket_scope_guides = enabled;
    }
    pub fn highlight_todos(&self) -> bool {
        self.highlight_todos
    }
    pub fn set_highlight_todos(&mut self, enabled: bool) {
        self.highlight_todos = enabled;
    }
    /// For a field with a frame of its own, such as the one of a message: no second frame inside it, and no light band
    /// behind the line of the caret.
    pub fn set_in_a_field(&mut self, in_a_field: bool) {
        self.in_a_field = in_a_field;
    }
    /// Whether the name of a tag changes together with the one of the tag that belongs to it.
    pub fn set_linked_editing(&mut self, enabled: bool) {
        self.linked_editing = enabled;
    }
    /// Whether Enter begins the next item of a list in Markdown and goes on with a comment.
    pub fn set_continues_lines(&mut self, enabled: bool) {
        self.continues_lines = enabled;
    }
    fn is_markdown(&self) -> bool {
        self.language == Language::Markdown && !self.plain_text
    }
    pub fn tab_size(&self) -> usize {
        self.tab_size
    }
    pub fn set_tab_size(&mut self, size: usize) {
        let clamped = size.clamp(1, 16);
        self.tab_size = clamped;
        self.services.set_tab_width(clamped as f32);
    }
    pub fn tab_moves_focus(&self) -> bool {
        self.tab_moves_focus
    }
    pub fn set_tab_moves_focus(&mut self, enabled: bool) {
        self.tab_moves_focus = enabled;
    }
    pub fn lenses(&self) -> &[CodeLensItem] {
        &self.lenses
    }
    /// The text stays where it is in the view while rows come in or go above it. At the start of a file it makes room for them.
    pub fn set_lenses(&mut self, lenses: Vec<CodeLensItem>) {
        let mut under: Vec<usize> = lenses.iter().filter(|lens| lens.above).map(|lens| lens.line).collect();
        under.sort_unstable();
        under.dedup();
        if under != self.lines_under_lenses {
            let (caret, scroll) = (self.doc.caret(), self.scroll.get());
            if let Some(revealed) = self.revealed.as_mut().filter(|last| last.caret == caret && last.scroll == scroll) {
                revealed.has_moved = true;
            }
            if scroll.y > 0. {
                self.keep_place();
            }
        }
        self.lines_under_lenses = under;
        self.lenses = lenses;
        self.hovered_lens = None;
    }
    pub fn take_clicked_lens(&mut self) -> Option<CodeLensItem> {
        self.last_clicked_lens.take()
    }

    pub fn fold_at_caret(&mut self) -> bool {
        let caret_line = self.doc.caret().line;
        self.ensure_syntax_folds();
        let best = {
            let cache = self.cache.borrow();
            cache
                .folds
                .ranges
                .iter()
                .filter(|f| {
                    caret_line >= f.start
                        && caret_line <= f.end
                        && f.end > f.start
                        && !self.is_collapsed_start(f.start)
                })
                .min_by_key(|f| f.end - f.start)
                .map(|f| (f.start, f.end))
        }
        .or_else(|| self.indent_fold_range_from(caret_line));

        let Some((s, e)) = best else {
            return false;
        };
        self.collapse_range(s, e);
        if self.doc.caret().line > s && self.doc.caret().line <= e {
            self.doc
                .move_to(TextPosition::new(s, self.doc.line_at(s).len()), false);
        }
        true
    }

    pub fn unfold_at_caret(&mut self) -> bool {
        let caret_line = self.doc.caret().line;
        if let Some(pos) = self
            .folded
            .iter()
            .position(|(s, e)| caret_line >= *s && caret_line <= *e)
        {
            let (s, _) = self.folded.remove(pos);
            self.doc.unfold(s);
            return true;
        }
        false
    }

    pub fn unfold_all(&mut self) {
        for (s, _) in self.folded.drain(..) {
            self.doc.unfold(s);
        }
    }

    pub fn toggle_fold_at(&mut self, line: usize) {
        if let Some(pos) = self.folded.iter().position(|(s, _)| *s == line) {
            let (s, _) = self.folded.remove(pos);
            self.doc.unfold(s);
            return;
        }
        self.ensure_syntax_folds();
        let syn_end = self.cache.borrow().fold_from(line).map(|fold| fold.end);
        let end = syn_end.or_else(|| self.indent_fold_range_from(line).map(|(_, e)| e));
        if let Some(e) = end {
            if e > line {
                self.collapse_range(line, e);
            }
        }
    }

    /// What the text is read as, read now if nothing asked before.
    fn syntax(&self) -> &Syntax {
        self.syntax.get_or_init(|| {
            let textmate = self.registry.textmate_for_language(self.language);
            let mut syntax = Syntax::new(textmate, self.doc.version());
            syntax.read_all(&self.highlighter, &self.doc);
            syntax
        })
    }
    /// Use another grammar for the text, which still has to be read with it.
    fn replace_grammar(&mut self, textmate: Option<TextMateHighlighter>) {
        if let Some(syntax) = self.syntax.get_mut() {
            syntax.textmate = textmate;
            syntax.mark_all_fresh();
        } else {
            let _ = self.syntax.set(Syntax::new(textmate, self.doc.version()));
        }
    }
    /// Have the text looked at again even if its version is the one that was read.
    fn forget_highlight_version(&mut self) {
        if let Some(syntax) = self.syntax.get_mut() {
            syntax.version = u64::MAX;
        }
    }

    fn invalidate_highlight_dependents(&self) {
        let mut cache = self.cache.borrow_mut();
        cache.folds_language = None;
        cache.folds_version = u64::MAX;
        cache.bracket_language = None;
        cache.bracket_version = u64::MAX;
    }

    fn line_spans(&self, line: usize) -> &[SyntaxSpan] {
        if self.highlight { self.syntax().line(line) } else { &[] }
    }

    fn apply_language_comments(doc: &mut TextDocument, lang: Language) {
        let (line, block_open, block_close) = match lang {
            Language::Python | Language::Shell | Language::Toml | Language::Diff => ("#", "", ""),
            Language::Ini => (";", "", ""),
            Language::Html | Language::Xml | Language::Markdown => ("<!--", "<!--", "-->"),
            Language::Css => ("/*", "/*", "*/"),
            Language::Hidl
            | Language::Rust
            | Language::CSharp
            | Language::Wgsl
            | Language::Slang
            | Language::Json
            | Language::JavaScript
            | Language::TypeScript
            | Language::D => ("//", "/*", "*/"),
        };
        doc.set_line_comment(line);
        doc.set_block_comment(block_open, block_close);
        doc.set_pair_rules(PairRules {
            quotes: match lang {
                Language::JavaScript | Language::TypeScript | Language::Shell => "'`",
                Language::Markdown => "`",
                Language::Python | Language::Toml | Language::Html | Language::Xml | Language::Css => "'",
                _ => "",
            },
            triple: matches!(lang, Language::Python | Language::Toml),
            angles: matches!(
                lang,
                Language::Rust
                    | Language::CSharp
                    | Language::Html
                    | Language::Xml
                    | Language::TypeScript
                    | Language::Markdown
            ),
        });
    }

    pub fn set_find_query(
        &mut self,
        query: &str,
        replace: &str,
        opts: horizon_text::FindOptions,
        in_selection: bool,
    ) {
        for (field, text) in [
            (&mut self.find.query, query),
            (&mut self.find.replace, replace),
        ] {
            if field.text() != text {
                field.set_text(text);
            }
        }
        self.find.case_sensitive = opts.match_case;
        self.find.whole_word = opts.whole_word;
        self.find.regex = opts.regex;
        self.find.in_selection = in_selection;
        self.find.selection_scope =
            in_selection.then_some((self.doc.selection_start(), self.doc.selection_end()));
        self.find.invalidate_matches();
        // It counts as a search, or a closed bar would go on with an older one instead.
        self.find.note(false);
    }
    fn scoped_matches(&mut self) -> Vec<horizon_text::TextEdit> {
        self.doc.replacement_edits(
            self.find.query.text(),
            self.find.replace.text(),
            self.find_options(),
            self.find.selection_scope,
        )
    }
    fn replace_scoped(&mut self, all: bool) -> usize {
        let Some((lo, hi)) = self.find.selection_scope else {
            return 0;
        };
        let mut edits = self.scoped_matches();
        if edits.is_empty() {
            return 0;
        }
        if !all {
            let i = edits
                .iter()
                .position(|e| e.start >= self.doc.selection_start())
                .unwrap_or(0);
            edits = vec![edits.swap_remove(i)];
        }
        let mut end = self.doc.offset_of(hi);
        for e in &edits {
            end = end + e.text.replace("\r\n", "\n").len()
                - self.doc.text_between(e.start, e.end).len();
        }
        if !self.doc.apply_edits(&edits) {
            return 0;
        }
        self.find.selection_scope = Some((lo, self.doc.position_of(end)));
        if !all {
            let e = &edits[0];
            self.doc.move_to(
                self.doc
                    .position_of(self.doc.offset_of(e.start) + e.text.replace("\r\n", "\n").len()),
                false,
            );
        }
        edits.len()
    }
    fn find_options(&self) -> horizon_text::FindOptions {
        self.find.options()
    }

    fn found_selection(&mut self) {
        let (start, end) = (self.doc.selection_start(), self.doc.selection_end());
        self.find.last_match = Some((start, end));
        if start.line == end.line && start != end {
            self.trigger_match_pulse(start.line, start.column, end.column);
        }
        self.reveal_caret_if_folded();
    }

    fn perform_find(&mut self, forward: bool) -> bool {
        // A closed bar has no say in it, so the key finds here what was searched for in another file.
        if (!self.find.open && !self.find.go_on()) || self.find.query.is_empty() {
            return false;
        }
        self.find.note(false);
        let opts = self.find_options();
        let found = if self.find.in_selection && self.find.selection_scope.is_some() {
            let matches = self.scoped_matches();
            let found = if forward {
                matches
                    .iter()
                    .find(|e| e.start >= self.doc.selection_end())
                    .or(matches.first())
            } else {
                matches
                    .iter()
                    .rev()
                    .find(|e| e.end <= self.doc.selection_start())
                    .or(matches.last())
            };
            if let Some(e) = found {
                self.doc.select(e.start, e.end);
                true
            } else {
                false
            }
        } else {
            self.doc.find(self.find.query.text(), opts, forward)
        };
        self.find.error = self.doc.find_error().map(|s| s.to_owned());
        if found {
            self.found_selection();
        }
        self.find.sync_matches(&self.doc);
        found
    }

    fn perform_replace(&mut self) -> bool {
        self.prepare_inlays();
        if self.read_only {
            return false;
        }
        if self.find.query.is_empty() {
            return false;
        }
        self.find.note(true);
        let opts = self.find_options();
        let ok = if self.find.in_selection {
            self.replace_scoped(false) > 0
        } else {
            self.doc
                .replace_next(self.find.query.text(), self.find.replace.text(), opts)
        };
        self.find.error = self.doc.find_error().map(|s| s.to_owned());
        if ok {
            self.forget_highlight_version();
            self.sync_snippet_after_edit();
            self.reconcile_folds();
            self.ensure_highlight();
        }
        self.find.invalidate_matches();
        self.find.sync_matches(&self.doc);
        ok
    }

    fn perform_replace_all(&mut self) -> usize {
        self.prepare_inlays();
        if self.read_only {
            return 0;
        }
        if self.find.query.is_empty() {
            return 0;
        }
        self.find.note(true);
        let opts = self.find_options();
        let n = if self.find.in_selection {
            self.replace_scoped(true)
        } else {
            self.doc
                .replace_all(self.find.query.text(), self.find.replace.text(), opts)
        };
        self.find.error = self.doc.find_error().map(|s| s.to_owned());
        if n > 0 {
            self.forget_highlight_version();
            self.sync_snippet_after_edit();
            self.reconcile_folds();
            self.ensure_highlight();
        }
        self.find.invalidate_matches();
        self.find.sync_matches(&self.doc);
        n
    }

    fn sync_snippet_after_edit(&mut self) {
        if let Some(s) = &mut self.snippet {
            s.on_document_changed(&mut self.doc);
            if !s.is_active() {
                self.snippet = None;
            }
        }
        if let Some(session) = self.services.take_pending_snippet() {
            self.snippet = if session.is_active() {
                Some(session)
            } else {
                None
            };
        }
    }

    fn check_snippet_caret_bounds(&mut self) {
        if let Some(s) = &mut self.snippet {
            if !s.check_caret_bounds(&self.doc) {
                self.snippet = None;
            }
        }
    }

    fn layout(&self, bounds: Rect, font: &Font) -> crate::editor_services::EditorLayout {
        crate::editor_services::EditorLayout {
            bounds,
            text_origin_x: self.text_origin_x(bounds, font),
            line_height: self.effective_line_height(font),
            char_advance: self.mono_advance(font),
            scroll: self.scroll.get(),
            font_px: self.font_px,
        }
    }

    fn rehighlight_full(&mut self) {
        self.refresh_selection(false);
        if let Some(syntax) = self.syntax.get_mut() {
            if self.plain_text {
                syntax.mark_all_fresh();
                syntax.lexed.lines.clear();
                syntax.lexed.states.clear();
                syntax.truncated_lines.clear();
                syntax.version = self.doc.version();
            } else {
                syntax.read_all(&self.highlighter, &self.doc);
            }
        } else {
            self.syntax();
        }
        self.doc.clear_dirty();
    }

    fn ensure_highlight(&mut self) {
        self.sync_inlays();
        self.sync_blocks();
        if self.refresh_selection(false) {
            self.reconcile_folds();
            self.rehighlight_full();
            return;
        }
        if self.syntax().version == self.doc.version() {
            if self.external_folds_dirty {
                self.reconcile_folds();
            }
            return;
        }
        self.reconcile_folds();
        if self.plain_text {
            // Without colours an edit changes nothing in the lines around it.
            match self.syntax.get_mut() {
                Some(syntax) if syntax.textmate.is_none() && syntax.lexed.lines.is_empty() => {
                    syntax.version = self.doc.version();
                    self.doc.clear_dirty();
                }
                _ => self.rehighlight_full(),
            }
            return;
        }
        let ver = self.doc.version();
        let shown = self.painted().map_or(0, |(bounds, font)| {
            (bounds.height / self.effective_line_height(&font)).ceil() as usize + 1
        });
        let Some(syntax) = self.syntax.get_mut() else {
            return;
        };
        if let Some(tm) = syntax.textmate.as_mut() {
            if let Some(edit) = self.doc.last_edit() {
                syntax.read_edit(
                    &self.doc,
                    SyntaxTextEdit {
                        start_line: edit.start_line,
                        old_end_line: edit.old_end_line,
                        new_end_line: edit.new_end_line,
                    },
                    // The caret is there, so what is on screen isn't further away than that. The rest follows in `tick`.
                    edit.new_end_line + shown.max(READ_ON_LINES),
                );
            } else {
                let lines = self.doc.lines();
                let window = if lines.len() > LARGE_FILE_LINES {
                    INITIAL_HIGHLIGHT_WINDOW
                } else {
                    lines.len()
                };
                tm.read_window(lines, ver, window);
                syntax.forget_ahead();
                syntax.mark_all_fresh();
            }
            syntax.sync_truncated();
            syntax.version = ver;
            self.doc.clear_dirty();
            self.read_shown_behind();
        } else if let Some(edit) = self.doc.last_edit() {
            let syn = SyntaxTextEdit {
                start_line: edit.start_line,
                old_end_line: edit.old_end_line,
                new_end_line: edit.new_end_line,
            };
            syntax.lexed = self.highlighter.highlight_shared_incremental(
                self.doc.lines(),
                &syntax.lexed,
                syn,
            );
            syntax.mark_all_fresh();
            syntax.version = ver;
            self.doc.clear_dirty();
        } else {
            self.rehighlight_full();
        }
        self.find.sync_matches(&self.doc);
    }

    /// Gives the lines on screen their new colours after an edit that changed those below it, when they aren't much further down.
    fn read_shown_behind(&mut self) {
        if !self.syntax().is_behind() {
            return;
        }
        let end = self.first_visible_line() + self.visible_line_count();
        if let Some(syntax) = self.syntax.get_mut()
            && let Some(first) = syntax.first_behind()
            && (first..first + GLIMPSE_LINES).contains(&end)
        {
            syntax.read_behind_through(&self.doc, end);
            syntax.sync_truncated();
        }
    }

    /// Reads on in the lines that still have the colours of before an edit, for as long as a frame can spare.
    fn tick_behind(&mut self, ctx: &mut EventCtx) {
        let Some(syntax) = self.syntax.get_mut().filter(|syntax| syntax.is_behind()) else {
            return;
        };
        #[cfg(not(target_arch = "wasm32"))]
        let began = std::time::Instant::now();
        loop {
            syntax.read_behind(&self.doc, READ_ON_LINES / 5);
            if !syntax.is_behind() {
                break;
            }
            #[cfg(not(target_arch = "wasm32"))]
            if began.elapsed() < READ_BEHIND_TIME {
                continue;
            }
            break;
        }
        syntax.sync_truncated();
        ctx.redraw();
    }

    /// The pitch of a row of text, what anything that lines up with the editor's rows has to use.
    pub fn effective_line_height(&self, font: &Font) -> f32 {
        (self.font_px * self.line_spacing)
            .round()
            .max(font.line_height(self.font_px).ceil())
    }

    fn mono_advance(&self, font: &Font) -> f32 {
        let w = font.measure("M", self.font_px).x;
        if w > 0.0 { w } else { self.font_px * 0.6 }
    }

    fn gutter_width(&self, font: &Font) -> f32 {
        self.gutter_lanes(font).width
    }

    fn text_origin_x(&self, bounds: Rect, font: &Font) -> f32 {
        bounds.x + self.gutter_width(font)
    }

    fn text_area_width(&self, bounds: Rect, font: &Font) -> f32 {
        let map_w = minimap_rect(bounds, self.minimap)
            .map(|r| bounds.right() - r.x + 4.0)
            .unwrap_or(10.0);
        (bounds.width - self.gutter_width(font) - map_w).max(60.0)
    }

    fn text_options(&self, max_width: Option<f32>) -> TextOptions {
        TextOptions {
            max_width,
            wrap: if max_width.is_some() {
                TextWrap::Word
            } else {
                TextWrap::None
            },
            tab_width: self.tab_size as f32,
            ..TextOptions::default()
        }
    }

    fn is_collapsed_start(&self, line: usize) -> bool {
        self.folded.iter().any(|(s, _)| *s == line)
    }

    fn fold_end_at(&self, line: usize) -> Option<usize> {
        let at = self.folded.partition_point(|(start, _)| *start < line);
        self.folded.get(at).filter(|(start, _)| *start == line).map(|(_, end)| *end)
    }

    fn collapse_range(&mut self, start: usize, end: usize) {
        if end <= start {
            return;
        }
        if !self.folded.iter().any(|(s, _)| *s == start) {
            self.folded.push((start, end));
            self.folded.sort_by_key(|(s, _)| *s);
        }
        self.doc.fold(horizon_text::FoldRange {
            start_line: start,
            end_line: end,
            collapsed: true,
        });
    }

    fn indent_fold_range_from(&self, line: usize) -> Option<(usize, usize)> {
        if line >= self.doc.line_count() || !self.folding {
            return None;
        }
        let start_indent = leading_indent(self.doc.line_at(line));
        let mut end = line;
        for i in (line + 1)..self.doc.line_count() {
            let l = self.doc.line_at(i);
            if l.trim().is_empty() {
                continue;
            }
            if leading_indent(l) <= start_indent {
                break;
            }
            end = i;
        }
        (end > line).then_some((line, end))
    }

    /// The headers that stay at the top while the rows from `rows` are shown. They cover rows themselves,
    /// so the line that counts is the first one below them, not the one they hide.
    fn sticky_above(&self, mut rows: impl Iterator<Item = usize>) -> Vec<usize> {
        let mut covered = 0;
        while let Some(line) = rows.next() {
            let headers = self.sticky_lines(line);
            if headers.len() <= covered {
                return headers;
            }
            covered += 1;
        }
        Vec::new()
    }

    pub fn sticky_lines(&self, first: usize) -> Vec<usize> {
        if !self.sticky_scroll || first == 0 {
            return Vec::new();
        }
        if self.has_heads() {
            // Which file it is counts, and the scopes of an excerpt began before it.
            return self.head_above(first).into_iter().collect();
        }
        if self.cache.borrow().folds_version != self.doc.version() {
            self.read_syntax_folds(LINES_A_FRAME);
        }
        let mut headers = Vec::new();
        let cache = self.cache.borrow();
        // Each midpoint records its subtree's furthest end. Skip completed
        // siblings even when the root scope spans the entire document.
        let mut pending = vec![0..cache.folds.ranges.len()];
        while let Some(range) = pending.pop() {
            if range.is_empty() {
                continue;
            }
            let mid = range.start + range.len() / 2;
            if cache.folds.ends[mid] < first {
                continue;
            }
            let fold = &cache.folds.ranges[mid];
            pending.push(range.start..mid);
            if fold.start > first.saturating_add(7) {
                continue;
            }
            pending.push(mid + 1..range.end);
            if fold.end < first || self.is_line_folded_hidden(fold.start) {
                continue;
            }
            let mut header = fold.start;
            if matches!(self.doc.line_at(header).trim(), "{" | "[" | "(") {
                header = (header.saturating_sub(7)..header)
                    .rev()
                    .find(|&i| {
                        let t = self.doc.line_at(i).trim();
                        !(t.is_empty()
                            || t.starts_with("//")
                            || t.starts_with('[') && t.ends_with(']'))
                    })
                    .unwrap_or(header);
            }
            if header < first {
                headers.push(header);
            }
        }
        headers.sort_unstable();
        headers.dedup();
        headers.drain(..headers.len().saturating_sub(4));
        headers
    }
    fn ensure_syntax_folds(&self) {
        self.read_syntax_folds(usize::MAX);
    }

    /// Brings the folds up to date, in a text not looked at before only `most` lines further. A frame that asks for less than
    /// everything doesn't wait for those of a long text. They move along with the edit, and a thread works them out, see
    /// [`tick_folds`](Self::tick_folds).
    fn read_syntax_folds(&self, most: usize) {
        let ver = self.doc.version();
        let mut cache = self.cache.borrow_mut();
        let of = Some((self.language, self.folds_by));
        if cache.folds_version != ver
            || cache.folds_read < self.doc.line_count()
            || cache.folds_language != of
            || cache.folds_native_rev != self.hosting.native_rev
            // The rest of a long text gets its colours bit by bit. Taken together they would hold up the next key.
            || !self.syntax().fresh.borrow().is_empty()
        {
            if self.read_fold_lines(&mut cache, most)
                || cache.folds_language != of
                || cache.folds_native_rev != self.hosting.native_rev
            {
                cache.folds_change += 1;
                cache.folds_stale = true;
            }
            cache.folds_version = ver;
            cache.folds_native_rev = self.hosting.native_rev;
            cache.folds_language = of;
        }
        self.work_out_folds(&mut cache, most == usize::MAX);
    }

    /// Works out the folds of the lines that were read, or has a thread do it unless they are needed `now`.
    fn work_out_folds(&self, cache: &mut EditorCache, now: bool) {
        if !cache.folds_stale {
            return;
        }
        let (count, by) = (cache.fold_lines.len(), self.folds_by);
        if self.folding && !now {
            // The lines below still have the colours of before the edit. Their folds come with the new ones.
            if self.syntax().is_behind() {
                return;
            }
            if cache.folds_read > LINES_A_FRAME {
                let change = cache.folds_change;
                if cache.folder.is_busy(change) {
                    return;
                }
                let (lines, native) = (cache.fold_lines.clone(), self.hosting.native_folds.clone());
                if cache.folder.begin(change, move || Folds::of(&lines, count, by, native.as_deref())) {
                    return;
                }
            }
        }
        cache.folds = if self.folding {
            #[cfg(test)]
            {
                cache.fold_lines_seen += cache.folds_read;
            }
            Folds::of(&cache.fold_lines[..cache.folds_read], count, by, self.hosting.native_folds.as_deref())
        } else {
            Folds::default()
        };
        cache.folds_stale = false;
    }

    /// Takes the folds from the thread that works them out.
    fn tick_folds(&mut self, ctx: &mut EventCtx) {
        let mut cache = self.cache.borrow_mut();
        if !cache.folds_stale {
            return;
        }
        let change = cache.folds_change;
        if let Some(folds) = cache.folder.take(change) {
            cache.folds = folds;
            cache.folds_stale = false;
        } else {
            self.work_out_folds(&mut cache, false);
        }
        if cache.folds_stale {
            ctx.request_smooth();
        } else {
            ctx.redraw();
        }
    }

    /// Reads what the lines do to the folds. After an edit only the lines it touched are looked at again, and those the
    /// highlighter had to read again because of it. Returns whether anything is different from before.
    fn read_fold_lines(&self, cache: &mut EditorCache, most: usize) -> bool {
        let count = self.doc.line_count();
        let fresh = std::mem::take(&mut *self.syntax().fresh.borrow_mut());
        let mut fresh = fresh.0.map(|lines| lines.start.min(count)..lines.end.min(count));
        let known = cache.fold_lines.len();
        let kept = cache.folds_language == Some((self.language, self.folds_by));
        let edit = if cache.folds_version == self.doc.version() {
            (known == count).then_some(None)
        } else {
            // Also several edits since the last look, unless what they changed is most of a long text.
            let edit = self.doc.lines_changed_since(cache.folds_version, known);
            edit.filter(|edit| known + edit.new_end_line == count + edit.old_end_line)
                .filter(|edit| edit.new_end_line - edit.start_line < most.min(LINES_A_FRAME))
                .map(Some)
        };
        let mut changed = false;
        let touched = match edit.filter(|_| kept && most.min(count) >= fresh.iter().map(Range::len).sum()) {
            Some(None) => 0..0,
            Some(Some(edit)) => {
                let lines = edit.start_line..edit.new_end_line + 1;
                if edit.new_end_line != edit.old_end_line {
                    let blank = std::iter::repeat_n(FoldLine::default(), lines.len());
                    cache.fold_lines.splice(edit.start_line..=edit.old_end_line, blank);
                    cache.folds.follow(edit.old_end_line, edit.new_end_line);
                    changed = true;
                }
                if edit.start_line < cache.folds_read {
                    cache.folds_read = (cache.folds_read + lines.end)
                        .saturating_sub(edit.old_end_line + 1)
                        .max(lines.end);
                }
                lines
            }
            None => {
                cache.fold_lines.clear();
                cache.fold_lines.resize(count, FoldLine::default());
                cache.folds_read = 0;
                changed = true;
                // All of them are read again from the top, a part in each frame.
                fresh = Default::default();
                0..0
            }
        };
        let unread = cache.folds_read..cache.folds_read.saturating_add(most).min(count);
        cache.folds_read = unread.end;
        // The folds are those of the lines that count as read, also when what is in the next ones was known before.
        changed |= !unread.is_empty();
        let syntax = self.syntax();
        for line in touched.chain(fresh.into_iter().flatten()).chain(unread) {
            let read = FoldLine::read(self.doc.line_at(line), syntax.line(line), self.folds_by);
            changed |= std::mem::replace(&mut cache.fold_lines[line], read) != read;
            #[cfg(test)]
            {
                cache.fold_lines_seen += 1;
            }
        }
        changed
    }

    fn reconcile_folds(&mut self) {
        self.external_folds_dirty = false;
        self.folded.clear();
        self.folded.extend(
            self.doc
                .collapsed_folds()
                .map(|f| (f.start_line, f.end_line)),
        );
        self.folded.sort_unstable();
        self.reveal_caret_if_folded();
    }
    fn reveal_caret_if_folded(&mut self) {
        let cl = self.doc.caret().line;
        let mut removed = Vec::new();
        self.folded.retain(|(s, e)| {
            if cl > *s && cl <= *e {
                removed.push(*s);
                false
            } else {
                true
            }
        });
        for s in removed {
            self.doc.unfold(s);
        }
    }

    fn has_above_lens(&self, line: usize) -> bool {
        self.lines_under_lenses.binary_search(&line).is_ok() && !self.doc.is_line_hidden(line)
    }

    /// The line that has the next rows. Lines the document hides are taken together, as if they were one without a row of
    /// its own. The space between the lines that belongs to one of them is still there.
    fn next_visible_line_after(&self, line: usize) -> usize {
        if let Some(run) = self.doc.hidden_run(line) {
            run.end
        } else if let Some(end) = self.fold_end_at(line) {
            end + 1
        } else {
            line + 1
        }
    }

    fn is_line_folded_hidden(&self, line: usize) -> bool {
        self.doc.is_line_hidden(line) || self.folded.iter().any(|(s, e)| line > *s && line <= *e)
    }

    fn preedit_cursor(&self) -> usize {
        self.composition_cursor
            .as_ref()
            .map_or(self.composition_text.len(), |r| r.end)
    }
    fn slice_index(
        &self,
        pos: TextPosition,
        slices: &[WrapSlice],
    ) -> usize {
        if pos == self.doc.caret() && !self.composition_text.is_empty() {
            let cursor = self.preedit_cursor();
            if let Some(i) = slices.iter().rposition(|(_, _, ime)| {
                ime.as_ref()
                    .is_some_and(|r| r.start <= cursor && cursor <= r.end)
            }) {
                return i;
            }
        }
        slices
            .iter()
            .position(|(_, end, _)| pos.column < *end)
            .unwrap_or(slices.len() - 1)
    }
    fn wrap_slice_ranges(
        &self,
        font: &Font,
        line: usize,
        wrap_w: f32,
    ) -> Scratch<WrapSlice> {
        let text = self.doc.line_at(line);
        let caret = self.doc.caret();
        let composing = caret.line == line && !self.composition_text.is_empty();
        if !self.word_wrap || (text.is_empty() && !composing) {
            let ime = composing.then_some(0..self.composition_text.len());
            return std::iter::once((0, text.len(), ime)).collect();
        }
        let font = self.editor_font(font);
        let hints = self.services().line_inlays(line);
        if !hints.is_empty() || composing {
            // Wrap the temporary display stream without committing preedit bytes.
            let insert = if composing { caret.column } else { text.len() };
            let ime = if composing {
                self.composition_text.as_str()
            } else {
                ""
            };
            let mut ranges = Vec::new();
            let mut start = 0;
            let mut width = 0.;
            let mut hints = hints.iter().peekable();
            for (offset, part) in [
                (0, &text[..insert]),
                (insert, ime),
                (insert + ime.len(), &text[insert..]),
            ] {
                let layout = font.layout_shared(part, self.font_px, &self.text_options(None));
                for cluster in &layout.clusters {
                    let at = offset + cluster.range.start;
                    let mut advance = cluster.width;
                    while let Some(h) = hints.next_if(|h| {
                        h.position.column
                            + if h.position.column >= insert {
                                ime.len()
                            } else {
                                0
                            }
                            <= at
                    }) {
                        advance +=
                            crate::editor_services::inlay_pill_total_width(&font, self.font_px, h);
                    }
                    if width + advance > wrap_w && at > start {
                        ranges.push(start..at);
                        start = at;
                        width = 0.;
                    }
                    width += advance;
                }
            }
            ranges.push(start..text.len() + ime.len());
            let source = |i: usize| i.min(insert) + i.saturating_sub(insert + ime.len());
            return ranges
                .into_iter()
                .map(|r| {
                    let first = r.start.saturating_sub(insert);
                    let last = r.end.saturating_sub(insert).min(ime.len());
                    (
                        source(r.start),
                        source(r.end),
                        (first < last).then_some(first..last),
                    )
                })
                .collect();
        }
        let layout = font.layout_shared(text, self.font_px, &self.text_options(Some(wrap_w)));
        if layout.lines.is_empty() {
            return std::iter::once((0, text.len(), None)).collect();
        }
        layout
            .lines
            .iter()
            .map(|l| (l.range.start, l.range.end, None))
            .collect()
    }
    fn ensure_wrap_counts(&self, font: &Font, wrap_w: f32) {
        if !self.word_wrap {
            return;
        }
        let mut cache = self.cache.borrow_mut();
        let ver = self.doc.version();
        let wb = wrap_w.to_bits();
        let f_id = self.editor_font(font).id();
        let px_b = self.font_px.to_bits();
        let current = (!self.composition_text.is_empty())
            .then(|| (self.doc.caret(), self.composition_text.as_str()));
        let ime_changed = cache.wrap_ime.as_ref().map(|(p, t)| (*p, t.as_str())) != current;
        if ime_changed {
            let old = cache.wrap_ime.take();
            cache.wrap_ime = current.map(|(p, t)| (p, t.to_owned()));
            if cache.wrap_version == ver && cache.wrap_counts.len() == self.doc.line_count() {
                for line in old
                    .map(|p| p.0.line)
                    .into_iter()
                    .chain(current.map(|p| p.0.line))
                {
                    if line < cache.wrap_counts.len() {
                        cache.wrap_counts[line] = self.wrap_slice_ranges(font, line, wrap_w).len();
                    }
                }
            } else {
                cache.wrap_counts.clear();
            }
        }
        if cache.wrap_version == ver
            && cache.wrap_width_bits == wb
            && cache.wrap_inlays == self.services.inlay_version
            && cache.tab_size == self.tab_size
            && cache.font_id == f_id
            && cache.font_px_bits == px_b
            && cache.wrap_counts.len() == self.doc.line_count()
        {
            return;
        }
        let count = self.doc.line_count();
        let incremental = self.doc.recent_edit().filter(|edit| {
            cache.wrap_version.wrapping_add(1) == ver
                && cache.wrap_width_bits == wb
                && cache.wrap_inlays == self.services.inlay_version
                && cache.tab_size == self.tab_size
                && cache.font_id == f_id
                && cache.font_px_bits == px_b
                && cache.wrap_counts.len() == count
                && edit.old_end_line == edit.new_end_line
                && edit.new_end_line < count
        });
        cache.wrap_counts.resize(count, 1);
        cache.wrap_version = ver;
        cache.wrap_inlays = self.services.inlay_version;
        cache.tab_size = self.tab_size;
        cache.wrap_width_bits = wb;
        cache.font_id = f_id;
        cache.font_px_bits = px_b;
        drop(cache);

        if let Some(edit) = incremental {
            for l in edit.start_line..=edit.new_end_line {
                let n = self.wrap_slice_ranges(font, l, wrap_w).len().max(1);
                self.cache.borrow_mut().wrap_counts[l] = n;
            }
            return;
        }
        let mut counts = Vec::with_capacity(count);
        for l in 0..count {
            let slices = self.wrap_slice_ranges(font, l, wrap_w);
            counts.push(slices.len().max(1));
        }
        self.cache.borrow_mut().wrap_counts = counts;
    }

    pub fn prediction_rows(&self, line: usize) -> usize {
        if self.fold_end_at(line).is_some()
            || self.doc.is_line_hidden(line)
            || !self.services.completions().is_empty()
            || self.prediction_marked()
            || self.prediction_edits().is_none()
        {
            return 0;
        }
        self.prediction
            .as_ref()
            .and_then(|p| p.rows.get(&line))
            .map_or(0, Vec::len)
    }
    fn rows_for_visible_line(&self, line: usize, wrap_counts: &[usize], h: f32) -> usize {
        let above = usize::from(self.has_above_lens(line));
        let body = if self.doc.is_line_hidden(line) {
            0
        } else if self.word_wrap {
            wrap_counts.get(line).copied().unwrap_or(1)
        } else {
            1
        };
        let (before, after) = self.block_counts(line, h);
        before + above + body + self.prediction_rows(line) + after
    }

    fn total_visual_rows(&self, bounds: Rect, font: &Font) -> usize {
        let h = self.effective_line_height(font);
        if !self.word_wrap {
            let count = self.doc.line_count();
            let uneven = self.uneven_lines(h);
            return uneven.last().map_or(count, |last| last.row + last.rows + count.saturating_sub(last.next)).max(1);
        }
        let wrap_w = self.wrap_width(bounds, font);
        self.ensure_wrap_counts(font, wrap_w);
        let cache = self.cache.borrow();
        let mut total = 0usize;
        let mut line = 0usize;
        let n = self.doc.line_count();
        while line < n {
            total += self.rows_for_visible_line(line, &cache.wrap_counts, h);
            line = self.next_visible_line_after(line);
        }
        total.max(1)
    }

    fn first_row_of_line(&self, bounds: Rect, font: &Font, target_line: usize) -> usize {
        let h = self.effective_line_height(font);
        let target_line = target_line.min(self.doc.line_count().saturating_sub(1));
        if !self.word_wrap {
            let uneven = self.uneven_lines(h);
            let Some(before) = uneven.partition_point(|at| at.line <= target_line).checked_sub(1).map(|at| &uneven[at]) else {
                return target_line;
            };
            if target_line >= before.next {
                return before.row + before.rows + target_line - before.next;
            }
            let line = before.line;
            return before.row + self.block_counts(line, h).0 + self.predicted_above(line) + usize::from(self.has_above_lens(line));
        }
        let wrap_w = self.wrap_width(bounds, font);
        self.ensure_wrap_counts(font, wrap_w);
        let cache = self.cache.borrow();
        let mut row = 0usize;
        let mut line = 0usize;
        while line < target_line {
            let next = self.next_visible_line_after(line);
            if next > target_line {
                break;
            }
            row += self.rows_for_visible_line(line, &cache.wrap_counts, h);
            line = next;
        }
        row += self.block_counts(line, h).0 + self.predicted_above(line);
        if self.has_above_lens(line) {
            row += 1;
        }
        row
    }

    fn visual_row_of_pos(&self, bounds: Rect, font: &Font, pos: TextPosition) -> usize {
        let mut row = self.first_row_of_line(bounds, font, pos.line);
        if self.word_wrap
            && pos.line < self.doc.line_count()
            && !self.is_line_folded_hidden(pos.line)
        {
            let slices = self.wrap_slice_ranges(font, pos.line, self.wrap_width(bounds, font));
            row += self.slice_index(pos, &slices);
        }
        row
    }

    fn visible_rows_in_window(
        &self,
        bounds: Rect,
        font: &Font,
        first_row: usize,
        count: usize,
    ) -> (usize, Scratch<VisualRow>) {
        let h = self.effective_line_height(font);
        let wrap_w = self.wrap_width(bounds, font);
        self.ensure_wrap_counts(font, wrap_w);
        let cache = self.cache.borrow();
        let mut out = Scratch::new();
        let (mut row_cursor, mut line) = if self.word_wrap {
            (0, 0)
        } else {
            let uneven = self.uneven_lines(h);
            match uneven.partition_point(|at| at.row <= first_row).checked_sub(1).map(|at| &uneven[at]) {
                None => (first_row, first_row),
                Some(at) if first_row < at.row + at.rows => (at.row, at.line),
                Some(at) => (first_row, at.next + first_row - at.row - at.rows),
            }
        };
        let n = self.doc.line_count();
        let end_row = first_row.saturating_add(count);

        while line < n && row_cursor < end_row {
            let rcount = self.rows_for_visible_line(line, &cache.wrap_counts, h);
            if row_cursor + rcount <= first_row {
                row_cursor += rcount;
                line = self.next_visible_line_after(line);
                continue;
            }
            let (before, after) = self.block_counts(line, h);
            let block_rows = |out: &mut Vec<VisualRow>, start: usize, n: usize, col: usize| {
                for _ in start.max(first_row)..(start + n).min(end_row) {
                    out.push(VisualRow {
                        block: Some(start..start + n),
                        line,
                        ime: None,
                        above_lens: false,
                        preview: None,
                        start_col: col,
                        end_col: col,
                        is_last_row_of_line: false,
                        wrapped: false,
                    });
                }
            };

            let has_above = self.has_above_lens(line);
            let above = self.predicted_above(line);
            for i in 0..above {
                if (first_row..end_row).contains(&(row_cursor + i)) {
                    out.push(VisualRow {
                        block: None,
                        line,
                        ime: None,
                        above_lens: false,
                        preview: Some(self.prediction.as_ref().unwrap().rows[&line][i]),
                        start_col: 0,
                        end_col: 0,
                        is_last_row_of_line: false,
                        wrapped: false,
                    });
                }
            }
            block_rows(&mut out, row_cursor + above, before, 0);
            let mut local_row = row_cursor + before + above;
            if has_above {
                if local_row >= first_row && local_row < end_row {
                    out.push(VisualRow {
                        block: None,
                        line,
                        ime: None,
                        above_lens: true,
                        preview: None,
                        start_col: 0,
                        end_col: 0,
                        is_last_row_of_line: false,
                        wrapped: false,
                    });
                }
                local_row += 1;
            }
            let lt = self.doc.line_at(line);
            if self.doc.is_line_hidden(line) {
                // Only the space between the lines.
            } else if self.word_wrap {
                let slices = self.wrap_slice_ranges(font, line, wrap_w);
                let total_s = slices.len();
                for (si, (s, e, ime)) in slices.into_iter().enumerate() {
                    if local_row >= end_row {
                        break;
                    }
                    if local_row >= first_row {
                        out.push(VisualRow {
                            block: None,
                            line,
                            ime,
                            above_lens: false,
                            preview: None,
                            start_col: s,
                            end_col: e,
                            is_last_row_of_line: si + 1 == total_s,
                            wrapped: si > 0,
                        });
                    }
                    local_row += 1;
                }
            } else if local_row >= first_row && local_row < end_row {
                out.push(VisualRow {
                    block: None,
                    line,
                    ime: (line == self.doc.caret().line && !self.composition_text.is_empty())
                        .then_some(0..self.composition_text.len()),
                    above_lens: false,
                    preview: None,
                    start_col: 0,
                    end_col: lt.len(),
                    is_last_row_of_line: true,
                    wrapped: false,
                });
            }
            let extra = self.prediction_rows(line) - above;
            if extra > 0
                && let Some(previews) = self.prediction.as_ref().and_then(|p| p.rows.get(&line))
            {
                let top = row_cursor + rcount - after - extra;
                for row in top.max(first_row)..(top + extra).min(end_row) {
                    out.push(VisualRow {
                        block: None,
                        line,
                        ime: None,
                        above_lens: false,
                        preview: Some(previews[above + row - top]),
                        start_col: 0,
                        end_col: 0,
                        is_last_row_of_line: false,
                        wrapped: false,
                    });
                }
            }
            block_rows(&mut out, row_cursor + rcount - after, after, lt.len());
            row_cursor += rcount;
            line = self.next_visible_line_after(line);
        }

        (first_row, out)
    }

    pub fn move_visual_rows(&mut self, bounds: Rect, font: &Font, by: i32, selecting: bool) {
        if by == 0 {
            return;
        }
        let project = |sel: horizon_text::TextSelection| {
            let at = self.visual_destination(bounds, font, sel.caret, by);
            horizon_text::TextSelection::new(at, if selecting { sel.anchor } else { at })
        };
        let primary = project(self.doc.selection());
        let extra = self
            .doc
            .extra_carets()
            .iter()
            .copied()
            .map(project)
            .collect::<Vec<_>>();
        self.doc.set_selections(primary, extra);
    }
    pub fn add_caret_visual(&mut self, bounds: Rect, font: &Font, by: i32) {
        let at = self.visual_destination(bounds, font, self.doc.caret(), by);
        if !self.doc.selections().iter().any(|s| s.caret == at) {
            self.doc.add_caret(at);
        }
    }
    fn visual_destination(
        &self,
        bounds: Rect,
        font: &Font,
        from: TextPosition,
        by: i32,
    ) -> TextPosition {
        let Some(xy) = self.position_screen_pos(bounds, font, from) else {
            return from;
        };
        let last = self.total_visual_rows(bounds, font).saturating_sub(1);
        let mut row = self
            .visual_row_of_pos(bounds, font, from)
            .saturating_add_signed(by as isize)
            .min(last);
        loop {
            let (_, rows) = self.visible_rows_in_window(bounds, font, row, 1);
            let Some(v) = rows.first() else {
                return from;
            };
            if v.block.is_none() && !v.above_lens && v.preview.is_none() {
                let y = bounds.y - self.scroll.get().y
                    + (row as f32 + 0.5) * self.effective_line_height(font);
                let mut p = self.point_to_position(bounds, font, Vec2::new(xy.x, y));
                if !v.is_last_row_of_line && p.column == v.end_col && p.column > v.start_col {
                    p = self.doc.adjacent(p, -1);
                }
                return p;
            }
            let next = if let Some(gap) = &v.block {
                if by < 0 {
                    gap.start.checked_sub(1)
                } else {
                    (gap.end <= last).then_some(gap.end)
                }
            } else {
                Some(row.saturating_add_signed(by.signum() as isize).min(last))
            };
            let Some(next) = next else { return from };
            if next == row {
                return from;
            }
            row = next;
        }
    }
    pub fn point_to_position(&self, bounds: Rect, font: &Font, point: Vec2) -> TextPosition {
        self.hit_position(bounds, font, point).0
    }
    fn pointer_position(&mut self, bounds: Rect, font: &Font, point: Vec2) -> TextPosition {
        let (pos, side) = self.hit_position(bounds, font, point);
        self.last_hit = Some((self.doc.version(), pos, side));
        pos
    }
    fn affinity(&self, pos: TextPosition) -> horizon_graphics::Affinity {
        self.last_hit
            .filter(|(version, p, _)| *version == self.doc.version() && *p == pos)
            .map(|(_, _, side)| side)
            .unwrap_or_default()
    }
    pub fn hit_position(
        &self,
        bounds: Rect,
        font: &Font,
        point: Vec2,
    ) -> (TextPosition, horizon_graphics::Affinity) {
        let origin_x = self.text_origin_x(bounds, font);
        let row_h = self.effective_line_height(font);
        let local_y = (point.y - bounds.y + self.scroll.get().y).max(0.0);
        let target_row = (local_y / row_h).floor() as usize;

        let (_, rows) = self.visible_rows_in_window(bounds, font, target_row, 1);
        let Some(vrow) = rows.into_iter().next() else {
            let last_line = self.doc.line_count().saturating_sub(1);
            return (
                TextPosition::new(last_line, self.doc.line_at(last_line).len()),
                Default::default(),
            );
        };
        if let Some((i, _)) = vrow.preview
            && let Some(edits) = self.prediction_edits()
        {
            return (edits[i].start, Default::default());
        }
        if vrow.block.is_some() {
            return (
                TextPosition::new(vrow.line, vrow.start_col),
                Default::default(),
            );
        }
        if vrow.above_lens {
            return (TextPosition::new(vrow.line, 0), Default::default());
        }
        let font = self.editor_font(font);
        let (col, side) = self
            .shaped_row(
                &font,
                vrow.line,
                vrow.start_col,
                vrow.end_col,
                vrow.ime.clone(),
                origin_x - self.scroll.get().x,
            )
            .hit(point.x);
        (TextPosition::new(vrow.line, col), side)
    }

    pub fn caret_screen_pos(&self, bounds: Rect, font: &Font) -> Option<Vec2> {
        self.position_screen_pos(bounds, font, self.doc.caret())
    }
    pub fn position_screen_pos(
        &self,
        bounds: Rect,
        font: &Font,
        caret: TextPosition,
    ) -> Option<Vec2> {
        if caret.line >= self.doc.line_count()
            || !self.doc.line_at(caret.line).is_char_boundary(caret.column)
            || self.is_line_folded_hidden(caret.line)
        {
            return None;
        }
        let row_h = self.effective_line_height(font);
        let row_idx = self.visual_row_of_pos(bounds, font, caret);
        let y = bounds.y - self.scroll.get().y + (row_idx + 1) as f32 * row_h;
        let wrap_w = self.wrap_width(bounds, font);
        let slices = self.wrap_slice_ranges(font, caret.line, wrap_w);
        let (start, end, ime) = &slices[self.slice_index(caret, &slices)];
        let font = self.editor_font(font);
        let row = self.shaped_row(
            &font,
            caret.line,
            *start,
            *end,
            ime.clone(),
            self.text_origin_x(bounds, &font) - self.scroll.get().x,
        );
        let mut x = row.x_at(caret.column, self.affinity(caret));
        if let Some(range) = ime
            && caret == self.doc.caret()
        {
            x += font
                .layout_shared(
                    &self.composition_text[range.clone()],
                    self.font_px,
                    &self.text_options(None),
                )
                .caret(self.preedit_cursor().saturating_sub(range.start))
                .position
                .x;
        }
        Some(Vec2::new(x, y))
    }

    fn update_ime_area(&self, ctx: &mut EventCtx, bounds: Rect, font: &Font) {
        if !ctx.focused || self.read_only {
            return;
        }
        if let Some(pos) = self.caret_screen_pos(bounds, font) {
            let row_h = self.effective_line_height(font);
            ctx.set_ime_area(Rect::new(pos.x, pos.y - row_h, 2.0, row_h));
        }
    }

    /// Brings the caret into view after a jump, in the middle when it was out of sight, so that what is
    /// around it can be read too. It is out of sight in the upper and lower `margin` of the view as well.
    pub(super) fn show_place(&mut self, bounds: Rect, font: &Font, margin: f32) {
        self.sync_inlays();
        self.reveal_caret_if_folded();
        let before = self.scroll.get().y;
        self.ensure_caret_visible(bounds, font);
        let row_h = self.effective_line_height(font);
        let top = self.visual_row_of_pos(bounds, font, self.doc.caret()) as f32 * row_h;
        let covered = self
            .reveal_below
            .clamp(0., (bounds.height - row_h * 3.).max(0.));
        let y = top - self.scroll.get().y;
        let hidden = covered > 0. && y < covered;
        let free = margin * bounds.height;
        let at_an_edge = y < free || y + row_h > bounds.height - free;
        if self.scroll.get().y != before || hidden || at_an_edge && margin > 0. {
            let max = self.max_scroll(bounds, font).y;
            let middle = (covered + bounds.height) * 0.5;
            self.scroll.get_mut().y = (top + row_h * 0.5 - middle).clamp(0., max);
        }
    }

    fn ensure_caret_visible(&mut self, bounds: Rect, font: &Font) {
        self.ensure_caret_row_visible(bounds, font);
        self.ensure_caret_column_visible(bounds, font);
    }

    fn ensure_caret_row_visible(&mut self, bounds: Rect, font: &Font) {
        self.sync_inlays();
        self.reveal_caret_if_folded();
        let row_h = self.effective_line_height(font);
        let caret = self.doc.caret();
        let row_idx = self.visual_row_of_pos(bounds, font, caret);
        let top = row_idx as f32 * row_h;
        let bottom = top + row_h;
        let reserve = (self.sticky_lines(caret.line).len() as f32 * row_h)
            .min((bounds.height - row_h).max(0.));
        if top < self.scroll.get().y + reserve {
            self.scroll.get_mut().y = (top - reserve).max(0.);
        }
        let view_h = (bounds.height - self.level_bar_height(bounds, font)).max(row_h);
        if bottom > self.scroll.get().y + view_h {
            self.scroll.get_mut().y = bottom - view_h;
        }
    }

    fn ensure_caret_column_visible(&mut self, bounds: Rect, font: &Font) {
        if self.word_wrap {
            self.scroll.get_mut().x = 0.0;
        } else {
            let gutter_w = self.gutter_width(font);
            let line_x = self.caret_screen_pos(bounds, font).map_or(0., |pos| {
                pos.x + self.scroll.get().x - self.text_origin_x(bounds, font)
            });
            let caret_x = gutter_w + line_x;
            let map_w = minimap_rect(bounds, self.minimap)
                .map(|r| r.width + 10.0)
                .unwrap_or(0.0);
            let view_w = (bounds.width - map_w).max(40.0);
            if caret_x - self.scroll.get().x < gutter_w + 4.0 {
                self.scroll.get_mut().x = (caret_x - gutter_w - 4.0).max(0.0);
            }
            if caret_x - self.scroll.get().x > view_w - 20.0 {
                self.scroll.get_mut().x = (caret_x - view_w + 20.0).max(0.0);
            }
        }
        let max = self.max_scroll(bounds, font);
        self.scroll.set(self.scroll.get().clamp(Vec2::ZERO, max));
    }

    fn cached_max_line_px(&self, font: &Font) -> f32 {
        let ver = self.doc.version();
        let font = self.editor_font(font);
        let key = (
            font.id(),
            self.font_px.to_bits(),
            self.tab_size,
            self.services.inlay_version,
        );
        let mut cache = self.cache.borrow_mut();
        let count = self.doc.line_count();
        let unchanged = cache.width_key == Some(key) && cache.max_width_version == ver;
        if unchanged && cache.widths_read >= count {
            return cache.max_line_px;
        }
        let mut affected = 0..0;
        if unchanged {
        } else if cache.width_key == Some(key)
            && let Some(edit) = self.doc.lines_changed_since(cache.max_width_version, cache.widths.len())
            && edit.new_end_line - edit.start_line < LINES_A_FRAME
            && cache.widths.len() + edit.new_end_line == count + edit.old_end_line
        {
            affected = edit.start_line..edit.new_end_line + 1;
            cache.widths.splice(
                edit.start_line..=edit.old_end_line,
                std::iter::repeat_n(0., affected.len()),
            );
            if edit.start_line < cache.widths_read {
                cache.widths_read = (cache.widths_read + affected.end)
                    .saturating_sub(edit.old_end_line + 1)
                    .max(affected.end);
            }
        } else {
            cache.widths.clear();
            cache.widths.resize(count, 0.);
            cache.widths_read = 0;
        }
        let unread = cache.widths_read..(cache.widths_read + LINES_A_FRAME).min(count);
        cache.widths_read = unread.end;
        let opts = self.text_options(None);
        if cache.width_key != Some(key) {
            cache.cell = shaped::monospace_cell(&font, self.font_px, &opts);
        }
        let cell = cache.cell;
        let services = self.services();
        for line in affected.chain(unread) {
            let text = self.doc.line_at(line);
            // Nearly every line of code. Shaping all lines of a long file takes seconds.
            let shaped = cell
                .and_then(|cell| Some(shaped::cells_of(text, self.tab_size)? as f32 * cell))
                .unwrap_or_else(|| font.layout_shared(text, self.font_px, &opts).size.x);
            cache.widths[line] = shaped
                + services.inlays_width_between(&font, self.font_px, line, 0, text.len() + 1);
        }
        cache.width_key = Some(key);
        cache.max_width_version = ver;
        cache.max_line_px = cache.widths.iter().copied().fold(0., f32::max) + 40.;
        cache.max_line_px
    }

    fn max_scroll(&self, bounds: Rect, font: &Font) -> Vec2 {
        let row_h = self.effective_line_height(font);
        let content_h = self.total_visual_rows(bounds, font) as f32 * row_h;
        let mut max_y = (content_h - bounds.height + row_h * 2.0).max(0.0);
        if self.scroll_past_end && max_y > 0.0 {
            max_y = max_y.max(content_h - row_h);
        }
        if self.word_wrap {
            return Vec2::new(0.0, max_y);
        }
        let mut max_w = self.cached_max_line_px(font);
        if self.cache.borrow().widths_read < self.doc.line_count() {
            // Longer lines may come, so what is scrolled to the side stays there.
            max_w = max_w.max(self.scroll.get().x + self.text_area_width(bounds, font));
        }
        if !self.composition_text.is_empty() {
            let font = self.editor_font(font);
            let text = self.doc.line_at(self.doc.caret().line);
            let opts = self.text_options(None);
            max_w = max_w.max(
                font.layout_shared(text, self.font_px, &opts).size.x
                    + self.services().inlays_width_between(
                        &font,
                        self.font_px,
                        self.doc.caret().line,
                        0,
                        text.len() + 1,
                    )
                    + font
                        .layout_shared(&self.composition_text, self.font_px, &opts)
                        .size
                        .x
                    + 40.,
            );
        }
        let view_w = self.text_area_width(bounds, font);
        Vec2::new((max_w - view_w).max(0.0), max_y)
    }

    fn ensure_paint_caches(&self) {
        self.read_syntax_folds(LINES_A_FRAME);
        let mut cache = self.cache.borrow_mut();
        let doc_ver = self.doc.version();
        let caret = self.doc.caret();
        if cache.semantic_version != self.services.semantic_tokens_version()
            || cache.semantic_doc_version != doc_ver
        {
            let EditorCache {
                semantic_index,
                rich_semantic_spans,
                semantic_version,
                semantic_doc_version,
                ..
            } = &mut *cache;
            if *semantic_version == self.services.semantic_tokens_version() {
                follow_edits(
                    semantic_index,
                    rich_semantic_spans,
                    &self.doc,
                    *semantic_doc_version,
                );
            } else {
                sync_semantic_index(
                    semantic_index,
                    rich_semantic_spans,
                    &self.doc,
                    &self.services,
                );
            }
            cache.semantic_version = self.services.semantic_tokens_version();
            cache.semantic_doc_version = doc_ver;
        }
        if cache.bracket_version != doc_ver
            || cache.bracket_caret != caret
            || cache.bracket_language != Some(self.language)
            || cache.bracket_read != self.syntax().lines_read()
        {
            cache.bracket_read = self.syntax().lines_read();
            cache.bracket_version = doc_ver;
            cache.bracket_caret = caret;
            cache.bracket_language = Some(self.language);
            cache.bracket_pair = compute_bracket_pair(&self.doc, |l| self.line_spans(l), BRACKETS_SEEN);
            cache.bracket_scope = if self.bracket_scope_guides {
                compute_bracket_scope(&self.doc, |l| self.line_spans(l), BRACKETS_SEEN)
            } else {
                None
            };
        }
        cache.lens_hits.clear();
    }

    /// Lets go of what the pointer holds, as when Escape is pressed or something opens over the code and the release
    /// never comes. What is chosen stays chosen, carried text stays where it was, and a number keeps its value.
    pub fn end_drag(&mut self) {
        self.end_scrub();
        self.end_room_drag();
        self.dragging = false;
        self.drag_at = None;
        self.text_drag = None;
        self.minimap_dragging = false;
        self.held_bar = None;
    }

    fn handle_pointer_drag(
        &mut self,
        bounds: Rect,
        font: &Font,
        pos_px: Vec2,
        mods: horizon_input::Modifiers,
    ) {
        self.drag_at = Some((pos_px, mods));
        let seen = self.rows_seen(bounds, font);
        // Outside of the rows the nearest of them is meant. Those beyond it come as the text scrolls.
        let row = pos_px.y.clamp(seen.y, (seen.bottom() - 1.0).max(seen.y));
        let pos = self.pointer_position(bounds, font, Vec2::new(pos_px.x, row));
        if self.pull_text(pos, pos_px) {
            return;
        }
        let anchor = self.drag_anchor.unwrap_or(pos);
        if self.click_count == 2 {
            let (ws, we) = self.drag_word.unwrap_or((anchor, anchor));
            self.doc.select_words_to(ws, we, pos);
        } else if self.click_count == 3 {
            let a_line = anchor.line.min(pos.line);
            let b_line = anchor.line.max(pos.line);
            self.doc.select(
                TextPosition::new(a_line, 0),
                TextPosition::new(b_line, self.doc.line_at(b_line).len()),
            );
        } else if self.selects_box(mods) {
            let from = self.drag_corner.unwrap_or_else(|| self.doc.corner_of(anchor, self.tab_size));
            let to = self.corner_at(bounds, font, pos_px, pos);
            self.doc.select_box(from, to, self.tab_size);
        } else {
            self.doc.select(anchor, pos);
        }
        self.ensure_caret_column_visible(bounds, font);
    }

    /// Whether a drag selects the same columns of every line and not the text between two places.
    fn selects_box(&self, mods: horizon_input::Modifiers) -> bool {
        self.column_selection || mods.alt && mods.shift
    }

    /// The corner of a box at `at`, where `pos` is the nearest place in the text. It can be to the right of the line.
    fn corner_at(&self, bounds: Rect, font: &Font, at: Vec2, pos: TextPosition) -> BoxCorner {
        let mut corner = self.doc.corner_of(pos, self.tab_size);
        if pos.column == self.doc.line_at(pos.line).len()
            && let Some(end) = self.position_screen_pos(bounds, font, pos)
        {
            let beyond = (at.x - end.x) / self.mono_advance(&self.editor_font(font));
            corner.column += beyond.round().max(0.) as usize;
        }
        corner
    }

    /// The headers that stay over the top of the text, as many as there are rows under them.
    fn headers_on_top(&self, bounds: Rect, font: &Font) -> Vec<usize> {
        let first = (self.scroll.get().y / self.effective_line_height(font)) as usize;
        let (_, rows) = self.visible_rows_in_window(bounds, font, first, 5);
        self.sticky_above(rows.iter().map(|row| row.line))
    }

    /// The part of the view where rows of the text are seen, between the headers and the bar at the bottom.
    fn rows_seen(&self, bounds: Rect, font: &Font) -> Rect {
        let row = self.effective_line_height(font);
        let headers = self.headers_on_top(bounds, font).len() as f32 * row;
        let height = bounds.height - headers - self.level_bar_height(bounds, font);
        Rect::new(bounds.x, bounds.y + headers, bounds.width, height.max(row))
    }

    /// Scrolls no further than a row that was pressed and is cut off at an edge needs. More would put other text under
    /// the pointer, and a drag that begins there would choose lines nobody pointed at.
    fn show_whole_caret_row(&mut self, bounds: Rect, font: &Font) {
        let seen = self.rows_seen(bounds, font);
        let row = self.effective_line_height(font);
        let place = self.visual_row_of_pos(bounds, font, self.doc.caret()) as f32 * row;
        let top = bounds.y + place - self.scroll.get().y;
        let by = (top + row - seen.bottom()).max(0.0) - (seen.y - top).max(0.0);
        let max = self.max_scroll(bounds, font).y;
        self.scroll.get_mut().y = (self.scroll.get().y + by).clamp(0.0, max);
    }

    /// While the pointer is held above or below the rows the text goes on scrolling, faster the further away it is,
    /// and what is chosen grows with it.
    fn tick_drag(&mut self, ctx: &mut EventCtx, dt: f32) {
        let Some((at, mods)) = self.drag_at.filter(|_| self.dragging) else {
            return;
        };
        if ctx.bounds.height <= 0.0 {
            return;
        }
        let bounds = ctx.bounds;
        let font = self.editor_font(&ctx.font);
        let seen = self.rows_seen(bounds, &font);
        let past = (at.y - seen.y).min(0.0) + (at.y - seen.bottom()).max(0.0);
        if past == 0.0 {
            return;
        }
        let row = self.effective_line_height(&font);
        let speed = (past.abs() * 10.0 + row * 6.0).min(row * 120.0) * past.signum();
        let max = self.max_scroll(bounds, &font);
        let before = self.scroll.get();
        let next = (before.y + speed * dt.clamp(0.0, 0.05)).clamp(0.0, max.y);
        if next == before.y {
            return;
        }
        self.scroll_ease_y.set_offset(next, max.y);
        self.scroll.set(Vec2::new(before.x, next));
        self.handle_pointer_drag(bounds, &font, at, mods);
        self.update_ime_area(ctx, bounds, &font);
        ctx.redraw();
        ctx.request_smooth();
    }

    /// Project the minimap onto the same scroll extent, leaving virtual rows blank.
    /// Empty means one source line per row, with no per-document mapping needed.
    fn minimap_source_rows(&self, h: f32, lines: &mut Vec<usize>) {
        lines.clear();
        if !self.word_wrap
            && self.folded.is_empty()
            && self.doc.hidden_lines().is_empty()
            && self.lenses.is_empty()
            && self.prediction.is_none()
            && self.block_spaces().is_empty()
        {
            return;
        }
        let cache = self.cache.borrow();
        lines.resize(self.doc.line_count(), usize::MAX);
        let mut line = 0;
        let mut row = 0;
        while line < lines.len() {
            if !self.doc.is_line_hidden(line) {
                lines[line] = row
                    + self.block_counts(line, h).0
                    + self.predicted_above(line)
                    + usize::from(self.has_above_lens(line));
            }
            row += self.rows_for_visible_line(line, &cache.wrap_counts, h);
            line = self.next_visible_line_after(line);
        }
    }

    fn scroll_from_minimap(&mut self, map_rect: Rect, bounds: Rect, font: &Font, y: f32) {
        let max = self.max_scroll(bounds, font);
        let t = ((y - map_rect.y) / map_rect.height.max(1.0)).clamp(0.0, 1.0);
        let row_h = self.effective_line_height(font);
        let content_h = self.total_visual_rows(bounds, font) as f32 * row_h;
        let target_center = t * content_h - bounds.height * 0.5;
        self.scroll.get_mut().y = target_center.clamp(0.0, max.y);
    }

    fn apply_find_action(&mut self, action: FindAction, bounds: Rect, font: &Font) {
        if self.read_only && matches!(action, FindAction::ReplaceOne | FindAction::ReplaceAll) {
            return;
        }
        match action {
            FindAction::None | FindAction::UiChanged => {}
            FindAction::OptionsChanged => {
                self.find.sync_matches(&self.doc);
                if !self.find.query.is_empty() {
                    let origin = self
                        .find
                        .selection_scope
                        .map(|(s, _)| s)
                        .unwrap_or_else(|| self.doc.selection_start());
                    if self
                        .doc
                        .find_from(self.find.query.text(), self.find.options(), origin, true)
                    {
                        self.found_selection();
                        self.show_place(bounds, font, 0.);
                    }
                    self.find.error = self.doc.find_error().map(|s| s.to_owned());
                } else {
                    self.find.error = None;
                }
            }
            FindAction::Find(fwd) => {
                self.perform_find(fwd);
                self.show_place(bounds, font, 0.);
            }
            FindAction::SelectAll => {
                self.select_all_matches();
                self.show_place(bounds, font, 0.);
            }
            FindAction::ReplaceOne => {
                self.perform_replace();
                self.show_place(bounds, font, 0.);
            }
            FindAction::ReplaceAll => {
                self.perform_replace_all();
                self.show_place(bounds, font, 0.);
            }
            FindAction::Close => self.close_find(),
        }
    }

    fn paint_selection_range(
        &self,
        canvas: &mut Canvas,
        line: usize,
        row_start: usize,
        row_end: usize,
        sel_start: TextPosition,
        sel_end: TextPosition,
        row: &shaped::Row,
        y: f32,
        row_h: f32,
        color: Color,
    ) {
        if line < sel_start.line || line > sel_end.line {
            return;
        }
        let s = if line == sel_start.line {
            sel_start.column.max(row_start).min(row_end)
        } else {
            row_start
        };
        let e = if line == sel_end.line {
            sel_end.column.max(row_start).min(row_end)
        } else {
            row_end
        };
        if e <= s {
            if line < sel_end.line
                && sel_start.line != sel_end.line
                && row_end == self.doc.line_at(line).len()
            {
                let ex = row.x(row_end);
                canvas.rounded_rect(Rect::new(ex, y + 1.0, 6.0, (row_h - 2.0).max(2.0)), 3.0, color);
            }
            return;
        }
        for (x, w) in row.boxes(s, e) {
            let r = Rect::new(x, y, w.max(2.), row_h);
            let tl = if line == sel_start.line { 3.0 } else { 0.0 };
            let bl = if line == sel_end.line { 3.0 } else { 0.0 };
            let tr = if line == sel_start.line { 3.0 } else { 0.0 };
            let br = if line == sel_end.line { 3.0 } else { 0.0 };
            canvas.rounded_rect_corners(r, [tl, tr, br, bl], color);
        }
    }

    fn paint_ime_preedit(
        &self,
        canvas: &mut Canvas,
        font: &Font,
        ime_x: f32,
        y: f32,
        row_h: f32,
        text_y_off: f32,
        opts: &TextOptions,
        theme: &crate::Theme,
        part: &Range<usize>,
    ) {
        let text = &self.composition_text[part.clone()];
        let ime_layout = font.layout_shared(text, self.font_px, opts);
        let ime_w = ime_layout.size.x.max(4.0);
        let box_rect = Rect::new(ime_x, y + 1.0, ime_w, (row_h - 2.0).max(2.0));
        canvas.fill_rect(box_rect, theme.filled());

        if let Some(range) = &self.composition_cursor {
            let s =
                clamp_char_boundary(text, range.start.saturating_sub(part.start).min(text.len()));
            let e = clamp_char_boundary(text, range.end.saturating_sub(part.start).min(text.len()));
            if e > s {
                for r in ime_layout.selection_rects(s..e) {
                    canvas.fill_rect(
                        Rect::new(ime_x + r.x, y + 1., r.width.max(2.), (row_h - 2.).max(2.)),
                        theme.selection.with_alpha(0.6),
                    );
                }
            }
        }

        canvas.text_with(
            font,
            text,
            Vec2::new(ime_x, y + text_y_off),
            self.font_px,
            opts,
            theme.ink(),
        );
        canvas.line(
            Vec2::new(ime_x, box_rect.bottom()),
            Vec2::new(ime_x + ime_w, box_rect.bottom()),
            1.5,
            theme.accent,
        );
        let cursor = self.preedit_cursor();
        if !part.contains(&cursor) && !(cursor == part.end && cursor == self.composition_text.len())
        {
            return;
        }
        let caret_byte = cursor - part.start;
        let cx = ime_x + ime_layout.caret(caret_byte).position.x;
        canvas.fill_rect(
            Rect::new(cx, y + 1.0, 2.0, (row_h - 2.0).max(2.0)),
            theme.accent,
        );
    }
}

impl Widget for CodeEditor {
    /// The line of the caret, and which one that is. The text can be long, so it isn't all in here.
    fn access_node(&self, bounds: Rect) -> Option<AccessNode> {
        const LONG: usize = 500;
        let line = self.caret_position().line;
        let shown: String = self.doc.line_at(line).chars().take(LONG).collect();
        let role = if self.read_only { Role::Document } else { Role::MultilineTextInput };
        let node = AccessNode::new(role, "", bounds);
        Some(node.with_value(shown).placed(line, self.doc.line_count()))
    }

    fn keep_drag(&mut self) {
        self.end_drag();
    }

    fn prepare_measure(&mut self, font: &Font) -> bool {
        if !self.services.completions().is_empty() {
            self.editor_font(font);
        }
        let versions = (self.doc.version(), self.services.semantic_tokens_version());
        if self.syntax().version != versions.0 {
            self.ensure_highlight();
        }
        self.cache
            .get_mut()
            .painted_versions
            .is_some_and(|last| last != versions)
    }

    fn measure(&self, _font: &Font, available: Vec2) -> Vec2 {
        Vec2::new(available.x.max(200.0), available.y.max(120.0))
    }

    fn theme_changed(&mut self, theme: &crate::Theme) {
        self.room_theme_changed(theme);
    }

    fn scale_changed(&mut self, ui_scale: f32, display_scale: f32) {
        self.room_scale_changed(ui_scale, display_scale);
    }

    fn tooltip_at(&self, bounds: Rect, point: Vec2) -> Option<String> {
        if self.find.open {
            let layout = self.find.layout(bounds, self.read_only, &self.doc);
            if layout.bar.contains(point) {
                let button = self.find.hit_button(&layout, point)?;
                return Some(self.find.says(button).to_owned()).filter(|says| !says.is_empty());
            }
        }
        let bounds = self.text_bounds(bounds);
        match self.room_content_at(bounds, point) {
            Some((content, full)) => content.tooltip_at(full, point),
            None => self.tooltip().map(str::to_owned),
        }
    }

    fn accepts_text(&self) -> bool {
        if let Some(content) = self.focused_room_content() {
            return content.accepts_text();
        }
        !self.read_only || self.find.open
    }

    fn wants_tab(&self) -> bool {
        if let Some(content) = self.focused_room_content() {
            return content.wants_tab();
        }
        (!self.read_only && !self.tab_moves_focus)
            || self.find.open
            || self.has_active_snippet()
            || !self.services.completions().is_empty()
            || (self.prediction_takes_tab && self.prediction_edits().is_some())
            || (self.prediction.is_none() && self.services.inline_completion().is_some())
    }

    fn context_menu_at(&self, bounds: Rect, point: Vec2) -> Vec<crate::ContextMenuEntry> {
        let bounds = self.text_bounds(bounds);
        if let Some(entries) = self.room_menu(bounds, point) {
            return entries;
        }
        if !bounds.contains(point) || self.breakpoint_line_at(point).is_some() {
            return Vec::new();
        }
        let selection = self.doc.has_selection()
            || (self.doc.has_extra_carets() && !self.doc.selected_text_of_every().is_empty());
        crate::menus::clipboard_entries(selection, !self.read_only, true)
    }

    fn on_context_menu_action(&mut self, id: &str, ctx: &mut EventCtx) -> bool {
        if !ctx.enabled {
            return false;
        }
        if let Some(handled) = self.room_menu_action(id, ctx) {
            return handled;
        }
        let selection = self.doc.has_selection()
            || (self.doc.has_extra_carets() && !self.doc.selected_text_of_every().is_empty());
        if (self.read_only && matches!(id, "cut" | "paste"))
            || (!selection && matches!(id, "cut" | "copy"))
        {
            return false;
        }
        let Some(event) = crate::menus::clipboard_menu_event(
            id,
            ctx.bounds.center(),
            ctx.context_menu_clipboard.as_deref(),
        ) else {
            return false;
        };
        self.event(ctx, &event);
        ctx.redraw();
        true
    }

    fn tooltip(&self) -> Option<&str> {
        self.annotation_tooltip()
    }

    fn accepts_scroll(&self) -> bool {
        true
    }

    /// Only an editor with more text than it shows scrolls, so a finger on a short one selects and
    /// a swipe over it moves the page it sits in.
    fn accepts_scroll_in(&self, bounds: Rect) -> bool {
        let bounds = self.text_bounds(bounds);
        let painted = self.cache.borrow().painted_view.clone();
        match painted {
            Some((_, font)) => self.max_scroll(bounds, &font) != Vec2::ZERO,
            None => true,
        }
    }

    fn can_autoscroll_at(&self, bounds: Rect, point: Vec2) -> (bool, bool) {
        let bounds = self.text_bounds(bounds);
        if !bounds.contains(point) {
            return (false, false);
        }
        let font = self
            .cache
            .borrow()
            .painted_view
            .as_ref()
            .map(|(_, font)| font.clone());
        let max = self.max_scroll(bounds, &font.unwrap_or_default());
        (max.x > 0.0, max.y > 0.0)
    }

    fn autoscroll_at(&mut self, bounds: Rect, _anchor: Vec2, delta_px: Vec2) -> bool {
        let bounds = self.text_bounds(bounds);
        let font = self
            .cache
            .borrow()
            .painted_view
            .as_ref()
            .map(|(_, font)| font.clone());
        let max = self.max_scroll(bounds, &font.unwrap_or_default());
        let before = self.scroll.get();
        let next = (before + delta_px).clamp(Vec2::ZERO, max);
        self.scroll_ease_y.set_offset(next.y, max.y);
        self.scroll.set(next);
        self.scroll_dirty |= before != next;
        before != next
    }

    fn cursor(&self, bounds: Rect, point: Vec2) -> Option<Cursor> {
        if self.is_scrubbing() {
            return Some(Cursor::ResizeHorizontal);
        }
        if self.is_pulling_text() {
            return Some(Cursor::Default);
        }
        let whole = bounds;
        let bounds = self.text_bounds(whole);
        if self.find.open {
            let layout = self.find.layout(whole, self.read_only, &self.doc);
            if layout.bar.contains(point) || whole.contains(point) && point.y < bounds.y {
                return Some(match self.find.hit_button(&layout, point) {
                    Some(find_bar::FindButton::QueryBox | find_bar::FindButton::ReplaceBox) => Cursor::Text,
                    Some(button) if self.find.is_enabled(button) => Cursor::Pointer,
                    _ => Cursor::Default,
                });
            }
        }
        if let Some((content, full)) = self.room_content_at(bounds, point) {
            return Some(content.cursor(full, point).unwrap_or(Cursor::Default));
        }
        if self.annotation_cursor(point) || self.swatch_cursor(point) {
            return Some(Cursor::Pointer);
        }
        if let Some((_, font)) = self.painted()
            && (self.head_name_at(bounds, &font, point).is_some() || self.gutter_cursor(bounds, &font, point))
        {
            return Some(Cursor::Pointer);
        }
        // Measuring for the bars writes to the cache.
        let font = self
            .cache
            .borrow()
            .painted_view
            .as_ref()
            .map(|(_, font)| font.clone());
        if font.is_some_and(|font| self.is_over_scroll_bar(bounds, &font, point)) {
            return Some(Cursor::Default);
        }
        if minimap_rect(bounds, self.minimap).is_some_and(|r| r.contains(point)) {
            return Some(Cursor::Pointer);
        }
        if self
            .cache
            .borrow()
            .lens_hits
            .iter()
            .any(|h| h.rect.contains(point))
        {
            return Some(Cursor::Pointer);
        }
        if point.x < bounds.x + 48.0 {
            return Some(Cursor::Pointer);
        }
        Some(if self.link.is_some() { Cursor::Pointer } else { Cursor::Text })
    }

    fn paint(&self, ctx: &mut Paint<'_>) {
        self.paint_between(ctx, 1.);
    }

    fn interpolating(&self) -> bool {
        !self.dragging && !self.minimap_dragging && self.previous_scroll.get() != self.scroll.get()
    }

    fn paint_between(&self, ctx: &mut Paint<'_>, fraction: f32) {
        let code_font = self.editor_font(ctx.font);
        let font = &code_font;
        let theme = ctx.theme;
        let ink = theme.syntax_ink(self.background.unwrap_or(theme.window()));
        let whole = ctx.bounds;
        let bounds = self.text_bounds(whole);
        self.find_whole.set(Some(whole));
        ctx.bounds = bounds;
        self.ensure_paint_caches();
        self.annotations.begin_paint();
        self.begin_gutter_paint();
        if self.begin_swatch_paint() || self.cache.borrow().folds_stale {
            ctx.redraw_after(0.);
        }
        self.cache.borrow_mut().painted_versions =
            Some((self.doc.version(), self.services.semantic_tokens_version()));
        self.cache.borrow_mut().painted_view = Some((bounds, font.clone()));
        self.put_place_back(bounds, font);
        let max = self.max_scroll(bounds, font);
        if let Some(fraction) = self.take_pending_scroll_fraction() {
            let mut at = self.scroll.get();
            at.y = fraction * max.y;
            self.scroll.set(at);
        }
        self.scroll.set(self.scroll.get().clamp(Vec2::ZERO, max));

        // Draw the union of the painted and current windows so a partially
        // revealed row moves with its neighbours. Hit geometry stays current.
        let target = self.scroll.get();
        let mut scroll = target;
        let scale = ctx.scale.max(0.001);
        let pixels = (target - self.previous_scroll.get().clamp(Vec2::ZERO, max)) * scale;
        if fraction < 1.
            && self.interpolating()
            && !ctx.pressed
            && crate::Appearance::motion_speed() > 0.
            && pixels.length_squared() <= 256. * 256.
        {
            scroll = (target - (pixels * (1. - fraction)).round() / scale).clamp(Vec2::ZERO, max);
        }
        let hit_delta = scroll - target;
        let row_h = self.effective_line_height(font);
        let text_y_off = ((row_h - font.line_height(self.font_px)) * 0.5)
            .round()
            .max(0.0);
        let lanes = self.gutter_lanes(font);
        let gutter_w = lanes.width;
        let origin_x = bounds.x + gutter_w;
        let map_rect = minimap_rect_for_content(bounds, self.minimap, max.y + bounds.height);
        let text_clip_right = map_rect.map(|r| r.x - 2.0).unwrap_or(bounds.right() - 6.0);
        let text_viewport = Rect::new(
            origin_x,
            bounds.y,
            (text_clip_right - origin_x).max(0.0),
            bounds.height,
        );
        let space_w = {
            let w = font.measure(" ", self.font_px).x;
            if w > 0.0 { w } else { self.mono_advance(font) }
        };

        let error_line = self.syntax_error().map(|e| e.line);
        let telling = self
            .services
            .starts_to_tell(self.doc.version(), self.doc.caret().line);
        let paper = self.background.unwrap_or(theme.window());
        ctx.canvas.fill_rect(whole, paper);
        if let Some(ref img) = self.background_image
            && self.background_opacity > 0.001
        {
            let img_size = img.size();
            if img_size.x > 0.0 && img_size.y > 0.0 {
                let max_h = (bounds.height * 0.45).max(80.0);
                let max_w = ((text_clip_right - origin_x) * 0.45).max(80.0);
                let s = (max_h / img_size.y).min(max_w / img_size.x).min(1.0);
                let w = img_size.x * s;
                let h = img_size.y * s;
                let pad_r = 16.0;
                let pad_b = 12.0;
                let dest = Rect::new(
                    (text_clip_right - w - pad_r).max(origin_x),
                    (bounds.bottom() - h - pad_b).max(bounds.y),
                    w,
                    h,
                );
                let tint = Color::rgba(1.0, 1.0, 1.0, self.background_opacity.clamp(0.0, 1.0));
                ctx.canvas.clipped(text_viewport, |c| {
                    c.image(img, dest, tint);
                });
            }
        }
        if !self.in_a_field {
            ctx.canvas.stroke_rect(whole, 0.0, 1.0, theme.line());
        }

        let first_row = ((scroll.y.min(target.y) / row_h).floor() as isize).max(0) as usize;
        let visible_count =
            (((bounds.height + hit_delta.y.abs()) / row_h).ceil() as usize + 2).max(1);
        let (_, vrows) = self.visible_rows_in_window(bounds, font, first_row, visible_count);
        let opts = self.text_options(None);

        let snippet_highlights = self
            .snippet
            .as_ref()
            .filter(|s| s.is_active())
            .map(|s| s.highlights(&self.doc))
            .unwrap_or_default();

        let mut visible_find_matches = Vec::new();
        if self.find.open && !vrows.is_empty() {
            let first_vis_line = vrows.first().map(|r| r.line).unwrap_or(0);
            let last_vis_line = vrows.last().map(|r| r.line).unwrap_or(first_vis_line);
            self.find.collect_visible_matches(
                &self.doc,
                first_vis_line,
                last_vis_line,
                &mut visible_find_matches,
            );
        }

        let caret = self.doc.caret();
        let sel_start = self.doc.selection_start();
        let sel_end = self.doc.selection_end();
        let cache = self.cache.borrow();
        let bracket_pair = cache.bracket_pair;
        let bracket_scope = cache.bracket_scope;
        drop(cache);

        let read = self.syntax().lines_read();
        let glimpse = match (vrows.first(), vrows.last()) {
            (Some(first), Some(last)) if self.highlight => {
                self.syntax().glimpse(&self.doc, first.line..last.line + 1)
            }
            _ => None,
        };
        let mut merged_spans = Scratch::<SyntaxSpan>::new();
        let mut new_lens_hits: Vec<LensHitRect> = Vec::new();

        ctx.canvas.clipped(bounds, |canvas| {
            paint_rulers(
                canvas,
                &self.rulers,
                space_w,
                origin_x,
                scroll.x,
                text_viewport,
                theme,
            );

            let mut marks = marks::LineMarks::default();
            for (idx, vrow) in vrows.iter().enumerate() {
                let di = first_row + idx;
                let y = bounds.y - scroll.y + di as f32 * row_h;
                let line = vrow.line;

                if vrow.block.is_some() {
                    continue;
                }
                if let Some((i, start)) = vrow.preview
                    && let Some(edits) = self.prediction_edits()
                {
                    let text = edits[i].text[start..]
                        .split('\n')
                        .next()
                        .unwrap_or_default();
                    canvas.fill_rect(
                        Rect::new(origin_x, y, text_viewport.width, row_h),
                        theme.accent.with_alpha(0.09),
                    );
                    canvas.text_with(
                        font,
                        text,
                        Vec2::new(origin_x - scroll.x, y + text_y_off),
                        self.font_px,
                        &opts,
                        theme.quiet(),
                    );
                    continue;
                }
                if vrow.above_lens {
                    paint_lenses_for_line(
                        canvas,
                        font,
                        theme,
                        &self.lenses,
                        line,
                        true,
                        origin_x - scroll.x,
                        y,
                        row_h,
                        self.hovered_lens,
                        &mut new_lens_hits,
                    );
                    continue;
                }

                if let Some(head) = self.head_at(line) {
                    let area = Rect::new(bounds.x, y, text_viewport.right() - bounds.x, row_h);
                    self.paint_line_head(canvas, theme, area, origin_x, head);
                    if self.doc.has_selection() && (sel_start.line..=sel_end.line).contains(&line) {
                        canvas.fill_rect(area, theme.selection);
                    }
                    continue;
                }

                let has_error_diag = error_line == Some(line + 1)
                    || self.services.diagnostics().iter().any(|d| {
                        d.severity == horizon_tooling::DiagnosticSeverity::Error
                            && d.range.start.line <= line
                            && line <= d.range.end.line
                    });
                let told = self.problem_text && error_line != Some(line + 1);
                if line == caret.line && !self.in_a_field && (!has_error_diag || told) {
                    canvas.fill_rect(
                        Rect::new(bounds.x, y, gutter_w + text_viewport.width, row_h),
                        theme.ink().with_alpha(0.035),
                    );
                }
                if has_error_diag && !told {
                    let tint = if theme.is_dark() { 0.17 } else { 0.13 };
                    let full_w = (text_viewport.right() - bounds.x).max(text_viewport.width);
                    canvas.fill_rect(
                        Rect::new(bounds.x, y, full_w, row_h),
                        theme.danger.with_alpha(tint),
                    );
                    if line == caret.line {
                        canvas.fill_rect(
                            Rect::new(origin_x, y, text_viewport.width, row_h),
                            theme.ink().with_alpha(0.02),
                        );
                    }
                    canvas.fill_rect(
                        Rect::new(bounds.x, y, 3.0, row_h),
                        theme.danger.with_alpha(0.95),
                    );
                }
                let highlight = self.line_highlight(line);
                if let Some(run) = highlight {
                    let from = if run.number.is_some() { bounds.x } else { origin_x };
                    let area = Rect::new(from, y, origin_x + text_viewport.width - from, row_h);
                    canvas.fill_rect(area, run.color);
                }

                if self.line_numbers {
                    self.paint_line_change(
                        canvas,
                        theme,
                        origin_x,
                        y,
                        row_h,
                        line,
                        !vrow.wrapped,
                        vrow.is_last_row_of_line,
                    );
                }
                let exec_marker = self
                    .execution_marker()
                    .filter(|&(l, _)| l == line)
                    .map(|(_, k)| k)
                    .or_else(|| {
                        (self.execution_line.map(|n| n as usize) == Some(line))
                            .then_some(ExecutionMarkerKind::Live)
                    });
                if let Some(kind) = exec_marker {
                    let tint = match kind {
                        ExecutionMarkerKind::Live => theme.accent.with_alpha(0.14),
                        ExecutionMarkerKind::Rewound => theme.info().with_alpha(0.14),
                        ExecutionMarkerKind::Fault => theme.danger.with_alpha(0.12),
                    };
                    canvas.fill_rect(Rect::new(origin_x, y, text_viewport.width, row_h), tint);
                }
                if self.highlight
                    && !vrow.wrapped
                    && self.syntax().truncated_lines.binary_search(&line).is_ok()
                {
                    let stripe = Rect::new(text_viewport.right() - 4., y, 4., row_h);
                    canvas.fill_rect(stripe, theme.warning());
                }
                if error_line == Some(line + 1) && exec_marker.is_none() {
                    canvas.fill_rect(
                        Rect::new(bounds.x + 5.0, y + 2.0, 2.5, (row_h - 4.0).max(2.0)),
                        theme.danger,
                    );
                }
                if self.line_numbers && !vrow.wrapped {
                    self.paint_gutter_marks(
                        canvas, theme, bounds, font, y, row_h, line, error_line, &lanes,
                    );
                    let gpx = self.gutter_px();
                    let gy = y + ((row_h - font.line_height(gpx)) * 0.5).max(1.0);
                    let right = bounds.x + lanes.number_right;
                    let ink = match highlight.and_then(|run| run.number) {
                        Some(ink) => ink,
                        None if line == caret.line => theme.ink(),
                        None => theme.quiet(),
                    };
                    let mut number = |slot: u64, value: usize, right: f32| {
                        let digits = Digits::of(value);
                        let text = digits.as_str();
                        let w = font.measure(text, gpx).x;
                        canvas.with_quad_key(
                            (line as u64) << 32 | (u32::MAX as u64 - slot),
                            |canvas| {
                                canvas.text(font, text, Vec2::new(right - w, gy), gpx, ink);
                            },
                        );
                    };
                    if let Some((olds, news)) = self.diff_columns() {
                        let digit = font.measure("0", gpx).x;
                        let digits = self.number_digits() as f32;
                        let old = olds.get(line).copied().unwrap_or(0) as usize;
                        let new = news.get(line).copied().unwrap_or(0) as usize;
                        if old > 0 {
                            number(1, old, right - digit * (digits + 1.));
                        }
                        if new > 0 {
                            number(0, new, right);
                        }
                    } else if let Some(own) = self.number_of(line) {
                        number(0, own, right);
                    }
                    // Whoever folds without letting the user fold shows it in a way of its own.
                    let is_collapsed = self.folding && self.is_collapsed_start(line);
                    let has_fold = is_collapsed || self.cache.borrow().fold_from(line).is_some();
                    if has_fold {
                        let alpha = if is_collapsed {
                            1.0
                        } else {
                            self.gutter.fold_alpha
                        };
                        if alpha > 0.01 {
                            let icon_name = if is_collapsed {
                                "chevron-right"
                            } else {
                                "chevron-down"
                            };
                            let ink = if is_collapsed {
                                theme.chosen_ink()
                            } else {
                                theme.quiet()
                            }
                            .with_alpha(alpha);
                            let fx = bounds.x + lanes.fold_left;
                            let side = 12.0;
                            let frect = Rect::new(
                                fx.round(),
                                (y + (row_h - side) * 0.5).round(),
                                side,
                                side,
                            );
                            if let Some(ch) = crate::display::codicon_char(icon_name) {
                                crate::display::draw_codicon(canvas, ch, frect, ink, ctx.scale);
                            } else {
                                let marker = if is_collapsed { ">" } else { "v" };
                                canvas.text(font, marker, Vec2::new(fx, y + text_y_off), 11.0, ink);
                            }
                        }
                    }
                }

                let line_text = self.doc.line_at(line);
                let row_text_x = origin_x - scroll.x;
                let row = self.shaped_row(
                    font,
                    line,
                    vrow.start_col,
                    vrow.end_col,
                    vrow.ime.clone(),
                    row_text_x,
                );
                let row_x_at = |col| row.x(col);
                let (vis_start, vis_end) = (vrow.start_col, vrow.end_col);
                if self.indent_guides && !vrow.wrapped {
                    paint_indent_guides(
                        canvas,
                        &self.doc,
                        line,
                        self.tab_size,
                        space_w,
                        row_text_x,
                        y,
                        row_h,
                        origin_x,
                        text_clip_right,
                        bracket_scope,
                        theme,
                    );
                }

                canvas.clipped(text_viewport, |c| {
                    self.paint_marks(c, line, (vis_start, vis_end), &row, (y, row_h), theme, &mut marks);
                    if self.doc.has_selection() {
                        self.paint_selection_range(
                            c,
                            line,
                            vrow.start_col,
                            vrow.end_col,
                            sel_start,
                            sel_end,
                            &row,
                            y,
                            row_h,
                            theme.selection,
                        );
                    }
                    for extra in self.doc.extra_carets() {
                        if !extra.is_empty() {
                            self.paint_selection_range(
                                c,
                                line,
                                vrow.start_col,
                                vrow.end_col,
                                extra.start(),
                                extra.end(),
                                &row,
                                y,
                                row_h,
                                theme.selection.with_alpha(0.75),
                            );
                        }
                    }

                    if !visible_find_matches.is_empty() {
                        for &(ms, me) in &visible_find_matches {
                            if ms.line > line || me.line < line {
                                continue;
                            }
                            let is_active = ms == sel_start && me == sel_end;
                            if is_active && ms.line == me.line {
                                // It is drawn again over the text, in full color.
                                continue;
                            }
                            self.paint_selection_range(
                                c,
                                line,
                                vrow.start_col,
                                vrow.end_col,
                                ms,
                                me,
                                &row,
                                y,
                                row_h,
                                theme.warning().with_alpha(if is_active { 0.40 } else { 0.22 }),
                            );
                        }
                    }

                    self.paint_range_highlights(
                        c,
                        line,
                        vrow.start_col,
                        vrow.end_col,
                        &row,
                        y,
                        row_h,
                    );

                    if let Some(pulse) = &self.match_pulse
                        && pulse.line == line
                        && crate::Appearance::motion_speed() > 0.
                    {
                        pulse.draw(c, &row, vis_start, vis_end, y, row_h, theme);
                    }

                    for hl in &snippet_highlights {
                        if line < hl.start.line || line > hl.end.line {
                            continue;
                        }
                        let sc = if line == hl.start.line {
                            hl.start.column.max(vrow.start_col).min(vrow.end_col)
                        } else {
                            vrow.start_col
                        };
                        let ec = if line == hl.end.line {
                            hl.end.column.max(vrow.start_col).min(vrow.end_col)
                        } else {
                            vrow.end_col
                        };
                        let empty = (hl.is_empty
                            && hl.start.column >= vrow.start_col
                            && (hl.start.column < vrow.end_col || vrow.is_last_row_of_line))
                            .then(|| (row.x(sc), 2.0));
                        for (sx, width) in row.boxes(sc, ec).chain(empty) {
                            let w = width.max(if hl.is_empty { 2.0 } else { 4.0 });
                            let rect = Rect::new(sx, y + 1.0, w, (row_h - 2.0).max(2.0));
                            c.fill_rect(
                                rect,
                                if hl.is_primary {
                                    theme.accent.with_alpha(0.22)
                                } else {
                                    theme.accent.with_alpha(0.12)
                                },
                            );
                            c.stroke_rect(
                                rect,
                                2.0,
                                1.0,
                                if hl.is_primary {
                                    theme.accent.with_alpha(0.75)
                                } else {
                                    theme.quiet().with_alpha(0.75)
                                },
                            );
                        }
                    }
                    if let Some(pair) = bracket_pair {
                        paint_bracket_match(
                            c,
                            line,
                            vrow.start_col,
                            vrow.end_col,
                            pair,
                            &row,
                            y,
                            row_h,
                            theme,
                        );
                    }

                    if self.whitespace != WhitespaceMode::None {
                        paint_whitespace(
                            c,
                            self.whitespace,
                            &self.doc,
                            line,
                            line_text,
                            vis_start,
                            vis_end,
                            &row,
                            y,
                            row_h,
                            theme,
                        );
                    }

                    {
                        let cache_ref = self.cache.borrow();
                        let base = match &glimpse {
                            Some(glimpse) if line >= read => glimpse.line(line),
                            _ => self.line_spans(line),
                        };
                        merged_line_spans(
                            base,
                            &cache_ref.semantic_index,
                            line,
                            line_text,
                            &mut merged_spans,
                        );
                    }

                    if self.highlight_todos {
                        paint_todo_highlights(
                            c,
                            line_text,
                            vis_start,
                            vis_end,
                            &merged_spans,
                            &row,
                            y,
                            row_h,
                            theme,
                        );
                    }

                    self.paint_link(c, line, (vis_start, vis_end), &row, y + row_h, theme);

                    if self.unicode_highlight {
                        self.paint_unusual(c, line_text, vis_start..vis_end, &merged_spans, &row, (y, row_h), theme);
                    }

                    // Logical source coordinates survive scrolling and selection.
                    // Gutter, fills, carets and other decorations do not consume
                    // occurrence numbers in this row's text.
                    let key = ((line as u64) << 32) | vrow.start_col as u64;
                    c.with_quad_key(key, |c| {
                        row.draw(
                            c,
                            font,
                            self.font_px,
                            y + text_y_off,
                            &merged_spans,
                            self.cache
                                .borrow()
                                .rich_semantic_spans
                                .get(&line)
                                .map_or(&[], Vec::as_slice),
                            theme,
                            &ink,
                            text_viewport,
                        );
                    });
                    let here = (sel_start, sel_end);
                    if sel_start.line == line && sel_end.line == line && visible_find_matches.contains(&here) {
                        let (from, to) = (sel_start.column.max(vrow.start_col), sel_end.column.min(vrow.end_col));
                        for (x, width) in row.boxes(from, to).filter(|_| from < to) {
                            let hit = Rect::new(x, y + 1.0, width, (row_h - 2.0).max(2.0));
                            c.rounded_rect(hit, 3.0, theme.accent);
                            c.clipped(hit, |c| {
                                let on_accent = crate::Theme { text: theme.on_accent_for(), ..*theme };
                                row.draw(c, font, self.font_px, y + text_y_off, &[], &[], &on_accent, &ink, text_viewport);
                            });
                        }
                    }
                    if self.services.completions().is_empty()
                        && let Some(edits) = self.prediction_edits()
                    {
                        if self.prediction_marked() {
                            let at = edits[0].start;
                            if at.line == line
                                && at.column >= vis_start
                                && (at.column < vis_end
                                    || at.column == vis_end && vrow.is_last_row_of_line)
                            {
                                c.text(
                                    font,
                                    "\u{2192}",
                                    Vec2::new(row.x(at.column), y + text_y_off),
                                    self.font_px,
                                    theme.accent,
                                );
                            }
                        } else {
                            for edit in self.inline_diffs(line, vis_start, vis_end) {
                                let layout = font.layout_shared(&edit.text, self.font_px, &opts);
                                let x = row.x(edit.end.column);
                                c.fill_rect(
                                    Rect::new(x, y, layout.size.x, row_h),
                                    theme.success.with_alpha(0.14),
                                );
                                let density = c.text_density();
                                c.draw_text(
                                    font,
                                    &layout,
                                    Vec2::new(x, y + text_y_off),
                                    self.font_px,
                                    density,
                                    theme.success,
                                );
                            }
                            for edit in edits.iter().filter(|e| {
                                e.start.line <= line && e.end.line >= line && e.start < e.end
                            }) {
                                let a = if edit.start.line == line {
                                    edit.start.column.max(vis_start)
                                } else {
                                    vis_start
                                };
                                let b = if edit.end.line == line {
                                    edit.end.column.min(vis_end)
                                } else {
                                    vis_end
                                };
                                for (x, w) in row.boxes(a, b) {
                                    c.fill_rect(
                                        Rect::new(x, y, w, row_h),
                                        theme.danger.with_alpha(0.14),
                                    );
                                    c.fill_rect(
                                        Rect::new(x, y + row_h * 0.52, w, 1.5),
                                        theme.danger,
                                    );
                                }
                                if edit.end.line > line && vrow.is_last_row_of_line {
                                    c.fill_rect(
                                        Rect::new(row.x(vis_end), y + row_h * 0.52, space_w, 1.5),
                                        theme.danger,
                                    );
                                }
                            }
                        }
                    }
                    paint_span_modifiers(
                        c,
                        &merged_spans,
                        vis_start,
                        vis_end,
                        &row,
                        y,
                        row_h,
                        |kind| ink.color(kind),
                    );

                    if vrow.is_last_row_of_line {
                        let mut end_x = self.paint_swatches(
                            c,
                            theme,
                            line,
                            row.trailing_edge(),
                            y,
                            row_h,
                            hit_delta,
                            text_viewport,
                        ) + 10.0;
                        if let Some(fold_end) = self.fold_end_at(line).filter(|_| self.folding) {
                            let hidden = fold_end.saturating_sub(line);
                            let label = format!("... ({hidden})");
                            let lw = font.measure(&label, 11.0).x + 8.0;
                            let pill = Rect::new(end_x, y + 2.0, lw, (row_h - 4.0).max(12.0));
                            c.rounded_rect(pill, 4.0, theme.panel());
                            c.stroke_rect(pill, 4.0, 1.0, theme.line());
                            c.text(
                                font,
                                &label,
                                Vec2::new(pill.x + 4.0, y + text_y_off),
                                11.0,
                                theme.quiet(),
                            );
                            end_x = pill.right() + 10.0;
                        }
                        end_x = self.paint_inline_hints(c, font, theme, line, end_x, y, row_h);
                        self.paint_line_values(
                            c,
                            theme,
                            line,
                            end_x,
                            text_viewport.right(),
                            y,
                            row_h,
                        );
                        if self.lenses.iter().any(|l| l.line == line && !l.above) {
                            paint_lenses_for_line(
                                c,
                                font,
                                theme,
                                &self.lenses,
                                line,
                                false,
                                end_x,
                                y,
                                row_h,
                                self.hovered_lens,
                                &mut new_lens_hits,
                            );
                        }
                        let note_x = new_lens_hits
                            .last()
                            .filter(|hit| hit.rect.y == y)
                            .map_or(end_x, |hit| hit.rect.right() + 10.0);
                        let right = text_viewport.right();
                        let quiet = line == caret.line && (!telling || self.prediction.is_some());
                        if quiet
                            || !self.paint_problem(c, font, theme, line, note_x, right, y, row_h)
                        {
                            self.paint_line_note(c, font, theme, line, note_x, y, row_h);
                        }
                    }

                    if let Some(range) = &vrow.ime {
                        let x = row.x_at(caret.column, self.affinity(caret));
                        self.paint_ime_preedit(
                            c, font, x, y, row_h, text_y_off, &opts, theme, range,
                        );
                    }

                    let range = (vrow.start_col, vrow.end_col, vrow.is_last_row_of_line);
                    self.paint_text_drag(c, line, range, &row, (y, row_h), theme);
                    if ctx.focused && self.caret_visible {
                        let draw_if_in_row = |cc: &mut Canvas, pos: TextPosition, primary: bool| {
                            if pos.line != line {
                                return;
                            }
                            let col = pos.column.min(line_text.len());
                            if col >= vrow.start_col
                                && (col < vrow.end_col
                                    || (col == vrow.end_col && vrow.is_last_row_of_line))
                            {
                                let cx = row.x_at(col, self.affinity(pos));
                                let (block_x, width) = if col < vrow.end_col {
                                    let (left, width) = row.cluster_box(col);
                                    (left, width.max(2.))
                                } else {
                                    (cx, self.mono_advance(font))
                                };
                                // The caret that is drawn glides to where it went, from the top left of the code
                                let (cx, block_x, y) = if primary {
                                    let origin =
                                        Vec2::new(origin_x - scroll.x, bounds.y - scroll.y);
                                    let at = origin
                                        + self
                                            .caret_look
                                            .glide_to(Vec2::new(cx, y) - origin, row_h);
                                    self.caret_look
                                        .note_drawn(Vec2::new(at.x, at.y + row_h * 0.5), row_h);
                                    (at.x, block_x + (at.x - cx), at.y)
                                } else {
                                    (cx, block_x, y)
                                };
                                let style = self.caret_look.style;
                                if self.modal_uses_block_caret() {
                                    cc.fill_rect(
                                        Rect::new(block_x, y + 1., width, row_h - 2.),
                                        theme.accent.with_alpha(0.45),
                                    );
                                } else if self.modal_mode() == ModalMode::Replace
                                    || style == CaretStyle::Underline
                                {
                                    cc.fill_rect(
                                        Rect::new(block_x, y + row_h - 3., width, 2.),
                                        theme.accent,
                                    );
                                } else if style == CaretStyle::Block {
                                    // The block, and the character under it written again on top in the colour behind
                                    // the code so it still reads
                                    cc.fill_rect(Rect::new(block_x, y, width, row_h), theme.accent);
                                    let glyph = line_text.get(col..).and_then(|rest| {
                                        rest.graphemes(true)
                                            .next()
                                            .filter(|g| !matches!(*g, " " | "\t"))
                                    });
                                    if let Some(glyph) = glyph {
                                        let behind = self
                                            .background
                                            .unwrap_or(theme.window())
                                            .with_alpha(1.0);
                                        cc.text(
                                            font,
                                            glyph,
                                            Vec2::new(block_x, y + text_y_off),
                                            self.font_px,
                                            behind,
                                        );
                                    }
                                } else {
                                    cc.fill_rect(
                                        Rect::new(cx, y + 1., 2., (row_h - 2.).max(2.)),
                                        theme.accent,
                                    );
                                }
                            }
                        };
                        if self.composition_text.is_empty() {
                            draw_if_in_row(c, caret, true);
                        }
                        for sel in self.doc.extra_carets() {
                            draw_if_in_row(c, sel.caret, false);
                        }
                    }
                });

                let mut row_paint = Paint {
                    canvas,
                    font,
                    theme,
                    bounds,
                    viewport: ctx.viewport,
                    scale: ctx.scale,
                    focused: ctx.focused,
                    hovered: ctx.hovered,
                    pressed: ctx.pressed,
                    enabled: ctx.enabled,
                };
                let layout = crate::editor_services::EditorLayout {
                    bounds,
                    text_origin_x: origin_x,
                    line_height: row_h,
                    char_advance: self.mono_advance(font),
                    scroll: scroll,
                    font_px: self.font_px,
                };
                self.services().paint_row_mapped(
                    &mut row_paint,
                    &self.doc,
                    layout,
                    line,
                    di,
                    vrow.start_col,
                    vrow.end_col,
                    vrow.is_last_row_of_line,
                    line_text,
                    &row_x_at,
                    &|col| row.inlay_x(col),
                    &|s, e| row.boxes(s, e),
                );
                let tail = new_lens_hits
                    .last()
                    .filter(|hit| hit.rect.y == y)
                    .map_or_else(
                        || {
                            row.trailing_edge()
                                + self.swatch_width(line, row_h)
                                + self.inline_hint_width(font, line)
                        },
                        |hit| hit.rect.right(),
                    );
                self.paint_annotations(
                    &mut row_paint,
                    text_viewport,
                    vrow,
                    &row,
                    y,
                    row_h,
                    tail,
                    hit_delta,
                );
            }
        });

        let top_rows = (scroll.y / row_h).floor() as usize - first_row;
        if let Some(rows) = vrows.get(top_rows..) {
            let headers = self.sticky_above(rows.iter().map(|row| row.line));
            ctx.canvas.clipped(bounds, |c| {
                let band = Rect::new(bounds.x, bounds.y, text_clip_right - bounds.x, headers.len() as f32 * row_h);
                if !headers.is_empty() {
                    c.fill_rect(band, paper.with_alpha(1.0));
                    parts::rule(c, theme, band.x, band.bottom(), band.width);
                }
                for (i, line) in headers.into_iter().enumerate() {
                    let y = bounds.y + i as f32 * row_h;
                    if let Some(head) = self.head_at(line) {
                        self.paint_line_head(c, theme, Rect::new(band.x, y, band.width, row_h), origin_x, head);
                        continue;
                    }
                    if self.line_numbers {
                        // Below the numbers of the other lines.
                        let digits = Digits::of(line + 1);
                        let gpx = self.gutter_px();
                        let gy = y + ((row_h - font.line_height(gpx)) * 0.5).max(1.0);
                        let right = bounds.x + lanes.number_right;
                        let left = right - font.measure(digits.as_str(), gpx).x;
                        c.text(font, digits.as_str(), Vec2::new(left, gy), gpx, theme.quiet());
                    }
                    // In the colours it has in its place. More than this is on no screen.
                    let text = self.doc.line_at(line);
                    let end = text.floor_char_boundary(1000);
                    let row = self.shaped_row(font, line, 0, end, None, origin_x - scroll.x);
                    let cache = self.cache.borrow();
                    let base = self.line_spans(line);
                    merged_line_spans(base, &cache.semantic_index, line, text, &mut merged_spans);
                    let rich = cache.rich_semantic_spans.get(&line);
                    let key = (1 << 63) | ((line as u64) << 32);
                    c.clipped(text_viewport, |c| {
                        c.with_quad_key(key, |c| {
                            row.draw(
                                c,
                                font,
                                self.font_px,
                                y + text_y_off,
                                &merged_spans,
                                rich.map_or(&[], Vec::as_slice),
                                theme,
                                &ink,
                                text_viewport,
                            );
                        });
                    });
                }
            });
        }
        for hit in &mut new_lens_hits {
            hit.rect = hit.rect.translate(hit_delta);
        }
        self.cache.borrow_mut().lens_hits = new_lens_hits;

        if let Some(mrect) = map_rect {
            let row_count = self.total_visual_rows(bounds, font);
            let content_h = row_count as f32 * row_h;
            let layout_hash = {
                use std::hash::{Hash, Hasher};
                let mut h = std::collections::hash_map::DefaultHasher::new();
                self.word_wrap.hash(&mut h);
                row_h.to_bits().hash(&mut h);
                self.folded.len().hash(&mut h);
                for &f in &self.folded {
                    f.hash(&mut h);
                }
                self.doc.hidden_lines().hash(&mut h);
                self.lenses.len().hash(&mut h);
                self.prediction.is_some().hash(&mut h);
                self.block_spaces().len().hash(&mut h);
                self.highlight.hash(&mut h);
                self.plain_text.hash(&mut h);
                h.finish()
            };
            let key = MinimapCacheKey {
                lines_read: self.syntax().lines_read(),
                doc_version: self.doc.version(),
                semantic_version: self.cache.borrow().semantic_version,
                layout_hash,
                width_bits: mrect.width.to_bits(),
                height_bits: mrect.height.to_bits(),
                row_count,
                surface_bits: theme.panel().to_array().map(f32::to_bits),
                muted_bits: theme.quiet().to_array().map(f32::to_bits),
                is_dark: theme.is_dark(),
            };
            let hit = self.cache.borrow().minimap_key == Some(key);
            let mut lines = std::mem::take(&mut self.cache.borrow_mut().minimap_rows);
            let mut bars = std::mem::take(&mut self.cache.borrow_mut().minimap_bars);
            if !hit {
                self.minimap_source_rows(row_h, &mut lines);
                rebuild_minimap_bars(
                    mrect,
                    &self.doc,
                    &lines,
                    row_count,
                    |l| self.line_spans(l),
                    &self.cache.borrow().semantic_index,
                    &mut merged_spans,
                    theme,
                    &mut bars,
                );
                self.cache.borrow_mut().minimap_key = Some(key);
            }
            paint_minimap(
                ctx.canvas,
                mrect,
                &self.doc,
                &lines,
                &bars,
                row_count,
                scroll.y,
                content_h,
                bounds.height,
                &self.find.matches,
                self.services.diagnostics(),
                self.change_marks().0,
                self.change_marks().1,
                theme,
            );
            let mut cache = self.cache.borrow_mut();
            cache.minimap_rows = lines;
            cache.minimap_bars = bars;
        }

        self.paint_scroll_bars(ctx.canvas, (bounds, font), max, theme);

        self.paint_room(ctx);

        if self.services.completion_start(&self.doc).is_none() {
            let layout = self.layout(bounds, font);
            let caret_display = self.popup_anchor(bounds, font);
            self.services
                .keep_popups_off(self.room_bounds(bounds, font));
            self.services
                .paint_overlay_at(ctx, &self.doc, layout, caret_display);
        }

        ctx.bounds = whole;
        self.find.paint(ctx, &self.doc, self.read_only, font);
    }

    fn overlay_bounds(&self, bounds: Rect, viewport: Rect) -> Option<Rect> {
        let bounds = self.text_bounds(bounds);
        if self.services.completions().is_empty() {
            return None;
        }
        let font = self.code_font.borrow().as_ref()?.1.clone();
        let list = self.completion_bounds(bounds, viewport, &font)?;
        let shown = [
            self.services.suggest_bounds(),
            self.services.signature_room(bounds, list),
        ];
        Some(shown.into_iter().flatten().fold(list, Rect::union))
    }

    fn paint_overlay(&self, ctx: &mut Paint<'_>) {
        let whole = ctx.bounds;
        ctx.bounds = self.text_bounds(whole);
        if let Some(anchor) = self.completion_anchor(ctx.bounds, ctx.font) {
            let layout = self.layout(ctx.bounds, ctx.font);
            self.services
                .paint_overlay_at(ctx, &self.doc, layout, Some(anchor));
        }
        ctx.bounds = whole;
    }

    fn tick(&mut self, ctx: &mut EventCtx, dt: f32) {
        let whole = ctx.bounds;
        ctx.bounds = self.text_bounds(whole);
        self.tick_text(ctx, dt);
        ctx.bounds = whole;
    }

    fn event(&mut self, ctx: &mut EventCtx, event: &Event) {
        let whole = ctx.bounds;
        ctx.bounds = self.text_bounds(whole);
        self.text_event(ctx, event, whole);
        ctx.bounds = whole;
    }

    fn focusable(&self) -> bool {
        true
    }
}

/// What the widget does with the place that the find bar leaves for the text, `ctx.bounds`.
impl CodeEditor {
    fn tick_text(&mut self, ctx: &mut EventCtx, dt: f32) {
        if self.tick_fold_alpha(dt) {
            ctx.redraw();
        }
        self.note_carets();
        self.tick_reveal(ctx);
        if ctx.bounds.height > 0. && self.scroll_ease_y.is_active() {
            let font = self.editor_font(&ctx.font);
            let max = self.max_scroll(ctx.bounds, &font);
            let changed = self.scroll_ease_y.tick(dt, max.y);
            let mut cur = self.scroll.get();
            let next_y = self.scroll_ease_y.painted_offset();
            if (cur.y - next_y).abs() > 0.01 {
                cur.y = next_y;
                self.scroll.set(cur);
                self.update_ime_area(ctx, ctx.bounds, &font);
            }
            if changed {
                ctx.redraw();
            }
            if self.scroll_ease_y.is_active() {
                ctx.request_smooth();
            }
        }
        self.tick_drag(ctx, dt);
        self.tick_match_pulse(ctx, dt);
        if !self.scroll_dirty {
            self.previous_scroll.set(self.scroll.get());
        }
        if std::mem::take(&mut self.scroll_dirty) {
            if ctx.bounds.height > 0. {
                let font = self.editor_font(&ctx.font);
                self.scroll.set(
                    self.scroll
                        .get()
                        .clamp(Vec2::ZERO, self.max_scroll(ctx.bounds, &font)),
                );
                self.update_ime_area(ctx, ctx.bounds, &font);
            }
            ctx.redraw();
        }
        self.tick_room(ctx, dt);
        self.tick_scrub(ctx, dt);
        self.update_blocks(ctx);
        if self.annotations.take_redraw() | self.gutter.take_redraw() {
            ctx.redraw();
        }
        // Incrementally finish TextMate lexing on large files so the full minimap stays colored.
        self.syntax();
        // Frames that scroll or follow an edit are left alone, what they show is read when they are drawn.
        let place = (self.scroll.get(), self.doc.version());
        self.rested = if self.rested_at.replace(place).is_none_or(|at| at == place) {
            self.rested + dt
        } else {
            0.0
        };
        if let Some(syntax) = self.syntax.get_mut()
            && syntax.lines_read() < self.doc.line_count()
        {
            let more = if self.rested >= READ_ON_REST {
                let more = syntax.read_on(&self.doc);
                syntax.sync_truncated();
                ctx.redraw();
                more
            } else {
                true
            };
            if more {
                ctx.request_smooth();
            }
        }
        // Drawing reads the folds and widths of a long text piece by piece. As long as it gets on it goes on.
        let (count, cache) = (self.doc.line_count(), self.cache.get_mut());
        let read = (cache.folds_read, cache.widths_read);
        let part = |read: usize| read > 0 && read < count;
        if std::mem::replace(&mut cache.lines_read_before, read) != read
            && (part(read.0) || part(read.1))
        {
            ctx.redraw();
        }
        self.refresh_prediction();
        self.narrow_completions();
        self.services.cancel_stale(&self.doc);
        if !self.services.completions().is_empty() && !self.completion_current() {
            ctx.redraw();
        }
        if !ctx.focused || !ctx.enabled || self.read_only {
            self.composition_text.clear();
            self.composition_cursor = None;
            if self.request_carets.take().is_some() || !self.services.completions().is_empty() {
                self.services.close_completions();
            }
        }
        // The caret blinks only while the editor has the keyboard and the UI's motion is on, otherwise it stays lit and
        // still, so an editor left in the background isn't painted again twice a second for a caret nobody's typing at
        let in_room = self.room_has_focus();
        let blinking = ctx.focused && !in_room && crate::Appearance::motion_speed() > 0.;
        self.caret_look.set_tick(dt);
        if blinking {
            self.blink += dt;
            if self.blink >= 0.53 {
                self.blink = 0.0;
                self.caret_visible = !self.caret_visible;
                ctx.redraw();
            }
        } else {
            self.blink = 0.0;
            // The caret is in the room while the keyboard is.
            if self.caret_visible == in_room {
                self.caret_visible = !in_room;
                ctx.redraw();
            }
        }
        if self.caret_look.gliding() {
            ctx.redraw_after(0.016);
        }
        if self.find.needs_more_scan() {
            let more = self.find.step_match_scan(&self.doc);
            ctx.redraw();
            if more {
                ctx.redraw_after(0.016);
            }
        }
        if blinking {
            ctx.redraw_after(0.53 - self.blink.min(0.53));
        }
        self.ensure_highlight();
        self.tick_behind(ctx);
        self.tick_folds(ctx);
    }

    /// `whole` is the place of the editor with the find bar.
    fn text_event(&mut self, ctx: &mut EventCtx, event: &Event, whole: Rect) {
        // A caret key held long enough is stepped on quicker than the system repeats it, each step is the key again
        if !self.caret_look.replaying && ctx.focused {
            let more = self.fast_caret_repeats(event);
            if more > 0 {
                self.caret_look.replaying = true;
                for _ in 0..more {
                    self.text_event(ctx, event, whole);
                }
                self.caret_look.replaying = false;
            }
        }
        self.note_carets();
        // The caret stays lit while it is moved or typed with
        if matches!(
            event.event,
            InputEvent::Key { down: true, .. }
                | InputEvent::Text(_)
                | InputEvent::Paste(_)
                | InputEvent::Composition { .. }
                | InputEvent::Focus(true)
        ) {
            self.blink = 0.0;
            self.caret_visible = true;
        }
        if self.scrub_event(ctx, event) {
            return;
        }
        if self.room_event(ctx, event) {
            return;
        }
        self.prepare_inlays();
        self.narrow_completions();
        let bounds = ctx.bounds;
        let font = ctx.font.clone();
        match &event.event {
            InputEvent::MouseMotion(point) => {
                self.hover_annotation(*point);
                if self.hover_gutter(bounds, &font, *point) {
                    ctx.redraw();
                }
            }
            InputEvent::Pointer(p) => {
                self.hover_annotation(p.position);
                if self.hover_gutter(bounds, &font, p.position) {
                    ctx.redraw();
                }
            }
            _ => {}
        }

        if matches!(event.event, InputEvent::Key { down: true, .. }) {
            self.last_hit = None;
        }
        if self.prediction_peeking != event.modifiers.alt {
            self.set_prediction_peeking(event.modifiers.alt);
            if self.prediction_subtle {
                ctx.redraw();
            }
        }
        let held = match &event.event {
            InputEvent::Modifiers(held) => Some(*held),
            InputEvent::Focus(false) => Some(horizon_input::Modifiers::default()),
            _ => None,
        };
        if held.is_some_and(|held| self.follow_link(event.mouse, held)) {
            ctx.redraw();
        }
        if let InputEvent::Focus(false) = &event.event {
            self.clear_prediction();
            self.services.close_completions();
            self.services.set_inline_completion(None);
            self.composition_text.clear();
            self.composition_cursor = None;
            self.end_drag();
            self.caret_visible = false;
            ctx.redraw();
            return;
        }
        if matches!(&event.event, InputEvent::Pointer(p) if p.phase == Phase::Cancel) {
            self.end_drag();
            ctx.release();
            ctx.redraw();
        }

        if !ctx.enabled {
            return;
        }
        if !self.services.completions().is_empty() && !self.completion_current() {
            ctx.redraw();
        }
        // Text that is being selected goes on under the bar.
        match &event.event {
            InputEvent::Pointer(p) if !self.dragging && !self.minimap_dragging => {
                let (consumed, action) = self.find.handle_pointer(
                    whole,
                    self.read_only,
                    p.phase,
                    p.position,
                    &self.doc,
                    &font,
                );
                if consumed {
                    self.find.scroll_boxes(whole, self.read_only, &self.doc, &font);
                    match p.phase {
                        Phase::Down => ctx.capture(),
                        Phase::Move => {}
                        _ => ctx.release(),
                    }
                    self.apply_find_action(action, bounds, &font);
                    self.update_ime_area(ctx, bounds, &font);
                    ctx.focus();
                    ctx.consume();
                    ctx.redraw();
                    return;
                }
            }
            InputEvent::MouseMotion(pos) if self.find.open && !self.dragging && !self.minimap_dragging => {
                let before = self.find.hover;
                let (consumed, _) = self.find.handle_pointer(
                    whole,
                    self.read_only,
                    Phase::Move,
                    *pos,
                    &self.doc,
                    &font,
                );
                if before != self.find.hover {
                    ctx.redraw();
                }
                if consumed {
                    return;
                }
            }
            _ => {}
        }

        if matches!(
            &event.event,
            InputEvent::Key { .. } | InputEvent::Text(_) | InputEvent::Paste(_)
        ) && self.find.open
            && ctx.focused
        {
            let selected = self.find.field().selected_text();
            let cut = matches!(event.event, InputEvent::Key { key: Key::X, .. });
            let (consumed, action) = if self.find.focused
                && event.modifiers.primary()
                && matches!(
                    event.event,
                    InputEvent::Key {
                        key: Key::C | Key::X,
                        down: true,
                        ..
                    }
                ) {
                if selected.is_empty() {
                    (true, FindAction::None)
                } else {
                    ctx.copy_text(selected.to_owned());
                    let action = if cut {
                        self.find.edit(|field| field.insert(""))
                    } else {
                        FindAction::None
                    };
                    (true, action)
                }
            } else {
                self.find
                    .handle_input(&event.event, event.modifiers, &self.doc, self.read_only)
            };
            if consumed {
                self.find.scroll_boxes(whole, self.read_only, &self.doc, &font);
                self.apply_find_action(action, bounds, &font);
                self.update_ime_area(ctx, bounds, &font);
                ctx.consume();
                ctx.redraw();
                return;
            }
        }

        if self.read_only {
            match &event.event {
                InputEvent::Composition { .. } | InputEvent::Text(_) | InputEvent::Paste(_) => {
                    return;
                }
                InputEvent::Key {
                    key, down: true, ..
                } => {
                    let navigate = matches!(
                        key,
                        Key::Left
                            | Key::Right
                            | Key::Up
                            | Key::Down
                            | Key::Home
                            | Key::End
                            | Key::PageUp
                            | Key::PageDown
                            | Key::Escape
                    );
                    let shortcut =
                        event.modifiers.primary() && matches!(key, Key::A | Key::C | Key::F);
                    if (!navigate && !shortcut)
                        || (event.modifiers.alt && matches!(key, Key::Up | Key::Down))
                    {
                        return;
                    }
                }
                _ => {}
            }
        }

        if self.is_pulling_text()
            && let InputEvent::Key { key: Key::Escape, down: true, .. } = &event.event
        {
            // The text stays where it was.
            self.text_drag = None;
            self.dragging = false;
            ctx.release();
            ctx.consume();
            ctx.redraw();
            return;
        }

        self.refresh_prediction();
        self.services.cancel_stale(&self.doc);
        if !self.composition_text.is_empty()
            && let InputEvent::Key {
                key, down: true, ..
            } = &event.event
        {
            if *key == Key::Escape {
                self.composition_text.clear();
                self.composition_cursor = None;
                ctx.redraw();
            }
            ctx.consume();
            return;
        }
        if ctx.focused
            && let InputEvent::Key {
                key, down: true, ..
            } = &event.event
            && self.services.completions().is_empty()
        {
            let ctrl = event.modifiers.primary();
            let handled = if self.prediction.is_some() && *key == Key::Escape {
                self.clear_prediction();
                true
            } else if self.prediction_takes_tab
                && self.prediction.is_some()
                && *key == Key::Tab
                && !event.modifiers.shift
            {
                let target = self.prediction_edits().unwrap()[0].start;
                let y = self.visual_row_of_pos(bounds, &font, target) as f32
                    * self.effective_line_height(&font)
                    - self.scroll.get().y;
                if y < 0. || y >= bounds.height {
                    self.doc.move_to(target, false);
                    true
                } else {
                    self.accept_prediction()
                }
            } else if *key == Key::Right
                && CaretReach::of(*key, event.modifiers) == CaretReach::Word
            {
                self.accept_prediction_word()
            } else if ctrl && *key == Key::Down {
                self.accept_prediction_line()
            } else {
                self.modal_key(*key, ctrl)
            };
            if handled {
                self.reconcile_folds();
                self.ensure_highlight();
                self.ensure_caret_visible(bounds, &font);
                self.update_ime_area(ctx, bounds, &font);
                ctx.redraw();
                ctx.consume();
                return;
            }
        }
        let popup_geometry = if self.services.visible_popup()
            && matches!(&event.event, InputEvent::Pointer(p) if p.phase == Phase::Down)
        {
            self.completion_anchor(bounds, &font)
                .or_else(|| self.caret_screen_pos(bounds, &font))
                .map(|pos| (self.layout(bounds, &font), pos))
        } else {
            None
        };
        if !self.read_only
            && (ctx.focused || matches!(event.event, InputEvent::Pointer(_)))
            && !(self.prediction.is_some()
                && self.services.completions().is_empty()
                && matches!(event.event, InputEvent::Key { key: Key::Tab, .. }))
            && self
                .services
                .handle_event_at(ctx, &mut self.doc, event, popup_geometry)
        {
            if self.services.completions().is_empty() {
                self.request_carets = None;
            }
            self.refresh_prediction();
            self.sync_snippet_after_edit();
            self.reconcile_folds();
            self.ensure_caret_visible(bounds, &font);
            self.ensure_highlight();
            self.update_ime_area(ctx, bounds, &font);
            return;
        }

        let font = &font;
        match &event.event {
            InputEvent::Composition { text, cursor } => {
                if !ctx.focused {
                    return;
                }
                if text.is_empty() {
                    self.composition_text.clear();
                    self.composition_cursor = None;
                } else {
                    self.clear_prediction();
                    self.services.close_completions();
                    self.services.set_inline_completion(None);
                    self.composition_text = text.clone();
                    let len = self.composition_text.len();
                    self.composition_cursor = cursor.clone().map(|r| {
                        let snap = |at: usize| {
                            if at >= len {
                                len
                            } else {
                                self.composition_text
                                    .grapheme_indices(true)
                                    .take_while(|(i, _)| *i <= at)
                                    .last()
                                    .map_or(0, |(i, _)| i)
                            }
                        };
                        let s = snap(r.start);
                        let e = snap(r.end);
                        s.min(e)..s.max(e)
                    });
                }
                self.ensure_caret_visible(bounds, font);
                self.update_ime_area(ctx, bounds, font);
                ctx.consume();
                ctx.redraw();
            }
            InputEvent::Pointer(p) => {
                let inside = bounds.contains(p.position);
                match p.phase {
                    Phase::Down => {
                        if !inside {
                            return;
                        }
                        if p.button == MouseButton::Left && self.press_swatch(p.position) {
                            ctx.consume();
                            ctx.redraw();
                            return;
                        }
                        if p.button == MouseButton::Left && self.press_annotation(p.position) {
                            ctx.consume();
                            ctx.redraw();
                            return;
                        }
                        // The runtime starts autoscroll on a middle press no widget takes.
                        if p.button == MouseButton::Middle {
                            return;
                        }
                        self.composition_text.clear();
                        self.composition_cursor = None;
                        ctx.focus();
                        ctx.capture();

                        if p.button == MouseButton::Left {
                            if self.press_scroll_bar(bounds, font, p.position) {
                                ctx.consume();
                                ctx.redraw();
                                return;
                            }
                            if let Some(mrect) = minimap_rect(bounds, self.minimap) {
                                if mrect.contains(p.position) {
                                    self.minimap_dragging = true;
                                    self.scroll_from_minimap(mrect, bounds, font, p.position.y);
                                    ctx.consume();
                                    ctx.redraw();
                                    return;
                                }
                            }
                            if let Some(hit) = self
                                .cache
                                .borrow()
                                .lens_hits
                                .iter()
                                .find(|h| h.rect.contains(p.position))
                                .cloned()
                            {
                                if let Some(lens) = self.lenses.get(hit.index).cloned() {
                                    ctx.emit(crate::Action::Custom(lens.command.clone()));
                                    self.last_clicked_lens = Some(lens);
                                    ctx.consume();
                                    ctx.redraw();
                                    return;
                                }
                            }
                        }

                        let is_plain = p.button == MouseButton::Left && event.modifiers == horizon_input::Modifiers::default();
                        if is_plain && self.press_head(bounds, font, p.position) {
                            ctx.consume();
                            ctx.redraw();
                            return;
                        }
                        let h = self.effective_line_height(font);
                        if let Some(&line) = self
                            .headers_on_top(bounds, font)
                            .get(((p.position.y - bounds.y) / h) as usize)
                        {
                            let text = self.doc.line_at(line);
                            self.doc.move_to(
                                TextPosition::new(line, text.len() - text.trim_start().len()),
                                false,
                            );
                            self.ensure_caret_visible(bounds, font);
                            ctx.redraw();
                            ctx.consume();
                            return;
                        }
                        let pos = self.pointer_position(bounds, font, p.position);
                        if p.position.x < self.text_origin_x(bounds, font) {
                            if p.button == MouseButton::Left
                                && (self.press_change(bounds, font, p.position)
                                    || self.press_gutter(bounds, font, p.position))
                            {
                                ctx.consume();
                                ctx.redraw();
                                return;
                            }
                            self.toggle_fold_at(pos.line);
                            ctx.consume();
                            ctx.redraw();
                            return;
                        }

                        let mods = event.modifiers;
                        if mods.alt
                            && !mods.shift
                            && !mods.control
                            && p.button == MouseButton::Left
                            && self.begin_scrub(pos, p.position)
                        {
                            self.update_ime_area(ctx, bounds, font);
                            ctx.consume();
                            ctx.redraw();
                            return;
                        }
                        // On a name Ctrl and Alt go to its definition beside this text, elsewhere they add a caret as Alt does.
                        let leads = p.button == MouseButton::Left && self.press_link(p.position, mods);
                        if mods.alt && !mods.shift && !leads {
                            self.doc.add_caret(pos);
                            self.drag_anchor = Some(pos);
                            self.caret_visible = true;
                            self.blink = 0.0;
                            self.ensure_caret_visible(bounds, font);
                            self.update_ime_area(ctx, bounds, font);
                            ctx.consume();
                            ctx.redraw();
                            return;
                        }

                        let dt_click = event.time - self.last_click_time;
                        let moved = (p.position - self.last_click_pos).length();
                        // A click that leads somewhere does so also right after another one, it chooses no word.
                        if (0.0..0.4).contains(&dt_click) && moved < 6.0 && !leads {
                            self.click_count = (self.click_count % 3) + 1;
                        } else {
                            self.click_count = 1;
                        }
                        self.last_click_time = event.time;
                        self.last_click_pos = p.position;
                        self.drag_word = None;

                        match self.click_count {
                            2 => {
                                self.doc.select_word_at(pos);
                                let span = (self.doc.selection_start(), self.doc.selection_end());
                                self.drag_word = Some(span);
                                self.drag_anchor = Some(span.0);
                            }
                            3 => {
                                let line = pos.line.min(self.doc.line_count().saturating_sub(1));
                                let end = self.doc.line_at(line).len();
                                self.doc.select(
                                    TextPosition::new(line, 0),
                                    TextPosition::new(line, end),
                                );
                                self.drag_anchor = Some(TextPosition::new(line, 0));
                            }
                            _ => {
                                let corner = self.corner_at(bounds, font, p.position, pos);
                                self.drag_corner = Some(corner);
                                if mods.shift && self.selects_box(mods) {
                                    let anchor = self.doc.anchor();
                                    let (from, _) = self.doc.selected_box(self.tab_size);
                                    self.doc.select_box(from, corner, self.tab_size);
                                    self.drag_anchor = Some(anchor);
                                    self.drag_corner = Some(from);
                                } else if !mods.shift
                                    && !mods.control
                                    && p.button == MouseButton::Left
                                    && self.hold_text(pos, p.position)
                                {
                                    self.drag_anchor = None;
                                } else {
                                    if mods.shift {
                                        self.drag_corner = None;
                                    }
                                    self.doc.move_to(pos, mods.shift);
                                    self.drag_anchor =
                                        Some(if mods.shift { self.doc.anchor() } else { pos });
                                }
                            }
                        }
                        self.dragging = true;
                        self.drag_at = None;
                        self.caret_visible = true;
                        self.blink = 0.0;
                        self.check_snippet_caret_bounds();
                        // Held text leaves the caret where it was, which may be far out of view.
                        if self.text_drag.is_none() {
                            self.show_whole_caret_row(bounds, font);
                            self.ensure_caret_column_visible(bounds, font);
                        }
                        self.update_ime_area(ctx, bounds, font);
                        ctx.consume();
                        ctx.redraw();
                    }
                    Phase::Move => {
                        if self.drag_scroll_bar(bounds, font, p.position) {
                            ctx.consume();
                            ctx.redraw();
                        } else if self.minimap_dragging {
                            if let Some(mrect) = minimap_rect(bounds, self.minimap) {
                                self.scroll_from_minimap(mrect, bounds, font, p.position.y);
                                ctx.consume();
                                ctx.redraw();
                            }
                        } else if self.dragging {
                            self.handle_pointer_drag(bounds, font, p.position, event.modifiers);
                            self.update_ime_area(ctx, bounds, font);
                            ctx.consume();
                            ctx.redraw();
                            ctx.request_smooth();
                        } else {
                            let new_hover = self
                                .cache
                                .borrow()
                                .lens_hits
                                .iter()
                                .find(|h| h.rect.contains(p.position))
                                .map(|h| h.index);
                            if self.follow_link(p.position, event.modifiers) {
                                ctx.redraw();
                            }
                            if new_hover != self.hovered_lens {
                                self.hovered_lens = new_hover;
                                ctx.redraw();
                            }
                        }
                    }
                    Phase::Up => {
                        if self.dragging || self.minimap_dragging || self.held_bar.is_some() {
                            let mods = event.modifiers;
                            if self.drop_text(if cfg!(target_os = "macos") { mods.alt } else { mods.control }) {
                                self.show_whole_caret_row(bounds, font);
                                self.ensure_caret_column_visible(bounds, font);
                            }
                            self.dragging = false;
                            self.minimap_dragging = false;
                            self.held_bar = None;
                            if let Some(action) = self.release_link(p.position) {
                                ctx.emit(crate::Action::Custom(action));
                            }
                            ctx.release();
                            ctx.consume();
                            ctx.redraw();
                        }
                    }
                    _ => {}
                }
            }
            InputEvent::MouseMotion(pos_px) => {
                if self.drag_scroll_bar(bounds, font, *pos_px) {
                    ctx.consume();
                    ctx.redraw();
                } else if self.minimap_dragging {
                    if let Some(mrect) = minimap_rect(bounds, self.minimap) {
                        self.scroll_from_minimap(mrect, bounds, font, pos_px.y);
                        ctx.consume();
                        ctx.redraw();
                    }
                } else if self.dragging {
                    self.handle_pointer_drag(bounds, font, *pos_px, event.modifiers);
                    self.update_ime_area(ctx, bounds, font);
                    ctx.consume();
                    ctx.redraw();
                    ctx.request_smooth();
                } else {
                    let new_hover = self
                        .cache
                        .borrow()
                        .lens_hits
                        .iter()
                        .find(|h| h.rect.contains(*pos_px))
                        .map(|h| h.index);
                    if self.follow_link(*pos_px, event.modifiers) {
                        ctx.redraw();
                    }
                    if new_hover != self.hovered_lens {
                        self.hovered_lens = new_hover;
                        ctx.redraw();
                    }
                }
            }
            InputEvent::Magnify(amount) => {
                if bounds.contains(event.mouse) {
                    self.zoom_text(ctx, bounds, font, self.font_px * amount);
                }
            }
            InputEvent::Scroll(s) => {
                if !bounds.contains(event.mouse) {
                    return;
                }
                let zooms = event.modifiers.control || event.modifiers.primary();
                if zooms && !event.modifiers.alt && s.delta.y != 0.0 {
                    if s.glides() {
                        ctx.consume();
                    } else {
                        self.zoom_by_wheel(ctx, bounds, font, s);
                    }
                    return;
                }
                let max = self.max_scroll(bounds, font);
                // Nothing to scroll: what holds the editor (a scrolling page) gets it.
                if max == Vec2::ZERO {
                    return;
                }
                let px = if s.unit == ScrollUnit::Lines {
                    s.delta * (3.0 * self.effective_line_height(font))
                } else {
                    s.pixels(bounds.size())
                };
                let before = self.scroll.get();
                match s.unit {
                    ScrollUnit::Pixels => {
                        // Fingers never go quite straight. The text follows the way they mostly go, or it
                        // sways sideways while it is scrolled.
                        let px = if px.y.abs() >= px.x.abs() { Vec2::new(0.0, px.y) } else { Vec2::new(px.x, 0.0) };
                        let next_y = (before.y - px.y).clamp(0.0, max.y);
                        self.scroll_ease_y.set_offset(next_y, max.y);
                        let next_x = if self.word_wrap {
                            0.0
                        } else {
                            (before.x - px.x).clamp(0.0, max.x)
                        };
                        self.scroll.set(Vec2::new(next_x, next_y));
                    }
                    _ => {
                        // Freewheel-aware critically-damped spring (`omega = 30.0`).
                        let step_y = -px.y;
                        if (self.scroll_ease_y.offset() - before.y).abs() > 1.0 {
                            self.scroll_ease_y.set_offset(before.y, max.y);
                        }
                        self.scroll_ease_y.wheel(step_y, max.y);
                        ctx.request_smooth();
                        if !self.word_wrap && px.x.abs() > 0.01 {
                            let next_x = (before.x - px.x).clamp(0.0, max.x);
                            self.scroll.set(Vec2::new(next_x, before.y));
                        }
                    }
                }
                // A swipe or its fling that has met the end of the text goes on in the
                // page around it instead of stopping dead.
                let pan = !matches!(s.phase, ScrollPhase::None);
                if pan && self.scroll.get() == before && !self.scroll_ease_y.is_active() {
                    return;
                }
                self.update_ime_area(ctx, bounds, font);
                ctx.consume();
                ctx.redraw();
            }
            InputEvent::Key { key, down, .. } if *down => {
                if !ctx.focused {
                    return;
                }
                let had_ime = !self.composition_text.is_empty();
                self.composition_text.clear();
                self.composition_cursor = None;
                let mods = event.modifiers;
                let ctrl = mods.primary();

                if had_ime && *key == Key::Escape {
                    ctx.consume();
                    ctx.redraw();
                    return;
                }

                // On a Mac Control is a key of its own there, no other word for Command or Option.
                if cfg!(target_os = "macos") && mods.control && (ctrl || mods.alt) {
                    return;
                }

                if ctrl && *key == Key::M {
                    self.tab_moves_focus = !self.tab_moves_focus;
                    ctx.consume();
                    ctx.redraw();
                    return;
                }
                if ctrl && *key == Key::A {
                    self.doc.select_all();
                    self.ensure_caret_visible(bounds, font);
                    self.update_ime_area(ctx, bounds, font);
                    ctx.consume();
                    ctx.redraw();
                    return;
                }
                if ctrl && *key == Key::Z && mods.shift {
                    self.doc.redo();
                    self.sync_snippet_after_edit();
                    self.reconcile_folds();
                    self.ensure_caret_visible(bounds, font);
                    self.ensure_highlight();
                    self.update_ime_area(ctx, bounds, font);
                    ctx.consume();
                    ctx.redraw();
                    return;
                }
                if ctrl && *key == Key::Z {
                    self.doc.undo();
                    self.sync_snippet_after_edit();
                    self.reconcile_folds();
                    self.ensure_caret_visible(bounds, font);
                    self.ensure_highlight();
                    self.update_ime_area(ctx, bounds, font);
                    ctx.consume();
                    ctx.redraw();
                    return;
                }
                if ctrl && *key == Key::Y {
                    self.doc.redo();
                    self.sync_snippet_after_edit();
                    self.reconcile_folds();
                    self.ensure_caret_visible(bounds, font);
                    self.ensure_highlight();
                    self.update_ime_area(ctx, bounds, font);
                    ctx.consume();
                    ctx.redraw();
                    return;
                }
                if ctrl && !mods.alt && *key == Key::C {
                    ctx.copy_text(self.text_to_copy());
                    ctx.consume();
                    return;
                }
                if ctrl && !mods.alt && !mods.shift && *key == Key::X {
                    ctx.copy_text(self.cut_text());
                    self.ensure_caret_visible(bounds, font);
                    self.ensure_highlight();
                    self.update_ime_area(ctx, bounds, font);
                    ctx.consume();
                    ctx.redraw();
                    return;
                }
                if ctrl && *key == Key::F {
                    self.open_find(mods.shift);
                    ctx.consume();
                    ctx.redraw();
                    return;
                }
                if ctrl && *key == Key::H {
                    self.open_find(true);
                    ctx.consume();
                    ctx.redraw();
                    return;
                }
                if *key == Key::F3 {
                    self.perform_find(!mods.shift);
                    self.ensure_caret_visible(bounds, font);
                    self.update_ime_area(ctx, bounds, font);
                    ctx.consume();
                    ctx.redraw();
                    return;
                }
                if ctrl && mods.shift && *key == Key::L {
                    self.doc.select_all_occurrences();
                    self.ensure_caret_visible(bounds, font);
                    self.update_ime_area(ctx, bounds, font);
                    ctx.consume();
                    ctx.redraw();
                    return;
                }
                if ctrl && *key == Key::L {
                    self.doc.expand_line_selection();
                    self.ensure_caret_visible(bounds, font);
                    self.update_ime_area(ctx, bounds, font);
                    ctx.consume();
                    ctx.redraw();
                    return;
                }
                if ctrl && *key == Key::D {
                    self.doc.add_next_occurrence();
                    self.ensure_caret_visible(bounds, font);
                    self.update_ime_area(ctx, bounds, font);
                    ctx.consume();
                    ctx.redraw();
                    return;
                }
                if ctrl && mods.shift && *key == Key::Slash {
                    self.doc.toggle_block_comment();
                    self.forget_highlight_version();
                    self.sync_snippet_after_edit();
                    self.reconcile_folds();
                    self.ensure_highlight();
                    self.ensure_caret_visible(bounds, font);
                    self.update_ime_area(ctx, bounds, font);
                    ctx.consume();
                    ctx.redraw();
                    return;
                }
                if mods.shift && mods.alt && *key == Key::A {
                    self.doc.toggle_block_comment();
                    self.forget_highlight_version();
                    self.sync_snippet_after_edit();
                    self.reconcile_folds();
                    self.ensure_highlight();
                    self.ensure_caret_visible(bounds, font);
                    self.update_ime_area(ctx, bounds, font);
                    ctx.consume();
                    ctx.redraw();
                    return;
                }
                if ctrl && *key == Key::Slash {
                    self.doc.toggle_comment();
                    self.forget_highlight_version();
                    self.sync_snippet_after_edit();
                    self.reconcile_folds();
                    self.ensure_highlight();
                    self.ensure_caret_visible(bounds, font);
                    self.update_ime_area(ctx, bounds, font);
                    ctx.consume();
                    ctx.redraw();
                    return;
                }
                if ctrl && mods.shift && *key == Key::LeftBracket {
                    if self.fold_at_caret() {
                        self.ensure_caret_visible(bounds, font);
                        self.update_ime_area(ctx, bounds, font);
                        ctx.consume();
                        ctx.redraw();
                    }
                    return;
                }
                if ctrl && mods.shift && *key == Key::RightBracket {
                    if self.unfold_at_caret() {
                        self.ensure_caret_visible(bounds, font);
                        self.update_ime_area(ctx, bounds, font);
                        ctx.consume();
                        ctx.redraw();
                    }
                    return;
                }
                if ctrl && !mods.alt && !mods.shift && *key == Key::K {
                    let _ = self.doc.kill_to_line_end();
                    self.sync_snippet_after_edit();
                    self.reconcile_folds();
                    self.ensure_caret_visible(bounds, font);
                    self.ensure_highlight();
                    self.update_ime_area(ctx, bounds, font);
                    ctx.consume();
                    ctx.redraw();
                    return;
                }
                if ctrl && !mods.alt && !mods.shift && *key == Key::T {
                    self.doc.transpose();
                    self.sync_snippet_after_edit();
                    self.ensure_caret_visible(bounds, font);
                    self.ensure_highlight();
                    self.update_ime_area(ctx, bounds, font);
                    ctx.consume();
                    ctx.redraw();
                    return;
                }
                if *key == Key::Escape {
                    if let Some(s) = &mut self.snippet {
                        s.cancel();
                        self.snippet = None;
                        ctx.consume();
                        ctx.redraw();
                        return;
                    }
                    if self.doc.has_extra_carets() {
                        self.doc.collapse_carets();
                        ctx.consume();
                        ctx.redraw();
                        return;
                    }
                }

                let grows_box = ctrl && mods.alt && mods.shift
                    || self.column_selection && mods.shift && !ctrl && !mods.alt;
                if grows_box {
                    let page = ((bounds.height / self.effective_line_height(font)) as isize).max(1);
                    let by = match key {
                        Key::Up => Some((-1, 0)),
                        Key::Down => Some((1, 0)),
                        Key::Left => Some((0, -1)),
                        Key::Right => Some((0, 1)),
                        Key::PageUp => Some((-page, 0)),
                        Key::PageDown => Some((page, 0)),
                        _ => None,
                    };
                    if let Some((down, across)) = by {
                        self.doc.extend_box(down, across, self.tab_size);
                        self.check_snippet_caret_bounds();
                        self.reveal_caret_if_folded();
                        self.ensure_caret_visible(bounds, font);
                        self.update_ime_area(ctx, bounds, font);
                        ctx.consume();
                        ctx.redraw();
                        return;
                    }
                }
                if ctrl && mods.alt && matches!(*key, Key::Up | Key::Down) {
                    self.add_caret_visual(bounds, font, if *key == Key::Up { -1 } else { 1 });
                    self.ensure_caret_visible(bounds, font);
                    self.update_ime_area(ctx, bounds, font);
                    ctx.consume();
                    ctx.redraw();
                    return;
                }
                if mods.shift && mods.alt && matches!(*key, Key::Up | Key::Down) {
                    self.doc
                        .copy_lines_dir(if *key == Key::Up { -1 } else { 1 });
                    self.reconcile_folds();
                    self.sync_snippet_after_edit();
                    self.ensure_caret_visible(bounds, font);
                    self.ensure_highlight();
                    self.update_ime_area(ctx, bounds, font);
                    ctx.consume();
                    ctx.redraw();
                    return;
                }
                if mods.alt && matches!(*key, Key::Up | Key::Down) {
                    let delta = if *key == Key::Up { -1 } else { 1 };
                    if let Some(snip) = &mut self.snippet {
                        if snip.cycle_choice(&mut self.doc, delta) {
                            self.caret_visible = true;
                            self.blink = 0.0;
                            self.ensure_caret_visible(bounds, font);
                            self.ensure_highlight();
                            self.update_ime_area(ctx, bounds, font);
                            ctx.consume();
                            ctx.redraw();
                            return;
                        }
                    } else {
                        self.doc.move_lines(delta);
                        self.reconcile_folds();
                        self.ensure_caret_visible(bounds, font);
                        self.ensure_highlight();
                        self.update_ime_area(ctx, bounds, font);
                        ctx.consume();
                        ctx.redraw();
                        return;
                    }
                }

                let mut edited = false;
                let mut moved = false;
                let reach = CaretReach::of(*key, mods);
                let handled = match *key {
                    Key::Left => {
                        match reach {
                            CaretReach::Word => self.doc.move_word(-1, mods.shift),
                            CaretReach::Line => self.doc.move_home(mods.shift),
                            _ => self.doc.move_horizontally(-1, mods.shift),
                        }
                        moved = true;
                        true
                    }
                    Key::Right => {
                        match reach {
                            CaretReach::Word if cfg!(target_os = "macos") => {
                                self.doc.move_word_end(mods.shift);
                            }
                            CaretReach::Word => self.doc.move_word(1, mods.shift),
                            CaretReach::Line => self.doc.move_end(mods.shift),
                            _ => self.doc.move_horizontally(1, mods.shift),
                        }
                        moved = true;
                        true
                    }
                    Key::Up => {
                        if reach == CaretReach::Text {
                            self.doc.move_to_start(mods.shift);
                        } else {
                            self.move_visual_rows(bounds, font, -1, mods.shift);
                        }
                        moved = true;
                        true
                    }
                    Key::Down => {
                        if reach == CaretReach::Text {
                            self.doc.move_to_end(mods.shift);
                        } else {
                            self.move_visual_rows(bounds, font, 1, mods.shift);
                        }
                        moved = true;
                        true
                    }
                    Key::Home => {
                        if ctrl {
                            self.doc.move_to_start(mods.shift);
                        } else {
                            self.doc.move_home(mods.shift);
                        }
                        moved = true;
                        true
                    }
                    Key::End => {
                        if ctrl {
                            self.doc.move_to_end(mods.shift);
                        } else {
                            self.doc.move_end(mods.shift);
                        }
                        moved = true;
                        true
                    }
                    Key::PageUp => {
                        let row_h = self.effective_line_height(font);
                        let n = (bounds.height / row_h).floor() as i32;
                        self.move_visual_rows(bounds, font, -n.max(1), mods.shift);
                        moved = true;
                        true
                    }
                    Key::PageDown => {
                        let row_h = self.effective_line_height(font);
                        let n = (bounds.height / row_h).floor() as i32;
                        self.move_visual_rows(bounds, font, n.max(1), mods.shift);
                        moved = true;
                        true
                    }
                    Key::Backspace => {
                        self.edit_linked(|doc| match reach {
                            CaretReach::Word => doc.delete_word(-1),
                            CaretReach::Line => doc.delete_to_line_edge(false),
                            _ => doc.backspace(),
                        });
                        edited = true;
                        true
                    }
                    Key::Delete => {
                        self.edit_linked(|doc| match reach {
                            CaretReach::Word if cfg!(target_os = "macos") => doc.delete_word_end(),
                            CaretReach::Word => doc.delete_word(1),
                            CaretReach::Line => doc.delete_to_line_edge(true),
                            _ => doc.delete(),
                        });
                        edited = true;
                        true
                    }
                    Key::Enter | Key::KeypadEnter => {
                        // With Shift it is a plain new line.
                        let on = self.continues_lines && !mods.shift && !self.plain_text;
                        self.doc.set_continues(Continues { lists: on && self.is_markdown(), comments: on });
                        match (ctrl && !mods.alt, mods.shift) {
                            (true, false) => self.doc.new_line_below(),
                            (true, true) => self.doc.new_line_above(),
                            _ => self.doc.new_line(),
                        }
                        edited = true;
                        true
                    }
                    Key::Tab => {
                        if let Some(snip) = &mut self.snippet {
                            if mods.shift {
                                snip.previous(&mut self.doc);
                            } else {
                                snip.next(&mut self.doc);
                            }
                            if !snip.is_active() {
                                self.snippet = None;
                            }
                        } else if mods.shift {
                            self.doc.outdent();
                            edited = true;
                        } else {
                            let lists = self.continues_lines && self.is_markdown();
                            self.doc.set_continues(Continues { lists, comments: false });
                            self.doc.indent_lines();
                            edited = true;
                        }
                        true
                    }
                    _ => false,
                };
                if handled {
                    if edited {
                        self.sync_snippet_after_edit();
                        self.reconcile_folds();
                    } else if moved {
                        self.check_snippet_caret_bounds();
                        self.reveal_caret_if_folded();
                    }
                    self.caret_visible = true;
                    self.blink = 0.0;
                    self.ensure_caret_visible(bounds, font);
                    self.ensure_highlight();
                    self.update_ime_area(ctx, bounds, font);
                    ctx.consume();
                    ctx.redraw();
                }
            }
            InputEvent::Text(text) => {
                if !ctx.focused {
                    return;
                }
                let ime = !self.composition_text.is_empty();
                self.composition_text.clear();
                self.composition_cursor = None;
                if ime {
                    self.clear_prediction();
                    self.edit_linked(|doc| doc.insert(text));
                } else {
                    for ch in text.chars() {
                        if ch == '\n' || ch == '\r' || ch == '\t' || ch.is_control() {
                            continue;
                        }
                        self.type_character(ch);
                    }
                }
                self.sync_snippet_after_edit();
                self.reconcile_folds();
                self.caret_visible = true;
                self.blink = 0.0;
                self.ensure_caret_visible(bounds, font);
                self.ensure_highlight();
                self.update_ime_area(ctx, bounds, font);
                ctx.consume();
                ctx.redraw();
            }
            InputEvent::Paste(text) => {
                if !ctx.focused {
                    return;
                }
                self.composition_text.clear();
                self.composition_cursor = None;
                self.paste_text(text);
                self.ensure_caret_visible(bounds, font);
                self.ensure_highlight();
                self.update_ime_area(ctx, bounds, font);
                ctx.consume();
                ctx.redraw();
            }
            _ => {}
        }
    }
}

fn leading_indent(line: &str) -> usize {
    line.chars().take_while(|c| *c == ' ' || *c == '\t').count()
}
fn clamp_char_boundary(s: &str, mut i: usize) -> usize {
    i = i.min(s.len());
    while i > 0 && !s.is_char_boundary(i) {
        i -= 1;
    }
    i
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{EventCtx, Paint, Widget};
    use glam::Vec2;
    use horizon_core::Rect;
    use horizon_graphics::{Canvas, Font};
    use horizon_input::{Event, InputEvent, Key, Modifiers, MouseButton, Phase};
    use horizon_syntax::SyntaxKind;

    fn bounds() -> Rect {
        Rect::new(0.0, 0.0, 800.0, 600.0)
    }
    fn mk_ctx() -> EventCtx {
        EventCtx::new(bounds(), bounds(), true, false, false, true, Font::mono())
    }
    fn mouse_event(ev: InputEvent) -> Event {
        Event {
            time: 0.1,
            event: ev,
            modifiers: Modifiers::default(),
            mouse: Vec2::ZERO,
        }
    }

    /// The keyboard goes somewhere else while the caret is on its way, as when a key opens the command palette.
    #[test]
    fn a_glide_ends_also_when_the_caret_is_no_longer_painted() {
        let mut ed = CodeEditor::new("one two three");
        frame(&mut ed);
        ed.document_mut().set_caret(TextPosition::new(0, 7), TextPosition::new(0, 7));
        frame(&mut ed);
        assert!(ed.caret_look.gliding(), "it is on its way");
        for _ in 0..6 {
            ed.tick(&mut EventCtx::new(bounds(), bounds(), false, false, false, true, Font::mono()), 0.016);
        }
        assert!(!ed.caret_look.gliding(), "nothing keeps the window awake");
    }

    #[test]
    fn the_strip_of_marks_has_a_cursor_with_wrapped_lines() {
        let mut ed = CodeEditor::new("one\ntwo\nthree");
        ed.set_word_wrap(true);
        ed.cache.get_mut().painted_view = Some((bounds(), Font::mono()));
        ed.on_gutter_pressed = Some(Box::new(|_| {}));
        assert_eq!(
            ed.cursor(bounds(), Vec2::new(3.0, 5.0)),
            Some(Cursor::Pointer)
        );
        // A room is as high as the wrapped lines leave it.
        assert!(ed.open_room_space(1, 60.0));
    }

    #[test]
    fn assigning_text_starts_modal_insertion_at_origin() {
        let mut ed = CodeEditor::new("previous");
        let mut ctx = mk_ctx();
        for dialect in [ModalDialect::Vim, ModalDialect::Helix] {
            ed.document_mut().move_to_end(false);
            ed.set_text("abc");
            ed.set_modal_dialect(dialect);
            for input in [
                InputEvent::Text("i".into()),
                InputEvent::Text("x".into()),
                InputEvent::key(Key::Escape, true),
            ] {
                ed.event(&mut ctx, &mouse_event(input));
            }
            assert_eq!(ed.modal_mode(), ModalMode::Normal);
            assert_eq!(ed.document().text(), "xabc");
        }
    }

    #[test]
    fn syntax_budget_warning_clears_after_the_line_is_replaced() {
        // Same bounded regex fixture as horizon-syntax's budget test.
        let mut editor = CodeEditor::new("ok\naaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaab");
        editor
            .set_textmate_grammar_json(
                r#"{"scopeName":"source.budget","patterns":[{"name":"keyword","match":"(a+)+\\1$"}]}"#,
            )
            .unwrap();
        assert_eq!(editor.truncated_syntax_lines(), &[1]);
        editor.document_mut().replace("ok\naaa");
        assert!(editor.truncated_syntax_lines().is_empty());
    }

    #[test]
    fn registry_only_comment_markers_follow_the_selected_language() {
        let mut editor = CodeEditor::new("item");
        for (path, prefix) in [
            ("item.rb", "#"),
            ("item.yaml", "#"),
            ("item.go", "//"),
            ("item.sql", "--"),
            ("item.unknown_extension", ""),
        ] {
            editor.set_file_path(path);
            assert_eq!(editor.document().line_comment(), prefix, "{path}");
            editor.document_mut().toggle_comment();
            assert!(editor.document().text().starts_with(prefix));
            editor.document_mut().toggle_comment();
            assert_eq!(editor.document().text(), "item");
        }
    }

    #[test]
    fn read_only_rejects_line_shortcuts_preedit_and_paste() {
        let mut ed = CodeEditor::new("first\nsecond");
        ed.read_only = true;
        let mut ctx = mk_ctx();
        for shift in [false, true] {
            let mut event = mouse_event(InputEvent::Key {
                key: Key::Down,
                down: true,
                repeat: false,
            });
            event.modifiers.alt = true;
            event.modifiers.shift = shift;
            ed.event(&mut ctx, &event);
        }
        ed.event(
            &mut ctx,
            &mouse_event(InputEvent::Composition {
                text: "a\u{301}".into(),
                cursor: Some(0..1),
            }),
        );
        ed.event(&mut ctx, &mouse_event(InputEvent::Paste("x".into())));
        assert!(ed.composition_text.is_empty());
        assert_eq!(ed.document().text(), "first\nsecond");
    }
    /// Items with a comment and a string over several lines, whose colours depend on what was read before.
    fn long_text(lines: usize) -> String {
        "/* a comment that\n   let goes = on; */\nfn step(at: f32) -> f32 {\n    let name = \"one {\n        two\";\n    at * 2.0 // more\n}\n\n"
            .repeat(lines / 8)
    }
    #[test]
    fn lines_far_below_what_was_read_have_their_colours_at_once() {
        let mut ed = CodeEditor::new("");
        ed.set_text(long_text(40_000));
        ed.syntax_spans(0);
        let syntax = ed.syntax();
        assert!(syntax.lines_read() < 1_000, "most of it wasn't read");
        for first in [5_000, 30_003, 30_050, 30_001, 12_004] {
            let rows = first..first + 50;
            let drawn = syntax.glimpse(&ed.doc, rows.clone()).expect("not read yet");
            let drawn: Vec<_> = rows.map(|line| drawn.line(line).to_vec()).collect();
            assert!(drawn.iter().any(|spans| !spans.is_empty()));
            let mut whole = CodeEditor::new("");
            whole.set_text(long_text(40_000));
            whole.ensure_highlight_through(first + 50);
            for (line, drawn) in (first..).zip(&drawn) {
                assert_eq!(drawn, whole.line_spans(line), "line {line}");
            }
        }
        assert!(syntax.lines_read() < 1_000, "and still isn't");
        assert!(syntax.glimpse(&ed.doc, 0..50).is_none());
    }
    #[test]
    fn typing_below_what_was_read_changes_the_colours_there() {
        let mut ed = CodeEditor::new("");
        ed.set_text(long_text(40_000));
        ed.syntax_spans(0);
        let rows = 20_000..20_040;
        assert!(ed.syntax().glimpse(&ed.doc, rows.clone()).is_some());
        for (line, text) in [
            (20_010, "let a = 1;\n"),
            (20_012, "/* "),
            (4, "\n"),
            (20_015, "*/ "),
        ] {
            ed.doc.move_to(TextPosition::new(line, 0), false);
            ed.insert_text(text);
            ed.ensure_highlight();
            let drawn = ed
                .syntax()
                .glimpse(&ed.doc, rows.clone())
                .expect("not read yet");
            let start = 19_992 + usize::from(line == 4 || line == 20_015);
            let fresh = {
                let mut tm = ed
                    .textmate_highlighter()
                    .expect("a grammar")
                    .from_line(usize::MAX);
                tm.ensure_through(&ed.doc.lines()[start..], 100);
                tm
            };
            for line in rows.clone() {
                assert_eq!(
                    drawn.line(line),
                    fresh.span_at(line - start),
                    "line {line} after {text:?}"
                );
            }
        }
    }
    #[test]
    fn the_lines_below_a_copied_one_keep_their_own_colours() {
        let mut ed = CodeEditor::new("");
        ed.set_text(long_text(80));
        ed.ensure_highlight_through(80);
        ed.set_block_space("peek", 4, false, 40.0);
        let steps: [(&str, fn(&mut CodeEditor), usize); 5] = [
            ("copied down", |ed| ed.doc.copy_lines_dir(1), 5),
            ("undone", |ed| ed.doc.undo(), 4),
            ("done again", |ed| ed.doc.redo(), 5),
            ("copied up", |ed| ed.doc.copy_lines_dir(-1), 6),
            ("duplicated", |ed| ed.doc.duplicate(), 7),
        ];
        ed.doc.move_to(TextPosition::new(3, 0), false);
        for (what, step, peek) in steps {
            step(&mut ed);
            ed.ensure_highlight();
            // The second quote changes every line below. Those that nobody sees follow a part at a time.
            ed.ensure_highlight_through(90);
            let mut fresh = CodeEditor::new("");
            fresh.set_text(ed.doc.text());
            fresh.ensure_highlight_through(90);
            for line in 0..ed.doc.line_count() {
                assert_eq!(ed.line_spans(line), fresh.line_spans(line), "line {line}, {what}");
            }
            assert_eq!(ed.block_spaces()[0].line, peek, "{what}");
        }
    }
    #[test]
    fn what_a_thread_read_is_what_the_frames_would_have() {
        let mut ed = CodeEditor::new("");
        ed.set_text(long_text(20_000));
        ed.syntax_spans(0);
        let began = std::time::Instant::now();
        while ed.syntax().lines_read() < ed.doc.line_count() {
            ed.tick(&mut mk_ctx(), 1.0 / 60.0);
            assert!(began.elapsed().as_secs() < 120, "it never ended");
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
        let mut whole = CodeEditor::new("");
        whole.set_text(long_text(20_000));
        whole.ensure_highlight_through(20_000);
        for line in 0..ed.doc.line_count() {
            assert_eq!(ed.line_spans(line), whole.line_spans(line), "line {line}");
        }
    }
    #[test]
    fn a_long_file_is_read_on_once_nothing_scrolls_or_changes() {
        let mut editor = CodeEditor::new("");
        editor.set_text("let value = 1;\n".repeat(20_000));
        editor.syntax_spans(0);
        let frame = |editor: &mut CodeEditor| {
            let mut ctx = mk_ctx();
            editor.tick(&mut ctx, 1.0 / 60.0);
            let read = editor.syntax.get_mut().as_ref().expect("read").lines_read();
            (read, ctx.smooth_requested())
        };
        let mut last = frame(&mut editor).0;
        for step in 1..20 {
            if step % 2 == 0 {
                editor.insert_text("x");
            } else {
                editor.set_scroll_pixels(step as f32);
            }
            let (read, more) = frame(&mut editor);
            assert_eq!(read, last, "frame {step} had something else to do");
            assert!(more, "and the rest still comes");
        }
        for _ in 0..8 {
            last = frame(&mut editor).0.max(last);
        }
        for _ in 0..20_000 {
            if !frame(&mut editor).1 {
                break;
            }
            // A thread reads, which frames without a pause between them wouldn't give a chance.
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
        let read = frame(&mut editor).0;
        assert!(read > last && read >= 20_000, "{read} lines were read");
    }
    #[test]
    fn wheel_notch_travels_three_rows_and_pixels_move_one_to_one() {
        let mut editor = CodeEditor::new("row\n".repeat(140));
        let mut ctx = mk_ctx();
        let point = ctx.bounds.center();
        let row = editor.effective_line_height(&editor.editor_font(&ctx.font));
        let mut send = |editor: &mut CodeEditor, scroll| {
            editor.event(
                &mut ctx,
                &Event {
                    time: 0.0,
                    event: InputEvent::Scroll(scroll),
                    modifiers: Modifiers::default(),
                    mouse: point,
                },
            );
        };
        send(
            &mut editor,
            horizon_input::Scroll::lines(Vec2::new(0.0, -1.0)),
        );
        let mut saw_smooth = false;
        for _ in 0..80 {
            let mut tick = mk_ctx();
            editor.tick(&mut tick, 1.0 / 120.0);
            saw_smooth |= tick.smooth_requested();
        }
        assert!(saw_smooth);
        assert!((editor.scroll_pixels() - (3.0 * row).round()).abs() < 0.01);
        let before = editor.scroll_pixels();
        send(
            &mut editor,
            horizon_input::Scroll {
                delta: Vec2::new(0.0, -7.25),
                unit: ScrollUnit::Pixels,
                phase: ScrollPhase::None,
            },
        );
        assert!((editor.scroll_pixels() - before - 7.25).abs() < 0.001);
    }

    #[test]
    fn a_pinch_zooms_the_font_by_its_share() {
        let mut editor = CodeEditor::new("row\n".repeat(140));
        let mut ctx = mk_ctx();
        let mouse = ctx.bounds.center();
        let mut pinch = |editor: &mut CodeEditor, amount| {
            let event = Event { time: 0.0, event: InputEvent::Magnify(amount), modifiers: Modifiers::default(), mouse };
            editor.event(&mut ctx, &event);
        };
        let before = editor.font_size();
        for _ in 0..20 {
            pinch(&mut editor, 0.025);
        }
        // Each small piece counts from the size the ones before it have led to.
        assert!((before * 1.4..before * 1.7).contains(&editor.font_size()), "{}", editor.font_size());
        assert_eq!(editor.take_zoomed_font_size(), Some(editor.font_size()));
        for _ in 0..40 {
            pinch(&mut editor, -0.05);
        }
        assert_eq!(editor.font_size(), 8.0);
    }

    #[test]
    fn a_press_on_selected_text_doesnt_scroll_to_the_caret() {
        let mut ctx = mk_ctx();
        let bounds = ctx.bounds;
        for (moved, dropped) in [(0.0, false), (2.0, false), (30.0, true)] {
            let mut editor = CodeEditor::new("a row\n".repeat(1000));
            let row = editor.effective_line_height(&editor.editor_font(&ctx.font));
            let text = editor.document().text();
            editor.document_mut().select_all();
            let at = Vec2::new(bounds.center().x, bounds.y + row * 2.5);
            let mut send = |editor: &mut CodeEditor, phase, at| {
                let event = InputEvent::Pointer(horizon_input::Pointer::mouse(phase, at, MouseButton::Left));
                editor.event(&mut ctx, &Event { time: 0.0, event, modifiers: Modifiers::default(), mouse: at });
                assert_eq!(editor.scroll_pixels(), 0.0, "{phase:?}");
            };
            // The end of a row belongs to the selection as well.
            send(&mut editor, Phase::Down, at);
            assert!(editor.text_drag.is_some());
            let to = at + Vec2::new(0.0, moved);
            send(&mut editor, Phase::Move, to);
            send(&mut editor, Phase::Up, to);
            assert_eq!(editor.document().text(), text, "all of it can't land in itself");
            if !dropped {
                assert_eq!(editor.document().caret().line, 2);
                assert!(!editor.document().has_selection());
            }
        }
    }

    #[test]
    fn text_scrolls_while_it_is_chosen_past_an_edge() {
        let mut editor = CodeEditor::new("a row\n".repeat(400));
        let mut ctx = mk_ctx();
        let bounds = ctx.bounds;
        let row = editor.effective_line_height(&editor.editor_font(&ctx.font));
        editor.set_scroll_pixels(row * 200.0);
        let middle = bounds.center();
        let mut send = |editor: &mut CodeEditor, phase, at| {
            let event = InputEvent::Pointer(horizon_input::Pointer::mouse(phase, at, MouseButton::Left));
            editor.event(&mut ctx, &Event { time: 0.0, event, modifiers: Modifiers::default(), mouse: at });
        };
        send(&mut editor, Phase::Down, middle);
        let from = editor.document().caret().line;
        for (y, way) in [(bounds.y - 30.0, -1.0), (bounds.bottom() + 30.0, 1.0)] {
            send(&mut editor, Phase::Move, Vec2::new(middle.x, y));
            let before = editor.scroll_pixels();
            for _ in 0..60 {
                assert!(tick_once(&mut editor), "it asks for the next frame");
            }
            let moved = (editor.scroll_pixels() - before) * way;
            assert!((row * 8.0..row * 60.0).contains(&moved), "{moved} pixels in a second");
            assert_eq!(editor.document().anchor().line, from);
            let line = editor.document().caret().line as f32 * row - editor.scroll_pixels();
            assert!((-row..bounds.height).contains(&line), "the end of it is in view");
        }
        send(&mut editor, Phase::Up, Vec2::new(middle.x, bounds.bottom() + 30.0));
        let rests = editor.scroll_pixels();
        tick_once(&mut editor);
        assert_eq!(editor.scroll_pixels(), rests);
    }

    /// A frame of the editor. Whether it asked for the next one.
    fn tick_once(editor: &mut CodeEditor) -> bool {
        let mut ctx = mk_ctx();
        editor.tick(&mut ctx, 1.0 / 60.0);
        ctx.smooth_requested()
    }

    #[test]
    fn ctrl_wheel_zooms_the_font_without_scrolling_lines() {
        let mut editor = CodeEditor::new("row\n".repeat(140));
        let mut ctx = mk_ctx();
        let point = ctx.bounds.center();
        let bounds = ctx.bounds;
        let font = editor.editor_font(&ctx.font);
        editor.set_scroll_pixels(editor.effective_line_height(&font) * 20.0);
        let top = |editor: &CodeEditor| {
            editor
                .hit_position(bounds, &font, Vec2::new(bounds.x, bounds.y + 1.0))
                .0
                .line
        };
        assert_eq!(top(&editor), 20);
        let mut send = |editor: &mut CodeEditor, lines: f32| {
            editor.event(
                &mut ctx,
                &Event {
                    time: 0.0,
                    event: InputEvent::Scroll(horizon_input::Scroll::lines(Vec2::new(0.0, lines))),
                    modifiers: Modifiers {
                        control: true,
                        ..Modifiers::default()
                    },
                    mouse: point,
                },
            );
        };
        assert_eq!(editor.take_zoomed_font_size(), None);
        send(&mut editor, 1.0);
        assert_eq!(editor.font_size(), 15.0);
        assert_eq!(editor.take_zoomed_font_size(), Some(15.0));
        assert_eq!(editor.take_zoomed_font_size(), None);
        assert_eq!(top(&editor), 20);
        for _ in 0..80 {
            send(&mut editor, 1.0);
        }
        assert_eq!(editor.font_size(), 48.0);
        assert_eq!(top(&editor), 20);
        for _ in 0..80 {
            send(&mut editor, -1.0);
        }
        assert_eq!(editor.font_size(), 8.0);
        assert_eq!(top(&editor), 20);
    }

    #[test]
    fn rows_are_rasterized_at_the_pixel_scale_of_the_display() {
        let editor = CodeEditor::new("stems_in_a_row();");
        let ctx = mk_ctx();
        let font = editor.editor_font(&ctx.font);
        let theme = crate::Theme::dark();
        let ink = theme.syntax_ink(theme.window());
        let row = editor.shaped_row(&font, 0, 0, 17, None, 0.0);
        let half_pixels = |density: f32| {
            let mut canvas = horizon_graphics::Canvas::new();
            canvas.set_pixel_scale(density);
            let clip = Rect::new(0.0, 0.0, 400.0, 40.0);
            row.draw(
                &mut canvas, &font, 14.0, 2.0, &[], &[], &theme, &ink, clip,
            );
            let quads: Vec<_> = canvas.quad_geometry().map(|(_, quad)| quad).collect();
            assert!(!quads.is_empty());
            quads
                .iter()
                .filter(|quad| (quad.width.fract() - 0.5).abs() < 1.0e-3)
                .count()
        };
        // A glyph made for two device pixels a unit is as often as not an odd number of them.
        assert_eq!(half_pixels(1.0), 0);
        assert!(half_pixels(2.0) > 0);
    }

    #[test]
    fn final_wrap_width_is_independent_of_the_intermediate_viewport() {
        let mut editor = CodeEditor::new("word ".repeat(40));
        let ctx = mk_ctx();
        let font = editor.editor_font(&ctx.font);
        editor.set_word_wrap(true);
        let target = Rect::new(0.0, 0.0, 240.0, 160.0);
        let expected = editor.total_visual_rows(target, &font);
        editor.set_wrap_width_hint(Some(editor.text_area_width(target, &font)));
        let intermediate = Rect::new(0.0, 0.0, 420.0, 160.0);
        assert_eq!(editor.total_visual_rows(intermediate, &font), expected);
        editor.set_wrap_width_hint(None);
        assert!(editor.total_visual_rows(intermediate, &font) < expected);
    }

    #[test]
    fn typing_and_shortcuts_editing() {
        let mut ed = CodeEditor::new("");
        let mut ctx = mk_ctx();
        ed.event(&mut ctx, &mouse_event(InputEvent::Text("hi".into())));
        assert_eq!(ed.document().text(), "hi");
        let primary = Modifiers {
            control: !crate::display::PRIMARY_IS_COMMAND,
            super_key: crate::display::PRIMARY_IS_COMMAND,
            ..Modifiers::default()
        };
        let ev = Event {
            time: 0.2,
            event: InputEvent::Key {
                key: Key::A,
                down: true,
                repeat: false,
            },
            modifiers: primary,
            mouse: Vec2::ZERO,
        };
        ed.event(&mut ctx, &ev);
        assert!(ed.document().has_selection());
        let ev = Event {
            time: 0.3,
            event: InputEvent::Key {
                key: Key::Z,
                down: true,
                repeat: false,
            },
            modifiers: primary,
            mouse: Vec2::ZERO,
        };
        ed.event(&mut ctx, &ev);
        assert!(ed.document().text() == "hi" || ed.document().text().is_empty());
    }

    #[test]
    fn pointer_click_places_caret() {
        let mut ed = CodeEditor::new("hello\nworld");
        let mut ctx = mk_ctx();
        let pos = Vec2::new(120.0, 25.0);
        let down = Event {
            time: 1.0,
            event: InputEvent::Pointer(horizon_input::Pointer::mouse(
                Phase::Down,
                pos,
                MouseButton::Left,
            )),
            modifiers: Modifiers::default(),
            mouse: pos,
        };
        ed.event(&mut ctx, &down);
        let up = Event {
            time: 1.05,
            event: InputEvent::Pointer(horizon_input::Pointer::mouse(
                Phase::Up,
                pos,
                MouseButton::Left,
            )),
            modifiers: Modifiers::default(),
            mouse: pos,
        };
        ed.event(&mut ctx, &up);
        assert!(ed.document().caret().line <= 1);
    }

    #[test]
    fn draw_does_not_panic() {
        let ed = CodeEditor::new("fn main() {\n    let x = 1;\n}\n");
        let mut canvas = Canvas::new();
        let font = Font::mono();
        let theme = crate::Theme::dark();
        let mut paint = Paint {
            canvas: &mut canvas,
            font: &font,
            theme: &theme,
            bounds: bounds(),
            viewport: bounds(),
            scale: 1.0,
            focused: true,
            hovered: false,
            pressed: false,
            enabled: true,
        };
        ed.paint(&mut paint);
    }

    /// Folds follow an edit through what is known of each line. They have to be what reading the
    /// whole text again gives, whatever an edit does to the lines after it.
    #[test]
    fn folds_after_any_edit_are_those_of_the_whole_text() {
        folds_follow_edits(|_, line| line);
        // Most edits below what is read so far, as in a long file that was just opened.
        folds_follow_edits(|ed, _| ed.syntax().lines_read().saturating_sub(HIGHLIGHT_LOOKAHEAD));
    }

    /// `read_to` gives the line to read on to out of a random one.
    fn folds_follow_edits(read_to: impl Fn(&CodeEditor, usize) -> usize) {
        let block = "fn a() {\n    if b { c(\"{\"); }\n    // {\n    // }\n    /* { */ d();\n}\n\n";
        let mut ed = CodeEditor::new(block.repeat(400));
        let mut seed = 7_u64;
        let mut random = |below: usize| {
            seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1);
            (seed >> 33) as usize % below
        };
        let pieces = [
            "{", "}", "x", "\n", "/*", "*/", "\"", "// ", "}\n}\n{", "\n\n\n", "{ }", "r#\"",
        ];
        let mut most = 0;
        for step in 0..400 {
            let line = random(ed.doc.line_count());
            let at = TextPosition::new(line, random(ed.doc.line_at(line).len() + 1));
            match random(8) {
                0 => ed.document_mut().undo(),
                1 => ed.document_mut().redo(),
                2 => {
                    let to = TextPosition::new((line + random(4)).min(ed.doc.line_count() - 1), 0);
                    ed.document_mut().set_caret(at, to);
                    ed.insert_text(pieces[random(pieces.len())]);
                }
                3 => {
                    let line = read_to(&ed, line);
                    ed.ensure_highlight_through(line);
                }
                _ => {
                    ed.document_mut().set_caret(at, at);
                    ed.insert_text(pieces[random(pieces.len())]);
                }
            }
            ed.ensure_highlight();
            // Now and then several edits come between two looks.
            if random(5) == 0 {
                continue;
            }
            ed.ensure_syntax_folds();
            let lines: Vec<_> = (0..ed.doc.line_count())
                .map(|line| FoldLine::read(ed.doc.line_at(line), ed.line_spans(line), ed.folds_by))
                .collect();
            let whole = folding::ranges(&lines, ed.folds_by);
            let cache = ed.cache.borrow();
            // Lines read ahead without an edit count from the next edit on.
            if ed.syntax().fresh.borrow().is_empty() {
                assert_eq!(cache.folds.ranges, whole, "after step {step}");
                most = most.max(whole.len());
            }
        }
        assert!(most > 100, "{most}");
    }

    /// Draws a frame of an editor and has its tick before that, as a window does.
    fn frame(ed: &mut CodeEditor) {
        let mut ctx = EventCtx::new(bounds(), bounds(), true, true, false, true, Font::mono());
        ed.tick(&mut ctx, 0.);
        ed.paint(&mut Paint {
            canvas: &mut Canvas::new(),
            font: &Font::mono(),
            theme: &crate::Theme::dark(),
            bounds: bounds(),
            viewport: bounds(),
            scale: 1.,
            focused: true,
            hovered: false,
            pressed: false,
            enabled: true,
        });
    }

    fn whole_folds(ed: &CodeEditor) -> Vec<FoldRange> {
        let read = |line| FoldLine::read(ed.doc.line_at(line), ed.line_spans(line), ed.folds_by);
        folding::ranges(&(0..ed.doc.line_count()).map(read).collect::<Vec<_>>(), ed.folds_by)
    }

    #[test]
    fn a_key_looks_at_no_more_lines_for_the_folds_in_a_long_text_than_in_a_short_one() {
        for lines in [900, 100_000] {
            let mut ed = CodeEditor::new("a {\n    b\n}\n".repeat(lines / 3));
            // Its folds need no colours, and a hundred thousand lines of them take long here.
            assert!(ed.set_language_id("plaintext"));
            ed.folds_by = FoldsBy::Brackets;
            frame(&mut ed);
            ed.ensure_syntax_folds();
            frame(&mut ed);
            let seen = |ed: &mut CodeEditor, text: &str| {
                let before = ed.cache.borrow().fold_lines_seen;
                ed.insert_text(text);
                frame(ed);
                ed.cache.borrow().fold_lines_seen - before
            };
            let line = lines / 6 * 3 + 1;
            ed.document_mut().set_caret(TextPosition::new(line, 5), TextPosition::new(line, 5));
            for _ in 0..3 {
                assert_eq!(seen(&mut ed, "x"), 1, "{lines} lines");
                assert!(!ed.cache.borrow().folds_stale);
            }
            // Two keys before one frame.
            ed.insert_text("x");
            assert_eq!(seen(&mut ed, "y"), 1, "{lines} lines");

            let known = ed.cache.borrow().folds.ranges.len();
            let read = seen(&mut ed, "\n");
            assert!(read <= 2 + LINES_A_FRAME, "{read}");
            if lines > LINES_A_FRAME {
                assert_eq!(read, 2);
                // The ones from before are there at once, each on its line.
                assert_eq!(ed.cache.borrow().folds.ranges.len(), known);
            }
            assert_eq!(ed.cache.borrow().folds.ranges, whole_folds(&ed));
            for text in ["{", "\n", "}"] {
                let read = seen(&mut ed, text);
                assert!(read <= if lines > LINES_A_FRAME { 2 } else { lines + 20 }, "{text:?} {read}");
                let mut frames = 0;
                while ed.cache.borrow().folds_stale {
                    ed.cache.borrow().folder.wait();
                    frame(&mut ed);
                    frames += 1;
                    assert!(frames < 5, "{text:?}");
                }
                assert_eq!(ed.cache.borrow().folds.ranges, whole_folds(&ed), "{text:?}");
            }
        }
    }

    #[test]
    fn a_comment_that_is_opened_colours_the_screen_at_once_and_the_rest_a_part_at_a_time() {
        let mut ed = CodeEditor::new("fn a() {\n    b();\n}\n".repeat(1_000));
        ed.ensure_highlight_through(3_000);
        frame(&mut ed);
        ed.insert_text("/*");
        ed.ensure_highlight();
        let is_comment = |ed: &CodeEditor, line: usize| ed.line_spans(line).iter().all(|span| span.kind == SyntaxKind::Comment);
        let shown = ed.visible_line_count();
        assert!(shown > 5 && (0..shown).all(|line| is_comment(&ed, line)));
        assert!(!is_comment(&ed, 2_998), "far below nothing has changed yet");
        let mut frames = 0;
        while ed.syntax().is_behind() {
            frame(&mut ed);
            frames += 1;
            assert!(frames < 1_000, "it doesn't end");
        }
        assert!(is_comment(&ed, 2_998));
        // Whoever asks for a line gets its new colours, however far down it is.
        ed.insert_text("*/");
        assert!(ed.syntax_spans(2_998).iter().any(|span| span.kind != SyntaxKind::Comment));
        let mut whole = CodeEditor::new(ed.document().text());
        whole.ensure_highlight_through(3_000);
        for line in 0..3_000 {
            assert_eq!(ed.syntax_spans(line), whole.line_spans(line), "line {line}");
        }
    }

    #[test]
    fn an_edit_below_what_is_read_so_far_marks_no_line_as_read_again() {
        let mut ed = CodeEditor::new("fn a() {\n}\n".repeat(5_000));
        ed.ensure_syntax_folds();
        ed.document_mut()
            .set_caret(TextPosition::new(8_000, 0), TextPosition::new(8_000, 0));
        for text in ["x", "\n", "\n"] {
            ed.insert_text(text);
            assert!(ed.syntax().fresh.borrow().is_empty(), "after {text:?}");
            ed.ensure_syntax_folds();
        }
        // An edit at the top and lines read on far away stay two short stretches.
        ed.document_mut()
            .set_caret(TextPosition::new(3, 0), TextPosition::new(3, 0));
        ed.insert_text("\n");
        let end = ed.syntax().lines_read();
        ed.ensure_highlight_through(end);
        let fresh = ed.syntax().fresh.borrow().clone();
        let lines: usize = fresh.0.iter().map(Range::len).sum();
        assert!(lines < HIGHLIGHT_LOOKAHEAD + 20, "{:?}", fresh.0);
    }

    #[test]
    fn large_100k_line_rust_file_opens_and_types_fast() {
        let mut src = String::with_capacity(4_200_000);
        for i in 0..100_000 {
            use std::fmt::Write;
            let _ = writeln!(src, "let value_{i}: usize = {i} * 2 + 1;");
        }
        assert!(src.len() >= 3_000_000);
        let mut ed = CodeEditor::new("");
        // The first line asked for also builds the grammar, which is not what is timed here.
        ed.syntax_spans(0);
        let t0 = std::time::Instant::now();
        ed.set_text(src);
        let spans = ed.syntax_spans(0);
        let open_ms = t0.elapsed().as_secs_f64() * 1000.0;
        assert!(!spans.is_empty(), "visible line 0 must be highlighted immediately");
        assert!(
            open_ms < 150.0,
            "100k-line open + initial highlight took {open_ms:.2} ms (expected fast)"
        );

        let t1 = std::time::Instant::now();
        ed.insert_text(" ");
        let key_cold_us = t1.elapsed().as_secs_f64() * 1_000_000.0;
        let t2 = std::time::Instant::now();
        for _ in 0..10 {
            ed.insert_text("x");
        }
        let key_warm_us = t2.elapsed().as_secs_f64() * 1_000_000.0 / 10.0;
        println!(
            "100k-line Rust file: open={open_ms:.2} ms, keystroke_cold={key_cold_us:.1} us, keystroke_warm={key_warm_us:.1} us"
        );
        assert!(
            key_warm_us < 200.0,
            "warm single keystroke on 100k-line file took {key_warm_us:.1} us (expected < 200 us)"
        );
        // Most of that is the grammar that reads the line again. How long the file is may not be in it, and the
        // best of some strokes says so on a machine with other work too.
        let mut short = CodeEditor::new("");
        short.set_text("let value_0: usize = 0 * 2 + 1;\n".repeat(100));
        short.syntax_spans(0);
        let best = |ed: &mut CodeEditor| {
            let strokes = (0..20).map(|_| {
                let began = std::time::Instant::now();
                ed.insert_text("x");
                ed.doc.backspace();
                ed.ensure_highlight();
                began.elapsed()
            });
            strokes.min().expect("some strokes")
        };
        let (long, short) = (best(&mut ed), best(&mut short));
        assert!(long < short * 3, "{long:?} in a long file and {short:?} in a short one");
    }

    #[test]
    fn minimap_pitch_is_capped_and_errors_paint_red_markers() {
        let src: String = (0..20).map(|i| format!("let x{i} = {i};\n")).collect();
        let mut ed = CodeEditor::new(src);
        let diag = horizon_tooling::Diagnostic {
            range: horizon_tooling::LspRange {
                start: horizon_tooling::LspPosition {
                    line: 5,
                    character: 0,
                },
                end: horizon_tooling::LspPosition {
                    line: 5,
                    character: 8,
                },
            },
            severity: Some(horizon_tooling::DiagnosticSeverity::Error),
            message: "boom".into(),
            source: None,
            code: None,
            related_information: Vec::new(),
        };
        ed.services.set_diagnostics_from_lsp(&ed.doc, &[diag]);
        let mrect = Rect::new(500.0, 10.0, 72.0, 600.0);
        let pitch = super::overlays::minimap_pitch(mrect.height, 20);
        assert!(
            (pitch - 3.0).abs() < 0.001,
            "20-line file minimap pitch must cap at 3.0 px (not stretch to 30 px), got {pitch}"
        );
        let mut canvas = Canvas::new();
        let font = Font::mono();
        let theme = crate::Theme::dark();
        let mut paint = Paint {
            canvas: &mut canvas,
            font: &font,
            theme: &theme,
            bounds: Rect::new(0.0, 0.0, 640.0, 620.0),
            viewport: Rect::new(0.0, 0.0, 640.0, 620.0),
            scale: 1.0,
            focused: true,
            hovered: false,
            pressed: false,
            enabled: true,
        };
        ed.paint(&mut paint);
        let err_row_count = ed
            .services
            .diagnostics()
            .iter()
            .filter(|d| d.severity == horizon_tooling::DiagnosticSeverity::Error)
            .count();
        assert_eq!(err_row_count, 1);
    }
}

#[cfg(test)]
mod annotation_tests;
