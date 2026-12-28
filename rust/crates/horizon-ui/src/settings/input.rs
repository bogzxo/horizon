//! The pointer and the keyboard on the settings page, and what the page does as time goes by. The keys are the ones
//! of `SettingsPage` in Horizon.UI: Up and Down go from row to row, Alt+Up and Alt+Down (or Ctrl+PageUp and
//! Ctrl+PageDown) from section to section, Left and Right change what the row holds, Shift+Up and Shift+Down step a
//! number, Enter starts typing or opens a choice, `/` and Ctrl+F go to the search and Ctrl+Left to the sections.
use super::model::*;
use super::page::*;
use super::said::resolved;
use crate::commands::{CaretReach, KeyChord, KeyStroke, format_chord};
use crate::{Action, EventCtx, Widget};
use glam::Vec2;
use horizon_core::Rect;
use horizon_graphics::Font;
use horizon_hidl::Value;
use horizon_input::{Event, InputEvent, Key, Modifiers, MouseButton, Phase, Pointer, Scroll};

/// How long typing into a text box has to rest before the setting is told, so a file isn't written for every letter.
const TYPING_REST: f32 = 0.6;
/// How many rows Page Up and Page Down go.
const PAGE_ROWS: i32 = 5;
/// How long a shortcut waits for the second stroke of a chord before it is the one stroke.
const CHORD_REST: f32 = 1.2;

/// What is under a pointer.
enum Hit {
    None,
    Chrome(Chrome),
    Search,
    Entry {
        entry: usize,
        part: Option<(Target, Rect)>,
    },
}

fn round4(number: f32) -> f64 {
    (f64::from(number) * 1e4).round() / 1e4
}

impl SettingsPage {
    /// Asks the page to lay its rows out again, after something it shows changed that it isn't told of, such as what
    /// a `status_of` or `disabled_reason_of` says.
    pub fn invalidate(&mut self) {
        self.revision += 1;
    }

    /// What the page knows of where it is, kept up to date from the context of every tick and event.
    fn sync(&mut self, ctx: &EventCtx) {
        // The page given the keyboard (Tab from the widget before it) lands it in the search, where the order Tab
        // walks the page in begins, so the next Tab is in the page and not past it
        if ctx.focused && !self.had_keyboard && self.focus == Focus::None {
            self.focus = Focus::Search;
        }
        self.had_keyboard = ctx.focused;
        self.last_bounds = ctx.bounds;
        if self.last_font.is_none() {
            self.last_font = Some(ctx.font.clone());
        }
        self.fit_zoom(ctx.bounds.width);
        self.rebuild();
        let frame = self.frame(ctx.bounds);
        self.ensure_layout(&ctx.font, frame.row_w);
        if let Some((group, offset)) = self.restoring.take() {
            if let Some(group) = group {
                self.go_to(&group);
            }
            self.scroll = offset;
        }
        match self.awaiting.take() {
            Some(Entry::Heading(group)) => {
                self.go_to(&group);
            }
            Some(entry) => self.scroll_to_entry(&entry),
            None => {}
        }
        self.scroll = self.scroll.clamp(0.0, self.max_scroll());
        self.nav_scroll = self.nav_scroll.clamp(0.0, self.nav_most(ctx.bounds));
        self.update_current_group();
    }

    pub(super) fn on_tick(&mut self, ctx: &mut EventCtx, dt: f32) {
        self.last_font = Some(ctx.font.clone());
        self.sync(ctx);
        self.glide_on(ctx, dt);
        self.tick_panels(ctx, dt);
        if ctx.focused
            && (self.editor.is_some() || self.focus == Focus::Search)
            && let Some(caret) = self.caret_at.get()
        {
            ctx.set_ime_area(caret);
        }
        if let Some((index, left)) = self.flash {
            let left = left - dt;
            self.flash = (left > 0.0).then_some((index, left));
            ctx.redraw();
        }
        let mut send = false;
        if let Some(editor) = self.editor.as_mut()
            && editor.unsent
            && matches!(
                self.settings[editor.setting].kind,
                SettingKind::Text | SettingKind::Secret
            )
        {
            editor.idle += dt;
            if editor.idle >= TYPING_REST {
                send = true;
            } else {
                ctx.redraw_after(TYPING_REST - editor.idle);
            }
        }
        if send {
            self.send_editor();
            changed(ctx);
        }
        if let Some((first, waited)) = self.chord_first {
            let waited = waited + dt;
            if waited >= CHORD_REST {
                if let Some(Capture::Shortcut(index)) = self.capture {
                    self.finish_chord(
                        index,
                        KeyChord {
                            first,
                            second: None,
                        },
                    );
                }
                self.capture = None;
                self.chord_first = None;
                changed(ctx);
            } else {
                self.chord_first = Some((first, waited));
                ctx.redraw_after(CHORD_REST - waited);
            }
        }
        // The keyboard went somewhere else while the page was part way through something
        if !ctx.focused
            && (self.editor.is_some()
                || self.dropdown.is_some()
                || self.capture.is_some()
                || self.chord_first.is_some())
        {
            self.lose_keyboard(ctx);
        }
    }

    /// What the page was part way through finished or let go when the keyboard leaves it.
    fn lose_keyboard(&mut self, ctx: &mut EventCtx) {
        if matches!(
            self.capture,
            Some(
                Capture::Slider(_)
                    | Capture::FlagRow(_)
                    | Capture::SearchDrag
                    | Capture::Scrollbar(_)
            )
        ) {
            ctx.release();
        }
        self.blur();
        changed(ctx);
    }

    pub(super) fn on_event(&mut self, ctx: &mut EventCtx, event: &Event) {
        self.sync(ctx);
        let font = ctx.font.clone();
        let before = self.events.len();
        self.settle_panel();
        let routed = match self.popup_event(ctx, event) {
            Some(handled) => Some(handled),
            None => self.panel_event(ctx, event),
        };
        let handled = match routed {
            Some(handled) => handled,
            None => match &event.event {
                InputEvent::Pointer(pointer) => self.on_pointer(ctx, &font, pointer),
                InputEvent::Scroll(scroll) => self.on_scroll(ctx, event, scroll),
                InputEvent::Key {
                    key, down: true, ..
                } if ctx.focused => self.on_key(&font, ctx.bounds, *key, event.modifiers),
                InputEvent::Text(text) if ctx.focused => self.on_text(&font, ctx.bounds, text),
                InputEvent::Paste(text) if ctx.focused => self.on_paste(&font, ctx.bounds, text),
                InputEvent::Focus(false) => {
                    self.lose_keyboard(ctx);
                    false
                }
                _ => false,
            },
        };
        if handled {
            ctx.consume();
            ctx.redraw();
        }
        if self.events.len() > before {
            ctx.emit(Action::Changed);
            if self.events[before..].contains(&SettingsEvent::Close) {
                ctx.emit(Action::Custom("settings.close".to_owned()));
            }
        }
        // A key that left a line copied, told to the clipboard
        if let Some(text) = self.copied.take() {
            ctx.copy_text(text);
        }
        self.settle_panel();
        if self.flash.is_some() {
            ctx.redraw_after(0.016);
        }
    }

