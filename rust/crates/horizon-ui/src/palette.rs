//! One list for everything that can be done or found: a line to type in, and below it the rows that fit.
//!
//! [`CommandPalette::new`] looks through rows of its own. [`CommandPalette::of_a_host`] shows the rows that a program finds, in the
//! groups it wants, and the program hears of every letter. Both answer calculations by themselves ([`answer`]).
//!
//! | Action | What somebody did |
//! |---|---|
//! | [`Action::Submitted`] | took the row with this id, or gave this text ([`CommandPalette::that_takes_text`]) |
//! | [`Action::Changed`] | typed something else |
//! | [`Action::Selected`] | went to another row, for a program that shows what it would do |
//! | [`Action::Custom`]`("dismiss")` | pressed Escape or something else than the palette |
//! | [`Action::Custom`]`("step")` | went to another step of the [`PaletteSide`] |
//! | [`Action::Custom`] with the id of a button | pressed that button of the [`PaletteSide`] |
mod answer;
mod draw;
mod side;
#[cfg(test)]
mod tests;

use std::collections::HashSet;
use std::path::Path;

use glam::Vec2;
use horizon_core::Rect;
use horizon_graphics::Font;
use horizon_input::{Event, InputEvent, Key, MouseButton, Phase, Pointer, ScrollUnit};

pub use answer::{Answer, answer};
pub use side::{PaletteSecret, PaletteSide};
use side::Part;

use crate::accessibility::{AccessNode, Role};
use crate::commands::{Choice, RecentList, match_spans, rank_choices};
use crate::controls::TextBox;
use crate::lists::LineSign;
use crate::look::{Icon, Ink, Rows, files, space, text, width};
use crate::menus::ContextMenuEntry;
use crate::motion::Glide;
use crate::theme::{Elevation, Tone};
use crate::{Action, Appearance, Cursor, EventCtx, Paint, Theme, Widget};

/// How long it takes to come and to go, and how far it moves while it does.
const COMES: f32 = 0.16;
const GOES: f32 = 0.12;
const WAY: f32 = 6.0;
/// The longest line that can be typed.
const LONGEST: usize = 1024;
/// How many rows it is tall at most, unless somebody wants another number.
const MOST_ROWS: usize = 14;
/// How many rows are remembered as the last ones used.
const REMEMBERED: usize = 20;

/// A row of a [`CommandPalette`], or the head of a group of them.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct PaletteRow {
    /// What the program knows it by.
    pub id: String,
    pub sign: Option<LineSign>,
    pub name: String,
    /// The quiet words behind the name: what it belongs to, or why it can't be taken now.
    pub says: String,
    /// The keys that do the same, as they are shown.
    pub keys: String,
    /// How far it stands in from the others, for what lies in something.
    pub depth: usize,
    pub is_head: bool,
    /// It can't be taken now.
    pub is_off: bool,
    /// It is there for whoever goes to it. Enter takes it only if nothing else fits.
    pub is_spare: bool,
    /// A quiet word right behind the name, which belongs to it.
    pub note: String,
    /// A word in a frame behind the name, for the one among many that has something the others don't.
    pub tag: String,
    /// What it says stands at the end of the row, where a list of names that are alike is easier to read.
    pub says_at_end: bool,
    marks: Vec<(usize, usize)>,
    says_marks: Vec<(usize, usize)>,
}

