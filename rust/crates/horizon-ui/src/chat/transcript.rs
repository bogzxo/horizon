//! What was said and done in a chat, from its beginning to the question or the points at its end.
//!
//! An entry is broken into lines once it comes in sight, and again only when it, the width or a font has changed. Of an answer that
//! grows only the end is read again. So a long chat costs as much as the part of it that is in sight.

mod blocks;
mod laid;
mod question;

use std::cell::{Ref, RefCell};
use std::collections::HashSet;

use glam::Vec2;
use horizon_core::Rect;
use horizon_graphics::{Canvas, Font};
use horizon_input::{Event, InputEvent, Key, MouseButton, Phase, ScrollUnit};

use super::step::{ChatStep, Shots, StepPaint, StepRow};
use super::{COLUMN, Glow, LINE};
use crate::accessibility::{AccessNode, Role};
use crate::look::{State, control, corner, files, height, icon, parts, space, text};
use crate::motion::ScrollEase;
use crate::theme::Elevation;
use crate::{Action, Cursor, EventCtx, Paint, Theme, Widget};
use blocks::{Block, Fonts, Rows, Said};
use laid::{Laid, Place};
pub use question::ChatQuestion;
use question::Laid as LaidQuestion;

/// How much of the column a message of the person takes at most.
const OWN_SHARE: f32 = 0.78;

/// What stands before a name.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ChatSign {
    /// The icon of a file, which comes from its name.
    #[default]
    File,
    Icon(&'static str),
}

/// Something that a message names.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ChatNamed {
    pub name: String,
    pub sign: ChatSign,
    /// While the pointer rests on it, such as with its whole path.
    pub tip: String,
}

/// Something in a chat.
#[derive(Clone, Debug, PartialEq)]
pub enum ChatEntry {
    /// What the person said, on a plate at the right. `above` says who it was, if that isn't clear, and what the message names
    /// stands over it. The text is shown as it was typed, but for code between two `.
    Own {
        says: String,
        above: String,
        named: Vec<ChatNamed>,
    },
    /// An answer, in Markdown.
    Answer(String),
    /// Something quiet in between.
    Notice(String),
    /// What went wrong, and a button for what can be done about it.
    Trouble { says: String, button: String },
    Step(ChatStep),
}

impl ChatEntry {
    /// How long it is, for one that is still being said.
    const fn length(&self) -> usize {
        match self {
            Self::Own { says, .. } | Self::Answer(says) | Self::Notice(says) | Self::Trouble { says, .. } => says.len(),
            Self::Step(step) => step.answer.len(),
        }
    }
}

/// What the person wants. The numbers are places in the entries.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ChatTranscriptEvent {
    /// The chat that a row leads to.
    Open(u64),
    /// The button of an entry was pressed.
    Button(usize),
    /// Something that a message names, by the place of both.
    Named(usize, usize),
    /// What a link in an answer leads to.
    Link(String),
    /// An answer to a question, by the question's own number and the place of the answer.
    Answer { question: u64, answer: usize },
}

/// What is at a place, for a menu.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ChatPart {
    Entry(usize),
    /// The code in a block of an answer.
    Code { entry: usize, block: usize },
}

/// Something that can be pressed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Spot {
    /// The row of a step.
    Row(usize),
    Button(usize),
    Named(usize, usize),
    Copy(usize, usize),
    /// A link, by its entry and which one it is there.
    Link(usize, usize),
    Answer(usize, usize),
}

/// An entry in lines.
enum Lines {
    Own {
        rows: Rows,
        wide: f32,
        named: Vec<Rect>,
    },
    Answer(Said),
    /// What went wrong, or a notice.
    Plain(Vec<String>),
    Step(StepRow),
}

impl Lines {
    fn high(&self, entry: &ChatEntry) -> f32 {
        match (self, entry) {
            (Self::Own { rows, named, .. }, ChatEntry::Own { above, .. }) => {
                above_high(above) + named_high(named) + rows.len() as f32 * LINE + space::GAP * 2.0
            }
            (Self::Plain(lines), ChatEntry::Trouble { button, .. }) => {
                let button = if button.is_empty() { 0.0 } else { space::GAP + height::BUTTON };
                lines.len() as f32 * LINE + space::GAP * 2.0 + button
            }
            (Self::Plain(lines), _) => lines.len() as f32 * LINE,
            (Self::Step(row), _) => row.high,
            (Self::Answer(said), _) => said.high(),
            (Self::Own { .. }, _) => 0.0,
        }
    }
}

/// How high the line above a message is.
const fn above_high(above: &str) -> f32 {
    if above.is_empty() { 0.0 } else { LINE }
}

/// How high the rows with what a message names are, with the room below them.
fn named_high(named: &[Rect]) -> f32 {
    named.last().map_or(0.0, |place| place.bottom() + space::NEAR)
}

/// Gives each name its place in rows that end at the right, as the message below them does.
fn places_of(font: &Font, named: &[ChatNamed], wide: f32) -> Vec<Rect> {
    let mut placed: Vec<Rect> = Vec::new();
    let (mut x, mut row, mut begins) = (0.0, 0, 0);
    let to_the_right = |row: &mut [Rect]| {
        let free = wide - row.last().map_or(wide, |place| place.right());
        row.iter_mut().for_each(|place| place.x += free);
    };
    for one in named {
        let said = font.measure(&one.name, text::SIDE).x;
        let own = (space::INNER * 2.0 + icon::USUAL + space::TIGHT + said).ceil().min(wide * 0.5);
        if x > 0.0 && x + own > wide {
            to_the_right(&mut placed[begins..]);
            (x, row, begins) = (0.0, row + 1, placed.len());
        }
        let y = row as f32 * (height::STATUS + space::NEAR);
        placed.push(Rect::new(x, y, own, height::STATUS));
        x += own + space::NEAR;
    }
    to_the_right(&mut placed[begins..]);
    placed
}

