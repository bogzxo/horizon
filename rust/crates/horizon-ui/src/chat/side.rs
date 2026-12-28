//! What stands beside a chat, below each other: an image, files that were changed with their lines, what was looked at, switches,
//! times, a plan and words. The owner says what there is, and hears what the person did with it.

use std::cell::{Cell, RefCell};
use std::collections::HashSet;
use std::path::Path;
use std::rc::Rc;

use glam::Vec2;
use horizon_core::{Color, Rect};
use horizon_graphics::{Canvas, Font, Image};
use horizon_input::{Event, InputEvent, Key, MouseButton, Phase, ScrollUnit};
use horizon_syntax::SyntaxSpan;

use super::step::{ChatShot, Shots};
use super::{ChatButton, LINE, paint_thumb};
use crate::accessibility::{AccessNode, Role};
use crate::look::{Icon, State, control, corner, files, height, icon, line, parts, space, text};
use crate::motion::ScrollEase;
use crate::theme::{Elevation, Tone};
use crate::{Action, Cursor, EventCtx, Paint, Theme, Widget};

/// The line of a file that changed.
const FILE: f32 = 36.0;
/// A line of code.
const CODE: f32 = 20.0;
/// A file with more lines than this is folded until somebody opens it.
const FOLDED_FROM: usize = 14;
/// How many parts of a file are shown. Its lines have them all.
const PARTS: usize = 60;
/// How many lines an open file shows at once.
const LINES: usize = 400;
/// How high the image is at most, as a part of its width.
const TALLEST: f32 = 0.75;

/// A line that was put in or taken out.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ChatLine {
    pub is_new: bool,
    /// Which line of the file it is, counted from 1, where that is known.
    pub number: Option<usize>,
    pub text: String,
    pub spans: Vec<SyntaxSpan>,
}

/// A part of a file that is more than text, such as an entity of a scene.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ChatFilePart {
    pub name: String,
    /// What it is made of or what of it has changed.
    pub says: String,
    /// How many others it is in.
    pub depth: usize,
    /// `Success` for a new one, `Danger` for one that is gone, `Accent` for one that has changed, and `Neutral` for one that only
    /// has others in it.
    pub how: Tone,
    /// It can be opened.
    pub is_there: bool,
}

/// A file that was changed.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ChatFile {
    /// Its whole path. Files are told apart by it.
    pub path: String,
    pub name: String,
    pub added: usize,
    pub removed: usize,
    /// What the person has to know before they answer, in the color of a warning.
    pub warning: String,
    pub lines: Vec<ChatLine>,
    pub parts: Vec<ChatFilePart>,
}

/// An image with a switch and a button on it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ChatPreview {
    /// Before the first image there is only the switch.
    pub shot: Option<ChatShot>,
    /// What the image is of. Another image of the same takes its place once it is read, so that nothing blinks.
    pub of: u64,
    pub switch: ChatButton,
    pub is_on: bool,
    pub button: ChatButton,
    /// What fills the image.
    pub about: String,
}

/// How far something of a plan is.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ChatPlanned {
    #[default]
    Later,
    Now,
    Done,
}

/// Something that stands beside a chat.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ChatPiece {
    Preview(ChatPreview),
    /// Words with a button that takes all files and one that takes back all of them.
    Answers { says: String, accept: ChatButton, reject: ChatButton },
    /// Its owner keeps the files too and gives back those that are as they were, which are known without comparing their lines.
    File(Rc<ChatFile>),
    /// The name of what follows, with a line above it.
    Head(String),
    /// Something that was looked at: whether it is good, or that somebody is still looking.
    Seen { good: Option<bool>, runs: bool, says: String, when: String },
    /// A row of a table: its name and two values. The first one of several names the columns.
    Values { name: String, values: [String; 2], is_head: bool, tone: Tone },
    Switch { says: String, is_on: bool },
    Planned { says: String, how: ChatPlanned },
    Words(String),
}

/// What the person wants. Pieces and files are counted from 0 among all pieces.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ChatSideEvent {
    AcceptAll,
    RejectAll,
    OpenFile(usize),
    Accept(usize),
    Reject(usize),
    /// A part of a file, by the places of both.
    OpenPart(usize, usize),
    /// The switch of a piece.
    Switch(usize),
    /// The button of the image.
    Button(usize),
}

/// Something that can be pressed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Spot {
    Says(ChatSideEvent),
    /// A file folds.
    Fold(usize),
    /// A file shows its lines in place of its parts, and the other way round.
    AsLines(usize),
}

/// What a piece is broken into, with how high it is.
struct Row {
    piece: usize,
    what: What,
    y: f32,
    high: f32,
}

enum What {
    /// The piece as it is.
    Whole,
    /// Its words in lines.
    Words(Vec<String>),
    /// The lines of a file.
    Code,
    Part(usize),
    AsLines,
}

struct Laid {
    wide: f32,
    font: Font,
    rows: Vec<Row>,
    high: f32,
}

/// The pieces beside a chat. It is filled with [`Self::set`], and [`Self::take_events`] says what the person wants.
/// [`Action::Changed`] tells that there is something to take. With the keyboard the arrow keys go over everything that can be
/// pressed, and Enter presses it.
pub struct ChatSide {
    chat: Option<u64>,
    pieces: Vec<ChatPiece>,
    /// The files that the person folded or opened, by their paths.
    turned: HashSet<String>,
    /// The files that show their lines and not their parts.
    as_lines: HashSet<String>,
    laid: RefCell<Option<Laid>>,
    /// How high a row is, which the theme says.
    row: f32,
    shots: Shots,
    /// The last image, and what it is of.
    last: RefCell<Option<(u64, Image)>>,
    mono: Font,
    under: Option<Spot>,
    pressed: Option<Spot>,
    /// Where the keyboard is.
    at: Option<Spot>,
    pointer: Option<Vec2>,
    scroll: Cell<f32>,
    ease: ScrollEase,
    /// It has another content than when it was painted last.
    is_new: bool,
    events: Vec<ChatSideEvent>,
}

