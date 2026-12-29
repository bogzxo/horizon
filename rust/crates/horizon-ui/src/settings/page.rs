//! The settings page: a search over all the settings, the sections down the left, a row a setting with its name, its
//! sentence and what sets it, a dot in the accent beside a row that isn't what it comes as, and a reset
//! beside its name. Port of `SettingsPage` and `SettingRow` of Horizon.UI as one retained widget that paints its rows
//! itself and only the ones in sight, so a page of thousands of settings costs what is on the screen.
//!
//! What the page shows is asked of the sources it holds (`SettingsSource`) and what is changed on the page is checked
//! (`UiSetting::coerce`), given to the source that has the setting and told to the program as a `SettingsEvent`.
//! Painting is in `draw.rs`, the pointer and the keyboard in `input.rs`.
use super::around::Around;
use super::edit::LineEdit;
use super::menus::Popup;
use super::model::*;
use super::panels::PanelSlot;
use super::said::resolved;
use super::search::{self, Query};
use super::source::SettingsSource;
use super::state::{SettingsState, Snapshot};
use crate::accessibility::AccessNode;
use crate::commands::KeyStroke;
use crate::motion::Glide;
use crate::look::{Density, control, corner, height, line, space, text, width};
use crate::theme::{TextRole, Theme};
use crate::{Action, EventCtx, Paint, Widget};
use glam::Vec2;
use horizon_core::Rect;
use horizon_core::diagnostics::SlowRender;
use horizon_graphics::{Canvas, Font};
use horizon_hidl::Value;
use horizon_input::Event;
use std::{
    cell::{Cell, RefCell},
    collections::{HashMap, HashSet},
    ops::Range,
    rc::Rc,
};

pub(super) const SEARCH_HEIGHT: f32 = height::BUTTON;
pub(super) const NAV_WIDTH: f32 = 250.0;
pub(super) const GAP: f32 = 12.0;
pub(super) const CONTROL_HEIGHT: f32 = Density::Comfortable.row();
pub(super) const ROW_GAP: f32 = 12.0;
const BODY_TEXT: f32 = text::NAME;
const HELP_TEXT: f32 = text::SIDE;
const RADIUS: f32 = corner::BUTTON;
const CARD_RADIUS: f32 = corner::BUTTON;
const CARD_INSET: f32 = space::GAP;

/// The sizes of the page a skin can say, before the page's zoom. What the page measures, paints and finds the pointer
/// by is made from these, so the three agree. The defaults are what the page has always been.
///
/// Three things are kept apart: the page's own defaults (the constants), what the theme says (derived afresh from the
/// defaults every time the theme changes, so it never builds on what an earlier theme said) and what a host set with
/// [`SettingsPage::set_metrics`] or [`SettingsPage::set_overrides`] (raw, never touched by a theme). What
/// [`SettingsPage::metrics`] returns is the override of each size if there is one, else the theme's, else the default.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SettingsMetrics {
    /// How tall what sets a row is.
    pub control_height: f32,
    /// The gap between parts of a row's controls (chips, cards, the buttons under a control, between two rows).
    pub row_gap: f32,
    /// The size of a row's name and of what is typed.
    pub body_text: f32,
    /// The size of what a row explains itself with.
    pub help_text: f32,
    /// The corner radius of fields, buttons and the pills that light up under the pointer.
    pub radius: f32,
    /// The corner radius of a choice's card, and the room between its edge and what is in it.
    pub card_radius: f32,
    pub card_inset: f32,
    /// How much bigger than its own size an icon is drawn (the reset arrow).
    pub icon_scale: f32,
}

impl Default for SettingsMetrics {
    fn default() -> Self {
        Self {
            control_height: CONTROL_HEIGHT,
            row_gap: ROW_GAP,
            body_text: BODY_TEXT,
            help_text: HELP_TEXT,
            radius: RADIUS,
            card_radius: CARD_RADIUS,
            card_inset: CARD_INSET,
            icon_scale: 1.0,
        }
    }
}

impl SettingsMetrics {
    /// What a theme says of each size, the default where it says nothing.
    pub fn from_theme(theme: &Theme) -> Self {
        let own = Self::default();
        Self {
            control_height: theme.row_height(own.control_height),
            row_gap: theme.spacing(own.row_gap),
            body_text: theme.text_size(own.body_text, TextRole::Body),
            help_text: theme.text_size(own.help_text, TextRole::Caption),
            radius: theme.radius(own.radius),
            card_radius: theme.card_radius(own.card_radius),
            card_inset: theme.card_inset(own.card_inset),
            icon_scale: theme.icon_scale(),
        }
    }
}

/// The sizes a host fixed, each `None` where the theme (or else the page) decides. A size that is not a number above
/// zero is the same as none.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct MetricOverrides {
    pub control_height: Option<f32>,
    pub row_gap: Option<f32>,
    pub body_text: Option<f32>,
    pub help_text: Option<f32>,
    pub radius: Option<f32>,
    pub card_radius: Option<f32>,
    pub card_inset: Option<f32>,
    pub icon_scale: Option<f32>,
}

impl MetricOverrides {
    fn cleaned(self) -> Self {
        let ok = |size: Option<f32>| size.filter(|size| size.is_finite() && *size > 0.0);
        Self {
            control_height: ok(self.control_height),
            row_gap: ok(self.row_gap),
            body_text: ok(self.body_text),
            help_text: ok(self.help_text),
            radius: ok(self.radius),
            card_radius: ok(self.card_radius),
            card_inset: ok(self.card_inset),
            icon_scale: ok(self.icon_scale),
        }
    }

    /// The sizes with each one fixed here instead of its value in `base`.
    fn over(self, base: SettingsMetrics) -> SettingsMetrics {
        SettingsMetrics {
            control_height: self.control_height.unwrap_or(base.control_height),
            row_gap: self.row_gap.unwrap_or(base.row_gap),
            body_text: self.body_text.unwrap_or(base.body_text),
            help_text: self.help_text.unwrap_or(base.help_text),
            radius: self.radius.unwrap_or(base.radius),
            card_radius: self.card_radius.unwrap_or(base.card_radius),
            card_inset: self.card_inset.unwrap_or(base.card_inset),
            icon_scale: self.icon_scale.unwrap_or(base.icon_scale),
        }
    }
}

/// How wide a row gets on a wide window, so that what sets it isn't too far from its name.
pub(super) const MAX_ROW: f32 = 1040.0;
/// How wide the page wants to be for every unit of zoom.
const ZOOM_ROOM: f32 = 1300.0;
/// Between a row's words and what sets it.
pub(super) const COLUMN_GAP: f32 = 24.0;
/// What a text is typed into, a shortcut, and a slider with its number.
const TEXT_WIDTH: f32 = 260.0;
const SHORTCUT_WIDTH: f32 = 220.0;
const SLIDER_WIDTH: f32 = 248.0;
/// A list of choices, at least and at most.
const CHOICE_WIDTH: [f32; 2] = [width::NUMBER, 240.0];
/// The lines of a row at least: its name, and what explains it.
const TITLE_LINE: f32 = 20.0;
const HELP_LINE: f32 = 18.0;
/// The least width of a card with a color and its name.
const COLOR_CARD: f32 = 112.0;
/// So many of them stand beside each other at the most.
const COLOR_COLUMNS: usize = 6;
/// So many short choices stand beside each other in place of a list that opens, and so many letters are short.
const BESIDE: [usize; 2] = [2, 3];
const SHORT: usize = 13;
/// A row that isn't as wide as this has what sets it below its words, unless that is small.
const NARROW: f32 = 480.0;
/// Over the heading of a section.
const OVER_HEADING: f32 = space::APART - space::HAIR;
/// The same over the first one, which has the line below the search above it and no row.
const OVER_FIRST: f32 = 16.0;
/// How long a revealed row flashes, as `SettingRow.FLASH_TIME` does.
pub(super) const FLASH_SECONDS: f32 = 0.8;
/// How bright a flash starts, of the accent's own alpha, as `SettingRow.FLASH_STRENGTH` does.
pub(super) const FLASH_STRENGTH: f32 = 0.3;

/// How much of a flash is left with `left` seconds to go: one at the start and none at the end, eased in
/// quadratic (`InQuad`, from 1 to 0) as the C# row does.
pub(super) fn flash_strength(left: f32) -> f32 {
    let spent = (1.0 - left / FLASH_SECONDS).clamp(0.0, 1.0);
    1.0 - spent * spent
}
pub(super) const SCROLLBAR: f32 = 8.0;

/// What the page tells the program, taken with `SettingsPage::take_events`.
#[derive(Clone, Debug, PartialEq)]
pub enum SettingsEvent {
    /// A setting changed on the page, already given to its source.
    Changed { key: String, value: Value },
    /// A setting's reset pressed, already done in its source.
    Reset { key: String },
    /// One of a setting's buttons pressed, by its key and which.
    Button { key: String, which: usize },
    /// Another of the scopes in the head was chosen, one of the links below the sections pressed, or a button of the foot.
    Scope(usize),
    Link(usize),
    Foot(usize),
    /// Reset all settings asked for. The program asks whoever's there first and calls `SettingsPage::reset_all` if
    /// they say yes.
    ResetAllAsked,
    /// A change was refused, with why.
    Refused { key: String, why: String },
    /// The page's close or Escape.
    Close,
}

/// Where the keyboard is in the page.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) enum Focus {
    #[default]
    None,
    Search,
    /// A link of the sections down the left, by its section (or `COMMON_LINK`).
    Nav(String),
    /// The row of a setting, by its place in the page's settings.
    Row(usize),
    /// A heading of a part down the left, by the part's name and which of its headings it is (a part whose sections
    /// are not together has a heading over each run of them, as in `SettingsPage.AddNavLink`).
    Part(String, usize),
    /// A panel of the program, by its place in the page's panels.
    Panel(usize),
    /// A scope in the head, a link below the sections or a button of the foot.
    Around(Chrome),
}

/// A place the keyboard goes to in the column of rows: a row, or a panel of the program.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Stop {
    Row(usize),
    Panel(usize),
}

pub(super) const COMMON_LINK: &str = "@common";

/// What a pointer or the keyboard can act on in a row.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Target {
    Title,
    Reset,
    Toggle,
    Dropdown,
    /// One of a few short choices that stand beside each other.
    Segment(usize),
    Number,
    Slider,
    Text,
    Shortcut,
    ShortcutClear,
    Component(usize),
    Chip(usize),
    Card(usize),
    Button(usize),
    ListItem(usize),
    ListRemove(usize),
    ListAdd,
    PairItem(usize),
    PairRemove(usize),
    PairAdd,
    EditorOk,
    EditorCancel,
    /// The button after a row's status.
    StatusAction,
}

/// A thing in the page's column of rows.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Entry {
    Heading(String),
    Row(usize),
    Advanced(String),
    /// A component of the program shown as (part of) a section, by its place in the panels.
    Panel(usize),
    Nothing,
}

/// A line of a row being typed into.
pub(super) struct Editor {
    pub setting: usize,
    pub target: Target,
    pub fields: Vec<LineEdit>,
    pub active: usize,
    /// Seconds since the last key, a text box is told about once typing has rested.
    pub idle: f32,
    pub unsent: bool,
}

/// A dropdown that is open.
pub(super) struct OpenDropdown {
    pub setting: usize,
    pub highlight: usize,
    /// The first option in the list's viewport, for a list longer than `DROPDOWN_ROWS`.
    pub first: usize,
    pub(super) swipe: horizon_input::SwipeSteps,
}

/// How many options a dropdown shows before it scrolls.
pub(super) const DROPDOWN_ROWS: usize = 10;

/// A slider being dragged, or a shortcut waiting for its key.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Capture {
    Slider(usize),
    Shortcut(usize),
    /// A flag row pressed down, toggled on release only while still inside that row.
    FlagRow(usize),
    /// The search box being selected over with the pointer down.
    SearchDrag,
    /// The rows' scroll bar being dragged, by how far down the thumb it was taken.
    Scrollbar(f32),
}

pub(super) struct LayoutCache {
    pub key: (u32, u32, u64, usize),
    /// The language the heights were measured in; a language that changed lays the rows out again.
    pub locale: crate::localization::Locale,
    pub tops: Vec<f32>,
    pub heights: Vec<f32>,
    pub total: f32,
    /// Where in the entries each row is, by its setting's index, so one row measured again is found without a search.
    pub row_at: HashMap<usize, usize>,
}

/// What a row says besides its controls, wrapped to the room it has.
pub(super) struct TextBlock {
    pub title_h: f32,
    pub help: Vec<Range<usize>>,
    /// What the sentence says as shown, the lines of `help` are ranges of it.
    pub help_text: String,
    pub choice_help: String,
    pub choice_lines: Vec<Range<usize>>,
    pub status: String,
    pub status_lines: Vec<Range<usize>>,
    /// What the button after the status says, `None` for no button.
    pub action: Option<String>,
    pub height: f32,
}

pub(super) struct RowGeo {
    pub pad_x: f32,
    /// Where its name begins.
    pub top: f32,
    pub text_w: f32,
    pub control: Rect,
    pub block: TextBlock,
    pub height: f32,
}

/// The parts of the page around its rows.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Chrome {
    Close,
    SearchClear,
    Scope(usize),
    Link(usize),
    Foot(usize),
    /// The funnel at the end of the search.
    Filter,
    NavLink(String),
    /// A part's heading down the left: its name and which of its headings (0 the first) when its sections are not
    /// all together and it is listed again after the sections between.
    NavPart(String, usize),
}