fn lay_out(fonts: &Fonts, entry: &ChatEntry, is_turned: bool, wide: f32) -> Lines {
    let lines = |said: &str, px: f32, wide: f32| said.split('\n').flat_map(|line| parts::wrap(&fonts.ui, line, px, wide)).collect();
    match entry {
        ChatEntry::Own { says, named, .. } => {
            let most = wide * OWN_SHARE - space::EDGE * 2.0;
            let rows = blocks::typed_rows(fonts, says, most);
            let longest = blocks::width(fonts, &rows);
            Lines::Own {
                wide: (longest + space::EDGE * 2.0).ceil(),
                named: places_of(&fonts.ui, named, wide),
                rows,
            }
        }
        ChatEntry::Answer(says) => Lines::Answer(Said::new(fonts, says, wide)),
        ChatEntry::Notice(says) => Lines::Plain(lines(says, text::SIDE, wide)),
        ChatEntry::Trouble { says, .. } => Lines::Plain(lines(says, text::NAME, wide - space::EDGE * 2.0)),
        ChatEntry::Step(step) => Lines::Step(StepRow::new(step, is_turned, wide)),
    }
}

/// What is in sight, and where it is. It holds until something of `of` is another one.
#[derive(Default)]
struct Sight {
    of: Option<(Rect, usize, Place, bool, usize)>,
    /// The first entry in sight and where each of them is from there on.
    first: usize,
    entries: Vec<Rect>,
    /// Where the points are that beat while something goes on.
    points: Option<Vec2>,
    /// All of them, if the end is in sight.
    questions: Vec<Rect>,
    /// Everything that can be pressed, from the top down.
    spots: Vec<(Rect, Spot)>,
    /// How far it is scrolled and how far it can be.
    scroll: f32,
    most: f32,
}

impl Sight {
    /// The entries with where they are.
    fn entries(&self) -> impl Iterator<Item = (usize, Rect)> {
        (self.first..).zip(self.entries.iter().copied())
    }

    fn entry_at(&self, point: Vec2) -> Option<(usize, Rect)> {
        self.entries().find(|(_, place)| place.contains(point))
    }
}

/// What was said and done in a chat. It is filled with [`Self::set`], or with [`Self::open`], [`Self::put`] and [`Self::cut`] where
/// its owner knows what has changed. [`Self::take_events`] says what the person wants, and [`Action::Changed`] tells that there is
/// something to take.
///
/// It stays at its end while more is said, until the person scrolls away from there. With the keyboard the arrow keys go over
/// everything that can be pressed, and the page keys scroll.
pub struct ChatTranscript {
    chat: Option<u64>,
    entries: Vec<ChatEntry>,
    questions: Vec<ChatQuestion>,
    is_busy: bool,
    /// The rows that the person has opened, or closed where they begin open.
    turned: HashSet<usize>,
    laid: RefCell<Option<Laid>>,
    sight: RefCell<Sight>,
    /// Counts what makes the last sight of it an old one.
    changes: usize,
    /// It has to be painted again.
    is_new: bool,
    shots: Shots,
    glow: Glow<Spot>,
    under: Option<Spot>,
    pressed: Option<Spot>,
    /// Where the keyboard is.
    at: Option<Spot>,
    /// The answer that Enter gives, by the number of its question.
    answer: Option<(u64, usize)>,
    /// Whether Enter gives it now, because the keyboard is with somebody who passes it on.
    is_answered: bool,
    pointer: Option<Vec2>,
    /// What is at the upper edge, unless it sticks to its end.
    from: Place,
    ease: ScrollEase,
    sticks: bool,
    /// Seconds, for what beats.
    time: f32,
    events: Vec<ChatTranscriptEvent>,
}

impl Default for ChatTranscript {
    fn default() -> Self {
        Self::new()
    }
}

impl ChatTranscript {
    #[must_use]
    pub fn new() -> Self {
        Self {
            chat: None,
            entries: Vec::new(),
            questions: Vec::new(),
            is_busy: false,
            turned: HashSet::new(),
            laid: RefCell::new(None),
            sight: RefCell::default(),
            changes: 0,
            is_new: true,
            shots: Shots::default(),
            glow: Glow::default(),
            under: None,
            pressed: None,
            at: None,
            answer: None,
            is_answered: false,
            pointer: None,
            from: Place::TOP,
            ease: ScrollEase::new(),
            sticks: true,
            time: 0.0,
            events: Vec::new(),
        }
    }

    /// What is in the chat, the questions at its end, and whether something goes on, which is shown as three points where no
    /// question waits.
    pub fn set(&mut self, chat: Option<u64>, entries: Vec<ChatEntry>, questions: Vec<ChatQuestion>, is_busy: bool) {
        self.open(chat);
        self.cut(entries.len());
        entries.into_iter().enumerate().for_each(|(at, entry)| self.put(at, entry));
        self.ask(questions, is_busy);
    }

    /// Begins with another chat, which has no entries yet. It is seen from its end, with everything folded as it was. Nothing
    /// happens with the one that is there.
    pub fn open(&mut self, chat: Option<u64>) {
        if chat == self.chat {
            return;
        }
        (self.chat, self.at, self.under, self.pressed) = (chat, None, None, None);
        self.entries.clear();
        self.questions.clear();
        self.turned.clear();
        self.go_to_end();
        self.laid.take();
        self.change();
    }

    /// Puts an entry in a place, or behind the others. One that is the same costs nothing, and of an answer that has only grown the
    /// beginning stays as it was laid out.
    pub fn put(&mut self, at: usize, entry: ChatEntry) {
        let has_grown = match (self.entries.get(at), &entry) {
            (Some(before), entry) if before == entry => return,
            (Some(ChatEntry::Answer(before)), ChatEntry::Answer(now)) => now.starts_with(before.as_str()),
            _ => false,
        };
        if let Some(laid) = self.laid.get_mut() {
            laid.changed(at, has_grown);
        }
        let is_longer = at + 1 >= self.entries.len() && self.entries.get(at).is_none_or(|before| entry.length() > before.length());
        if is_longer && self.sticks {
            self.ease.stop();
        }
        match self.entries.get_mut(at) {
            Some(before) => *before = entry,
            None => self.entries.push(entry),
        }
        self.change();
    }