impl Default for ChatSide {
    fn default() -> Self {
        Self::new()
    }
}

fn counted(many: usize) -> String {
    if many == 1 { "1 line".to_owned() } else { format!("{many} lines") }
}

impl ChatSide {
    #[must_use]
    pub fn new() -> Self {
        Self {
            chat: None,
            pieces: Vec::new(),
            turned: HashSet::new(),
            as_lines: HashSet::new(),
            laid: RefCell::new(None),
            row: Theme::default().rows().line,
            shots: Shots::default(),
            last: RefCell::new(None),
            mono: Font::mono(),
            under: None,
            pressed: None,
            at: None,
            pointer: None,
            scroll: Cell::new(0.0),
            ease: ScrollEase::new(),
            is_new: true,
            events: Vec::new(),
        }
    }

    /// Another chat begins at its top, with its files folded as they are at first.
    pub fn set(&mut self, chat: Option<u64>, pieces: Vec<ChatPiece>) {
        if chat != self.chat {
            self.chat = chat;
            self.turned.clear();
            self.as_lines.clear();
            self.scroll.set(0.0);
            self.ease.stop();
            self.at = None;
        } else if pieces == self.pieces {
            return;
        }
        self.pieces = pieces;
        self.is_new = true;
        (self.under, self.pressed) = (None, None);
        self.laid.take();
    }

    /// Goes to its top, such as for another tab.
    pub fn go_to_top(&mut self) {
        self.is_new |= self.scroll.replace(0.0) != 0.0;
        self.ease.stop();
    }

    #[must_use]
    pub fn pieces(&self) -> &[ChatPiece] {
        &self.pieces
    }

    /// What the person wanted since this was asked last.
    pub fn take_events(&mut self) -> Vec<ChatSideEvent> {
        std::mem::take(&mut self.events)
    }

    fn file(&self, piece: usize) -> Option<&ChatFile> {
        match self.pieces.get(piece) {
            Some(ChatPiece::File(file)) => Some(file),
            _ => None,
        }
    }

    fn shows_parts(&self, file: &ChatFile) -> bool {
        !file.parts.is_empty() && !self.as_lines.contains(&file.path)
    }

    fn is_open(&self, file: &ChatFile) -> bool {
        let rows = if self.shows_parts(file) { file.parts.len() } else { file.lines.len() };
        (rows <= FOLDED_FROM) != self.turned.contains(&file.path)
    }

    fn preview_high(preview: &ChatPreview, wide: f32) -> f32 {
        let Some(shot) = &preview.shot else { return height::HEAD };
        let [across, high] = shot.size.map(|side| side.max(1) as f32);
        (wide * (high / across).min(TALLEST)).round()
    }

    fn lay(&self, font: &Font, wide: f32) -> Laid {
        let room = (wide - space::EDGE * 2.0).max(1.0);
        let wrap = |said: &str, px: f32, room: f32| parts::wrap(font, said, px, room);
        let words_high = |lines: &[String]| lines.len() as f32 * height::BADGE + space::INNER;
        // Words need some room above them, where the others bring their own.
        let begins = matches!(self.pieces.first(), Some(ChatPiece::Words(_) | ChatPiece::Planned { .. }));
        let mut laid = Laid { wide, font: font.clone(), rows: Vec::new(), high: if begins { space::GAP } else { 0.0 } };
        let mut put = |piece: usize, what: What, high: f32| {
            laid.rows.push(Row { piece, what, y: laid.high, high });
            laid.high += high;
        };
        for (at, piece) in self.pieces.iter().enumerate() {
            match piece {
                ChatPiece::Preview(preview) => put(at, What::Whole, Self::preview_high(preview, wide)),
                ChatPiece::Answers { .. } => put(at, What::Whole, height::FOOT - space::TIGHT),
                ChatPiece::Head(_) => put(at, What::Whole, height::HEAD + space::INNER),
                ChatPiece::Seen { .. } => put(at, What::Whole, self.row + line::MARK),
                ChatPiece::Values { .. } | ChatPiece::Switch { .. } => put(at, What::Whole, self.row),
                ChatPiece::Planned { says, .. } => {
                    let lines = wrap(says, text::NAME, (room - icon::USUAL - space::INNER).max(1.0));
                    let high = lines.len() as f32 * CODE + space::INNER;
                    put(at, What::Words(lines), high);
                }
                ChatPiece::Words(says) => {
                    let lines = wrap(says, text::SIDE, room);
                    let high = words_high(&lines);
                    put(at, What::Words(lines), high);
                }
                ChatPiece::File(file) => {
                    put(at, What::Whole, FILE);
                    if !file.warning.is_empty() {
                        let lines = wrap(&file.warning, text::SIDE, room);
                        let high = words_high(&lines);
                        put(at, What::Words(lines), high);
                    }
                    if !self.is_open(file) {
                        continue;
                    }
                    if self.shows_parts(file) {
                        (0..file.parts.len().min(PARTS)).for_each(|part| put(at, What::Part(part), self.row));
                    } else {
                        let lines = file.lines.len().min(LINES) + usize::from(file.lines.len() > LINES);
                        put(at, What::Code, lines as f32 * CODE + space::INNER);
                    }
                    if !file.parts.is_empty() {
                        put(at, What::AsLines, self.row + space::NEAR);
                    }
                }
            }
        }
        laid
    }