/// Where the parts of the page are.
pub(super) struct PageFrame {
    pub search: Rect,
    pub rows: Rect,
    pub nav: Option<Rect>,
    /// The program's links below the sections.
    pub links: Option<Rect>,
    pub row_left: f32,
    pub row_w: f32,
}

type KeyText = Box<dyn Fn(&str) -> Option<String>>;

/// A button after a row's status, what it says and what it does when it is pressed.
#[derive(Clone)]
pub struct StatusAction {
    pub label: String,
    pub invoke: Rc<dyn Fn()>,
}

impl StatusAction {
    pub fn new(label: impl Into<String>, invoke: impl Fn() + 'static) -> Self {
        Self {
            label: label.into(),
            invoke: Rc::new(invoke),
        }
    }
}

/// A settings page. Add sources, then put it in a `Ui` and read its events.
pub struct SettingsPage {
    pub(super) texts: SettingsTexts,
    pub(super) title: String,
    pub(super) settings: Vec<UiSetting>,
    pub(super) sources: Vec<Box<dyn SettingsSource>>,
    pub(super) source_of: HashMap<String, usize>,
    pub(super) values: HashMap<String, Value>,
    pub(super) defaults: HashMap<String, Value>,
    pub(super) modified: HashSet<String>,

    /// Whether the sections are listed down the left. A page in a side panel hasn't the room.
    pub show_nav: bool,
    /// Whether the page has a title row with an x of its own that closes it.
    pub show_close: bool,
    /// Whether a click on a section's heading folds its rows away and opens them again.
    pub collapsible_sections: bool,
    /// Condensed label/value rows for an inspector.
    pub compact_rows: bool,
    /// Whether a right click on a row offers to copy its value rather than its key and its line.
    pub copy_values: bool,
    /// Whether Escape closes the page even while a search has something typed, rather than emptying it first.
    pub close_on_escape_with_search: bool,
    /// Whether the page asks before every change is reset (a `SettingsEvent::ResetAllAsked`) rather than doing it.
    pub ask_before_reset_all: bool,
    /// The keys of the settings people change the most, in the order they're shown.
    pub common: Vec<String>,
    /// The part the page is for, a search ranks its rows a little over the rest.
    pub home_part: Option<String>,
    /// Chooses a preferred part for particular search words.
    pub search_home_part_of: Option<Box<dyn Fn(&[String]) -> Option<String>>>,
    /// Where a section goes among the others, lower first. Equal ones keep the order they came in.
    pub group_order: Option<Box<dyn Fn(&str) -> i32>>,
    /// A short note a row has in a pill after its key, asked again every time a row is shown.
    pub note_of: Option<KeyText>,
    /// A line below the row explaining the current result.
    pub status_of: Option<KeyText>,
    /// A button after a row's status, asked for while the row has one.
    pub status_action_of: Option<Box<dyn Fn(&str) -> Option<StatusAction>>>,
    /// Explains why a setting cannot be edited, `None` when its controls are enabled.
    pub disabled_reason_of: Option<KeyText>,
    /// Whether a setting is left off the page altogether.
    pub hidden_of: Option<Box<dyn Fn(&str) -> bool>>,
    /// Explains why a card or dropdown choice cannot be selected, by the key and the choice.
    pub choice_disabled_reason_of: Option<Box<dyn Fn(&str, &str) -> Option<String>>>,
    /// Paints a card's preview with the setting key and choice, only called for visible cards.
    pub card_preview_of: Option<Box<dyn Fn(&str, &str, &mut Canvas, Rect)>>,

    pub(super) around: Around,
    zoom_asked: f32,
    pub(super) zoom: f32,
    pub(super) search: LineEdit,
    pub(super) focus: Focus,
    pub(super) editor: Option<Editor>,
    pub(super) dropdown: Option<OpenDropdown>,
    pub(super) capture: Option<Capture>,
    pub(super) folded: HashSet<String>,
    pub(super) advanced_open: HashSet<String>,
    pub(super) collapsed_parts: HashSet<String>,
    /// The parts a search unfolded, to be folded again when it is emptied, unless they were folded by hand since.
    search_opened: HashSet<String>,
    /// The search the folded parts were looked into for, so typing on in the same search doesn't unfold them again.
    expanded_for: Option<String>,
    pub(super) sections: Vec<String>,
    pub(super) entries: Vec<Entry>,
    pub(super) found_by: HashMap<usize, String>,
    pub(super) found_count: usize,
    pub(super) query: Query,
    pub(super) scroll: f32,
    pub(super) nav_scroll: f32,
    pub(super) glide: Glide,
    pub(super) nav_glide: Glide,
    pub(super) scrolled_before: Option<(f32, f32)>,
    pub(super) ranked_for: Option<String>,
    pub(super) layout: RefCell<Option<LayoutCache>>,
    pub(super) revision: u64,
    metrics: SettingsMetrics,
    theme_metrics: SettingsMetrics,
    overrides: MetricOverrides,
    pub(super) help_shown: bool,
    /// The theme the runtime (or the host) gave last, for what the page makes later.
    pub(super) theme: Option<Theme>,
    /// The folding the host shares between pages, with the version of it this page has seen.
    state: Option<SettingsState>,
    /// Whether the page had the keyboard at the last update, to land it in the search when the page gets it.
    pub(super) had_keyboard: bool,
    state_seen: u64,
    /// The settings whose value changed since the rows were last measured. Their rows are measured again on their
    /// own, unless something the program supplies could have changed any row.
    pub(super) touched: RefCell<Vec<usize>>,
    pub(super) events: Vec<SettingsEvent>,
    pub(super) flash: Option<(usize, f32)>,
    /// The menu a right click or the funnel opened, while it is open.
    pub(super) popup: Option<Popup>,
    /// What the program shows as sections of its own, and the one a click is in the middle of.
    pub(super) panels: Vec<PanelSlot>,
    pub(super) panel_active: Option<usize>,
    /// The panel the keyboard was last given to through `PanelFocus`, so it is told when the keyboard leaves it.
    pub(super) panel_entered: Option<usize>,
    /// What the pointer is resting on says, kept up to date as it moves.
    pub(super) tip: String,
    /// Where the page is to be put back to once it is laid out: the section and how far the rows are scrolled.
    pub(super) restoring: Option<(Option<String>, f32)>,
    /// Where `go_to` or `reveal` was sent before the first layout, gone to once there is one.
    pub(super) awaiting: Option<Entry>,
    pub(super) hover: Option<(usize, Target)>,
    pub(super) hover_chrome: Option<Chrome>,
    pub(super) current_group: Option<String>,
    pub(super) stale: bool,
    pub(super) last_bounds: Rect,
    pub(super) last_font: Option<Font>,
    /// Where the caret of the line being typed into was painted, for the system's input method.
    pub(super) caret_at: Cell<Option<Rect>>,
    /// Text a key or a click copied, handed to the clipboard by the next event's context.
    pub(super) copied: Option<String>,
    /// The first stroke of a chord being entered and the seconds it has waited for a second.
    pub(super) chord_first: Option<(KeyStroke, f32)>,
}

impl Default for SettingsPage {
    fn default() -> Self {
        Self::new()
    }
}

impl SettingsPage {
    pub fn new() -> Self {
        let texts = SettingsTexts::default();
        Self {
            title: texts.title.clone(),
            texts,
            settings: Vec::new(),
            sources: Vec::new(),
            source_of: HashMap::new(),
            values: HashMap::new(),
            defaults: HashMap::new(),
            modified: HashSet::new(),
            show_nav: true,
            show_close: false,
            collapsible_sections: false,
            compact_rows: false,
            copy_values: false,
            close_on_escape_with_search: false,
            ask_before_reset_all: false,
            common: Vec::new(),
            home_part: None,
            search_home_part_of: None,
            group_order: None,
            note_of: None,
            status_of: None,
            status_action_of: None,
            popup: None,
            panels: Vec::new(),
            panel_active: None,
            panel_entered: None,
            tip: String::new(),
            restoring: None,
            awaiting: None,
            disabled_reason_of: None,
            hidden_of: None,
            choice_disabled_reason_of: None,
            card_preview_of: None,
            around: Around::default(),
            zoom_asked: 1.0,
            zoom: 1.0,
            search: LineEdit::default(),
            focus: Focus::None,
            editor: None,
            dropdown: None,
            capture: None,
            folded: HashSet::new(),
            advanced_open: HashSet::new(),
            collapsed_parts: HashSet::new(),
            search_opened: HashSet::new(),
            expanded_for: None,
            sections: Vec::new(),
            entries: Vec::new(),
            found_by: HashMap::new(),
            found_count: 0,
            query: Query::default(),
            scroll: 0.0,
            nav_scroll: 0.0,
            glide: Glide::default(),
            nav_glide: Glide::default(),
            scrolled_before: None,
            ranked_for: None,
            layout: RefCell::new(None),
            revision: 0,
            metrics: SettingsMetrics::default(),
            theme_metrics: SettingsMetrics::default(),
            overrides: MetricOverrides::default(),
            help_shown: false,
            theme: None,
            state: None,
            had_keyboard: false,
            state_seen: 0,
            touched: RefCell::new(Vec::new()),
            events: Vec::new(),
            flash: None,
            hover: None,
            hover_chrome: None,
            current_group: None,
            stale: true,
            last_bounds: Rect::ZERO,
            last_font: None,
            caret_at: Cell::new(None),
            copied: None,
            chord_first: None,
        }
    }

    // ----- what the page holds -------------------------------------------------------------------------------

    /// A page over a source's settings, in the order the source has them.
    pub fn with_source(mut self, source: impl SettingsSource + 'static) -> Self {
        self.add_source(Box::new(source));
        self
    }

    /// Adds a source: its settings go after the ones the page has, in their order, and what a setting is is asked of it.
    pub fn add_source(&mut self, mut source: Box<dyn SettingsSource>) {
        source.reload();
        let (index, first) = (self.sources.len(), self.settings.len());
        for setting in source.settings() {
            // No two sections share a key, the first source to have one answers for it
            if !self.source_of.contains_key(&setting.key) {
                self.source_of.insert(setting.key.clone(), index);
                self.settings.push(setting.clone());
            }
        }
        self.sources.push(source);
        // What the other sources hold is on the page already.
        self.read_values(first);
        self.revision += 1;
        self.stale = true;
        self.rebuild();
    }

    /// Puts the parts in the order given (what a setting's group says before its dot), the ones not named after them in
    /// the order they came. Settings keep their order inside a part.
    pub fn order_parts(&mut self, parts: &[&str]) {
        let general = self.texts.general.clone();
        let mut keyed: Vec<(usize, usize, UiSetting)> = std::mem::take(&mut self.settings)
            .into_iter()
            .enumerate()
            .map(|(at, setting)| {
                let part = part_of(&setting.group, &general);
                let rank = parts.iter().position(|p| *p == part).unwrap_or(parts.len());
                (rank, at, setting)
            })
            .collect();
        keyed.sort_by_key(|(rank, at, _)| (*rank, *at));
        self.settings = keyed.into_iter().map(|(_, _, setting)| setting).collect();
        self.stale = true;
        self.revision += 1;
    }

    pub fn settings(&self) -> &[UiSetting] {
        &self.settings
    }
    pub fn setting(&self, key: &str) -> Option<&UiSetting> {
        self.settings.iter().find(|s| s.key == key)
    }
    pub(super) fn index_of(&self, key: &str) -> Option<usize> {
        self.settings.iter().position(|s| s.key == key)
    }

    pub fn texts(&self) -> &SettingsTexts {
        &self.texts
    }
    pub fn set_texts(&mut self, texts: SettingsTexts) {
        if self.title == self.texts.title {
            self.title = texts.title.clone();
        }
        self.texts = texts;
        self.stale = true;
        self.revision += 1;
    }
    pub fn title(&self) -> &str {
        &self.title
    }
    pub fn set_title(&mut self, title: impl Into<String>) {
        self.title = title.into();
    }

    /// How much bigger than the theme's the page draws its text and the controls and columns round it, 1 as it
    /// comes. A program drawn small on a big screen zooms its settings so they're read without leaning in.
    pub fn zoom(&self) -> f32 {
        self.zoom_asked
    }
    pub fn set_zoom(&mut self, zoom: f32) {
        self.zoom_asked = zoom.clamp(1.0, 4.0);
        self.fit_zoom(self.last_bounds.width);
    }
    /// The zoom the page is drawn at now, `zoom()` or less on a page too narrow for it.
    pub fn zoom_now(&self) -> f32 {
        self.zoom
    }
    pub(super) fn fit_zoom(&mut self, width: f32) {
        let fit = if width > 0.0 {
            (width / ZOOM_ROOM).clamp(1.0, self.zoom_asked)
        } else {
            self.zoom_asked
        };
        if (fit - self.zoom).abs() >= 0.02 {
            self.zoom = fit;
            self.revision += 1;
        }
    }

    /// What a setting is now, as its source says it.
    pub fn value_of(&self, key: &str) -> Option<&Value> {
        self.values.get(key)
    }
    /// Whether a setting differs from its default value.
    pub fn is_modified(&self, key: &str) -> bool {
        self.modified.contains(key)
    }
    /// A setting's default value, which its reset restores.
    pub fn default_of(&self, key: &str) -> Option<&Value> {
        self.defaults.get(key)
    }