    /// Takes away what is behind so many entries.
    pub fn cut(&mut self, many: usize) {
        if many >= self.entries.len() {
            return;
        }
        self.entries.truncate(many);
        self.turned.retain(|at| *at < many);
        for spot in [&mut self.at, &mut self.under, &mut self.pressed] {
            *spot = spot.filter(|spot| spot_entry(*spot).is_none_or(|at| at < many));
        }
        if self.from.entry >= many {
            self.go_to_end();
        }
        self.change();
    }

    /// The questions at the end, and whether something goes on, which is shown as three points where no question waits.
    pub fn ask(&mut self, questions: Vec<ChatQuestion>, is_busy: bool) {
        if questions != self.questions {
            if questions.len() > self.questions.len() && self.sticks {
                self.ease.stop();
            }
            if let Some(laid) = self.laid.get_mut() {
                laid.questions.clear();
            }
            self.questions = questions;
            self.change();
        }
        if is_busy != self.is_busy {
            self.is_busy = is_busy;
            self.change();
        }
    }

    /// What was seen before is old.
    const fn change(&mut self) {
        self.changes += 1;
        self.is_new = true;
    }

    /// How often an entry was broken into lines, for a test that counts it.
    #[must_use]
    pub fn laid_out(&self) -> usize {
        self.laid.borrow().as_ref().map_or(0, |laid| laid.laid_out)
    }

    #[must_use]
    pub fn entries(&self) -> &[ChatEntry] {
        &self.entries
    }

    #[must_use]
    pub fn questions(&self) -> &[ChatQuestion] {
        &self.questions
    }

    /// What the person wanted since this was asked last.
    pub fn take_events(&mut self) -> Vec<ChatTranscriptEvent> {
        std::mem::take(&mut self.events)
    }

    /// Goes to the end and stays there, as after a message was sent.
    pub fn go_to_end(&mut self) {
        self.sticks = true;
        self.is_new = true;
        self.ease.stop();
    }

    /// The code in a block of an answer.
    #[must_use]
    pub fn code(&self, entry: usize, block: usize) -> Option<String> {
        match self.entries.get(entry)? {
            ChatEntry::Answer(says) => blocks::code(says, block),
            _ => None,
        }
    }

    /// What is at a point, for a menu.
    #[must_use]
    pub fn part_at(&self, bounds: Rect, point: Vec2) -> Option<ChatPart> {
        if !bounds.contains(point) {
            return None;
        }
        let sight = self.sight(&self.font(), bounds);
        let (entry, place) = sight.entry_at(point)?;
        let laid = self.laid.borrow();
        if let Some(Lines::Answer(said)) = laid.as_ref()?.lines(entry) {
            let code = said.places(place).find(|(_, block, place)| block.has_source() && place.contains(point));
            if let Some((block, ..)) = code {
                return Some(ChatPart::Code { entry, block });
            }
        }
        Some(ChatPart::Entry(entry))
    }

    /// Where an entry is, in or out of sight. How far one is that wasn't seen yet is only known about.
    #[must_use]
    pub fn place(&self, bounds: Rect, entry: usize) -> Option<Rect> {
        let sight = self.sight(&self.font(), bounds);
        if let Some((_, place)) = sight.entries().find(|(at, _)| *at == entry) {
            return Some(place);
        }
        let mut laid = self.laid.borrow_mut();
        let laid = laid.as_mut().filter(|_| entry < self.entries.len())?;
        let column = Self::column(bounds);
        let y = laid.depth(&self.entries, Place { entry, down: 0.0 }) as f32 - sight.scroll;
        Some(Rect::new(column.x, bounds.y + y, column.width, laid.high(entry)))
    }

    /// The font that it was painted with last.
    fn font(&self) -> Font {
        self.laid.borrow().as_ref().map_or_else(Font::ui, |laid| laid.fonts.ui.clone())
    }

    /// Whether Enter gives an answer now although the keyboard is elsewhere, such as in an empty field below. The answer has a
    /// ring then.
    pub const fn set_answered(&mut self, is_answered: bool) {
        self.is_answered = is_answered;
    }

    /// The answer that Enter gives to the first question: the one the person has gone to, else the careful one.
    #[must_use]
    pub fn chosen_answer(&self) -> Option<usize> {
        let question = self.questions.first()?;
        match self.answer {
            Some((id, at)) if id == question.id && at < question.answers.len() => Some(at),
            _ => question.has_no.then(|| question.answers.len() - 1),
        }
    }

    /// Goes to the next answer of the first question, or back. `false` when there is none.
    pub fn step_answer(&mut self, back: bool) -> bool {
        let Some(question) = self.questions.first().filter(|question| !question.answers.is_empty()) else { return false };
        let (id, count) = (question.id, question.answers.len());
        let next = match self.chosen_answer() {
            Some(at) => (at + if back { count - 1 } else { 1 }) % count,
            None => 0,
        };
        self.answer = Some((id, next));
        true
    }

    /// Gives the chosen answer to the first question. `false` when none is chosen.
    pub fn give_answer(&mut self) -> bool {
        let Some(answer) = self.chosen_answer() else { return false };
        let question = self.questions[0].id;
        self.events.push(ChatTranscriptEvent::Answer { question, answer });
        true
    }

    /// The middle of the room, as wide as a text that is read easily.
    fn column(bounds: Rect) -> Rect {
        let wide = COLUMN.min((bounds.width - space::EDGE * 2.0).max(height::FOOT * 2.0));
        let x = (bounds.x + (bounds.width - wide) * 0.5).round();
        Rect::new(x, bounds.y, wide, bounds.height)
    }

    /// Gives what is laid out for a width, with a row for each entry.
    fn with_laid<R>(&self, font: &Font, wide: f32, run: impl FnOnce(&mut Laid) -> R) -> R {
        let mut laid = self.laid.borrow_mut();
        let there = laid.take().filter(|laid| laid.wide == wide && laid.fonts.ui.id() == font.id());
        let laid = laid.insert(there.unwrap_or_else(|| Laid::new(font, wide)));
        laid.follow(&self.entries, &self.questions);
        run(laid)
    }