impl PaletteRow {
    #[must_use]
    pub fn new(id: impl Into<String>, name: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            name: name.into(),
            ..Self::default()
        }
    }

    /// The head of the rows that follow.
    #[must_use]
    pub fn head(name: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            is_head: true,
            ..Self::default()
        }
    }

    #[must_use]
    pub fn with_icon(self, icon: Icon) -> Self {
        self.with_sign(LineSign::Icon(icon, Ink::Tone(Tone::Neutral)))
    }

    #[must_use]
    pub fn with_sign(mut self, sign: LineSign) -> Self {
        self.sign = Some(sign);
        self
    }

    #[must_use]
    pub fn saying(mut self, says: impl Into<String>) -> Self {
        self.says = says.into();
        self
    }

    /// The same, at the end of the row.
    #[must_use]
    pub fn saying_at_end(mut self, says: impl Into<String>) -> Self {
        self.says_at_end = true;
        self.saying(says)
    }

    #[must_use]
    pub fn with_note(mut self, note: impl Into<String>) -> Self {
        self.note = note.into();
        self
    }

    #[must_use]
    pub fn with_tag(mut self, tag: impl Into<String>) -> Self {
        self.tag = tag.into();
        self
    }

    #[must_use]
    pub fn with_keys(mut self, keys: &str) -> Self {
        self.keys = crate::display::shortcut_shown(keys, cfg!(target_os = "macos"));
        self
    }

    #[must_use]
    pub fn inset(mut self, depth: usize) -> Self {
        self.depth = depth;
        self
    }

    #[must_use]
    pub fn off(mut self, is_off: bool) -> Self {
        self.is_off = is_off;
        self
    }

    #[must_use]
    pub fn spare(mut self) -> Self {
        self.is_spare = true;
        self
    }

    /// The letters of `typed` get the color of what is chosen, in the name and, for a word that isn't in it, in what stands behind.
    #[must_use]
    pub fn marked(mut self, typed: &str) -> Self {
        let typed = typed.trim();
        self.marks = match_spans(&self.name, typed);
        self.says_marks.clear();
        let is_whole = !self.marks.is_empty() && !typed.contains(char::is_whitespace);
        if !is_whole {
            let missing = |word: &&str| match_spans(&self.name, word).is_empty();
            let behind = typed.split_whitespace().filter(missing).filter_map(|word| {
                let says = self.says.to_ascii_lowercase();
                let at = says.find(&word.to_ascii_lowercase())?;
                Some((at, word.len()))
            });
            self.says_marks = behind.collect();
            self.says_marks.sort_unstable();
        }
        self
    }

    /// Colors these letters of the name, each run with its beginning and its length in bytes, for a program that has looked for
    /// them by itself.
    #[must_use]
    pub fn with_marks(mut self, marks: Vec<(usize, usize)>) -> Self {
        self.marks = marks;
        self
    }

    #[must_use]
    pub fn can_be_taken(&self) -> bool {
        !self.is_head && !self.is_off
    }
}

impl From<&Choice> for PaletteRow {
    fn from(choice: &Choice) -> Self {
        if choice.header {
            return Self::head(&*choice.text);
        }
        let behind = [&choice.quiet, &choice.detail].map(String::as_str);
        let behind: Vec<_> = behind.into_iter().filter(|part| !part.is_empty()).collect();
        let row = Self::new(&*choice.id, &*choice.text)
            .saying(behind.join(", "))
            .with_keys(&choice.keys);
        if choice.icon == "file" {
            return row.with_sign(LineSign::File(files::kind_of(Path::new(choice.text.trim())).0));
        }
        match Icon::named(&choice.icon).filter(|_| !choice.icon.is_empty()) {
            Some(icon) => row.with_icon(icon),
            None => row,
        }
    }
}

/// The rows of a palette that looks through them itself.
#[derive(Clone, Debug)]
struct Own {
    items: Vec<Choice>,
    recent: RecentList,
    off: HashSet<String>,
}

impl Own {
    fn row(&self, choice: &Choice, typed: &str) -> PaletteRow {
        PaletteRow::from(choice)
            .off(self.off.contains(&choice.id))
            .marked(typed)
    }

    /// The rows that fit, with those used last on top while nothing is typed.
    fn rows(&self, typed: &str) -> Vec<PaletteRow> {
        let mut rows = Vec::new();
        let is_used = |choice: &Choice| typed.trim().is_empty() && self.recent.items().contains(&choice.id);
        let mut was_used = false;
        for at in rank_choices(&self.items, typed, self.recent.items()) {
            let choice = &self.items[at];
            let now = is_used(choice);
            if now && rows.is_empty() {
                rows.push(PaletteRow::head("Recently used"));
            } else if was_used && !now && !choice.header {
                rows.push(PaletteRow::head("Other"));
            }
            was_used = now;
            rows.push(self.row(choice, typed));
        }
        rows
    }
}

/// A line to type in with the rows below it that fit. What it says to the program stands at the top of this [module](self).
#[derive(Clone)]
pub struct CommandPalette {
    /// The answer to a calculation if there is one, then the rows of the program or its own.
    rows: Vec<PaletteRow>,
    /// Where each of them begins, and where the last one ends.
    tops: Vec<f32>,
    own: Option<Own>,
    answer: Option<Answer>,
    answers: bool,
    field: TextBox,
    found: Option<usize>,
    /// Keys and what they do, and the words at the other end of the last line.
    foot: (Vec<(String, String)>, String),
    empty: String,
    chosen: Option<usize>,
    /// Somebody went to the chosen row since the last letter, so it stays when other rows come.
    is_theirs: bool,
    takes_text: bool,
    keeps_height: bool,
    /// The head of a group stays in sight as long as its rows are.
    keeps_heads: bool,
    side: Option<PaletteSide>,
    /// The part of the side that Tab went to.
    at: Option<Part>,
    /// The line of the side for a secret, and the check below it.
    secret: TextBox,
    keeps: bool,
    wide: f32,
    most_rows: usize,
    is_open: bool,
    /// How long it has been there, and how long it has been going.
    age: f32,
    going: f32,
    scroll: f32,
    glide: Glide,
    held: Option<f32>,
    pointer: Option<Vec2>,
    goes_beside: bool,
    was_pressed: bool,
    /// Its size is another one than at the last look.
    is_other: bool,
    line: Rows,
    /// The height of the list, as of the last event or tick.
    room: f32,
}

