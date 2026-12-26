//! Portable terminal emulator core for Horizon.
//!
//! Provides `Terminal` (screen + VT parser), `Cell`/`Row` grid types,
//! scrollback, alternate screen, selection/copy helpers, resize reflow,
//! and keyboard/paste input encoding.
//!
//! Native hosting/transport lives in host (portable-pty on native targets).

use std::collections::VecDeque;
use std::fmt::Write as _;

pub mod commands;
pub mod dropped;
pub mod features;
pub mod graphics;
pub mod history;
pub mod host;
pub mod intellisense;
pub mod line_syntax;
pub mod minimap;
pub mod output_rules;
pub mod problems;
pub mod profiles;
pub mod program;
mod scrollback;
pub mod sessions;
pub mod settings;
pub mod smart_blocks;
pub mod split_tree;
pub mod vt_queries;

pub use scrollback::Scrollback;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum ColorKind {
    #[default]
    Default,
    Indexed,
    Rgb,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct TerminalColor {
    kind: ColorKind,
    index: u8,
    r: u8,
    g: u8,
    b: u8,
}

impl TerminalColor {
    pub const DEFAULT: Self = Self {
        kind: ColorKind::Default,
        index: 0,
        r: 0,
        g: 0,
        b: 0,
    };

    #[must_use]
    pub fn indexed(index: u8) -> Self {
        Self {
            kind: ColorKind::Indexed,
            index,
            r: 0,
            g: 0,
            b: 0,
        }
    }

    #[must_use]
    pub fn rgb(r: u8, g: u8, b: u8) -> Self {
        Self {
            kind: ColorKind::Rgb,
            index: 0,
            r,
            g,
            b,
        }
    }

    #[must_use]
    pub const fn kind(self) -> ColorKind {
        self.kind
    }
    #[must_use]
    pub const fn index(self) -> u8 {
        self.index
    }
    #[must_use]
    pub const fn r(self) -> u8 {
        self.r
    }
    #[must_use]
    pub const fn g(self) -> u8 {
        self.g
    }
    #[must_use]
    pub const fn b(self) -> u8 {
        self.b
    }
    #[must_use]
    pub const fn is_default(self) -> bool {
        matches!(self.kind, ColorKind::Default)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Attributes(u16);

impl Attributes {
    pub const NONE: Self = Self(0);
    pub const BOLD: Self = Self(1 << 0);
    pub const DIM: Self = Self(1 << 1);
    pub const ITALIC: Self = Self(1 << 2);
    pub const UNDERLINE: Self = Self(1 << 3);
    pub const BLINK: Self = Self(1 << 4);
    pub const INVERSE: Self = Self(1 << 5);
    pub const INVISIBLE: Self = Self(1 << 6);
    pub const STRIKETHROUGH: Self = Self(1 << 7);
    pub const OVERLINE: Self = Self(1 << 8);
    pub const WIDE: Self = Self(1 << 9);
    pub const CONTINUATION: Self = Self(1 << 10);

    #[must_use]
    pub const fn contains(self, other: Self) -> bool {
        (self.0 & other.0) == other.0
    }
    #[must_use]
    pub const fn union(self, other: Self) -> Self {
        Self(self.0 | other.0)
    }
    #[must_use]
    pub const fn without(self, other: Self) -> Self {
        Self(self.0 & !other.0)
    }
    #[must_use]
    pub const fn bits(self) -> u16 {
        self.0
    }
}

impl Default for Attributes {
    fn default() -> Self {
        Self::NONE
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum UnderlineStyle {
    #[default]
    None,
    Single,
    Double,
    Curly,
    Dotted,
    Dashed,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CellStyle {
    pub foreground: TerminalColor,
    pub background: TerminalColor,
    pub underline_color: TerminalColor,
    pub attributes: Attributes,
    pub underline: UnderlineStyle,
    pub link: u16,
}

impl Default for CellStyle {
    fn default() -> Self {
        Self {
            foreground: TerminalColor::DEFAULT,
            background: TerminalColor::DEFAULT,
            underline_color: TerminalColor::DEFAULT,
            attributes: Attributes::NONE,
            underline: UnderlineStyle::None,
            link: 0,
        }
    }
}

impl CellStyle {
    #[must_use]
    pub fn has(&self, attr: Attributes) -> bool {
        self.attributes.contains(attr)
    }
}

/// One terminal cell.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Cell {
    pub ch: char,
    pub style: CellStyle,
    pub combining: String,
}

impl Default for Cell {
    fn default() -> Self {
        Self {
            ch: ' ',
            style: CellStyle::default(),
            combining: String::new(),
        }
    }
}

impl Cell {
    #[must_use]
    pub fn blank(style: CellStyle) -> Self {
        Self {
            ch: ' ',
            style: CellStyle {
                foreground: TerminalColor::DEFAULT,
                background: style.background,
                underline_color: TerminalColor::DEFAULT,
                attributes: Attributes::NONE,
                underline: UnderlineStyle::None,
                link: 0,
            },
            combining: String::new(),
        }
    }

    #[must_use]
    pub fn is_blank(&self) -> bool {
        self.ch == ' '
            && self.combining.is_empty()
            && !self.style.has(Attributes::CONTINUATION)
            && !self.style.has(Attributes::WIDE)
    }
    #[must_use]
    pub fn is_continuation(&self) -> bool {
        self.style.has(Attributes::CONTINUATION)
    }
    #[must_use]
    pub fn is_wide(&self) -> bool {
        self.style.has(Attributes::WIDE)
    }
}

#[derive(Clone, Debug)]
pub struct Row {
    pub cells: Vec<Cell>,
    pub wrapped: bool,
    generation: u64,
}

impl PartialEq for Row {
    fn eq(&self, other: &Self) -> bool {
        self.cells == other.cells && self.wrapped == other.wrapped
    }
}

impl Eq for Row {}

impl Row {
    #[must_use]
    pub fn new(cols: usize, style: CellStyle) -> Self {
        Self {
            cells: vec![Cell::blank(style); cols],
            wrapped: false,
            generation: 0,
        }
    }

    /// Incremented whenever this row's cells or wrap flag change, so renderers and
    /// highlighters can skip untouched rows without scanning cells.
    #[must_use]
    pub const fn generation(&self) -> u64 {
        self.generation
    }

    /// Marks this row as mutated.
    pub fn touch(&mut self) {
        self.generation = self.generation.wrapping_add(1);
    }

    #[must_use]
    pub fn len(&self) -> usize {
        self.cells.len()
    }
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.cells.is_empty()
    }

    /// Make this the row [`Self::new`] gives.
    fn renew(&mut self, cols: usize, style: CellStyle) {
        self.cells.truncate(cols);
        self.cells.fill_with(|| Cell::blank(style));
        self.cells.resize_with(cols, || Cell::blank(style));
        self.wrapped = false;
        self.generation = 0;
    }

    pub fn clear(&mut self, style: CellStyle) {
        for c in &mut self.cells {
            *c = Cell::blank(style);
        }
        self.wrapped = false;
        self.touch();
    }

    pub fn fill(&mut self, from: usize, to: usize, style: CellStyle) {
        let to = to.min(self.cells.len());
        let from = from.min(to);
        if from >= to {
            return;
        }
        for c in &mut self.cells[from..to] {
            *c = Cell::blank(style);
        }
        self.touch();
    }

    #[must_use]
    pub fn text(&self) -> String {
        let mut out = String::new();
        let mut last = self.cells.len();
        while last > 0 {
            // As the C# row's `Text`: a blank is a space with no mark on it, whatever its colour (an erase that keeps
            // its background has not written anything)
            if self.cells[last - 1].is_blank() {
                last -= 1;
            } else {
                break;
            }
        }
        for c in &self.cells[..last] {
            if c.is_continuation() {
                continue;
            }
            out.push(c.ch);
            out.push_str(&c.combining);
        }
        out
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum MouseMode {
    #[default]
    None,
    X10,
    Presses,
    Drags,
    Motion,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct Modifiers(u8);
impl Modifiers {
    pub const NONE: Self = Self(0);
    pub const SHIFT: Self = Self(1);
    pub const ALT: Self = Self(2);
    pub const CONTROL: Self = Self(4);
    pub const SUPER: Self = Self(8);
    #[must_use]
    pub const fn contains(self, other: Self) -> bool {
        (self.0 & other.0) == other.0
    }
    #[must_use]
    pub const fn union(self, other: Self) -> Self {
        Self(self.0 | other.0)
    }
    #[must_use]
    pub const fn bits(self) -> u8 {
        self.0
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TerminalMarkKind {
    PromptStart,
    CommandStart,
    CommandExecuted,
    CommandFinished(Option<i32>),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TerminalMark {
    pub kind: TerminalMarkKind,
    pub row: usize,
    pub col: usize,
}

/// Something the program said that the grid doesn't keep, in the order it was said. Read with
/// [`Terminal::take_events`]; every one is stamped where the cursor was when its sequence ended, so a
/// consumer never needs a parser of its own to find them.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ScreenEvent {
    /// A BEL outside a string.
    Bell,
    /// An OSC 133 shell integration mark. `row` counts from the first row ever written, so it
    /// survives the scrollback being trimmed (see [`Terminal::stable_cursor_row`]).
    Mark {
        kind: TerminalMarkKind,
        row: u64,
        column: usize,
        alternate_screen: bool,
    },
    /// The folder the shell said it is in (OSC 7, or ConEmu's OSC 9;9).
    WorkingDirectory(String),
    /// What the program set the clipboard to (OSC 52). A request to read it is never answered.
    Clipboard(String),
    /// What a shell asked the program round the terminal for (OSC 1717).
    Request(String),
}

/// The colours a program that asks for them (vim and neovim ask for the background to know whether it is
/// dark) is told, as 8 bit channels. The pane hands over the ones it draws in with
/// [`Terminal::set_colors`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ScreenColors {
    pub foreground: [u8; 3],
    pub background: [u8; 3],
    pub cursor: [u8; 3],
    pub ansi: [[u8; 3]; 16],
}

impl Default for ScreenColors {
    fn default() -> Self {
        Self {
            foreground: [214, 222, 237],
            background: [14, 15, 20],
            cursor: [214, 222, 237],
            ansi: [
                [0, 0, 0],
                [204, 0, 0],
                [0, 204, 0],
                [204, 204, 0],
                [0, 0, 237],
                [204, 0, 204],
                [0, 204, 204],
                [230, 230, 230],
                [128, 128, 128],
                [255, 0, 0],
                [0, 255, 0],
                [255, 255, 0],
                [92, 92, 255],
                [255, 0, 255],
                [0, 255, 255],
                [255, 255, 255],
            ],
        }
    }
}

impl ScreenColors {
    /// One of the 256: the sixteen, then xterm's 6x6x6 cube and its grey ramp.
    #[must_use]
    pub fn indexed(&self, index: u8) -> [u8; 3] {
        match index {
            0..=15 => self.ansi[usize::from(index)],
            16..=231 => {
                let i = index - 16;
                let level = |n: u8| if n == 0 { 0 } else { 55 + n * 40 };
                [level(i / 36), level(i / 6 % 6), level(i % 6)]
            }
            _ => {
                let v = 8 + (index - 232) * 10;
                [v, v, v]
            }
        }
    }
}

/// The cluster being built at the cursor: the cell its first character is in, and what the next
/// character may still join (a zero width joiner's partner, the second half of a flag).
#[derive(Clone, Copy, Debug)]
struct Cluster {
    y: usize,
    x: usize,
    base: char,
    wide: bool,
    joiner: bool,
    half_flag: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Key {
    Up,
    Down,
    Left,
    Right,
    Home,
    End,
    PageUp,
    PageDown,
    Insert,
    Delete,
    Backspace,
    Tab,
    Enter,
    Escape,
    F(u8),
    Char(char),
}

#[derive(Clone, Debug, Default)]
struct VtParams {
    values: Vec<u16>,
    sub: Vec<bool>,
}

impl VtParams {
    fn clear(&mut self) {
        self.values.clear();
        self.sub.clear();
    }
    fn push(&mut self, value: u16, sub: bool) {
        if self.values.len() < 32 {
            self.values.push(value);
            self.sub.push(sub);
        }
    }
    fn get(&self, idx: usize) -> u16 {
        self.values.get(idx).copied().unwrap_or(0)
    }
    fn at(&self, idx: usize, default: u16) -> u16 {
        match self.values.get(idx).copied() {
            Some(0) | None => default,
            Some(v) => v,
        }
    }
    fn is_sub(&self, idx: usize) -> bool {
        self.sub.get(idx).copied().unwrap_or(false)
    }
    fn len(&self) -> usize {
        self.values.len()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ParserState {
    Ground,
    Escape,
    EscapeIntermediate,
    CsiEntry,
    CsiParam,
    CsiIntermediate,
    CsiIgnore,
    OscString,
    DcsEntry,
    DcsParam,
    DcsIntermediate,
    DcsPassthrough,
    DcsIgnore,
    SosPmApcString,
}

/// Events kept for whoever reads them, the oldest are dropped past this.
const MOST_EVENTS: usize = 8192;
/// Most a Sixel body may be, a 4096 by 4096 picture of mostly one colour fits.
const MOST_SIXEL_BODY: usize = 16 << 20;
/// Most an APC string is kept to, a graphics chunk is 4 KiB and a program that sends it whole stays well under.
const MOST_APC: usize = 8 << 20;
/// Shell marks kept in [`Terminal::marks`], the oldest quarter goes when it is passed.
const MOST_MARKS: usize = 20_000;

pub struct Terminal {
    cols: usize,
    rows: usize,
    main: Vec<Row>,
    alt: Vec<Row>,
    alt_active: bool,
    scrollback: Scrollback,
    max_scrollback: usize,
    rows_scrolled_off: u64,
    cursor_x: usize,
    cursor_y: usize,
    saved_main: SavedCursor,
    saved_alt: SavedCursor,
    style: CellStyle,
    cursor_visible: bool,
    pending_wrap: bool,
    autowrap: bool,
    origin_mode: bool,
    insert_mode: bool,
    reverse_video: bool,
    application_cursor_keys: bool,
    application_keypad: bool,
    bracketed_paste: bool,
    focus_events: bool,
    mouse_mode: MouseMode,
    mouse_sgr: bool,
    keyboard_flags: Vec<i32>,
    top_margin: usize,
    bottom_margin: usize,
    tab_stops: Vec<bool>,
    g0_line_drawing: bool,
    g1_line_drawing: bool,
    shift_out: bool,
    cursor_shape: u16,
    title: String,
    links: Vec<String>,
    marks: Vec<TerminalMark>,
    responses: String,
    events: VecDeque<ScreenEvent>,
    working_directory: Option<String>,
    synchronized_output: bool,
    trimmed_rows: u64,
    colors: ScreenColors,
    cluster: Option<Cluster>,
    // Inline graphics, a store a screen (the alternate one starts empty and ends with the screen)
    graphics: [graphics::InlineGraphics; 2],
    cell_pixels: (f32, f32),
    apc: Vec<u8>,
    apc_active: bool,
    apc_overflow: bool,
    dcs_overflow: bool,
    // parser
    state: ParserState,
    intermediates: [u8; 4],
    intermediate_len: usize,
    csi_prefix: u8,
    params: VtParams,
    osc: String,
    dcs: Vec<u8>,
    dcs_final: u8,
    string_escape: bool,
    utf8_pending: usize,
    utf8_accum: u32,
    utf8_min: u8,
    utf8_max: u8,
}

#[derive(Clone, Copy, Debug)]
struct SavedCursor {
    x: usize,
    y: usize,
    style: CellStyle,
    origin_mode: bool,
    pending_wrap: bool,
}

impl Default for SavedCursor {
    fn default() -> Self {
        Self {
            x: 0,
            y: 0,
            style: CellStyle::default(),
            origin_mode: false,
            pending_wrap: false,
        }
    }
}

impl Terminal {
    #[must_use]
    pub fn new(cols: usize, rows: usize) -> Self {
        let cols = cols.max(2);
        let rows = rows.max(1);
        let mut t = Self {
            cols,
            rows,
            main: new_grid(cols, rows),
            alt: new_grid(cols, rows),
            alt_active: false,
            scrollback: Scrollback::default(),
            max_scrollback: 10_000,
            rows_scrolled_off: 0,
            cursor_x: 0,
            cursor_y: 0,
            saved_main: SavedCursor::default(),
            saved_alt: SavedCursor::default(),
            style: CellStyle::default(),
            cursor_visible: true,
            pending_wrap: false,
            autowrap: true,
            origin_mode: false,
            insert_mode: false,
            reverse_video: false,
            application_cursor_keys: false,
            application_keypad: false,
            bracketed_paste: false,
            focus_events: false,
            mouse_mode: MouseMode::None,
            mouse_sgr: false,
            keyboard_flags: Vec::new(),
            top_margin: 0,
            bottom_margin: rows - 1,
            tab_stops: vec![false; cols],
            g0_line_drawing: false,
            g1_line_drawing: false,
            shift_out: false,
            cursor_shape: 0,
            title: String::new(),
            links: vec![String::new()],
            marks: Vec::new(),
            responses: String::new(),
            events: VecDeque::new(),
            working_directory: None,
            synchronized_output: false,
            trimmed_rows: 0,
            colors: ScreenColors::default(),
            cluster: None,
            graphics: [
                graphics::InlineGraphics::new(),
                graphics::InlineGraphics::new(),
            ],
            cell_pixels: (8.0, 16.0),
            apc: Vec::new(),
            apc_active: false,
            apc_overflow: false,
            dcs_overflow: false,
            state: ParserState::Ground,
            intermediates: [0; 4],
            intermediate_len: 0,
            csi_prefix: 0,
            params: VtParams::default(),
            osc: String::new(),
            dcs: Vec::new(),
            dcs_final: 0,
            string_escape: false,
            utf8_pending: 0,
            utf8_accum: 0,
            utf8_min: 0x80,
            utf8_max: 0xBF,
        };
        t.reset_tabs();
        t
    }

    #[must_use]
    pub fn cols(&self) -> usize {
        self.cols
    }
    #[must_use]
    pub fn rows(&self) -> usize {
        self.rows
    }
    #[must_use]
    pub fn cursor_x(&self) -> usize {
        self.cursor_x
    }
    #[must_use]
    pub fn cursor_y(&self) -> usize {
        self.cursor_y
    }
    #[must_use]
    pub fn cursor_visible(&self) -> bool {
        self.cursor_visible
    }
    #[must_use]
    pub fn style(&self) -> CellStyle {
        self.style
    }
    #[must_use]
    pub fn title(&self) -> &str {
        &self.title
    }
    #[must_use]
    pub fn alternate_screen(&self) -> bool {
        self.alt_active
    }
    #[must_use]
    pub fn application_cursor_keys(&self) -> bool {
        self.application_cursor_keys
    }
    #[must_use]
    pub fn bracketed_paste(&self) -> bool {
        self.bracketed_paste
    }
    #[must_use]
    pub fn mouse_mode(&self) -> MouseMode {
        self.mouse_mode
    }
    #[must_use]
    pub fn mouse_sgr(&self) -> bool {
        self.mouse_sgr
    }
    #[must_use]
    pub fn keyboard_flags(&self) -> i32 {
        self.keyboard_flags.last().copied().unwrap_or(0)
    }
    #[must_use]
    pub fn rows_scrolled_off(&self) -> u64 {
        self.rows_scrolled_off
    }
    #[must_use]
    pub fn scrollback(&self) -> &Scrollback {
        &self.scrollback
    }
    #[must_use]
    pub fn scrollback_len(&self) -> usize {
        self.scrollback.len()
    }
    #[must_use]
    pub fn grid(&self) -> &[Row] {
        if self.alt_active {
            &self.alt
        } else {
            &self.main
        }
    }
    #[must_use]
    pub fn grid_mut(&mut self) -> &mut [Row] {
        if self.alt_active {
            &mut self.alt
        } else {
            &mut self.main
        }
    }
    #[must_use]
    pub fn total_rows(&self) -> usize {
        self.scrollback.len() + self.rows
    }
    #[must_use]
    pub fn responses(&self) -> &str {
        &self.responses
    }
    pub fn take_responses(&mut self) -> String {
        std::mem::take(&mut self.responses)
    }
    #[must_use]
    pub fn focus_in_sequence(&self) -> Option<&'static str> {
        if self.focus_events {
            Some("\x1b[I")
        } else {
            None
        }
    }
    #[must_use]
    pub fn focus_out_sequence(&self) -> Option<&'static str> {
        if self.focus_events {
            Some("\x1b[O")
        } else {
            None
        }
    }
    #[must_use]
    pub fn links(&self) -> &[String] {
        &self.links
    }
    #[must_use]
    pub fn marks(&self) -> &[TerminalMark] {
        &self.marks
    }
    #[must_use]
    pub fn focus_events_enabled(&self) -> bool {
        self.focus_events
    }
    /// Whether the program asked for the screen reversed, light on dark swapped (DECSCNM).
    #[must_use]
    pub fn reverse_video(&self) -> bool {
        self.reverse_video
    }
    /// Whether the program wants a frame held whole until it says it is done (mode 2026).
    #[must_use]
    pub fn synchronized_output(&self) -> bool {
        self.synchronized_output
    }
    /// The cursor shape a program asked for with DECSCUSR: 0 and 1 a blinking block, 2 a block,
    /// 3 and 4 an underline, 5 and 6 a bar.
    #[must_use]
    pub fn cursor_shape(&self) -> u16 {
        self.cursor_shape
    }
    /// The folder the shell said it is in (OSC 7), `None` until it has.
    #[must_use]
    pub fn working_directory(&self) -> Option<&str> {
        self.working_directory.as_deref()
    }
    /// Rows the scrollback let go of, by its limit or by being cleared. Adding it to a row of the
    /// scrollback and grid gives that row's number counted from the first one ever written.
    #[must_use]
    pub fn trimmed_rows(&self) -> u64 {
        self.trimmed_rows
    }
    /// The pictures of the screen that is showing (Kitty and Sixel), and where they are.
    #[must_use]
    pub fn graphics(&self) -> &graphics::InlineGraphics {
        &self.graphics[usize::from(self.alt_active)]
    }

    /// The row, counted as placements count them, of the first row of the grid: what a placement's
    /// `row` less this is the grid row its top is on (negative, in the scrollback, when it is above).
    #[must_use]
    pub fn graphics_base_row(&self) -> u64 {
        if self.alt_active {
            0
        } else {
            self.scrollback.len() as u64 + self.trimmed_rows
        }
    }

    /// Tells the terminal how big a cell is in pixels, for how many rows a picture takes (where the
    /// cursor goes after it). The pane that paints it says; the default is a small cell.
    pub fn set_cell_pixels(&mut self, width: f32, height: f32) {
        if width >= 1.0 && height >= 1.0 {
            self.cell_pixels = (width, height);
        }
    }

    fn graphics_mut(&mut self) -> &mut graphics::InlineGraphics {
        &mut self.graphics[usize::from(self.alt_active)]
    }

    fn apc_byte(&mut self, b: u8) {
        if !self.apc_active || self.apc_overflow {
            return;
        }
        if b < 0x20 && b != b'\t' {
            return;
        }
        if self.apc.len() >= MOST_APC {
            self.apc_overflow = true;
            self.apc.clear();
            return;
        }
        self.apc.push(b);
    }

    // A Kitty graphics command, the only APC there is a meaning for
    fn end_apc(&mut self) {
        let body = std::mem::take(&mut self.apc);
        let overflow = std::mem::take(&mut self.apc_overflow);
        let active = std::mem::take(&mut self.apc_active);
        if !active || (body.first() != Some(&b'G') && !overflow) {
            return;
        }
        if overflow {
            let _ = write!(
                self.responses,
                "\x1b_G;ENOSPC: graphics command too long\x1b\\"
            );
            return;
        }
        let payload = String::from_utf8_lossy(&body[1..]).into_owned();
        let row = self.graphics_row();
        let column = self.cursor_x;
        let result = self.graphics_mut().process_kitty(&payload, column, row);
        if let Some(response) = &result.response {
            self.responses.push_str(response);
        }
        if let (Some(placement), true) = (result.placement, result.moves_cursor) {
            self.advance_past_graphic(&placement, true);
        }
    }

    fn place_sixel(&mut self, body: &[u8], background: i32) {
        let row = self.graphics_row();
        let column = self.cursor_x;
        let result = self
            .graphics_mut()
            .process_sixel(body, column, row, background, 0, 0);
        if let Some(placement) = result.placement {
            self.advance_past_graphic(&placement, false);
        }
    }

    // The row a picture put at the cursor goes by, as placements count
    fn graphics_row(&self) -> u64 {
        if self.alt_active {
            self.cursor_y as u64
        } else {
            self.stable_cursor_row()
        }
    }

    // The cursor goes below the picture: Kitty's to its last row and just past its right edge, a
    // Sixel's to the row after, where it started
    fn advance_past_graphic(&mut self, placement: &graphics::GraphicPlacement, kitty: bool) {
        let Some((width, height)) = self
            .graphics()
            .image(placement.image_id)
            .map(|i| (i.width, i.height))
        else {
            return;
        };
        let (columns, rows) = graphics::placement_extent(
            placement,
            width,
            height,
            self.cell_pixels.0,
            self.cell_pixels.1,
        );
        let lines = if kitty { rows.saturating_sub(1) } else { rows };
        for _ in 0..lines.min(self.rows * 2) {
            self.line_feed();
        }
        self.cursor_x = if kitty {
            (placement.column + columns).min(self.cols - 1)
        } else {
            placement.column.min(self.cols - 1)
        };
        self.pending_wrap = false;
    }

    // Pictures move with the text: a scroll of the whole main screen leaves their rows alone (the
    // text goes to the scrollback with them), any other moves the ones inside it, and one that
    // goes out of it goes
    fn scroll_graphics(&mut self, top: usize, bottom: usize, up: bool) {
        let index = usize::from(self.alt_active);
        if self.graphics[index].placement_count() == 0 {
            return;
        }
        let base = self.graphics_base_row();
        let whole_main = !self.alt_active && top == 0 && up;
        self.graphics[index].remap_placements(|placement| {
            let Some(visible) = placement.row.checked_sub(base) else {
                return Some(placement.row);
            };
            let visible = visible as usize;
            if whole_main {
                // Rows under the region stay where they are on the screen, which is one further down the count
                return Some(if visible > bottom {
                    placement.row + 1
                } else {
                    placement.row
                });
            }
            if visible < top || visible > bottom {
                return Some(placement.row);
            }
            if up {
                (visible > top).then(|| placement.row - 1)
            } else {
                (visible < bottom).then(|| placement.row + 1)
            }
        });
    }

    // An erase of the display takes the pictures in what it erases with it
    fn erase_graphics(&mut self, mode: i32) {
        let index = usize::from(self.alt_active);
        if self.graphics[index].placement_count() == 0 {
            return;
        }
        let base = self.graphics_base_row();
        let (cursor_x, cursor_y) = (self.cursor_x, self.cursor_y);
        self.graphics[index].remove_placements_where(|placement| {
            let Some(visible) = placement.row.checked_sub(base) else {
                return false;
            };
            let visible = visible as usize;
            match mode {
                0 => visible > cursor_y || (visible == cursor_y && placement.column >= cursor_x),
                1 => visible < cursor_y || (visible == cursor_y && placement.column <= cursor_x),
                2 => true,
                _ => false,
            }
        });
    }

    /// The row the cursor is on, counted from the first row ever written.
    #[must_use]
    pub fn stable_cursor_row(&self) -> u64 {
        self.scrollback.len() as u64 + self.cursor_y as u64 + self.trimmed_rows
    }
    /// What the program said that the grid doesn't keep, oldest first, taken once.
    pub fn take_events(&mut self) -> Vec<ScreenEvent> {
        self.events.drain(..).collect()
    }
    /// The colours a program that asks for them is told.
    #[must_use]
    pub fn colors(&self) -> &ScreenColors {
        &self.colors
    }
    pub fn set_colors(&mut self, colors: ScreenColors) {
        self.colors = colors;
    }

    fn emit(&mut self, event: ScreenEvent) {
        // A program that never lets anyone read can't grow this without end
        if self.events.len() >= MOST_EVENTS {
            self.events.pop_front();
        }
        self.events.push_back(event);
    }
    #[must_use]
    pub fn max_scrollback(&self) -> usize {
        self.max_scrollback
    }
    pub fn set_max_scrollback(&mut self, max: usize) {
        self.max_scrollback = max;
        self.trim_scrollback();
    }

    #[must_use]
    pub fn row_at(&self, index: usize) -> Option<&Row> {
        if index < self.scrollback.len() {
            self.scrollback.get(index)
        } else {
            self.grid().get(index - self.scrollback.len())
        }
    }

    /// [`Self::row_at`] for reading many rows: one out of the scrollback is made in `scratch`, and nothing of it
    /// is kept in the terminal.
    #[must_use]
    pub fn view_row<'a>(&'a self, index: usize, scratch: &'a mut Row) -> Option<&'a Row> {
        if index >= self.scrollback.len() {
            self.grid().get(index - self.scrollback.len())
        } else {
            self.scrollback.read(index, scratch);
            Some(scratch)
        }
    }

    /// Whether the line of a row goes on in the next one.
    #[must_use]
    pub fn row_wrapped(&self, index: usize) -> Option<bool> {
        if index < self.scrollback.len() {
            self.scrollback.wrapped(index)
        } else {
            let row = self.grid().get(index - self.scrollback.len())?;
            Some(row.wrapped)
        }
    }

    #[must_use]
    pub fn cell(&self, x: usize, y: usize) -> Option<&Cell> {
        self.grid().get(y).and_then(|r| r.cells.get(x))
    }

    fn current_grid(&mut self) -> &mut Vec<Row> {
        if self.alt_active {
            &mut self.alt
        } else {
            &mut self.main
        }
    }

    fn reset_tabs(&mut self) {
        self.tab_stops.fill(false);
        let mut i = 8usize;
        while i < self.cols {
            self.tab_stops[i] = true;
            i += 8;
        }
    }

    pub fn feed_str(&mut self, text: &str) {
        self.feed(text.as_bytes());
    }

    pub fn feed(&mut self, bytes: &[u8]) {
        for &b in bytes {
            self.feed_byte(b);
        }
    }

    fn feed_byte(&mut self, b: u8) {
        if self.utf8_pending > 0 {
            if b >= self.utf8_min && b <= self.utf8_max {
                self.utf8_accum = (self.utf8_accum << 6) | ((b & 0x3F) as u32);
                self.utf8_min = 0x80;
                self.utf8_max = 0xBF;
                self.utf8_pending -= 1;
                if self.utf8_pending == 0 {
                    let cp = self.utf8_accum;
                    self.emit_char(cp);
                }
                return;
            } else {
                // invalid continuation: emit replacement, reprocess b
                self.utf8_pending = 0;
                self.utf8_accum = 0;
                self.utf8_min = 0x80;
                self.utf8_max = 0xBF;
                self.emit_char(0xFFFD);
                // fall through to process b
            }
        }

        if self.string_escape {
            self.string_escape = false;
            self.finish_string();
            if b == 0x5C {
                return;
            }
            self.enter_state(ParserState::Escape);
            // process b in escape state below
        }

        if b == 0x9C && self.state != ParserState::Ground {
            self.finish_string();
            return;
        }

        // UTF-8 lead in ground/osc
        if b >= 0x80 && matches!(self.state, ParserState::Ground | ParserState::OscString) {
            if (0xC2..=0xDF).contains(&b) {
                self.utf8_accum = (b & 0x1F) as u32;
                self.utf8_pending = 1;
                self.utf8_min = 0x80;
                self.utf8_max = 0xBF;
            } else if b == 0xE0 {
                self.utf8_accum = 0;
                self.utf8_pending = 2;
                self.utf8_min = 0xA0;
                self.utf8_max = 0xBF;
            } else if (0xE1..=0xEC).contains(&b) || (0xEE..=0xEF).contains(&b) {
                self.utf8_accum = (b & 0x0F) as u32;
                self.utf8_pending = 2;
                self.utf8_min = 0x80;
                self.utf8_max = 0xBF;
            } else if b == 0xED {
                self.utf8_accum = (b & 0x0F) as u32;
                self.utf8_pending = 2;
                self.utf8_min = 0x80;
                self.utf8_max = 0x9F;
            } else if b == 0xF0 {
                self.utf8_accum = 0;
                self.utf8_pending = 3;
                self.utf8_min = 0x90;
                self.utf8_max = 0xBF;
            } else if (0xF1..=0xF3).contains(&b) {
                self.utf8_accum = (b & 0x07) as u32;
                self.utf8_pending = 3;
                self.utf8_min = 0x80;
                self.utf8_max = 0xBF;
            } else if b == 0xF4 {
                self.utf8_accum = (b & 0x07) as u32;
                self.utf8_pending = 3;
                self.utf8_min = 0x80;
                self.utf8_max = 0x8F;
            } else {
                self.emit_char(0xFFFD);
            }
            return;
        }

        match b {
            0x1B => {
                if matches!(
                    self.state,
                    ParserState::OscString
                        | ParserState::DcsEntry
                        | ParserState::DcsParam
                        | ParserState::DcsIntermediate
                        | ParserState::DcsPassthrough
                        | ParserState::DcsIgnore
                        | ParserState::SosPmApcString
                ) {
                    self.string_escape = true;
                    return;
                }
                self.enter_state(ParserState::Escape);
                return;
            }
            0x18 | 0x1A => {
                self.execute(b);
                self.enter_state(ParserState::Ground);
                return;
            }
            _ => {}
        }

        match self.state {
            ParserState::Ground => {
                if b < 0x20 || b == 0x7F {
                    self.execute(b);
                } else {
                    self.print_char(b as char);
                }
            }
            ParserState::Escape => self.handle_escape(b),
            ParserState::EscapeIntermediate => {
                if b < 0x20 {
                    self.execute(b);
                } else if b <= 0x2F {
                    self.collect_intermediate(b);
                } else if b != 0x7F {
                    self.dispatch_escape(b);
                }
            }
            ParserState::CsiEntry => self.handle_csi_entry(b),
            ParserState::CsiParam => self.handle_csi_param(b),
            ParserState::CsiIntermediate => {
                if b < 0x20 {
                    self.execute(b);
                } else if b <= 0x2F {
                    self.collect_intermediate(b);
                } else if b <= 0x3F {
                    self.state = ParserState::CsiIgnore;
                } else if b != 0x7F {
                    self.dispatch_csi(b);
                }
            }
            ParserState::CsiIgnore => {
                if b < 0x20 {
                    self.execute(b);
                } else if (0x40..=0x7E).contains(&b) {
                    self.state = ParserState::Ground;
                }
            }
            ParserState::OscString => {
                if b == 0x07 {
                    self.end_osc();
                } else if b >= 0x20 && self.osc.len() < 65536 {
                    self.osc.push(b as char);
                }
            }
            ParserState::DcsEntry => self.handle_dcs_entry(b),
            ParserState::DcsParam => self.handle_dcs_param(b),
            ParserState::DcsIntermediate => {
                if b < 0x20 || b == 0x7F {
                } else if b <= 0x2F {
                    self.collect_intermediate(b);
                } else if b <= 0x3F {
                    self.state = ParserState::DcsIgnore;
                } else {
                    self.dcs_final = b;
                    self.state = ParserState::DcsPassthrough;
                }
            }
            ParserState::DcsPassthrough => {
                if b != 0x7F {
                    // A Sixel picture is the one body that is allowed to be big
                    let most = if self.dcs_final == b'q' && self.intermediate_len == 0 {
                        MOST_SIXEL_BODY
                    } else {
                        1 << 20
                    };
                    if self.dcs.len() < most {
                        self.dcs.push(b);
                    } else {
                        self.dcs_overflow = true;
                    }
                }
            }
            ParserState::SosPmApcString => self.apc_byte(b),
            ParserState::DcsIgnore => {}
        }
    }

    fn emit_char(&mut self, cp: u32) {
        match self.state {
            ParserState::OscString => {
                if self.osc.len() < 65536 {
                    if let Some(ch) = char::from_u32(cp) {
                        self.osc.push(ch);
                    } else {
                        self.osc.push('\u{FFFD}');
                    }
                }
            }
            ParserState::DcsPassthrough => {}
            ParserState::SosPmApcString => {
                // Bytes of a character in a graphics payload can only spoil it, which is noticed there
                self.apc_byte(0xFF);
            }
            _ => {
                let ch = char::from_u32(cp).unwrap_or('\u{FFFD}');
                self.print_char(ch);
            }
        }
    }

    fn enter_state(&mut self, next: ParserState) {
        self.state = next;
        if matches!(
            next,
            ParserState::Escape
                | ParserState::CsiEntry
                | ParserState::DcsEntry
                | ParserState::OscString
                | ParserState::SosPmApcString
                | ParserState::Ground
        ) {
            self.params.clear();
            self.intermediate_len = 0;
            self.csi_prefix = 0;
            self.osc.clear();
            self.dcs.clear();
            self.apc.clear();
            self.apc_active = false;
            self.apc_overflow = false;
            self.dcs_overflow = false;
            self.string_escape = false;
            self.utf8_pending = 0;
            self.utf8_accum = 0;
            self.utf8_min = 0x80;
            self.utf8_max = 0xBF;
        }
    }

    fn finish_string(&mut self) {
        match self.state {
            ParserState::OscString => self.end_osc(),
            ParserState::DcsPassthrough => {
                self.end_dcs();
                self.enter_state(ParserState::Ground);
            }
            ParserState::SosPmApcString => {
                self.end_apc();
                self.enter_state(ParserState::Ground);
            }
            _ => self.enter_state(ParserState::Ground),
        }
    }

    fn collect_intermediate(&mut self, b: u8) {
        if self.intermediate_len < self.intermediates.len() {
            self.intermediates[self.intermediate_len] = b;
            self.intermediate_len += 1;
        }
    }

    fn handle_escape(&mut self, b: u8) {
        if b < 0x20 {
            self.execute(b);
            return;
        }
        if b <= 0x2F {
            self.collect_intermediate(b);
            self.state = ParserState::EscapeIntermediate;
            return;
        }
        match b {
            0x5B => self.enter_state(ParserState::CsiEntry),
            0x5D => self.enter_state(ParserState::OscString),
            0x50 => self.enter_state(ParserState::DcsEntry),
            0x58 | 0x5E | 0x5F => {
                self.enter_state(ParserState::SosPmApcString);
                // Only an APC says anything, SOS and PM are read past
                self.apc_active = b == 0x5F;
            }
            _ => {
                if b != 0x7F {
                    self.dispatch_escape(b);
                }
                self.state = ParserState::Ground;
            }
        }
    }

    fn handle_csi_entry(&mut self, b: u8) {
        if b < 0x20 {
            self.execute(b);
            return;
        }
        if b <= 0x2F {
            self.collect_intermediate(b);
            self.state = ParserState::CsiIntermediate;
            return;
        }
        if b <= 0x39 {
            self.params.push((b - b'0') as u16, false);
            self.state = ParserState::CsiParam;
            return;
        }
        if b == 0x3A {
            self.params.push(0, true);
            self.state = ParserState::CsiParam;
            return;
        }
        if b == 0x3B {
            self.params.push(0, false);
            self.params.push(0, false);
            self.state = ParserState::CsiParam;
            return;
        }
        if b <= 0x3F {
            self.csi_prefix = b;
            self.state = ParserState::CsiParam;
            return;
        }
        if b == 0x7F {
            return;
        }
        self.dispatch_csi(b);
    }

    fn handle_csi_param(&mut self, b: u8) {
        if b < 0x20 {
            self.execute(b);
            return;
        }
        if b <= 0x2F {
            self.collect_intermediate(b);
            self.state = ParserState::CsiIntermediate;
            return;
        }
        if b <= 0x39 {
            if self.params.len() == 0 {
                self.params.push(0, false);
            }
            let last = self.params.len() - 1;
            let v = self.params.values[last]
                .saturating_mul(10)
                .saturating_add((b - b'0') as u16);
            self.params.values[last] = v.min(65535);
            return;
        }
        if b == 0x3A {
            self.params.push(0, true);
            return;
        }
        if b == 0x3B {
            if self.params.len() == 0 {
                self.params.push(0, false);
            }
            self.params.push(0, false);
            return;
        }
        if b <= 0x3F {
            self.state = ParserState::CsiIgnore;
            return;
        }
        if b == 0x7F {
            return;
        }
        self.dispatch_csi(b);
    }

    fn handle_dcs_entry(&mut self, b: u8) {
        if b < 0x20 || b == 0x7F {
            return;
        }
        if b <= 0x2F {
            self.collect_intermediate(b);
            self.state = ParserState::DcsIntermediate;
            return;
        }
        if b <= 0x39 {
            self.params.push((b - b'0') as u16, false);
            self.state = ParserState::DcsParam;
            return;
        }
        if b == 0x3A {
            self.params.push(0, true);
            self.state = ParserState::DcsParam;
            return;
        }
        if b == 0x3B {
            self.params.push(0, false);
            self.params.push(0, false);
            self.state = ParserState::DcsParam;
            return;
        }
        if b <= 0x3F {
            self.csi_prefix = b;
            self.state = ParserState::DcsParam;
            return;
        }
        self.dcs_final = b;
        self.state = ParserState::DcsPassthrough;
    }

    fn handle_dcs_param(&mut self, b: u8) {
        if b < 0x20 || b == 0x7F {
            return;
        }
        if b <= 0x2F {
            self.collect_intermediate(b);
            self.state = ParserState::DcsIntermediate;
            return;
        }
        if b <= 0x39 {
            if self.params.len() == 0 {
                self.params.push(0, false);
            }
            let last = self.params.len() - 1;
            let v = self.params.values[last]
                .saturating_mul(10)
                .saturating_add((b - b'0') as u16);
            self.params.values[last] = v.min(65535);
            return;
        }
        if b == 0x3A {
            self.params.push(0, true);
            return;
        }
        if b == 0x3B {
            if self.params.len() == 0 {
                self.params.push(0, false);
            }
            self.params.push(0, false);
            return;
        }
        if b <= 0x3F {
            self.state = ParserState::DcsIgnore;
            return;
        }
        self.dcs_final = b;
        self.state = ParserState::DcsPassthrough;
    }

    fn dispatch_escape(&mut self, final_byte: u8) {
        self.cluster = None;
        if self.intermediate_len == 1
            && (self.intermediates[0] == b'(' || self.intermediates[0] == b')')
        {
            let graphics = final_byte == b'0';
            if self.intermediates[0] == b'(' {
                self.g0_line_drawing = graphics;
            } else {
                self.g1_line_drawing = graphics;
            }
            self.state = ParserState::Ground;
            return;
        }
        if self.intermediate_len == 1 && self.intermediates[0] == b'#' && final_byte == b'8' {
            // DECALN
            let style = CellStyle::default();
            for y in 0..self.rows {
                let row = &mut self.current_grid()[y];
                for c in &mut row.cells {
                    *c = Cell {
                        ch: 'E',
                        style,
                        combining: String::new(),
                    };
                }
                row.touch();
            }
            self.state = ParserState::Ground;
            return;
        }
        if self.intermediate_len > 0 {
            self.state = ParserState::Ground;
            return;
        }
        match final_byte as char {
            '7' => self.save_cursor(),
            '8' => self.restore_cursor(),
            'D' => self.line_feed(),
            'E' => {
                self.cursor_x = 0;
                self.line_feed();
            }
            'H' => {
                if self.cursor_x < self.tab_stops.len() {
                    self.tab_stops[self.cursor_x] = true;
                }
            }
            'M' => self.reverse_line_feed(),
            '=' => self.application_keypad = true,
            '>' => self.application_keypad = false,
            'c' => self.reset(),
            _ => {}
        }
        self.state = ParserState::Ground;
    }

    fn dispatch_csi(&mut self, final_byte: u8) {
        // The numbers are lent out for the call: nothing it does reads them off the parser.
        let params = std::mem::take(&mut self.params);
        self.run_csi(final_byte, &params);
        self.params = params;
    }

    fn run_csi(&mut self, final_byte: u8, params: &VtParams) {
        self.cluster = None;
        let prefix = self.csi_prefix;
        let final_ch = final_byte as char;
        let held = self.intermediates;
        let intermediates = &held[..self.intermediate_len];
        self.state = ParserState::Ground;

        if prefix == b'?' {
            match final_ch {
                'h' => {
                    let n = if params.len() == 0 { 1 } else { params.len() };
                    for i in 0..n {
                        self.set_private_mode(params.get(i) as i32, true);
                    }
                }
                'l' => {
                    let n = if params.len() == 0 { 1 } else { params.len() };
                    for i in 0..n {
                        self.set_private_mode(params.get(i) as i32, false);
                    }
                }
                'u' => {
                    self.responses
                        .push_str(&vt_queries::kitty_keyboard_query_reply(self.keyboard_flags()));
                }
                'p' if intermediates == [b'$'] => {
                    let m = params.get(0) as i32;
                    let state = self.private_mode_state(m) as u8;
                    self.responses
                        .push_str(&vt_queries::decrqm_private_reply(m, state));
                }
                'n' if params.get(0) == 6 => {
                    self.responses
                        .push_str(&vt_queries::cpr_reply(self.cursor_y, self.cursor_x, true));
                }
                _ => {}
            }
            return;
        }
        if prefix == b'>' {
            match final_ch {
                'u' => {
                    self.keyboard_flags.push(params.get(0) as i32);
                }
                'c' => {
                    self.responses.push_str(vt_queries::da2_reply());
                }
                'q' => {
                    self.responses.push_str(vt_queries::xtversion_reply());
                }
                _ => {}
            }
            return;
        }
        if prefix == b'=' && final_ch == 'u' {
            // Set the flags of the kitty keyboard protocol: 1 sets them, 2 adds, 3 takes away
            let flags = i32::from(params.get(0));
            let current = self.keyboard_flags.pop().unwrap_or(0);
            self.keyboard_flags.push(match params.at(1, 1) {
                2 => current | flags,
                3 => current & !flags,
                _ => flags,
            });
            return;
        }
        if prefix == b'<' && final_ch == 'u' {
            let count = params.at(0, 1) as usize;
            for _ in 0..count {
                if self.keyboard_flags.pop().is_none() {
                    break;
                }
            }
            return;
        }
        if prefix != 0 {
            return;
        }

        if intermediates == [b'$'] && final_ch == 'p' {
            let mode = params.get(0);
            let state = match mode {
                4 => {
                    if self.insert_mode {
                        1
                    } else {
                        2
                    }
                }
                20 => 2,
                _ => 0,
            };
            self.responses
                .push_str(&vt_queries::decrqm_ansi_reply(mode, state as u8));
            return;
        }
        if intermediates == [b' '] && final_ch == 'q' {
            self.cursor_shape = params.get(0);
            return;
        }
        if !intermediates.is_empty() {
            return;
        }

        let n = params.at(0, 1) as usize;
        match final_ch {
            '@' => self.insert_cells(n),
            'A' => self.move_cursor(self.cursor_x as isize, self.cursor_y as isize - n as isize),
            'B' => self.move_cursor(self.cursor_x as isize, self.cursor_y as isize + n as isize),
            'C' => self.move_cursor(self.cursor_x as isize + n as isize, self.cursor_y as isize),
            'D' => self.move_cursor(self.cursor_x as isize - n as isize, self.cursor_y as isize),
            'E' => self.move_cursor(0, self.cursor_y as isize + n as isize),
            'F' => self.move_cursor(0, self.cursor_y as isize - n as isize),
            'G' | '`' => self.move_cursor(params.at(0, 1) as isize - 1, self.cursor_y as isize),
            'H' | 'f' => self
                .move_cursor_absolute(params.at(1, 1) as isize - 1, params.at(0, 1) as isize - 1),
            'I' => {
                for _ in 0..n {
                    self.tab();
                }
            }
            'J' => self.erase_in_display(params.get(0) as i32),
            'K' => self.erase_in_line(params.get(0) as i32),
            'L' => {
                if self.in_region() {
                    let y = self.cursor_y;
                    let b = self.bottom_margin;
                    self.scroll_down(n, y, b);
                    self.cursor_x = 0;
                }
            }
            'M' => {
                if self.in_region() {
                    let y = self.cursor_y;
                    let b = self.bottom_margin;
                    self.scroll_up(n, y, b);
                    self.cursor_x = 0;
                }
            }
            'P' => self.delete_cells(n),
            'S' => {
                let t = self.top_margin;
                let b = self.bottom_margin;
                self.scroll_up(n, t, b);
            }
            'T' => {
                let t = self.top_margin;
                let b = self.bottom_margin;
                self.scroll_down(n, t, b);
            }
            'X' => {
                self.erase_range(self.cursor_y, self.cursor_x, self.cursor_x + n);
                self.pending_wrap = false;
            }
            'Z' => {
                for _ in 0..n {
                    self.back_tab();
                }
            }
            'c' => {
                self.responses.push_str(vt_queries::da1_reply());
            }
            'd' => self.move_cursor_absolute(self.cursor_x as isize, params.at(0, 1) as isize - 1),
            'g' => {
                if params.get(0) == 3 {
                    self.tab_stops.fill(false);
                } else if self.cursor_x < self.tab_stops.len() {
                    self.tab_stops[self.cursor_x] = false;
                }
            }
            'h' => {
                for i in 0..params.len() {
                    if params.get(i) == 4 {
                        self.insert_mode = true;
                    }
                }
            }
            'l' => {
                for i in 0..params.len() {
                    if params.get(i) == 4 {
                        self.insert_mode = false;
                    }
                }
            }
            'm' => self.set_graphics(&params),
            'n' => {
                if params.get(0) == 5 {
                    self.responses.push_str(vt_queries::dsr_status_reply());
                } else if params.get(0) == 6 {
                    let y = if self.origin_mode {
                        self.cursor_y - self.top_margin
                    } else {
                        self.cursor_y
                    };
                    self.responses
                        .push_str(&vt_queries::cpr_reply(y, self.cursor_x, false));
                }
            }
            'r' => {
                let top = (params.at(0, 1) as usize)
                    .saturating_sub(1)
                    .min(self.rows - 1);
                let bottom = (params.at(1, self.rows as u16) as usize)
                    .saturating_sub(1)
                    .min(self.rows - 1);
                if bottom <= top {
                    self.top_margin = 0;
                    self.bottom_margin = self.rows - 1;
                } else {
                    self.top_margin = top;
                    self.bottom_margin = bottom;
                }
                self.move_cursor_absolute(0, 0);
            }
            's' => self.save_cursor(),
            'u' => self.restore_cursor(),
            _ => {}
        }
    }

    fn execute(&mut self, control: u8) {
        self.cluster = None;
        match control {
            0x07 => self.emit(ScreenEvent::Bell),
            0x08 => {
                if self.cursor_x > 0 {
                    self.cursor_x -= 1;
                }
                self.pending_wrap = false;
            }
            0x09 => self.tab(),
            0x0A | 0x0B | 0x0C => self.line_feed(),
            0x0D => {
                self.cursor_x = 0;
                self.pending_wrap = false;
            }
            0x0E => self.shift_out = true,
            0x0F => self.shift_out = false,
            _ => {}
        }
    }

    fn print_char(&mut self, ch: char) {
        let mut cp = ch as u32;
        if (self.shift_out && self.g1_line_drawing) || (!self.shift_out && self.g0_line_drawing) {
            if (0x60..=0x7E).contains(&cp) {
                let idx = (cp - 0x60) as usize;
                const LINE_DRAWING: [u32; 32] = [
                    0x25C6, 0x2592, 0x2409, 0x240C, 0x240D, 0x240A, 0x00B0, 0x00B1, 0x2424, 0x240B,
                    0x2518, 0x2510, 0x250C, 0x2514, 0x253C, 0x23BA, 0x23BB, 0x2500, 0x23BC, 0x23BD,
                    0x251C, 0x2524, 0x2534, 0x252C, 0x2502, 0x2264, 0x2265, 0x03C0, 0x2260, 0x00A3,
                    0x00B7, 0x0020,
                ];
                cp = LINE_DRAWING[idx];
            }
        }
        let ch = char::from_u32(cp).unwrap_or('\u{FFFD}');
        if self.cluster.is_some() && self.join_cluster(ch) {
            return;
        }
        let width = char_width(ch);
        if width == 0 {
            // combining mark
            let mut x = if self.pending_wrap {
                self.cursor_x
            } else {
                self.cursor_x.saturating_sub(1)
            };
            if x >= self.cols {
                x = self.cols.saturating_sub(1);
            }
            let y = self.cursor_y.min(self.rows - 1);
            if self.grid()[y].cells[x].is_continuation() && x > 0 {
                x -= 1;
            }
            let row = &mut self.current_grid()[y];
            row.cells[x].combining.push(ch);
            row.touch();
            return;
        }

        if self.pending_wrap {
            if self.autowrap {
                let y = self.cursor_y;
                let row = &mut self.current_grid()[y];
                if !row.wrapped {
                    row.wrapped = true;
                    row.touch();
                }
                self.cursor_x = 0;
                self.line_feed();
            } else {
                self.cursor_x = self.cols - 1;
            }
            self.pending_wrap = false;
        }

        if width == 2 && self.cursor_x == self.cols - 1 {
            // wide char doesn't fit at last column
            let y = self.cursor_y;
            let x = self.cursor_x;
            self.clear_wide_at(y, x);
            let style = self.style;
            let autowrap = self.autowrap;
            let row = &mut self.current_grid()[y];
            row.cells[x] = Cell::blank(style);
            row.wrapped = autowrap;
            row.touch();
            if autowrap {
                self.cursor_x = 0;
                self.line_feed();
            } else {
                self.cursor_x = self.cols.saturating_sub(2);
            }
        }

        let y = self.cursor_y;
        let x = self.cursor_x;
        if self.insert_mode {
            self.break_wide_at(y, x);
            let cols = self.cols;
            let style = self.style;
            let row = &mut self.current_grid()[y];
            let mut c = cols.saturating_sub(1);
            while c >= x + width {
                row.cells[c] = row.cells[c - width].clone();
                if c == x + width {
                    break;
                }
                c -= 1;
            }
            // fix tail wide split
            if cols > 0 {
                let last = cols - 1;
                if row.cells[last].is_wide() {
                    row.cells[last] = Cell::blank(style);
                }
            }
        }

        self.clear_wide_at(y, x);
        if width == 2 {
            self.clear_wide_at(y, x + 1);
        }

        let style = self.style;
        {
            let row = &mut self.current_grid()[y];
            let mut cell_style = style;
            if width == 2 {
                cell_style.attributes = cell_style.attributes.union(Attributes::WIDE);
            }
            row.cells[x] = Cell {
                ch,
                style: cell_style,
                combining: String::new(),
            };
            if width == 2 && x + 1 < row.cells.len() {
                let mut cont_style = style;
                cont_style.attributes = cont_style.attributes.union(Attributes::CONTINUATION);
                row.cells[x + 1] = Cell {
                    ch: ' ',
                    style: cont_style,
                    combining: String::new(),
                };
            }
            row.touch();
        }

        self.cluster = Some(Cluster {
            y,
            x,
            base: ch,
            wide: width == 2,
            joiner: false,
            half_flag: is_regional_indicator(ch),
        });
        self.cursor_x += width;
        if self.cursor_x >= self.cols {
            self.cursor_x = self.cols - 1;
            self.pending_wrap = true;
        }
    }

    /// Whether `ch` goes into the cell the last character was put in, as one cluster with it: what a
    /// zero width joiner joins, a skin tone, the tag characters of a flag of a region, the second half
    /// of a flag, and the variation selector that makes a symbol an emoji, which takes two cells.
    fn join_cluster(&mut self, ch: char) -> bool {
        let Some(mut cluster) = self.cluster else {
            return false;
        };
        let cp = ch as u32;
        let joins = match cp {
            0x200D => {
                cluster.joiner = true;
                true
            }
            0xFE0F => {
                self.widen_cluster(&mut cluster);
                true
            }
            0x1F3FB..=0x1F3FF | 0xE0020..=0xE007F => is_pictographic(cluster.base),
            _ if cluster.joiner && is_pictographic(ch) => {
                cluster.joiner = false;
                true
            }
            _ if cluster.half_flag && is_regional_indicator(ch) => {
                cluster.half_flag = false;
                true
            }
            _ => false,
        };
        if !joins {
            return false;
        }
        let rows = self.rows;
        if cluster.y < rows {
            let row = &mut self.current_grid()[cluster.y];
            if let Some(cell) = row.cells.get_mut(cluster.x) {
                cell.combining.push(ch);
                row.touch();
            }
        }
        self.cluster = Some(cluster);
        true
    }

    /// An emoji variation selector after a narrow symbol makes it a wide one, when the cell after it
    /// is the cursor's and still on the row.
    fn widen_cluster(&mut self, cluster: &mut Cluster) {
        let (y, x) = (cluster.y, cluster.x);
        if cluster.wide
            || !is_pictographic(cluster.base)
            || self.pending_wrap
            || self.cursor_y != y
            || self.cursor_x != x + 1
            || x + 1 >= self.cols
        {
            return;
        }
        self.clear_wide_at(y, x + 1);
        let row = &mut self.current_grid()[y];
        let mut style = row.cells[x].style;
        style.attributes = style.attributes.union(Attributes::WIDE);
        row.cells[x].style = style;
        style.attributes = style
            .attributes
            .without(Attributes::WIDE)
            .union(Attributes::CONTINUATION);
        row.cells[x + 1] = Cell {
            ch: ' ',
            style,
            combining: String::new(),
        };
        row.touch();
        cluster.wide = true;
        self.cursor_x += 1;
        if self.cursor_x >= self.cols {
            self.cursor_x = self.cols - 1;
            self.pending_wrap = true;
        }
    }

    fn clear_wide_at(&mut self, y: usize, x: usize) {
        if y >= self.rows || x >= self.cols {
            return;
        }
        let row = &mut self.current_grid()[y];
        let mut changed = false;
        if row.cells[x].is_continuation() && x > 0 {
            let style = row.cells[x - 1].style;
            row.cells[x - 1] = Cell::blank(style);
            changed = true;
        }
        if row.cells[x].is_wide() && x + 1 < row.cells.len() {
            let style = row.cells[x + 1].style;
            row.cells[x + 1] = Cell::blank(style);
            changed = true;
        }
        if changed {
            row.touch();
        }
    }

    fn break_wide_at(&mut self, y: usize, x: usize) {
        if y >= self.rows || x == 0 || x >= self.cols {
            return;
        }
        let row = &mut self.current_grid()[y];
        if row.cells[x].is_continuation() {
            let s0 = row.cells[x - 1].style;
            let s1 = row.cells[x].style;
            row.cells[x - 1] = Cell::blank(s0);
            row.cells[x] = Cell::blank(s1);
            row.touch();
        }
    }

    fn line_feed(&mut self) {
        self.pending_wrap = false;
        if self.cursor_y == self.bottom_margin {
            let top = self.top_margin;
            let bottom = self.bottom_margin;
            self.scroll_up(1, top, bottom);
        } else if self.cursor_y + 1 < self.rows {
            self.cursor_y += 1;
        }
    }

    fn reverse_line_feed(&mut self) {
        self.pending_wrap = false;
        if self.cursor_y == self.top_margin {
            let top = self.top_margin;
            let bottom = self.bottom_margin;
            self.scroll_down(1, top, bottom);
        } else if self.cursor_y > 0 {
            self.cursor_y -= 1;
        }
    }

    fn tab(&mut self) {
        self.pending_wrap = false;
        let mut x = self.cursor_x + 1;
        while x < self.cols.saturating_sub(1) && !self.tab_stops.get(x).copied().unwrap_or(false) {
            x += 1;
        }
        self.cursor_x = x.min(self.cols - 1);
    }

    fn back_tab(&mut self) {
        let mut x = self.cursor_x.saturating_sub(1);
        while x > 0 && !self.tab_stops.get(x).copied().unwrap_or(false) {
            x -= 1;
        }
        self.cursor_x = x;
    }

    fn in_region(&self) -> bool {
        self.cursor_y >= self.top_margin && self.cursor_y <= self.bottom_margin
    }

    fn scroll_up(&mut self, count: usize, top: usize, bottom: usize) {
        let count = count.min(bottom.saturating_sub(top) + 1);
        for _ in 0..count {
            self.scroll_graphics(top, bottom, true);
            if !self.alt_active && top == 0 {
                self.scrollback.push(&self.main[0]);
                self.rows_scrolled_off += 1;
                let (cols, style) = (self.cols, self.style);
                self.main[..=bottom].rotate_left(1);
                self.main[bottom].renew(cols, style);
                self.trim_scrollback();
            } else {
                let (cols, style) = (self.cols, self.style);
                let grid = self.current_grid();
                grid[top..=bottom].rotate_left(1);
                grid[bottom].renew(cols, style);
            }
        }
    }

    fn scroll_down(&mut self, count: usize, top: usize, bottom: usize) {
        let count = count.min(bottom.saturating_sub(top) + 1);
        for _ in 0..count {
            self.scroll_graphics(top, bottom, false);
            let (cols, style) = (self.cols, self.style);
            let grid = self.current_grid();
            grid[top..=bottom].rotate_right(1);
            grid[top].renew(cols, style);
        }
    }

    fn trim_scrollback(&mut self) {
        let before = self.trimmed_rows;
        while self.scrollback.len() > self.max_scrollback {
            self.scrollback.drop_first();
            self.trimmed_rows += 1;
        }
        if self.trimmed_rows != before {
            self.graphics[0].forget_rows_before(self.trimmed_rows);
        }
    }

    fn move_cursor(&mut self, x: isize, y: isize) {
        self.pending_wrap = false;
        let min_y = if self.origin_mode {
            self.top_margin as isize
        } else {
            0
        };
        let max_y = if self.origin_mode {
            self.bottom_margin as isize
        } else {
            self.rows as isize - 1
        };
        self.cursor_x = x.clamp(0, self.cols as isize - 1) as usize;
        self.cursor_y = y.clamp(min_y, max_y) as usize;
    }

    fn move_cursor_absolute(&mut self, x: isize, y: isize) {
        self.pending_wrap = false;
        let mut yy = y;
        if self.origin_mode {
            yy += self.top_margin as isize;
        }
        let min_y = if self.origin_mode {
            self.top_margin as isize
        } else {
            0
        };
        let max_y = if self.origin_mode {
            self.bottom_margin as isize
        } else {
            self.rows as isize - 1
        };
        self.cursor_x = x.clamp(0, self.cols as isize - 1) as usize;
        self.cursor_y = yy.clamp(min_y, max_y) as usize;
    }

    fn erase_range(&mut self, y: usize, from: usize, to: usize) {
        if y >= self.rows {
            return;
        }
        let from = from.min(self.cols);
        let to = to.min(self.cols);
        if from >= to {
            return;
        }
        self.break_wide_at(y, from);
        self.break_wide_at(y, to);
        let style = self.style;
        let row = &mut self.current_grid()[y];
        for c in from..to {
            row.cells[c] = Cell::blank(style);
        }
        row.touch();
    }

    fn erase_in_line(&mut self, mode: i32) {
        // Leave pending_wrap intact: an erase does not move the cursor, and ConPTY relies on
        // the pending wrap surviving EL after drawing a full row (matches C# TerminalScreen).
        let y = self.cursor_y;
        match mode {
            0 => {
                self.erase_range(y, self.cursor_x, self.cols);
                let row = &mut self.current_grid()[y];
                if row.wrapped {
                    row.wrapped = false;
                    row.touch();
                }
            }
            1 => {
                let x = self.cursor_x;
                self.erase_range(y, 0, x + 1);
            }
            2 => {
                self.erase_range(y, 0, self.cols);
                let row = &mut self.current_grid()[y];
                if row.wrapped {
                    row.wrapped = false;
                    row.touch();
                }
            }
            _ => {}
        }
    }

    fn erase_in_display(&mut self, mode: i32) {
        match mode {
            0 => {
                self.erase_in_line(0);
                for y in (self.cursor_y + 1)..self.rows {
                    let style = self.style;
                    let row = &mut self.current_grid()[y];
                    for c in &mut row.cells {
                        *c = Cell::blank(style);
                    }
                    row.wrapped = false;
                    row.touch();
                }
            }
            1 => {
                for y in 0..self.cursor_y {
                    let style = self.style;
                    let row = &mut self.current_grid()[y];
                    for c in &mut row.cells {
                        *c = Cell::blank(style);
                    }
                    row.wrapped = false;
                    row.touch();
                }
                self.erase_in_line(1);
            }
            2 => {
                let style = self.style;
                for y in 0..self.rows {
                    let row = &mut self.current_grid()[y];
                    for c in &mut row.cells {
                        *c = Cell::blank(style);
                    }
                    row.wrapped = false;
                    row.touch();
                }
            }
            3 => {
                if !self.alt_active {
                    self.trimmed_rows += self.scrollback.len() as u64;
                    self.scrollback.clear();
                    self.graphics[0].forget_rows_before(self.trimmed_rows);
                }
            }
            _ => {}
        }
        self.erase_graphics(mode);
        self.pending_wrap = false;
    }

    fn insert_cells(&mut self, count: usize) {
        let y = self.cursor_y;
        let x = self.cursor_x;
        let count = count.min(self.cols.saturating_sub(x));
        if count == 0 {
            self.pending_wrap = false;
            return;
        }
        self.break_wide_at(y, x);
        let cols = self.cols;
        let style = self.style;
        let row = &mut self.current_grid()[y];
        let mut c = cols - 1;
        while c >= x + count {
            row.cells[c] = row.cells[c - count].clone();
            if c == x + count {
                break;
            }
            c -= 1;
        }
        for i in x..(x + count) {
            row.cells[i] = Cell::blank(style);
        }
        if row.cells[cols - 1].is_wide() {
            row.cells[cols - 1] = Cell::blank(style);
        }
        row.touch();
        self.pending_wrap = false;
    }

    fn delete_cells(&mut self, count: usize) {
        let y = self.cursor_y;
        let x = self.cursor_x;
        let count = count.min(self.cols.saturating_sub(x));
        if count == 0 {
            self.pending_wrap = false;
            return;
        }
        self.break_wide_at(y, x);
        self.break_wide_at(y, x + count);
        let cols = self.cols;
        let style = self.style;
        let row = &mut self.current_grid()[y];
        for c in x..(cols - count) {
            row.cells[c] = row.cells[c + count].clone();
        }
        for c in (cols - count)..cols {
            row.cells[c] = Cell::blank(style);
        }
        row.touch();
        self.pending_wrap = false;
    }

    fn save_cursor(&mut self) {
        let s = SavedCursor {
            x: self.cursor_x,
            y: self.cursor_y,
            style: self.style,
            origin_mode: self.origin_mode,
            pending_wrap: self.pending_wrap,
        };
        if self.alt_active {
            self.saved_alt = s;
        } else {
            self.saved_main = s;
        }
    }

    fn restore_cursor(&mut self) {
        let s = if self.alt_active {
            self.saved_alt
        } else {
            self.saved_main
        };
        self.cursor_x = s.x.min(self.cols - 1);
        self.cursor_y = s.y.min(self.rows - 1);
        self.style = s.style;
        self.origin_mode = s.origin_mode;
        self.pending_wrap = s.pending_wrap;
    }

    fn reset(&mut self) {
        let cols = self.cols;
        let rows = self.rows;
        let max = self.max_scrollback;
        let scrolled = self.rows_scrolled_off;
        let trimmed = self.trimmed_rows;
        let scrollback = std::mem::take(&mut self.scrollback);
        let events = std::mem::take(&mut self.events);
        let links = std::mem::take(&mut self.links);
        let responses = std::mem::take(&mut self.responses);
        let colors = self.colors;
        let directory = self.working_directory.take();
        *self = Self::new(cols, rows);
        self.max_scrollback = max;
        self.rows_scrolled_off = scrolled;
        self.trimmed_rows = trimmed;
        self.scrollback = scrollback;
        // What the scrollback still shows keeps its links, and what was said but not yet read is still owed
        self.events = events;
        self.links = links;
        self.responses = responses;
        self.colors = colors;
        self.working_directory = directory;
    }

    fn set_private_mode(&mut self, mode: i32, on: bool) {
        match mode {
            1 => self.application_cursor_keys = on,
            5 => self.reverse_video = on,
            6 => {
                self.origin_mode = on;
                self.move_cursor_absolute(0, 0);
            }
            7 => self.autowrap = on,
            25 => self.cursor_visible = on,
            9 => self.mouse_mode = if on { MouseMode::X10 } else { MouseMode::None },
            1000 => {
                self.mouse_mode = if on {
                    MouseMode::Presses
                } else {
                    MouseMode::None
                }
            }
            1002 => {
                self.mouse_mode = if on {
                    MouseMode::Drags
                } else {
                    MouseMode::None
                }
            }
            1003 => {
                self.mouse_mode = if on {
                    MouseMode::Motion
                } else {
                    MouseMode::None
                }
            }
            1004 => self.focus_events = on,
            1006 => self.mouse_sgr = on,
            47 => self.switch_screen(on, false, false),
            1047 => self.switch_screen(on, false, true),
            1048 => {
                if on {
                    self.save_cursor();
                } else {
                    self.restore_cursor();
                }
            }
            1049 => self.switch_screen(on, true, true),
            2004 => self.bracketed_paste = on,
            2026 => self.synchronized_output = on,
            _ => {}
        }
    }

    fn private_mode_state(&self, mode: i32) -> i32 {
        match mode {
            1 => {
                if self.application_cursor_keys {
                    1
                } else {
                    2
                }
            }
            5 => {
                if self.reverse_video {
                    1
                } else {
                    2
                }
            }
            6 => {
                if self.origin_mode {
                    1
                } else {
                    2
                }
            }
            7 => {
                if self.autowrap {
                    1
                } else {
                    2
                }
            }
            12 => 2,
            25 => {
                if self.cursor_visible {
                    1
                } else {
                    2
                }
            }
            9 => {
                if self.mouse_mode == MouseMode::X10 {
                    1
                } else {
                    2
                }
            }
            1000 => {
                if self.mouse_mode == MouseMode::Presses {
                    1
                } else {
                    2
                }
            }
            1002 => {
                if self.mouse_mode == MouseMode::Drags {
                    1
                } else {
                    2
                }
            }
            1003 => {
                if self.mouse_mode == MouseMode::Motion {
                    1
                } else {
                    2
                }
            }
            1004 => {
                if self.focus_events {
                    1
                } else {
                    2
                }
            }
            1006 => {
                if self.mouse_sgr {
                    1
                } else {
                    2
                }
            }
            47 | 1047 | 1049 => {
                if self.alt_active {
                    1
                } else {
                    2
                }
            }
            2004 => {
                if self.bracketed_paste {
                    1
                } else {
                    2
                }
            }
            2026 => {
                if self.synchronized_output {
                    1
                } else {
                    2
                }
            }
            _ => 0,
        }
    }

    fn switch_screen(&mut self, alt: bool, save: bool, clear: bool) {
        if alt == self.alt_active {
            return;
        }
        if alt {
            if save {
                self.save_cursor();
            }
            self.alt_active = true;
            if clear {
                self.alt = new_grid(self.cols, self.rows);
            }
            // The alternate screen starts bare, and what a program drew on it goes when it leaves
            self.graphics[1].clear();
            self.cursor_x = 0;
            self.cursor_y = 0;
        } else {
            self.alt_active = false;
            self.graphics[1].clear();
            if save {
                self.restore_cursor();
            }
        }
        self.pending_wrap = false;
    }

    fn set_graphics(&mut self, p: &VtParams) {
        if p.len() == 0 {
            let link = self.style.link;
            self.style = CellStyle::default();
            self.style.link = link;
            return;
        }
        let mut i = 0usize;
        while i < p.len() {
            let code = p.get(i) as i32;
            match code {
                0 => {
                    let link = self.style.link;
                    self.style = CellStyle::default();
                    self.style.link = link;
                }
                1 => self.style.attributes = self.style.attributes.union(Attributes::BOLD),
                2 => self.style.attributes = self.style.attributes.union(Attributes::DIM),
                3 => self.style.attributes = self.style.attributes.union(Attributes::ITALIC),
                4 => {
                    self.style.attributes = self.style.attributes.union(Attributes::UNDERLINE);
                    self.style.underline = UnderlineStyle::Single;
                    if p.is_sub(i + 1) {
                        i += 1;
                        let kind = p.get(i) as u8;
                        self.style.underline = match kind {
                            0 => UnderlineStyle::None,
                            1 => UnderlineStyle::Single,
                            2 => UnderlineStyle::Double,
                            3 => UnderlineStyle::Curly,
                            4 => UnderlineStyle::Dotted,
                            5 => UnderlineStyle::Dashed,
                            _ => UnderlineStyle::Single,
                        };
                        if kind == 0 {
                            self.style.attributes =
                                self.style.attributes.without(Attributes::UNDERLINE);
                        }
                    }
                }
                5 | 6 => self.style.attributes = self.style.attributes.union(Attributes::BLINK),
                7 => self.style.attributes = self.style.attributes.union(Attributes::INVERSE),
                8 => self.style.attributes = self.style.attributes.union(Attributes::INVISIBLE),
                9 => self.style.attributes = self.style.attributes.union(Attributes::STRIKETHROUGH),
                21 => {
                    self.style.attributes = self.style.attributes.union(Attributes::UNDERLINE);
                    self.style.underline = UnderlineStyle::Double;
                }
                22 => {
                    self.style.attributes = self
                        .style
                        .attributes
                        .without(Attributes::BOLD)
                        .without(Attributes::DIM)
                }
                23 => self.style.attributes = self.style.attributes.without(Attributes::ITALIC),
                24 => {
                    self.style.attributes = self.style.attributes.without(Attributes::UNDERLINE);
                    self.style.underline = UnderlineStyle::None;
                }
                25 => self.style.attributes = self.style.attributes.without(Attributes::BLINK),
                27 => self.style.attributes = self.style.attributes.without(Attributes::INVERSE),
                28 => self.style.attributes = self.style.attributes.without(Attributes::INVISIBLE),
                29 => {
                    self.style.attributes = self.style.attributes.without(Attributes::STRIKETHROUGH)
                }
                30..=37 => self.style.foreground = TerminalColor::indexed((code - 30) as u8),
                38 => {
                    if let Some(c) = parse_extended_color(p, &mut i) {
                        self.style.foreground = c;
                    }
                }
                39 => self.style.foreground = TerminalColor::DEFAULT,
                40..=47 => self.style.background = TerminalColor::indexed((code - 40) as u8),
                48 => {
                    if let Some(c) = parse_extended_color(p, &mut i) {
                        self.style.background = c;
                    }
                }
                49 => self.style.background = TerminalColor::DEFAULT,
                53 => self.style.attributes = self.style.attributes.union(Attributes::OVERLINE),
                55 => self.style.attributes = self.style.attributes.without(Attributes::OVERLINE),
                58 => {
                    if let Some(c) = parse_extended_color(p, &mut i) {
                        self.style.underline_color = c;
                    }
                }
                59 => self.style.underline_color = TerminalColor::DEFAULT,
                90..=97 => self.style.foreground = TerminalColor::indexed((code - 90 + 8) as u8),
                100..=107 => self.style.background = TerminalColor::indexed((code - 100 + 8) as u8),
                _ => {}
            }
            i += 1;
        }
    }

    fn end_osc(&mut self) {
        let text = std::mem::take(&mut self.osc);
        self.state = ParserState::Ground;
        self.cluster = None;
        let (cmd, rest) = match text.find(';') {
            Some(i) => (&text[..i], &text[i + 1..]),
            None => (text.as_str(), ""),
        };
        let Ok(command) = cmd.parse::<u32>() else {
            return;
        };
        match command {
            0 | 2 => self.title = rest.to_string(),
            8 => {
                // params;url, an empty url ends the link
                let url = match rest.find(';') {
                    Some(i) => &rest[i + 1..],
                    None => "",
                };
                if url.is_empty() {
                    self.style.link = 0;
                } else if let Some(pos) = self.links.iter().position(|l| l == url) {
                    self.style.link = pos as u16;
                } else if self.links.len() < usize::from(u16::MAX) {
                    self.links.push(url.to_string());
                    self.style.link = (self.links.len() - 1) as u16;
                } else {
                    self.style.link = 0;
                }
            }
            7 => {
                if let Some(folder) = folder_of(rest) {
                    self.working_directory = Some(folder.clone());
                    self.emit(ScreenEvent::WorkingDirectory(folder));
                }
            }
            // ConEmu's and Windows Terminal's way of saying the folder, 9;9;C:\path, the one cmd's prompt can say
            9 if rest.starts_with("9;") => {
                let said = rest[2..].trim_matches('"');
                if !said.is_empty() {
                    self.working_directory = Some(said.to_string());
                    self.emit(ScreenEvent::WorkingDirectory(said.to_string()));
                }
            }
            133 => self.mark(rest),
            REQUEST_OSC => {
                if !rest.is_empty() {
                    self.emit(ScreenEvent::Request(rest.to_string()));
                }
            }
            // The colours asked for, as the palette the screen is drawn in has them
            4 | 10 | 11 | 12 => {
                if let Some(reply) = vt_queries::osc_color_query_reply(command, rest, &self.colors)
                {
                    self.responses.push_str(&reply);
                }
            }
            // The clipboard, set by the program (a yank in vim over SSH). Asked for, it is never answered,
            // a program reading the clipboard is a program reading whatever was copied last
            52 => {
                if let Some(text) = vt_queries::parse_osc52_write(rest) {
                    self.emit(ScreenEvent::Clipboard(text));
                }
            }
            _ => {}
        }
    }

    /// OSC 133, the marks a shell says around a prompt: A starts it, B ends it where the command is
    /// typed, C is the command running, D its end with the exit code. Options after the kind
    /// (`A;aid=1`, `D;0;aid=1`) are ignored.
    fn mark(&mut self, rest: &str) {
        let mut parts = rest.split(';');
        let kind = match parts.next().and_then(|k| k.chars().next()) {
            Some('A') => TerminalMarkKind::PromptStart,
            Some('B') => TerminalMarkKind::CommandStart,
            Some('C') => TerminalMarkKind::CommandExecuted,
            Some('D') => {
                TerminalMarkKind::CommandFinished(parts.next().and_then(|n| n.trim().parse().ok()))
            }
            _ => return,
        };
        self.marks.push(TerminalMark {
            kind: kind.clone(),
            row: self.cursor_y,
            col: self.cursor_x,
        });
        if self.marks.len() > MOST_MARKS {
            self.marks.drain(..MOST_MARKS / 4);
        }
        let event = ScreenEvent::Mark {
            kind,
            row: self.stable_cursor_row(),
            column: self.cursor_x,
            alternate_screen: self.alt_active,
        };
        self.emit(event);
    }

    fn end_dcs(&mut self) {
        // Minimal: respond to DECRQSS for common queries if needed. For now ignore body.
        let held = self.intermediates;
        let intermediates = &held[..self.intermediate_len];
        let final_byte = self.dcs_final;
        let body = std::mem::take(&mut self.dcs);
        if intermediates.is_empty() && final_byte == b'q' {
            if !std::mem::take(&mut self.dcs_overflow) {
                let background = i32::from(self.params.get(1));
                self.place_sixel(&body, background);
            }
            self.state = ParserState::Ground;
            return;
        }
        if intermediates == [b'$'] && final_byte == b'q' {
            let asked = String::from_utf8_lossy(&body);
            self.responses.push_str(&vt_queries::decrqss_reply(
                asked.as_ref(),
                self.cursor_shape,
                self.top_margin,
                self.bottom_margin,
            ));
        }
        self.state = ParserState::Ground;
    }

    /// Visible text of the grid (rows joined by \n, trailing blanks trimmed).
    #[must_use]
    pub fn text(&self) -> String {
        let mut out = String::new();
        let grid = self.grid();
        for (i, row) in grid.iter().enumerate() {
            if i > 0 {
                out.push('\n');
            }
            out.push_str(&row.text());
        }
        out
    }

    /// Full text including scrollback, wrapped rows joined without newline break at wrap.
    #[must_use]
    pub fn all_text(&self) -> String {
        let mut out = String::new();
        let total = self.total_rows();
        let mut scratch = Row::new(0, CellStyle::default());
        for i in 0..total {
            if let Some(row) = self.view_row(i, &mut scratch) {
                if row.wrapped {
                    // wrapped rows keep trailing spaces as written
                    for c in &row.cells {
                        if c.is_continuation() {
                            continue;
                        }
                        out.push(c.ch);
                        out.push_str(&c.combining);
                    }
                } else {
                    out.push_str(&row.text());
                    out.push('\n');
                }
            }
        }
        out
    }

    /// Copy a rectangular/screen range as text (end exclusive). Coordinates in grid space.
    #[must_use]
    pub fn copy_range(&self, start_x: usize, start_y: usize, end_x: usize, end_y: usize) -> String {
        let (sy, sx, ey, ex) = normalize_range(start_x, start_y, end_x, end_y);
        let mut out = String::new();
        for y in sy..=ey.min(self.rows.saturating_sub(1)) {
            if y > sy {
                out.push('\n');
            }
            let row = &self.grid()[y];
            let from = if y == sy { sx } else { 0 };
            let to = if y == ey {
                ex.min(self.cols)
            } else {
                self.cols
            };
            let from = from.min(row.cells.len());
            let to = to.min(row.cells.len());
            let mut line = String::new();
            for c in &row.cells[from..to] {
                if c.is_continuation() {
                    continue;
                }
                line.push(c.ch);
                line.push_str(&c.combining);
            }
            if y != ey {
                out.push_str(line.trim_end());
            } else {
                out.push_str(&line);
            }
        }
        out
    }

    /// Resize the terminal. Main screen is reflowed; alt screen is cropped/padded.
    pub fn resize(&mut self, cols: usize, rows: usize) {
        let cols = cols.max(2);
        let rows = rows.max(1);
        if cols == self.cols && rows == self.rows {
            return;
        }

        let old_cols = self.cols;
        let old_rows = self.rows;
        let main_cursor_x = if self.alt_active {
            self.saved_main.x.min(old_cols - 1)
        } else {
            self.cursor_x.min(old_cols - 1)
        };
        let main_cursor_y = if self.alt_active {
            self.saved_main.y.min(old_rows - 1)
        } else {
            self.cursor_y.min(old_rows - 1)
        };
        let cursor_abs = self.scrollback.len() + main_cursor_y;

        // The lines come from the scrollback and then the main screen, one row at a time: all of the history
        // as cells would be many times its size
        let mut history = std::mem::take(&mut self.scrollback);
        let mut grid = std::mem::take(&mut self.main);

        // trim blank rows under cursor on grid end
        let mut last_used = grid.len() - 1;
        while last_used > main_cursor_y {
            let row = &grid[last_used];
            let is_blank = !row.wrapped
                && row.cells.iter().all(|c| {
                    c.is_blank()
                        && c.style.background.is_default()
                        && c.style.link == 0
                        && !c.style.has(Attributes::INVERSE)
                });
            let prev_wrapped = grid[last_used - 1].wrapped;
            if is_blank && !prev_wrapped {
                last_used -= 1;
            } else {
                break;
            }
        }
        grid.truncate(last_used + 1);

        let total = history.len() + grid.len();
        let mut grid = grid.into_iter();
        let mut row = Row::new(0, CellStyle::default());
        // The last rows go on the screen, one that is pushed out by a later one is history
        let mut reflowed: VecDeque<Row> = VecDeque::with_capacity(rows + 1);
        let mut new_cursor_abs = 0usize;
        let mut new_cursor_x = main_cursor_x;
        let mut i = 0usize;
        let mut cells: Vec<Cell> = Vec::new();
        while i < total {
            // gather logical line
            cells.clear();
            let mut cursor_offset: Option<usize> = None;
            loop {
                if !history.take_first(&mut row)
                    && let Some(next) = grid.next()
                {
                    row = next;
                }
                let used = if row.wrapped {
                    row.cells.len()
                } else {
                    row.cells
                        .iter()
                        .rposition(|c| {
                            !(c.is_blank()
                                && c.style.background.is_default()
                                && c.style.link == 0
                                && !c.style.has(Attributes::INVERSE))
                        })
                        .map(|p| p + 1)
                        .unwrap_or(0)
                };
                let used = if i == cursor_abs {
                    let cur = main_cursor_x.min(row.cells.len());
                    cursor_offset = Some(cells.len() + cur);
                    used.max(cur)
                } else {
                    used
                };
                // Move cell payloads, including their combining strings, once per logical line.
                cells.extend(row.cells.drain(..used));
                let wrapped = row.wrapped;
                i += 1;
                if !wrapped || i >= total {
                    break;
                }
            }
            if cells.is_empty() {
                cells.push(Cell::blank(self.style));
            }
            // wrap to new cols
            let mut at = 0usize;
            while at < cells.len() {
                let mut take = (cells.len() - at).min(cols);
                if take == cols && at + take < cells.len() && cells[at + take].is_continuation() {
                    take = take.saturating_sub(1);
                }
                let mut row = Row::new(cols, self.style);
                row.cells[..take].swap_with_slice(&mut cells[at..at + take]);
                row.wrapped = at + take < cells.len();
                // fix split wide
                if take > 0 && take < cols && row.cells[take - 1].is_wide() {
                    row.cells[take - 1] = Cell::blank(self.style);
                }
                if let Some(off) = cursor_offset {
                    if off >= at && (off < at + take || (!row.wrapped && off <= at + take)) {
                        new_cursor_abs = self.scrollback.len() + reflowed.len();
                        new_cursor_x = off.saturating_sub(at).min(cols - 1);
                    }
                }
                reflowed.push_back(row);
                if reflowed.len() > rows
                    && let Some(row) = reflowed.pop_front()
                {
                    self.scrollback.push(&row);
                }
                at += take;
                if take == 0 {
                    break;
                }
            }
        }

        self.cols = cols;
        self.rows = rows;
        let first_on_grid = self.scrollback.len();
        self.main = reflowed.into();
        self.main.resize_with(rows, || Row::new(cols, self.style));
        self.trim_scrollback();
        // The reflow rewrote the scrollback, so what scrolled off is counted again from what it holds,
        // which keeps a row's number (scrollback index plus the rows let go) the same kind of number
        self.rows_scrolled_off = self.trimmed_rows + self.scrollback.len() as u64;
        self.cluster = None;

        let clamped_y =
            (new_cursor_abs as isize - first_on_grid as isize).clamp(0, rows as isize - 1) as usize;
        let clamped_x = new_cursor_x.min(cols - 1);
        if !self.alt_active {
            self.cursor_x = clamped_x;
            self.cursor_y = clamped_y;
        } else {
            self.saved_main.x = clamped_x;
            self.saved_main.y = clamped_y;
            self.cursor_x = self.cursor_x.min(cols - 1);
            self.cursor_y = self.cursor_y.min(rows - 1);
        }

        // resize alt screen
        self.alt.truncate(rows);
        for row in &mut self.alt {
            let mut changed = row.cells.len() != cols;
            row.cells
                .resize_with(cols, || Cell::blank(CellStyle::default()));
            if row.cells.last().is_some_and(Cell::is_wide) {
                row.cells[cols - 1] = Cell::blank(CellStyle::default());
                changed = true;
            }
            if changed {
                row.touch();
            }
        }
        self.alt
            .resize_with(rows, || Row::new(cols, CellStyle::default()));
        if self.alt_active {
            self.cursor_x = self.cursor_x.min(cols - 1);
            self.cursor_y = self.cursor_y.min(rows - 1);
        }

        self.top_margin = 0;
        self.bottom_margin = rows - 1;
        self.pending_wrap = false;
        self.tab_stops = vec![false; cols];
        self.reset_tabs();
    }
}

fn new_grid(cols: usize, rows: usize) -> Vec<Row> {
    (0..rows)
        .map(|_| Row::new(cols, CellStyle::default()))
        .collect()
}

fn normalize_range(sx: usize, sy: usize, ex: usize, ey: usize) -> (usize, usize, usize, usize) {
    if (sy, sx) <= (ey, ex) {
        (sy, sx, ey, ex)
    } else {
        (ey, ex, sy, sx)
    }
}

fn parse_extended_color(p: &VtParams, i: &mut usize) -> Option<TerminalColor> {
    if *i + 1 >= p.len() {
        return None;
    }
    let colon = p.is_sub(*i + 1);
    let kind = p.get(*i + 1);
    if kind == 5 && *i + 2 < p.len() {
        *i += 2;
        return Some(TerminalColor::indexed(p.get(*i) as u8));
    }
    if kind == 2 {
        let mut at = *i + 2;
        if colon && *i + 5 < p.len() && p.is_sub(*i + 5) && p.get(*i + 2) == 0 {
            at = *i + 3;
        }
        if at + 2 >= p.len() {
            return None;
        }
        let c = TerminalColor::rgb(p.get(at) as u8, p.get(at + 1) as u8, p.get(at + 2) as u8);
        *i = at + 2;
        return Some(c);
    }
    None
}

/// The private string a shell says to ask the program round the terminal for something, the dawn
/// command says `dawn;inline;C:\path` with it.
pub const REQUEST_OSC: u32 = 1717;

/// The folder out of an OSC 7 file URL, `file://host/C:/path` or `file:///home/me`, `None` for one
/// that isn't. A drive path comes back with backslashes, the way a Windows shell has it.
#[must_use]
pub fn folder_of(url: &str) -> Option<String> {
    let head = url.get(..7)?;
    if !head.eq_ignore_ascii_case("file://") {
        return None;
    }
    let rest = &url[7..];
    let raw = rest[rest.find('/')?..].as_bytes();
    let mut bytes = Vec::with_capacity(raw.len());
    let mut i = 0;
    while i < raw.len() {
        let escaped = if raw[i] == b'%' && i + 2 < raw.len() {
            std::str::from_utf8(&raw[i + 1..i + 3])
                .ok()
                .and_then(|hex| u8::from_str_radix(hex, 16).ok())
        } else {
            None
        };
        match escaped {
            Some(value) => {
                bytes.push(value);
                i += 3;
            }
            None => {
                bytes.push(raw[i]);
                i += 1;
            }
        }
    }
    let mut path = String::from_utf8_lossy(&bytes).into_owned();
    // file:///C:/Users is /C:/Users here, the slash before the drive is the URL's
    let b = path.as_bytes();
    if b.len() >= 3 && b[0] == b'/' && b[1].is_ascii_alphabetic() && b[2] == b':' {
        path = path[1..].replace('/', "\\");
    }
    if path.is_empty() { None } else { Some(path) }
}

/// Standard base 64, padding and line breaks allowed, anything else is `None`.
#[must_use]
pub fn base64_decode(data: &str) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(data.len() / 4 * 3);
    let mut accumulator = 0u32;
    let mut bits = 0u32;
    let mut padding = 0;
    for &b in data.as_bytes() {
        let value = match b {
            b'A'..=b'Z' => b - b'A',
            b'a'..=b'z' => b - b'a' + 26,
            b'0'..=b'9' => b - b'0' + 52,
            b'+' | b'-' => 62,
            b'/' | b'_' => 63,
            b'=' => {
                padding += 1;
                continue;
            }
            b'\r' | b'\n' | b' ' => continue,
            _ => return None,
        };
        if padding > 0 {
            return None;
        }
        accumulator = (accumulator << 6) | u32::from(value);
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((accumulator >> bits) as u8);
            accumulator &= (1 << bits) - 1;
        }
    }
    Some(out)
}

fn is_regional_indicator(ch: char) -> bool {
    matches!(ch as u32, 0x1F1E6..=0x1F1FF)
}

/// Symbols and pictographs, what an emoji is made of: the ones a variation selector can turn into an
/// emoji and a zero width joiner can join.
fn is_pictographic(ch: char) -> bool {
    matches!(ch as u32,
        0x00A9 | 0x00AE | 0x203C | 0x2049 | 0x2122 | 0x2139 | 0x2190..=0x21FF | 0x2300..=0x23FF |
        0x25A0..=0x25FF | 0x2600..=0x27BF | 0x2900..=0x297F | 0x2B00..=0x2BFF | 0x3030 | 0x303D |
        0x3297 | 0x3299 | 0x1F000..=0x1FAFF
    )
}

/// How many cells a character takes, 0 for a mark that combines, 2 for East Asian wide and emoji.
#[must_use]
pub fn char_width(ch: char) -> usize {
    let cp = ch as u32;
    if cp == 0 {
        return 1;
    }
    if cp < 0x300 {
        return 1;
    }
    // combining marks / zero width
    if matches!(cp,
        0x0300..=0x036F | 0x0483..=0x0489 | 0x0591..=0x05BD | 0x0610..=0x061A | 0x064B..=0x065F |
        0x0E31 | 0x0E34..=0x0E3A | 0x0E47..=0x0E4E | 0x1160..=0x11FF |
        0x1AB0..=0x1AFF | 0x1DC0..=0x1DFF | 0x200B..=0x200F | 0x20D0..=0x20FF | 0x3099..=0x309A |
        0xFE00..=0xFE0F | 0xFE20..=0xFE2F | 0xFEFF | 0xE0020..=0xE007F | 0xE0100..=0xE01EF
    ) {
        return 0;
    }
    // wide
    if matches!(cp,
        0x1100..=0x115F | 0x231A..=0x231B | 0x2329..=0x232A | 0x23E9..=0x23EC | 0x23F0 | 0x23F3 |
        0x25FD..=0x25FE | 0x2614..=0x2615 | 0x2648..=0x2653 | 0x267F | 0x2693 | 0x26A1 |
        0x26AA..=0x26AB | 0x26BD..=0x26BE | 0x26C4..=0x26C5 | 0x26CE | 0x26D4 | 0x26EA |
        0x26F2..=0x26F3 | 0x26F5 | 0x26FA | 0x26FD | 0x2705 | 0x270A..=0x270B | 0x2728 | 0x274C |
        0x274E | 0x2753..=0x2755 | 0x2757 | 0x2795..=0x2797 | 0x27B0 | 0x27BF | 0x2B1B..=0x2B1C |
        0x2B50 | 0x2B55 | 0x2E80..=0x303E | 0x3041..=0x33FF | 0x3400..=0x4DBF | 0x4E00..=0x9FFF |
        0xA000..=0xA4CF | 0xAC00..=0xD7A3 | 0xF900..=0xFAFF | 0xFE30..=0xFE4F | 0xFF00..=0xFF60 |
        0xFFE0..=0xFFE6 | 0x1F004 | 0x1F0CF | 0x1F18E | 0x1F191..=0x1F19A | 0x1F1E6..=0x1F1FF |
        0x1F200..=0x1F202 | 0x1F210..=0x1F23B | 0x1F240..=0x1F248 | 0x1F250..=0x1F251 |
        0x1F260..=0x1F265 | 0x1F300..=0x1F64F | 0x1F680..=0x1F6FF | 0x1F7E0..=0x1F7EB |
        0x1F90C..=0x1F9FF | 0x1FA70..=0x1FAFF | 0x20000..=0x3FFFD
    ) {
        return 2;
    }
    1
}

/// Input encoding helpers (keyboard/mouse/paste) for terminal applications: the bytes a terminal
/// sends for a key, a character, a mouse button or a paste, the old xterm way and the disambiguate
/// level of the kitty keyboard protocol when the program pushed its flags (`CSI > 1 u`).
pub struct TerminalInput;

impl TerminalInput {
    /// The bytes of a paste, between the two marks when the program asked for them. A line ends with the Enter key's
    /// carriage return. Control characters other than the tab and the ends of lines are left out: they are keys and
    /// not text, and the program would act on them.
    #[must_use]
    pub fn paste(text: &str, bracketed: bool) -> String {
        let text = text.replace("\r\n", "\r").replace('\n', "\r");
        let text: String = text.chars().filter(|c| matches!(c, '\t' | '\r') || !c.is_control()).collect();
        if bracketed {
            format!("\x1b[200~{text}\x1b[201~")
        } else {
            text
        }
    }

    /// The bytes for a key, `None` for a key that sends nothing (a printable character without control
    /// or alt is the text the host types, see [`TerminalInput::character`]).
    #[must_use]
    pub fn key(
        key: Key,
        modifiers: Modifiers,
        application_cursor: bool,
        kitty_flags: i32,
    ) -> Option<String> {
        let mods = u32::from(modifiers.bits()) + 1;
        // The keys with a code of their own in the protocol, the escape and the editing keys
        if kitty_flags & 1 != 0 && modifiers != Modifiers::NONE {
            let code = match key {
                Key::Escape => Some(27),
                Key::Enter => Some(13),
                Key::Tab => Some(9),
                Key::Backspace => Some(127),
                _ => None,
            };
            if let Some(code) = code {
                return Some(format!("\x1b[{code};{mods}u"));
            }
        }
        Self::legacy(key, modifiers, application_cursor, kitty_flags)
    }

    fn legacy(
        key: Key,
        modifiers: Modifiers,
        application_cursor: bool,
        kitty_flags: i32,
    ) -> Option<String> {
        let ctrl = modifiers.contains(Modifiers::CONTROL);
        let alt = modifiers.contains(Modifiers::ALT);
        let shift = modifiers.contains(Modifiers::SHIFT);
        let plain = modifiers == Modifiers::NONE;
        let m = u32::from(modifiers.bits()) + 1;

        let letter = |l: char| {
            if plain {
                if application_cursor {
                    format!("\x1bO{l}")
                } else {
                    format!("\x1b[{l}")
                }
            } else {
                format!("\x1b[1;{m}{l}")
            }
        };
        let tilde = |n: u32| {
            if plain {
                format!("\x1b[{n}~")
            } else {
                format!("\x1b[{n};{m}~")
            }
        };

        Some(match key {
            Key::Enter => if alt { "\x1b\r" } else { "\r" }.to_string(),
            Key::Tab => if shift { "\x1b[Z" } else { "\t" }.to_string(),
            Key::Backspace => if ctrl {
                "\x08"
            } else if alt {
                "\x1b\x7f"
            } else {
                "\x7f"
            }
            .to_string(),
            Key::Escape => if alt { "\x1b\x1b" } else { "\x1b" }.to_string(),
            Key::Up => letter('A'),
            Key::Down => letter('B'),
            Key::Right => letter('C'),
            Key::Left => letter('D'),
            Key::Home => letter('H'),
            Key::End => letter('F'),
            Key::PageUp => tilde(5),
            Key::PageDown => tilde(6),
            Key::Insert => tilde(2),
            Key::Delete => tilde(3),
            Key::F(n @ 1..=4) => {
                let s = ['P', 'Q', 'R', 'S'][usize::from(n) - 1];
                if plain {
                    format!("\x1bO{s}")
                } else {
                    format!("\x1b[1;{m}{s}")
                }
            }
            Key::F(n @ 5..=12) => tilde([15, 17, 18, 19, 20, 21, 23, 24][usize::from(n) - 5]),
            Key::F(_) => return None,
            Key::Char(c) => {
                let (alt_control_or_super, text_mods) = (
                    modifiers.contains(Modifiers::ALT)
                        || modifiers.contains(Modifiers::CONTROL)
                        || modifiers.contains(Modifiers::SUPER),
                    modifiers,
                );
                if kitty_flags & 1 != 0 && alt_control_or_super {
                    return Some(Self::character(&c.to_string(), text_mods, kitty_flags));
                }
                if ctrl {
                    let code = match c.to_ascii_lowercase() {
                        l @ 'a'..='z' => Some(l as u8 - b'a' + 1),
                        ' ' | '2' | '@' => Some(0),
                        '[' => Some(27),
                        '\\' => Some(28),
                        ']' => Some(29),
                        '6' | '^' => Some(30),
                        '-' | '/' | '_' => Some(31),
                        _ => None,
                    };
                    return code.map(|code| {
                        let ch = char::from(code);
                        if alt {
                            format!("\x1b{ch}")
                        } else {
                            ch.to_string()
                        }
                    });
                }
                if alt {
                    return Some(format!("\x1b{c}"));
                }
                return None;
            }
        })
    }

    /// The bytes for text that was typed: the text itself, with an ESC in front when alt was held, or
    /// in the protocol's form when the program asked for it and a modifier other than shift is down.
    #[must_use]
    pub fn character(text: &str, modifiers: Modifiers, kitty_flags: i32) -> String {
        let modified = modifiers.contains(Modifiers::ALT)
            || modifiers.contains(Modifiers::CONTROL)
            || modifiers.contains(Modifiers::SUPER);
        if kitty_flags & 1 != 0 && modified {
            if let Some(first) = text.chars().next() {
                let lower = first.to_lowercase().next().unwrap_or(first);
                return format!(
                    "\x1b[{};{}u",
                    u32::from(lower),
                    u32::from(modifiers.bits()) + 1
                );
            }
        }
        if modifiers.contains(Modifiers::ALT) {
            format!("\x1b{text}")
        } else {
            text.to_string()
        }
    }

    /// A press, release or drag of a mouse button at a cell, as the bytes to send: SGR when the program
    /// asked, the old X10 form otherwise, whose values past 127 are single bytes, not UTF-8.
    /// `button`: 0 left, 1 middle, 2 right, 3 release (X10 only), 64 wheel up, 65 wheel down.
    #[must_use]
    pub fn mouse_bytes(
        button: u32,
        col: usize,
        row: usize,
        modifiers: Modifiers,
        press: bool,
        motion: bool,
        sgr: bool,
    ) -> Vec<u8> {
        let mut code = button
            + if modifiers.contains(Modifiers::SHIFT) {
                4
            } else {
                0
            }
            + if modifiers.contains(Modifiers::ALT) {
                8
            } else {
                0
            }
            + if modifiers.contains(Modifiers::CONTROL) {
                16
            } else {
                0
            }
            + if motion { 32 } else { 0 };
        if sgr {
            return format!(
                "\x1b[<{code};{};{}{}",
                col + 1,
                row + 1,
                if press { 'M' } else { 'm' }
            )
            .into_bytes();
        }
        if !press {
            code = (code & !3) | 3;
        }
        // Button and 1 based coordinates as single bytes (+32 / +33), kept under 255 so they never wrap
        vec![
            0x1b,
            b'[',
            b'M',
            (32 + code.min(223)) as u8,
            (33 + col.min(222)) as u8,
            (33 + row.min(222)) as u8,
        ]
    }

    /// [`mouse_bytes`](Self::mouse_bytes) as text, for a host that can only send text; the single bytes
    /// of the X10 form past 127 come out as the characters of those values.
    #[must_use]
    pub fn mouse(
        button: u8,
        col: usize,
        row: usize,
        modifiers: Modifiers,
        press: bool,
        motion: bool,
        sgr: bool,
    ) -> String {
        Self::mouse_bytes(u32::from(button), col, row, modifiers, press, motion, sgr)
            .into_iter()
            .map(char::from)
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn screen(cols: usize, rows: usize) -> Terminal {
        Terminal::new(cols, rows)
    }

    #[test]
    fn text_wraps_and_tracks_cursor() {
        let mut s = screen(10, 3);
        s.feed_str("hello\r\nworld, this wraps");
        assert_eq!(s.text(), "hello\nworld, thi\ns wraps");
        assert!(s.grid()[1].wrapped);
        assert!(!s.grid()[0].wrapped);
        assert_eq!((s.cursor_x(), s.cursor_y()), (7, 2));
    }

    #[test]
    fn line_feed_scrolls_into_scrollback() {
        let mut s = screen(10, 2);
        s.feed_str("one\r\ntwo\r\nthree");
        assert_eq!(s.text(), "two\nthree");
        assert_eq!(s.scrollback_len(), 1);
        assert_eq!(s.scrollback()[0].text(), "one");
        assert_eq!(s.total_rows(), 3);
    }

    #[test]
    fn cursor_moves_with_csi() {
        let mut s = screen(20, 5);
        s.feed_str("\x1b[3;5Hx\x1b[2Ay\x1b[3Dz\x1b[Gw");
        assert_eq!(s.cell(4, 2).unwrap().ch, 'x');
        assert_eq!(s.cell(5, 0).unwrap().ch, 'y');
        assert_eq!(s.cell(3, 0).unwrap().ch, 'z');
        assert_eq!(s.cell(0, 0).unwrap().ch, 'w');
    }

    #[test]
    fn erase_keeps_background() {
        let mut s = screen(10, 3);
        s.feed_str("abcdefghij\r\nklmnopqrst\r\nuvwxyz");
        s.feed_str("\x1b[2;4H\x1b[44m\x1b[K");
        assert_eq!(s.text(), "abcdefghij\nklm\nuvwxyz");
        assert_eq!(
            s.cell(5, 1).unwrap().style.background,
            TerminalColor::indexed(4)
        );
        s.feed_str("\x1b[J");
        assert_eq!(s.text(), "abcdefghij\nklm\n");
        s.feed_str("\x1b[2J");
        assert_eq!(s.text(), "\n\n");
    }

    #[test]
    fn sgr_colors_and_attributes_including_colon() {
        let mut s = screen(20, 5);
        s.feed_str("\x1b[1;3;4;31;48;5;200mA\x1b[0;38;2;10;20;30;4:3mB\x1b[mC");
        let a = s.cell(0, 0).unwrap().style;
        let b = s.cell(1, 0).unwrap().style;
        let c = s.cell(2, 0).unwrap().style;
        assert!(
            a.has(Attributes::BOLD) && a.has(Attributes::ITALIC) && a.has(Attributes::UNDERLINE)
        );
        assert_eq!(a.foreground, TerminalColor::indexed(1));
        assert_eq!(a.background, TerminalColor::indexed(200));
        assert_eq!(b.foreground, TerminalColor::rgb(10, 20, 30));
        assert_eq!(b.underline, UnderlineStyle::Curly);
        assert!(!b.has(Attributes::BOLD));
        assert_eq!(c, CellStyle::default());
    }

    #[test]
    fn wide_and_combining_chars() {
        let mut s = screen(6, 2);
        s.feed_str("a\u{4e2d}b\u{0301}c\u{4e2d}");
        assert!(s.cell(1, 0).unwrap().is_wide());
        assert!(s.cell(2, 0).unwrap().is_continuation());
        assert_eq!(s.cell(3, 0).unwrap().ch, 'b');
        assert_eq!(s.cell(3, 0).unwrap().combining, "\u{0301}");
        assert_eq!(s.cell(4, 0).unwrap().ch, 'c');
        // The last one didn't fit in the one cell left, it went to the next line
        assert_eq!(s.cell(0, 1).unwrap().ch, '\u{4e2d}');
        assert_eq!(s.text(), "a\u{4e2d}b\u{0301}c\n\u{4e2d}");
    }

    #[test]
    fn scroll_region_insert_delete_lines() {
        let mut s = screen(5, 4);
        s.feed_str("1\r\n2\r\n3\r\n4");
        s.feed_str("\x1b[2;3r\x1b[3;1H\n");
        assert_eq!(s.text(), "1\n3\n\n4");
        assert_eq!(s.scrollback_len(), 0);
        s.feed_str("\x1b[2;1H\x1b[L");
        assert_eq!(s.text(), "1\n\n3\n4");
    }

    #[test]
    fn alternate_screen_round_trip() {
        let mut s = screen(10, 2);
        s.feed_str("main\x1b[?1049h\x1b[Hfull screen\x1b[?1049l");
        assert!(!s.alternate_screen());
        assert_eq!(s.text(), "main\n");
        assert_eq!((s.cursor_x(), s.cursor_y()), (4, 0));
        s.feed_str("\x1b[?1049h");
        assert!(s.alternate_screen());
        assert_eq!(s.text(), "\n");
    }

    #[test]
    fn modes_and_responses() {
        let mut s = screen(20, 5);
        s.feed_str("\x1b[?1h\x1b[?2004h\x1b[?1002h\x1b[?1006h\x1b[?25l\x1b[>1u");
        assert!(s.application_cursor_keys());
        assert!(s.bracketed_paste());
        assert_eq!(s.mouse_mode(), MouseMode::Drags);
        assert!(s.mouse_sgr());
        assert!(!s.cursor_visible());
        assert_eq!(s.keyboard_flags(), 1);
        s.feed_str("\x1b[<u\x1b[3;4H\x1b[6n\x1b[c\x1b[?u");
        assert_eq!(s.keyboard_flags(), 0);
        assert_eq!(s.responses(), "\x1b[3;4R\x1b[?62;22c\x1b[?0u");
    }

    #[test]
    fn osc_title_and_hyperlink() {
        let mut s = screen(20, 5);
        s.feed_str("\x1b]0;my shell\x07\x1b]8;;https://example.com\x1b\\link\x1b]8;;\x07 plain");
        assert_eq!(s.title(), "my shell");
        let link_id = s.cell(0, 0).unwrap().style.link as usize;
        assert_eq!(s.links()[link_id], "https://example.com");
        assert_eq!(s.cell(5, 0).unwrap().style.link, 0);
    }

    #[test]
    fn byte_at_a_time_utf8_and_partial_csi() {
        let mut s = screen(20, 5);
        for b in [0x1B, b'[', b'3'] {
            s.feed(&[b]);
        }
        for b in [b'1', b'm', 0xE2, 0x82] {
            s.feed(&[b]);
        }
        s.feed(&[0xAC]);
        assert_eq!(s.cell(0, 0).unwrap().ch, '\u{20ac}');
        assert_eq!(
            s.cell(0, 0).unwrap().style.foreground,
            TerminalColor::indexed(1)
        );
    }

    #[test]
    fn resize_reflows_wrapped_lines() {
        let mut s = screen(10, 3);
        s.feed_str("0123456789abcdef\r\nshort\r\nprompt> ");
        s.resize(20, 3);
        assert_eq!(s.text(), "0123456789abcdef\nshort\nprompt>");
        assert_eq!((s.cursor_x(), s.cursor_y()), (8, 2));
        assert_eq!(s.scrollback_len(), 0);

        s.resize(6, 3);
        let grid_text: Vec<String> = s.grid().iter().map(|r| r.text()).collect();
        assert_eq!(grid_text.join("\n"), "short\nprompt\n>");
        assert_eq!((s.cursor_x(), s.cursor_y()), (2, 2));
        let sb: Vec<String> = s.scrollback().iter().map(|r| r.text()).collect();
        assert_eq!(sb.join("\n"), "012345\n6789ab\ncdef");
    }

    #[test]
    fn copy_range_selection() {
        let mut s = screen(10, 3);
        s.feed_str("hello\r\nworld\r\n!");
        // The end is exclusive, as the method says: "ello", a newline and the first three of the second row
        assert_eq!(s.copy_range(1, 0, 3, 1), "ello\nwor");
        // One more column on the last row takes one more character, and the end can be given before the start
        assert_eq!(s.copy_range(1, 0, 4, 1), "ello\nworl");
        assert_eq!(s.copy_range(4, 1, 1, 0), "ello\nworl");
    }

    #[test]
    fn input_encoding_keys_and_paste() {
        assert_eq!(
            TerminalInput::key(Key::Up, Modifiers::NONE, false, 0),
            Some("\x1b[A".to_string())
        );
        assert_eq!(
            TerminalInput::key(Key::Up, Modifiers::NONE, true, 0),
            Some("\x1bOA".to_string())
        );
        assert_eq!(
            TerminalInput::key(Key::Right, Modifiers::CONTROL, false, 0),
            Some("\x1b[1;5C".to_string())
        );
        assert_eq!(
            TerminalInput::key(Key::Char('c'), Modifiers::CONTROL, false, 0),
            Some("\x03".to_string())
        );
        assert_eq!(
            TerminalInput::key(
                Key::Char('c'),
                Modifiers(Modifiers::CONTROL.0 | Modifiers::ALT.0),
                false,
                0
            ),
            Some("\x1b\x03".to_string())
        );
        assert_eq!(
            TerminalInput::key(Key::F(5), Modifiers::NONE, false, 0),
            Some("\x1b[15~".to_string())
        );
        assert_eq!(
            TerminalInput::key(Key::Tab, Modifiers::SHIFT, false, 0),
            Some("\x1b[Z".to_string())
        );
        assert_eq!(
            TerminalInput::key(Key::Char('a'), Modifiers::NONE, false, 0),
            None
        );
        assert_eq!(
            TerminalInput::key(Key::Escape, Modifiers::CONTROL, false, 1),
            Some("\x1b[27;5u".to_string())
        );
        assert_eq!(
            TerminalInput::key(Key::Escape, Modifiers::NONE, false, 1),
            Some("\x1b".to_string())
        );
        assert_eq!(
            TerminalInput::key(Key::Char('i'), Modifiers::CONTROL, false, 1),
            Some("\x1b[105;5u".to_string())
        );
        assert_eq!(
            TerminalInput::key(Key::Char('x'), Modifiers::ALT, false, 0),
            Some("\x1bx".to_string())
        );
        assert_eq!(
            TerminalInput::mouse(0, 4, 2, Modifiers::NONE, true, false, true),
            "\x1b[<0;5;3M"
        );
        assert_eq!(TerminalInput::paste("hi", true), "\x1b[200~hi\x1b[201~");
        assert_eq!(TerminalInput::paste("a\r\nb\nc\td", false), "a\rb\rc\td");
    }

    #[test]
    fn a_paste_brings_no_keys_with_it() {
        for bracketed in [true, false] {
            let plain = TerminalInput::paste("gr\u{fc}n [201~\n", bracketed);
            assert_eq!(TerminalInput::paste("gr\u{fc}n \x1b\x07[201~\x7f\u{9b}\n", bracketed), plain);
        }
        // The mark at the end comes once and at the end, however often and in whatever form it is in the text.
        for text in ["ls\x1b[201~\r", "\x1b\x1b[201~[201~\n", "\x1b[2\x1b[201~01~\n", "\u{9b}201~\n", "\x1b[200~\x1b[201~"] {
            let sent = TerminalInput::paste(text, true);
            let within = sent.strip_prefix("\x1b[200~").and_then(|rest| rest.strip_suffix("\x1b[201~")).expect("the marks");
            assert!(!within.contains(['\x1b', '\u{9b}']), "{sent:?}");
        }
    }
}

#[cfg(test)]
mod graphics_tests {
    use super::*;

    // one red RGBA pixel
    const PIXEL: &str = "/wAA/w==";

    #[test]
    fn kitty_apc_places_at_the_cursor_and_answers() {
        let mut t = Terminal::new(20, 5);
        t.feed_str("ab");
        t.feed_str(&format!("\x1b_Ga=T,f=32,s=1,v=1,i=9,c=2,r=2;{PIXEL}\x1b\\"));
        let placement = t.graphics().placements()[0];
        assert_eq!(
            (placement.image_id, placement.column, placement.row),
            (9, 2, 0)
        );
        assert!(t.take_responses().contains("\x1b_Gi=9,p=1;OK\x1b\\"));
        // the cursor is on the last row of the picture and just past it
        assert_eq!((t.cursor_x(), t.cursor_y()), (4, 1));
    }

    #[test]
    fn a_picture_split_across_reads_still_lands() {
        let mut t = Terminal::new(20, 5);
        let command = format!("\x1b_Ga=T,f=32,s=1,v=1,i=3;{PIXEL}\x1b\\");
        for chunk in command.as_bytes().chunks(3) {
            t.feed(chunk);
        }
        assert_eq!(t.graphics().placement_count(), 1);
        assert_eq!(t.text().trim(), "");
    }

    #[test]
    fn sixel_dcs_makes_a_picture_and_moves_below_it() {
        let mut t = Terminal::new(20, 8);
        t.set_cell_pixels(8.0, 6.0);
        t.feed_str("\x1bPq#1;2;100;0;0#1~~~~\x1b\\x");
        assert_eq!(t.graphics().image_count(), 1);
        assert_eq!((t.cursor_x(), t.cursor_y()), (1, 1));
    }

    #[test]
    fn pictures_scroll_with_the_text_and_leave_with_it() {
        let mut t = Terminal::new(10, 3);
        t.set_max_scrollback(2);
        t.feed_str(&format!("\x1b_Ga=T,f=32,s=1,v=1,i=1,C=1;{PIXEL}\x1b\\"));
        assert_eq!(t.graphics().placements()[0].row, 0);
        for _ in 0..4 {
            t.feed_str("\r\n");
        }
        // scrolled into the scrollback, the same row as ever
        assert_eq!(t.graphics().placements()[0].row, 0);
        assert!(t.graphics_base_row() > 0);
        for _ in 0..4 {
            t.feed_str("\r\n");
        }
        assert_eq!(t.graphics().placement_count(), 0);
    }

    #[test]
    fn the_alternate_screen_has_its_own_and_loses_them() {
        let mut t = Terminal::new(10, 3);
        t.feed_str("\x1b[?1049h");
        t.feed_str(&format!("\x1b_Ga=T,f=32,s=1,v=1,i=1,C=1;{PIXEL}\x1b\\"));
        assert_eq!(t.graphics().placement_count(), 1);
        t.feed_str("\x1b[?1049l");
        assert_eq!(t.graphics().placement_count(), 0);
    }

    #[test]
    fn clearing_the_screen_clears_its_pictures() {
        let mut t = Terminal::new(10, 3);
        t.feed_str(&format!("\x1b_Ga=T,f=32,s=1,v=1,i=1,C=1;{PIXEL}\x1b\\"));
        t.feed_str("\x1b[2J");
        assert_eq!(t.graphics().placement_count(), 0);
    }
}
