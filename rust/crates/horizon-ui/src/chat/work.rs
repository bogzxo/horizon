//! What others do for a chat, as cards: who it is, the task, the answer or what goes on now, and what it took.

use std::cell::RefCell;

use glam::Vec2;
use horizon_core::Rect;
use horizon_graphics::{Canvas, Font};
use horizon_input::{Event, InputEvent, Key, MouseButton, Phase, ScrollUnit};

use super::{host, said_by};
use crate::accessibility::{AccessNode, Role};
use crate::controls::{Tool, Toolbar};
use crate::look::{Ink, State, control, height, line, parts, space, text};
use crate::motion::ScrollEase;
use crate::theme::Tone;
use crate::{Action, Cursor, EventCtx, Paint, Theme, Widget};

/// How high the line above the cards is.
const HEAD: f32 = height::FOOT - space::TIGHT;
/// A line of text in a card.
const LINE: f32 = 20.0;
/// The first line of a card, with its name.
const NAME: f32 = 22.0;
/// The room above and below what a card says.
const PAD: f32 = 11.0;
/// How many lines of a task and of an answer a card has at most. The chat itself has all of it.
const TASK: usize = 2;
const SAYS: usize = 3;
/// How wide the bar is that shows how far the cards are scrolled.
const BAR: f32 = 6.0;

/// Somebody who works for a chat.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ChatCard {
    pub id: u64,
    /// How many others stand between it and the chat.
    pub depth: usize,
    pub name: String,
    /// How it stands, as a dot in a color that is filled or only a ring.
    pub dot: (Tone, bool),
    /// At the right of the name, such as with what it works and for how long.
    pub when: String,
    /// What it was asked for, in a few quiet lines.
    pub task: String,
    /// What it answered or does now, and how that is meant.
    pub says: String,
    pub tone: Tone,
    /// Below it, such as what it took and the files it changed.
    pub notes: Vec<(String, Ink)>,
}

/// Cards that belong together. One without a name has no line above it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ChatCards {
    pub name: String,
    pub cards: Vec<ChatCard>,
}

/// What the person wants.
#[derive(Clone, Debug, PartialEq)]
pub enum ChatWorkEvent {
    /// This one is to be shown.
    Open(u64),
    /// The button with this id was pressed.
    Tool(String),
    /// The person asks for what can be done with this one, at this place. The owner has the menu.
    Menu(u64, Vec2),
}

/// What stands below each other.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Block {
    /// The name of a group.
    Head(usize),
    /// A card, with its group and its place there.
    Card(usize, usize),
    /// A rule between the cards and what comes after them.
    Rule,
    /// The words below everything.
    Foot,
}

/// A card or something else, broken into lines for one width.
#[derive(Clone, Debug)]
struct Laid {
    block: Block,
    top: f32,
    high: f32,
    task: Vec<String>,
    says: Vec<String>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Spot {
    Tools,
    #[default]
    Cards,
}

/// The cards of those who work for a chat, with a line above them for all together. It is filled with [`Self::set`], and
/// [`Self::take_events`] says what the person wants. [`Action::Changed`] tells that there is something to take.
#[derive(Default)]
pub struct ChatWork {
    says: String,
    tools: Toolbar,
    groups: Vec<ChatCards>,
    foot: String,
    /// The one that is shown beside the cards.
    shown: Option<u64>,
    chosen: Option<u64>,
    under: Option<u64>,
    at: Spot,
    holds_tools: bool,
    scroll: f32,
    ease: ScrollEase,
    follows: bool,
    /// What is laid out, with the width it is for.
    laid: RefCell<(f32, Vec<Laid>)>,
    /// It has another content than when it was painted last.
    is_new: bool,
    events: Vec<ChatWorkEvent>,
}

impl ChatWork {
    #[must_use]
    pub fn new() -> Self {
        Self { ease: ScrollEase::new(), ..Self::default() }
    }

    /// The line above the cards with its buttons. Without words and buttons it isn't there.
    pub fn set_head(&mut self, says: &str, tools: Vec<Tool>) {
        says.clone_into(&mut self.says);
        self.tools.set_tools(tools);
        self.is_new = true;
    }

