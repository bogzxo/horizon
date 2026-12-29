//! Where the person writes a message: the text, what is chosen for it and the buttons that send it at its foot, and what waits
//! for its turn above it. After a sign such as `@` it offers names that can be put into the text.

use std::cell::Cell;
use std::ops::Range;

use glam::Vec2;
use horizon_core::Rect;
use horizon_graphics::Font;
use horizon_input::{Event, InputEvent, Key, MouseButton, Phase};

use super::transcript::ChatSign;
use super::{LINE, host, said_by};
use crate::accessibility::{AccessNode, Role};
use crate::controls::TextArea;
use crate::look::{Icon, State, control, corner, files, height, icon, line, parts, space, text};
use crate::theme::Elevation;
use crate::{Action, ContextMenuEntry, Cursor, EventCtx, Paint, Theme, Widget};

/// With one line of text, and as high as it grows by itself or by hand.
const HIGH: [f32; 2] = [88.0, 340.0];
/// The line at its foot.
const FOOT: f32 = height::BUTTON + space::GAP;
/// A message that waits, with the room below it.
const WAITS: f32 = height::BUTTON + space::TIGHT;
/// How many names the list shows. More letters bring the others.
pub const MOST_NAMES: usize = 8;

/// A button at the foot, with what is said while the pointer rests on it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ChatButton {
    pub name: String,
    /// Quieter words before and after the name.
    pub beside: [String; 2],
    pub tip: String,
}

impl ChatButton {
    /// How a choice looks, which opens a list.
    fn face(&self) -> parts::Face<'_> {
        parts::Face::text(&self.name).with_beside(&self.beside[0], &self.beside[1]).that_opens()
    }
}

/// Something whose name can be put into the text.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ChatName {
    pub name: String,
    /// Where it is or what it does, quiet behind the name.
    pub says: String,
    pub sign: ChatSign,
    /// What stands in the text for it.
    pub puts: String,
}

/// A sign that begins a name, and whether it does that only at the beginning of a message.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ChatLookUp {
    pub sign: char,
    pub is_first: bool,
}

/// What stands on the composer, but for the text.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ChatComposing {
    /// What the text says while it is empty.
    pub hint: String,
    /// At the left, each with a name of what is chosen and an arrow, because a press on it opens something.
    pub choices: Vec<ChatButton>,
    /// In place of the choices, where there is nothing to choose.
    pub note: String,
    /// At the right, from the most important one. Enter is the first of them and Ctrl+Enter the second.
    pub sends: Vec<ChatButton>,
    /// The messages that wait for their turn, and the words before each of them.
    pub waiting: Vec<String>,
    pub waits_for: String,
    pub looks_up: Vec<ChatLookUp>,
}

/// What the person wants.
#[derive(Clone, Debug, PartialEq)]
pub enum ChatComposerEvent {
    /// This text, with the send button of this place.
    Send { text: String, by: usize },
    /// A choice was pressed, which stands there.
    Choose(usize, Rect),
    /// The message that waits at this place isn't to be sent.
    TakeBack(usize),
    /// Names for this word are wanted, with its sign. An empty one says that none are.
    LookUp(String),
    /// An entry of [`ChatComposer::offers`] was picked, by its id.
    Offer(String),
}

/// Something that can be pressed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Spot {
    Text,
    Choice(usize),
    Send(usize),
    TakeBack(usize),
    Name(usize),
    /// The upper edge, which is dragged.
    Edge,
}

#[derive(Default)]
struct Names {
    /// The word that the caret is at the end of, with its sign.
    word: Range<usize>,
    found: Vec<ChatName>,
    chosen: usize,
    /// The person has closed the list. It stays closed until another word begins.
    is_closed: bool,
}

/// Where everything is for one size.
struct Places {
    /// The ground without what waits above it.
    area: Rect,
    text: Rect,
    note: Rect,
    /// The buttons at the foot and those that take a message back.
    buttons: Vec<(Rect, Spot)>,
    waiting: Vec<Rect>,
}

/// Where a message is written. It is filled with [`Self::set`], and [`Self::take_events`] says what the person wants.
/// [`Action::Changed`] tells that there is something to take or that the text has changed.
pub struct ChatComposer {
    /// What its menu has below cut, copy and paste. An entry [`Self::CLEAR`] empties the text and can be picked while there is one.
    pub offers: Vec<ContextMenuEntry>,
    has: ChatComposing,
    /// The choice whose menu is open.
    open: Option<usize>,
    text: TextArea,
    names: Names,
    /// How high the person has made it.
    by_hand: Option<f32>,
    /// Where the edge was taken, and how high it was there.
    drag: Option<(f32, f32)>,
    under: Option<Spot>,
    pressed: Option<Spot>,
    /// Where the keyboard is.
    at: Spot,
    has_keys: Cell<bool>,
    /// How high a row of the list of names is.
    row: f32,
    /// It has another content than when it was painted last.
    is_new: bool,
    events: Vec<ChatComposerEvent>,
}

