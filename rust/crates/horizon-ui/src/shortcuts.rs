//! The keyboard shortcuts of a program as a page: found by the name of a command or by pressing the keys, and changed in place.
//!
//! The page knows nothing of what a command does or of what two commands would do with the same keys. It says what somebody wants
//! ([`ShortcutsEvent`]), and the program changes its keys and gives the page the new rows, or asks back ([`ShortcutsPage::ask`]).
mod draw;
#[cfg(test)]
mod tests;

use glam::Vec2;
use horizon_core::Rect;
use horizon_graphics::Font;
use horizon_input::{Event, InputEvent, Key, Modifiers, MouseButton, Phase, Pointer, ScrollUnit};

use crate::commands::{KeyChord, KeyStroke, format_chord, format_key_stroke, parse_chord};
use crate::controls::TextBox;
use crate::menus::ContextMenuEntry;
use crate::motion::Glide;
use crate::theme::Tone;
use crate::{Action, Cursor, EventCtx, Paint, Theme, Widget};
use draw::Places;

/// How long the first keys of two wait for the second, and how soon a second press makes a double one.
const CHORD_REST: f32 = 1.2;
const DOUBLE: f64 = 0.4;
const LONGEST_SEARCH: usize = 80;
/// How many answers there are when others have the keys already.
const ANSWERS: usize = 3;

/// Who gave a command its keys.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum KeysFrom {
    /// The program itself.
    #[default]
    Program,
    /// Whoever uses it.
    Own,
    /// Something that was added to the program, by its name.
    Added(String),
}

/// A command and its keys.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Shortcut {
    /// What the program knows it by.
    pub id: String,
    pub name: String,
    /// What it belongs to, such as a menu.
    pub group: String,
    /// All keys that do it, those that somebody changes first.
    pub keys: Vec<String>,
    /// Where the keys hold, empty for everywhere.
    pub place: String,
    pub from: KeysFrom,
    /// Names it has in other programs. It is found by them too.
    pub also: Vec<String>,
    /// Another command has the same keys and can be meant as well.
    pub clashes: bool,
    /// Why nobody can change the keys here, if nobody can.
    pub fixed: Option<String>,
}

/// What somebody wants on a [`ShortcutsPage`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ShortcutsEvent {
    /// These keys for a command. If others have them, the program [asks](ShortcutsPage::ask).
    Give {
        id: String,
        keys: String,
    },
    /// The answer to that: these keys for the command, and the others keep them or lose them.
    Settle {
        id: String,
        keys: String,
        others_keep: bool,
    },
    /// No keys for a command.
    Clear {
        id: String,
    },
    /// The keys that a command had from the program.
    PutBack {
        id: String,
    },
    PutBackAll,
    Close,
}

/// Keys that somebody wants for a command and that others have already.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Question {
    id: String,
    keys: String,
    others: Vec<String>,
    /// The answer that Enter gives.
    answer: usize,
}

/// What can be pressed besides the rows and the search.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Part {
    Close,
    /// Leaves only what somebody changed, or what clashes.
    Changed,
    Clashes,
    Column(usize),
    /// The pencil of a row.
    Edit(usize),
    /// A button of the plate.
    Plate(usize),
    PutBackAll,
}

/// What the search leaves.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct Wanted {
    words: Vec<String>,
    is_changed: bool,
    is_clash: bool,
    from: Option<String>,
    place: Option<String>,
}

impl Wanted {
    const CHANGED: &'static str = "@modified";
    const CLASHES: &'static str = "@conflicts";

    fn read(typed: &str) -> Self {
        let mut wanted = Self::default();
        for word in typed.split_whitespace() {
            let word = word.to_lowercase();
            if word == Self::CHANGED {
                wanted.is_changed = true;
            } else if word == Self::CLASHES {
                wanted.is_clash = true;
            } else if let Some(from) = word.strip_prefix("@source:") {
                wanted.from = Some(from.to_owned());
            } else if let Some(place) = word.strip_prefix("@when:") {
                wanted.place = Some(place.to_owned());
            } else if let Some(group) = word.strip_suffix(':').filter(|group| !group.contains('+')) {
                wanted.words.push(group.to_owned());
            } else {
                wanted.words.push(word);
            }
        }
        wanted
    }