    /// Reads what every setting is now from its source, after a file changed somewhere else, and shows it.
    pub fn refresh(&mut self) {
        for source in &mut self.sources {
            source.reload();
        }
        self.refresh_values();
    }

    fn refresh_values(&mut self) {
        self.values.clear();
        self.defaults.clear();
        self.modified.clear();
        self.read_values(0);
        self.revision += 1;
        self.stale = true;
        self.rebuild();
    }

    /// Asks the sources for what the settings from `first` on are.
    fn read_values(&mut self, first: usize) {
        for setting in &self.settings[first..] {
            let Some(source) = self
                .source_of
                .get(&setting.key)
                .and_then(|at| self.sources.get(*at))
            else {
                continue;
            };
            if let Some(value) = source.get(&setting.key) {
                self.values.insert(setting.key.clone(), value);
            }
            if let Some(value) = source.default_value(&setting.key) {
                self.defaults.insert(setting.key.clone(), value);
            }
            if source.is_modified(&setting.key) {
                self.modified.insert(setting.key.clone());
            }
        }
    }

    /// The events since the last call, in order.
    pub fn take_events(&mut self) -> Vec<SettingsEvent> {
        std::mem::take(&mut self.events)
    }

    // ----- changing --------------------------------------------------------------------------------------------

    /// Why a setting can't be edited now, `None` when it can. Empty for a setting that is only to read.
    pub fn disabled_reason(&self, key: &str) -> Option<String> {
        if self.setting(key).is_some_and(|setting| setting.read_only) {
            return Some(String::new());
        }
        self.disabled_reason_of.as_ref().and_then(|of| of(key))
    }

    /// A setting set as the page would set it: checked, given to its source and told as an event. False when the
    /// value isn't one the setting can be, with the reason as a `SettingsEvent::Refused`.
    pub fn enter(&mut self, key: &str, value: Value) -> bool {
        let Some(index) = self.index_of(key) else {
            return false;
        };
        if self.disabled_reason(key).is_some() {
            return false;
        }
        self.change(index, value)
    }

    pub(super) fn change(&mut self, index: usize, value: Value) -> bool {
        let setting = self.settings[index].clone();
        let value = match setting.coerce(&value) {
            Ok(value) => value,
            Err(why) => {
                self.events.push(SettingsEvent::Refused {
                    key: setting.key,
                    why,
                });
                return false;
            }
        };
        if let Some(choice) = value.as_str()
            && matches!(setting.kind, SettingKind::Choice | SettingKind::Cards)
            && self
                .choice_disabled_reason_of
                .as_ref()
                .is_some_and(|of| of(&setting.key, choice).is_some())
        {
            return false;
        }
        if values_same(self.values.get(&setting.key), Some(&value)) {
            return true;
        }
        if let Some(source) = self
            .source_of
            .get(&setting.key)
            .and_then(|at| self.sources.get_mut(*at))
        {
            source.set(&setting.key, value.clone());
        }
        self.refresh_one(&setting.key);
        self.events.push(SettingsEvent::Changed {
            key: setting.key,
            value,
        });
        true
    }

    /// The section of the source a setting is read from and written in (the file's `[section]`), `None` for a key no
    /// source has. A key two sources have is the first one's.
    pub fn source_section_of(&self, key: &str) -> Option<String> {
        self.source_of
            .get(key)
            .and_then(|at| self.sources.get(*at))
            .map(|source| source.section().to_owned())
    }

    fn refresh_one(&mut self, key: &str) {
        let Some(source) = self.source_of.get(key).and_then(|at| self.sources.get(*at)) else {
            return;
        };
        match source.get(key) {
            Some(value) => {
                self.values.insert(key.to_owned(), value);
            }
            None => {
                self.values.remove(key);
            }
        }
        if source.is_modified(key) {
            self.modified.insert(key.to_owned());
        } else {
            self.modified.remove(key);
        }
        match self.index_of(key) {
            Some(at) => self.touched.borrow_mut().push(at),
            None => self.revision += 1,
        }
        self.stale = true;
    }

    /// A setting's reset pressed, back to its default value. False, with nothing told, for a setting that isn't on the
    /// page, can't be changed or is already what its default is.
    pub fn reset(&mut self, key: &str) -> bool {
        let (Some(at), Some(index)) = (self.source_of.get(key).copied(), self.index_of(key)) else {
            return false;
        };
        if self.settings[index].read_only {
            return false;
        }
        let was_modified = self.modified.contains(key);
        let was = self.values.get(key).cloned();
        self.sources[at].reset(key);
        // What was being typed or picked for it is the old value's
        if self.editor.as_ref().is_some_and(|e| e.setting == index) {
            self.editor = None;
        }
        if self.dropdown.as_ref().is_some_and(|d| d.setting == index) {
            self.dropdown = None;
        }
        if matches!(self.capture, Some(Capture::Shortcut(i)) if i == index) {
            self.capture = None;
            self.chord_first = None;
        }
        self.refresh_one(key);
        if !was_modified && values_same(was.as_ref(), self.values.get(key)) {
            return false;
        }
        self.events.push(SettingsEvent::Reset {
            key: key.to_owned(),
        });
        true
    }

    /// The keyboard taken away from the page: what is being typed is told to its setting, an open dropdown closes and
    /// a shortcut or a drag that was waiting is let go.
    pub(super) fn blur(&mut self) {
        self.commit_editor();
        self.dropdown = None;
        self.capture = None;
        self.chord_first = None;
        self.hover = None;
        self.hover_chrome = None;
    }

    /// One of a setting's buttons pressed, told to its source and to the program.
    pub(super) fn press_button(&mut self, key: &str, which: usize) {
        if let Some(at) = self.source_of.get(key).copied() {
            self.sources[at].press(key, which);
        }
        self.events.push(SettingsEvent::Button {
            key: key.to_owned(),
            which,
        });
    }

    /// The keys of the settings that differ from their default, of a part or of every one.
    pub fn modified_keys(&self, part: Option<&str>) -> Vec<String> {
        self.settings
            .iter()
            .filter(|s| self.modified.contains(&s.key))
            .filter(|s| part.is_none_or(|part| part_of(&s.group, &self.texts.general) == part))
            .map(|s| s.key.clone())
            .collect()
    }

    /// Every setting of a section reset, how many there were.
    pub fn reset_section(&mut self, group: &str) -> usize {
        let keys: Vec<String> = self
            .settings
            .iter()
            .filter(|s| s.group == group && self.modified.contains(&s.key))
            .map(|s| s.key.clone())
            .collect();
        keys.iter().filter(|key| self.reset(key)).count()
    }

    /// Every setting of a part reset, how many there were.
    pub fn reset_part(&mut self, part: &str) -> usize {
        let keys = self.modified_keys(Some(part));
        keys.iter().filter(|key| self.reset(key)).count()
    }

    /// Asks for every change to be reset when the page asks first, and does it when it doesn't. What the program says
    /// yes to is `reset_all`.
    pub fn ask_reset_all(&mut self) {
        if self.ask_before_reset_all {
            self.events.push(SettingsEvent::ResetAllAsked);
        } else {
            self.reset_all();
        }
    }

    /// Every setting that differs from its default reset, how many there were.
    pub fn reset_all(&mut self) -> usize {
        let keys = self.modified_keys(None);
        keys.iter().filter(|key| self.reset(key)).count()
    }

    /// What a setting's reset says it puts back, "Reset to 4", "Reset to On" or a choice's label.
    pub fn reset_text(&self, key: &str) -> String {
        let (Some(setting), Some(usual)) = (self.setting(key), self.defaults.get(key)) else {
            return self.texts.reset_to_default.clone();
        };
        match self.said_value(setting, usual) {
            Some(said_text) => SettingsTexts::fill(&self.texts.reset_to, &[("value", &said_text)]),
            None => self.texts.reset_to_default.clone(),
        }
    }

    /// A value as the page says it, "On", "15 px" or a choice's label. `None` for one that is empty.
    pub(super) fn said_value(&self, setting: &UiSetting, value: &Value) -> Option<String> {
        let text = match value {
            Value::Bool(on) => if *on { &self.texts.on } else { &self.texts.off }.clone(),
            Value::Number(n) if setting.slider => said(setting, *n as f32),
            Value::Number(n) => {
                let written = setting.number_text(*n as f32);
                if setting.unit.is_empty() { written } else { format!("{written} {}", setting.unit) }
            }
            Value::String(text) if !setting.choices.is_empty() => setting.label_of(text),
            Value::String(text) => text.clone(),
            Value::Object(_) => pairs_of(Some(value)).into_iter().map(|(name, value)| format!("{name} = {value}")).collect::<Vec<_>>().join(", "),
            _ => list_items(Some(value)).join(", "),
        };
        (!text.is_empty()).then_some(text)
    }

    /// Whether a row's controls are faint, its switch is off or it can't be edited.
    pub(super) fn parent_off(&self, setting: &UiSetting) -> bool {
        let on = self.values.get(&setting.depends_on);
        !setting.depends_on.is_empty()
            && match on {
                Some(Value::String(chosen)) if !setting.depends_value.is_empty() => *chosen != setting.depends_value,
                on => matches!(on, Some(Value::Bool(false))),
            }
    }

    /// Whether it stands on the page without a search for it.
    fn is_there(&self, setting: &UiSetting) -> bool {
        !(setting.goes_away && self.parent_off(setting))
    }

    // ----- what the search leaves ------------------------------------------------------------------------------

    pub fn search_text(&self) -> &str {
        self.search.text()
    }

    /// Types a search as if it was typed in the box.
    pub fn set_search(&mut self, typed: &str) {
        self.restoring = None;
        self.awaiting = None;
        self.search.set_text(typed);
        self.search_changed();
    }

    pub(super) fn search_changed(&mut self) {
        let typed = self.search.text().to_owned();
        let was = self.query.searching;
        let searching = !typed.trim().is_empty();
        if searching && !was {
            self.scrolled_before = Some((self.scroll, self.nav_scroll));
        }
        self.stale = true;
        self.rebuild();
        if searching && self.ranked_for.as_deref() != Some(typed.as_str()) {
            self.scroll = 0.0;
        }
        self.ranked_for = searching.then_some(typed);
        self.fold_for_search();
        // Emptied, the page goes back to where it was before the search, unless a row has the keyboard
        if was
            && !searching
            && let Some((rows, nav)) = self.scrolled_before.take()
            && !matches!(self.focus, Focus::Row(_))
        {
            self.scroll = rows;
            self.nav_scroll = nav;
        }
    }

    /// A search opens the folded parts it found something in, and emptied folds them again. A part folded by hand
    /// while the search is up stays folded until the search is another.
    fn fold_for_search(&mut self) {
        if !self.query.searching {
            self.refold_after_search();
            return;
        }
        let text = self.search.text().to_owned();
        if self.expanded_for.as_deref() == Some(text.as_str()) {
            return;
        }
        self.expanded_for = Some(text);
        let general = self.texts.general.clone();
        let hit_parts: HashSet<String> = self
            .entries
            .iter()
            .filter_map(|entry| match entry {
                Entry::Row(at) => Some(part_of(&self.settings[*at].group, &general)),
                _ => None,
            })
            .collect();
        for part in hit_parts {
            if self.collapsed_parts.remove(&part) {
                self.search_opened.insert(part);
            }
        }
    }

    /// The parts a search opened folded again, for a search that is over.
    fn refold_after_search(&mut self) {
        self.expanded_for = None;
        for part in self.search_opened.drain() {
            self.collapsed_parts.insert(part);
        }
    }

    /// What the line at the end of the search says, "3 settings found", empty while nothing is typed.
    pub fn found_text(&self) -> String {
        if self.query.searching {
            resolved(&self.texts.found(self.found_count)).into_owned()
        } else {
            String::new()
        }
    }
    /// Whether the page says a search found nothing.
    pub fn says_nothing_found(&self) -> bool {
        self.entries.first() == Some(&Entry::Nothing)
    }
    /// What the page says when a search finds nothing.
    pub fn nothing_text(&self) -> String {
        resolved(&SettingsTexts::fill(
            &self.texts.nothing_found,
            &[("query", self.search.text().trim())],
        ))
        .into_owned()
    }
    /// The keys of the rows showing in the order they are down the page, for what a search put first.
    pub fn keys_shown(&self) -> Vec<String> {
        self.entries
            .iter()
            .filter_map(|entry| match entry {
                Entry::Row(i) => Some(self.settings[*i].key.clone()),
                _ => None,
            })
            .collect()
    }
    /// What a search found a row by when it isn't anywhere the row shows, the keyword or the choice it was.
    pub fn found_by_of(&self, key: &str) -> Option<&str> {
        self.found_by.get(&self.index_of(key)?).map(String::as_str)
    }