    /// The cards, which of them is shown beside them, and the words below all of them.
    pub fn set(&mut self, groups: Vec<ChatCards>, shown: Option<u64>, foot: &str) {
        if shown != self.shown {
            self.is_new = true;
            self.shown = shown;
            self.chosen = shown;
            self.follows = shown.is_some();
        }
        if groups == self.groups && foot == self.foot {
            return;
        }
        self.is_new = true;
        self.groups = groups;
        foot.clone_into(&mut self.foot);
        self.laid.get_mut().1.clear();
        let is_there = |id: &u64| self.ids().any(|there| there == *id);
        (self.chosen, self.under) = (self.chosen.filter(is_there), self.under.filter(is_there));
    }

    /// What the person wanted since this was asked last.
    pub fn take_events(&mut self) -> Vec<ChatWorkEvent> {
        std::mem::take(&mut self.events)
    }

    #[must_use]
    pub fn groups(&self) -> &[ChatCards] {
        &self.groups
    }

    /// What the line above the cards says, and what stands below them.
    #[must_use]
    pub fn words(&self) -> [&str; 2] {
        [&self.says, &self.foot]
    }

    pub fn tools(&self) -> &[Tool] {
        self.tools.tools()
    }

    /// Where a card is while the whole has `bounds`.
    #[must_use]
    pub fn place(&self, font: &Font, bounds: Rect, id: u64) -> Option<Rect> {
        let body = self.places(font, bounds).1;
        self.lay(font, body.width);
        let laid = self.laid.borrow();
        let at = laid.1.iter().find(|at| self.card(at.block).is_some_and(|card| card.id == id))?;
        Some(self.place_of(body, at))
    }

    /// Where a button of the line above the cards is.
    #[must_use]
    pub fn tool_place(&self, font: &Font, bounds: Rect, id: &str) -> Option<Rect> {
        self.tools.place(font, self.places(font, bounds).0, id)
    }

    fn ids(&self) -> impl Iterator<Item = u64> {
        self.groups.iter().flat_map(|group| &group.cards).map(|card| card.id)
    }

    fn card(&self, block: Block) -> Option<&ChatCard> {
        match block {
            Block::Card(group, at) => self.groups.get(group)?.cards.get(at),
            _ => None,
        }
    }

    fn place_of(&self, body: Rect, at: &Laid) -> Rect {
        Rect::new(body.x, (body.y + at.top - self.scroll).round(), body.width, at.high)
    }

    /// Where the buttons and the cards are.
    fn places(&self, font: &Font, bounds: Rect) -> (Rect, Rect) {
        let has_head = !self.says.is_empty() || !self.tools.tools().is_empty();
        let head = if has_head { HEAD.min(bounds.height) } else { 0.0 };
        let wide = if self.tools.tools().is_empty() { 0.0 } else { self.tools.measure(font, bounds.size()).x.ceil() };
        let x = (bounds.right() - space::EDGE - wide).max(bounds.x);
        let tools = Rect::new(x, bounds.y + (head - height::BUTTON) * 0.5, wide, if has_head { height::BUTTON } else { 0.0 });
        let body = Rect::new(bounds.x, bounds.y + head, bounds.width, (bounds.height - head).max(0.0));
        (tools, body)
    }

    /// Where the words of a card begin, and how wide they can be.
    fn room(card: &ChatCard, place: Rect) -> Rect {
        let x = place.x + space::EDGE + card.depth as f32 * space::STEP + control::POINT * 2.0 + space::GAP - line::THIN;
        Rect { x, width: (place.right() - space::EDGE - x).max(1.0), ..place }
    }

