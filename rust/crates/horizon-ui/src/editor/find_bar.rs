use glam::Vec2;
use horizon_core::Rect;
use horizon_graphics::Canvas;
use horizon_input::{InputEvent, Key, Modifiers, Phase};
use horizon_text::{FindOptions, Finder, TextDocument, TextPosition, literal_pattern};

use crate::recalled::{self, Recall, Recalled};
use crate::settings::LineEdit;
use crate::{Paint, Theme};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum FindField {
    #[default]
    Query,
    Replace,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum FindButton {
    ToggleReplace,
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
    pub(crate) toggle_replace: Rect,
    pub(crate) query_box: Rect,
    pub(crate) case_btn: Rect,
    pub(crate) word_btn: Rect,
    pub(crate) regex_btn: Rect,
    pub(crate) sel_btn: Rect,
    pub(crate) count_rect: Rect,
    pub(crate) prev_btn: Rect,
    pub(crate) next_btn: Rect,
    pub(crate) close_btn: Rect,
    pub(crate) replace_box: Option<Rect>,
    pub(crate) keep_btn: Option<Rect>,
    pub(crate) replace_btn: Option<Rect>,
    pub(crate) replace_all_btn: Option<Rect>,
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
    pub(crate) replace_mode: bool,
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
    const PX: f32 = 12.0;
    const INSET: f32 = 6.0;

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
        let s = doc.selection_start();
        let e = doc.selection_end();
        self.matches
            .iter()
            .position(|(ms, me)| *ms == s && *me == e)
            .or_else(|| {
                self.last_match.and_then(|(ls, le)| {
                    self.matches
                        .iter()
                        .position(|(ms, me)| *ms == ls && *me == le)
                })
            })
    }

    pub(crate) fn layout(&self, bounds: Rect, has_minimap: bool) -> FindBarLayout {
        let right_margin = if has_minimap { 84.0 } else { 14.0 };
        let bar_w = (bounds.width - right_margin - 12.0).clamp(280.0, 480.0);
        let row_h = 26.0;
        let pad = 6.0;
        let has_err = self.error.is_some();
        let rows = if self.replace_mode { 2 } else { 1 };
        let bar_h = pad * 2.0
            + rows as f32 * row_h
            + if self.replace_mode { 4.0 } else { 0.0 }
            + if has_err { 16.0 } else { 0.0 };
        let bar_x = (bounds.right() - right_margin - bar_w).max(bounds.x + 6.0);
        let bar_y = bounds.y + 6.0;
        let bar = Rect::new(bar_x, bar_y, bar_w, bar_h);

        let y1 = bar_y + pad;
        let toggle_replace = Rect::new(bar_x + pad, y1, 20.0, row_h);
        let close_btn = Rect::new(bar.right() - pad - 22.0, y1 + 2.0, 22.0, row_h - 4.0);
        let next_btn = Rect::new(close_btn.x - 24.0, y1 + 2.0, 22.0, row_h - 4.0);
        let prev_btn = Rect::new(next_btn.x - 24.0, y1 + 2.0, 22.0, row_h - 4.0);
        let count_rect = Rect::new(prev_btn.x - 56.0, y1 + 2.0, 54.0, row_h - 4.0);

        let pill_h = row_h - 4.0;
        let pill_y = y1 + 2.0;
        let sel_btn = Rect::new(count_rect.x - 26.0, pill_y, 24.0, pill_h);
        let regex_btn = Rect::new(sel_btn.x - 26.0, pill_y, 24.0, pill_h);
        let word_btn = Rect::new(regex_btn.x - 26.0, pill_y, 24.0, pill_h);
        let case_btn = Rect::new(word_btn.x - 26.0, pill_y, 24.0, pill_h);

        let qx = toggle_replace.right() + 4.0;
        let qw = (case_btn.x - 6.0 - qx).max(60.0);
        let query_box = Rect::new(qx, y1, qw, row_h);

        let (replace_box, keep_btn, replace_btn, replace_all_btn) = if self.replace_mode {
            let y2 = y1 + row_h + 4.0;
            let all_b = Rect::new(bar.right() - pad - 26.0, y2 + 2.0, 24.0, pill_h);
            let rep_b = Rect::new(all_b.x - 26.0, y2 + 2.0, 24.0, pill_h);
            let rx = qx;
            let keep = Rect::new(rep_b.x - 26.0, y2 + 2.0, 24.0, pill_h);
            let rw = (keep.x - 6.0 - rx).max(60.0);
            (Some(Rect::new(rx, y2, rw, row_h)), Some(keep), Some(rep_b), Some(all_b))
        } else {
            (None, None, None, None)
        };

        FindBarLayout {
            bar,
            toggle_replace,
            query_box,
            case_btn,
            word_btn,
            regex_btn,
            sel_btn,
            count_rect,
            prev_btn,
            next_btn,
            close_btn,
            replace_box,
            keep_btn,
            replace_btn,
            replace_all_btn,
        }
    }

    pub(crate) fn hit_button(
        &self,
        bounds: Rect,
        has_minimap: bool,
        pt: Vec2,
    ) -> Option<FindButton> {
        if !self.open {
            return None;
        }
        let l = self.layout(bounds, has_minimap);
        if !l.bar.contains(pt) {
            return None;
        }
        if l.toggle_replace.contains(pt) {
            return Some(FindButton::ToggleReplace);
        }
        if l.query_box.contains(pt) {
            return Some(FindButton::QueryBox);
        }
        if l.case_btn.contains(pt) {
            return Some(FindButton::Case);
        }
        if l.word_btn.contains(pt) {
            return Some(FindButton::WholeWord);
        }
        if l.regex_btn.contains(pt) {
            return Some(FindButton::Regex);
        }
        if l.sel_btn.contains(pt) {
            return Some(FindButton::InSelection);
        }
        if l.prev_btn.contains(pt) {
            return Some(FindButton::Prev);
        }
        if l.next_btn.contains(pt) {
            return Some(FindButton::Next);
        }
        if l.close_btn.contains(pt) {
            return Some(FindButton::Close);
        }
        if let Some(r) = l.replace_box {
            if r.contains(pt) {
                return Some(FindButton::ReplaceBox);
            }
        }
        if l.keep_btn.is_some_and(|r| r.contains(pt)) {
            return Some(FindButton::KeepCase);
        }
        if let Some(r) = l.replace_btn {
            if r.contains(pt) {
                return Some(FindButton::ReplaceOne);
            }
        }
        if let Some(r) = l.replace_all_btn {
            if r.contains(pt) {
                return Some(FindButton::ReplaceAll);
            }
        }
        None
    }

    pub(crate) fn handle_pointer(
        &mut self,
        bounds: Rect,
        has_minimap: bool,
        phase: Phase,
        pos: Vec2,
        doc: &TextDocument,
        font: &horizon_graphics::Font,
    ) -> (bool, FindAction) {
        if !self.open {
            self.dragging = None;
            return (false, FindAction::None);
        }
        let l = self.layout(bounds, has_minimap);
        let place = |field: &LineEdit, rect: Rect| {
            field.place_at(font, Self::PX, pos.x - rect.x - Self::INSET)
        };
        if let Some(field) = self.dragging {
            let rect = match field {
                FindField::Query => Some(l.query_box),
                FindField::Replace => l.replace_box,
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
        if matches!(phase, Phase::Move) {
            self.hover = self.hit_button(bounds, has_minimap, pos);
            return (l.bar.contains(pos), FindAction::None);
        }
        if !l.bar.contains(pos) {
            if matches!(phase, Phase::Down) {
                self.focused = false;
            }
            return (false, FindAction::None);
        }
        if !matches!(phase, Phase::Down) {
            return (true, FindAction::None);
        }

        self.focused = true;
        let Some(btn) = self.hit_button(bounds, has_minimap, pos) else {
            return (true, FindAction::UiChanged);
        };
        let action = match btn {
            FindButton::ToggleReplace => {
                self.replace_mode = !self.replace_mode;
                FindAction::UiChanged
            }
            FindButton::QueryBox => {
                self.focus = FindField::Query;
                self.dragging = Some(self.focus);
                self.query.move_to(place(&self.query, l.query_box), false);
                FindAction::UiChanged
            }
            FindButton::ReplaceBox => {
                self.focus = FindField::Replace;
                self.dragging = Some(self.focus);
                if let Some(rect) = l.replace_box {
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
                        if self.replace_mode {
                            self.focus = match self.focus {
                                FindField::Query => FindField::Replace,
                                FindField::Replace => FindField::Query,
                            };
                            self.field_mut().select_all();
                        }
                        (true, FindAction::UiChanged)
                    }
                    Key::Enter | Key::KeypadEnter => {
                        let action = if mods.alt && !mods.primary() {
                            FindAction::SelectAll
                        } else if mods.primary() && self.replace_mode {
                            FindAction::ReplaceAll
                        } else if self.focus == FindField::Replace && !mods.shift {
                            FindAction::ReplaceOne
                        } else if mods.shift && self.replace_mode && self.focus == FindField::Query
                        {
                            FindAction::ReplaceOne
                        } else if mods.shift {
                            FindAction::Find(false)
                        } else {
                            FindAction::Find(true)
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

    pub(crate) fn paint(&self, ctx: &mut Paint<'_>, doc: &TextDocument, has_minimap: bool) {
        if !self.open {
            return;
        }
        let font = ctx.font;
        let theme = ctx.theme;
        let canvas = &mut *ctx.canvas;
        let scale = ctx.scale;
        let l = self.layout(ctx.bounds, has_minimap);

        crate::theme::paint_elevation(
            canvas,
            l.bar,
            crate::theme::ThemeMetrics::RADIUS_MD,
            theme.floating(),
            crate::theme::Elevation::E2,
            theme,
        );

        let chevron = if self.replace_mode {
            "chevron-down"
        } else {
            "chevron-right"
        };
        Self::draw_icon_btn(
            canvas,
            font,
            theme,
            l.toggle_replace,
            chevron,
            ">",
            false,
            self.hover == Some(FindButton::ToggleReplace),
            scale,
        );

        Self::draw_input(
            canvas,
            font,
            theme,
            l.query_box,
            &self.query,
            "Find",
            self.focused && self.focus == FindField::Query,
            self.error.is_some(),
        );
        if let Some(rbox) = l.replace_box {
            Self::draw_input(
                canvas,
                font,
                theme,
                rbox,
                &self.replace,
                "Replace",
                self.focused && self.focus == FindField::Replace,
                false,
            );
        }

        if let Some(keep) = l.keep_btn {
            Self::draw_icon_btn(
                canvas,
                font,
                theme,
                keep,
                "preserve-case",
                "AB",
                self.keep_case,
                self.hover == Some(FindButton::KeepCase),
                scale,
            );
        }

        Self::draw_icon_btn(
            canvas,
            font,
            theme,
            l.case_btn,
            "case-sensitive",
            "Aa",
            self.case_sensitive,
            self.hover == Some(FindButton::Case),
            scale,
        );
        Self::draw_icon_btn(
            canvas,
            font,
            theme,
            l.word_btn,
            "whole-word",
            "W",
            self.whole_word,
            self.hover == Some(FindButton::WholeWord),
            scale,
        );
        Self::draw_icon_btn(
            canvas,
            font,
            theme,
            l.regex_btn,
            "regex",
            ".*",
            self.regex,
            self.hover == Some(FindButton::Regex),
            scale,
        );
        Self::draw_icon_btn(
            canvas,
            font,
            theme,
            l.sel_btn,
            "selection",
            "Sel",
            self.in_selection,
            self.hover == Some(FindButton::InSelection),
            scale,
        );

        let count_text = if self.query.is_empty() {
            String::new()
        } else if self.matches.is_empty() && self.scan_complete {
            "0/0".to_owned()
        } else {
            let suffix = if self.scan_complete { "" } else { "..." };
            let idx = self
                .current_match_index(doc)
                .map(|i| (i + 1).to_string())
                .unwrap_or_else(|| "?".to_owned());
            format!("{idx}/{}{suffix}", self.matches.len())
        };
        if !count_text.is_empty() {
            let cw = font.measure(&count_text, 11.0).x;
            canvas.text(
                font,
                &count_text,
                Vec2::new(
                    l.count_rect.x + (l.count_rect.width - cw).max(0.0) * 0.5,
                    l.count_rect.y + 4.0,
                ),
                11.0,
                if self.matches.is_empty() && self.scan_complete {
                    theme.danger
                } else {
                    theme.text_dim()
                },
            );
        }

        Self::draw_icon_btn(
            canvas,
            font,
            theme,
            l.prev_btn,
            "arrow-up",
            "<",
            false,
            self.hover == Some(FindButton::Prev),
            scale,
        );
        Self::draw_icon_btn(
            canvas,
            font,
            theme,
            l.next_btn,
            "arrow-down",
            ">",
            false,
            self.hover == Some(FindButton::Next),
            scale,
        );
        Self::draw_icon_btn(
            canvas,
            font,
            theme,
            l.close_btn,
            "close",
            "x",
            false,
            self.hover == Some(FindButton::Close),
            scale,
        );

        if let Some(rb) = l.replace_btn {
            Self::draw_icon_btn(
                canvas,
                font,
                theme,
                rb,
                "replace",
                "Rep",
                false,
                self.hover == Some(FindButton::ReplaceOne),
                scale,
            );
        }
        if let Some(ab) = l.replace_all_btn {
            Self::draw_icon_btn(
                canvas,
                font,
                theme,
                ab,
                "replace-all",
                "All",
                false,
                self.hover == Some(FindButton::ReplaceAll),
                scale,
            );
        }

        if let Some(err) = &self.error {
            canvas.text(
                font,
                err,
                Vec2::new(l.bar.x + 8.0, l.bar.bottom() - 16.0),
                11.0,
                theme.danger,
            );
        }
    }

    /// Keeps the caret of both boxes in sight.
    pub(crate) fn scroll_boxes(
        &mut self,
        bounds: Rect,
        has_minimap: bool,
        font: &horizon_graphics::Font,
    ) {
        let l = self.layout(bounds, has_minimap);
        let width = |rect: Rect| rect.width - 2.0 * Self::INSET;
        self.query.keep_caret_in(font, Self::PX, width(l.query_box));
        if let Some(rect) = l.replace_box {
            self.replace.keep_caret_in(font, Self::PX, width(rect));
        }
    }

    fn draw_input(
        canvas: &mut Canvas,
        font: &horizon_graphics::Font,
        theme: &Theme,
        rect: Rect,
        value: &LineEdit,
        placeholder: &str,
        focused: bool,
        has_error: bool,
    ) {
        canvas.rounded_rect(rect, 4.0, theme.surface);
        let border = if has_error {
            theme.danger
        } else if focused {
            theme.accent
        } else {
            theme.border
        };
        canvas.stroke_rect(rect, 4.0, if focused { 1.5 } else { 1.0 }, border);

        let (text, color) = if value.is_empty() {
            (placeholder, theme.muted.with_alpha(0.6))
        } else {
            (value.text(), theme.text)
        };
        let inner = Rect::new(
            rect.x + 4.0,
            rect.y + 1.0,
            (rect.width - 8.0).max(4.0),
            rect.height - 2.0,
        );
        canvas.clipped(inner, |c| {
            let left = rect.x + Self::INSET - value.scroll;
            let bar =
                |x: f32, width: f32| Rect::new(left + x, rect.y + 4.0, width, rect.height - 8.0);
            if focused && let Some((from, to)) = value.selection_span(font, Self::PX) {
                c.fill_rect(bar(from, to - from), theme.accent.with_alpha(0.35));
            }
            let ty = rect.y + (rect.height - font.line_height(Self::PX)) * 0.5;
            c.text(font, text, Vec2::new(left, ty), Self::PX, color);
            if focused {
                c.fill_rect(bar(value.caret_x(font, Self::PX), 1.5), theme.accent);
            }
        });
    }

    fn draw_icon_btn(
        canvas: &mut Canvas,
        font: &horizon_graphics::Font,
        theme: &Theme,
        rect: Rect,
        icon: &str,
        fallback: &str,
        active: bool,
        hovered: bool,
        scale: f32,
    ) {
        if active {
            canvas.rounded_rect(rect, 6.0, theme.accent_tint());
            canvas.stroke_rect(rect, 6.0, 1.0, theme.accent.with_alpha(0.65));
        } else if hovered {
            canvas.rounded_rect(rect, 6.0, theme.hover);
        }
        let ink = if active {
            theme.accent_text()
        } else if hovered {
            theme.text
        } else {
            theme.text_dim()
        };
        if let Some(ch) = crate::display::codicon_char(icon) {
            let side = 14.0f32.min(rect.width - 4.0).min(rect.height - 4.0).max(10.0);
            let icon_rect = Rect::new(
                (rect.center().x - side * 0.5).round(),
                (rect.center().y - side * 0.5).round(),
                side,
                side,
            );
            crate::display::draw_codicon(canvas, ch, icon_rect, ink, scale);
            return;
        }
        let px = 11.0;
        let tw = font.measure(fallback, px).x;
        let ty = rect.y + (rect.height - font.line_height(px)) * 0.5;
        canvas.text(
            font,
            fallback,
            Vec2::new(rect.x + (rect.width - tw) * 0.5, ty),
            px,
            ink,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::editor::CodeEditor;

    fn press(editor: &mut CodeEditor, key: Key) -> FindAction {
        let document = TextDocument::from_text("");
        let (taken, action) = editor.find.handle_input(&InputEvent::key(key, true), Modifiers::default(), &document);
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
        let (taken, action) = editor.find.handle_input(&InputEvent::key(Key::Enter, true), alt, &document);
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
            editor.find.handle_input(&input, Modifiers::default(), &document);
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
}