    pub fn is_folded(&self, group: &str) -> bool {
        self.folded.contains(group)
    }
    /// A section folded away by a click on its heading, or opened again.
    pub fn toggle_section(&mut self, group: &str) {
        if !self.folded.remove(group) {
            self.folded.insert(group.to_owned());
        }
        self.folding_changed();
        self.stale = true;
        self.rebuild();
    }
    pub fn is_part_collapsed(&self, part: &str) -> bool {
        self.collapsed_parts.contains(part)
    }
    /// A part folded or opened, as Left and Right on its heading do. A part folded while the keyboard is on one of its
    /// links leaves the keyboard on the heading.
    pub fn set_part_collapsed(&mut self, part: &str, collapsed: bool) {
        if self.collapsed_parts.contains(part) != collapsed {
            self.toggle_part(part);
        } else if self.search_opened.remove(part) {
            self.folding_changed();
        }
        if collapsed
            && let Focus::Nav(group) = &self.focus
            && part_of(group, &self.texts.general) == part
        {
            let run = self.heading_run_of(group);
            self.focus = Focus::Part(part.to_owned(), run);
        }
    }
    /// Shares this page's folding (the parts folded down the left, the sections folded and the advanced ones open)
    /// with the pages that were given the same state, and opens as they left it. The first page with a
    /// [`home_part`](Self::home_part) given a state that has never been used folds the other parts, the way the C#
    /// page's first one of a run does. Nothing outside the state is shared, two hosts' pages never see each other.
    pub fn use_state(&mut self, state: SettingsState) {
        let fresh = state.version() == 0 && state.snapshot() == Snapshot::default();
        self.state = Some(state);
        if fresh {
            self.folding_changed();
        } else {
            self.state_seen = u64::MAX;
        }
        self.stale = true;
    }

    /// The state the page shares its folding through, if it was given one.
    pub fn state(&self) -> Option<&SettingsState> {
        self.state.as_ref()
    }

    /// Hands the page's folding to the state it shares, after a change. What a search opened is folded as far as the
    /// state goes, it is only open while the search is.
    fn folding_changed(&mut self) {
        let Some(state) = &self.state else {
            return;
        };
        let mut parts: std::collections::BTreeSet<String> =
            self.collapsed_parts.iter().cloned().collect();
        parts.extend(self.search_opened.iter().cloned());
        self.state_seen = state.store(Snapshot {
            parts,
            sections: self.folded.iter().cloned().collect(),
            advanced: self.advanced_open.iter().cloned().collect(),
        });
    }

    /// Takes in what another page with the same state changed, and has the first open fold the other parts.
    fn sync_state(&mut self) {
        let Some(state) = self.state.clone() else {
            return;
        };
        if let Some(home) = self.home_part.clone() {
            let mut parts: Vec<String> = Vec::new();
            for setting in &self.settings {
                let part = part_of(&setting.group, &self.texts.general);
                if !parts.contains(&part) {
                    parts.push(part);
                }
            }
            state.first_open(&home, &parts);
        }
        if state.version() == self.state_seen {
            return;
        }
        let snapshot = state.snapshot();
        self.collapsed_parts = snapshot
            .parts
            .into_iter()
            .filter(|part| !self.search_opened.contains(part))
            .collect();
        self.folded = snapshot.sections.into_iter().collect();
        self.advanced_open = snapshot.advanced.into_iter().collect();
        self.state_seen = state.version();
        self.stale = true;
    }

    pub fn toggle_part(&mut self, part: &str) {
        // Folded or opened by hand, it stays so when the search is over
        self.search_opened.remove(part);
        if !self.collapsed_parts.remove(part) {
            self.collapsed_parts.insert(part.to_owned());
        }
        self.folding_changed();
    }
    /// Folds every part but the one given down the left, so the sections of all of them fit.
    pub fn fold_other_parts(&mut self, keep: &str) {
        for part in self.parts() {
            if part != keep {
                self.search_opened.remove(&part);
                self.collapsed_parts.insert(part);
            }
        }
        self.folding_changed();
    }
    pub fn is_advanced_open(&self, group: &str) -> bool {
        self.advanced_open.contains(group)
    }
    pub fn toggle_advanced(&mut self, group: &str) {
        if !self.advanced_open.remove(group) {
            self.advanced_open.insert(group.to_owned());
        }
        self.folding_changed();
        self.stale = true;
        self.rebuild();
    }

    /// The headings down the left in order, one over each run of sections of the same part, so a part whose sections
    /// are not together is in it more than once (`SettingsPage.PartsShown`).
    pub fn parts_shown(&self) -> Vec<String> {
        self.nav_runs()
            .into_iter()
            .map(|(part, _, _)| part)
            .collect()
    }
    /// The parts in the order the sections come.
    pub fn parts(&self) -> Vec<String> {
        let mut parts: Vec<String> = Vec::new();
        for group in &self.sections {
            let part = part_of(group, &self.texts.general);
            if !parts.contains(&part) {
                parts.push(part);
            }
        }
        parts
    }
    /// The sections in the order they are made in, including the ones a search leaves nothing in.
    pub fn sections(&self) -> &[String] {
        &self.sections
    }
    /// The sections that have a heading showing, in the order down the page.
    pub fn sections_shown(&self) -> Vec<String> {
        self.entries
            .iter()
            .filter_map(|entry| match entry {
                Entry::Heading(group) => Some(group.clone()),
                _ => None,
            })
            .collect()
    }
    /// What a section is called, its name or the general one for none.
    pub fn group_title(&self, group: &str) -> String {
        if group.is_empty() {
            self.texts.general.clone()
        } else {
            group.to_owned()
        }
    }

    /// The sections, entries and ranking made again after anything changed what is shown.
    pub(super) fn rebuild(&mut self) {
        self.sync_state();
        if !self.stale {
            return;
        }
        self.stale = false;
        self.revision += 1;
        // Sections in the order they came, by the program's order when it has one
        let mut sections: Vec<String> = Vec::new();
        for setting in &self.settings {
            if !sections.contains(&setting.group) {
                sections.push(setting.group.clone());
            }
        }
        if let Some(order) = &self.group_order {
            sections.sort_by_key(|group| order(group));
        }
        // The sections that are only a panel come after the ones with settings in them
        for slot in &self.panels {
            if !sections.contains(&slot.group) {
                sections.push(slot.group.clone());
            }
        }
        self.sections = sections;

        let query = Query::parse(self.search.text());
        let searching = query.searching;
        let home = self
            .search_home_part_of
            .as_ref()
            .and_then(|of| of(&query.words))
            .or_else(|| self.home_part.clone());
        let mut visible: Vec<(usize, i32)> = Vec::new();
        self.found_by.clear();
        for (at, setting) in self.settings.iter().enumerate() {
            if self
                .hidden_of
                .as_ref()
                .is_some_and(|hidden| hidden(&setting.key))
            {
                continue;
            }
            if !searching && !self.is_there(setting) {
                continue;
            }
            let modified = self.modified.contains(&setting.key);
            let common = self.common.contains(&setting.key);
            if !query.leaves(setting, modified, common) {
                continue;
            }
            let score = if query.words.is_empty() {
                0
            } else {
                search::row_rank(setting, &query.words, home.as_deref(), &self.texts.general)
            };
            visible.push((at, score));
            if !query.words.is_empty()
                && let Some(by) = search::found_by(setting, &query.words)
            {
                self.found_by.insert(at, by);
            }
        }

        let mut entries: Vec<Entry> = Vec::new();
        let mut count = 0;
        if query.only_common {
            // The commonly used are one list from all over, in their own order, under no headings
            for key in &self.common {
                if let Some(at) = self.index_of(key)
                    && visible.iter().any(|(v, _)| *v == at)
                {
                    entries.push(Entry::Row(at));
                    count += 1;
                }
            }
        } else {
            let rows: Vec<(usize, &str, i32)> = visible
                .iter()
                .map(|(at, score)| (*at, self.settings[*at].group.as_str(), *score))
                .collect();
            let (groups, ranked) = search::rank(&self.sections, &rows, !query.words.is_empty());
            for group in &groups {
                let in_group: Vec<usize> = ranked
                    .iter()
                    .map(|r| r.index)
                    .filter(|at| self.settings[*at].group == *group)
                    .collect();
                if in_group.is_empty() {
                    continue;
                }
                entries.push(Entry::Heading(group.clone()));
                // A folded section keeps its heading and hides its rows, till a search looks in it
                if !searching && self.folded.contains(group) {
                    continue;
                }
                // The panel of a section with rows comes under them
                let panels = self.panels_shown_in(&query, group);
                let advanced_rows: Vec<usize> = in_group
                    .iter()
                    .copied()
                    .filter(|at| self.settings[*at].advanced)
                    .collect();
                if !searching && !advanced_rows.is_empty() {
                    for at in in_group.iter().filter(|at| !self.settings[**at].advanced) {
                        entries.push(Entry::Row(*at));
                        count += 1;
                    }
                    entries.push(Entry::Advanced(group.clone()));
                    if self.advanced_open.contains(group) {
                        for at in &advanced_rows {
                            entries.push(Entry::Row(*at));
                            count += 1;
                        }
                    }
                } else {
                    for at in &in_group {
                        entries.push(Entry::Row(*at));
                        count += 1;
                    }
                }
                entries.extend(panels.into_iter().map(Entry::Panel));
            }
            // A section that is only a panel, put where the search ranks the sections it has rows in last
            let with_rows: HashSet<&str> = visible
                .iter()
                .map(|(at, _)| self.settings[*at].group.as_str())
                .collect();
            for group in &self.sections {
                if with_rows.contains(group.as_str()) {
                    continue;
                }
                let panels = self.panels_shown_in(&query, group);
                if panels.is_empty() {
                    continue;
                }
                entries.push(Entry::Heading(group.clone()));
                if !searching && self.folded.contains(group) {
                    continue;
                }
                entries.extend(panels.into_iter().map(Entry::Panel));
            }
        }
        if entries.is_empty() && searching {
            entries.push(Entry::Nothing);
        }
        self.entries = entries;
        self.found_count = count;
        self.query = query;
        // The row the keyboard was on may have left
        let lost = match self.focus {
            Focus::Row(at) => !self.entries.contains(&Entry::Row(at)),
            Focus::Panel(at) => !self.entries.contains(&Entry::Panel(at)),
            _ => false,
        };
        if lost {
            self.focus = Focus::None;
            self.editor = None;
            self.dropdown = None;
        }
    }

    // ----- going about -----------------------------------------------------------------------------------------

    /// The section whose heading is at or above the top of the rows, kept up as the rows scroll.
    pub(super) fn update_current_group(&mut self) {
        let top = self.scroll + 8.0;
        let found = {
            let layout = self.layout.borrow();
            let Some(layout) = layout.as_ref() else {
                return;
            };
            let mut current: Option<String> = None;
            for (entry, y) in self.entries.iter().zip(&layout.tops) {
                if let Entry::Heading(group) = entry {
                    if *y <= top || current.is_none() {
                        current = Some(group.clone());
                    } else {
                        break;
                    }
                }
            }
            current
        };
        if found.is_some() {
            self.current_group = found;
        }
    }

    /// Where the page is now, the section lit down the left, what's typed in the search and how far the rows are
    /// scrolled, for a program to open it there again the next time (`restore`).
    pub fn place(&self) -> (Option<String>, String, f32) {
        (
            self.current_group.clone(),
            self.search.text().to_owned(),
            self.scroll,
        )
    }

    /// The page put back where it was (`place`): the search typed again, its section gone to and the rows scrolled as
    /// they were, once the page is laid out. Going anywhere else first (`go_to`, `reveal`, `set_search`) wins over it.
    pub fn restore(&mut self, group: Option<&str>, query: &str, offset: f32) {
        self.set_search(query);
        self.restoring = Some((group.map(str::to_owned), offset));
    }

    /// Whether the page is still to put itself back where it was.
    pub fn restoring(&self) -> bool {
        self.restoring.is_some()
    }

    /// Whether somebody is in the middle of something on the page that a page built anew would take from under them:
    /// a value being typed, a choice or a menu that is open, a shortcut or a drag that is waited for.
    pub fn is_busy(&self) -> bool {
        self.editor.is_some()
            || self.dropdown.is_some()
            || self.capture.is_some()
            || self.chord_first.is_some()
            || self.panel_active.is_some()
            || self.popup.as_ref().is_some_and(|popup| popup.widget.is_open())
    }

    /// Goes on where another page was, for a program that builds its page again because the settings on it changed:
    /// what is typed in the search and in a value, the row with the keyboard, the folding and how far the rows are
    /// scrolled. What was changed and nobody has taken yet with [`Self::take_events`] is told by the new page. Rows are known by
    /// their keys, so they may stand elsewhere in the new page.
    pub fn take_over(&mut self, mut before: Self) {
        self.events.splice(0..0, std::mem::take(&mut before.events));
        if self.around == Around::default() {
            self.around = before.around.clone();
        }
        self.folded = before.folded.clone();
        self.advanced_open = before.advanced_open.clone();
        self.collapsed_parts = before.collapsed_parts.clone();
        self.search_opened = before.search_opened.clone();
        self.expanded_for = before.expanded_for.clone();
        self.search = before.search.clone();
        self.ranked_for = before.ranked_for.clone();
        self.scrolled_before = before.scrolled_before;
        self.nav_scroll = before.nav_scroll;
        self.had_keyboard = before.had_keyboard;
        self.help_shown = before.help_shown;
        self.current_group = before.current_group.clone();
        self.folding_changed();
        let row = |at: usize| self.index_of(&before.settings.get(at)?.key);
        let focus = match &before.focus {
            Focus::Row(at) => row(*at).map(Focus::Row),
            Focus::Panel(_) => before
                .focused_panel()
                .and_then(|group| self.panels.iter().position(|slot| slot.group == group))
                .map(Focus::Panel),
            other => Some(other.clone()),
        };
        let editor = before.editor.as_ref().and_then(|editor| row(editor.setting));
        let flash = before.flash.and_then(|(at, left)| Some((row(at)?, left)));
        let awaiting = match &before.awaiting {
            Some(Entry::Row(at)) => row(*at).map(Entry::Row),
            Some(Entry::Heading(group)) => Some(Entry::Heading(group.clone())),
            _ => None,
        };
        self.focus = focus.unwrap_or_default();
        self.flash = flash;
        self.stale = true;
        self.rebuild();
        // The rows go back to the same pixel while the ones above are the same, else to the same section
        let group = before.current_group.as_deref();
        if before.layout.borrow().is_none() {
            self.restoring = before.restoring.clone();
            self.awaiting = awaiting;
        } else if group.map(|group| self.keys_above(group)) == group.map(|group| before.keys_above(group)) {
            self.restoring = Some((None, before.scroll));
        } else {
            self.awaiting = group.map(|group| Entry::Heading(group.to_owned()));
        }
        if let (Some(setting), Some(editor)) = (editor, before.editor)
            && self.focus == Focus::Row(setting)
        {
            self.editor = Some(Editor { setting, ..editor });
        }
    }