    /// Whether something in sight beats, because it goes on.
    fn beats(&self, font: &Font, bounds: Rect) -> bool {
        if !self.is_busy {
            return false;
        }
        let sight = self.sight(font, bounds);
        let runs = |at: usize| matches!(&self.entries[at], ChatEntry::Step(step) if step.runs);
        sight.points.is_some_and(|from| from.y <= bounds.bottom()) || sight.entries().any(|(at, _)| runs(at))
    }

    fn has_points(&self) -> bool {
        self.is_busy && self.questions.is_empty()
    }

    /// How high what stands behind the entries is, with the room below it.
    fn tail(&self, laid: &Laid) -> f32 {
        let points = if self.has_points() { height::BUTTON } else { 0.0 };
        points + laid.questions.iter().map(|question| question.high + space::EDGE).sum::<f32>() + space::EDGE
    }

    /// What is at the upper edge once the end is in sight, and what is there now.
    fn edges(&self, laid: &mut Laid, high: f32) -> [Place; 2] {
        let foot = Place { entry: self.entries.len(), down: self.tail(laid) };
        let end = laid.walk(&self.entries, &self.turned, foot, -high);
        if self.sticks {
            return [end; 2];
        }
        // It may have another width than when this place was noted.
        let from = laid.walk(&self.entries, &self.turned, self.from, 0.0);
        [end, if from < end { from } else { end }]
    }