    /// An event while a menu is open goes to the menu's control first: a click or a key is the menu's, whichever it
    /// is picked from or let go of by. `None` for an event the page goes on with.
    fn popup_event(&mut self, ctx: &mut EventCtx, event: &Event) -> Option<bool> {
        let popup = self.popup.as_mut()?;
        if !popup.widget.is_open() {
            self.popup = None;
            return None;
        }
        popup.widget.event(ctx, event);
        let mut picked = None;
        for action in ctx.take_actions() {
            match action {
                Action::Command(id) => picked = Some(id),
                other => ctx.emit(other),
            }
        }
        if !popup.widget.is_open()
            && let Some(popup) = self.popup.take()
            && let Some(id) = picked
        {
            self.pick_menu(&popup.menu, id);
        }
        matches!(
            event.event,
            InputEvent::Pointer(Pointer {
                phase: Phase::Down,
                ..
            }) | InputEvent::Key { down: true, .. }
        )
        .then_some(true)
    }

    // ----- what is under a pointer -------------------------------------------------------------------------------

    fn hit(&self, at: Vec2, font: &Font, bounds: Rect) -> Hit {
        if let Some(chrome) = self.around_at(bounds, at) {
            return Hit::Chrome(chrome);
        }
        let frame = self.frame(bounds);
        let z = self.zoom;
        if frame.search.contains(at) {
            let (filter, clear) = self.search_buttons(frame.search);
            if filter.contains(at) {
                return Hit::Chrome(Chrome::Filter);
            }
            if clear.is_some_and(|clear| clear.contains(at)) {
                return Hit::Chrome(Chrome::SearchClear);
            }
            return Hit::Search;
        }
        if let Some(nav) = frame.nav
            && nav.contains(at)
        {
            let items = self.nav_items();
            let rects = self.nav_rects(nav, &items);
            for (item, rect) in items.into_iter().zip(rects) {
                if rect.contains(at) {
                    return Hit::Chrome(item.chrome);
                }
            }
            return Hit::None;
        }
        if frame.rows.contains(at) {
            for (entry, rect) in self.visible_entries(bounds, font) {
                if !rect.contains(at) {
                    continue;
                }
                return match &self.entries[entry] {
                    Entry::Row(index) => Hit::Entry {
                        entry,
                        part: self.part_at(*index, rect, font, at),
                    },
                    Entry::Nothing => {
                        let line = Rect::new(rect.x, rect.y + 24.0 * z, rect.width, 28.0 * z);
                        let w = font
                            .measure(&resolved(&self.texts.clear_search), self.help_px())
                            .x
                            + 28.0 * z;
                        let button = Rect::new(
                            rect.x + (rect.width - w) * 0.5,
                            line.bottom() + 8.0 * z,
                            w,
                            28.0 * z,
                        );
                        if button.contains(at) {
                            Hit::Chrome(Chrome::SearchClear)
                        } else {
                            Hit::Entry { entry, part: None }
                        }
                    }
                    _ => Hit::Entry { entry, part: None },
                };
            }
        }
        Hit::None
    }

    fn part_rect(&self, index: usize, target: Target, font: &Font, bounds: Rect) -> Option<Rect> {
        let (_, rect) = self
            .visible_entries(bounds, font)
            .into_iter()
            .find(|(entry, _)| self.entries[*entry] == Entry::Row(index))?;
        let geo = self.row_geo(index, rect, font);
        self.row_parts(index, rect, &geo, font)
            .into_iter()
            .find(|(t, _)| *t == target)
            .map(|(_, r)| r)
    }

    fn update_hover(&mut self, at: Vec2, font: &Font, bounds: Rect) -> bool {
        if self.dropdown.is_some() {
            let options = self.dropdown_options(bounds);
            if let Some(i) = options
                .iter()
                .find(|(_, r)| r.contains(at))
                .map(|(i, _)| *i)
                && let Some(open) = self.dropdown.as_mut()
                && open.highlight != i
            {
                open.highlight = i;
                return true;
            }
        }
        let (hover, chrome) = match self.hit(at, font, bounds) {
            Hit::Chrome(chrome) => (None, Some(chrome)),
            Hit::Entry { entry, part } => {
                (Some((entry, part.map_or(Target::Title, |(t, _)| t))), None)
            }
            Hit::Search | Hit::None => (None, None),
        };
        let moved = hover != self.hover || chrome != self.hover_chrome;
        self.hover = hover;
        self.hover_chrome = chrome;
        self.tip = self.tip_for(self.hover, self.hover_chrome.clone());
        moved
    }

    /// What resting on a place explains: what a reset puts back, what a number can be, all of a sentence that is
    /// cut to its first, and the buttons of the page's own.
    fn tip_for(&self, hover: Option<(usize, Target)>, chrome: Option<Chrome>) -> String {
        if let Some(chrome) = chrome {
            return match chrome {
                Chrome::Close => self.texts.close_tooltip.clone(),
                Chrome::SearchClear => self.texts.clear_tooltip.clone(),
                Chrome::Filter => self.texts.filter_tooltip.clone(),
                chrome => self.around_tip(&chrome),
            };
        }
        let Some((entry, target)) = hover else {
            return String::new();
        };
        let Some(Entry::Row(index)) = self.entries.get(entry) else {
            return String::new();
        };
        let setting = &self.settings[*index];
        match target {
            Target::Reset => self.reset_text(&setting.key),
            Target::Number => self.range_text(&setting.key).unwrap_or_default(),
            _ => {
                let short = self.help_for(setting);
                if short.len() < setting.help.len() {
                    setting.help.clone()
                } else {
                    String::new()
                }
            }
        }
    }

    // ----- the pointer -------------------------------------------------------------------------------------------

    fn on_pointer(&mut self, ctx: &mut EventCtx, font: &Font, pointer: &Pointer) -> bool {
        let at = pointer.position;
        let bounds = ctx.bounds;
        match pointer.phase {
            Phase::Move => {
                match self.capture {
                    Some(Capture::Slider(index)) => {
                        self.drag_slider(index, at.x, font, bounds);
                        return true;
                    }
                    Some(Capture::SearchDrag) => {
                        let place = self.search_place(at.x, font, bounds);
                        self.search.move_to(place, true);
                        self.keep_search_caret(font, bounds);
                        return true;
                    }
                    Some(Capture::Scrollbar(grab)) => {
                        self.drag_scrollbar(at.y, grab, bounds);
                        return true;
                    }
                    _ => {}
                }
                if self.update_hover(at, font, bounds) {
                    ctx.redraw();
                }
                false
            }
            Phase::Up | Phase::Cancel => {
                if let Some(Capture::FlagRow(index)) = self.capture {
                    self.capture = None;
                    ctx.release();
                    if pointer.phase == Phase::Up {
                        if let Hit::Entry { entry, part } = self.hit(at, font, bounds)
                            && matches!(self.entries.get(entry), Some(Entry::Row(i)) if *i == index)
                            && !matches!(
                                part,
                                Some((Target::Reset | Target::Button(_) | Target::StatusAction, _))
                            )
                            && self.disabled_reason(&self.settings[index].key).is_none()
                        {
                            self.flip(index);
                        }
                    }
                    return true;
                }
                if matches!(
                    self.capture,
                    Some(Capture::Slider(_) | Capture::SearchDrag | Capture::Scrollbar(_))
                ) {
                    self.capture = None;
                    ctx.release();
                    return true;
                }
                false
            }
            Phase::Down => match pointer.button {
                MouseButton::Left => {
                    ctx.focus();
                    self.click(ctx, font, at)
                }
                MouseButton::Right => self.menu_at(at, font, bounds),
                _ => false,
            },
        }
    }