impl CommandPalette {
    /// How far below the top edge of a window it stands well.
    pub const TOP: f32 = 96.0;
    /// The id of the row with the [`answer`].
    pub const ANSWER: &'static str = "palette.answer";
    /// What [`Action::Custom`] says after somebody went to another step of the side.
    pub const STEPPED: &'static str = "step";

    /// Looks through these rows by itself.
    #[must_use]
    pub fn new(items: Vec<Choice>) -> Self {
        let mut palette = Self::of_a_host("Type to search");
        palette.own = Some(Own {
            items,
            recent: RecentList::new(REMEMBERED),
            off: HashSet::new(),
        });
        palette.look();
        palette
    }

    /// Shows the rows that a program finds. After [`Action::Changed`] it gives them with [`set_rows`](Self::set_rows).
    #[must_use]
    pub fn of_a_host(hint: impl Into<String>) -> Self {
        let mut field = TextBox::new("").bare();
        field.set_max_length(LONGEST);
        field.set_text_scale(text::HEAD / text::NAME);
        field.set_placeholder(hint);
        let mut secret = TextBox::new("");
        secret.set_max_length(LONGEST);
        secret.set_secret(true);
        let keys = [("\u{2191}\u{2193}", "move"), ("Enter", "take")];
        Self {
            rows: Vec::new(),
            tops: vec![0.0],
            own: None,
            answer: None,
            answers: true,
            field,
            found: None,
            foot: (
                keys.map(|(keys, does)| (keys.to_owned(), does.to_owned())).to_vec(),
                String::new(),
            ),
            empty: "No matches".to_owned(),
            chosen: None,
            is_theirs: false,
            takes_text: false,
            keeps_height: false,
            keeps_heads: false,
            side: None,
            at: None,
            secret,
            keeps: false,
            wide: width::PALETTE,
            most_rows: MOST_ROWS,
            is_open: true,
            age: 0.0,
            going: 0.0,
            scroll: 0.0,
            glide: Glide::default(),
            held: None,
            pointer: None,
            goes_beside: false,
            was_pressed: false,
            is_other: true,
            line: Theme::default().rows(),
            room: 0.0,
        }
    }

    #[must_use]
    pub fn with_width(mut self, wide: f32) -> Self {
        self.wide = wide.max(width::SEARCH[0]);
        self
    }

    /// How many rows are in sight at most.
    #[must_use]
    pub fn with_most_rows(mut self, most: usize) -> Self {
        self.most_rows = most.max(1);
        self
    }

    /// As tall as it can be, however few rows fit. For a list of many kinds of things, which would jump with every letter.
    #[must_use]
    pub fn that_keeps_its_height(mut self) -> Self {
        self.keeps_height = true;
        self
    }

    /// The head of a group stays at the top while its rows pass below it.
    #[must_use]
    pub fn that_keeps_heads(mut self) -> Self {
        self.keeps_heads = true;
        self
    }

    /// Enter gives what was typed, not a row. The rows only say something about it.
    #[must_use]
    pub fn that_takes_text(mut self) -> Self {
        self.takes_text = true;
        self.answers = false;
        self
    }

    /// Whether it answers a calculation, which it does unless a program says otherwise.
    pub fn set_answers(&mut self, answers: bool) {
        self.answers = answers && !self.takes_text;
    }

    /// The words in the empty line.
    pub fn set_hint(&mut self, hint: impl Into<String>) {
        self.field.set_placeholder(hint);
    }

    #[must_use]
    pub fn hint(&self) -> &str {
        &self.field.placeholder
    }

    /// How many were found, at the end of the line. It is said only while something is typed.
    pub fn set_found(&mut self, found: Option<usize>) {
        self.found = found;
    }