    /// What is in sight, which is worked out again only after a change.
    fn sight(&self, font: &Font, bounds: Rect) -> Ref<'_, Sight> {
        let of = Some((bounds, font.id(), self.from, self.sticks, self.changes));
        if self.sight.borrow().of != of {
            let mut sight = self.sight.borrow_mut();
            let column = Self::column(bounds);
            self.with_laid(font, column.width, |laid| self.look(&mut sight, laid, bounds, column));
            sight.of = of;
        }
        self.sight.borrow()
    }

    fn look(&self, sight: &mut Sight, laid: &mut Laid, bounds: Rect, column: Rect) {
        let [end, from] = self.edges(laid, bounds.height);
        sight.entries.clear();
        sight.questions.clear();
        sight.spots.clear();
        (sight.first, sight.points) = (from.entry, None);
        let mut y = bounds.y - from.down;
        let mut at = from.entry;
        while at < self.entries.len() && y <= bounds.bottom() {
            laid.fill(&self.entries, &self.turned, at);
            let place = Rect::new(column.x, y, column.width, laid.high(at));
            sight.entries.push(place);
            sight.spots.extend(self.spots_of(laid, at, place));
            y += laid.reach(&self.entries, at);
            at += 1;
        }
        if at == self.entries.len() {
            if self.has_points() {
                sight.points = Some(Vec2::new(column.x, y));
            }
            for (at, (laid_out, question)) in laid.questions.iter().zip(&self.questions).enumerate() {
                let place = Rect::new(column.x, y, column.width, laid_out.high);
                sight.questions.push(place);
                let answers = LaidQuestion::answers(question, &laid.fonts.ui, place).into_iter().enumerate();
                sight.spots.extend(answers.map(|(which, place)| (place, Spot::Answer(at, which))));
                y += laid_out.high + space::EDGE;
            }
        }
        let [most, scroll] = [end, from].map(|place| (laid.depth(&self.entries, place)) as f32);
        (sight.most, sight.scroll) = (most.max(0.0), scroll.max(0.0));
    }

    /// What can be pressed in an entry.
    fn spots_of(&self, laid: &Laid, at: usize, area: Rect) -> Vec<(Rect, Spot)> {
        let Some(lines) = laid.lines(at) else { return Vec::new() };
        match (lines, &self.entries[at]) {
            (Lines::Own { named, .. }, ChatEntry::Own { above, .. }) => {
                let down = Vec2::new(area.x, area.y + above_high(above));
                named.iter().enumerate().map(|(number, place)| (place.translate(down), Spot::Named(at, number))).collect()
            }
            (Lines::Plain(_), ChatEntry::Trouble { button, .. }) if !button.is_empty() => {
                let wide = parts::button_width(&laid.fonts.ui, parts::Face::text(button), parts::Variant::Secondary);
                let y = area.bottom() - space::GAP - height::BUTTON;
                vec![(Rect::new(area.x + space::EDGE, y, wide, height::BUTTON), Spot::Button(at))]
            }
            (Lines::Step(row), ChatEntry::Step(step)) => {
                let head = StepRow::head(step, area).map(|head| (head, Spot::Row(at)));
                let button = row.button(step, &laid.fonts.ui, area.min()).map(|place| (place, Spot::Button(at)));
                head.into_iter().chain(button).collect()
            }
            (Lines::Answer(said), _) => {
                let mut links = 0;
                let mut spots = Vec::new();
                for (number, block, place) in said.places(area) {
                    if block.is_code() {
                        spots.push((Block::copy(place), Spot::Copy(at, number)));
                    }
                    for (link, _) in block.links(&laid.fonts, place) {
                        spots.push((link, Spot::Link(at, links)));
                        links += 1;
                    }
                }
                spots
            }
            _ => Vec::new(),
        }
    }

    fn spot_at(&self, font: &Font, bounds: Rect, point: Vec2) -> Option<Spot> {
        if !bounds.contains(point) {
            return None;
        }
        // The button on an image lies on its row.
        let sight = self.sight(font, bounds);
        sight.spots.iter().rev().find(|(place, _)| place.contains(point)).map(|(_, spot)| *spot)
    }

    /// Everything that can be pressed in an entry, or in the question so far behind the last one, as if its top were at 0. Also how
    /// far that is below the top of the entry, or below the end of the last one.
    fn inside(&self, laid: &mut Laid, at: usize) -> (f32, Vec<(Rect, Spot)>) {
        let Some(asked) = at.checked_sub(self.entries.len()) else {
            laid.fill(&self.entries, &self.turned, at);
            return (0.0, self.spots_of(laid, at, Rect::new(0.0, 0.0, laid.wide, laid.high(at))));
        };
        let before = laid.questions[..asked].iter().map(|question| question.high + space::EDGE).sum();
        let area = Rect::new(0.0, 0.0, laid.wide, laid.questions[asked].high);
        let answers = LaidQuestion::answers(&self.questions[asked], &laid.fonts.ui, area);
        (before, answers.into_iter().enumerate().map(|(which, place)| (place, Spot::Answer(asked, which))).collect())
    }

    /// The next thing that can be pressed, or the one before, with the place of its top and how high it is. From nowhere it begins
    /// with what is in sight.
    fn next(&self, font: &Font, bounds: Rect, back: bool) -> Option<(Spot, Place, f32)> {
        let sight = self.sight(font, bounds);
        let all = self.entries.len() + self.questions.len();
        let unit = |spot: Spot| spot_entry(spot).unwrap_or_else(|| self.entries.len() + if let Spot::Answer(at, _) = spot { at } else { 0 });
        let wide = Self::column(bounds).width;
        self.with_laid(font, wide, |laid| {
            let there = self.at.filter(|at| unit(*at) < all);
            let mut found = match there {
                Some(at) => {
                    let (before, spots) = self.inside(laid, unit(at));
                    let now = spots.iter().position(|(_, spot)| *spot == at);
                    let next = now.and_then(|now| if back { now.checked_sub(1) } else { Some(now + 1) });
                    next.and_then(|next| spots.get(next)).map(|(place, spot)| (unit(at), before, *place, *spot))
                }
                None => {
                    let is_whole = |place: &Rect| if back { place.bottom() <= bounds.bottom() } else { place.y >= bounds.y };
                    let mut spots = sight.spots.iter().filter(|(place, _)| is_whole(place));
                    let first = if back { spots.next_back() } else { spots.next() }.map(|(_, spot)| *spot);
                    first.and_then(|spot| {
                        let (before, spots) = self.inside(laid, unit(spot));
                        spots.into_iter().find(|(_, other)| *other == spot).map(|(place, spot)| (unit(spot), before, place, spot))
                    })
                }
            };
            let mut at = there.map_or(if back { sight.first } else { sight.first + sight.entries.len().saturating_sub(1) }, unit);
            while found.is_none() {
                at = if back { at.checked_sub(1)? } else { at + 1 };
                if at >= all {
                    return None;
                }
                let (before, spots) = self.inside(laid, at);
                let next = if back { spots.last() } else { spots.first() };
                found = next.map(|(place, spot)| (at, before, *place, *spot));
            }
            let (at, before, place, spot) = found?;
            Some((spot, Place { entry: at.min(self.entries.len()), down: before + place.y }, place.height))
        })
    }

    /// The address of a link.
    fn link(&self, entry: usize, number: usize) -> Option<String> {
        let laid = self.laid.borrow();
        let Some(Lines::Answer(said)) = laid.as_ref()?.lines(entry) else { return None };
        said.blocks().iter().flat_map(Block::addresses).nth(number).map(str::to_owned)
    }

    fn press(&mut self, ctx: &mut EventCtx, spot: Spot) {
        match spot {
            Spot::Row(at) => match &self.entries[at] {
                ChatEntry::Step(ChatStep { leads_to: Some(chat), .. }) => self.events.push(ChatTranscriptEvent::Open(*chat)),
                _ => {
                    // What is opened begins where it was, and doesn't jump to the end.
                    self.stay(&ctx.font, ctx.bounds);
                    if !self.turned.remove(&at) {
                        self.turned.insert(at);
                    }
                    if let Some(laid) = self.laid.get_mut() {
                        laid.changed(at, false);
                    }
                    self.change();
                    self.go(&ctx.font, ctx.bounds, self.from, 0.0);
                }
            },
            Spot::Button(at) => self.events.push(ChatTranscriptEvent::Button(at)),
            Spot::Named(at, number) => self.events.push(ChatTranscriptEvent::Named(at, number)),
            Spot::Copy(at, block) => {
                if let Some(code) = self.code(at, block) {
                    ctx.copy_text(code);
                }
            }
            Spot::Link(at, number) => self.events.extend(self.link(at, number).map(ChatTranscriptEvent::Link)),
            Spot::Answer(at, answer) => {
                let question = self.questions[at].id;
                self.events.push(ChatTranscriptEvent::Answer { question, answer });
            }
        }
        self.tell(ctx);
        ctx.redraw();
    }

    /// Says to the owner that there is something to take.
    fn tell(&self, ctx: &mut EventCtx) {
        if !self.events.is_empty() {
            ctx.emit(Action::Changed);
        }
    }

    /// Holds the place it is at, also at the end.
    fn stay(&mut self, font: &Font, bounds: Rect) {
        let [_, from] = self.with_laid(font, Self::column(bounds).width, |laid| self.edges(laid, bounds.height));
        (self.from, self.sticks) = (from, false);
    }

    /// Goes as far from a place as `by`, and says how deep it is there. At the end it sticks.
    fn go(&mut self, font: &Font, bounds: Rect, from: Place, by: f32) -> f32 {
        (self.sticks, self.is_new) = (false, true);
        let (from, depth, most) = self.with_laid(font, Self::column(bounds).width, |laid| {
            let there = laid.walk(&self.entries, &self.turned, from, by);
            let [end, _] = self.edges(laid, bounds.height);
            let there = if there < end { there } else { end };
            let [depth, most] = [there, end].map(|place| laid.depth(&self.entries, place) as f32);
            (there, depth, most)
        });
        (self.from, self.sticks) = (from, depth >= most - 2.0);
        depth
    }

    /// Goes that far at once.
    fn jump(&mut self, font: &Font, bounds: Rect, by: f32) {
        self.stay(font, bounds);
        self.ease.stop();
        self.go(font, bounds, self.from, by);
    }

    /// Goes that far in a moment, as with a wheel.
    fn roll(&mut self, font: &Font, bounds: Rect, by: f32) {
        self.stay(font, bounds);
        let from = self.from;
        let (before, now, most) = self.with_laid(font, Self::column(bounds).width, |laid| {
            let before = laid.depth(&self.entries, from) as f32;
            // What it goes over is laid out before, so that it ends where it should.
            let rest = self.ease.goal.map_or(0.0, |goal| goal - before);
            laid.walk(&self.entries, &self.turned, from, rest + by);
            let [end, _] = self.edges(laid, bounds.height);
            (before, laid.depth(&self.entries, from) as f32, laid.depth(&self.entries, end) as f32)
        });
        self.ease.goal = self.ease.goal.map(|goal| goal + now - before);
        self.ease.wheel(now, by, most);
        // What was guessed above the place has its right height now, so the place is as deep as `now` says.
        self.changes += 1;
        self.sticks = by > 0.0 && now >= most - 2.0;
    }

    fn key(&mut self, ctx: &mut EventCtx, key: Key) -> bool {
        let page = (ctx.bounds.height - LINE * 2.0).max(LINE);
        match key {
            Key::Down | Key::Up => {
                let Some((spot, top, high)) = self.next(&ctx.font, ctx.bounds, key == Key::Up) else { return false };
                self.at = Some(spot);
                self.stay(&ctx.font, ctx.bounds);
                self.ease.stop();
                let from = self.from;
                let up = Place { down: top.down - space::EDGE, ..top };
                let down = Place { down: top.down + high + space::EDGE - ctx.bounds.height, ..top };
                // It comes in sight at the edge that is nearer.
                let wide = Self::column(ctx.bounds).width;
                let [up, down] = self.with_laid(&ctx.font, wide, |laid| {
                    [up, down].map(|place| laid.walk(&self.entries, &self.turned, place, 0.0))
                });
                let lowest = if down < up { down } else { up };
                let next = if from > up { up } else if from < lowest { lowest } else { from };
                self.go(&ctx.font, ctx.bounds, next, 0.0);
            }
            Key::Enter | Key::KeypadEnter | Key::Space => {
                let Some(at) = self.at else { return false };
                self.press(ctx, at);
            }
            Key::PageUp | Key::PageDown => self.jump(&ctx.font, ctx.bounds, if key == Key::PageDown { page } else { -page }),
            Key::Home => {
                self.ease.stop();
                self.go(&ctx.font, ctx.bounds, Place::TOP, 0.0);
            }
            Key::End => self.go_to_end(),
            _ => return false,
        }
        true
    }

    fn state(&self, spot: Spot) -> State {
        match (self.under == Some(spot), self.pressed == Some(spot)) {
            (true, true) => State::Pressed,
            (true, false) => State::Over,
            _ => State::Rest,
        }
    }

    fn paint_entry(&self, c: &mut Canvas, t: &Theme, laid: &Laid, at: usize, (area, seen): (Rect, Rect)) {
        let (Some(lines), fonts) = (laid.lines(at), &laid.fonts) else { return };
        let plain = |c: &mut Canvas, lines: &[String], area: Rect, px: f32, ink| {
            for at in blocks::in_sight(area.y, LINE, lines.len(), seen) {
                parts::word(c, &fonts.ui, Rect::new(area.x, area.y + at as f32 * LINE, area.width, LINE), &lines[at], px, ink);
            }
        };
        match (lines, &self.entries[at]) {
            (Lines::Own { rows, wide, named }, ChatEntry::Own { above, named: names, .. }) => {
                if !above.is_empty() {
                    parts::word_at_end(c, &fonts.ui, Rect { height: LINE, ..area }, above, text::SIDE, t.quiet());
                }
                let from = Vec2::new(area.x, area.y + above_high(above));
                for (number, (one, place)) in names.iter().zip(named).enumerate() {
                    let is_over = self.state(Spot::Named(at, number)) != State::Rest;
                    paint_named(c, t, &fonts.ui, one, place.translate(from), is_over);
                }
                let y = from.y + named_high(named);
                let plate = Rect::new(area.right() - wide, y, *wide, area.bottom() - y);
                parts::lifted(c, t, plate, t.popup_radius(corner::FLOAT), t.filled(), Elevation::Flat);
                blocks::paint_rows(c, fonts, t, rows, (plate.min() + Vec2::new(space::EDGE, space::GAP), seen), text::NAME, t.ink());
            }
            (Lines::Plain(lines), ChatEntry::Trouble { button, .. }) => {
                parts::lifted(c, t, area, t.radius(corner::BUTTON), t.diff_remove(), Elevation::Flat);
                let words = Rect::new(area.x + space::EDGE, area.y + space::GAP, area.width - space::EDGE * 2.0, area.height);
                plain(c, lines, words, text::NAME, t.ink());
                for (place, spot) in self.spots_of(laid, at, area) {
                    parts::button(c, &fonts.ui, t, place, parts::Face::text(button), parts::Variant::Secondary, self.state(spot));
                }
            }
            (Lines::Plain(lines), _) => plain(c, lines, area, text::SIDE, t.quiet()),
            (Lines::Step(row), ChatEntry::Step(step)) => {
                let paint = StepPaint {
                    ui: &fonts.ui,
                    mono: &fonts.mono,
                    theme: t,
                    shots: &self.shots,
                    glow: self.glow.of(Spot::Row(at)),
                    button: self.state(Spot::Button(at)),
                    time: self.time,
                };
                paint.paint(c, step, row, area);
            }
            (Lines::Answer(said), _) => {
                for (number, block, place) in said.places(area) {
                    if place.bottom() >= seen.y && place.y <= seen.bottom() {
                        block.paint(c, fonts, t, (place, seen), self.state(Spot::Copy(at, number)));
                    }
                }
            }
            _ => {}
        }
    }
}