    fn leaves(&self, row: &Shortcut) -> bool {
        let has = |text: &str, word: &str| text.to_lowercase().contains(word);
        let from = |word: &str| match &row.from {
            KeysFrom::Program => "default".starts_with(word),
            KeysFrom::Own => "user".starts_with(word),
            KeysFrom::Added(name) => "extension".starts_with(word) || has(name, word),
        };
        let found = |word: &String| {
            let words = [&row.name, &row.group].into_iter().chain(&row.keys).chain(&row.also);
            words.into_iter().any(|text| has(text, word))
        };
        (!self.is_changed || row.from == KeysFrom::Own)
            && (!self.is_clash || row.clashes)
            && self.from.as_deref().is_none_or(from)
            && self.place.as_deref().is_none_or(|word| has(&row.place, word))
            && self.words.iter().all(found)
    }
}

/// The page itself. It says [`Action::Changed`] when there is something in [`take_events`](Self::take_events).
#[derive(Clone)]
pub struct ShortcutsPage {
    pub title: String,
    /// What the program is called in the last column.
    pub program: String,
    /// The name of the keys as they come, such as those of another program somebody is used to.
    pub set: String,
    pub show_close: bool,
    rows: Vec<Shortcut>,
    /// The rows that the search leaves, in the order they stand.
    shown: Vec<usize>,
    /// The column they are sorted by, and whether from the end.
    order: Option<(usize, bool)>,
    chosen: Option<usize>,
    field: TextBox,
    /// The keys that were pressed to look for what is on them.
    pressed: Option<KeyChord>,
    /// The row that gets new keys, the first ones of two, and how long they have waited for the second ones.
    taking: Option<usize>,
    first: Option<(KeyStroke, f32)>,
    question: Option<Question>,
    says: (String, Tone),
    scroll: f32,
    glide: Glide,
    /// How far down the thumb of the scroll bar it is held.
    held: Option<f32>,
    pointer: Option<Vec2>,
    armed: Option<Part>,
    last_press: Option<(usize, f64)>,
    /// Where the page is, as of the last event or tick.
    bounds: Rect,
    row: f32,
    events: Vec<ShortcutsEvent>,
}

impl Default for ShortcutsPage {
    fn default() -> Self {
        let mut field = TextBox::search("A command, or press keys");
        field.set_max_length(LONGEST_SEARCH);
        Self {
            title: "Keyboard Shortcuts".to_owned(),
            program: "Default".to_owned(),
            set: "Default".to_owned(),
            show_close: false,
            rows: Vec::new(),
            shown: Vec::new(),
            order: None,
            chosen: None,
            field,
            pressed: None,
            taking: None,
            first: None,
            question: None,
            says: (String::new(), Tone::Neutral),
            scroll: 0.0,
            glide: Glide::default(),
            held: None,
            pointer: None,
            armed: None,
            last_press: None,
            bounds: Rect::ZERO,
            row: Theme::default().rows().list,
            events: Vec::new(),
        }
    }
}

impl ShortcutsPage {
    #[must_use]
    pub fn new(rows: Vec<Shortcut>) -> Self {
        let mut page = Self::default();
        page.set_rows(rows);
        page
    }

    /// Other rows. The search, the order and what is chosen stay.
    pub fn set_rows(&mut self, rows: Vec<Shortcut>) {
        if rows == self.rows {
            return;
        }
        let id_of = |at: Option<usize>| at.and_then(|at| self.rows.get(at)).map(|row| row.id.clone());
        let (chosen, taking) = (id_of(self.chosen), id_of(self.taking));
        self.rows = rows;
        let place_of = |id: Option<String>| id.and_then(|id| self.rows.iter().position(|row| row.id == id));
        (self.chosen, self.taking) = (place_of(chosen), place_of(taking));
        self.look();
    }

    #[must_use]
    pub fn rows(&self) -> &[Shortcut] {
        &self.rows
    }

    /// The rows that the search leaves, in the order they stand.
    pub fn shown(&self) -> impl Iterator<Item = &Shortcut> {
        self.shown.iter().map(|&at| &self.rows[at])
    }

    #[must_use]
    pub fn chosen(&self) -> Option<&Shortcut> {
        self.rows.get(self.chosen?)
    }