impl Default for ChatComposer {
    fn default() -> Self {
        Self::new()
    }
}

/// Makes the longest of some widths smaller until all of them have room together.
fn share(widths: &mut [f32], room: f32) {
    let mut over = widths.iter().sum::<f32>() - room;
    while over > 0.5 {
        let most = widths.iter().copied().fold(0.0, f32::max);
        let next = widths.iter().copied().filter(|wide| *wide < most - 0.5).fold(0.0, f32::max);
        let many = widths.iter().filter(|wide| **wide >= most - 0.5).count() as f32;
        let less = (over / many).min(most - next).max(0.5);
        let longest = widths.iter_mut().filter(|wide| **wide >= most - 0.5);
        longest.for_each(|wide| *wide = (*wide - less).max(0.0));
        over = widths.iter().sum::<f32>() - room.max(0.0);
        if most <= 0.5 {
            break;
        }
    }
}

impl ChatComposer {
    /// The id of an entry in [`Self::offers`] that the composer does itself.
    pub const CLEAR: &str = "clear";

    #[must_use]
    pub fn new() -> Self {
        Self {
            offers: Vec::new(),
            has: ChatComposing::default(),
            open: None,
            text: TextArea::new("").bare(text::NAME, LINE),
            names: Names::default(),
            by_hand: None,
            drag: None,
            under: None,
            pressed: None,
            at: Spot::Text,
            has_keys: Cell::new(false),
            row: Theme::default().rows().line,
            is_new: true,
            events: Vec::new(),
        }
    }

    pub fn set(&mut self, has: ChatComposing) {
        if has != self.has {
            self.text.hint.clone_from(&has.hint);
            self.has = has;
            self.is_new = true;
            (self.under, self.pressed) = (None, None);
        }
    }

    /// Lights the choice whose menu is open.
    pub(super) fn show_open(&mut self, choice: Option<usize>) {
        self.is_new |= self.open != choice;
        self.open = choice;
    }

    #[must_use]
    pub const fn has(&self) -> &ChatComposing {
        &self.has
    }

    #[must_use]
    pub fn text(&self) -> &str {
        self.text.text()
    }

    /// Another text, such as what was begun in this chat before.
    pub fn set_text(&mut self, text: &str) {
        self.text.set_text(text);
        (self.by_hand, self.at) = (None, Spot::Text);
        self.names = Names::default();
        self.is_new = true;
    }

    /// Writes where the caret is.
    pub fn insert(&mut self, text: &str) {
        self.text.insert(text);
        self.written();
    }

    /// Writes lines of their own where the caret is, such as a quotation or a piece of code.
    pub fn insert_lines(&mut self, lines: &str) {
        let begins = if self.text.is_at_line_start() { "" } else { "\n" };
        let ends = if lines.ends_with('\n') { "" } else { "\n" };
        self.insert(&format!("{begins}{lines}{ends}"));
    }

    /// The names for a word that was asked for. They count only as long as that is still the word.
    pub fn set_names(&mut self, asked: &str, found: Vec<ChatName>) {
        if !asked.is_empty() && self.word() == asked && self.names.found != found {
            (self.names.found, self.names.chosen, self.is_new) = (found, 0, true);
            self.names.found.truncate(MOST_NAMES);
        }
    }

    /// Whether the list of names is seen, which takes the arrow keys, Enter, Tab and Escape.
    #[must_use]
    pub fn has_names(&self) -> bool {
        self.has_keys.get() && self.at == Spot::Text && !self.names.is_closed && !self.names.found.is_empty()
    }

    /// Whether the text has the keyboard, once the composer has it.
    #[must_use]
    pub fn is_writing(&self) -> bool {
        self.at == Spot::Text
    }

    /// What the person wanted since this was asked last.
    pub fn take_events(&mut self) -> Vec<ChatComposerEvent> {
        std::mem::take(&mut self.events)
    }

    /// How high it is with what waits above it, in a room of a height.
    #[must_use]
    pub fn high(&self, wide: f32, room: f32) -> f32 {
        let text = self.text.height(wide - space::EDGE * 2.0, f32::INFINITY);
        let high = self.by_hand.unwrap_or(HIGH[0] - LINE + text).clamp(HIGH[0], HIGH[1]);
        high.min((room * 0.6).max(HIGH[0])) + self.above()
    }