    fn with_rows<R>(&self, font: &Font, wide: f32, run: impl FnOnce(&Laid) -> R) -> R {
        let mut laid = self.laid.borrow_mut();
        let there = laid.take().filter(|laid| laid.wide == wide && laid.font.id() == font.id());
        run(laid.insert(there.unwrap_or_else(|| self.lay(font, wide))))
    }

    fn most(&self, font: &Font, bounds: Rect) -> f32 {
        self.with_rows(font, bounds.width, |laid| (laid.high + space::EDGE - bounds.height).max(0.0))
    }

    fn scrolled(&self, font: &Font, bounds: Rect) -> f32 {
        let scroll = self.scroll.get().clamp(0.0, self.most(font, bounds));
        self.scroll.set(scroll);
        scroll
    }

    fn room(area: Rect) -> Rect {
        Rect::new(area.x + space::EDGE, area.y, (area.width - space::EDGE * 2.0).max(0.0), area.height)
    }

    /// The two buttons at the end of a file, from the right, and the name behind which it opens.
    fn file_spots(&self, font: &Font, area: Rect, at: usize, file: &ChatFile) -> [(Rect, Spot); 4] {
        let room = Self::room(area);
        let button = |place: usize| {
            let right = room.right() + space::NEAR - place as f32 * (height::BUTTON + space::TIGHT);
            Rect::new(right - height::BUTTON, area.center().y - height::BUTTON * 0.5, height::BUTTON, height::BUTTON)
        };
        let x = room.x + icon::ARROW + icon::USUAL + space::INNER * 2.0;
        let end = button(1).x - self.counts(font, file).iter().map(|(_, wide, _)| wide + space::NEAR).sum::<f32>();
        let wide = font.measure(&file.name, text::NAME).x.min((end - x - space::GAP).max(0.0));
        [
            (area, Spot::Fold(at)),
            (Rect::new(x, room.y, wide, room.height), Spot::Says(ChatSideEvent::OpenFile(at))),
            (button(1), Spot::Says(ChatSideEvent::Accept(at))),
            (button(0), Spot::Says(ChatSideEvent::Reject(at))),
        ]
    }

    /// How many lines went and came, with how wide each of the two is and whether it is of the new ones.
    fn counts(&self, font: &Font, file: &ChatFile) -> Vec<(String, f32, bool)> {
        let counts = [(file.removed, '\u{2212}', false), (file.added, '+', true)];
        let there = counts.into_iter().filter(|(many, ..)| *many > 0);
        let said = there.map(|(many, sign, is_new)| (format!("{sign}{many}"), is_new));
        said.map(|(said, is_new)| (font.measure(&said, text::SIDE).x, said, is_new)).map(|(wide, said, is_new)| (said, wide, is_new)).collect()
    }

    /// Where the switch and the button of the image are.
    fn preview_spots(preview: &ChatPreview, font: &Font, area: Rect, at: usize) -> Vec<(Rect, Spot)> {
        let switch = Spot::Says(ChatSideEvent::Switch(at));
        if preview.shot.is_none() {
            return vec![(area, switch)];
        }
        let wide = font.measure(&preview.switch.name, text::SIDE).x + space::GAP * 3.0 + control::SWITCH[0];
        let place = Rect::new(area.x + space::GAP, area.y + space::GAP, wide, height::BUTTON);
        let wide = parts::button_width(font, parts::Face::text(&preview.button.name), parts::Variant::Secondary);
        let button = Rect::new(area.right() - space::GAP - wide, place.y, wide, height::BUTTON);
        let mut spots = vec![(place, switch)];
        if !preview.button.name.is_empty() && button.x > place.right() + space::GAP {
            spots.push((button, Spot::Says(ChatSideEvent::Button(at))));
        }
        spots
    }

    fn answers_spots(font: &Font, area: Rect, accept: &str, reject: &str) -> [(Rect, Spot); 2] {
        let mut rest = Self::room(area);
        let mut place = |said: &str, variant| parts::at_end(&mut rest, parts::button_width(font, parts::Face::text(said), variant));
        [
            (place(accept, parts::Variant::Primary), Spot::Says(ChatSideEvent::AcceptAll)),
            (place(reject, parts::Variant::Secondary), Spot::Says(ChatSideEvent::RejectAll)),
        ]
    }

    fn lines_says(&self, file: &ChatFile) -> String {
        match (self.as_lines.contains(&file.path), file.parts.len().saturating_sub(PARTS)) {
            (true, _) => "Show the entities".to_owned(),
            (false, 0) => "Show the lines".to_owned(),
            (false, more) => format!("Show the lines, they have {more} more"),
        }
    }

    /// Everything that can be pressed, from the top down. What lies on something else comes after it.
    fn spots(&self, font: &Font, bounds: Rect) -> Vec<(Rect, Spot)> {
        let top = bounds.y - self.scrolled(font, bounds);
        self.with_rows(font, bounds.width, |laid| {
            let mut spots = Vec::new();
            for row in &laid.rows {
                let area = Rect::new(bounds.x, top + row.y, bounds.width, row.high);
                match (&row.what, &self.pieces[row.piece]) {
                    (What::Whole, ChatPiece::Preview(preview)) => spots.extend(Self::preview_spots(preview, font, area, row.piece)),
                    (What::Whole, ChatPiece::Answers { accept, reject, .. }) => {
                        spots.extend(Self::answers_spots(font, area, &accept.name, &reject.name));
                    }
                    (What::Whole, ChatPiece::File(file)) => spots.extend(self.file_spots(font, area, row.piece, file)),
                    (What::Whole, ChatPiece::Switch { .. }) => spots.push((area, Spot::Says(ChatSideEvent::Switch(row.piece)))),
                    (What::Part(part), ChatPiece::File(file)) if file.parts[*part].is_there => {
                        spots.push((area, Spot::Says(ChatSideEvent::OpenPart(row.piece, *part))));
                    }
                    (What::AsLines, ChatPiece::File(file)) => {
                        let room = Self::room(area);
                        let x = room.x + icon::ARROW + space::INNER;
                        let wide = font.measure(&self.lines_says(file), text::SIDE).x.min(room.right() - x);
                        spots.push((Rect::new(x, area.y, wide, self.row), Spot::AsLines(row.piece)));
                    }
                    _ => {}
                }
            }
            spots
        })
    }