    /// Breaks everything into lines for this width, unless that is done.
    fn lay(&self, font: &Font, width: f32) {
        let mut laid = self.laid.borrow_mut();
        if laid.0 == width && !laid.1.is_empty() {
            return;
        }
        let (mut all, mut top) = (Vec::new(), 0.0);
        let mut put = |block: Block, high: f32, [task, says]: [Vec<String>; 2]| {
            all.push(Laid { block, top, high, task, says });
            top += high;
        };
        let nothing = || [Vec::new(), Vec::new()];
        for (group, cards) in self.groups.iter().enumerate().filter(|(_, group)| !group.cards.is_empty()) {
            if !cards.name.is_empty() {
                put(Block::Head(group), height::HEAD, nothing());
            }
            for (at, card) in cards.cards.iter().enumerate() {
                let room = Self::room(card, Rect::new(0.0, 0.0, width, 0.0)).width;
                // The breaks of a text would leave a few words alone in their lines here.
                let flat = |said: &str| said.split_whitespace().take(200).collect::<Vec<_>>().join(" ");
                let lines = |said: &str, most| if said.trim().is_empty() { Vec::new() } else { parts::wrap_some(font, &flat(said), text::NAME, room, most) };
                let (task, says) = (lines(&card.task, TASK), lines(&card.says, SAYS));
                let notes = if card.notes.is_empty() { 0.0 } else { space::TIGHT + LINE };
                let high = PAD * 2.0 + NAME + (task.len() + says.len()) as f32 * LINE + notes;
                put(Block::Card(group, at), high, [task, says]);
            }
            put(Block::Rule, line::THIN, nothing());
        }
        if !self.foot.is_empty() {
            let lines = parts::wrap(font, &self.foot, text::SIDE, (width - space::EDGE * 2.0).max(1.0));
            put(Block::Foot, space::EDGE * 2.0 + lines.len() as f32 * height::BADGE, [Vec::new(), lines]);
        }
        *laid = (width, all);
    }

    /// How far the cards can be scrolled.
    fn most(&self, font: &Font, body: Rect) -> f32 {
        self.lay(font, body.width);
        let whole = self.laid.borrow().1.last().map_or(0.0, |last| last.top + last.high);
        (whole - body.height).max(0.0)
    }

    fn at(&self, font: &Font, body: Rect, point: Vec2) -> Option<u64> {
        if !body.contains(point) {
            return None;
        }
        self.lay(font, body.width);
        let laid = self.laid.borrow();
        let at = laid.1.iter().find(|at| self.place_of(body, at).contains(point))?;
        self.card(at.block).map(|card| card.id)
    }

    fn want(&mut self, ctx: &mut EventCtx, event: ChatWorkEvent) {
        self.events.push(event);
        ctx.emit(Action::Changed);
        ctx.redraw();
    }

    fn send_to_tools(&mut self, ctx: &mut EventCtx, event: &Event) {
        let area = self.places(&ctx.font, ctx.bounds).0;
        let holds = self.at == Spot::Tools;
        let (said, _) = host(&mut self.tools, area, holds, ctx, |part, ctx| part.event(ctx, event));
        for action in said {
            if let Action::Custom(id) = action {
                self.want(ctx, ChatWorkEvent::Tool(id));
            }
        }
    }

    /// The next card, or the buttons above the first one.
    fn step(&mut self, by: isize) {
        let all: Vec<u64> = self.ids().collect();
        let at = self.chosen.and_then(|chosen| all.iter().position(|id| *id == chosen));
        match (self.at, at) {
            (Spot::Tools, _) => {
                if by > 0 {
                    self.at = Spot::Cards;
                    self.chosen = all.first().copied();
                }
            }
            (Spot::Cards, Some(0)) if by < 0 && self.tools.focusable() => self.at = Spot::Tools,
            (Spot::Cards, at) => {
                let next = at.map_or(0, |at| at.saturating_add_signed(by).min(all.len().saturating_sub(1)));
                self.chosen = all.get(next).copied();
            }
        }
        self.follows = true;
    }

    fn key(&mut self, ctx: &mut EventCtx, event: &Event, key: Key) -> bool {
        match key {
            Key::Down => self.step(1),
            Key::Up => self.step(-1),
            _ if self.at == Spot::Tools => {
                self.send_to_tools(ctx, event);
                return false;
            }
            Key::Home | Key::End => {
                self.chosen = if key == Key::Home { self.ids().next() } else { self.ids().last() };
                self.follows = true;
            }
            Key::Enter | Key::KeypadEnter => {
                let Some(id) = self.chosen else { return false };
                self.want(ctx, ChatWorkEvent::Open(id));
            }
            _ if key == Key::Menu || key == Key::F10 && event.modifiers.shift => {
                let Some(id) = self.chosen else { return false };
                let Some(place) = self.place(&ctx.font, ctx.bounds, id) else { return false };
                let bottom = place.bottom().clamp(ctx.bounds.y, ctx.bounds.bottom());
                self.want(ctx, ChatWorkEvent::Menu(id, Vec2::new(place.x + place.width * 0.3, bottom)));
            }
            _ => return false,
        }
        true
    }