    fn above(&self) -> f32 {
        match self.has.waiting.len() {
            0 => 0.0,
            many => many as f32 * WAITS + space::NEAR,
        }
    }

    fn places(&self, font: &Font, bounds: Rect) -> Places {
        let above = self.above();
        let area = Rect::new(bounds.x, bounds.y + above, bounds.width, (bounds.height - above).max(0.0));
        let foot = Rect::new(area.x + space::INNER, area.bottom() - FOOT, area.width - space::INNER * 2.0, height::BUTTON);
        let text = Vec2::new(area.x, area.y) + Vec2::splat(space::EDGE);
        let size = Vec2::new(area.width - space::EDGE * 2.0, foot.y - text.y - space::TIGHT).max(Vec2::ZERO);

        let mut buttons = Vec::with_capacity(self.has.sends.len() + self.has.choices.len());
        let mut right = foot.right();
        for (at, send) in self.has.sends.iter().enumerate() {
            let wide = parts::button_width(font, parts::Face::text(&send.name), Self::send_variant(at));
            right -= wide;
            buttons.push((Rect::new(right, foot.y, wide, foot.height), Spot::Send(at)));
            right -= space::NEAR;
        }
        // The choices share the rest. The longest gives way first.
        let choice = |choice: &ChatButton| parts::button_width(font, choice.face(), parts::Variant::Lit);
        let mut widths: Vec<f32> = self.has.choices.iter().map(choice).collect();
        let gaps = space::TIGHT * widths.len().saturating_sub(1) as f32;
        share(&mut widths, right - foot.x - gaps);
        let mut x = foot.x;
        for (at, wide) in widths.into_iter().enumerate() {
            buttons.push((Rect::new(x, foot.y, wide, foot.height), Spot::Choice(at)));
            x += wide + space::TIGHT;
        }
        let waiting: Vec<_> = (0..self.has.waiting.len())
            .map(|at| Rect::new(bounds.x, bounds.y + at as f32 * WAITS, bounds.width, height::BUTTON))
            .collect();
        let close = |(at, place): (usize, &Rect)| {
            (Rect::new(place.right() - place.height, place.y, place.height, place.height), Spot::TakeBack(at))
        };
        buttons.extend(waiting.iter().enumerate().map(close));
        Places {
            area,
            text: Rect::new(text.x, text.y, size.x, size.y),
            note: Rect::new(text.x, foot.y, (right - space::NEAR - text.x).max(0.0), foot.height),
            buttons,
            waiting,
        }
    }

    const fn send_variant(at: usize) -> parts::Variant {
        if at == 0 { parts::Variant::Primary } else { parts::Variant::Secondary }
    }

    /// The list stands on the composer, because that is at the foot of a window.
    fn names_area(&self, font: &Font, bounds: Rect) -> Option<Rect> {
        if !self.has_names() {
            return None;
        }
        let area = self.places(font, bounds).area;
        let high = self.names.found.len() as f32 * self.row + space::NEAR * 2.0;
        Some(Rect::new(area.x, (area.y - space::TIGHT - high).max(0.0), area.width, high))
    }

    fn name_place(&self, area: Rect, at: usize) -> Rect {
        let y = area.y + space::NEAR + at as f32 * self.row;
        Rect::new(area.x + space::TIGHT, y, area.width - space::INNER, self.row)
    }

    fn spot_at(&self, ctx: &EventCtx, point: Vec2) -> Option<Spot> {
        if let Some(area) = self.names_area(&ctx.font, ctx.bounds).filter(|area| area.contains(point)) {
            return (0..self.names.found.len()).find(|&at| self.name_place(area, at).contains(point)).map(Spot::Name);
        }
        self.own_spot_at(&ctx.font, ctx.bounds, point)
    }

    fn own_spot_at(&self, font: &Font, bounds: Rect, point: Vec2) -> Option<Spot> {
        let places = self.places(font, bounds);
        if let Some((_, spot)) = places.buttons.iter().find(|(place, _)| place.contains(point)) {
            return Some(*spot);
        }
        let area = places.area;
        let edge = Rect::new(area.x + space::INNER, area.y - space::TIGHT, (area.width - space::INNER * 2.0).max(0.0), space::INNER);
        if edge.contains(point) {
            return Some(Spot::Edge);
        }
        // A press anywhere on it begins to write.
        area.contains(point).then_some(Spot::Text)
    }

    fn is_off(&self, spot: Spot) -> bool {
        matches!(spot, Spot::Send(_)) && self.text.text().trim().is_empty()
    }