    /// The last line: keys and what they do, and words at its other end.
    pub fn set_foot<'a>(&mut self, keys: impl IntoIterator<Item = (&'a str, &'a str)>, says: impl Into<String>) {
        let shown = |keys: &str| crate::display::shortcut_shown(keys, cfg!(target_os = "macos"));
        let keys = keys.into_iter().map(|(keys, does)| (shown(keys), does.to_owned()));
        self.foot = (keys.collect(), says.into());
    }

    #[must_use]
    pub fn foot_says(&self) -> &str {
        &self.foot.1
    }

    /// What it says when nothing fits.
    pub fn set_empty(&mut self, says: impl Into<String>) {
        self.empty = says.into();
    }

    /// The rows that fit to what is typed now. The row somebody went to stays the chosen one, else it is the first that can be taken.
    pub fn set_rows(&mut self, rows: Vec<PaletteRow>) {
        let theirs = self.chosen().filter(|_| self.is_theirs).map(|row| row.id.clone());
        let answer = self.answer.as_ref().map(|answer| {
            PaletteRow::new(Self::ANSWER, format!("= {}", answer.says))
                .saying(&*answer.also)
                .with_icon(answer.icon)
        });
        let rows: Vec<_> = answer.into_iter().chain(rows).collect();
        if rows != self.rows {
            self.rows = rows;
            self.place_rows();
        }
        let theirs = theirs.and_then(|id| self.rows.iter().position(|row| row.can_be_taken() && row.id == id));
        self.is_theirs = theirs.is_some();
        self.chosen = theirs.or_else(|| self.first());
        if !self.is_theirs {
            self.scroll = 0.0;
        }
    }

    /// The rows as they stand below each other, heads included.
    #[must_use]
    pub fn rows(&self) -> &[PaletteRow] {
        &self.rows
    }

    /// Other rows for a palette that looks through them itself.
    pub fn set_items(&mut self, items: Vec<Choice>) {
        if let Some(own) = &mut self.own {
            own.items = items;
            self.look();
        }
    }

    pub fn set_item_enabled(&mut self, id: &str, is_enabled: bool) {
        if let Some(own) = &mut self.own {
            if is_enabled {
                own.off.remove(id);
            } else {
                own.off.insert(id.to_owned());
            }
            self.look();
        }
    }

    /// Those that were used last, the newest first. They stand on top while nothing is typed.
    pub fn set_recent_items(&mut self, items: impl IntoIterator<Item = String>) {
        if let Some(own) = &mut self.own {
            own.recent.set_items(items);
            self.look();
        }
    }

    #[must_use]
    pub fn recent_items(&self) -> &[String] {
        self.own.as_ref().map_or(&[], |own| own.recent.items())
    }

    /// Types something else in the line. The caret stands behind it.
    pub fn set_query(&mut self, typed: impl Into<String>) {
        self.field.set_text(typed);
        self.field.move_end();
        self.look();
    }

    #[must_use]
    pub fn query(&self) -> &str {
        self.field.text()
    }

    #[must_use]
    pub fn chosen(&self) -> Option<&PaletteRow> {
        self.rows.get(self.chosen?).filter(|_| self.is_open)
    }

    /// Which of the [`rows`](Self::rows) is chosen.
    #[must_use]
    pub fn chosen_at(&self) -> Option<usize> {
        self.chosen
    }

    /// Goes to a row, if it can be taken.
    pub fn choose(&mut self, at: usize) {
        if self.rows.get(at).is_some_and(PaletteRow::can_be_taken) {
            self.chosen = Some(at);
            self.is_theirs = true;
            self.at = None;
            self.bring_into_sight(at);
        }
    }

    /// Goes so many rows on or back. Beyond an end one step comes to the other end, a longer way stops there.
    pub fn step(&mut self, by: isize) {
        let rows: Vec<_> = (0..self.rows.len()).filter(|&at| self.rows[at].can_be_taken()).collect();
        let now = self.chosen.and_then(|at| rows.iter().position(|&row| row == at));
        let next = match now {
            _ if rows.is_empty() => return,
            None => 0,
            Some(now) if by.abs() == 1 => (now as isize + by).rem_euclid(rows.len() as isize) as usize,
            Some(now) => now.saturating_add_signed(by).min(rows.len() - 1),
        };
        self.choose(rows[next]);
    }

    /// Goes to the first row or to the last one.
    pub fn to_end(&mut self, is_last: bool) {
        let mut rows = self.rows.iter();
        let at = if is_last {
            rows.rposition(PaletteRow::can_be_taken)
        } else {
            rows.position(PaletteRow::can_be_taken)
        };
        if let Some(at) = at {
            self.choose(at);
        }
        if !is_last {
            self.scroll = 0.0;
        }
    }

    /// Goes to the first row of the next group, or of the group before.
    fn step_group(&mut self, is_next: bool) {
        let now = self.chosen.unwrap_or_default();
        let begins = |&at: &usize| self.rows[at].can_be_taken() && (at == 0 || self.rows[at - 1].is_head);
        let at = if is_next {
            (now + 1..self.rows.len()).find(begins)
        } else {
            (0..now).rev().find(begins)
        };
        match at {
            Some(at) => self.choose(at),
            None => self.to_end(is_next),
        }
    }

    /// The answer to a calculation that is typed.
    #[must_use]
    pub fn answer(&self) -> Option<&Answer> {
        self.answer.as_ref()
    }

    /// Whether the row was taken with Ctrl, for something that opens beside what is there.
    #[must_use]
    pub fn goes_beside(&self) -> bool {
        self.goes_beside
    }

    /// Whether the row was taken with the pointer, by somebody who may not know its keys.
    #[must_use]
    pub fn was_pressed(&self) -> bool {
        self.was_pressed
    }

    #[must_use]
    pub fn is_open(&self) -> bool {
        self.is_open
    }

    /// It takes nothing more and fades. [`Ui::dismiss`](crate::Ui::dismiss) does that and takes it out of the window afterwards.
    pub fn close(&mut self) {
        self.is_open = false;
        self.wipe_secret();
    }

    /// Looks again at what is typed.
    fn look(&mut self) {
        let typed = self.field.text();
        let answer = if self.answers { answer::answer(typed) } else { None };
        let rows = match &self.own {
            Some(own) => own.rows(typed),
            // The rows of before stay until the program has others, so that nothing flickers.
            None => self.rows.iter().filter(|row| row.id != Self::ANSWER).cloned().collect(),
        };
        self.answer = answer;
        self.is_theirs = false;
        self.set_rows(rows);
    }

    /// The row that Enter takes when nobody went to another.
    fn first(&self) -> Option<usize> {
        let is_calculation = self.field.text().trim_start().starts_with('=');
        let is_wanted = |row: &PaletteRow| row.can_be_taken() && !row.is_spare && (is_calculation || row.id != Self::ANSWER);
        let first = self.rows.iter().position(is_wanted);
        first.or_else(|| self.rows.iter().position(PaletteRow::can_be_taken))
    }

    // ----- where everything is -----------------------------------------------------------------

    fn place_rows(&mut self) {
        let mut y = 0.0;
        self.tops.clear();
        for row in &self.rows {
            self.tops.push(y);
            y += if row.is_head { self.line.line } else { self.line.part };
        }
        self.tops.push(y);
        self.is_other = true;
    }

    /// The height of all rows.
    fn whole(&self) -> f32 {
        self.tops.last().copied().unwrap_or_default()
    }

    /// How tall it is without its rows, and with those that may be in sight.
    fn height(&self) -> f32 {
        let most = self.most_rows as f32 * self.line.part;
        let rows = if self.keeps_height {
            most
        } else {
            self.whole().max(self.line.part).min(most)
        };
        draw::FIELD + space::NEAR * 2.0 + rows + draw::FOOT
    }

    fn most(&self) -> f32 {
        (self.whole() - self.room).max(0.0)
    }

    /// The head that stays at the top, how far it stands above the list as the next one pushes it out, and how much of it is seen.
    fn kept_head(&self) -> Option<(usize, f32, f32)> {
        if !self.keeps_heads || self.scroll <= 0.0 {
            return None;
        }
        let first = self.tops.partition_point(|&top| top <= self.scroll).checked_sub(1)?;
        let at = self.rows.iter().take(first + 1).rposition(|row| row.is_head)?;
        let next = self.rows.iter().skip(at + 1).position(|row| row.is_head);
        let end = next.map_or(f32::INFINITY, |next| self.tops[at + 1 + next] - self.scroll);
        let seen = end.min(self.line.line);
        Some((at, self.line.line - seen, seen))
    }

    fn bring_into_sight(&mut self, at: usize) {
        // The head of a group comes into sight with its first row, or with each of them if it stays.
        let has_head = if self.keeps_heads {
            self.rows[..at].iter().any(|row| row.is_head)
        } else {
            at > 0 && self.rows[at - 1].is_head
        };
        let top = self.tops[at] - if has_head { self.line.line } else { 0.0 };
        let bottom = self.tops[at + 1];
        if self.room > 0.0 {
            self.scroll = self.scroll.max(bottom - self.room).min(top).clamp(0.0, self.most());
        }
    }

    // ----- what somebody does ------------------------------------------------------------------

    fn take(&mut self, ctx: &mut EventCtx, was_pressed: bool, goes_beside: bool) {
        (self.was_pressed, self.goes_beside) = (was_pressed, goes_beside);
        if self.takes_text {
            ctx.emit(Action::Submitted(self.field.text().to_owned()));
            return;
        }
        let Some(row) = self.chosen().filter(|row| row.can_be_taken()) else {
            return;
        };
        let id = row.id.clone();
        if id == Self::ANSWER
            && let Some(answer) = &self.answer
        {
            ctx.copy_text(answer.copied.clone());
        } else if let Some(own) = &mut self.own {
            own.recent.remember(&id);
        }
        ctx.emit(Action::Submitted(id));
        if self.own.is_some() {
            self.close();
        }
    }

    fn dismiss(&mut self, ctx: &mut EventCtx) {
        self.close();
        ctx.emit(Action::Custom("dismiss".to_owned()));
    }

    /// Whether it took the key. What it doesn't know belongs to the line that is typed in.
    fn on_key(&mut self, ctx: &mut EventCtx, event: &Event, key: Key) -> bool {
        let is_primary = event.modifiers.primary();
        let page = (self.room / self.line.part).floor().max(2.0) as isize - 1;
        let is_empty = self.field.text().is_empty();
        let was = self.chosen;
        match key {
            Key::Tab => self.step_part(event.modifiers.shift),
            Key::Enter | Key::KeypadEnter if self.press_button(ctx) => {}
            Key::Space if self.at == Some(Part::Keeps) => self.keeps = !self.keeps,
            // The rows stay where they are while a secret is typed.
            Key::Up | Key::Down | Key::PageUp | Key::PageDown if self.at == Some(Part::Secret) => {}
            _ if self.at == Some(Part::Secret) && key != Key::Escape => return self.ask_secret(ctx, event),
            Key::Left | Key::Right
                if !is_primary && !event.modifiers.shift && self.step_side(ctx, if key == Key::Left { -1 } else { 1 }) => {}
            Key::Up | Key::Down if is_primary => self.step_group(key == Key::Down),
            Key::Up => self.step(-1),
            Key::Down => self.step(1),
            Key::PageUp => self.step(-page),
            Key::PageDown => self.step(page),
            Key::Home if is_primary || is_empty => self.to_end(false),
            Key::End if is_primary || is_empty => self.to_end(true),
            Key::Enter | Key::KeypadEnter => self.take(ctx, false, is_primary),
            Key::Escape => self.dismiss(ctx),
            _ => return self.ask_field(ctx, event),
        }
        self.say_chosen(ctx, was);
        true
    }

    fn say_chosen(&self, ctx: &mut EventCtx, was: Option<usize>) {
        if let Some(at) = self.chosen.filter(|_| self.chosen != was) {
            ctx.emit(Action::Selected(at));
        }
    }

    /// Hands an event to the line that has the keyboard. Whether it took it.
    fn ask_line(&mut self, ctx: &mut EventCtx, event: &Event) -> bool {
        match &event.event {
            InputEvent::Modifiers(_) | InputEvent::Focus(_) => {
                let took_it = self.ask_secret(ctx, event);
                self.ask_field(ctx, event) || took_it
            }
            // The key has checked or unchecked it already.
            InputEvent::Text(typed) if typed == " " && self.at == Some(Part::Keeps) => true,
            _ if self.at == Some(Part::Secret) => self.ask_secret(ctx, event),
            _ => self.ask_field(ctx, event),
        }
    }

    /// Hands an event to the line above the rows. Whether it took it.
    fn ask_field(&mut self, ctx: &mut EventCtx, event: &Event) -> bool {
        let area = self.places(ctx.bounds).field;
        let mut child = ctx.nested(area);
        self.field.event(&mut child, event);
        let is_other = child.take_actions().contains(&Action::Changed);
        let took_it = child.consumed();
        ctx.absorb(child);
        if is_other {
            self.at = None;
            self.look();
            ctx.emit(Action::Changed);
        }
        took_it
    }

    /// The row there, whether it can be taken or not.
    fn row_at(&self, list: Rect, at: Vec2) -> Option<usize> {
        let below = self.kept_head().map_or(list.y, |(_, _, seen)| list.y + seen);
        if !list.contains(at) || at.y < below {
            return None;
        }
        let y = at.y - list.y + self.scroll;
        let row = self.tops.partition_point(|&top| top <= y).checked_sub(1)?;
        (row < self.rows.len()).then_some(row)
    }

    fn on_pointer(&mut self, ctx: &mut EventCtx, event: &Event, pointer: &Pointer) -> bool {
        let at = pointer.position;
        let places = self.places(ctx.bounds);
        self.pointer = Some(at);
        match pointer.phase {
            Phase::Down if !places.card.contains(at) => self.dismiss(ctx),
            Phase::Down if places.head.contains(at) => {
                ctx.focus();
                self.at = None;
                self.ask_field(ctx, event);
            }
            Phase::Down if self.secret_place(places.side).contains(at) => {
                ctx.focus();
                self.at = Some(Part::Secret);
                self.ask_secret(ctx, event);
            }
            Phase::Down if places.side.contains(at) => {
                if pointer.button == MouseButton::Left {
                    self.press_side(ctx, places.side, at);
                }
            }
            Phase::Down if pointer.button == MouseButton::Left => {
                if let Some(thumb) = self
                    .thumb(places.list)
                    .filter(|thumb| thumb.expand(space::TIGHT).contains(at))
                {
                    self.held = Some(at.y - thumb.y);
                    ctx.capture();
                } else if let Some(row) = self.row_at(places.list, at).filter(|_| !self.takes_text)
                    && self.rows[row].can_be_taken()
                {
                    self.choose(row);
                    self.take(ctx, true, event.modifiers.primary());
                }
            }
            Phase::Move => {
                if let Some((held, thumb)) = self.held.zip(self.thumb(places.list)) {
                    let way = (places.list.height - thumb.height).max(1.0);
                    self.scroll = ((at.y - held - places.list.y) / way).clamp(0.0, 1.0) * self.most();
                } else {
                    self.ask_line(ctx, event);
                }
                ctx.redraw();
                return false;
            }
            Phase::Up | Phase::Cancel => {
                if self.held.take().is_some() {
                    ctx.release();
                } else {
                    return self.ask_line(ctx, event);
                }
            }
            Phase::Down => {}
        }
        true
    }

    /// How much of it is there, and how far it is from its place, while it comes and goes.
    fn motion(&self) -> (f32, f32) {
        let ease = |age: f32, of: f32| 1.0 - (1.0 - (age / of).clamp(0.0, 1.0)).powi(3);
        if !self.is_open {
            let gone = ease(self.going, GOES);
            return (1.0 - gone, -WAY * gone);
        }
        let come = ease(self.age, COMES);
        (come, -WAY * (1.0 - come))
    }
}