    fn paint_card(&self, canvas: &mut Canvas, font: &Font, t: &Theme, at: &Laid, card: &ChatCard, place: Rect, has_keys: bool, is_over: bool) {
        if self.shown == Some(card.id) {
            canvas.fill_rect(place, t.chosen());
        } else if is_over {
            canvas.fill_rect(place, t.card());
        }
        if has_keys {
            parts::ring(canvas, t, place.expand(-line::MARK), 0.0);
        }
        let room = Self::room(card, place);
        let mut row = Rect { y: place.y + PAD, height: NAME, ..room };
        let (tone, is_filled) = card.dot;
        let middle = Vec2::new(room.x - space::GAP + line::THIN - control::POINT, row.center().y);
        parts::point(canvas, middle, t.ink_of(tone), is_filled);
        // The name counts more than what stands beside it.
        let name = font.measure(&card.name, text::NAME).x.min(row.width * 0.7);
        let beside = Rect { x: row.x + name + space::GAP, width: (row.width - name - space::GAP).max(0.0), ..row };
        let end = parts::word_at_end(canvas, font, beside, &card.when, text::SIDE, t.quiet());
        parts::word(canvas, font, Rect { width: (end - space::GAP - row.x).max(name), ..row }, &card.name, text::NAME, t.ink());
        row = Rect { y: row.bottom(), height: LINE, ..row };
        // The width was measured for these lines, and what is a little wider by rounding isn't cut.
        let whole = |row: Rect| Rect { width: row.width + line::THIN, ..row };
        for said in &at.task {
            parts::word(canvas, font, whole(row), said, text::NAME, t.quiet());
            row.y += LINE;
        }
        for said in &at.says {
            let ink = if card.tone == Tone::Neutral { t.ink() } else { t.ink_of(card.tone) };
            parts::word(canvas, font, whole(row), said, text::NAME, ink);
            row.y += LINE;
        }
        row.y += space::TIGHT;
        for (said, ink) in &card.notes {
            let end = parts::word(canvas, font, row, said, text::SIDE, t.ink_by(*ink));
            let x = end + space::EDGE;
            row = Rect { x, width: (row.right() - x).max(0.0), ..row };
        }
    }
}

impl Widget for ChatWork {
    fn access_node(&self, bounds: Rect) -> Option<AccessNode> {
        let font = Font::ui();
        let (tools, body) = self.places(&font, bounds);
        self.lay(&font, body.width);
        let all = self.ids().count();
        let laid = self.laid.borrow();
        let mut nth = 0;
        let parts = laid.1.iter().filter_map(|at| {
            let place = self.place_of(body, at);
            match at.block {
                Block::Card(..) => {
                    let card = self.card(at.block)?;
                    let notes = card.notes.iter().map(|(said, _)| said.as_str());
                    let rest = [card.task.as_str(), card.when.as_str()].into_iter().chain(notes).filter(|said| !said.is_empty());
                    let node = AccessNode::new(Role::ListBoxOption, &*card.name, place)
                        .with_value(&*card.says)
                        .describing(rest.collect::<Vec<_>>().join(", "))
                        .selected(self.chosen.or(self.shown) == Some(card.id))
                        .at_level(card.depth)
                        .placed(nth, all);
                    nth += 1;
                    Some(node)
                }
                Block::Head(group) => Some(AccessNode::new(Role::Heading, &*self.groups[group].name, place)),
                Block::Foot => Some(AccessNode::new(Role::Label, &*self.foot, place)),
                Block::Rule => None,
            }
        });
        let cards = AccessNode::new(Role::ListBox, &*self.says, body).with_children(parts);
        let bar = if self.tools.tools().is_empty() { None } else { said_by(&self.tools, tools, &self.says) };
        Some(AccessNode::new(Role::Group, &*self.says, bounds).with_children(bar.into_iter().chain([cards])))
    }