    /// A right click offers a menu: a row's reset and copies, a section's or a part's resets down the left, the
    /// filters on the search. What there is nothing to offer on is left to whatever is under the page.
    fn menu_at(&mut self, at: Vec2, font: &Font, bounds: Rect) -> bool {
        let menu = match self.hit(at, font, bounds) {
            Hit::Entry { entry, .. } => match self.entries[entry] {
                Entry::Row(index) => {
                    let key = self.settings[index].key.clone();
                    self.row_menu(&key)
                }
                _ => None,
            },
            Hit::Chrome(Chrome::NavLink(group)) if group != COMMON_LINK => {
                Some(self.section_menu(&group))
            }
            Hit::Chrome(Chrome::NavPart(part, _)) => Some(self.part_menu(&part)),
            Hit::Chrome(Chrome::Filter) => Some(self.filter_menu()),
            _ => None,
        };
        match menu {
            Some(menu) if menu.model.has_shown_actions() => {
                self.open_menu(menu, at);
                true
            }
            _ => false,
        }
    }

    fn click(&mut self, ctx: &mut EventCtx, font: &Font, at: Vec2) -> bool {
        let bounds = ctx.bounds;
        // An open dropdown takes the click first: an option picks, anywhere else closes it
        if let Some(open) = self.dropdown.take() {
            let options = self.dropdown_options_for(&open, bounds);
            if let Some(i) = options
                .iter()
                .find(|(_, r)| r.contains(at))
                .map(|(i, _)| *i)
            {
                self.dropdown = Some(open);
                self.pick_choice(i);
                return true;
            }
            let anchor = self.part_rect(open.setting, Target::Dropdown, font, bounds);
            if anchor.is_some_and(|r| r.contains(at)) {
                return true;
            }
        }
        if self.grab_scrollbar(ctx, at) {
            return true;
        }
        match self.hit(at, font, bounds) {
            Hit::Chrome(Chrome::Filter) => {
                // Its menu under it
                let filter = self.search_buttons(self.frame(bounds).search).0;
                self.open_menu(self.filter_menu(), Vec2::new(filter.x, filter.bottom()));
                true
            }
            Hit::Chrome(chrome) => {
                self.chrome_click(chrome);
                true
            }
            Hit::Search => {
                self.commit_editor();
                self.focus = Focus::Search;
                let place = self.search_place(at.x, font, bounds);
                self.search.move_to(place, false);
                self.capture = Some(Capture::SearchDrag);
                ctx.capture();
                true
            }
            Hit::Entry { entry, part } => self.entry_click(ctx, font, entry, part, at),
            Hit::None => {
                self.commit_editor();
                false
            }
        }
    }

    /// Where in the search box's text a pointer's x is.
    fn search_place(&self, x: f32, font: &Font, bounds: Rect) -> usize {
        let words = self.search_words(self.frame(bounds).search);
        self.search.place_at(font, self.body_px(), x - words.x)
    }

    fn keep_search_caret(&mut self, font: &Font, bounds: Rect) {
        let words = self.search_words(self.frame(bounds).search);
        let px = self.body_px();
        self.search.keep_caret_in(font, px, words.width);
    }

    /// A press on the rows' scroll bar: on the thumb it is taken where it is, on the track the thumb goes there.
    fn grab_scrollbar(&mut self, ctx: &mut EventCtx, at: Vec2) -> bool {
        let frame = self.frame(ctx.bounds);
        let Some((track, thumb)) = self.scrollbar_parts(frame.rows) else {
            return false;
        };
        if !track.expand(4.0).contains(at) {
            return false;
        }
        self.commit_editor();
        let grab = if thumb.contains(at) {
            at.y - thumb.y
        } else {
            thumb.height * 0.5
        };
        self.capture = Some(Capture::Scrollbar(grab));
        ctx.capture();
        self.drag_scrollbar(at.y, grab, ctx.bounds);
        true
    }

    fn drag_scrollbar(&mut self, y: f32, grab: f32, bounds: Rect) {
        let frame = self.frame(bounds);
        let Some((track, thumb)) = self.scrollbar_parts(frame.rows) else {
            return;
        };
        let travel = (track.height - thumb.height).max(1.0);
        let share = ((y - grab - track.y) / travel).clamp(0.0, 1.0);
        self.scroll = share * self.max_scroll();
        self.update_current_group();
        self.hover = None;
    }

    fn chrome_click(&mut self, chrome: Chrome) {
        self.commit_editor();
        match chrome {
            Chrome::Close => self.events.push(SettingsEvent::Close),
            Chrome::SearchClear => {
                self.set_search("");
                self.focus = Focus::Search;
            }
            Chrome::Scope(at) => {
                self.focus = Focus::Around(chrome);
                self.choose_scope(at);
            }
            Chrome::Link(at) => {
                self.focus = Focus::Around(chrome);
                self.events.push(SettingsEvent::Link(at));
            }
            Chrome::Foot(at) => {
                self.focus = Focus::Around(chrome);
                self.events.push(SettingsEvent::Foot(at));
            }
            // Opened under the funnel by the click on it, which knows where that is
            Chrome::Filter => {}
            Chrome::NavLink(group) => self.open_link(&group, false),
            Chrome::NavPart(part, run) => {
                self.toggle_part(&part);
                self.focus = Focus::Part(part, run);
            }
        }
    }

    /// A word of the search that narrows what's shown put in, or taken out if it is there.
    fn toggle_filter(&mut self, token: &str) {
        let words: Vec<String> = self
            .search
            .text()
            .split_whitespace()
            .map(str::to_owned)
            .collect();
        let has = words.iter().any(|w| w.eq_ignore_ascii_case(token));
        let mut kept: Vec<String> = words
            .into_iter()
            .filter(|w| !w.eq_ignore_ascii_case(token))
            .collect();
        if !has {
            kept.push(token.to_owned());
        }
        self.set_search(&kept.join(" "));
    }

    /// A link down the left followed: the commonly used narrow the page, a section is gone to.
    fn open_link(&mut self, group: &str, into_rows: bool) {
        self.dropdown = None;
        if group == COMMON_LINK {
            self.toggle_filter("@common");
            self.focus = Focus::Nav(group.to_owned());
            return;
        }
        if into_rows {
            self.enter_section(group);
        } else {
            self.go_to(group);
            self.focus = Focus::Nav(group.to_owned());
        }
    }

    fn entry_click(
        &mut self,
        ctx: &mut EventCtx,
        font: &Font,
        entry: usize,
        part: Option<(Target, Rect)>,
        at: Vec2,
    ) -> bool {
        match self.entries[entry].clone() {
            Entry::Heading(group) => {
                self.commit_editor();
                if self.collapsible_sections {
                    self.toggle_section(&group);
                }
                true
            }
            Entry::Advanced(group) => {
                self.commit_editor();
                self.toggle_advanced(&group);
                true
            }
            // A press in a panel is the panel's, see `panel_event`
            Entry::Nothing | Entry::Panel(_) => {
                self.commit_editor();
                true
            }
            Entry::Row(index) => {
                let Some((target, rect)) = part else {
                    self.commit_editor();
                    self.focus = Focus::Row(index);
                    if self.settings[index].kind == SettingKind::Flag
                        && self.disabled_reason(&self.settings[index].key).is_none()
                    {
                        self.capture = Some(Capture::FlagRow(index));
                        ctx.capture();
                    }
                    return true;
                };
                let keeps = self.editor.as_ref().is_some_and(|e| {
                    e.setting == index
                        && (e.target == target
                            || matches!(target, Target::EditorOk | Target::EditorCancel)
                            || (matches!(target, Target::Component(_))
                                && matches!(e.target, Target::Component(_))))
                });
                if !keeps {
                    self.commit_editor();
                }
                self.focus = Focus::Row(index);
                self.act(ctx, font, index, target, rect, at);
                true
            }
        }
    }