    pub fn take_events(&mut self) -> Vec<ShortcutsEvent> {
        std::mem::take(&mut self.events)
    }

    /// Looks for commands by words, and by `@modified`, `@conflicts`, `@source:` and `@when:`.
    pub fn search_for(&mut self, words: &str) {
        self.pressed = None;
        self.field.set_text(words);
        self.field.move_end();
        self.look();
        self.go_to_first();
    }

    #[must_use]
    pub fn search(&self) -> &str {
        self.field.text()
    }

    /// Looks for what is on these keys.
    pub fn look_for_keys(&mut self, keys: KeyChord) {
        self.pressed = Some(keys);
        self.look();
        self.go_to_first();
    }

    /// Whether every key that is pressed belongs to the page now, because a command gets new ones.
    #[must_use]
    pub fn takes_keys(&self) -> bool {
        self.taking.is_some()
    }

    /// The command waits for its new keys, as after Enter on its row.
    pub fn give_keys_to(&mut self, id: &str) {
        if let Some(at) = self.rows.iter().position(|row| row.id == id) {
            if !self.shown.contains(&at) {
                self.search_for("");
            }
            self.choose(at);
            self.begin(at);
        }
    }

    /// Others have the keys that somebody wants for a command. The page asks whether they lose them or keep them as well.
    pub fn ask(&mut self, id: impl Into<String>, keys: impl Into<String>, others: Vec<String>) {
        self.question = Some(Question {
            id: id.into(),
            keys: keys.into(),
            others,
            answer: 0,
        });
    }

    #[must_use]
    pub fn is_asking(&self) -> bool {
        self.question.is_some()
    }

    /// Says something below the rows, such as which keys a command has now. The next press takes it away.
    pub fn say(&mut self, says: impl Into<String>, tone: Tone) {
        self.says = (says.into(), tone);
    }

    fn count(&self, is_one: impl Fn(&Shortcut) -> bool) -> usize {
        self.rows.iter().filter(|row| is_one(row)).count()
    }

    fn look(&mut self) {
        let wanted = Wanted::read(self.field.text());
        let is_shown = |row: &Shortcut| match self.pressed {
            Some(keys) => row.keys.iter().any(|on| begins_with(on, keys)),
            None => wanted.leaves(row),
        };
        self.shown = (0..self.rows.len()).filter(|&at| is_shown(&self.rows[at])).collect();
        if let Some((column, from_end)) = self.order {
            let word = |at: usize| {
                let row = &self.rows[at];
                match column {
                    0 => row.name.to_lowercase(),
                    1 => row.keys.join(" ").to_lowercase(),
                    2 => row.place.to_lowercase(),
                    _ => self.from(row).to_lowercase(),
                }
            };
            let mut shown = self.shown.clone();
            // Those that have nothing there are the last ones either way.
            shown.sort_by_cached_key(|&at| (word(at), at));
            if from_end {
                shown.reverse();
            }
            shown.sort_by_key(|&at| word(at).is_empty());
            self.shown = shown;
        }
        if self.chosen.is_some_and(|at| !self.shown.contains(&at)) {
            self.chosen = self.shown.first().copied();
        }
        if self.taking.is_some_and(|at| !self.shown.contains(&at)) {
            self.stop_taking();
        }
    }

    fn from<'a>(&'a self, row: &'a Shortcut) -> &'a str {
        match &row.from {
            KeysFrom::Program => &self.program,
            KeysFrom::Own => "you",
            KeysFrom::Added(name) => name,
        }
    }

    fn go_to_first(&mut self) {
        self.chosen = self.shown.first().copied();
        self.scroll = 0.0;
    }

    fn choose(&mut self, at: usize) {
        self.chosen = Some(at);
        let list = self.places(self.bounds).list;
        if let Some(place) = self.shown.iter().position(|&shown| shown == at)
            && !list.is_empty()
        {
            let top = place as f32 * self.row;
            self.scroll = self.scroll.min(top).max(top + self.row - list.height);
        }
    }

    /// Chooses the row that is so many below the chosen one.
    fn step(&mut self, by: isize) {
        let last = self.shown.len().saturating_sub(1);
        let now = self.chosen.and_then(|at| self.shown.iter().position(|&shown| shown == at));
        let next = now.map_or(0, |now| now.saturating_add_signed(by).min(last));
        if let Some(&at) = self.shown.get(next) {
            self.choose(at);
        }
    }