    /// The rows over a section's heading by their keys, `None` for a section that isn't showing.
    fn keys_above(&self, group: &str) -> Option<Vec<&str>> {
        let heading = |entry: &Entry| matches!(entry, Entry::Heading(shown) if shown == group);
        let at = self.entries.iter().position(heading)?;
        let rows = self.entries[..at].iter().filter_map(|entry| match entry {
            Entry::Row(row) => Some(self.settings[*row].key.as_str()),
            _ => None,
        });
        Some(rows.collect())
    }

    /// The section shown at the top of the rows now.
    pub fn current_group(&self) -> Option<&str> {
        self.current_group.as_deref()
    }

    /// How far the rows are scrolled.
    pub fn scroll_offset(&self) -> f32 {
        self.scroll
    }

    /// The rows scrolled so a section's heading is at the top. False for a section nothing of which is showing.
    pub fn go_to(&mut self, group: &str) -> bool {
        self.restoring = None;
        self.rebuild();
        self.unfold_part_of(group);
        let Some(at) = self
            .entries
            .iter()
            .position(|entry| matches!(entry, Entry::Heading(g) if g == group))
        else {
            return false;
        };
        self.await_layout(Entry::Heading(group.to_owned()));
        let top = self
            .layout
            .borrow()
            .as_ref()
            .and_then(|layout| layout.tops.get(at).copied());
        if let Some(top) = top {
            self.scroll = top.min(self.max_scroll());
        }
        self.current_group = Some(group.to_owned());
        true
    }

    /// A page that was never laid out can't scroll yet: `sync` goes to `entry` after its first layout.
    fn await_layout(&mut self, entry: Entry) {
        self.awaiting = self.layout.borrow().is_none().then_some(entry);
    }

    fn unfold_part_of(&mut self, group: &str) {
        let part = part_of(group, &self.texts.general);
        self.search_opened.remove(&part);
        self.collapsed_parts.remove(&part);
        self.folding_changed();
    }

    /// Goes straight to one setting by its key: its section unfolded, a search that hid it emptied, scrolled to,
    /// flashed and the keyboard on it. False for a key the page hasn't got.
    pub fn reveal(&mut self, key: &str) -> bool {
        self.restoring = None;
        let Some(index) = self.index_of(key) else {
            return false;
        };
        let group = self.settings[index].group.clone();
        self.folded.remove(&group);
        if self.settings[index].advanced {
            self.advanced_open.insert(group.clone());
        }
        self.folding_changed();
        self.stale = true;
        self.rebuild();
        if !self.entries.contains(&Entry::Row(index)) {
            self.search.set_text("");
            self.stale = true;
            self.rebuild();
            self.ranked_for = None;
            self.refold_after_search();
        }
        self.unfold_part_of(&group);
        self.commit_editor();
        self.focus = Focus::Row(index);
        self.flash = Some((index, FLASH_SECONDS));
        self.await_layout(Entry::Row(index));
        self.scroll_to_row(index);
        self.entries.contains(&Entry::Row(index))
    }

    /// The rows scrolled just enough to have a setting's row in sight, a row too tall for it at its top.
    pub(super) fn scroll_to_row(&mut self, index: usize) {
        self.scroll_to_entry(&Entry::Row(index));
    }

    /// The rows scrolled just enough to have an entry in sight.
    pub(super) fn scroll_to_entry(&mut self, entry: &Entry) {
        let Some(at) = self.entries.iter().position(|e| e == entry) else {
            return;
        };
        let (top, height) = {
            let layout = self.layout.borrow();
            match layout.as_ref() {
                Some(layout) if at < layout.tops.len() => (layout.tops[at], layout.heights[at]),
                _ => return,
            }
        };
        let view = self.rows_view_height();
        if top < self.scroll {
            self.scroll = top;
        } else if top + height > self.scroll + view {
            self.scroll = (top + height - view).min(top).max(0.0);
        }
    }

    pub(super) fn rows_view_height(&self) -> f32 {
        self.frame(self.last_bounds).rows.height
    }

    /// The most the rows can scroll.
    pub(super) fn max_scroll(&self) -> f32 {
        let total = self.layout.borrow().as_ref().map_or(0.0, |l| l.total);
        (total - self.rows_view_height()).max(0.0)
    }

    /// The key of the row the keyboard is in, `None` when it is in none.
    pub fn focused_key(&self) -> Option<&str> {
        match self.focus {
            Focus::Row(at) => self.settings.get(at).map(|s| s.key.as_str()),
            _ => None,
        }
    }
    /// The section whose link down the left has the keyboard.
    pub fn focused_section(&self) -> Option<&str> {
        match &self.focus {
            Focus::Nav(group) => Some(group),
            _ => None,
        }
    }
    /// The key of the setting a line is being typed into, `None` while nothing is.
    pub fn editing_key(&self) -> Option<&str> {
        self.editor
            .as_ref()
            .map(|editor| self.settings[editor.setting].key.as_str())
    }

    /// What is typed in the line being typed into (the one with the caret of a setting with several), `None` while
    /// nothing is.
    pub fn editing_text(&self) -> Option<&str> {
        self.editor
            .as_ref()
            .and_then(|editor| editor.fields.get(editor.active))
            .map(|field| field.text())
    }

    /// The key of the setting whose dropdown is open, `None` while none is.
    pub fn open_dropdown_key(&self) -> Option<&str> {
        self.dropdown
            .as_ref()
            .map(|open| self.settings[open.setting].key.as_str())
    }

    /// The key of the shortcut setting waiting for a key chord, `None` while none is.
    pub fn capturing_key(&self) -> Option<&str> {
        match self.capture {
            Some(Capture::Shortcut(at)) => self.settings.get(at).map(|s| s.key.as_str()),
            _ => None,
        }
    }

    /// Whether the first stroke of a chord has been pressed and the second is waited for.
    pub fn chord_pending(&self) -> bool {
        self.chord_first.is_some()
    }

    pub fn search_has_keyboard(&self) -> bool {
        self.focus == Focus::Search
    }

    /// The rows showing, in the order they're down the page.
    pub(super) fn rows_showing(&self) -> Vec<usize> {
        self.entries
            .iter()
            .filter_map(|entry| match entry {
                Entry::Row(at) => Some(*at),
                _ => None,
            })
            .collect()
    }

    /// Whether the keyboard has something to set in a row: one that can't be edited (its reason is shown beside it) or
    /// has nothing but a button list with no buttons is passed over by Up, Down, Tab, Home and End, the way the C#
    /// page's `RowsWithControls` leaves out rows with nothing focusable in them.
    pub(super) fn row_has_controls(&self, index: usize) -> bool {
        let setting = &self.settings[index];
        self.disabled_reason(&setting.key).is_none()
            && !(setting.buttons_only && setting.buttons.is_empty())
    }

    /// The rows showing that have something to set them, in the order they're down the page.
    pub(super) fn rows_with_controls(&self) -> Vec<usize> {
        self.rows_showing()
            .into_iter()
            .filter(|at| self.row_has_controls(*at))
            .collect()
    }

    /// The places the keyboard goes to down the rows, in order: every row showing that has something to set and
    /// every panel showing.
    pub(super) fn stops_showing(&self) -> Vec<Stop> {
        self.entries
            .iter()
            .filter_map(|entry| match entry {
                Entry::Row(at) if self.row_has_controls(*at) => Some(Stop::Row(*at)),
                Entry::Row(_) => None,
                Entry::Panel(at) => Some(Stop::Panel(*at)),
                _ => None,
            })
            .collect()
    }

    /// The keyboard given to the first row showing (a panel when that is all there is), as Down in the search does.
    /// False when nothing is showing to have it.
    pub fn focus_first_row(&mut self) -> bool {
        self.rebuild();
        match self.stops_showing().first().copied() {
            Some(stop) => {
                self.focus_stop(stop);
                true
            }
            None => false,
        }
    }

    pub(super) fn focus_stop(&mut self, stop: Stop) {
        self.focus_stop_from(stop, false);
    }

    /// The keyboard given to a stop, coming from below it when `back` (it matters to a panel with places of its own).
    pub(super) fn focus_stop_from(&mut self, stop: Stop, back: bool) {
        match stop {
            Stop::Row(at) => self.focus_row(at),
            Stop::Panel(at) => self.focus_panel_from(at, back),
        }
    }

    /// The keyboard given to a panel of the program: what is typed and pressed goes to it first.
    pub(super) fn focus_panel(&mut self, index: usize) {
        self.focus_panel_from(index, false);
    }

    pub(super) fn focus_panel_from(&mut self, index: usize, back: bool) {
        self.commit_editor();
        self.dropdown = None;
        self.focus = Focus::Panel(index);
        self.panel_active = Some(index);
        self.enter_panel(index, back);
        self.scroll_to_entry(&Entry::Panel(index));
    }

    /// The section whose panel has the keyboard, `None` when none has.
    pub fn focused_panel(&self) -> Option<&str> {
        match self.focus {
            Focus::Panel(at) => self.panels.get(at).map(|slot| slot.group.as_str()),
            _ => None,
        }
    }

    /// The part whose heading down the left has the keyboard, `None` when none has.
    pub fn focused_part(&self) -> Option<&str> {
        match &self.focus {
            Focus::Part(part, _) => Some(part),
            _ => None,
        }
    }

    /// The keyboard given to a part's heading down the left. False while the heading isn't showing.
    pub fn focus_part(&mut self, part: &str) -> bool {
        self.rebuild();
        if !self.show_nav || !self.parts().iter().any(|each| each == part) {
            return false;
        }
        self.commit_editor();
        self.dropdown = None;
        self.focus = Focus::Part(part.to_owned(), 0);
        self.keep_nav_in_view();
        true
    }

    /// The places the keyboard goes to down the left in the order they're listed: Commonly used, the parts' headings
    /// and the links of the parts that are open.
    pub(super) fn nav_stops(&self) -> Vec<Focus> {
        let links = (0..self.around.links.len()).map(|at| Focus::Around(Chrome::Link(at)));
        self.nav_items()
            .into_iter()
            .filter_map(|item| match item.chrome {
                Chrome::NavLink(group) => Some(Focus::Nav(group)),
                Chrome::NavPart(part, run) => Some(Focus::Part(part, run)),
                _ => None,
            })
            .chain(links)
            .collect()
    }

    /// The keyboard given to a place down the left, the list scrolled to have it in sight.
    pub(super) fn focus_nav_stop(&mut self, stop: Focus) {
        self.commit_editor();
        self.dropdown = None;
        self.focus = stop;
        self.keep_nav_in_view();
    }

    /// The list down the left scrolled just enough to have the place the keyboard is on in sight.
    pub(super) fn keep_nav_in_view(&mut self) {
        let Some(nav) = self.frame(self.last_bounds).nav else {
            return;
        };
        let at = self.nav_stops().iter().position(|stop| *stop == self.focus);
        // The program's links below the sections are always in sight.
        let Some(place) = at.and_then(|at| self.nav_rects(nav, &self.nav_items()).get(at).copied()) else {
            return;
        };
        if place.y < nav.y {
            self.nav_scroll -= nav.y - place.y;
        } else if place.bottom() > nav.bottom() {
            self.nav_scroll += place.bottom() - nav.bottom();
        }
        self.nav_scroll = self.nav_scroll.max(0.0);
    }

    pub(super) fn focus_row(&mut self, index: usize) {
        self.commit_editor();
        self.dropdown = None;
        self.focus = Focus::Row(index);
        self.scroll_to_row(index);
    }

    /// The keyboard given to the search with all of it picked out to type over.
    pub fn focus_search(&mut self) {
        self.commit_editor();
        self.dropdown = None;
        self.focus = Focus::Search;
        self.search.select_all();
    }