    fn measure(&self, _font: &Font, available: Vec2) -> Vec2 {
        available
    }

    fn focusable(&self) -> bool {
        self.ids().next().is_some() || self.tools.focusable()
    }

    fn accepts_scroll(&self) -> bool {
        true
    }

    fn scale_changed(&mut self, _ui_scale: f32, _display_scale: f32) {
        self.laid.get_mut().1.clear();
    }

    fn theme_changed(&mut self, _theme: &Theme) {
        self.laid.get_mut().1.clear();
    }

    fn can_autoscroll_at(&self, bounds: Rect, point: Vec2) -> (bool, bool) {
        let font = Font::ui();
        let body = self.places(&font, bounds).1;
        (false, body.contains(point) && self.most(&font, body) > 0.0)
    }

    fn autoscroll_at(&mut self, bounds: Rect, anchor: Vec2, delta_px: Vec2) -> bool {
        let font = Font::ui();
        let body = self.places(&font, bounds).1;
        if !body.contains(anchor) {
            return false;
        }
        self.ease.stop();
        let before = self.scroll;
        self.scroll = (before + delta_px.y).clamp(0.0, self.most(&font, body));
        self.scroll != before
    }

    fn cursor(&self, bounds: Rect, point: Vec2) -> Option<Cursor> {
        let font = Font::ui();
        let (tools, body) = self.places(&font, bounds);
        (tools.contains(point) || self.at(&font, body, point).is_some()).then_some(Cursor::Pointer)
    }

    fn tooltip_at(&self, bounds: Rect, point: Vec2) -> Option<String> {
        let (tools, _) = self.places(&Font::ui(), bounds);
        tools.contains(point).then(|| self.tools.tooltip_at(tools, point)).flatten()
    }

    fn tick(&mut self, ctx: &mut EventCtx, dt: f32) {
        let body = self.places(&ctx.font, ctx.bounds).1;
        let most = self.most(&ctx.font, body);
        if std::mem::take(&mut self.follows)
            && let Some(place) = self.chosen.and_then(|id| self.place(&ctx.font, ctx.bounds, id))
        {
            let top = place.y - body.y + self.scroll;
            let shown = self.scroll.clamp((top + place.height - body.height).max(0.0).min(top), top);
            if shown != self.scroll {
                self.ease.stop();
                self.scroll = shown;
                ctx.redraw();
            }
        }
        if self.scroll > most {
            self.scroll = most;
            ctx.redraw();
        }
        if std::mem::take(&mut self.is_new) {
            ctx.redraw();
        }
        if self.ease.needs_frame() {
            self.ease.clamp(most);
            self.ease.take_needs_frame();
            let next = self.ease.step(self.scroll, dt, 1.0).clamp(0.0, most);
            if next != self.scroll {
                self.scroll = next;
                ctx.redraw();
            }
            if self.ease.needs_frame() {
                ctx.request_smooth();
            }
        }
    }