    fn state(&self, spot: Spot) -> State {
        let state = match (self.under == Some(spot), self.pressed == Some(spot)) {
            (true, true) => State::Pressed,
            (true, false) => State::Over,
            _ => State::Rest,
        };
        state.unless_off(self.is_off(spot))
    }

    /// The word itself with its sign, or nothing.
    fn word(&self) -> &str {
        self.text.text().get(self.names.word.clone()).unwrap_or_default()
    }

    /// Looks for the word at the caret after something was typed or the caret has moved.
    fn follow_word(&mut self) {
        let mut word = self.text.word();
        let said = &self.text.text()[word.clone()];
        let names = |look: &ChatLookUp| {
            let name = said.strip_prefix(look.sign);
            // A folder begins with the same sign as a command.
            name.is_some_and(|name| !look.is_first || word.start == 0 && !name.contains(look.sign))
        };
        if !self.has.looks_up.iter().any(names) {
            word = 0..0;
        }
        if word == self.names.word && !word.is_empty() || word.is_empty() && self.names.word.is_empty() {
            return;
        }
        if word.is_empty() || word.start != self.names.word.start || self.names.word.is_empty() {
            self.names = Names::default();
        }
        self.names.word = word;
        self.events.push(ChatComposerEvent::LookUp(self.word().to_owned()));
    }

    /// The text has changed, so it is as high as it needs again.
    fn written(&mut self) {
        (self.by_hand, self.at, self.is_new) = (None, Spot::Text, true);
        self.follow_word();
    }

    /// Puts a name in the place of the word.
    fn take_name(&mut self, at: usize) {
        if let Some(found) = self.names.found.get(at) {
            let puts = format!("{} ", found.puts);
            self.text.put(self.names.word.clone(), &puts);
        }
        self.written();
    }

    /// Sends what is written. Without the button that a key stands for the first one counts.
    pub fn send(&mut self, by: usize) {
        if self.is_off(Spot::Send(by)) || self.has.sends.is_empty() {
            return;
        }
        let text = self.text.take().trim().to_owned();
        self.written();
        self.events.push(ChatComposerEvent::Send { text, by: by.min(self.has.sends.len() - 1) });
    }

    fn press(&mut self, ctx: &EventCtx, spot: Spot) {
        match spot {
            Spot::Send(at) => self.send(at),
            Spot::Choice(at) => {
                let places = self.places(&ctx.font, ctx.bounds);
                let place = places.buttons.iter().find(|(_, other)| *other == spot).map(|(place, _)| *place);
                self.events.push(ChatComposerEvent::Choose(at, place.unwrap_or(ctx.bounds)));
            }
            Spot::TakeBack(at) => self.events.push(ChatComposerEvent::TakeBack(at)),
            Spot::Name(at) => self.take_name(at),
            Spot::Text | Spot::Edge => {}
        }
    }

    /// Everything that the Tab key goes through: the text, the choices, what sends, and what waits.
    fn stops(&self) -> Vec<Spot> {
        let choices = (0..self.has.choices.len()).map(Spot::Choice);
        let sends = (0..self.has.sends.len()).map(Spot::Send).filter(|send| !self.is_off(*send));
        let waiting = (0..self.has.waiting.len()).map(Spot::TakeBack);
        std::iter::once(Spot::Text).chain(choices).chain(sends).chain(waiting).collect()
    }

    /// Goes to the next part. `false` at the ends, where the next widget follows.
    fn step(&mut self, by: isize) -> bool {
        let stops = self.stops();
        let at = stops.iter().position(|stop| *stop == self.at).unwrap_or(0);
        let Some(next) = at.checked_add_signed(by).and_then(|at| stops.get(at)) else { return false };
        self.at = *next;
        true
    }

    /// Whether the key was one for it, before the text gets it.
    fn key(&mut self, ctx: &EventCtx, key: Key, event: &Event) -> bool {
        let (shift, primary) = (event.modifiers.shift, event.modifiers.primary());
        if self.has_names() && !shift && !primary {
            let many = self.names.found.len();
            match key {
                Key::Up => self.names.chosen = (self.names.chosen + many - 1) % many,
                Key::Down => self.names.chosen = (self.names.chosen + 1) % many,
                Key::Enter | Key::KeypadEnter | Key::Tab => self.take_name(self.names.chosen),
                Key::Escape => self.names.is_closed = true,
                _ => return false,
            }
            return true;
        }
        if key == Key::Tab && !primary {
            return self.step(if shift { -1 } else { 1 });
        }
        if self.at == Spot::Text {
            // With Shift it begins a new line.
            if matches!(key, Key::Enter | Key::KeypadEnter) && !shift && !event.modifiers.alt {
                self.send(usize::from(primary));
                return true;
            }
            return false;
        }
        match key {
            Key::Left => self.step(-1),
            Key::Right => self.step(1),
            Key::Enter | Key::KeypadEnter | Key::Space => {
                let at = self.at;
                self.press(ctx, at);
                if !self.stops().contains(&self.at) {
                    self.at = Spot::Text;
                }
                true
            }
            Key::Escape => {
                self.at = Spot::Text;
                true
            }
            _ => false,
        }
    }