    /// The keyboard moved a row down (or up with a negative) from the row that has it. From outside the rows it goes
    /// to the first one, and up from the first it goes back to the search. False when there was nowhere to go.
    pub fn move_row(&mut self, delta: i32) -> bool {
        self.rebuild();
        let stops = self.stops_showing();
        let here = match self.focus {
            Focus::Row(at) => Some(Stop::Row(at)),
            Focus::Panel(at) => Some(Stop::Panel(at)),
            _ => None,
        };
        let Some(from) = here.and_then(|here| stops.iter().position(|stop| *stop == here)) else {
            // A row that has lost its controls (it was disabled with the keyboard on it) goes on to the stop after it
            // or before it, where it stands down the page, not back to the top
            if let Some(here) = here
                && let Some(place) = self.entries.iter().position(|entry| match (entry, here) {
                    (Entry::Row(at), Stop::Row(row)) => *at == row,
                    (Entry::Panel(at), Stop::Panel(panel)) => *at == panel,
                    _ => false,
                })
            {
                let stop_place = |stop: &Stop| {
                    self.entries.iter().position(|entry| match (entry, stop) {
                        (Entry::Row(at), Stop::Row(row)) => at == row,
                        (Entry::Panel(at), Stop::Panel(panel)) => at == panel,
                        _ => false,
                    })
                };
                let target = if delta > 0 {
                    stops
                        .iter()
                        .find(|stop| stop_place(stop).is_some_and(|p| p > place))
                } else {
                    stops
                        .iter()
                        .rev()
                        .find(|stop| stop_place(stop).is_some_and(|p| p < place))
                };
                return match target {
                    Some(stop) => {
                        self.focus_stop_from(*stop, delta < 0);
                        true
                    }
                    None if delta < 0 => {
                        self.focus_search();
                        true
                    }
                    None => false,
                };
            }
            return delta > 0 && self.focus_first_row();
        };
        let to = from as i64 + i64::from(delta);
        if to < 0 {
            self.focus_search();
            return true;
        }
        match stops.get(to as usize) {
            Some(stop) => {
                self.focus_stop_from(*stop, delta < 0);
                true
            }
            None => false,
        }
    }

    /// The page gone to the next section showing (or the one before with a negative) from the one the keyboard is in,
    /// the one at the top when it's in none, and the keyboard put on its first row. False when there's no section that
    /// way.
    pub fn move_section(&mut self, delta: i32) -> bool {
        self.rebuild();
        let groups = self.sections_shown();
        if groups.is_empty() || delta == 0 {
            return false;
        }
        let from = match self.focus {
            Focus::Row(at) => Some(self.settings[at].group.clone()),
            Focus::Panel(at) => self.panels.get(at).map(|slot| slot.group.clone()),
            _ => self.current_group.clone(),
        };
        let at = from.and_then(|from| groups.iter().position(|g| *g == from));
        let to = match at {
            None if delta > 0 => 0,
            None => groups.len() - 1,
            Some(at) => {
                let moved = at as i64 + i64::from(delta.signum());
                if moved < 0 || moved as usize >= groups.len() {
                    return false;
                }
                moved as usize
            }
        };
        self.enter_section(&groups[to]);
        true
    }

    pub(super) fn enter_section(&mut self, group: &str) {
        self.go_to(group);
        let first = self
            .rows_with_controls()
            .into_iter()
            .find(|at| self.settings[*at].group == group);
        if let Some(first) = first {
            self.commit_editor();
            self.dropdown = None;
            self.focus = Focus::Row(first);
            return;
        }
        // A section that is only a panel has the keyboard on its panel
        let panel = self.entries.iter().find_map(|entry| match entry {
            Entry::Panel(at) if self.panels[*at].group == group => Some(*at),
            _ => None,
        });
        if let Some(panel) = panel {
            self.focus_panel(panel);
        }
    }

    /// The keyboard given to the sections down the left, on the one lit (or the first showing). While every part is
    /// folded and no link is showing it goes to the first part's heading, and to Commonly used while that is what the
    /// search is.
    pub fn focus_nav(&mut self) -> bool {
        self.rebuild();
        if !self.show_nav {
            return false;
        }
        let links = self.nav_links();
        let common_is_stop = links.iter().any(|link| link == COMMON_LINK)
            && (self.query.only_common || links.len() == 1);
        let target = if common_is_stop {
            Some(Focus::Nav(COMMON_LINK.to_owned()))
        } else {
            links
                .iter()
                .find(|link| Some(link.as_str()) == self.current_group.as_deref())
                .or_else(|| links.iter().find(|link| *link != COMMON_LINK))
                .map(|link| Focus::Nav(link.clone()))
                .or_else(|| {
                    self.parts()
                        .first()
                        .map(|part| Focus::Part(part.clone(), 0))
                })
        };
        match target {
            Some(stop) => {
                self.focus_nav_stop(stop);
                true
            }
            None => false,
        }
    }

    /// The links down the left in the order they're listed, the commonly used first.
    pub(super) fn nav_links(&self) -> Vec<String> {
        let mut links = Vec::new();
        if self.common.iter().any(|key| self.index_of(key).is_some()) {
            links.push(COMMON_LINK.to_owned());
        }
        let shown = self.sections_shown();
        // In the order the sections are listed, which is the order down the page
        for group in &self.sections {
            let part = part_of(group, &self.texts.general);
            if !self.collapsed_parts.contains(&part) && shown.contains(group) {
                links.push(group.clone());
            }
        }
        links
    }

    /// The headings of the parts down the left in order, one over each run of sections of the same part (a part whose
    /// sections are not together, as a panel's section put last may make it, has a heading again after the sections
    /// between). Each is the part, which of its headings it is, and the sections of its run.
    pub(super) fn nav_runs(&self) -> Vec<(String, usize, Vec<String>)> {
        let mut runs: Vec<(String, usize, Vec<String>)> = Vec::new();
        for group in &self.sections {
            let part = part_of(group, &self.texts.general);
            match runs.last_mut() {
                Some((last, _, groups)) if *last == part => groups.push(group.clone()),
                _ => {
                    let run = runs.iter().filter(|(each, _, _)| *each == part).count();
                    runs.push((part, run, vec![group.clone()]));
                }
            }
        }
        runs
    }

    /// Which of its part's headings a section is under.
    pub(super) fn heading_run_of(&self, group: &str) -> usize {
        self.nav_runs()
            .into_iter()
            .find(|(_, _, groups)| groups.iter().any(|each| each == group))
            .map_or(0, |(_, run, _)| run)
    }

    /// How many settings of some sections differ from their default, or how many rows a search found in them: what a
    /// heading says of its run.
    pub(super) fn groups_count(&self, counts: &HashMap<&str, usize>, groups: &[String]) -> usize {
        groups.iter().filter_map(|group| counts.get(group.as_str())).sum()
    }

    /// The same by the name of the section.
    pub(super) fn counts(&self) -> HashMap<&str, usize> {
        let mut counts = HashMap::new();
        let mut count = |at: usize| *counts.entry(self.settings[at].group.as_str()).or_insert(0) += 1;
        if self.query.searching {
            for entry in &self.entries {
                if let Entry::Row(at) = entry {
                    count(*at);
                }
            }
        } else if !self.modified.is_empty() {
            (0..self.settings.len()).filter(|at| self.modified.contains(&self.settings[*at].key)).for_each(count);
        }
        counts
    }

    /// How many settings of a part differ from their default, or how many rows a search found in it.
    pub fn part_count(&self, part: &str) -> usize {
        if self.query.searching {
            self.entries
                .iter()
                .filter_map(|entry| match entry {
                    Entry::Row(at) => Some(*at),
                    _ => None,
                })
                .filter(|at| part_of(&self.settings[*at].group, &self.texts.general) == part)
                .count()
        } else {
            self.modified_keys(Some(part)).len()
        }
    }

    // ----- editing a line --------------------------------------------------------------------------------------

    pub(super) fn begin_edit(&mut self, index: usize, target: Target) {
        self.commit_editor();
        let setting = &self.settings[index];
        let value = self.values.get(&setting.key);
        let mut active = 0;
        let mut fields: Vec<LineEdit> = match (setting.kind, target) {
            (SettingKind::Number | SettingKind::Whole, _) => vec![LineEdit::new(match value {
                Some(Value::Number(n)) => setting.number_text(*n as f32),
                _ => String::new(),
            })],
            (SettingKind::Vec, target) => {
                if let Target::Component(at) = target {
                    active = at;
                }
                let numbers: Vec<f32> = match value {
                    Some(Value::Vector(v)) => v.clone(),
                    _ => Vec::new(),
                };
                (0..setting.component_count())
                    .map(|i| LineEdit::new(trim_number(numbers.get(i).copied().unwrap_or(0.0), 3)))
                    .collect()
            }
            (SettingKind::List, Target::ListItem(at)) => vec![LineEdit::new(
                list_items(value).get(at).cloned().unwrap_or_default(),
            )],
            (SettingKind::List, _) => vec![LineEdit::default()],
            (SettingKind::Pairs, Target::PairItem(at)) => {
                let (key, text) = pairs_of(value).get(at).cloned().unwrap_or_default();
                vec![LineEdit::new(key), LineEdit::new(text)]
            }
            (SettingKind::Pairs, _) => vec![LineEdit::default(), LineEdit::default()],
            _ => vec![LineEdit::new(match value {
                Some(Value::String(text)) => text.clone(),
                Some(Value::Number(n)) => trim_number(*n as f32, 3),
                _ => String::new(),
            })],
        };
        if let Some(field) = fields.get_mut(active) {
            field.select_all();
        }
        self.editor = Some(Editor {
            setting: index,
            target,
            fields,
            active,
            idle: 0.0,
            unsent: false,
        });
        self.focus = Focus::Row(index);
    }

    /// Starts typing into a row with a character already typed over what was there.
    pub(super) fn begin_edit_with(&mut self, index: usize, target: Target, typed: &str) {
        self.begin_edit(index, target);
        if let Some(editor) = self.editor.as_mut()
            && let Some(field) = editor.fields.get_mut(editor.active)
        {
            field.insert(typed);
            editor.unsent = true;
        }
    }

    /// What is typed in the line given to the setting, true when it was accepted.
    pub(super) fn send_editor(&mut self) -> bool {
        let Some(editor) = self.editor.as_ref() else {
            return true;
        };
        let (index, target) = (editor.setting, editor.target);
        let setting = self.settings[index].clone();
        let texts: Vec<String> = editor.fields.iter().map(|f| f.text().to_owned()).collect();
        let current = self.values.get(&setting.key).cloned();
        let refuse = |page: &mut Self, why: String| {
            page.events.push(SettingsEvent::Refused {
                key: setting.key.clone(),
                why,
            });
            false
        };
        let value = match setting.kind {
            SettingKind::Number | SettingKind::Whole => match texts[0].trim().parse::<f64>() {
                Ok(n) if n.is_finite() => Value::Number(setting.as_kept(n)),
                _ => return refuse(self, format!("{:?} isn't a number", texts[0])),
            },
            SettingKind::Vec => {
                let parsed: Option<Vec<f32>> =
                    texts.iter().map(|t| t.trim().parse::<f32>().ok()).collect();
                match parsed {
                    Some(numbers) => Value::Vector(numbers),
                    None => return refuse(self, "a vector consists of numbers".to_owned()),
                }
            }
            SettingKind::List => {
                let mut items = list_items(current.as_ref());
                match target {
                    Target::ListItem(at) if at < items.len() => items[at] = texts[0].clone(),
                    _ => items.push(texts[0].clone()),
                }
                list_value(items)
            }
            SettingKind::Pairs => {
                let mut pairs = pairs_of(current.as_ref());
                match target {
                    Target::PairItem(at) if at < pairs.len() => {
                        pairs[at] = (texts[0].clone(), texts[1].clone())
                    }
                    _ => pairs.push((texts[0].clone(), texts[1].clone())),
                }
                pairs_value(pairs)
            }
            _ => Value::String(texts[0].clone()),
        };
        let accepted = self.change(index, value);
        if let Some(editor) = self.editor.as_mut() {
            editor.unsent = false;
            editor.idle = 0.0;
        }
        accepted
    }

    /// The line being typed into told to the setting and closed. An empty new item is nothing.
    pub(super) fn commit_editor(&mut self) {
        let Some(editor) = self.editor.as_ref() else {
            return;
        };
        let adding = matches!(
            editor.target,
            Target::ListAdd | Target::ListItem(_) | Target::PairAdd | Target::PairItem(_)
        );
        let empty = editor.fields.iter().all(|f| f.is_empty());
        if !(adding && empty) {
            self.send_editor();
        }
        self.editor = None;
    }

    /// What is being typed into a value let go without telling the setting.
    pub fn cancel_editor(&mut self) {
        self.editor = None;
    }

    // ----- layout ----------------------------------------------------------------------------------------------

    pub(super) fn control_height(&self) -> f32 {
        self.metrics.control_height * self.zoom
    }
    pub(super) fn body_px(&self) -> f32 {
        self.metrics.body_text * self.zoom
    }
    pub(super) fn help_px(&self) -> f32 {
        self.metrics.help_text * self.zoom
    }
    /// The gap in a row's controls with the zoom on it.
    pub(super) fn row_gap(&self) -> f32 {
        self.metrics.row_gap * self.zoom
    }

    pub(super) fn radius(&self) -> f32 {
        self.metrics.radius * self.zoom
    }
    pub(super) fn card_radius(&self) -> f32 {
        self.metrics.card_radius * self.zoom
    }
    pub(super) fn card_inset(&self) -> f32 {
        self.metrics.card_inset * self.zoom
    }
    pub(super) fn icon_scale(&self) -> f32 {
        self.metrics.icon_scale
    }