    /// What a click on a part of a row does.
    fn act(
        &mut self,
        ctx: &mut EventCtx,
        font: &Font,
        index: usize,
        target: Target,
        rect: Rect,
        at: Vec2,
    ) {
        let setting = self.settings[index].clone();
        let key = setting.key.clone();
        if self.disabled_reason(&key).is_some()
            && !matches!(target, Target::Title | Target::StatusAction)
        {
            return;
        }
        let z = self.zoom;
        match target {
            Target::Title => {
                if setting.kind == SettingKind::Flag && self.disabled_reason(&key).is_none() {
                    self.capture = Some(Capture::FlagRow(index));
                    ctx.capture();
                }
            }
            Target::Reset => {
                self.reset(&key);
            }
            Target::Toggle => {
                self.capture = Some(Capture::FlagRow(index));
                ctx.capture();
            }
            Target::Dropdown => self.open_dropdown(index),
            Target::Segment(which) => self.pick_card(index, which),
            Target::Number
            | Target::Text
            | Target::Component(_)
            | Target::ListItem(_)
            | Target::PairItem(_)
            | Target::ListAdd
            | Target::PairAdd => {
                let editing_here = self.editor.as_ref().is_some_and(|e| {
                    e.setting == index
                        && (e.target == target
                            || (matches!(target, Target::Component(_))
                                && matches!(e.target, Target::Component(_))))
                });
                if !editing_here {
                    self.begin_edit(index, target);
                    return;
                }
                let px = self.body_px();
                let number = self
                    .editor
                    .as_ref()
                    .filter(|editor| editor.target == Target::Number)
                    .and_then(|editor| editor.fields.first())
                    .map(|typed| self.typed_area(index, target, rect, typed.text(), font).x);
                if let Some(editor) = self.editor.as_mut() {
                    if let Target::Component(i) = target {
                        editor.active = i.min(editor.fields.len().saturating_sub(1));
                    } else if editor.fields.len() == 2 {
                        let half = (rect.width - 6.0 * z) * 0.42;
                        editor.active = usize::from(at.x > rect.x + half);
                    }
                    let first = if editor.fields.len() == 2 && editor.active == 1 {
                        rect.x + (rect.width - 6.0 * z) * 0.42 + 6.0 * z
                    } else {
                        rect.x
                    };
                    if let Some(field) = editor.fields.get_mut(editor.active) {
                        let from = number.unwrap_or(first + 8.0 * z);
                        let place = field.place_at(font, px, at.x - from);
                        field.move_to(place, false);
                    }
                }
            }
            Target::Slider => {
                self.capture = Some(Capture::Slider(index));
                ctx.capture();
                self.drag_slider(index, at.x, font, ctx.bounds);
            }
            Target::Shortcut => {
                self.capture = Some(Capture::Shortcut(index));
            }
            Target::ShortcutClear => {
                self.change(index, Value::String(String::new()));
            }
            Target::Chip(which) => self.toggle_flag(index, which),
            Target::Card(which) => self.pick_card(index, which),
            Target::Button(which) => self.press_button(&key, which),
            Target::ListRemove(i) => {
                let mut items = list_items(self.values.get(&key));
                if i < items.len() {
                    items.remove(i);
                }
                self.change(index, list_value(items));
            }
            Target::PairRemove(i) => {
                let mut pairs = pairs_of(self.values.get(&key));
                if i < pairs.len() {
                    pairs.remove(i);
                }
                self.change(index, pairs_value(pairs));
            }
            Target::EditorOk => self.commit_editor(),
            Target::EditorCancel => self.cancel_editor(),
            Target::StatusAction => {
                if let Some(action) = self.status_action(&key) {
                    (action.invoke)();
                }
            }
        }
    }

    fn flip(&mut self, index: usize) {
        let key = self.settings[index].key.clone();
        let on = matches!(self.values.get(&key), Some(Value::Bool(true)));
        self.change(index, Value::Bool(!on));
    }

    fn open_dropdown(&mut self, index: usize) {
        let setting = &self.settings[index];
        if setting.choices.is_empty() {
            return;
        }
        let highlight = match self.values.get(&setting.key) {
            Some(Value::String(chosen)) => setting
                .choices
                .iter()
                .position(|c| c.eq_ignore_ascii_case(chosen))
                .unwrap_or(0),
            _ => 0,
        };
        let mut open = OpenDropdown {
            setting: index,
            highlight,
            first: 0,
            swipe: Default::default(),
        };
        reveal_highlight(&mut open, setting.choices.len());
        self.dropdown = Some(open);
    }

    fn dropdown_options_for(&mut self, open: &OpenDropdown, bounds: Rect) -> Vec<(usize, Rect)> {
        let was = self.dropdown.take();
        self.dropdown = Some(OpenDropdown {
            setting: open.setting,
            highlight: open.highlight,
            first: open.first,
            swipe: open.swipe,
        });
        let options = self.dropdown_options(bounds);
        self.dropdown = was;
        options
    }

    /// The open dropdown's option chosen, unless it can't be.
    fn pick_choice(&mut self, option: usize) {
        let Some(open) = self.dropdown.take() else {
            return;
        };
        let setting = self.settings[open.setting].clone();
        let Some(choice) = setting.choices.get(option).cloned() else {
            return;
        };
        let refused = self
            .choice_disabled_reason_of
            .as_ref()
            .is_some_and(|of| of(&setting.key, &choice).is_some());
        if refused {
            self.dropdown = Some(open);
            return;
        }
        self.change(open.setting, Value::String(choice));
    }

    fn pick_card(&mut self, index: usize, which: usize) {
        let setting = self.settings[index].clone();
        if let Some(choice) = setting.choices.get(which) {
            self.change(index, Value::String(choice.clone()));
        }
    }

    fn toggle_flag(&mut self, index: usize, which: usize) {
        let setting = self.settings[index].clone();
        let Some(choice) = setting.choices.get(which) else {
            return;
        };
        let mut on: Vec<String> = match self.values.get(&setting.key) {
            Some(Value::Array(items)) => items
                .iter()
                .filter_map(|v| v.as_str().map(str::to_owned))
                .collect(),
            _ => Vec::new(),
        };
        match on.iter().position(|c| c.eq_ignore_ascii_case(choice)) {
            Some(at) => {
                on.remove(at);
            }
            None => on.push(choice.clone()),
        }
        let ordered: Vec<Value> = setting
            .choices
            .iter()
            .filter(|c| on.iter().any(|o| o.eq_ignore_ascii_case(c)))
            .map(|c| Value::String(c.clone()))
            .collect();
        self.change(index, Value::Array(ordered));
    }