    /// The chosen row is ready to get new keys.
    fn begin(&mut self, at: usize) {
        self.question = None;
        self.says = (String::new(), Tone::Neutral);
        if let Some(why) = &self.rows[at].fixed {
            self.says = (why.clone(), Tone::Warning);
            return;
        }
        self.taking = Some(at);
        self.first = None;
    }

    fn stop_taking(&mut self) {
        self.taking = None;
        self.first = None;
    }

    /// The keys are complete.
    fn give(&mut self, keys: KeyChord) {
        if let Some(row) = self.taking.and_then(|at| self.rows.get(at)) {
            let id = row.id.clone();
            let keys = format_chord(keys);
            self.events.push(ShortcutsEvent::Give { id, keys });
        }
        self.stop_taking();
    }

    /// Something for the chosen row, if its keys can be changed.
    fn for_chosen(&mut self, event: impl Fn(String) -> ShortcutsEvent) {
        let Some(row) = self.chosen() else {
            return;
        };
        match &row.fixed {
            Some(why) => self.says = (why.clone(), Tone::Warning),
            None => {
                let id = row.id.clone();
                self.events.push(event(id));
            }
        }
    }

    fn answer(&mut self, others_keep: Option<bool>) {
        if let Some(Question { id, keys, .. }) = self.question.take()
            && let Some(others_keep) = others_keep
        {
            self.events.push(ShortcutsEvent::Settle { id, keys, others_keep });
        }
    }

    /// Leaves only the rows with a word like `@modified`, or all of them again.
    fn toggle(&mut self, word: &str) {
        let has_it = self.pressed.is_none() && self.field.text().split_whitespace().any(|typed| typed == word);
        self.search_for(if has_it { "" } else { word });
    }

    fn press(&mut self, part: Part) {
        match part {
            Part::Close => self.events.push(ShortcutsEvent::Close),
            Part::Changed => self.toggle(Wanted::CHANGED),
            Part::Clashes => self.toggle(Wanted::CLASHES),
            Part::Column(column) => {
                self.order = match self.order {
                    Some((by, false)) if by == column => Some((column, true)),
                    Some((by, true)) if by == column => None,
                    _ => Some((column, false)),
                };
                self.look();
            }
            Part::Edit(at) => {
                self.choose(at);
                self.begin(at);
            }
            Part::Plate(button) => match (self.question.is_some(), button) {
                (true, 0) => self.answer(Some(false)),
                (true, 1) => self.answer(Some(true)),
                (true, _) => self.answer(None),
                (false, _) => {
                    if let Some(at) = self.chosen {
                        self.begin(at);
                    }
                }
            },
            Part::PutBackAll => self.events.push(ShortcutsEvent::PutBackAll),
        }
    }

    /// A key while a command waits for its new ones. All of them are its own but Escape, which leaves the old ones.
    fn take_key(&mut self, key: Key, held: Modifiers) {
        if key == Key::Escape {
            self.stop_taking();
        } else if !key.is_modifier() {
            let stroke = KeyStroke::pressed(key, held);
            match self.first.take() {
                Some((first, _)) => self.give(KeyChord {
                    first,
                    second: Some(stroke),
                }),
                None => self.first = Some((stroke, 0.0)),
            }
        }
    }

    /// The keys to look for after another stroke: two of them if there is a command on both.
    fn after(&self, stroke: KeyStroke) -> Option<KeyChord> {
        let both = self.pressed.filter(|keys| keys.second.is_none()).map(|keys| KeyChord {
            first: keys.first,
            second: Some(stroke),
        });
        let is_on = |keys: &KeyChord| {
            let mut all = self.rows.iter().flat_map(|row| &row.keys);
            all.any(|on| parse_chord(on).as_ref() == Some(keys))
        };
        both.filter(is_on).or_else(|| {
            is_a_shortcut(stroke).then_some(KeyChord {
                first: stroke,
                second: None,
            })
        })
    }