    /// The sizes the page is made from: what the host fixed, else what the theme says, else the page's own.
    pub fn metrics(&self) -> SettingsMetrics {
        self.metrics
    }

    /// What the host fixed.
    pub fn overrides(&self) -> MetricOverrides {
        self.overrides
    }

    /// Fixes every size to what is given, laying the page out again when they changed. A size that isn't a number
    /// above zero is left to the theme. A theme that changes afterwards doesn't move a fixed size.
    pub fn set_metrics(&mut self, metrics: SettingsMetrics) {
        self.set_overrides(MetricOverrides {
            control_height: Some(metrics.control_height),
            row_gap: Some(metrics.row_gap),
            body_text: Some(metrics.body_text),
            help_text: Some(metrics.help_text),
            radius: Some(metrics.radius),
            card_radius: Some(metrics.card_radius),
            card_inset: Some(metrics.card_inset),
            icon_scale: Some(metrics.icon_scale),
        });
    }

    /// Fixes only the sizes given, the others stay with the theme.
    pub fn set_overrides(&mut self, overrides: MetricOverrides) {
        self.overrides = overrides.cleaned();
        self.apply_metrics();
    }

    /// Lets the theme decide every size again.
    pub fn reset_metrics(&mut self) {
        self.set_overrides(MetricOverrides::default());
    }

    /// Takes what a theme says. The runtime does it through `Widget::theme_changed` when the page is attached and
    /// whenever the effective theme changes; a host with a page outside a `Ui` calls it itself. It is made from the
    /// theme alone, so the same theme again, or another one, never adds to what an earlier one said.
    ///
    /// The widgets the page holds itself (a panel's, the menu it opens) are given the theme too, and a panel or menu
    /// made afterwards is given the one the page has, since the runtime only knows the page's own node.
    pub fn use_theme(&mut self, theme: &Theme) {
        self.theme = Some(*theme);
        self.theme_metrics = SettingsMetrics::from_theme(theme);
        self.apply_metrics();
        for slot in &mut self.panels {
            slot.content.theme_changed(theme);
        }
        if let Some(popup) = self.popup.as_mut() {
            popup.widget.theme_changed(theme);
        }
    }

    fn apply_metrics(&mut self) {
        let metrics = self.overrides.over(self.theme_metrics);
        if metrics != self.metrics {
            self.metrics = metrics;
            self.revision += 1;
            self.stale = true;
        }
    }

    /// Whether the keyboard help is up (F1 raises it for where the keyboard is; the next key puts it away).
    pub fn keyboard_help_shown(&self) -> bool {
        self.help_shown
    }

    fn nav_width(&self, width: f32) -> f32 {
        if width > 0.0 && width < 560.0 {
            (width * 0.37).min(152.0)
        } else {
            NAV_WIDTH * self.zoom
        }
    }

    /// The room between the edges of a row and what is in it, at the left and at the right.
    pub(super) fn edges(&self, row_w: f32) -> [f32; 2] {
        let [left, right] = if self.compact_rows {
            [space::GAP; 2]
        } else if row_w < NARROW * self.zoom {
            [space::EDGE; 2]
        } else {
            [space::APART + space::NEAR, space::APART]
        };
        [left * self.zoom, right * self.zoom]
    }

    /// Where the parts of the page are in a bounds.
    pub(super) fn frame(&self, b: Rect) -> PageFrame {
        let z = self.zoom;
        let head = self.head(b);
        let top = head.as_ref().map_or(b.y, |head| head.area.bottom());
        let bottom = self.foot(b).map_or(b.bottom(), |foot| foot.y).max(top);
        let nav_w = if self.show_nav { self.nav_width(b.width) } else { 0.0 };
        let side = Rect::new(b.x, top, nav_w, bottom - top);
        let links_h = self.links_height();
        let links = (self.show_nav && links_h > 0.0 && side.height > links_h * 3.0)
            .then(|| Rect::new(side.x, side.bottom() - links_h, side.width - line::THIN, links_h));
        let nav = self.show_nav.then(|| {
            let y = side.y + space::NEAR * z;
            let end = links.map_or(side.bottom(), |links| links.y);
            Rect::new(side.x, y, (side.width - line::THIN).max(0.0), (end - y).max(0.0))
        });
        let rows_x = b.x + nav_w;
        let rows_w = (b.width - nav_w).max(0.0);
        let row_w = rows_w.min(MAX_ROW * z).max(1.0);
        let mut y = top;
        let search = head.and_then(|head| head.search).unwrap_or_else(|| {
            let [left, right] = self.edges(row_w);
            let own = Rect::new(rows_x + left, y + space::GAP * z, (row_w - left - right).max(1.0), SEARCH_HEIGHT * z);
            y = own.bottom() + space::GAP * z;
            own
        });
        let rows = Rect::new(rows_x, y, rows_w, (bottom - y).max(0.0));
        PageFrame {
            search,
            rows,
            nav,
            links,
            row_left: rows_x,
            row_w,
        }
    }

    /// The row's text laid out: its name, its sentence and the lines under it.
    pub(super) fn text_block(&self, index: usize, text_w: f32, font: &Font) -> TextBlock {
        let setting = &self.settings[index];
        let title_h = (font.line_height(self.body_px()) + 4.0 * self.zoom).max(TITLE_LINE * self.zoom);
        let help_px = self.help_px();
        let line = self.help_line(font);
        let room = text_w.max(40.0);
        let help_text = if setting.help.is_empty() || self.compact_rows {
            String::new()
        } else {
            resolved(&self.help_for(setting)).into_owned()
        };
        let help = if help_text.is_empty() {
            Vec::new()
        } else {
            font.wrap(&help_text, help_px, room)
        };
        let choice_help = match (setting.kind, self.values.get(&setting.key)) {
            (SettingKind::Choice, Some(Value::String(chosen))) => {
                resolved(setting.help_of(chosen)).into_owned()
            }
            _ => String::new(),
        };
        let choice_lines = if choice_help.is_empty() {
            Vec::new()
        } else {
            font.wrap(&choice_help, help_px, room)
        };
        let status = self
            .status_text(&setting.key)
            .map(|text| resolved(&text).into_owned())
            .unwrap_or_default();
        let action = self
            .status_action_label(&setting.key)
            .map(|label| resolved(&label).into_owned());
        let status_lines = if status.is_empty() {
            Vec::new()
        } else {
            font.wrap(&status, help_px, room)
        };
        let lines =
            help.len() + choice_lines.len() + status_lines.len() + usize::from(action.is_some());
        TextBlock {
            title_h,
            height: title_h + lines as f32 * line + if lines > 0 { 2.0 * self.zoom } else { 0.0 },
            help,
            help_text,
            choice_help,
            choice_lines,
            status,
            status_lines,
            action,
        }
    }

    /// The height of a line that explains something.
    pub(super) fn help_line(&self, font: &Font) -> f32 {
        font.line_height(self.help_px()).max(HELP_LINE * self.zoom).round()
    }

    /// How high what sets a setting is when it has `width` to be in.
    pub(super) fn controls_height(&self, index: usize, width: f32, font: &Font) -> f32 {
        let setting = &self.settings[index];
        let z = self.zoom;
        let h = self.control_height();
        let buttons = if setting.buttons.is_empty() { 0.0 } else { h };
        if setting.buttons_only {
            return buttons.max(h);
        }
        let main = match setting.kind {
            SettingKind::Flags => {
                let rows = self.chip_rows(setting, width, font).len().max(1) as f32;
                let chip = h.max(24.0);
                rows * (chip + self.row_gap()) - self.row_gap()
            }
            SettingKind::Cards => {
                let (cols, _) = self.card_grid(setting, width);
                let rows = setting.choices.len().div_ceil(cols).max(1) as f32;
                rows * (self.card_height(setting) + self.card_gap(setting)) - self.card_gap(setting)
            }
            SettingKind::List => {
                let items = list_items(self.values.get(&setting.key)).len() as f32;
                (items + 1.0) * (h + 4.0 * z)
            }
            SettingKind::Pairs => {
                let items = pairs_of(self.values.get(&setting.key)).len() as f32;
                20.0 * z + (items + 1.0) * (h + 4.0 * z)
            }
            _ => h,
        };
        main + if buttons > 0.0 {
            buttons + self.row_gap()
        } else {
            0.0
        }
    }

    pub(super) fn card_height(&self, setting: &UiSetting) -> f32 {
        if setting.choice_colors.is_empty() { 64.0 * self.zoom } else { self.control_height() }
    }

    pub(super) fn card_gap(&self, setting: &UiSetting) -> f32 {
        if setting.choice_colors.is_empty() { self.row_gap() } else { space::NEAR * self.zoom }
    }

    /// How many columns of cards fit and how wide each is.
    pub(super) fn card_grid(&self, setting: &UiSetting, width: f32) -> (usize, f32) {
        let want = if setting.choice_card_columns > 0 {
            setting.choice_card_columns
        } else if setting.choice_colors.is_empty() {
            3
        } else {
            COLOR_COLUMNS
        };
        let gap = self.card_gap(setting);
        let least = if setting.choice_colors.is_empty() { 150.0 } else { COLOR_CARD } * self.zoom;
        let fit = (((width + gap) / (least + gap)).floor() as usize).max(1);
        let cols = want.min(fit).min(setting.choices.len().max(1)).max(1);
        (
            cols,
            ((width - gap * (cols - 1) as f32) / cols as f32).max(1.0),
        )
    }

    /// The chips of a flags row laid out in lines, by the choice each holds and how wide it is.
    pub(super) fn chip_rows(
        &self,
        setting: &UiSetting,
        width: f32,
        font: &Font,
    ) -> Vec<Vec<(usize, f32)>> {
        let mut rows: Vec<Vec<(usize, f32)>> = vec![Vec::new()];
        let mut used = 0.0;
        let gap = self.row_gap();
        for (at, choice) in setting.choices.iter().enumerate() {
            let wide =
                (font.measure(choice, self.body_px()).x + 38.0 * self.zoom).max(84.0 * self.zoom);
            if used + wide > width && rows.last().is_some_and(|row| !row.is_empty()) {
                rows.push(Vec::new());
                used = 0.0;
            }
            used += wide + gap;
            if let Some(row) = rows.last_mut() {
                row.push((at, wide));
            }
        }
        rows
    }

    /// The names of a choice whose few short ones stand beside each other, `None` for one that opens a list.
    pub(super) fn segments(&self, setting: &UiSetting) -> Option<Vec<String>> {
        let [least, most] = BESIDE;
        if setting.kind != SettingKind::Choice || !(least..=most).contains(&setting.choices.len()) {
            return None;
        }
        // One that can't be chosen has to say why, which only the list does.
        if let Some(refused) = &self.choice_disabled_reason_of
            && setting.choices.iter().any(|choice| refused(&setting.key, choice).is_some())
        {
            return None;
        }
        let names = setting.choices.iter().enumerate();
        let names: Vec<_> = names.map(|(at, choice)| resolved(&setting.label_at(Some(at), choice)).into_owned()).collect();
        names.iter().all(|name| name.chars().count() <= SHORT).then_some(names)
    }

    /// How wide what sets a setting is if it can stand beside its words, `None` for something that needs the whole row.
    fn control_width(&self, setting: &UiSetting, font: &Font) -> Option<f32> {
        if setting.buttons_only {
            Some(self.buttons_width(setting, font))
        } else if setting.sideways() {
            self.own_width(setting, font)
        } else {
            None
        }
    }

    /// How wide what sets a setting of this kind is, `None` for one that takes all the room there is.
    pub(super) fn own_width(&self, setting: &UiSetting, font: &Font) -> Option<f32> {
        let z = self.zoom;
        let px = self.body_px();
        let wide = |said: &str| font.measure(said, px).x;
        Some(match setting.kind {
            SettingKind::Flag => control::SWITCH[0] * z,
            SettingKind::Choice => {
                if let Some(names) = self.segments(setting) {
                    let one = names.iter().map(|name| wide(name)).fold(0.0, f32::max) + space::EDGE * 2.0 * z;
                    one * names.len() as f32
                } else {
                    // Only the longest one is measured, there may be hundreds of fonts.
                    let label = |at: usize| setting.choice_labels.get(at).filter(|label| !label.is_empty()).unwrap_or(&setting.choices[at]);
                    let longest = (0..setting.choices.len()).max_by_key(|at| label(*at).len());
                    let longest = longest.map_or(0.0, |at| wide(&resolved(&setting.label_at(Some(at), &setting.choices[at]))));
                    let [least, most] = CHOICE_WIDTH;
                    (longest + (space::GAP + space::APART + space::GAP) * z).clamp(least * z, most * z)
                }
            }
            SettingKind::Number | SettingKind::Whole if setting.slider && setting.most > setting.least => SLIDER_WIDTH * z,
            SettingKind::Number | SettingKind::Whole => {
                let ends = [setting.least, setting.most].map(|end| wide(&setting.number_text(end))).into_iter().fold(0.0, f32::max);
                (ends + self.unit_width(setting, font) + space::INNER * 2.0 * z).max(width::NUMBER * z)
            }
            SettingKind::Shortcut => SHORTCUT_WIDTH * z,
            SettingKind::Text | SettingKind::Secret => TEXT_WIDTH * z,
            _ => return None,
        })
    }