    /// Gives an event to the text, and does what comes of it.
    fn to_text(&mut self, ctx: &mut EventCtx, event: &Event) -> bool {
        let area = self.places(&ctx.font, ctx.bounds).text;
        let is_there = self.at == Spot::Text;
        let (said, is_taken) = host(&mut self.text, area, is_there, ctx, |text, ctx| text.event(ctx, event));
        let has_changed = !said.is_empty();
        if has_changed {
            self.written();
        } else if is_taken {
            self.follow_word();
        }
        is_taken || has_changed
    }

    fn moved(&mut self, ctx: &mut EventCtx, point: Vec2) {
        let under = self.spot_at(ctx, point);
        if under != self.under {
            self.under = under;
            ctx.redraw();
        }
    }

    fn pointer(&mut self, ctx: &mut EventCtx, event: &Event, phase: Phase, button: MouseButton, point: Vec2) {
        match phase {
            Phase::Down if button == MouseButton::Left => {
                let Some(spot) = self.spot_at(ctx, point) else { return };
                ctx.focus();
                self.has_keys.set(true);
                match spot {
                    Spot::Text => {
                        self.at = Spot::Text;
                        // The margin around the text belongs to it too.
                        let area = self.places(&ctx.font, ctx.bounds).text;
                        let mut event = event.clone();
                        if let InputEvent::Pointer(pointer) = &mut event.event {
                            pointer.position = point.clamp(area.min(), (area.max() - Vec2::ONE).max(area.min()));
                        }
                        self.to_text(ctx, &event);
                    }
                    Spot::Edge => {
                        self.drag = Some((point.y, self.places(&ctx.font, ctx.bounds).area.height));
                        ctx.capture();
                    }
                    spot => {
                        self.pressed = Some(spot).filter(|spot| !self.is_off(*spot));
                        ctx.capture();
                    }
                }
                ctx.consume();
                ctx.redraw();
            }
            Phase::Up | Phase::Cancel => {
                if self.drag.take().is_some() {
                    ctx.release();
                    ctx.redraw();
                } else if let Some(pressed) = self.pressed.take() {
                    ctx.release();
                    ctx.redraw();
                    if phase == Phase::Up && self.spot_at(ctx, point) == Some(pressed) {
                        self.press(ctx, pressed);
                    }
                } else {
                    self.to_text(ctx, event);
                    return;
                }
                ctx.consume();
            }
            _ => {
                if let Some((from, high)) = self.drag {
                    self.by_hand = Some((high + from - point.y).clamp(HIGH[0], HIGH[1]));
                    ctx.emit(Action::Changed);
                    ctx.consume();
                    ctx.redraw();
                } else {
                    self.moved(ctx, point);
                    self.to_text(ctx, event);
                }
            }
        }
    }

    fn paint_waiting(&self, ctx: &mut Paint<'_>, place: Rect, at: usize) {
        let (t, font) = (*ctx.theme, ctx.font.clone());
        let c = &mut *ctx.canvas;
        parts::lifted(c, &t, place, t.radius(corner::BUTTON), t.card(), Elevation::Flat);
        let close = Rect::new(place.right() - place.height, place.y, place.height, place.height);
        let mut room = Rect::new(place.x + space::EDGE, place.y, (close.x - place.x - space::EDGE - space::GAP).max(0.0), place.height);
        let end = parts::word(c, &font, room, &self.has.waits_for, text::SIDE, t.quiet()) + space::GAP;
        room = Rect::new(end, room.y, (room.right() - end).max(0.0), room.height);
        parts::word(c, &font, room, self.has.waiting[at].lines().next().unwrap_or_default(), text::NAME, t.ink());
        parts::button(c, &font, &t, close, parts::Face::icon(Icon::CLOSE), parts::Variant::Ghost, self.state(Spot::TakeBack(at)));
    }