    fn drag_slider(&mut self, index: usize, x: f32, font: &Font, bounds: Rect) {
        let Some(rect) = self.part_rect(index, Target::Slider, font, bounds) else {
            return;
        };
        let setting = self.settings[index].clone();
        let share = crate::look::parts::share_at(rect, x);
        let mut number = setting.least + share * (setting.most - setting.least);
        if setting.step > 0.0 {
            number =
                setting.least + ((number - setting.least) / setting.step).round() * setting.step;
        }
        self.change(index, Value::Number(round4(setting.kept(number))));
    }

    /// A number moved by its step (ten of them with `times`), the way the arrow keys and the wheel do.
    fn step_number(&mut self, index: usize, direction: f32, times: f32) {
        let setting = self.settings[index].clone();
        let step = if setting.step > 0.0 {
            setting.step
        } else if setting.kind == SettingKind::Whole {
            1.0
        } else if setting.most > setting.least {
            (setting.most - setting.least) / 100.0
        } else {
            1.0
        };
        let now = match self.values.get(&setting.key) {
            Some(Value::Number(n)) => *n as f32,
            _ => 0.0,
        };
        self.change(
            index,
            Value::Number(round4(setting.kept(now + direction * step * times))),
        );
    }

    /// The next of a few choices that stand beside each other, and the first one after the last.
    fn next_beside(&mut self, index: usize) {
        if !self.step_choice(index, 1) {
            self.pick_card(index, 0);
        }
    }

    /// The choice next to the one a dropdown or cards row has, skipping the ones that can't be had.
    fn step_choice(&mut self, index: usize, direction: i32) -> bool {
        let setting = self.settings[index].clone();
        let now = match self.values.get(&setting.key) {
            Some(Value::String(chosen)) => setting
                .choices
                .iter()
                .position(|c| c.eq_ignore_ascii_case(chosen)),
            _ => None,
        };
        let mut at = now.map_or(
            if direction > 0 {
                -1
            } else {
                setting.choices.len() as i64
            },
            |n| n as i64,
        );
        loop {
            at += i64::from(direction);
            if at < 0 || at as usize >= setting.choices.len() {
                return false;
            }
            let choice = &setting.choices[at as usize];
            let refused = self
                .choice_disabled_reason_of
                .as_ref()
                .is_some_and(|of| of(&setting.key, choice).is_some());
            if !refused {
                let choice = choice.clone();
                return self.change(index, Value::String(choice));
            }
        }
    }

    // ----- the wheel ---------------------------------------------------------------------------------------------

    /// The rows and the sections go on to where the wheel sent them.
    fn glide_on(&mut self, ctx: &mut EventCtx, dt: f32) {
        let before = (self.scroll, self.nav_scroll);
        let (most, nav_most) = (self.max_scroll(), self.nav_most(ctx.bounds));
        let rows = self.glide.step(&mut self.scroll, most, dt);
        let nav = self.nav_glide.step(&mut self.nav_scroll, nav_most, dt);
        if before != (self.scroll, self.nav_scroll) {
            self.update_current_group();
            // The pointer is over something else now.
            self.hover = None;
            self.hover_chrome = None;
            ctx.redraw();
        }
        if rows || nav {
            ctx.request_smooth();
        }
    }

    /// The most the sections down the left can scroll.
    fn nav_most(&self, bounds: Rect) -> f32 {
        let nav = self.frame(bounds).nav;
        nav.map_or(0.0, |nav| (self.nav_total() - nav.height).max(0.0))
    }

    fn on_scroll(&mut self, ctx: &mut EventCtx, event: &Event, scroll: &Scroll) -> bool {
        let at = event.mouse;
        if !ctx.hovered && !ctx.bounds.contains(at) {
            return false;
        }
        let frame = self.frame(ctx.bounds);
        let delta = scroll
            .pixels(Vec2::new(frame.rows.width, frame.rows.height))
            .y;
        if let Some(list) = self.dropdown_bounds(ctx.bounds)
            && list.contains(at)
        {
            if let Some(open) = self.dropdown.as_mut() {
                let count = self.settings[open.setting].choices.len();
                let row = 28.0 * self.zoom;
                let steps = if scroll.unit == horizon_input::ScrollUnit::Pixels {
                    open.swipe.take(delta, row).unsigned_abs() as usize
                } else {
                    (delta.abs() / row).round().max(1.0) as usize
                };
                let most = count.saturating_sub(DROPDOWN_ROWS);
                open.first = if delta > 0.0 {
                    open.first.saturating_sub(steps)
                } else {
                    (open.first + steps).min(most)
                };
            }
            return true;
        }
        if let Some(nav) = frame.nav
            && nav.contains(at)
        {
            let most = (self.nav_total() - nav.height).max(0.0);
            if scroll.unit == horizon_input::ScrollUnit::Lines {
                self.nav_glide.wheel(self.nav_scroll, -delta, most);
                ctx.request_smooth();
            } else {
                self.nav_scroll = (self.nav_scroll - delta).clamp(0.0, most);
            }
            return true;
        }
        if scroll.unit == horizon_input::ScrollUnit::Lines {
            let moves = self.glide.wheel(self.scroll, -delta, self.max_scroll());
            if moves {
                ctx.request_smooth();
            }
            return moves;
        }
        let before = self.scroll;
        self.scroll = (self.scroll - delta).clamp(0.0, self.max_scroll());
        self.update_current_group();
        // The pointer is over other rows now
        self.hover = None;
        before != self.scroll
    }

    // ----- the keyboard ------------------------------------------------------------------------------------------

    fn on_key(&mut self, font: &Font, bounds: Rect, key: Key, mods: Modifiers) -> bool {
        if let Some(Capture::Shortcut(index)) = self.capture {
            return self.capture_shortcut(index, key, mods);
        }
        // F1 puts the keyboard help up for where the keyboard is, the next key puts it away (an Escape is only that)
        if key == Key::F1 && !mods.primary() && !mods.alt {
            self.help_shown = !self.help_shown;
            return true;
        }
        if self.help_shown {
            self.help_shown = false;
            if key == Key::Escape {
                return true;
            }
        }
        if mods.primary() && key == Key::F {
            self.focus_search();
            return true;
        }
        if self.dropdown.is_some() {
            return self.dropdown_key(key);
        }
        if self.editor.is_some() {
            return self.editor_key(font, bounds, key, mods);
        }
        // The key of a context menu (or Shift+F10) opens what a right click on the place with the keyboard offers
        if (key == Key::Menu || (key == Key::F10 && mods.shift))
            && self.menu_for_focus(font, bounds)
        {
            return true;
        }
        match self.focus.clone() {
            Focus::Search => self.search_key(font, bounds, key, mods),
            stop @ (Focus::Nav(_) | Focus::Part(..) | Focus::Around(Chrome::Link(_))) => self.nav_key(stop, key, mods),
            Focus::Around(here) => self.around_key(&here, key, mods),
            Focus::Row(index) => self.row_key(font, bounds, index, key, mods),
            Focus::Panel(index) => self.panel_key(index, key, mods),
            Focus::None => match key {
                Key::Down => self.move_row(1),
                Key::Escape => self.escape(),
                _ => false,
            },
        }
    }