impl Widget for CommandPalette {
    fn access_node(&self, bounds: Rect) -> Option<AccessNode> {
        let places = self.places(bounds);
        let field = AccessNode::new(Role::SearchInput, self.hint(), places.field).with_value(self.query());
        let taken = self.rows.iter().filter(|row| !row.is_head).count();
        let mut at = 0;
        let rows = self.rows.iter().enumerate().filter_map(|(row, shown)| {
            let place = at;
            at += usize::from(!shown.is_head);
            let area = Rect::new(places.list.x, places.list.y + self.tops[row] - self.scroll, places.list.width, self.tops[row + 1] - self.tops[row]);
            let is_in_sight = area.bottom() > places.list.y && area.y < places.list.bottom();
            is_in_sight.then(|| {
                if shown.is_head {
                    return AccessNode::new(Role::Heading, &*shown.name, area);
                }
                let behind = [&*shown.note, &*shown.tag, &*shown.says].into_iter().filter(|said| !said.is_empty());
                AccessNode::new(Role::ListBoxOption, &*shown.name, area)
                    .describing(behind.collect::<Vec<_>>().join(", "))
                    .with_keys(&*shown.keys)
                    .selected(self.chosen == Some(row))
                    .disabled(shown.is_off)
                    .at_level(shown.depth)
                    .placed(place, taken)
            })
        });
        let name = if self.rows.is_empty() { &*self.empty } else { "Results" };
        let rows = AccessNode::new(Role::ListBox, name, places.list).with_children(rows);
        let foot = AccessNode::new(Role::Status, self.foot_says(), places.foot);
        let side = self.side_node(places.side);
        Some(AccessNode::new(Role::Dialog, self.hint(), places.card).with_children([field, rows].into_iter().chain(side).chain([foot])))
    }

