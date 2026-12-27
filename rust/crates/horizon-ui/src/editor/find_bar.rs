use glam::Vec2;
use horizon_core::Rect;
use horizon_graphics::{Canvas, Color, Font};
use horizon_input::{InputEvent, Key, Modifiers, Phase};
use horizon_text::{FindOptions, Finder, TextDocument, TextPosition, literal_pattern};

use crate::recalled::{self, Recall, Recalled};
use crate::settings::LineEdit;
use crate::{Paint, Theme};

/// Over the bar, and under it before the text begins.
const AROUND: f32 = 8.0;
const FROM_THE_RIGHT: f32 = 12.0;
const WIDEST: f32 = 510.0;
const NARROWEST: f32 = 240.0;
const PAD: Vec2 = Vec2::new(6.0, 5.0);
const ROW: f32 = 26.0;
const BETWEEN_ROWS: f32 = 6.0;
const GAP: f32 = 4.0;
const ROUND: f32 = 4.0;
/// What the count takes at least, so that nothing moves while it goes from 9 to 10.
const COUNT: f32 = 66.0;
const TEXT: f32 = 14.0;
const SMALL: f32 = 13.0;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum FindField {
    #[default]
    Query,
    Replace,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum FindButton {
    QueryBox,
    ReplaceBox,
    Case,
    WholeWord,
    Regex,
    InSelection,
    KeepCase,
    Prev,
    Next,
    Close,
    ReplaceOne,
    ReplaceAll,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum FindAction {
    None,
    Find(bool),
    SelectAll,
    ReplaceOne,
    ReplaceAll,
    Close,
    OptionsChanged,
    UiChanged,
}

pub(crate) struct FindBarLayout {
    pub(crate) bar: Rect,
    query: Rect,
    replace: Option<Rect>,
    /// All that can be pressed beside the two fields.
    buttons: Vec<(FindButton, Rect)>,
    count: Rect,
    /// Behind the last button of the second row.
    note: Rect,
}

#[derive(Clone, Debug, Default)]
pub(crate) struct FindState {
    pub(crate) query: LineEdit,
    pub(crate) replace: LineEdit,
    /// Where each box is in what it had before.
    recall: [Recall; 2],
    /// The box whose text the pointer is selecting.
    dragging: Option<FindField>,
    pub(crate) open: bool,
    pub(crate) focused: bool,
    pub(crate) focus: FindField,
    pub(crate) case_sensitive: bool,
    pub(crate) whole_word: bool,
    pub(crate) regex: bool,
    pub(crate) in_selection: bool,
    /// What is replaced keeps its capitals.
    pub(crate) keep_case: bool,
    pub(crate) selection_scope: Option<(TextPosition, TextPosition)>,
    pub(crate) error: Option<String>,
    pub(crate) last_match: Option<(TextPosition, TextPosition)>,
    pub(crate) hover: Option<FindButton>,
    /// The bar lies over the text, which begins where it does without the bar. For texts that stay level with others.
    pub(crate) floats: bool,
    /// How many lines have a match.
    lines: usize,
    matches_version: u64,
    matches_key: (
        String,
        bool,
        bool,
        bool,
        bool,
        Option<(TextPosition, TextPosition)>,
    ),
    pub(crate) matches: Vec<(TextPosition, TextPosition)>,
    scan_next_line: usize,
    scan_end_line_excl: usize,
    pub(crate) scan_complete: bool,
}

impl FindState {
    const LINES_PER_FRAME_BUDGET: usize = 4096;

    /// The size of the text in the boxes, and the space on each side of it.
    const PX: f32 = TEXT;
    const INSET: f32 = 9.0;

    pub(crate) fn field(&self) -> &LineEdit {
        match self.focus {
            FindField::Query => &self.query,
            FindField::Replace => &self.replace,
        }
    }

    fn field_mut(&mut self) -> &mut LineEdit {
        match self.focus {
            FindField::Query => &mut self.query,
            FindField::Replace => &mut self.replace,
        }
    }

    /// Changes the box with the keyboard and says what follows from it.
    pub(crate) fn edit(&mut self, change: impl FnOnce(&mut LineEdit) -> bool) -> FindAction {
        let field = self.field_mut();
        let before = field.len();
        let same = field.text().to_owned();
        change(field);
        let changed = before != field.len() || same != field.text();
        if changed && self.focus == FindField::Query {
            self.invalidate_matches();
            FindAction::OptionsChanged
        } else {
            FindAction::UiChanged
        }
    }

    /// Shows what was searched for before, or after that, in the box with the keyboard.
    fn step_back(&mut self, older: bool) -> FindAction {
        let texts = match self.focus {
            FindField::Query => Recalled::Searches,
            FindField::Replace => Recalled::Replacements,
        };
        let now = self.field().text().to_owned();
        match self.recall[self.focus as usize].step(texts, &now, older) {
            Some(text) => self.edit(|field| {
                field.set_text(text);
                true
            }),
            None => FindAction::UiChanged,
        }
    }

    /// Notes what is in the boxes, so that it can be searched for once more.
    pub(crate) fn note(&mut self, replaced: bool) {
        recalled::searched(self.query.text(), self.options());
        if replaced {
            Recalled::Replacements.note(self.replace.text());
        }
        self.recall = Default::default();
    }

    /// Goes on with the last search, whichever file it was in. `false` when there was none.
    pub(crate) fn go_on(&mut self) -> bool {
        let Some(query) = Recalled::Searches.all().pop() else {
            return false;
        };
        self.query.set_text(query);
        if self.replace.is_empty()
            && let Some(replacement) = Recalled::Replacements.all().pop()
        {
            self.replace.set_text(replacement);
        }
        let options = recalled::last_options();
        self.case_sensitive = options.match_case;
        self.whole_word = options.whole_word;
        self.regex = options.regex;
        self.keep_case = options.keep_case;
        self.invalidate_matches();
        true
    }

    pub(crate) fn options(&self) -> FindOptions {
        FindOptions {
            match_case: self.case_sensitive,
            whole_word: self.whole_word,
            regex: self.regex,
            keep_case: self.keep_case,
        }
    }

    pub(crate) fn invalidate_matches(&mut self) {
        self.matches_version = u64::MAX;
        self.scan_complete = false;
    }

    pub(crate) fn needs_more_scan(&self) -> bool {
        self.open && !self.query.is_empty() && !self.scan_complete
    }

    pub(crate) fn sync_matches(&mut self, doc: &TextDocument) {
        if !self.open || self.query.is_empty() {
            self.matches.clear();
            self.lines = 0;
            self.scan_complete = true;
            return;
        }
        let scope = if self.in_selection {
            self.selection_scope
        } else {
            None
        };
        let key = (
            self.query.text().to_owned(),
            self.case_sensitive,
            self.whole_word,
            self.regex,
            self.in_selection,
            scope,
        );
        if self.matches_version == doc.version() && self.matches_key == key {
            if !self.scan_complete {
                self.step_match_scan(doc);
            }
            return;
        }
        self.matches.clear();
        self.lines = 0;
        self.matches_version = doc.version();
        self.matches_key = key;
        self.scan_complete = false;
        let line_count = doc.line_count();
        self.scan_next_line = scope.map(|(s, _)| s.line.min(line_count)).unwrap_or(0);
        self.scan_end_line_excl = scope
            .map(|(_, e)| (e.line + 1).min(line_count))
            .unwrap_or(line_count);
        self.step_match_scan(doc);
    }

    /// Scans at most `LINES_PER_FRAME_BUDGET` lines per step without dropping matches past any arbitrary cap.
    pub(crate) fn step_match_scan(&mut self, doc: &TextDocument) -> bool {
        if !self.open || self.query.is_empty() || self.scan_complete {
            return false;
        }
        let Ok(finder) = Finder::new(self.query.text(), self.options()) else {
            self.scan_complete = true;
            return false;
        };
        // One that goes over the ends of lines looks at the whole text, so it does that only once.
        let end_batch = if finder.goes_over_lines() {
            self.scan_end_line_excl
        } else {
            (self.scan_next_line + Self::LINES_PER_FRAME_BUDGET).min(self.scan_end_line_excl)
        };
        let prev_len = self.matches.len();
        doc.matches_in_lines(&finder, self.scan_next_line..end_batch, &mut self.matches);
        if self.in_selection {
            if let Some((min_pos, max_pos)) = self.selection_scope {
                let mut i = prev_len;
                while i < self.matches.len() {
                    let (s, e) = self.matches[i];
                    if s < min_pos || e > max_pos {
                        self.matches.remove(i);
                    } else {
                        i += 1;
                    }
                }
            }
        }
        for i in prev_len..self.matches.len() {
            self.lines += usize::from(i == 0 || self.matches[i].0.line != self.matches[i - 1].0.line);
        }
        self.scan_next_line = end_batch;
        self.scan_complete = self.scan_next_line >= self.scan_end_line_excl;
        !self.scan_complete
    }

    /// Collects visible matches immediately even if a huge document is still streaming remaining counts.
    pub(crate) fn collect_visible_matches(
        &self,
        doc: &TextDocument,
        first_line: usize,
        last_line_incl: usize,
        out: &mut Vec<(TextPosition, TextPosition)>,
    ) {
        out.clear();
        if !self.open || self.query.is_empty() {
            return;
        }
        if self.scan_complete || last_line_incl < self.scan_next_line {
            for &(s, e) in &self.matches {
                if s.line > last_line_incl {
                    break;
                }
                if e.line >= first_line {
                    out.push((s, e));
                }
            }
            return;
        }
        if let Ok(finder) = Finder::new(self.query.text(), self.options()) {
            doc.matches_in_lines(&finder, first_line..last_line_incl + 1, out);
            if self.in_selection {
                if let Some((min_pos, max_pos)) = self.selection_scope {
                    out.retain(|&(s, e)| s >= min_pos && e <= max_pos);
                }
            }
        }
    }

    pub(crate) fn current_match_index(&self, doc: &TextDocument) -> Option<usize> {
        let place = |(start, end): (TextPosition, TextPosition)| {
            let first = self.matches.partition_point(|found| found.0 < start);
            self.matches.get(first).filter(|found| **found == (start, end)).map(|_| first)
        };
        place((doc.selection_start(), doc.selection_end())).or_else(|| self.last_match.and_then(place))
    }

    /// How much of the upper edge of an editor the bar takes for itself, so that no text lies under it.
    pub(crate) fn room(&self, whole: Rect, read_only: bool) -> f32 {
        if !self.open || self.floats {
            return 0.0;
        }
        let room = self.height(read_only) + 2.0 * AROUND;
        if whole.height < room * 3.0 { 0.0 } else { room }
    }

    /// One row in a text that can't be changed, unless there is a mistake to tell.
    fn height(&self, read_only: bool) -> f32 {
        let rows = if read_only && self.error.is_none() { 1.0 } else { 2.0 };
        2.0 * PAD.y + rows * ROW + (rows - 1.0) * BETWEEN_ROWS
    }

    /// Whether there is something to go to or to replace.
    fn finds(&self) -> bool {
        self.error.is_none() && !self.query.is_empty() && (!self.scan_complete || !self.matches.is_empty())
    }

    /// Where the caret is among the matches, or how many there are.
    fn says_count(&self, doc: &TextDocument) -> String {
        if self.query.is_empty() || self.error.is_some() {
            return String::new();
        }
        let (all, more) = (self.matches.len(), if self.scan_complete { "" } else { "+" });
        match self.current_match_index(doc) {
            Some(at) => format!("{} of {all}{more}", at + 1),
            None if all == 0 && self.scan_complete => "No hits".to_owned(),
            None if all == 1 && self.scan_complete => "1 hit".to_owned(),
            None => format!("{all}{more} hits"),
        }
    }

    /// The button says how many it changes before it is pressed.
    fn says_all(&self) -> String {
        if self.finds() && self.scan_complete { format!("All {}", self.matches.len()) } else { "All".to_owned() }
    }

    fn says_lines(&self) -> String {
        match self.lines {
            _ if !self.finds() || !self.scan_complete => String::new(),
            1 => "in 1 line".to_owned(),
            lines => format!("in {lines} lines"),
        }
    }

    pub(crate) fn layout(&self, whole: Rect, read_only: bool, doc: &TextDocument) -> FindBarLayout {
        let font = Font::ui();
        let wide = |text: &str, px: f32| font.measure(text, px).x.ceil();
        let width = (whole.width - 2.0 * FROM_THE_RIGHT).clamp(NARROWEST, WIDEST);
        let x = (whole.right() - FROM_THE_RIGHT - width).max(whole.x);
        let bar = Rect::new(x, whole.y + AROUND, width, self.height(read_only));
        let (left, mut right, y) = (bar.x + PAD.x, bar.right() - PAD.x, bar.y + PAD.y);
        let mut buttons = Vec::with_capacity(10);
        for button in [FindButton::Close, FindButton::Next, FindButton::Prev] {
            buttons.push((button, Rect::new(right - ROW, y, ROW, ROW)));
            right -= ROW + GAP;
        }
        let of_text = [
            // What is found is selected too, but it never has several lines to look through.
            (FindButton::InSelection, self.in_selection || doc.selection_start().line != doc.selection_end().line),
            (FindButton::Regex, true),
            (FindButton::WholeWord, true),
            (FindButton::Case, true),
        ];
        let of_text = || of_text.iter().filter(|(_, shown)| *shown).map(|(button, _)| *button);
        // The field comes first, the count goes when there is no room for both.
        let rest = right - left - of_text().count() as f32 * (ROW + GAP);
        let count = (wide(&self.says_count(doc), SMALL) + 8.0).max(COUNT);
        let count = if rest - count - GAP < 100.0 { 0.0 } else { count };
        let count = Rect::new(right - count, y, count, ROW);
        right = count.x - if count.width > 0.0 { GAP } else { 0.0 };
        for button in of_text() {
            buttons.push((button, Rect::new(right - ROW, y, ROW, ROW)));
            right -= ROW + GAP;
        }
        let query = Rect::new(left, y, (right - left).max(40.0), ROW);

        let y = y + ROW + BETWEEN_ROWS;
        let end = bar.right() - PAD.x;
        if read_only {
            let note = Rect::new(left, y, end - left, ROW);
            return FindBarLayout { bar, query, replace: None, buttons, count, note };
        }
        let keeps_case = self.keep_case || !self.case_sensitive && self.replace.text().chars().any(char::is_alphabetic);
        let below = [
            (FindButton::KeepCase, if keeps_case { ROW } else { 0.0 }),
            (FindButton::ReplaceOne, wide("Replace", TEXT) + 22.0),
            (FindButton::ReplaceAll, wide(&self.says_all(), TEXT) + 22.0),
        ];
        let below = below.into_iter().filter(|(_, width)| *width > 0.0);
        let needs: f32 = below.clone().map(|(_, width)| width + GAP).sum();
        let mut x = query.right().min(end - needs).max(left + 40.0);
        let replace = Rect::new(left, y, x - left, ROW);
        for (button, width) in below {
            buttons.push((button, Rect::new(x + GAP, y, width, ROW)));
            x += GAP + width;
        }
        let note = Rect::new(x + GAP + 6.0, y, (end - x - GAP - 6.0).max(0.0), ROW);
        FindBarLayout { bar, query, replace: Some(replace), buttons, count, note }
    }

    pub(crate) fn hit_button(&self, layout: &FindBarLayout, at: Vec2) -> Option<FindButton> {
        if layout.query.contains(at) {
            return Some(FindButton::QueryBox);
        }
        if layout.replace.is_some_and(|field| field.contains(at)) {
            return Some(FindButton::ReplaceBox);
        }
        layout.buttons.iter().find(|(_, area)| area.contains(at)).map(|(button, _)| *button)
    }

    /// What a button does and its key, for the tip over it.
    pub(crate) fn says(&self, button: FindButton) -> &'static str {
        let mac = cfg!(target_os = "macos");
        match button {
            FindButton::QueryBox | FindButton::ReplaceBox => "",
            FindButton::Case => "Upper and lower case count (Alt+C)",
            FindButton::WholeWord => "Whole words only (Alt+W)",
            FindButton::Regex => "Regular expression (Alt+R)",
            FindButton::InSelection => "Only in what is selected (Alt+L)",
            FindButton::KeepCase => "Keep the capitals of what is replaced (Alt+P)",
            FindButton::Prev => "Previous (Shift+Enter)",
            FindButton::Next => "Next (Enter)",
            FindButton::Close => "Close (Esc)",
            FindButton::ReplaceOne => "Replace this one (Enter in the lower field)",
            FindButton::ReplaceAll if mac => "Replace all (Cmd+Enter in the lower field)",
            FindButton::ReplaceAll => "Replace all (Ctrl+Enter in the lower field)",
        }
    }

    /// Whether a press on it does something now.
    pub(crate) fn is_enabled(&self, button: FindButton) -> bool {
        !matches!(button, FindButton::Prev | FindButton::Next | FindButton::ReplaceOne | FindButton::ReplaceAll) || self.finds()
    }

    /// `whole` is the editor with the room of the bar.
    pub(crate) fn handle_pointer(
        &mut self,
        whole: Rect,
        read_only: bool,
        phase: Phase,
        pos: Vec2,
        doc: &TextDocument,
        font: &Font,
    ) -> (bool, FindAction) {
        if !self.open {
            self.dragging = None;
            return (false, FindAction::None);
        }
        let l = self.layout(whole, read_only, doc);
        let place = |field: &LineEdit, rect: Rect| {
            field.place_at(font, Self::PX, pos.x - rect.x - Self::INSET)
        };
        if let Some(field) = self.dragging {
            let rect = match field {
                FindField::Query => Some(l.query),
                FindField::Replace => l.replace,
            };
            if matches!(phase, Phase::Move)
                && let Some(rect) = rect
            {
                let field = self.field_mut();
                field.move_to(place(field, rect), true);
                return (true, FindAction::UiChanged);
            }
            self.dragging = None;
            return (true, FindAction::None);
        }
        // What is empty beside the bar has text under it that nobody sees.
        let room = Rect::new(whole.x, whole.y, whole.width, self.room(whole, read_only));
        let in_the_way = l.bar.contains(pos) || room.contains(pos);
        if matches!(phase, Phase::Move) {
            self.hover = self.hit_button(&l, pos).filter(|button| self.is_enabled(*button));
            return (in_the_way, FindAction::None);
        }
        if !l.bar.contains(pos) {
            if matches!(phase, Phase::Down) && !in_the_way {
                self.focused = false;
            }
            return (in_the_way, FindAction::None);
        }
        if !matches!(phase, Phase::Down) {
            return (true, FindAction::None);
        }

        self.focused = true;
        let Some(btn) = self.hit_button(&l, pos).filter(|button| self.is_enabled(*button)) else {
            return (true, FindAction::UiChanged);
        };
        let action = match btn {
            FindButton::QueryBox => {
                self.focus = FindField::Query;
                self.dragging = Some(self.focus);
                self.query.move_to(place(&self.query, l.query), false);
                FindAction::UiChanged
            }
            FindButton::ReplaceBox => {
                self.focus = FindField::Replace;
                self.dragging = Some(self.focus);
                if let Some(rect) = l.replace {
                    self.replace.move_to(place(&self.replace, rect), false);
                }
                FindAction::UiChanged
            }
            FindButton::Case => {
                self.case_sensitive = !self.case_sensitive;
                self.invalidate_matches();
                FindAction::OptionsChanged
            }
            FindButton::WholeWord => {
                self.whole_word = !self.whole_word;
                self.invalidate_matches();
                FindAction::OptionsChanged
            }
            FindButton::Regex => {
                self.regex = !self.regex;
                self.invalidate_matches();
                FindAction::OptionsChanged
            }
            FindButton::InSelection => {
                self.in_selection = !self.in_selection;
                self.selection_scope = if self.in_selection && doc.has_selection() {
                    Some((doc.selection_start(), doc.selection_end()))
                } else {
                    None
                };
                self.invalidate_matches();
                FindAction::OptionsChanged
            }
            FindButton::KeepCase => {
                self.keep_case = !self.keep_case;
                FindAction::UiChanged
            }
            FindButton::Prev => FindAction::Find(false),
            FindButton::Next => FindAction::Find(true),
            FindButton::ReplaceOne => FindAction::ReplaceOne,
            FindButton::ReplaceAll => FindAction::ReplaceAll,
            FindButton::Close => FindAction::Close,
        };
        (true, action)
    }

    pub(crate) fn handle_input(
        &mut self,
        input: &InputEvent,
        mods: Modifiers,
        doc: &TextDocument,
        read_only: bool,
    ) -> (bool, FindAction) {
        if !self.open {
            return (false, FindAction::None);
        }
        match input {
            InputEvent::Key {
                key, down: true, ..
            } => {
                if *key == Key::Escape {
                    return (true, FindAction::Close);
                }
                if *key == Key::F3 {
                    return (true, FindAction::Find(!mods.shift));
                }
                if mods.alt && !mods.control && !mods.super_key {
                    match *key {
                        Key::C => {
                            self.case_sensitive = !self.case_sensitive;
                            self.invalidate_matches();
                            return (true, FindAction::OptionsChanged);
                        }
                        Key::W => {
                            self.whole_word = !self.whole_word;
                            self.invalidate_matches();
                            return (true, FindAction::OptionsChanged);
                        }
                        Key::R => {
                            self.regex = !self.regex;
                            self.invalidate_matches();
                            return (true, FindAction::OptionsChanged);
                        }
                        Key::P => {
                            self.keep_case = !self.keep_case;
                            return (true, FindAction::UiChanged);
                        }
                        Key::L => {
                            self.in_selection = !self.in_selection;
                            self.selection_scope = if self.in_selection && doc.has_selection() {
                                Some((doc.selection_start(), doc.selection_end()))
                            } else {
                                None
                            };
                            self.invalidate_matches();
                            return (true, FindAction::OptionsChanged);
                        }
                        _ => {}
                    }
                }

                if !self.focused {
                    return (false, FindAction::None);
                }

                match *key {
                    Key::Tab => {
                        if !read_only {
                            self.focus = match self.focus {
                                FindField::Query => FindField::Replace,
                                FindField::Replace => FindField::Query,
                            };
                            self.field_mut().select_all();
                        }
                        (true, FindAction::UiChanged)
                    }
                    Key::Enter | Key::KeypadEnter => {
                        // Each key does one thing in one field, so that nothing is replaced by a key meant for the search.
                        let action = match self.focus {
                            _ if mods.alt && !mods.primary() => FindAction::SelectAll,
                            _ if mods.shift => FindAction::Find(false),
                            FindField::Query => FindAction::Find(true),
                            FindField::Replace if mods.primary() => FindAction::ReplaceAll,
                            FindField::Replace => FindAction::ReplaceOne,
                        };
                        (true, action)
                    }
                    Key::Up => (true, self.step_back(true)),
                    Key::Down => (true, self.step_back(false)),
                    // The box has the keyboard, so nothing it does not know may reach the text behind it.
                    key => (true, self.edit(|field| field.key(key, mods))),
                }
            }
            // Several lines don't fit into the box, but a regular expression can say what they are.
            InputEvent::Paste(text) if self.focused && self.focus == FindField::Query && text.trim_end().contains(['\n', '\r']) => {
                let whole = self.query.is_empty() || self.query.selected_text() == self.query.text();
                if whole {
                    self.regex = true;
                }
                let pattern = if self.regex { literal_pattern(text.trim_end_matches(['\n', '\r'])) } else { text.clone() };
                (true, self.edit(|field| field.insert(&pattern)))
            }
            InputEvent::Text(text) | InputEvent::Paste(text) if self.focused => {
                (true, self.edit(|field| field.insert(text)))
            }
            _ => (false, FindAction::None),
        }
    }

    /// Paints the bar into `ctx.bounds`, the editor with the room of the bar. `code` is the font of the two fields.
    pub(crate) fn paint(&self, ctx: &mut Paint<'_>, doc: &TextDocument, read_only: bool, code: &Font) {
        if !self.open {
            return;
        }
        let (theme, scale) = (ctx.theme, ctx.scale);
        let canvas = &mut *ctx.canvas;
        let font = Font::ui();
        let l = self.layout(ctx.bounds, read_only, doc);
        crate::theme::paint_elevation(canvas, l.bar, 8.0, theme.floating(), crate::theme::Elevation::E2, theme);

        let has = |field: FindField| self.focused && self.focus == field;
        Self::paint_field(canvas, code, theme, l.query, &self.query, "Find", has(FindField::Query), self.error.is_some());
        if let Some(area) = l.replace {
            Self::paint_field(canvas, code, theme, area, &self.replace, "Replace with", has(FindField::Replace), false);
        }

        // The mistake takes the place of the buttons, which have nothing to do then, so the bar doesn't grow while somebody types.
        let mistake = self.error.as_deref().filter(|_| !self.query.is_empty());
        let words = |button| match button {
            FindButton::ReplaceOne => Some("Replace".to_owned()),
            FindButton::ReplaceAll => Some(self.says_all()),
            _ => None,
        };
        for &(button, area) in &l.buttons {
            let is_over = self.hover == Some(button);
            let ink = match (self.is_enabled(button), is_over) {
                (false, _) => theme.text_dim().with_alpha(0.4),
                (true, true) => theme.text,
                (true, false) => theme.text_dim(),
            };
            if let Some(words) = words(button) {
                if mistake.is_some() {
                    continue;
                }
                let enabled = self.is_enabled(button);
                canvas.rounded_rect(area, ROUND + 2.0, theme.text.with_alpha(if is_over { 0.14 } else { 0.08 }));
                let ink = if enabled { theme.text } else { ink };
                Self::paint_middle(canvas, &font, &words, area, TEXT, ink);
                continue;
            }
            let is_on = match button {
                FindButton::Case => self.case_sensitive,
                FindButton::WholeWord => self.whole_word,
                FindButton::Regex => self.regex,
                FindButton::InSelection => self.in_selection,
                FindButton::KeepCase => self.keep_case,
                _ => false,
            };
            if is_on {
                canvas.rounded_rect(area, ROUND, theme.accent_tint());
            } else if is_over {
                canvas.rounded_rect(area, ROUND, theme.hover);
            }
            let ink = if is_on { theme.accent_text() } else { ink };
            let (sign, letters) = match button {
                FindButton::Case => ("", "Aa"),
                FindButton::WholeWord => ("", "ab"),
                FindButton::Regex => ("", ".*"),
                FindButton::InSelection => ("selection", ""),
                FindButton::KeepCase => ("preserve-case", ""),
                FindButton::Prev => ("arrow-up", ""),
                FindButton::Next => ("arrow-down", ""),
                _ => ("close", ""),
            };
            match crate::display::codicon_char(sign) {
                Some(sign) => {
                    let corner = (area.center() - Vec2::splat(8.0)).round();
                    crate::display::draw_codicon(canvas, sign, Rect::new(corner.x, corner.y, 16.0, 16.0), ink, scale);
                }
                None => Self::paint_middle(canvas, &Font::mono(), letters, area, 12.0, ink),
            }
        }

        if l.count.width > 0.0 {
            let nothing = !self.finds();
            let ink = if nothing { theme.danger } else { theme.text_dim() };
            Self::paint_middle(canvas, &font, &self.says_count(doc), l.count, SMALL, ink);
        }
        let from = match (mistake, l.replace) {
            (Some(_), Some(field)) => field.right() + GAP + 6.0,
            _ => l.note.x,
        };
        let room = l.bar.right() - PAD.x - from;
        let y = l.note.y + (ROW - font.line_height(SMALL)) * 0.5;
        if let Some(mistake) = mistake {
            let shown = crate::tree_widget::fit_text(&font, mistake, SMALL, room);
            canvas.text(&font, &shown, Vec2::new(from, y), SMALL, theme.danger);
        } else if l.replace.is_some() {
            let lines = self.says_lines();
            if font.measure(&lines, SMALL).x <= room {
                canvas.text(&font, &lines, Vec2::new(from, y), SMALL, theme.text_dim());
            }
        }
    }

    fn paint_middle(canvas: &mut Canvas, font: &Font, text: &str, area: Rect, px: f32, ink: Color) {
        let size = Vec2::new(font.measure(text, px).x, font.line_height(px));
        canvas.text(font, text, area.center() - size * 0.5, px, ink);
    }

    /// Keeps the caret of both boxes in sight.
    pub(crate) fn scroll_boxes(&mut self, whole: Rect, read_only: bool, doc: &TextDocument, font: &Font) {
        let l = self.layout(whole, read_only, doc);
        let width = |rect: Rect| rect.width - 2.0 * Self::INSET;
        self.query.keep_caret_in(font, Self::PX, width(l.query));
        if let Some(rect) = l.replace {
            self.replace.keep_caret_in(font, Self::PX, width(rect));
        }
    }

    fn paint_field(
        canvas: &mut Canvas,
        font: &Font,
        theme: &Theme,
        area: Rect,
        value: &LineEdit,
        hint: &str,
        focused: bool,
        is_wrong: bool,
    ) {
        canvas.rounded_rect(area, ROUND, theme.sunken());
        if is_wrong || focused {
            canvas.stroke_rect(area, ROUND, 1.0, if is_wrong { theme.danger } else { theme.accent });
        }
        let (text, ink) = if value.is_empty() { (hint, theme.text_dim()) } else { (value.text(), theme.text) };
        let inner = Rect::new(area.x + 4.0, area.y + 1.0, (area.width - 8.0).max(4.0), area.height - 2.0);
        canvas.clipped(inner, |c| {
            let left = area.x + Self::INSET - value.scroll;
            let bar = |x: f32, width: f32| Rect::new(left + x, area.y + 4.0, width, area.height - 8.0);
            if focused && let Some((from, to)) = value.selection_span(font, Self::PX) {
                c.fill_rect(bar(from, to - from), theme.accent.with_alpha(0.35));
            }
            let y = area.y + (area.height - font.line_height(Self::PX)) * 0.5;
            c.text(font, text, Vec2::new(left, y), Self::PX, ink);
            if focused {
                c.fill_rect(bar(value.caret_x(font, Self::PX), 1.5), theme.accent);
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::editor::CodeEditor;

    fn press(editor: &mut CodeEditor, key: Key) -> FindAction {
        let document = TextDocument::from_text("");
        let (taken, action) = editor.find.handle_input(&InputEvent::key(key, true), Modifiers::default(), &document, false);
        assert!(taken);
        action
    }

    /// Up shows what was searched for before, Down goes back to what was being typed.
    #[test]
    fn the_arrows_bring_back_earlier_searches() {
        Recalled::Searches.restore(vec!["first".to_owned(), "second".to_owned()]);
        Recalled::Replacements.restore(vec!["other".to_owned()]);
        let mut editor = CodeEditor::new("first second third");
        editor.open_find(true);
        assert_eq!(editor.find_texts(), ("second", "other"), "it goes on with the last search");
        editor.find.query.set_text("third");
        for (key, shown) in [(Key::Up, "second"), (Key::Up, "first"), (Key::Up, "first"), (Key::Down, "second"), (Key::Down, "third")] {
            press(&mut editor, key);
            assert_eq!(editor.find_texts().0, shown, "{key:?}");
        }
        assert!(matches!(press(&mut editor, Key::Enter), FindAction::Find(true)));
        assert!(editor.find_next(true));
        assert_eq!(editor.document().selected_text(), "third");
        assert_eq!(Recalled::Searches.all(), ["first", "second", "third"]);

        // The other box has a list of its own.
        editor.find.focus = FindField::Replace;
        editor.find.replace.set_text("new");
        press(&mut editor, Key::Up);
        assert_eq!(editor.find_texts(), ("third", "other"));
    }

    /// Alt+Enter goes on in the text, with a caret at every match and the main one at the match that was selected.
    #[test]
    fn every_match_is_selected_at_once() {
        let mut editor = CodeEditor::new("one two one\none two");
        editor.open_find(false);
        editor.find.query.set_text("one");
        assert!(editor.find_next(true) && editor.find_next(true));
        let document = TextDocument::from_text("");
        let alt = Modifiers { alt: true, ..Modifiers::default() };
        let (taken, action) = editor.find.handle_input(&InputEvent::key(Key::Enter, true), alt, &document, false);
        assert!(taken && matches!(action, FindAction::SelectAll));
        assert!(editor.select_all_matches());
        let main = editor.document().selection_start();
        assert_eq!((main.line, main.column, editor.document().extra_carets().len()), (0, 8, 2));
        assert!(editor.is_find_open() && !editor.is_find_focused());
        editor.document_mut().insert("1");
        assert_eq!(editor.document().text(), "1 two 1\n1 two");

        // With no match everything stays as it is, and the keyboard too.
        editor.open_find(false);
        editor.find.query.set_text("three");
        assert!(!editor.select_all_matches() && editor.is_find_focused());
    }

    /// The box has one line, so what is pasted into it with more of them becomes a regular expression.
    #[test]
    fn several_lines_are_pasted_as_a_regular_expression() {
        let mut editor = CodeEditor::new("a(\n\tb);\na(\n\tb);\n");
        editor.open_find(false);
        editor.find.query.set_text("");
        editor.find.regex = false;
        let document = TextDocument::from_text("");
        let paste = |editor: &mut CodeEditor, text: &str| {
            let input = InputEvent::Paste(text.to_owned());
            editor.find.handle_input(&input, Modifiers::default(), &document, false);
        };
        paste(&mut editor, "a(\r\n\tb)\r\n");
        assert_eq!((editor.find_texts().0, editor.find.regex), (r"a\(\n\tb\)", true));
        editor.find.sync_matches(&editor.doc);
        assert_eq!(editor.find.matches.len(), 2);
        assert!(editor.find.scan_complete);

        // One line stays what it is.
        editor.find.query.select_all();
        editor.find.regex = false;
        paste(&mut editor, "a(\n");
        assert_eq!((editor.find_texts().0, editor.find.regex), ("a(", false));
    }

    /// The key for the next match works in every file, not only in the one where the search began.
    #[test]
    fn another_editor_goes_on_with_the_last_search() {
        Recalled::Searches.restore(Vec::new());
        let mut one = CodeEditor::new("word words word");
        assert!(!one.find_next(true), "nothing was searched for");
        one.open_find(false);
        one.find.query.set_text("word");
        one.find.whole_word = true;
        assert!(one.find_next(true));
        one.close_find();

        let mut other = CodeEditor::new("words and a word");
        assert!(other.find_next(true));
        assert_eq!(other.document().selection_start().column, 12, "whole words only, as before");

        // What a program sets counts as a search too, also while the bar is closed.
        other.set_find_query("and", "", FindOptions::default(), false);
        assert!(other.find_next(true));
        assert_eq!(other.document().selected_text(), "and");
    }

    const WHOLE: Rect = Rect::new(0.0, 0.0, 900.0, 600.0);

    fn button(editor: &CodeEditor, wanted: FindButton) -> Option<Rect> {
        let layout = editor.find.layout(WHOLE, editor.read_only, &editor.doc);
        layout.buttons.iter().find(|(button, _)| *button == wanted).map(|(_, area)| *area)
    }

    /// Nothing lies over anything else, in a wide editor as well as in a narrow one, and all of it is on the bar.
    #[test]
    fn every_part_of_the_bar_has_a_place_of_its_own() {
        let mut editor = CodeEditor::new("one\ntwo one\n");
        editor.open_find(true);
        editor.find.query.set_text("one");
        editor.find.replace.set_text("three");
        editor.find.in_selection = true;
        editor.find.sync_matches(&editor.doc);
        for width in [300.0, 420.0, 900.0] {
            let layout = editor.find.layout(Rect::new(40.0, 20.0, width, 600.0), false, &editor.doc);
            let mut areas = vec![layout.query, layout.replace.expect("the second field")];
            areas.extend(layout.buttons.iter().map(|(_, area)| *area));
            areas.extend([layout.count, layout.note].into_iter().filter(|area| area.width > 0.0));
            for (i, one) in areas.iter().enumerate() {
                assert!(one.x >= layout.bar.x && one.right() <= layout.bar.right() + 0.5, "{one:?} at {width}");
                for other in &areas[i + 1..] {
                    assert!(one.intersection(*other).is_none_or(|over| over.is_empty()), "{one:?} {other:?} at {width}");
                }
            }
        }
    }

    /// The button says how many it replaces and in how many lines they are, and there is none in a text that can't be changed.
    #[test]
    fn the_bar_says_how_many_it_replaces() {
        let mut editor = CodeEditor::new("one one\ntwo\none\n");
        editor.open_find(false);
        editor.find.query.set_text("one");
        editor.find.sync_matches(&editor.doc);
        assert_eq!(editor.find.says_all(), "All 3");
        assert_eq!(editor.find.says_lines(), "in 2 lines");
        assert_eq!(editor.find.says_count(&editor.doc), "3 hits");
        assert!(editor.find_next(true));
        assert_eq!(editor.find.says_count(&editor.doc), "1 of 3");
        assert!(button(&editor, FindButton::ReplaceAll).is_some());
        editor.read_only = true;
        assert!(button(&editor, FindButton::ReplaceAll).is_none());

        editor.find.query.set_text("four");
        editor.find.sync_matches(&editor.doc);
        assert_eq!(editor.find.says_count(&editor.doc), "No hits");
        assert!(!editor.find.is_enabled(FindButton::Next) && editor.find.is_enabled(FindButton::Close));
    }

    /// Enter in the upper field only ever searches. What is replaced takes a key in the lower one.
    #[test]
    fn no_key_in_the_search_replaces_anything() {
        let document = TextDocument::from_text("");
        let held = |shift, primary| Modifiers {
            shift,
            control: primary && !cfg!(target_os = "macos"),
            super_key: primary && cfg!(target_os = "macos"),
            ..Modifiers::default()
        };
        let mut editor = CodeEditor::new("one");
        editor.open_find(true);
        editor.find.query.set_text("one");
        let mut enter = |field, modifiers| {
            editor.find.focus = field;
            editor.find.handle_input(&InputEvent::key(Key::Enter, true), modifiers, &document, false).1
        };
        assert_eq!(enter(FindField::Query, held(false, false)), FindAction::Find(true));
        assert_eq!(enter(FindField::Query, held(true, false)), FindAction::Find(false));
        assert_eq!(enter(FindField::Query, held(false, true)), FindAction::Find(true));
        assert_eq!(enter(FindField::Replace, held(false, false)), FindAction::ReplaceOne);
        assert_eq!(enter(FindField::Replace, held(false, true)), FindAction::ReplaceAll);
    }
}