    /// The keys of a panel that it didn't take: Up and Down go on to the row or panel before and after it, Tab and
    /// Shift+Tab the same (off the ends they leave the page), Ctrl+Left over to the sections, Alt+Up and Alt+Down or
    /// Ctrl+PageUp and Ctrl+PageDown a section at a time.
    fn panel_key(&mut self, index: usize, key: Key, mods: Modifiers) -> bool {
        let primary = mods.primary();
        // A panel with places of its own takes Tab, Shift+Tab, Up and Down through them before they leave it
        if !primary
            && !mods.alt
            && matches!(key, Key::Tab | Key::Up | Key::Down)
            && self.has_panel_stops(index)
        {
            let delta = match key {
                Key::Up => -1,
                Key::Tab if mods.shift => -1,
                _ => 1,
            };
            if self.step_panel(index, delta) {
                return true;
            }
        }
        match key {
            Key::Up | Key::Down => {
                let direction = if key == Key::Up { -1 } else { 1 };
                if mods.alt {
                    self.move_section(direction);
                } else {
                    self.move_row(direction);
                }
                true
            }
            Key::PageUp | Key::PageDown if primary => {
                self.move_section(if key == Key::PageUp { -1 } else { 1 });
                true
            }
            Key::Left if primary => self.focus_nav(),
            Key::Tab => self.row_tab(mods.shift),
            Key::Escape => self.escape(),
            _ => false,
        }
    }

    /// Tab from a row or a panel goes on to the next one and off the end of the page, Shift+Tab back to the one
    /// before it and from the first over to the sections down the left, which come before the rows in the order Tab
    /// goes in (the search, the sections, the rows).
    fn row_tab(&mut self, back: bool) -> bool {
        if !back {
            return self.move_row(1) || self.focus_foot();
        }
        let first = self.stops_showing().first().copied();
        let here = match self.focus {
            Focus::Row(at) => Some(Stop::Row(at)),
            Focus::Panel(at) => Some(Stop::Panel(at)),
            _ => None,
        };
        if here.is_some() && here == first {
            return self.focus_nav() || {
                self.focus_search();
                true
            };
        }
        self.move_row(-1)
    }

    /// Where the place with the keyboard is on the screen, so a menu can open by it.
    fn focus_anchor(&mut self, font: &Font, bounds: Rect) -> Option<Vec2> {
        let frame = self.frame(bounds);
        match self.focus.clone() {
            Focus::Search => {
                let filter = self.search_buttons(frame.search).0;
                Some(Vec2::new(filter.x, filter.bottom()))
            }
            Focus::Row(index) => self
                .visible_entries(bounds, font)
                .into_iter()
                .find(|(entry, _)| self.entries[*entry] == Entry::Row(index))
                .map(|(_, rect)| Vec2::new(rect.x + 24.0 * self.zoom, rect.y + 24.0 * self.zoom)),
            Focus::Nav(_) | Focus::Part(..) => {
                let nav = frame.nav?;
                let items = self.nav_items();
                let rects = self.nav_rects(nav, &items);
                let at = self
                    .nav_stops()
                    .iter()
                    .position(|stop| *stop == self.focus)?;
                rects
                    .get(at)
                    .map(|rect| Vec2::new(rect.x + 24.0 * self.zoom, rect.bottom()))
            }
            Focus::Panel(_) | Focus::Around(_) | Focus::None => None,
        }
    }

    /// The menu of the place with the keyboard opened by it. False where there isn't one to offer.
    fn menu_for_focus(&mut self, font: &Font, bounds: Rect) -> bool {
        let Some(at) = self.focus_anchor(font, bounds) else {
            return false;
        };
        let menu = match self.focus.clone() {
            Focus::Search => Some(self.filter_menu()),
            Focus::Row(index) => {
                let key = self.settings[index].key.clone();
                self.row_menu(&key)
            }
            Focus::Nav(group) if group != COMMON_LINK => Some(self.section_menu(&group)),
            Focus::Part(part, _) => Some(self.part_menu(&part)),
            _ => None,
        };
        match menu {
            Some(menu) if menu.model.has_shown_actions() => {
                self.open_menu(menu, at);
                if let Some(popup) = &mut self.popup {
                    popup.widget.light_first();
                }
                true
            }
            _ => false,
        }
    }

    pub(super) fn escape(&mut self) -> bool {
        if self.query.searching && !self.close_on_escape_with_search {
            self.set_search("");
            self.focus = Focus::Search;
        } else {
            self.events.push(SettingsEvent::Close);
        }
        true
    }

    fn capture_shortcut(&mut self, index: usize, key: Key, mods: Modifiers) -> bool {
        if matches!(
            key,
            Key::ShiftLeft
                | Key::ShiftRight
                | Key::ControlLeft
                | Key::ControlRight
                | Key::AltLeft
                | Key::AltRight
                | Key::SuperLeft
                | Key::SuperRight
        ) {
            return true;
        }
        let bare = !mods.primary() && !mods.shift && !mods.alt;
        if key == Key::Escape && bare {
            self.capture = None;
            self.chord_first = None;
            return true;
        }
        if matches!(key, Key::Backspace | Key::Delete) && bare && self.chord_first.is_none() {
            self.capture = None;
            self.change(index, Value::String(String::new()));
            return true;
        }
        // Enter after a first stroke takes it as the whole shortcut
        if key == Key::Enter
            && bare
            && let Some((first, _)) = self.chord_first.take()
        {
            self.capture = None;
            self.finish_chord(
                index,
                KeyChord {
                    first,
                    second: None,
                },
            );
            return true;
        }
        let stroke = KeyStroke::pressed(key, mods);
        match self.chord_first.take() {
            // The first stroke waits a moment for a second to make a chord of it
            None => self.chord_first = Some((stroke, 0.0)),
            Some((first, _)) => {
                self.capture = None;
                self.finish_chord(
                    index,
                    KeyChord {
                        first,
                        second: Some(stroke),
                    },
                );
            }
        }
        true
    }

    fn finish_chord(&mut self, index: usize, chord: KeyChord) {
        self.change(index, Value::String(format_chord(chord)));
    }

    fn dropdown_key(&mut self, key: Key) -> bool {
        let Some(open) = self.dropdown.as_mut() else {
            return false;
        };
        let count = self.settings[open.setting].choices.len();
        match key {
            Key::Down => open.highlight = (open.highlight + 1).min(count.saturating_sub(1)),
            Key::Up => open.highlight = open.highlight.saturating_sub(1),
            Key::Home => open.highlight = 0,
            Key::End => open.highlight = count.saturating_sub(1),
            Key::PageDown => {
                open.highlight = (open.highlight + DROPDOWN_ROWS).min(count.saturating_sub(1));
            }
            Key::PageUp => open.highlight = open.highlight.saturating_sub(DROPDOWN_ROWS),
            Key::Enter | Key::Space => {
                let at = open.highlight;
                self.pick_choice(at);
            }
            Key::Escape | Key::Tab => self.dropdown = None,
            _ => {}
        }
        if let Some(open) = self.dropdown.as_mut() {
            reveal_highlight(open, count);
        }
        true
    }