fn paint_named(c: &mut Canvas, t: &Theme, font: &Font, one: &ChatNamed, place: Rect, is_over: bool) {
    let ground = if is_over { t.filled() } else { t.card() };
    parts::lifted(c, t, place, t.radius(corner::FIELD), ground, Elevation::Flat);
    let sign = Rect::new(place.x + space::INNER, place.y, icon::USUAL, place.height);
    match one.sign {
        ChatSign::File => files::sign(c, t, sign, &one.name, false),
        ChatSign::Icon(name) => parts::codicon(c, sign, name, icon::USUAL, t.quiet()),
    }
    let x = sign.right() + space::TIGHT;
    let words = Rect::new(x, place.y, place.right() - x - space::INNER, place.height);
    parts::word(c, font, words, &one.name, text::SIDE, t.ink());
}

impl Widget for ChatTranscript {
    fn access_node(&self, bounds: Rect) -> Option<AccessNode> {
        let font = self.font();
        let sight = self.sight(&font, bounds);
        let laid = self.laid.borrow();
        let all = self.entries.len();
        let entries = sight.entries().map(|(at, place)| {
            let node = match &self.entries[at] {
                ChatEntry::Own { says, above, .. } => AccessNode::new(Role::Label, &**says, place).describing(&**above),
                ChatEntry::Answer(says) | ChatEntry::Notice(says) => AccessNode::new(Role::Label, &**says, place),
                ChatEntry::Trouble { says, .. } => AccessNode::new(Role::Alert, &**says, place),
                ChatEntry::Step(step) => {
                    let row = laid.as_ref().and_then(|laid| laid.lines(at));
                    let is_open = matches!(row, Some(Lines::Step(row)) if row.is_open);
                    let can_open = StepRow::head(step, place).is_some() && step.leads_to.is_none();
                    let role = if step.leads_to.is_some() { Role::Link } else { Role::TreeItem };
                    let value = if is_open { step.answer.as_str() } else { "" };
                    let node = AccessNode::new(role, step.plain(), place).with_value(value).describing(&*step.took);
                    node.expanded(can_open.then_some(is_open))
                }
            };
            let spots = laid.as_ref().map(|laid| self.spots_of(laid, at, place)).unwrap_or_default();
            let inside = spots.into_iter().filter_map(|(place, spot)| Some(AccessNode::new(self.role(spot)?, self.said(spot), place)));
            node.placed(at, all).with_children(inside)
        });
        let questions = sight.questions.iter().zip(&self.questions).enumerate().map(|(at, (place, question))| {
            let answers = LaidQuestion::answers(question, &font, *place).into_iter().zip(&question.answers).enumerate();
            let answers = answers.map(|(which, (place, (said, tip)))| {
                let is_chosen = at == 0 && self.chosen_answer() == Some(which);
                AccessNode::new(Role::Button, &**said, place).describing(&**tip).selected(is_chosen)
            });
            let node = AccessNode::new(Role::AlertDialog, &*question.asks, *place);
            node.with_value(&*question.code).describing(&*question.about).with_children(answers)
        });
        Some(AccessNode::new(Role::Log, "", bounds).with_children(entries.chain(questions)))
    }