    /// Whether the page took the key.
    fn key(&mut self, ctx: &mut EventCtx, event: &Event, key: Key) -> bool {
        let held = event.modifiers;
        if self.taking.is_some() {
            self.take_key(key, held);
            return true;
        }
        if !key.is_modifier() {
            self.says = (String::new(), Tone::Neutral);
        }
        let stroke = KeyStroke::pressed(key, held);
        if !key.is_modifier()
            && let Some(keys) = self.after(stroke)
        {
            // What was typed stays for keys that also write a letter, such as an @ in some countries.
            if !(stroke.control && stroke.alt) {
                self.field.set_text("");
            }
            self.question = None;
            self.look_for_keys(keys);
            return true;
        }
        if let Some(question) = &mut self.question {
            match key {
                Key::Left => question.answer = question.answer.saturating_sub(1),
                Key::Right => question.answer = (question.answer + 1).min(ANSWERS - 1),
                Key::Enter | Key::KeypadEnter => {
                    let answer = question.answer;
                    self.press(Part::Plate(answer));
                }
                Key::Escape => self.answer(None),
                _ => return false,
            }
            return true;
        }
        let page = (self.places(self.bounds).list.height / self.row).floor().max(1.0) as isize;
        match key {
            Key::Escape if self.pressed.is_some() || !self.field.text().is_empty() => self.search_for(""),
            Key::Escape => self.events.push(ShortcutsEvent::Close),
            Key::Up => self.step(-1),
            Key::Down => self.step(1),
            Key::PageUp => self.step(-page),
            Key::PageDown => self.step(page),
            Key::Enter | Key::KeypadEnter => match self.chosen {
                Some(at) => self.begin(at),
                None => {}
            },
            // In the words that are typed they do what they do there.
            Key::Delete if self.field.text().is_empty() => self.for_chosen(|id| ShortcutsEvent::Clear { id }),
            Key::Backspace if self.pressed.is_some() => self.search_for(""),
            Key::Backspace if self.field.text().is_empty() => self.for_chosen(|id| ShortcutsEvent::PutBack { id }),
            Key::Home if self.field.text().is_empty() => self.step(isize::MIN),
            Key::End if self.field.text().is_empty() => self.step(self.shown.len() as isize),
            _ => return self.ask_field(ctx, event),
        }
        true
    }

    /// Hands an event to the search. Whether it took it.
    fn ask_field(&mut self, ctx: &mut EventCtx, event: &Event) -> bool {
        let place = self.places(ctx.bounds).field;
        let mut child = ctx.nested(place);
        self.field.event(&mut child, event);
        let is_other = child.take_actions().contains(&Action::Changed);
        let took_it = child.consumed();
        ctx.absorb(child);
        if is_other {
            self.pressed = None;
            self.look();
            self.go_to_first();
        }
        took_it
    }

    fn part_at(&self, at: Vec2) -> Option<Part> {
        let places = self.places(self.bounds);
        let one = |area: Option<Rect>, part: Part| area.filter(|area| area.contains(at)).map(|_| part);
        let among = |areas: &[Rect]| areas.iter().position(|area| area.contains(at));
        one(places.close, Part::Close)
            .or_else(|| one(places.changed, Part::Changed))
            .or_else(|| one(places.clashes, Part::Clashes))
            .or_else(|| one(places.put_back, Part::PutBackAll))
            .or_else(|| among(&places.columns).map(Part::Column))
            .or_else(|| among(&places.buttons).map(Part::Plate))
            .or_else(|| {
                let at_row = self.row_at(&places, at)?;
                let row = self.row_place(&places, at_row);
                let pencil = places.pencil(row);
                pencil.contains(at).then(|| Part::Edit(self.shown[at_row]))
            })
    }

    /// Which of the shown rows is there.
    fn row_at(&self, places: &Places, at: Vec2) -> Option<usize> {
        if !places.list.contains(at) {
            return None;
        }
        let row = ((at.y - places.list.y + self.scroll) / self.row) as usize;
        (row < self.shown.len()).then_some(row)
    }