    fn editor_key(&mut self, font: &Font, bounds: Rect, key: Key, mods: Modifiers) -> bool {
        let Some(editor) = self.editor.as_mut() else {
            return false;
        };
        let primary = mods.primary();
        match key {
            Key::Escape => {
                self.cancel_editor();
                return true;
            }
            Key::Enter | Key::Tab => {
                let backwards = key == Key::Tab && mods.shift;
                let last = editor.fields.len().saturating_sub(1);
                if backwards && editor.active > 0 {
                    editor.active -= 1;
                    editor.fields[editor.active].select_all();
                } else if !backwards && editor.active < last {
                    editor.active += 1;
                    editor.fields[editor.active].select_all();
                } else {
                    self.commit_editor();
                    if key == Key::Tab {
                        self.move_row(if backwards { -1 } else { 1 });
                    }
                }
                return true;
            }
            Key::Up | Key::Down => {
                self.commit_editor();
                self.move_row(if key == Key::Up { -1 } else { 1 });
                return true;
            }
            Key::A if primary => editor.fields[editor.active].select_all(),
            Key::C if primary => {
                let text = editor.fields[editor.active].selected_text().to_owned();
                if !text.is_empty() {
                    self.copied = Some(text);
                }
                return true;
            }
            Key::X if primary => {
                let field = &mut editor.fields[editor.active];
                let text = field.selected_text().to_owned();
                if !text.is_empty() {
                    field.backspace(CaretReach::One);
                    editor.unsent = true;
                    editor.idle = 0.0;
                    self.copied = Some(text);
                }
                return true;
            }
            // Pasting arrives as its own event
            Key::V if primary => return true,
            _ => {
                let field = &mut editor.fields[editor.active];
                let before = field.text().len();
                if !field.key(key, mods) {
                    return false;
                }
                if field.text().len() != before || matches!(key, Key::Backspace | Key::Delete) {
                    editor.unsent = true;
                    editor.idle = 0.0;
                }
            }
        }
        self.keep_editor_caret(font, bounds);
        true
    }

    /// The caret of the line being typed into kept in the room it has.
    fn keep_editor_caret(&mut self, font: &Font, bounds: Rect) {
        let Some(editor) = self.editor.as_ref() else {
            return;
        };
        let z = self.zoom;
        let target = match editor.target {
            Target::Component(_) => Target::Component(editor.active),
            other => other,
        };
        let pair = editor.fields.len() == 2;
        let active = editor.active;
        let Some(rect) = self.part_rect(editor.setting, target, font, bounds) else {
            return;
        };
        let room = if pair {
            let half = (rect.width - 6.0 * z) * 0.42;
            if active == 0 {
                half
            } else {
                rect.width - half - 6.0 * z
            }
        } else {
            rect.width
        };
        let px = self.body_px();
        let unit = match target {
            Target::Number => self.unit_width(&self.settings[editor.setting], font),
            _ => 0.0,
        };
        if let Some(field) = self.editor.as_mut().and_then(|e| e.fields.get_mut(active)) {
            field.keep_caret_in(font, px, (room - unit - 16.0 * z).max(1.0));
        }
    }

    fn search_key(&mut self, font: &Font, bounds: Rect, key: Key, mods: Modifiers) -> bool {
        let primary = mods.primary();
        match key {
            Key::Escape => return self.escape(),
            Key::Down | Key::Enter => {
                self.focus_first_row();
                return true;
            }
            Key::Up => return true,
            Key::Tab if !mods.shift => {
                if !self.focus_nav() {
                    self.focus_first_row();
                }
                return true;
            }
            Key::Tab if self.focus_scopes() => return true,
            Key::A if primary => {
                self.search.select_all();
                return true;
            }
            Key::C if primary => {
                let text = self.search.selected_text().to_owned();
                if !text.is_empty() {
                    self.copied = Some(text);
                }
                return true;
            }
            Key::X if primary => {
                let text = self.search.selected_text().to_owned();
                if !text.is_empty() {
                    self.search.backspace(CaretReach::One);
                    self.search_changed();
                    self.copied = Some(text);
                }
                return true;
            }
            Key::V if primary => return true,
            _ => {}
        }
        let before = self.search.text().to_owned();
        if !self.search.key(key, mods) {
            return false;
        }
        if self.search.text() != before {
            self.search_changed();
        }
        self.keep_search_caret(font, bounds);
        true
    }

    /// The keys of the places down the left (Commonly used, a part's heading, a section's link): Up and Down along
    /// them, Home and End to the ends, Enter or Space a section's first row or a part folded or opened, Right the
    /// same for a link and opening for a heading, Left folding the part (the keyboard going up to its heading),
    /// Tab to the rows and Shift+Tab to the search.
    fn nav_key(&mut self, here: Focus, key: Key, mods: Modifiers) -> bool {
        let stops = self.nav_stops();
        let at = stops.iter().position(|stop| *stop == here);
        match key {
            Key::Down => {
                let to = at.map_or(0, |a| (a + 1).min(stops.len().saturating_sub(1)));
                if let Some(stop) = stops.get(to) {
                    self.focus_nav_stop(stop.clone());
                }
            }
            Key::Up => match at {
                Some(0) | None => self.focus_search(),
                Some(a) => self.focus_nav_stop(stops[a - 1].clone()),
            },
            // The ends of the links, headings not counted (`SettingsPage.LinkAtEnd`): Home is Commonly used while that
            // is listed, else the first link showing; End the last link showing. With no link showing (every part
            // folded) neither goes anywhere.
            Key::Home => {
                let common = Focus::Nav(COMMON_LINK.to_owned());
                let first = if stops.first() == Some(&common) {
                    Some(&common)
                } else {
                    stops.iter().find(|stop| matches!(stop, Focus::Nav(_)))
                };
                if let Some(stop) = first {
                    self.focus_nav_stop(stop.clone());
                }
            }
            Key::End => {
                let last = stops
                    .iter()
                    .rev()
                    .find(|stop| matches!(stop, Focus::Nav(group) if group != COMMON_LINK));
                if let Some(stop) = last {
                    self.focus_nav_stop(stop.clone());
                }
            }
            Key::Enter | Key::Space => match &here {
                Focus::Nav(group) => self.open_link(group, true),
                Focus::Part(part, _) => self.toggle_part(part),
                Focus::Around(Chrome::Link(at)) => self.events.push(SettingsEvent::Link(*at)),
                _ => {}
            },
            Key::Right if !mods.shift => match &here {
                Focus::Nav(group) => self.open_link(group, true),
                Focus::Part(part, _) => self.set_part_collapsed(part, false),
                Focus::Around(Chrome::Link(at)) => self.events.push(SettingsEvent::Link(*at)),
                _ => {}
            },
            Key::Left if !mods.shift => match &here {
                Focus::Nav(group) if group != COMMON_LINK => {
                    let part = part_of(group, &self.texts.general);
                    let run = self.heading_run_of(group);
                    self.set_part_collapsed(&part, true);
                    self.focus_nav_stop(Focus::Part(part, run));
                }
                Focus::Part(part, _) => self.set_part_collapsed(part, true),
                _ => return false,
            },
            Key::Tab if !mods.shift => {
                if !self.focus_first_row() {
                    self.focus_search();
                }
            }
            Key::Tab => self.focus_search(),
            Key::Escape => return self.escape(),
            _ => return false,
        }
        true
    }