    fn face(&self, spot: Spot) -> (parts::Face<'_>, parts::Variant) {
        match spot {
            Spot::Choice(at) => {
                let is_open = self.open == Some(at);
                let variant = if is_open { parts::Variant::Secondary } else { parts::Variant::Lit };
                (self.has.choices[at].face(), variant)
            }
            Spot::Send(at) => (parts::Face::text(&self.has.sends[at].name), Self::send_variant(at)),
            _ => (parts::Face::icon(Icon::CLOSE), parts::Variant::Ghost),
        }
    }
}

impl Widget for ChatComposer {
    fn access_node(&self, bounds: Rect) -> Option<AccessNode> {
        let places = self.places(&Font::ui(), bounds);
        let mut inside = Vec::with_capacity(places.buttons.len() + 1);
        inside.extend(said_by(&self.text, places.text, &self.has.hint));
        for (place, spot) in places.buttons {
            let (role, said) = match spot {
                Spot::Choice(at) => (Role::ComboBox, &self.has.choices[at]),
                Spot::Send(at) => (Role::Button, &self.has.sends[at]),
                Spot::TakeBack(at) => {
                    let node = AccessNode::new(Role::Button, "Remove from Queue", place);
                    inside.push(node.describing(&*self.has.waiting[at]));
                    continue;
                }
                _ => continue,
            };
            let name = [&*said.beside[0], &*said.name, &*said.beside[1]].into_iter().filter(|said| !said.is_empty()).collect::<Vec<_>>().join(" ");
            let node = AccessNode::new(role, name, place).describing(&*said.tip).disabled(self.is_off(spot));
            let is_open = matches!(spot, Spot::Choice(at) if self.open == Some(at));
            inside.push(node.expanded((role == Role::ComboBox).then_some(is_open)));
        }
        if let Some(area) = self.names_area(&Font::ui(), bounds) {
            let names = self.names.found.iter().enumerate().map(|(at, found)| {
                let node = AccessNode::new(Role::ListBoxOption, &*found.name, self.name_place(area, at));
                node.describing(&*found.says).selected(at == self.names.chosen).placed(at, self.names.found.len())
            });
            inside.push(AccessNode::new(Role::ListBox, self.word(), area).with_children(names));
        }
        Some(AccessNode::new(Role::Group, "", bounds).with_children(inside))
    }

    fn measure(&self, _font: &Font, available: Vec2) -> Vec2 {
        Vec2::new(available.x, self.high(available.x, available.y).min(available.y))
    }

    fn focusable(&self) -> bool {
        true
    }

    fn accepts_text(&self) -> bool {
        true
    }

    fn accepts_scroll(&self) -> bool {
        true
    }

    fn focus_entered(&mut self, reverse: bool) {
        let last = self.stops().last().copied();
        self.at = last.filter(|_| reverse).unwrap_or(Spot::Text);
    }

    fn cursor(&self, bounds: Rect, point: Vec2) -> Option<Cursor> {
        if self.drag.is_some() {
            return Some(Cursor::ResizeVertical);
        }
        match self.own_spot_at(&Font::ui(), bounds, point) {
            Some(Spot::Edge) => Some(Cursor::ResizeVertical),
            Some(Spot::Text) => Some(Cursor::Text),
            Some(_) => Some(Cursor::Pointer),
            None => self.under.map(|_| Cursor::Pointer),
        }
    }

    fn tooltip_at(&self, bounds: Rect, point: Vec2) -> Option<String> {
        let tip = match self.own_spot_at(&Font::ui(), bounds, point)? {
            Spot::Choice(at) => self.has.choices[at].tip.clone(),
            Spot::Send(at) => self.has.sends[at].tip.clone(),
            Spot::TakeBack(_) => "Remove from Queue".to_owned(),
            _ => return None,
        };
        (!tip.is_empty()).then_some(tip)
    }

    fn context_menu_at(&self, bounds: Rect, point: Vec2) -> Vec<ContextMenuEntry> {
        let places = self.places(&Font::ui(), bounds);
        if self.own_spot_at(&Font::ui(), bounds, point) != Some(Spot::Text) {
            return Vec::new();
        }
        let mut entries = self.text.context_menu_at(places.text, places.text.center());
        entries.extend(self.offers.iter().map(|offer| {
            let is_off = offer.id == Self::CLEAR && self.text().is_empty();
            if is_off { offer.clone().with_enabled(false) } else { offer.clone() }
        }));
        entries
    }