    fn spot_at(&self, font: &Font, bounds: Rect, point: Vec2) -> Option<Spot> {
        if !bounds.contains(point) {
            return None;
        }
        let spots = self.spots(font, bounds);
        spots.iter().rev().find(|(place, _)| place.contains(point)).map(|(_, spot)| *spot)
    }

    fn state(&self, spot: Spot) -> State {
        match (self.under == Some(spot), self.pressed == Some(spot)) {
            (true, true) => State::Pressed,
            (true, false) => State::Over,
            _ => State::Rest,
        }
    }

    fn press(&mut self, ctx: &mut EventCtx, spot: Spot) {
        let path = |at: usize| self.file(at).map(|file| file.path.clone());
        let turn = |set: &mut HashSet<String>, path: String| {
            if !set.remove(&path) {
                set.insert(path);
            }
        };
        match spot {
            Spot::Says(event) => {
                self.events.push(event);
                ctx.emit(Action::Changed);
            }
            Spot::Fold(at) => {
                if let Some(path) = path(at) {
                    turn(&mut self.turned, path);
                }
            }
            Spot::AsLines(at) => {
                if let Some(path) = path(at) {
                    turn(&mut self.as_lines, path);
                }
            }
        }
        self.laid.take();
        ctx.redraw();
    }

    fn scroll_to(&mut self, ctx: &mut EventCtx, y: f32) {
        self.ease.stop();
        self.scroll.set(y.clamp(0.0, self.most(&ctx.font, ctx.bounds)));
        ctx.redraw();
    }

    fn key(&mut self, ctx: &mut EventCtx, key: Key) -> bool {
        let (scroll, page) = (self.scroll.get(), (ctx.bounds.height - LINE * 2.0).max(LINE));
        match key {
            Key::Up | Key::Down => {
                let spots = self.spots(&ctx.font, ctx.bounds);
                let at = self.at.and_then(|at| spots.iter().position(|(_, spot)| *spot == at));
                let next = match at {
                    None => (key == Key::Down).then_some(0),
                    Some(at) => at.checked_add_signed(if key == Key::Down { 1 } else { -1 }),
                };
                let Some((place, spot)) = next.and_then(|next| spots.get(next)).copied() else { return false };
                self.at = Some(spot);
                let top = place.y - ctx.bounds.y + scroll;
                let lowest = top + place.height + space::GAP - ctx.bounds.height;
                let highest = top - space::GAP;
                self.scroll_to(ctx, scroll.clamp(lowest.min(highest), highest));
            }
            Key::Enter | Key::KeypadEnter | Key::Space => {
                let Some(at) = self.at else { return false };
                self.press(ctx, at);
            }
            Key::PageUp => self.scroll_to(ctx, scroll - page),
            Key::PageDown => self.scroll_to(ctx, scroll + page),
            Key::Home => self.scroll_to(ctx, 0.0),
            Key::End => self.scroll_to(ctx, f32::MAX),
            _ => return false,
        }
        true
    }

    fn moved(&mut self, ctx: &mut EventCtx, point: Vec2) {
        self.pointer = Some(point);
        let under = self.spot_at(&ctx.font, ctx.bounds, point);
        if under != self.under {
            self.under = under;
            ctx.redraw();
        }
    }

    /// What a place that can be pressed is, for somebody who doesn't see it.
    fn node(&self, place: Rect, spot: Spot) -> Option<AccessNode> {
        let button = |said: &str| AccessNode::new(Role::Button, said, place);
        let file = |at: usize| self.file(at);
        Some(match spot {
            Spot::Fold(at) => {
                let file = file(at)?;
                let node = AccessNode::new(Role::TreeItem, &*file.name, place).with_value(&*file.path);
                let says = format!("{} added, {} removed", file.added, file.removed);
                node.describing(if file.warning.is_empty() { says } else { format!("{says}. {}", file.warning) }).expanded(Some(self.is_open(file)))
            }
            Spot::AsLines(at) => button(&self.lines_says(file(at)?)),
            Spot::Says(event) => match (event, event.piece().and_then(|at| self.pieces.get(at))) {
                (ChatSideEvent::OpenFile(at), _) => AccessNode::new(Role::Link, &*file(at)?.name, place),
                (ChatSideEvent::Accept(at), _) => button("Accept").describing(&*file(at)?.name),
                (ChatSideEvent::Reject(at), _) => button("Reject").describing(&*file(at)?.name),
                (ChatSideEvent::OpenPart(at, part), _) => {
                    let part = file(at)?.parts.get(part)?;
                    AccessNode::new(Role::Link, &*part.name, place).describing(&*part.says).at_level(part.depth + 1)
                }
                (_, Some(ChatPiece::Preview(preview))) if event != ChatSideEvent::Switch(event.piece()?) => {
                    button(&preview.button.name).describing(&*preview.button.tip)
                }
                (_, Some(ChatPiece::Preview(preview))) => {
                    AccessNode::new(Role::Switch, &*preview.switch.name, place).describing(&*preview.switch.tip).checked(preview.is_on)
                }
                (_, Some(ChatPiece::Switch { says, is_on })) => AccessNode::new(Role::Switch, &**says, place).checked(*is_on),
                _ => {
                    let answers = self.pieces.iter().find_map(|piece| match piece {
                        ChatPiece::Answers { accept, reject, .. } => Some((accept, reject)),
                        _ => None,
                    })?;
                    let answer = if event == ChatSideEvent::AcceptAll { answers.0 } else { answers.1 };
                    button(&answer.name).describing(&*answer.tip)
                }
            },
        })
    }