    fn visual_outset(&self) -> f32 {
        Elevation::E3.outset()
    }

    fn theme_changed(&mut self, theme: &Theme) {
        self.field.theme_changed(theme);
        self.secret.theme_changed(theme);
        if self.line != theme.rows() {
            self.line = theme.rows();
            self.place_rows();
        }
    }

    fn prepare_measure(&mut self, _font: &Font) -> bool {
        std::mem::take(&mut self.is_other)
    }

    fn measure(&self, _font: &Font, available: Vec2) -> Vec2 {
        Vec2::new(self.wide.min(available.x), self.height().min(available.y))
    }

    fn paint(&self, ctx: &mut Paint<'_>) {
        let (there, away) = self.motion();
        if there <= 0.0 {
            return;
        }
        let moved = glam::Affine2::from_translation(Vec2::new(0.0, away));
        ctx.canvas.transformed(moved, |canvas| {
            canvas.with_opacity(there, |canvas| self.draw(&mut Paint { canvas, ..*ctx }));
        });
    }

    fn event(&mut self, ctx: &mut EventCtx, event: &Event) {
        if !self.is_open {
            return;
        }
        let places = self.places(ctx.bounds);
        self.room = places.list.height;
        let took_it = match &event.event {
            InputEvent::Pointer(pointer) => self.on_pointer(ctx, event, pointer),
            InputEvent::Scroll(scroll) => {
                let most = self.most();
                if scroll.unit == ScrollUnit::Lines {
                    if self.glide.wheel(self.scroll, -scroll.delta.y * 3.0 * self.line.part, most) {
                        ctx.request_smooth();
                    }
                } else {
                    self.scroll = (self.scroll - scroll.pixels(places.list.size()).y).clamp(0.0, most);
                }
                true
            }
            InputEvent::Key { key, down: true, .. } => self.on_key(ctx, event, *key),
            _ => self.ask_line(ctx, event),
        };
        if took_it {
            ctx.consume();
            ctx.redraw();
        }
    }