    fn on_pointer(&mut self, ctx: &mut EventCtx, event: &Event, pointer: &Pointer) -> bool {
        let at = pointer.position;
        self.pointer = Some(at);
        let places = self.places(ctx.bounds);
        match pointer.phase {
            Phase::Move => {
                if let Some(grab) = self.held {
                    self.drag_thumb(&places, at.y - grab);
                } else {
                    self.ask_field(ctx, event);
                }
                ctx.redraw();
                false
            }
            Phase::Down if places.field.contains(at) => {
                ctx.focus();
                self.stop_taking();
                if self.pressed.is_some() {
                    self.search_for("");
                    return true;
                }
                self.ask_field(ctx, event);
                true
            }
            Phase::Down if pointer.button != MouseButton::Middle => {
                if let Some(thumb) = self.thumb(places.list).filter(|thumb| thumb.expand(4.0).contains(at)) {
                    self.held = Some(at.y - thumb.y);
                    ctx.capture();
                    return true;
                }
                self.armed = self.part_at(at).filter(|_| pointer.button == MouseButton::Left);
                if self.armed.is_some() {
                    ctx.focus();
                    return true;
                }
                let Some(row) = self.row_at(&places, at) else {
                    return false;
                };
                ctx.focus();
                self.stop_taking();
                self.says = (String::new(), Tone::Neutral);
                let row = self.shown[row];
                self.choose(row);
                if pointer.button == MouseButton::Right {
                    return false;
                }
                let is_double = self
                    .last_press
                    .is_some_and(|(was, when)| was == row && event.time - when < DOUBLE);
                self.last_press = (!is_double).then_some((row, event.time));
                if is_double {
                    self.begin(row);
                }
                true
            }
            Phase::Up | Phase::Cancel => {
                if self.held.take().is_some() {
                    ctx.release();
                    return true;
                }
                let armed = self.armed.take();
                if pointer.phase == Phase::Up
                    && let Some(part) = armed
                    && self.part_at(at) == Some(part)
                {
                    self.press(part);
                    return true;
                }
                self.ask_field(ctx, event)
            }
            Phase::Down => false,
        }
    }

    fn most(&self, list: Rect) -> f32 {
        (self.shown.len() as f32 * self.row - list.height).max(0.0)
    }

    fn drag_thumb(&mut self, places: &Places, top: f32) {
        if let Some(thumb) = self.thumb(places.list) {
            let way = (places.list.height - thumb.height).max(1.0);
            self.scroll = ((top - places.list.y) / way).clamp(0.0, 1.0) * self.most(places.list);
        }
    }
}

/// Whether these keys are for a program and don't write anything: with Control or Alt, or a key such as F5.
fn is_a_shortcut(stroke: KeyStroke) -> bool {
    let name = stroke.key.name();
    let is_function = name.strip_prefix('F').is_some_and(|number| number.parse::<u8>().is_ok());
    stroke.control || stroke.alt || stroke.raw_control || is_function
}

/// Whether `written` are these keys, or two of which they are the first.
fn begins_with(written: &str, keys: KeyChord) -> bool {
    parse_chord(written).is_some_and(|on| on == keys || keys.second.is_none() && on.first == keys.first)
}

impl Widget for ShortcutsPage {
    fn theme_changed(&mut self, theme: &Theme) {
        self.row = theme.rows().list;
        self.field.theme_changed(theme);
    }

    fn measure(&self, _font: &Font, available: Vec2) -> Vec2 {
        available
    }

    fn paint(&self, ctx: &mut Paint<'_>) {
        self.draw(ctx);
    }

    fn event(&mut self, ctx: &mut EventCtx, event: &Event) {
        self.bounds = ctx.bounds;
        let before = self.events.len();
        let took_it = match &event.event {
            InputEvent::Pointer(pointer) => self.on_pointer(ctx, event, pointer),
            InputEvent::Scroll(scroll) => {
                let list = self.places(ctx.bounds).list;
                let most = self.most(list);
                if scroll.unit == ScrollUnit::Lines {
                    let moves = self.glide.wheel(self.scroll, -scroll.delta.y * 3.0 * self.row, most);
                    if moves {
                        ctx.request_smooth();
                    }
                    moves
                } else {
                    let was = self.scroll;
                    self.scroll = (was - scroll.pixels(list.size()).y).clamp(0.0, most);
                    self.scroll != was
                }
            }
            InputEvent::Key { key, down: true, .. } if ctx.focused => self.key(ctx, event, *key),
            InputEvent::Text(_) | InputEvent::Paste(_) | InputEvent::Composition { .. } if ctx.focused => {
                // The letter of the keys that a command gets is none to search for.
                self.taking.is_some() || self.ask_field(ctx, event)
            }
            InputEvent::Focus(false) => {
                self.stop_taking();
                self.ask_field(ctx, event)
            }
            _ => self.ask_field(ctx, event),
        };
        if took_it {
            ctx.consume();
            ctx.redraw();
        }
        if self.events.len() > before {
            ctx.emit(Action::Changed);
        }
    }