    fn paint_preview(&self, c: &mut Canvas, font: &Font, t: &Theme, area: Rect, at: usize, preview: &ChatPreview) {
        let spots = Self::preview_spots(preview, font, area, at);
        let state = |which: usize| spots.get(which).map_or(State::Rest, |(_, spot)| self.state(*spot));
        let switch = |c: &mut Canvas, room: Rect| {
            let knob = parts::switch(c, t, room, Some(preview.is_on), state(0));
            parts::word(c, font, Rect { width: (knob.x - room.x).max(0.0), ..room }, &preview.switch.name, text::SIDE, t.ink());
        };
        let Some(shot) = &preview.shot else {
            switch(c, Self::room(area));
            parts::rule(c, t, area.x, area.bottom() - line::THIN, area.width);
            return;
        };
        // The one before stays until the new one is read, or it would blink at each change.
        let mut last = self.last.borrow_mut();
        if let Some(image) = self.shots.get(&shot.file) {
            *last = Some((preview.of, image));
        }
        match &*last {
            Some((of, image)) if *of == preview.of => c.image(image, area, Color::WHITE),
            _ => c.fill_rect(area, t.field()),
        }
        let inside = |place: Rect| Rect::new(place.x + space::GAP, place.y, place.width - space::GAP * 2.0, place.height);
        parts::plate(c, t, spots[0].0);
        switch(c, inside(spots[0].0));
        if let Some((place, _)) = spots.get(1) {
            parts::plate(c, t, *place);
            parts::button(c, font, t, *place, parts::Face::text(&preview.button.name), parts::Variant::Secondary, state(1));
        }
        // In a low image it would lie on what it names.
        if !preview.about.is_empty() && area.height > height::HEAD * 3.0 {
            let wide = (font.measure(&preview.about, text::SIDE).x + space::GAP * 2.0).min(area.width - space::GAP * 2.0);
            let plate = Rect::new(area.x + space::GAP, area.bottom() - space::GAP - height::BUTTON, wide, height::BUTTON);
            parts::plate(c, t, plate);
            parts::word(c, font, Rect { width: wide - space::GAP * 2.0 + line::THIN, ..inside(plate) }, &preview.about, text::SIDE, t.ink());
        }
    }

    /// A file that changed: it folds, opens, and is accepted or taken back at its end.
    fn paint_file(&self, c: &mut Canvas, font: &Font, t: &Theme, area: Rect, at: usize, file: &ChatFile) {
        if matches!(at.checked_sub(1).and_then(|before| self.pieces.get(before)), Some(ChatPiece::File(_))) {
            parts::rule(c, t, area.x, area.y, area.width);
        }
        let room = Self::room(area);
        parts::fold(c, t, Rect { width: icon::ARROW, ..room }, self.is_open(file));
        let [_, name, accept, reject] = self.file_spots(font, area, at, file);
        for ((place, spot), sign) in [(accept, Icon::CHECK), (reject, Icon::CLOSE)] {
            parts::button(c, font, t, place, parts::Face::icon(sign), parts::Variant::Ghost, self.state(spot));
        }
        let mut end = accept.0.x - space::TIGHT;
        for (said, wide, is_new) in self.counts(font, file) {
            let ink = if is_new { t.success } else { t.danger };
            parts::word_at_end(c, font, Rect::new(room.x, room.y, end - room.x, room.height), &said, text::SIDE, ink);
            end -= wide + space::NEAR;
        }
        let kind = Rect::new(room.x + icon::ARROW + space::INNER, room.y, icon::USUAL, room.height);
        let (of, _) = files::kind_of(Path::new(&file.path));
        of.paint(c, kind, icon::USUAL, of.color(t));
        let ink = if self.state(name.1) == State::Rest { t.ink() } else { t.chosen_ink() };
        parts::word(c, font, Rect { width: name.0.width + line::THIN, ..name.0 }, &file.name, text::NAME, ink);
    }

    fn paint_code(&self, c: &mut Canvas, font: &Font, t: &Theme, (area, seen): (Rect, Rect), file: &ChatFile) {
        let room = Self::room(area);
        let ground = Rect::new(room.x, room.y, room.width, room.height - space::INNER);
        parts::lifted(c, t, ground, t.radius(corner::FIELD), t.background, Elevation::Flat);
        let digits = file.lines.iter().filter_map(|line| line.number).max().unwrap_or(0).to_string().len().max(3);
        let numbers = self.mono.measure(&"0".repeat(digits), text::SIDE).x + space::EDGE;
        let first = ((seen.y - ground.y) / CODE).floor().max(0.0) as usize;
        for (at, said) in file.lines.iter().take(LINES).enumerate().skip(first) {
            let row = Rect::new(ground.x, ground.y + at as f32 * CODE, ground.width, CODE);
            if row.y > seen.bottom() {
                break;
            }
            c.fill_rect(row, if said.is_new { t.diff_add() } else { t.diff_remove() });
            let ink = if said.is_new { t.success } else { t.danger };
            let sign = said.number.map_or_else(|| if said.is_new { "+" } else { "\u{2212}" }.to_owned(), |number| number.to_string());
            parts::word_at_end(c, &self.mono, Rect { width: numbers, ..row }, &sign, text::SIDE, ink);
            let x = row.x + numbers + space::EDGE;
            let words = Rect::new(x, row.y, (row.right() - x - space::TIGHT).max(0.0), CODE);
            parts::code(c, &self.mono, t, words, &said.text, &said.spans, text::SIDE);
        }
        if file.lines.len() > LINES {
            let row = Rect::new(ground.x + space::EDGE, ground.bottom() - CODE, ground.width - space::EDGE, CODE);
            let more = format!("{} more, the file has them", counted(file.lines.len() - LINES));
            parts::word(c, font, row, &more, text::SIDE, t.quiet());
        }
    }