    fn tick(&mut self, ctx: &mut EventCtx, dt: f32) {
        let places = self.places(ctx.bounds);
        self.room = places.list.height;
        if !ctx.hovered {
            self.pointer = None;
        }
        if self.is_open {
            let is_secret = self.at == Some(Part::Secret);
            ctx.forward_to(places.field, !is_secret, |child| self.field.tick(child, dt));
            if self.secret().is_some() {
                let area = self.secret_place(places.side);
                ctx.forward_to(area, is_secret, |child| self.secret.tick(child, dt));
            }
        }
        let (age, of) = if self.is_open {
            (&mut self.age, COMES)
        } else {
            (&mut self.going, GOES)
        };
        if *age < of {
            let has_motion = Appearance::motion_speed() > 0.0;
            *age = if has_motion { (*age + dt.max(0.0)).min(of) } else { of };
            ctx.redraw();
        }
        let (was, most) = (self.scroll, self.most());
        self.scroll = was.clamp(0.0, most);
        if self.glide.step(&mut self.scroll, most, dt) {
            ctx.request_smooth();
        }
        if self.scroll != was {
            ctx.redraw();
        }
    }

    fn subtree_interactive(&self) -> bool {
        self.is_open
    }

    fn focusable(&self) -> bool {
        self.is_open
    }