    fn row_key(
        &mut self,
        font: &Font,
        bounds: Rect,
        index: usize,
        key: Key,
        mods: Modifiers,
    ) -> bool {
        let setting = self.settings[index].clone();
        let editable = self.disabled_reason(&setting.key).is_none();
        let primary = mods.primary();
        match key {
            Key::Up | Key::Down => {
                let direction = if key == Key::Up { -1 } else { 1 };
                if mods.alt {
                    self.move_section(direction);
                } else if mods.shift
                    && matches!(setting.kind, SettingKind::Number | SettingKind::Whole)
                {
                    if editable {
                        self.step_number(index, -(direction as f32), 1.0);
                    }
                } else {
                    self.move_row(direction);
                }
                true
            }
            Key::PageUp | Key::PageDown => {
                let direction = if key == Key::PageUp { -1 } else { 1 };
                if primary {
                    self.move_section(direction);
                } else {
                    self.move_row(direction * PAGE_ROWS);
                }
                true
            }
            // Home and End on a line to type into go to the ends of the line, the way a text box takes them; on anything
            // else they go to the first and the last row that has something to set
            Key::Home | Key::End if editable && is_typed_kind(setting.kind) => {
                self.begin_edit(index, first_target(setting.kind));
                self.editor_key(font, bounds, key, mods)
            }
            Key::Home | Key::End => {
                let rows = self.rows_with_controls();
                let to = if key == Key::Home {
                    rows.first()
                } else {
                    rows.last()
                };
                if let Some(to) = to.copied() {
                    self.focus_row(to);
                }
                true
            }
            Key::Left if primary => self.focus_nav(),
            Key::Left | Key::Right => {
                if !editable {
                    return false;
                }
                let direction = if key == Key::Left { -1 } else { 1 };
                let times = if mods.shift { 10.0 } else { 1.0 };
                match setting.kind {
                    SettingKind::Flag => {
                        self.change(index, Value::Bool(direction > 0));
                        true
                    }
                    SettingKind::Choice | SettingKind::Cards => {
                        self.step_choice(index, direction);
                        true
                    }
                    SettingKind::Number | SettingKind::Whole => {
                        self.step_number(index, direction as f32, times);
                        true
                    }
                    _ => false,
                }
            }
            Key::Enter | Key::Space => {
                if !editable {
                    return true;
                }
                if setting.buttons_only {
                    if !setting.buttons.is_empty() {
                        self.press_button(&setting.key, 0);
                    }
                    return true;
                }
                match setting.kind {
                    SettingKind::Flag => self.flip(index),
                    SettingKind::Choice if self.segments(&setting).is_some() => self.next_beside(index),
                    SettingKind::Choice => self.open_dropdown(index),
                    SettingKind::Shortcut => self.capture = Some(Capture::Shortcut(index)),
                    _ if key == Key::Space => return false,
                    SettingKind::Number | SettingKind::Whole => {
                        self.begin_edit(index, Target::Number)
                    }
                    SettingKind::Text | SettingKind::Secret => self.begin_edit(index, Target::Text),
                    SettingKind::Vec => self.begin_edit(index, Target::Component(0)),
                    SettingKind::List => self.begin_edit(index, Target::ListAdd),
                    SettingKind::Pairs => self.begin_edit(index, Target::PairAdd),
                    SettingKind::Flags | SettingKind::Cards => {}
                }
                true
            }
            Key::Delete if editable && self.modified.contains(&setting.key) => {
                self.reset(&setting.key);
                true
            }
            Key::Escape => self.escape(),
            Key::Tab => self.row_tab(mods.shift),
            _ => false,
        }
    }

    // ----- typing ------------------------------------------------------------------------------------------------

    fn on_text(&mut self, font: &Font, bounds: Rect, text: &str) -> bool {
        let typed: String = text.chars().filter(|c| !c.is_control()).collect();
        if typed.is_empty() {
            return false;
        }
        if self.capture.is_some() || self.dropdown.is_some() {
            return true;
        }
        if self.editor.is_some() {
            return self.type_into_editor(font, bounds, &typed);
        }
        match self.focus.clone() {
            Focus::Search => {
                self.search.insert(&typed);
                self.search_changed();
                self.keep_search_caret(font, bounds);
                true
            }
            Focus::Row(index) => {
                let setting = self.settings[index].clone();
                if self.disabled_reason(&setting.key).is_none() {
                    let target = match setting.kind {
                        SettingKind::Number | SettingKind::Whole => Some(Target::Number),
                        SettingKind::Text | SettingKind::Secret => Some(Target::Text),
                        _ => None,
                    };
                    if let Some(target) = target {
                        let typed = if target == Target::Number {
                            numeric_only(&typed)
                        } else {
                            typed
                        };
                        if typed.is_empty() {
                            return true;
                        }
                        self.begin_edit_with(index, target, &typed);
                        return true;
                    }
                }
                if typed == "/" {
                    self.focus_search();
                    return true;
                }
                false
            }
            Focus::Panel(_) => false,
            Focus::Nav(_) | Focus::Part(..) | Focus::Around(_) | Focus::None => {
                if typed == "/" {
                    self.focus_search();
                } else if typed.trim().is_empty() {
                    return false;
                } else {
                    self.focus_search();
                    self.search.insert(&typed);
                    self.search_changed();
                }
                true
            }
        }
    }

    fn type_into_editor(&mut self, font: &Font, bounds: Rect, typed: &str) -> bool {
        let Some(editor) = self.editor.as_mut() else {
            return false;
        };
        let numeric = matches!(
            self.settings[editor.setting].kind,
            SettingKind::Number | SettingKind::Whole | SettingKind::Vec
        );
        let typed = if numeric {
            numeric_only(typed)
        } else {
            typed.to_owned()
        };
        if typed.is_empty() {
            return true;
        }
        editor.fields[editor.active].insert(&typed);
        editor.unsent = true;
        editor.idle = 0.0;
        self.keep_editor_caret(font, bounds);
        true
    }

    fn on_paste(&mut self, font: &Font, bounds: Rect, text: &str) -> bool {
        let one_line: String = text
            .chars()
            .map(|c| {
                if c == '\n' || c == '\r' || c == '\t' {
                    ' '
                } else {
                    c
                }
            })
            .collect();
        if self.editor.is_some() {
            return self.type_into_editor(font, bounds, one_line.trim_end());
        }
        if self.focus == Focus::Search {
            self.search.insert(one_line.trim());
            self.search_changed();
            return true;
        }
        false
    }
}

/// Whether what sets a setting is a line to type into from the start, where the C# page's first control for the row is
/// a `TextBox` (a number box is one) and so `RowKey` leaves Home and End to its caret. A list's or a pairs' first
/// control is the button that starts adding, so those keep Home and End for the page.
fn is_typed_kind(kind: SettingKind) -> bool {
    matches!(
        kind,
        SettingKind::Number
            | SettingKind::Whole
            | SettingKind::Text
            | SettingKind::Secret
            | SettingKind::Vec
    )
}

/// The line of a setting's controls the keyboard starts in.
fn first_target(kind: SettingKind) -> Target {
    match kind {
        SettingKind::Number | SettingKind::Whole => Target::Number,
        SettingKind::Vec => Target::Component(0),
        _ => Target::Text,
    }
}

/// What a number can be typed with.
fn numeric_only(typed: &str) -> String {
    typed
        .chars()
        .filter(|c| c.is_ascii_digit() || matches!(c, '-' | '+' | '.' | 'e' | 'E' | ',' | ' '))
        .collect()
}

/// The dropdown's viewport moved just far enough to have the lit option in it.
fn reveal_highlight(open: &mut OpenDropdown, count: usize) {
    let most = count.saturating_sub(DROPDOWN_ROWS);
    if open.highlight < open.first {
        open.first = open.highlight;
    } else if open.highlight >= open.first + DROPDOWN_ROWS {
        open.first = open.highlight + 1 - DROPDOWN_ROWS;
    }
    open.first = open.first.min(most);
}