    fn paint_part(&self, c: &mut Canvas, font: &Font, t: &Theme, area: Rect, (piece, at): (usize, usize), file: &ChatFile) {
        let part = &file.parts[at];
        let room = Self::room(area);
        if self.under == Some(Spot::Says(ChatSideEvent::OpenPart(piece, at))) {
            c.fill_rect(area, t.card());
        }
        let x = room.x + icon::ARROW + space::INNER + (part.depth as f32 * space::STEP).min(room.width * 0.4);
        let sign = Rect::new(x, room.y, icon::USUAL, room.height);
        let has_more = file.parts.get(at + 1).is_some_and(|next| next.depth > part.depth);
        parts::codicon(c, sign, if has_more { "symbol-namespace" } else { "symbol-object" }, icon::USUAL, t.quiet());
        let ink = match part.how {
            Tone::Neutral => t.quiet(),
            Tone::Accent => t.ink(),
            tone => t.ink_of(tone),
        };
        let x = sign.right() + space::INNER;
        let end = parts::word(c, font, Rect::new(x, room.y, (room.right() - x).max(0.0), room.height), &part.name, text::NAME, ink) + space::GAP;
        parts::word_at_end(c, font, Rect::new(end, room.y, (room.right() - end).max(0.0), room.height), &part.says, text::SIDE, t.quiet());
    }

    /// The point or the sign before something, and the ink of its words.
    fn paint_planned(c: &mut Canvas, font: &Font, t: &Theme, room: Rect, lines: &[String], how: ChatPlanned) {
        let mark = Rect::new(room.x, room.y, icon::USUAL, CODE);
        match how {
            ChatPlanned::Done => parts::sign(c, mark, Icon::CHECK, icon::USUAL, t.success),
            ChatPlanned::Now => parts::point(c, mark.center(), t.info(), true),
            ChatPlanned::Later => parts::point(c, mark.center(), t.quiet(), false),
        }
        let ink = if how == ChatPlanned::Done { t.quiet() } else { t.ink() };
        let x = mark.right() + space::INNER;
        for (at, said) in lines.iter().enumerate() {
            let row = Rect::new(x, room.y + at as f32 * CODE, (room.right() - x + line::THIN).max(0.0), CODE);
            parts::word(c, font, row, said, text::NAME, ink);
        }
    }

    fn paint_row(&self, c: &mut Canvas, font: &Font, t: &Theme, (area, seen): (Rect, Rect), row: &Row) {
        let room = Self::room(area);
        match (&row.what, &self.pieces[row.piece]) {
            (What::Whole, ChatPiece::Preview(preview)) => self.paint_preview(c, font, t, area, row.piece, preview),
            (What::Whole, ChatPiece::Answers { says, accept, reject }) => {
                let places = Self::answers_spots(font, area, &accept.name, &reject.name);
                let faces = [(&accept.name, parts::Variant::Primary), (&reject.name, parts::Variant::Secondary)];
                for ((place, spot), (said, variant)) in places.into_iter().zip(faces) {
                    parts::button(c, font, t, place, parts::Face::text(said), variant, self.state(spot));
                }
                let words = Rect { width: (places[1].0.x - space::GAP - room.x).max(0.0), ..room };
                parts::word(c, font, words, says, text::SIDE, t.quiet());
                parts::rule(c, t, area.x, area.bottom() - line::THIN, area.width);
            }
            (What::Whole, ChatPiece::File(file)) => self.paint_file(c, font, t, area, row.piece, file),
            (What::Code, ChatPiece::File(file)) => self.paint_code(c, font, t, (area, seen), file),
            (What::Part(part), ChatPiece::File(file)) => self.paint_part(c, font, t, area, (row.piece, *part), file),
            (What::AsLines, ChatPiece::File(file)) => {
                let is_over = self.under == Some(Spot::AsLines(row.piece));
                let x = room.x + icon::ARROW + space::INNER;
                let words = Rect::new(x, room.y, (room.right() - x).max(0.0), self.row);
                parts::word(c, font, words, &self.lines_says(file), text::SIDE, if is_over { t.ink() } else { t.quiet() });
            }
            (What::Whole, ChatPiece::Head(name)) => {
                parts::rule(c, t, area.x, area.y, area.width);
                let words = Rect::new(room.x, room.y + space::INNER, room.width, room.height - space::INNER);
                parts::word(c, parts::bold(), words, name, text::NAME, t.ink());
            }
            (What::Whole, ChatPiece::Seen { good, runs, says, when }) => {
                let mark = Rect::new(room.x, room.y, icon::USUAL, room.height);
                match good {
                    Some(true) => parts::sign(c, mark, Icon::CHECK, icon::USUAL, t.success),
                    Some(false) => parts::sign(c, mark, Icon::CLOSE, icon::USUAL, t.danger),
                    None => c.circle(mark.center(), control::POINT, if *runs { t.info() } else { t.quiet() }),
                }
                let end = parts::word_at_end(c, font, room, when, text::SIDE, t.quiet());
                let x = mark.right() + space::GAP;
                parts::word(c, font, Rect::new(x, room.y, (end - x - space::GAP).max(0.0), room.height), says, text::NAME, t.ink());
            }
            (What::Whole, ChatPiece::Values { name, values, is_head, tone }) => {
                let (px, ink) = if *is_head { (text::SIDE, t.quiet()) } else { (text::NAME, t.ink()) };
                parts::word_at_end(c, font, room, &values[1], px, if *tone == Tone::Neutral { ink } else { t.ink_of(*tone) });
                let less = |by: f32| Rect { width: (room.width - (height::FOOT + space::GAP) * by).max(0.0), ..room };
                parts::word_at_end(c, font, less(1.0), &values[0], px, ink);
                parts::word(c, font, less(2.0), name, px, ink);
            }
            (What::Whole, ChatPiece::Switch { says, is_on }) => {
                let state = self.state(Spot::Says(ChatSideEvent::Switch(row.piece)));
                let knob = parts::switch(c, t, room, Some(*is_on), state);
                parts::word(c, font, Rect { width: (knob.x - room.x - space::GAP).max(0.0), ..room }, says, text::NAME, t.ink());
            }
            (What::Words(lines), ChatPiece::Planned { how, .. }) => Self::paint_planned(c, font, t, room, lines, *how),
            (What::Words(lines), piece) => {
                let ink = if matches!(piece, ChatPiece::File(_)) { t.warning() } else { t.quiet() };
                for (at, said) in lines.iter().enumerate() {
                    let row = Rect::new(room.x, room.y + at as f32 * height::BADGE, room.width + line::THIN, height::BADGE);
                    parts::word(c, font, row, said, text::SIDE, ink);
                }
            }
            _ => {}
        }
    }
}