    fn accepts_text(&self) -> bool {
        self.is_open
    }

    /// Only where Tab has somewhere to go.
    fn wants_tab(&self) -> bool {
        self.is_open && self.has_stops()
    }

    fn accepts_scroll(&self) -> bool {
        true
    }

    fn cursor(&self, bounds: Rect, point: Vec2) -> Option<Cursor> {
        let places = self.places(bounds);
        if places.field.contains(point) {
            return self.field.cursor(places.field, point);
        }
        if places.side.contains(point) {
            if self.side_part_at(places.side, point) == Some(Part::Secret) {
                return self.secret.cursor(self.secret_place(places.side), point);
            }
            return self.side_is_pressable(places.side, point).then_some(Cursor::Pointer);
        }
        let row = self.row_at(places.list, point).filter(|_| !self.takes_text)?;
        self.rows[row].can_be_taken().then_some(Cursor::Pointer)
    }

    fn context_menu_at(&self, bounds: Rect, point: Vec2) -> Vec<ContextMenuEntry> {
        let places = self.places(bounds);
        let secret = self.secret_place(places.side);
        if places.field.contains(point) {
            self.field.context_menu_at(places.field, point)
        } else if secret.contains(point) {
            self.secret.context_menu_at(secret, point)
        } else {
            Vec::new()
        }
    }

    fn on_context_menu_action(&mut self, id: &str, ctx: &mut EventCtx) -> bool {
        if self.at == Some(Part::Secret) {
            let secret = self.secret_place(self.places(ctx.bounds).side);
            let mut child = ctx.nested(secret);
            let did_it = self.secret.on_context_menu_action(id, &mut child);
            let _ = child.take_actions();
            ctx.absorb(child);
            return did_it;
        }
        let was = self.field.text().to_owned();
        let field = self.places(ctx.bounds).field;
        let mut child = ctx.nested(field);
        let did_it = self.field.on_context_menu_action(id, &mut child);
        let _ = child.take_actions();
        ctx.absorb(child);
        if self.field.text() != was {
            self.look();
            ctx.emit(Action::Changed);
        }
        did_it
    }

    /// The whole words of a row that is too long for its place.
    fn tooltip_at(&self, bounds: Rect, point: Vec2) -> Option<String> {
        let list = self.places(bounds).list;
        let row = &self.rows[self.row_at(list, point)?];
        self.is_cut(row, list.width).then(|| match row.says.is_empty() {
            true => row.name.clone(),
            false => format!("{}\n{}", row.name, row.says),
        })
    }
}