    fn tick(&mut self, ctx: &mut EventCtx, dt: f32) {
        self.bounds = ctx.bounds;
        let places = self.places(ctx.bounds);
        if !ctx.hovered {
            self.pointer = None;
        }
        ctx.forward_to(places.field, self.taking.is_none(), |child| self.field.tick(child, dt));
        let most = self.most(places.list);
        let was = self.scroll;
        self.scroll = was.clamp(0.0, most);
        if self.glide.step(&mut self.scroll, most, dt) {
            ctx.request_smooth();
        }
        if self.scroll != was {
            ctx.redraw();
        }
        if let Some((first, waited)) = self.first {
            let waited = waited + dt;
            if waited < CHORD_REST {
                self.first = Some((first, waited));
                ctx.redraw_after(CHORD_REST - waited);
            } else {
                self.give(KeyChord { first, second: None });
                ctx.emit(Action::Changed);
                ctx.redraw();
            }
        }
    }

    fn focusable(&self) -> bool {
        true
    }

    fn wants_tab(&self) -> bool {
        self.taking.is_some()
    }

    fn accepts_text(&self) -> bool {
        self.taking.is_none()
    }

    fn accepts_scroll(&self) -> bool {
        true
    }

    fn cursor(&self, bounds: Rect, point: Vec2) -> Option<Cursor> {
        let field = self.places(bounds).field;
        if field.contains(point) && self.pressed.is_none() {
            return self.field.cursor(field, point);
        }
        self.part_at(point).map(|_| Cursor::Pointer)
    }

    fn tooltip_at(&self, _bounds: Rect, point: Vec2) -> Option<String> {
        let says = match self.part_at(point)? {
            Part::Close => "Close (Esc)",
            Part::Changed => "Only those with keys of your own (@modified)",
            Part::Clashes => "Only those that share their keys with another command (@conflicts)",
            Part::Edit(_) => "Change the Keys (Enter)",
            Part::PutBackAll => "Every command gets the keys back that it came with",
            Part::Column(_) | Part::Plate(_) => return None,
        };
        Some(says.to_owned())
    }

    fn context_menu_at(&self, bounds: Rect, point: Vec2) -> Vec<ContextMenuEntry> {
        let Some(row) = self.row_at(&self.places(bounds), point) else {
            return Vec::new();
        };
        let row = &self.rows[self.shown[row]];
        if row.fixed.is_some() {
            return Vec::new();
        }
        let mut entries = vec![ContextMenuEntry::new("change", "Change the Keys").with_shortcut("Enter")];
        if let Some(keys) = row.keys.first() {
            entries.push(ContextMenuEntry::new("clear", "Take the Keys Away").with_shortcut("Delete"));
            if self.pressed.is_none() {
                let shown = draw::shown(keys);
                entries.push(ContextMenuEntry::new("same", format!("Show All With {shown}")));
            }
        }
        if row.from == KeysFrom::Own {
            entries.push(ContextMenuEntry::new("put_back", "Put Back the Default").with_shortcut("Backspace"));
        }
        entries
    }

    fn on_context_menu_action(&mut self, id: &str, ctx: &mut EventCtx) -> bool {
        match id {
            "change" => {
                if let Some(at) = self.chosen {
                    self.begin(at);
                }
            }
            "clear" => self.for_chosen(|id| ShortcutsEvent::Clear { id }),
            "put_back" => self.for_chosen(|id| ShortcutsEvent::PutBack { id }),
            "same" => {
                let keys = self.chosen().and_then(|row| parse_chord(row.keys.first()?));
                if let Some(keys) = keys {
                    self.field.set_text("");
                    self.look_for_keys(keys);
                }
            }
            _ => return false,
        }
        if !self.events.is_empty() {
            ctx.emit(Action::Changed);
        }
        ctx.redraw();
        true
    }
}