impl ChatSideEvent {
    const fn piece(self) -> Option<usize> {
        match self {
            Self::AcceptAll | Self::RejectAll => None,
            Self::OpenFile(at) | Self::Accept(at) | Self::Reject(at) | Self::OpenPart(at, _) | Self::Switch(at) | Self::Button(at) => Some(at),
        }
    }
}

impl Widget for ChatSide {
    fn access_node(&self, bounds: Rect) -> Option<AccessNode> {
        let font = Font::ui();
        let top = bounds.y - self.scrolled(&font, bounds);
        let spots = self.spots(&font, bounds).into_iter().filter_map(|(place, spot)| self.node(place, spot));
        // What is only read stands beside what can be pressed.
        let said = self.with_rows(&font, bounds.width, |laid| {
            let said = laid.rows.iter().filter_map(|row| {
                let area = Rect::new(bounds.x, top + row.y, bounds.width, row.high);
                let label = |said: &str| AccessNode::new(Role::Label, said, area);
                Some(match (&row.what, &self.pieces[row.piece]) {
                    (What::Whole, ChatPiece::Head(name)) => AccessNode::new(Role::Heading, &**name, area),
                    (What::Whole, ChatPiece::Seen { good, says, when, .. }) => {
                        let how = match good {
                            Some(true) => "good",
                            Some(false) => "wrong",
                            None => "",
                        };
                        label(says).with_value(how).describing(&**when)
                    }
                    (What::Whole, ChatPiece::Values { name, values, .. }) => label(name).with_value(values.join(", ")),
                    (What::Words(_), ChatPiece::Planned { says, how }) => {
                        let node = AccessNode::new(Role::CheckBox, &**says, area).checked(*how == ChatPlanned::Done);
                        node.disabled(true).describing(if *how == ChatPlanned::Now { "now" } else { "" })
                    }
                    (What::Words(_), ChatPiece::Words(says)) => label(says),
                    _ => return None,
                })
            });
            said.collect::<Vec<_>>()
        });
        let mut all: Vec<_> = spots.chain(said).collect();
        all.sort_by(|one, other| one.bounds.y.total_cmp(&other.bounds.y));
        Some(AccessNode::new(Role::Group, "", bounds).with_children(all))
    }

    fn measure(&self, _font: &Font, available: Vec2) -> Vec2 {
        available
    }

    fn focusable(&self) -> bool {
        !self.pieces.is_empty()
    }

    fn accepts_scroll(&self) -> bool {
        true
    }

    fn theme_changed(&mut self, theme: &Theme) {
        self.row = theme.rows().line;
        self.laid.take();
    }

    fn can_autoscroll_at(&self, bounds: Rect, point: Vec2) -> (bool, bool) {
        (false, bounds.contains(point) && self.most(&Font::ui(), bounds) > 0.0)
    }

    fn autoscroll_at(&mut self, bounds: Rect, anchor: Vec2, delta_px: Vec2) -> bool {
        if !bounds.contains(anchor) {
            return false;
        }
        let before = self.scrolled(&Font::ui(), bounds);
        self.ease.stop();
        self.scroll.set(before + delta_px.y);
        self.scrolled(&Font::ui(), bounds) != before
    }

    fn cursor(&self, bounds: Rect, point: Vec2) -> Option<Cursor> {
        self.spot_at(&Font::ui(), bounds, point).map(|_| Cursor::Pointer)
    }

    fn tooltip_at(&self, bounds: Rect, point: Vec2) -> Option<String> {
        match self.spot_at(&Font::ui(), bounds, point)? {
            Spot::Says(ChatSideEvent::OpenFile(at)) | Spot::Fold(at) => self.file(at).map(|file| file.path.clone()),
            Spot::Says(ChatSideEvent::Accept(_)) => Some("Accept".to_owned()),
            Spot::Says(ChatSideEvent::Reject(_)) => Some("Reject".to_owned()),
            Spot::Says(event) => self.pieces.iter().enumerate().find_map(|(at, piece)| match (piece, event) {
                (ChatPiece::Answers { accept, .. }, ChatSideEvent::AcceptAll) => Some(accept.tip.clone()),
                (ChatPiece::Answers { reject, .. }, ChatSideEvent::RejectAll) => Some(reject.tip.clone()),
                (ChatPiece::Preview(preview), ChatSideEvent::Switch(it)) if it == at => Some(preview.switch.tip.clone()),
                (ChatPiece::Preview(preview), ChatSideEvent::Button(it)) if it == at => Some(preview.button.tip.clone()),
                _ => None,
            }),
            Spot::AsLines(_) => None,
        }
        .filter(|tip| !tip.is_empty())
    }