    fn measure(&self, _font: &Font, available: Vec2) -> Vec2 {
        available
    }

    fn focusable(&self) -> bool {
        !self.entries.is_empty() || !self.questions.is_empty()
    }

    fn accepts_scroll(&self) -> bool {
        true
    }

    fn theme_changed(&mut self, _theme: &Theme) {
        self.laid.take();
        self.change();
    }

    fn scale_changed(&mut self, _ui_scale: f32, _display_scale: f32) {
        self.laid.take();
        self.change();
    }

    fn can_autoscroll_at(&self, bounds: Rect, point: Vec2) -> (bool, bool) {
        (false, bounds.contains(point) && self.sight(&self.font(), bounds).most > 0.0)
    }

    fn autoscroll_at(&mut self, bounds: Rect, anchor: Vec2, delta_px: Vec2) -> bool {
        if !bounds.contains(anchor) {
            return false;
        }
        let font = self.font();
        self.stay(&font, bounds);
        let before = self.from;
        self.jump(&font, bounds, delta_px.y);
        self.from != before
    }

    fn cursor(&self, bounds: Rect, point: Vec2) -> Option<Cursor> {
        self.spot_at(&self.font(), bounds, point).map(|_| Cursor::Pointer)
    }

    fn tooltip_at(&self, bounds: Rect, point: Vec2) -> Option<String> {
        let tip = match self.spot_at(&self.font(), bounds, point)? {
            Spot::Named(at, number) => match &self.entries[at] {
                ChatEntry::Own { named, .. } => named[number].tip.clone(),
                _ => return None,
            },
            Spot::Copy(..) => "Copy".to_owned(),
            Spot::Link(at, number) => self.link(at, number)?,
            Spot::Answer(at, which) => self.questions[at].answers[which].1.clone(),
            Spot::Row(_) | Spot::Button(_) => return None,
        };
        (!tip.is_empty()).then_some(tip)
    }

    fn tick(&mut self, ctx: &mut EventCtx, dt: f32) {
        self.under = self.pointer.filter(|_| ctx.hovered).and_then(|point| self.spot_at(&ctx.font, ctx.bounds, point));
        self.glow.tick(ctx, dt, self.under, self.pressed);
        if self.shots.is_loading() {
            ctx.redraw();
        }
        if self.beats(&ctx.font, ctx.bounds) {
            self.time = (self.time + dt.max(0.0)) % 100.0;
            ctx.redraw();
        }
        if self.ease.needs_frame() || self.ease.goal.is_some() {
            let (now, most) = {
                let sight = self.sight(&ctx.font, ctx.bounds);
                (sight.scroll, sight.most)
            };
            self.ease.clamp(most);
            self.ease.take_needs_frame();
            let next = self.ease.step(now, dt, 1.0).clamp(0.0, most);
            if next != now {
                self.stay(&ctx.font, ctx.bounds);
                let there = self.go(&ctx.font, ctx.bounds, self.from, next - now);
                // What is above it may be higher than it was guessed.
                self.ease.goal = self.ease.goal.map(|goal| goal + there - next);
            }
            if self.ease.needs_frame() || self.ease.goal.is_some() {
                ctx.request_smooth();
            }
        }
        if std::mem::take(&mut self.is_new) {
            ctx.redraw();
        }
    }