    fn on_context_menu_action(&mut self, id: &str, ctx: &mut EventCtx) -> bool {
        let area = self.places(&ctx.font, ctx.bounds).text;
        self.at = Spot::Text;
        if id == Self::CLEAR {
            self.set_text("");
            self.written();
            return true;
        }
        if self.offers.iter().any(|offer| offer.id == id) {
            self.events.push(ChatComposerEvent::Offer(id.to_owned()));
            ctx.emit(Action::Changed);
            return true;
        }
        let mut is_done = false;
        host(&mut self.text, area, true, ctx, |text, ctx| is_done = text.on_context_menu_action(id, ctx));
        self.written();
        is_done
    }

    fn overlay_bounds(&self, bounds: Rect, _viewport: Rect) -> Option<Rect> {
        self.names_area(&Font::ui(), bounds)
    }

    fn paint_overlay(&self, ctx: &mut Paint<'_>) {
        let Some(area) = self.names_area(ctx.font, ctx.bounds) else { return };
        let (t, font) = (*ctx.theme, ctx.font.clone());
        let c = &mut *ctx.canvas;
        parts::popup(c, &t, area);
        for (at, found) in self.names.found.iter().enumerate() {
            let place = self.name_place(area, at);
            parts::row(c, &t, place, at == self.names.chosen, f32::from(self.under == Some(Spot::Name(at))));
            let sign = Rect::new(place.x + space::NEAR, place.y, icon::USUAL, place.height);
            match found.sign {
                ChatSign::File => files::sign(c, &t, sign, &found.name, false),
                ChatSign::Icon(name) => parts::codicon(c, sign, name, icon::USUAL, t.quiet()),
            }
            let x = sign.right() + space::INNER;
            let mut room = Rect::new(x, place.y, place.right() - x - space::GAP, place.height);
            let end = parts::word(c, &font, room, &found.name, text::NAME, t.ink()) + space::GAP + control::DOT;
            room = Rect::new(end, room.y, (room.right() - end).max(0.0), room.height);
            if room.width > height::CHIP {
                parts::word(c, &font, room, &found.says, text::SIDE, t.quiet());
            }
        }
    }

    fn theme_changed(&mut self, theme: &Theme) {
        self.row = theme.rows().line;
        self.text.theme_changed(theme);
    }

    fn scale_changed(&mut self, ui_scale: f32, display_scale: f32) {
        self.text.scale_changed(ui_scale, display_scale);
    }

    fn tick(&mut self, ctx: &mut EventCtx, dt: f32) {
        self.has_keys.set(ctx.focused);
        if !ctx.hovered && self.under.is_some() && self.drag.is_none() {
            self.under = None;
            ctx.redraw();
        }
        if std::mem::take(&mut self.is_new) {
            ctx.redraw();
        }
        let area = self.places(&ctx.font, ctx.bounds).text;
        host(&mut self.text, area, self.at == Spot::Text, ctx, |text, ctx| text.tick(ctx, dt));
    }

    fn event(&mut self, ctx: &mut EventCtx, event: &Event) {
        let before = self.events.len();
        match &event.event {
            InputEvent::MouseMotion(point) => self.pointer(ctx, event, Phase::Move, MouseButton::Left, *point),
            InputEvent::Pointer(pointer) => self.pointer(ctx, event, pointer.phase, pointer.button, pointer.position),
            InputEvent::Focus(has_keyboard) => {
                self.has_keys.set(*has_keyboard);
                if !has_keyboard {
                    (self.pressed, self.drag) = (None, None);
                }
                self.to_text(ctx, event);
                ctx.redraw();
            }
            InputEvent::Key { key, down: true, .. } if ctx.focused => {
                if self.key(ctx, *key, event) || self.to_text(ctx, event) {
                    ctx.consume();
                    ctx.redraw();
                }
            }
            InputEvent::Text(said) if self.at != Spot::Text && said == " " => {}
            InputEvent::Text(_) | InputEvent::Paste(_) | InputEvent::Composition { .. } if ctx.focused => {
                // Whoever types beside the text means the text.
                self.at = Spot::Text;
                self.to_text(ctx, event);
            }
            _ => {
                self.to_text(ctx, event);
            }
        }
        if self.events.len() != before {
            ctx.emit(Action::Changed);
        }
    }