    fn tick(&mut self, ctx: &mut EventCtx, dt: f32) {
        let under = self.pointer.filter(|_| ctx.hovered).and_then(|point| self.spot_at(&ctx.font, ctx.bounds, point));
        if under != self.under {
            self.under = under;
            ctx.redraw();
        }
        if self.shots.is_loading() || std::mem::take(&mut self.is_new) {
            ctx.redraw();
        }
        if self.ease.needs_frame() || self.ease.goal.is_some() {
            let most = self.most(&ctx.font, ctx.bounds);
            self.ease.clamp(most);
            self.ease.take_needs_frame();
            let before = self.scroll.get();
            let next = self.ease.step(before, dt, 1.0).clamp(0.0, most);
            if next != before {
                self.scroll.set(next);
                ctx.redraw();
            }
            if self.ease.needs_frame() || self.ease.goal.is_some() {
                ctx.request_smooth();
            }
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
                    (self.pressed, self.at) = (self.under, self.under);
                    if self.pressed.is_some() {
                        ctx.capture();
                    }
                    ctx.redraw();
                }
                (Phase::Up, MouseButton::Left) | (Phase::Cancel, _) => {
                    if let Some(pressed) = self.pressed.take() {
                        ctx.release();
                        ctx.consume();
                        ctx.redraw();
                        if pointer.phase == Phase::Up && self.spot_at(&ctx.font, ctx.bounds, pointer.position) == Some(pressed) {
                            self.press(ctx, pressed);
                        }
                    }
                }
                _ => {}
            },
            InputEvent::Scroll(scroll) if ctx.bounds.contains(event.mouse) => {
                let now = self.scrolled(&ctx.font, ctx.bounds);
                if scroll.unit == ScrollUnit::Lines {
                    self.ease.wheel(now, -scroll.delta.y * 3.0 * LINE, self.most(&ctx.font, ctx.bounds));
                    ctx.request_smooth();
                } else {
                    self.scroll_to(ctx, now - scroll.pixels(ctx.bounds.size()).y);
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
        let (t, font, bounds) = (*ctx.theme, ctx.font.clone(), ctx.bounds);
        let scroll = self.scrolled(&font, bounds);
        ctx.canvas.clipped(bounds, |c| {
            self.with_rows(&font, bounds.width, |laid| {
                for row in &laid.rows {
                    let area = Rect::new(bounds.x, bounds.y + row.y - scroll, bounds.width, row.high);
                    if area.bottom() >= bounds.y && area.y <= bounds.bottom() {
                        self.paint_row(c, &font, &t, (area, bounds), row);
                    }
                }
            });
        });
        if ctx.focus_visible() && let Some(at) = self.at {
            let spots = self.spots(&font, bounds);
            let place = spots.iter().find(|(_, spot)| *spot == at).and_then(|(place, _)| place.intersection(bounds));
            if let Some(place) = place {
                parts::ring(ctx.canvas, &t, place.expand(-line::MARK), t.radius(corner::FIELD));
            }
        }
        let most = self.most(&font, bounds);
        paint_thumb(ctx, bounds, scroll, most);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn side(pieces: Vec<ChatPiece>) -> ChatSide {
        let mut side = ChatSide::new();
        side.set(Some(1), pieces);
        side
    }

    fn file(name: &str, lines: usize, parts: usize) -> ChatPiece {
        ChatPiece::File(Rc::new(ChatFile {
            path: format!("scripts/{name}"),
            name: name.to_owned(),
            added: lines,
            lines: vec![ChatLine { is_new: true, ..ChatLine::default() }; lines],
            parts: vec![ChatFilePart { is_there: true, ..ChatFilePart::default() }; parts],
            ..ChatFile::default()
        }))
    }

    #[test]
    fn a_long_file_is_folded_and_a_scene_shows_its_entities() {
        let high = |side: &ChatSide| side.with_rows(&Font::ui(), 440.0, |laid| laid.high);
        let mut long = side(vec![file("long.hor", 200, 0)]);
        assert_eq!(high(&long), FILE);
        long.turned.insert("scripts/long.hor".to_owned());
        long.laid.take();
        assert_eq!(high(&long), FILE + 200.0 * CODE + space::INNER);
        assert_eq!(high(&side(vec![file("short.hor", 3, 0)])), FILE + 3.0 * CODE + space::INNER);
        let mut scene = side(vec![file("yard.scene", 200, 2)]);
        assert_eq!(high(&scene), FILE + scene.row * 3.0 + space::NEAR);
        scene.as_lines.insert("scripts/yard.scene".to_owned());
        scene.laid.take();
        assert_eq!(high(&scene), FILE, "its lines are too many to be open at first");
    }

    #[test]
    fn the_buttons_of_a_file_lie_on_its_row_and_not_on_each_other() {
        let side = side(vec![file("a_name_that_is_much_too_long_for_a_narrow_column_beside_a_chat.hor", 3, 0)]);
        let spots = side.spots(&Font::ui(), Rect::new(0.0, 0.0, 320.0, 600.0));
        assert_eq!(spots.len(), 4);
        assert!(spots[1].0.right() < spots[2].0.x && spots[2].0.right() < spots[3].0.x && spots[3].0.right() <= 320.0);
    }
}