    fn event(&mut self, ctx: &mut EventCtx, event: &Event) {
        match &event.event {
            InputEvent::MouseMotion(point) => self.moved(ctx, *point),
            InputEvent::Pointer(pointer) => match (pointer.phase, pointer.button) {
                (Phase::Move, _) => self.moved(ctx, pointer.position),
                (Phase::Down, MouseButton::Left) if ctx.bounds.contains(pointer.position) => {
                    ctx.focus();
                    ctx.consume();
                    self.moved(ctx, pointer.position);
                    self.pressed = self.under;
                    self.at = self.under;
                    if self.pressed.is_some() {
                        ctx.capture();
                    }
                    ctx.redraw();
                    ctx.request_smooth();
                }
                (Phase::Up, MouseButton::Left) | (Phase::Cancel, _) => {
                    if let Some(pressed) = self.pressed.take() {
                        ctx.release();
                        ctx.consume();
                        ctx.redraw();
                        ctx.request_smooth();
                        if pointer.phase == Phase::Up && self.spot_at(&ctx.font, ctx.bounds, pointer.position) == Some(pressed) {
                            self.press(ctx, pressed);
                        }
                    }
                }
                _ => {}
            },
            InputEvent::Scroll(scroll) if ctx.bounds.contains(event.mouse) => {
                if scroll.unit == ScrollUnit::Lines {
                    self.roll(&ctx.font, ctx.bounds, -scroll.delta.y * 3.0 * LINE);
                    ctx.request_smooth();
                } else {
                    self.jump(&ctx.font, ctx.bounds, -scroll.pixels(ctx.bounds.size()).y);
                    ctx.redraw();
                }
                ctx.consume();
            }
            InputEvent::Key { key, down: true, .. } if ctx.focused && !event.modifiers.primary() && self.key(ctx, *key) => {
                ctx.consume();
                ctx.redraw();
            }
            InputEvent::Focus(has_keyboard) => {
                if !has_keyboard {
                    (self.pressed, self.at) = (None, None);
                }
                ctx.redraw();
            }
            _ => {}
        }
    }

    fn paint(&self, ctx: &mut Paint<'_>) {
        let (t, bounds) = (*ctx.theme, ctx.bounds);
        let sight = self.sight(ctx.font, bounds);
        let has_keys = ctx.focus_visible();
        let laid = self.laid.borrow();
        let Some(laid) = laid.as_ref() else { return };
        ctx.canvas.clipped(bounds, |c| {
            for (at, place) in sight.entries() {
                self.paint_entry(c, &t, laid, at, (place, bounds));
            }
            if let Some(from) = sight.points.filter(|from| from.y <= bounds.bottom()) {
                // One after the other, as long as something goes on.
                for at in 0..3 {
                    let beat = (self.time * 4.5 - at as f32 * 0.7).sin() * 0.5 + 0.5;
                    let place = from + Vec2::new(space::GAP + at as f32 * icon::ARROW, space::GAP);
                    c.circle(place, control::DOT + beat, t.info().lerp(t.quiet(), 1.0 - beat));
                }
            }
            for (at, place) in sight.questions.iter().enumerate() {
                let state = |which: usize| self.state(Spot::Answer(at, which));
                // Only the first question hears the keyboard.
                let ringed = self.chosen_answer().filter(|_| at == 0 && self.is_answered);
                laid.questions[at].paint(c, &laid.fonts, &t, *place, &self.questions[at], state, ringed);
            }
            if has_keys && let Some(at) = self.at {
                if let Some((place, _)) = sight.spots.iter().find(|(_, spot)| *spot == at) {
                    parts::ring(c, &t, *place, t.radius(corner::BUTTON));
                }
            }
        });
        super::paint_thumb(ctx, bounds, sight.scroll, sight.most);
    }
}

impl ChatTranscript {
    fn moved(&mut self, ctx: &mut EventCtx, point: Vec2) {
        self.pointer = Some(point);
        let under = self.spot_at(&ctx.font, ctx.bounds, point);
        if under != self.under {
            self.under = under;
            ctx.redraw();
            ctx.request_smooth();
        }
    }

    /// What a part inside of an entry is, for somebody who doesn't see it. The row of a step says itself.
    const fn role(&self, spot: Spot) -> Option<Role> {
        match spot {
            Spot::Row(_) | Spot::Answer(..) => None,
            Spot::Button(_) | Spot::Copy(..) => Some(Role::Button),
            Spot::Named(..) | Spot::Link(..) => Some(Role::Link),
        }
    }

    fn said(&self, spot: Spot) -> String {
        match (spot, spot_entry(spot).and_then(|at| self.entries.get(at))) {
            (Spot::Button(_), Some(ChatEntry::Trouble { button, .. } | ChatEntry::Step(ChatStep { button, .. }))) => button.clone(),
            (Spot::Named(_, number), Some(ChatEntry::Own { named, .. })) => named[number].name.clone(),
            (Spot::Copy(..), _) => "Copy".to_owned(),
            (Spot::Link(at, number), _) => self.link(at, number).unwrap_or_default(),
            _ => String::new(),
        }
    }
}

const fn spot_entry(spot: Spot) -> Option<usize> {
    match spot {
        Spot::Row(at) | Spot::Button(at) | Spot::Named(at, _) | Spot::Copy(at, _) | Spot::Link(at, _) => Some(at),
        Spot::Answer(..) => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_a_message_names_stands_above_it() {
        let named: Vec<_> = ["one.hor", "two.hor", "three.hor", "four.hor"].map(|name| ChatNamed { name: name.to_owned(), ..ChatNamed::default() }).into();
        let high = |wide: f32| {
            let placed = places_of(&Font::ui(), &named, wide);
            for (at, place) in placed.iter().enumerate() {
                assert!(place.x >= 0.0 && place.right() <= wide + 0.5);
                assert!(placed[..at].iter().all(|other| place.intersection(*other).is_none()));
            }
            assert!((placed.last().expect("there are four").right() - wide).abs() < 0.5);
            named_high(&placed)
        };
        assert_eq!(high(800.0), height::STATUS + space::NEAR);
        assert_eq!(high(220.0), (height::STATUS + space::NEAR) * 2.0);
        assert_eq!(named_high(&[]), 0.0);
    }
}