    fn event(&mut self, ctx: &mut EventCtx, event: &Event) {
        let (tools, body) = self.places(&ctx.font, ctx.bounds);
        match &event.event {
            InputEvent::Pointer(pointer) => {
                let id = self.at(&ctx.font, body, pointer.position);
                match (pointer.phase, pointer.button) {
                    (Phase::Down, MouseButton::Left) if tools.contains(pointer.position) => {
                        self.holds_tools = true;
                        self.send_to_tools(ctx, event);
                    }
                    (Phase::Down, MouseButton::Left | MouseButton::Right) if body.contains(pointer.position) => {
                        ctx.focus();
                        ctx.consume();
                        self.at = Spot::Cards;
                        let Some(id) = id else { return };
                        self.chosen = Some(id);
                        let wants = if pointer.button == MouseButton::Left { ChatWorkEvent::Open(id) } else { ChatWorkEvent::Menu(id, pointer.position) };
                        self.want(ctx, wants);
                    }
                    (Phase::Move, _) => {
                        if self.under != id {
                            self.under = id;
                            ctx.redraw();
                        }
                        self.send_to_tools(ctx, event);
                    }
                    (Phase::Up | Phase::Cancel, _) if std::mem::take(&mut self.holds_tools) => self.send_to_tools(ctx, event),
                    _ => {}
                }
            }
            InputEvent::MouseMotion(point) => {
                let id = self.at(&ctx.font, body, *point);
                if self.under != id {
                    self.under = id;
                    ctx.redraw();
                }
                self.send_to_tools(ctx, event);
            }
            InputEvent::Scroll(scroll) if body.contains(event.mouse) => {
                let most = self.most(&ctx.font, body);
                if scroll.unit == ScrollUnit::Lines {
                    self.ease.wheel(self.scroll, -scroll.delta.y * 3.0 * LINE, most);
                    ctx.request_smooth();
                } else {
                    self.scroll = (self.scroll - scroll.pixels(ctx.bounds.size()).y).clamp(0.0, most);
                    self.ease.stop();
                    ctx.redraw();
                }
                ctx.consume();
            }
            InputEvent::Key { key, down: true, .. } if ctx.focused && self.key(ctx, event, *key) => {
                ctx.consume();
                ctx.redraw();
            }
            InputEvent::Focus(_) => ctx.redraw(),
            _ => {}
        }
    }

    fn paint(&self, ctx: &mut Paint<'_>) {
        let (t, font) = (*ctx.theme, ctx.font.clone());
        let (tools, body) = self.places(&font, ctx.bounds);
        if body.y > ctx.bounds.y {
            let head = Rect { height: body.y - ctx.bounds.y, ..ctx.bounds };
            let x = head.x + space::EDGE;
            let room = Rect { x, width: (tools.x - space::GAP - x).max(0.0), ..head };
            parts::word(ctx.canvas, &font, room, &self.says, text::SIDE, t.quiet());
            parts::rule(ctx.canvas, &t, head.x, head.bottom() - line::THIN, head.width);
            let focused = ctx.focused && self.at == Spot::Tools;
            self.tools.paint(&mut Paint { canvas: &mut *ctx.canvas, bounds: tools, focused, ..*ctx });
        }
        let most = self.most(&font, body);
        let has_keys = ctx.focus_visible() && self.at == Spot::Cards;
        let under = self.under.filter(|_| ctx.hovered);
        let laid = self.laid.borrow();
        ctx.canvas.clipped(body, |canvas| {
            for at in &laid.1 {
                let place = self.place_of(body, at);
                if place.bottom() < body.y || place.y > body.bottom() {
                    continue;
                }
                match at.block {
                    Block::Card(..) => {
                        if let Some(card) = self.card(at.block) {
                            let holds = has_keys && self.chosen == Some(card.id);
                            self.paint_card(canvas, &font, &t, at, card, place, holds, under == Some(card.id));
                        }
                    }
                    Block::Head(group) => {
                        let room = Rect { x: place.x + space::EDGE, width: (place.width - space::EDGE * 2.0).max(0.0), ..place };
                        parts::word(canvas, parts::bold(), room, &self.groups[group].name, text::NAME, t.ink());
                    }
                    Block::Rule => parts::rule(canvas, &t, place.x, place.y, place.width),
                    Block::Foot => {
                        for (row, said) in at.says.iter().enumerate() {
                            let y = place.y + space::EDGE + row as f32 * height::BADGE;
                            parts::word(canvas, &font, Rect::new(place.x + space::EDGE, y, place.width - space::EDGE, height::BADGE), said, text::SIDE, t.quiet());
                        }
                    }
                }
            }
        });
        if most > 0.0 && body.height > 0.0 {
            let high = (body.height * body.height / (body.height + most)).max(height::BUTTON).min(body.height);
            let y = body.y + (body.height - high) * (self.scroll / most).clamp(0.0, 1.0);
            let thumb = Rect::new(body.right() - BAR - line::MARK, y, BAR, high);
            parts::scroll(ctx.canvas, &t, thumb, State::Rest);
        }
    }
}