    /// The room of a number's unit behind it.
    pub(super) fn unit_width(&self, setting: &UiSetting, font: &Font) -> f32 {
        if setting.unit.is_empty() {
            0.0
        } else {
            font.measure(&setting.unit, self.body_px()).x + space::TIGHT * self.zoom
        }
    }

    /// The geometry of a row inside the rectangle it is given: the room its text has and where what sets it goes, which is at
    /// its right and in the middle of its height, or below its words where there isn't room for both.
    pub(super) fn row_geo(&self, index: usize, rect: Rect, font: &Font) -> RowGeo {
        let setting = &self.settings[index];
        let z = self.zoom;
        let [left, right] = self.edges(rect.width);
        let indent = if setting.depends_on.is_empty() { 0.0 } else { space::STEP * z };
        let pad_x = left + indent;
        let pad_y = (if self.compact_rows { space::NEAR } else { space::GAP + space::HAIR }) * z;
        let inner = (rect.width - pad_x - right).max(1.0);
        let own = self.control_width(setting, font);
        // A column of the same width for all of them in an inspector.
        let own = own.map(|own| if self.compact_rows { SHORTCUT_WIDTH * z } else { own });
        let most = if self.compact_rows {
            inner * 0.58
        } else if rect.width < NARROW * z {
            inner * 0.42
        } else {
            inner * 0.6
        };
        let beside = own.filter(|own| *own <= most || self.compact_rows).map(|own| own.min(most));
        let ctrl_h = self.control_height();
        let gap = (if self.compact_rows { GAP } else { COLUMN_GAP }) * z;
        let text_w = beside.map_or(inner, |beside| (inner - beside - gap).max(60.0 * z));
        let block = self.text_block(index, text_w, font);
        if let Some(wide) = beside {
            let height = pad_y * 2.0 + block.height.max(ctrl_h);
            let x = rect.right() - right - wide;
            return RowGeo {
                pad_x,
                top: rect.y + (height - block.height) * 0.5,
                text_w,
                control: Rect::new(x, rect.y + (height - ctrl_h) * 0.5, wide, ctrl_h),
                block,
                height,
            };
        }
        let under = space::INNER * z;
        let h = self.controls_height(index, inner, font);
        let top = rect.y + pad_y;
        RowGeo {
            pad_x,
            top,
            text_w,
            control: Rect::new(rect.x + pad_x, top + block.height + under, own.unwrap_or(inner).min(inner), h),
            height: pad_y * 2.0 + block.height + under + h,
            block,
        }
    }

    pub(super) fn heading_px(&self) -> f32 {
        self.body_px() * text::HEAD / text::NAME
    }

    /// The line of a section's name.
    pub(super) fn heading_line(&self) -> f32 {
        crate::look::parts::bold().line_height(self.heading_px()).ceil()
    }

    /// What the heading of a section says of its settings, `None` for a section that is only a panel of the program.
    pub(super) fn section_says(&self, group: &str) -> Option<String> {
        let own = || self.settings.iter().filter(|setting| setting.group == group && self.is_there(setting));
        let total = own().filter(|setting| !setting.buttons_only).count();
        let changed = own().filter(|setting| self.modified.contains(&setting.key)).count();
        (total > 0).then(|| resolved(&self.texts.section(changed, total)).into_owned())
    }

    /// How high an entry is with `row_w` to be in.
    fn entry_height(&self, entry: &Entry, font: &Font, row_w: f32) -> f32 {
        let z = self.zoom;
        match entry {
            Entry::Heading(group) => {
                let says = if self.section_says(group).is_some() { self.help_line(font) } else { 0.0 };
                let over = if self.entries.first() == Some(entry) { OVER_FIRST } else { OVER_HEADING };
                (over + space::INNER) * z + self.heading_line() + says
            }
            Entry::Advanced(_) => 30.0 * z,
            Entry::Nothing => 96.0 * z,
            Entry::Panel(i) => {
                let [left, right] = self.edges(row_w);
                self.panel_height(*i, font, (row_w - left - right).max(1.0))
            }
            Entry::Row(i) => {
                self.row_geo(*i, Rect::new(0.0, 0.0, row_w, 0.0), font)
                    .height
            }
        }
    }

    /// Lays the entries out for `row_w`. A page of thousands of settings is measured whole only when its width, zoom
    /// or entries change; a value that changed measures its own row again and adds the heights up from there. Text the
    /// program supplies for any row (a status line) could have changed with any value, so with those the rows are all
    /// measured again.
    pub(super) fn ensure_layout(&self, font: &Font, row_w: f32) {
        let key = (
            row_w.to_bits(),
            self.zoom.to_bits(),
            self.revision,
            self.entries.len(),
        );
        let touched = std::mem::take(&mut *self.touched.borrow_mut());
        let language = crate::localization::current();
        let current = self
            .layout
            .borrow()
            .as_ref()
            .is_some_and(|l| l.key == key && l.locale.same(&language));
        if current && touched.is_empty() {
            return;
        }
        let everything = self.status_of.is_some() || self.status_action_of.is_some();
        if current && !everything {
            let mut layout = self.layout.borrow_mut();
            if let Some(layout) = layout.as_mut() {
                let mut first = usize::MAX;
                for index in &touched {
                    let Some(&at) = layout.row_at.get(index) else {
                        continue;
                    };
                    layout.heights[at] = self.entry_height(&self.entries[at], font, row_w);
                    first = first.min(at);
                }
                if first != usize::MAX {
                    let mut y = layout.tops[first];
                    for at in first..self.entries.len() {
                        layout.tops[at] = y;
                        y += layout.heights[at];
                    }
                    layout.total = y + 24.0 * self.zoom;
                }
                return;
            }
        }
        let _time = SlowRender::scope("the settings", "measure");
        let mut tops = Vec::with_capacity(self.entries.len());
        let mut heights = Vec::with_capacity(self.entries.len());
        let mut row_at = HashMap::new();
        let mut y = 0.0;
        for (at, entry) in self.entries.iter().enumerate() {
            if let Entry::Row(i) = entry {
                row_at.insert(*i, at);
            }
            let h = self.entry_height(entry, font, row_w);
            tops.push(y);
            heights.push(h);
            y += h;
        }
        *self.layout.borrow_mut() = Some(LayoutCache {
            key,
            locale: language,
            tops,
            heights,
            total: y + 24.0 * self.zoom,
            row_at,
        });
    }

    /// The entries in sight: each one's place on screen, for painting and for finding what a pointer is over.
    pub(super) fn visible_entries(&self, b: Rect, font: &Font) -> Vec<(usize, Rect)> {
        let frame = self.frame(b);
        self.ensure_layout(font, frame.row_w);
        let layout = self.layout.borrow();
        let Some(layout) = layout.as_ref() else {
            return Vec::new();
        };
        let scroll = self
            .scroll
            .clamp(0.0, (layout.total - frame.rows.height).max(0.0));
        let overscan = 40.0;
        let (top, bottom) = (scroll - overscan, scroll + frame.rows.height + overscan);
        // The entries are in order down the page, the first in sight is found by halving
        let first = layout.tops.partition_point(|y| *y < top).saturating_sub(1);
        let mut out = Vec::new();
        for at in first..self.entries.len() {
            let (y, h) = (layout.tops[at], layout.heights[at]);
            if y > bottom {
                break;
            }
            if y + h < top {
                continue;
            }
            let mut place = Rect::new(frame.row_left, frame.rows.y + y - scroll, frame.row_w, h);
            if let Entry::Panel(_) = self.entries[at] {
                let [left, right] = self.edges(frame.row_w);
                place.x += left;
                place.width = (place.width - left - right).max(1.0);
            }
            out.push((at, place));
        }
        out
    }

    /// The pill after a row's name: why it can't be edited while it can't, otherwise the note a program gives it.
    pub(super) fn note_for(&self, key: &str) -> Option<String> {
        self.disabled_reason(key)
            .filter(|why| !why.trim().is_empty())
            .or_else(|| self.note_of.as_ref().and_then(|of| of(key)))
    }

    /// What the line under a row says of its current result, `None` for none or a blank one.
    pub(super) fn status_text(&self, key: &str) -> Option<String> {
        self.status_of
            .as_ref()
            .and_then(|of| of(key))
            .filter(|said| !said.trim().is_empty())
    }

    /// The button after a row's status, only while the row has a status.
    pub(super) fn status_action(&self, key: &str) -> Option<StatusAction> {
        self.status_text(key)?;
        self.status_action_of
            .as_ref()
            .and_then(|of| of(key))
            .filter(|action| !action.label.trim().is_empty())
    }

    pub(super) fn status_action_label(&self, key: &str) -> Option<String> {
        self.status_action(key).map(|action| action.label)
    }
}

impl Widget for SettingsPage {
    fn access_node(&self, bounds: Rect) -> Option<AccessNode> {
        Some(self.node(bounds))
    }

    fn theme_changed(&mut self, theme: &Theme) {
        self.use_theme(theme);
    }

    fn accepts_scroll(&self) -> bool {
        self.max_scroll() > 0.0
    }

    fn can_autoscroll_at(&self, bounds: Rect, point: Vec2) -> (bool, bool) {
        let frame = self.frame(bounds);
        let scrolls = if let Some(nav) = frame.nav.filter(|r| r.contains(point)) {
            self.nav_total() > nav.height
        } else {
            frame.rows.contains(point) && self.max_scroll() > 0.0
        };
        (false, scrolls)
    }

    fn autoscroll_at(&mut self, bounds: Rect, anchor: Vec2, delta_px: Vec2) -> bool {
        if let Some(nav) = self.frame(bounds).nav.filter(|r| r.contains(anchor)) {
            let before = self.nav_scroll;
            self.nav_scroll =
                (before + delta_px.y).clamp(0.0, (self.nav_total() - nav.height).max(0.0));
            return before != self.nav_scroll;
        }
        let before = self.scroll;
        self.scroll = (before + delta_px.y).clamp(0.0, self.max_scroll());
        self.update_current_group();
        self.hover = None;
        before != self.scroll
    }

    fn measure(&self, _font: &Font, available: Vec2) -> Vec2 {
        Vec2::new(available.x.max(480.0), available.y.max(320.0))
    }

    fn paint(&self, ctx: &mut Paint<'_>) {
        self.paint_page(ctx);
    }

    fn paint_overlay(&self, ctx: &mut Paint<'_>) {
        if let Some(popup) = self.popup.as_ref().filter(|p| p.widget.is_open()) {
            popup.widget.paint_overlay(ctx);
        } else {
            self.paint_dropdown(ctx);
        }
        self.paint_help(ctx);
    }

    fn overlay_bounds(&self, bounds: Rect, viewport: Rect) -> Option<Rect> {
        if let Some(popup) = self.popup.as_ref().filter(|p| p.widget.is_open()) {
            return popup.widget.overlay_bounds(bounds, viewport);
        }
        self.dropdown_bounds(bounds)
            .or_else(|| self.help_card(bounds).map(|(card, _)| card))
    }

    fn focusable(&self) -> bool {
        true
    }

    /// Tab is the page's while the keyboard is anywhere in it: it walks the search, the sections, the rows and the
    /// panels itself (and a panel's own places, see `PanelFocus`), and a Tab it can't go on with, off the last row or
    /// Shift+Tab from the search, it leaves unconsumed so the runtime moves the focus on to the next widget. A chord
    /// being recorded, a dropdown that is open and a value being typed have Tab for themselves in the same way.
    fn wants_tab(&self) -> bool {
        // With the keyboard anywhere in the page Tab walks its search, sections, rows and panels itself and what it
        // can't go further on it leaves unconsumed, so the runtime moves on to the next widget from there
        self.focus != Focus::None
            || matches!(self.capture, Some(Capture::Shortcut(_)))
            || self.chord_first.is_some()
            || self.dropdown.is_some()
            || self.editor.is_some()
            || matches!(self.focus, Focus::Panel(at)
                if self.panels.get(at).is_some_and(|slot| slot.content.wants_tab()))
    }

    /// The search, a value being typed, and a row that the next letter starts typing into.
    fn accepts_text(&self) -> bool {
        if self.dropdown.is_some() || self.capture.is_some() || self.chord_first.is_some() {
            return false;
        }
        self.editor.is_some()
            || match &self.focus {
                Focus::Search => true,
                Focus::Row(at) => self.settings.get(*at).is_some_and(|setting| {
                    matches!(
                        setting.kind,
                        SettingKind::Number | SettingKind::Whole | SettingKind::Text | SettingKind::Secret
                    ) && self.disabled_reason(&setting.key).is_none()
                }),
                Focus::Panel(at) => self.panels.get(*at).is_some_and(|slot| slot.content.accepts_text()),
                Focus::None | Focus::Nav(_) | Focus::Part(..) | Focus::Around(_) => false,
            }
    }

    /// What the pointer resting on a part of the page explains, `None` for nothing.
    fn tooltip(&self) -> Option<&str> {
        (!self.tip.is_empty()).then_some(self.tip.as_str())
    }

    fn tick(&mut self, ctx: &mut EventCtx, dt: f32) {
        self.on_tick(ctx, dt);
    }

    fn event(&mut self, ctx: &mut EventCtx, event: &Event) {
        self.on_event(ctx, event);
    }
}

pub(super) fn changed(ctx: &mut EventCtx) {
    ctx.emit(Action::Changed);
    ctx.redraw();
}