    fn paint(&self, ctx: &mut Paint<'_>) {
        self.has_keys.set(ctx.focused);
        let (t, font) = (*ctx.theme, ctx.font.clone());
        let places = self.places(&font, ctx.bounds);
        for (at, place) in places.waiting.iter().enumerate() {
            self.paint_waiting(ctx, *place, at);
        }
        let (area, round) = (places.area, t.popup_radius(corner::FLOAT));
        let is_writing = ctx.focused && self.at == Spot::Text;
        parts::lifted(ctx.canvas, &t, area, round, t.panel(), Elevation::E1);
        if is_writing {
            parts::ring(ctx.canvas, &t, area.expand(-line::MARK), round);
        }
        if self.under == Some(Spot::Edge) || self.drag.is_some() {
            let mark = Rect::new(area.center().x - icon::USUAL, area.y - line::THIN, icon::USUAL * 2.0, line::MARK);
            ctx.canvas.fill_rect(mark, t.accent);
        }
        let (bounds, has_keys) = (ctx.bounds, ctx.focused);
        (ctx.bounds, ctx.focused) = (places.text, is_writing);
        self.text.paint(ctx);
        (ctx.bounds, ctx.focused) = (bounds, has_keys);
        for (place, spot) in &places.buttons {
            if !matches!(spot, Spot::TakeBack(_)) {
                let (face, variant) = self.face(*spot);
                parts::button(ctx.canvas, &font, &t, *place, face, variant, self.state(*spot));
            }
            if ctx.focus_visible() && self.at == *spot {
                parts::ring(ctx.canvas, &t, *place, t.radius(corner::BUTTON));
            }
        }
        if !self.has.note.is_empty() {
            parts::word(ctx.canvas, &font, places.note, &self.has.note, text::SIDE, t.quiet());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_longest_gives_way_first() {
        let mut widths = [100.0, 40.0, 60.0];
        share(&mut widths, 150.0);
        assert!((widths.iter().sum::<f32>() - 150.0).abs() <= 1.0 && widths[1] == 40.0 && widths[2] <= 60.0, "{widths:?}");
        share(&mut widths, -5.0);
        assert!(widths.iter().all(|wide| *wide <= 0.5));
    }

    fn typed(text: &str) -> ChatComposer {
        let mut composer = ChatComposer::new();
        let looks_up = [('@', false), ('/', true)].map(|(sign, is_first)| ChatLookUp { sign, is_first });
        composer.set(ChatComposing { looks_up: looks_up.to_vec(), sends: vec![ChatButton::default()], ..ChatComposing::default() });
        composer.has_keys.set(true);
        composer.insert(text);
        composer
    }

    fn file(name: &str) -> ChatName {
        ChatName { name: name.to_owned(), puts: format!("@scripts/{name}"), ..ChatName::default() }
    }

    #[test]
    fn a_word_begins_with_its_sign() {
        for (text, word) in [("Look at @pla", "@pla"), ("Zeile\u{a0}@\u{e4}", "@\u{e4}"), ("/comp", "/comp")] {
            assert_eq!(typed(text).word(), word);
        }
        // An address, a folder and a sum are none.
        for none in ["me@home", "a /comp", "/usr/bin", "", "@pla "] {
            assert_eq!(typed(none).word(), "", "{none}");
        }
    }

    #[test]
    fn a_name_takes_the_place_of_the_word() {
        let mut composer = typed("Look at @pla");
        assert_eq!(composer.take_events(), [ChatComposerEvent::LookUp("@pla".to_owned())]);
        composer.set_names("@pl", vec![file("late.hor")]);
        assert!(!composer.has_names(), "an answer to what was typed before");
        composer.set_names("@pla", vec![file("player.hor"), file("plate.hor")]);
        assert!(composer.has_names());
        composer.take_name(1);
        assert_eq!(composer.text(), "Look at @scripts/plate.hor ");
        assert!(!composer.has_names());
        assert_eq!(composer.take_events(), [ChatComposerEvent::LookUp(String::new())]);
    }

    #[test]
    fn a_closed_list_stays_closed_for_its_word() {
        let mut composer = typed("@p");
        composer.set_names("@p", vec![file("player.hor")]);
        composer.names.is_closed = true;
        composer.insert("l");
        composer.set_names("@pl", vec![file("player.hor")]);
        assert!(!composer.has_names());
        composer.insert(" @p");
        composer.set_names("@p", vec![file("player.hor")]);
        assert!(composer.has_names());
    }

    #[test]
    fn it_grows_with_its_text_and_with_what_waits() {
        let high = |composer: &ChatComposer| composer.high(600.0, 900.0);
        assert_eq!(high(&typed("one")), HIGH[0]);
        assert_eq!(high(&typed("one\ntwo\nthree")), HIGH[0] + LINE * 2.0);
        assert_eq!(high(&typed(&"line\n".repeat(80))), HIGH[1]);
        let mut composer = typed("one");
        composer.set(ChatComposing { waiting: vec!["later".to_owned(); 2], ..composer.has().clone() });
        assert_eq!(high(&composer), HIGH[0] + WAITS * 2.0 + space::NEAR);
    }
}
