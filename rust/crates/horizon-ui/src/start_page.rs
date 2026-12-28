//! What a program shows while nothing is open: what can be done at the left, and at the right what somebody worked on last, a large
//! card for the last one and small ones for those before it.
//!
//! The control knows nothing of the disk or of any settings. The program gives it a [`StartPage`] in which everything that can be
//! pressed has what it does, and gets that back from [`StartView::take`].

mod draw;
mod places;
#[cfg(test)]
mod tests;

use std::cell::{Ref, RefCell};
use std::sync::Arc;

use glam::Vec2;
use horizon_core::Rect;
use horizon_graphics::{Font, Image};
use horizon_input::{Event, InputEvent, Key, Modifiers, MouseButton, Phase};
use horizon_syntax::SyntaxSpan;

use self::places::{Counts, Places};
use crate::accessibility::{AccessNode, Role};
use crate::app_icon::AppIcon;
use crate::look::{Family, Icon};
use crate::{Action, ContextMenuEntry, Cursor, EventCtx, Paint, Widget};

/// What stands at the end of a [`StartLine`].
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum LineEnd {
    #[default]
    Nothing,
    /// The keys that do the same.
    Keys(String),
    /// How it is with it, such as up to date.
    Says(String),
}

/// One thing to do in the column at the left.
#[derive(Clone, Debug, PartialEq)]
pub struct StartLine<D> {
    pub icon: Icon,
    pub name: String,
    pub end: LineEnd,
    pub does: D,
}

impl<D> StartLine<D> {
    pub fn new(icon: Icon, name: impl Into<String>, does: D) -> Self {
        Self { icon, name: name.into(), end: LineEnd::Nothing, does }
    }

    /// The keys that do the same, none if they are empty.
    #[must_use]
    pub fn with_keys(mut self, keys: String) -> Self {
        self.end = if keys.is_empty() { LineEnd::Nothing } else { LineEnd::Keys(keys) };
        self
    }
}

/// How far somebody is with the first steps, and the next one.
#[derive(Clone, Debug, PartialEq)]
pub struct StartSteps<D> {
    pub title: String,
    pub done: usize,
    pub of: usize,
    pub next: String,
    /// What it is good for, while the pointer is on it.
    pub tip: String,
    pub does: D,
    /// The entry of the menu that takes the steps away, and what that does.
    pub hide: Option<(String, D)>,
}

/// Lines of a text with what they are in the syntax.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct CodeExcerpt {
    /// The number of the first one, counted from 0.
    pub first: usize,
    pub lines: Vec<(String, Vec<SyntaxSpan>)>,
    /// The line somebody was at, counted from 0.
    pub line: Option<usize>,
}

/// What a card shows above its words.
#[derive(Clone, Debug)]
pub enum StartArt {
    Sign(Icon, Family),
    Image(Image),
    Code(Arc<CodeExcerpt>),
}

/// Something somebody worked on, or something to begin with.
#[derive(Clone, Debug)]
pub struct StartCard<D> {
    pub name: String,
    /// The line below the name, with more in it on the large card.
    pub says: String,
    pub says_large: String,
    /// What the button of the large card says.
    pub button: String,
    pub art: StartArt,
    /// Such as its whole path, while the pointer is on it.
    pub tip: String,
    pub does: D,
    /// The entry of its menu that takes it out of the list, and what that does. Delete does the same.
    pub forget: Option<(String, D)>,
}

/// Whose page it is.
#[derive(Clone, Debug, Default)]
pub struct StartBrand {
    pub icon: Option<AppIcon>,
    pub name: String,
    /// The end of the name, in the color of the program.
    pub name_end: String,
    pub version: String,
}

/// All that a [`StartView`] shows.
#[derive(Clone, Debug)]
pub struct StartPage<D> {
    pub brand: StartBrand,
    pub things: Vec<StartLine<D>>,
    pub steps: Option<StartSteps<D>>,
    pub more: Vec<StartLine<D>>,
    /// The first one is the large one.
    pub cards: Vec<StartCard<D>>,
    /// How many there are in all, which opens the list of them.
    pub all: Option<StartLine<D>>,
    /// Quiet words below the cards, where there is room.
    pub hint: String,
}

impl<D> Default for StartPage<D> {
    fn default() -> Self {
        Self {
            brand: StartBrand::default(),
            things: Vec::new(),
            steps: None,
            more: Vec::new(),
            cards: Vec::new(),
            all: None,
            hint: String::new(),
        }
    }
}

/// What can be pressed, in the order in which Tab goes through it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Spot {
    Thing(usize),
    Step,
    More(usize),
    Card(usize),
    All,
}

/// Where everything is, for the room and the scroll that it was asked for. Looking for what is under the pointer makes nothing new.
#[derive(Debug, Default)]
struct Laid {
    of: Option<(Rect, f32)>,
    places: Places,
    /// Those that can be pressed and that there is room for.
    shown: Vec<(Spot, Rect)>,
}

/// The entries of its menus.
const HIDE: &str = "start.hide_steps";
const FORGET: &str = "start.forget";

/// Shows a [`StartPage`]. It reports [`Action::Pressed`] when [`take`](Self::take) has something.
pub struct StartView<D> {
    page: StartPage<D>,
    /// The font of the code on the cards.
    code: Font,
    /// The part that has the keyboard while the screen does.
    at: Spot,
    over: Option<Spot>,
    held: Option<Spot>,
    scroll: f32,
    laid: RefCell<Laid>,
    wanted: Vec<D>,
}

impl<D> Default for StartView<D> {
    fn default() -> Self {
        Self {
            page: StartPage::default(),
            code: Font::mono(),
            at: Spot::Card(0),
            over: None,
            held: None,
            scroll: 0.0,
            laid: RefCell::default(),
            wanted: Vec::new(),
        }
    }
}

impl<D: Clone + 'static> StartView<D> {
    pub fn show(&mut self, page: StartPage<D>) {
        self.page = page;
        self.laid.get_mut().of = None;
        let is_there = self.spots().any(|spot| spot == self.at);
        if !is_there {
            self.at = self.first();
        }
    }

    #[must_use]
    pub const fn page(&self) -> &StartPage<D> {
        &self.page
    }

    pub fn set_code_font(&mut self, font: Font) {
        self.code = font;
    }

    /// What was asked for since the last time.
    pub fn take(&mut self) -> Vec<D> {
        std::mem::take(&mut self.wanted)
    }

    fn laid(&self, room: Rect) -> Ref<'_, Laid> {
        let now = Some((room, self.scroll));
        if self.laid.borrow().of != now {
            let page = &self.page;
            let counts = Counts { things: page.things.len(), has_steps: page.steps.is_some(), more: page.more.len(), cards: page.cards.len() };
            let places = Places::of(room, counts, self.scroll);
            let area = |spot: Spot| match spot {
                Spot::Thing(at) => places.things.get(at).copied(),
                Spot::Step => places.steps.map(|steps| steps.next),
                Spot::More(at) => places.more.get(at).copied(),
                Spot::Card(at) => places.cards.get(at).copied(),
                Spot::All => Some(places.foot),
            };
            let shown = self.spots().filter_map(|spot| Some((spot, area(spot)?))).collect();
            *self.laid.borrow_mut() = Laid { of: now, places, shown };
        }
        self.laid.borrow()
    }

    /// Where Enter goes on, the last project if there is one.
    fn first(&self) -> Spot {
        if self.page.cards.is_empty() { Spot::Thing(0) } else { Spot::Card(0) }
    }

    fn spots(&self) -> impl Iterator<Item = Spot> + use<D> {
        let page = &self.page;
        let things = (0..page.things.len()).map(Spot::Thing);
        let more = (0..page.more.len()).map(Spot::More);
        let cards = (0..page.cards.len()).map(Spot::Card);
        let step = page.steps.as_ref().map(|_| Spot::Step);
        let all = page.all.as_ref().filter(|_| !page.cards.is_empty()).map(|_| Spot::All);
        things.chain(step).chain(more).chain(cards).chain(all)
    }

    fn place_of(&self, room: Rect, spot: Spot) -> Option<Rect> {
        self.laid(room).shown.iter().find(|(there, _)| *there == spot).map(|(_, area)| *area)
    }

    fn spot_at(&self, room: Rect, point: Vec2) -> Option<Spot> {
        if !room.contains(point) {
            return None;
        }
        self.laid(room).shown.iter().find(|(_, area)| area.contains(point)).map(|(spot, _)| *spot)
    }

    fn want(&mut self, wanted: Option<D>, ctx: &mut EventCtx) -> bool {
        let is_some = wanted.is_some();
        self.wanted.extend(wanted);
        if is_some {
            ctx.emit(Action::Pressed);
        }
        is_some
    }

    fn press(&mut self, spot: Spot, ctx: &mut EventCtx) {
        let page = &self.page;
        let does = match spot {
            Spot::Thing(at) => page.things.get(at).map(|line| &line.does),
            Spot::Step => page.steps.as_ref().map(|steps| &steps.does),
            Spot::More(at) => page.more.get(at).map(|line| &line.does),
            Spot::Card(at) => page.cards.get(at).map(|card| &card.does),
            Spot::All => page.all.as_ref().map(|line| &line.does),
        };
        self.want(does.cloned(), ctx);
    }

    /// Goes to a part with the keyboard and scrolls no further than it has to, so that all of it can be seen.
    fn go_to(&mut self, spot: Spot, ctx: &mut EventCtx) {
        self.at = spot;
        if let Some(area) = self.place_of(ctx.bounds, spot) {
            let most = self.laid(ctx.bounds).places.overflow;
            let above = (ctx.bounds.y - area.y).max(0.0);
            let below = (area.bottom() - ctx.bounds.bottom()).max(0.0);
            self.scroll = (self.scroll.clamp(0.0, most) + below - above).clamp(0.0, most);
        }
        ctx.redraw();
    }

    /// The part that is next in a direction, seen from the one with the keyboard. What stands more to the side is further away.
    fn beside(&self, room: Rect, key: Key) -> Option<Spot> {
        let from = self.place_of(room, self.at)?;
        let way = match key {
            Key::Up => Vec2::NEG_Y,
            Key::Down => Vec2::Y,
            Key::Left => Vec2::NEG_X,
            Key::Right => Vec2::X,
            _ => return None,
        };
        // The room between two sides that face each other, and how far apart the two are across the direction.
        let far = |to: Rect| {
            let apart = |low: f32, high: f32| low.max(high).max(0.0);
            let across_x = apart(to.x - from.right(), from.x - to.right());
            let across_y = apart(to.y - from.bottom(), from.y - to.bottom());
            let (along, across) = if way.x == 0.0 { (across_y, across_x) } else { (across_x, across_y) };
            let is_ahead = (to.center() - from.center()).dot(way) > 0.0 && (along > 0.0 || across == 0.0);
            is_ahead.then_some(along + across * 4.0)
        };
        let laid = self.laid(room);
        let others = laid.shown.iter().filter(|(spot, _)| *spot != self.at);
        let ahead = others.filter_map(|(spot, area)| Some((*spot, far(*area)?)));
        ahead.min_by(|a, b| a.1.total_cmp(&b.1)).map(|(spot, _)| spot)
    }

    fn key(&mut self, ctx: &mut EventCtx, key: Key, modifiers: Modifiers) -> bool {
        if modifiers.primary() || modifiers.alt {
            return false;
        }
        match key {
            Key::Tab => {
                let next = {
                    let shown = &self.laid(ctx.bounds).shown;
                    let at = shown.iter().position(|(spot, _)| *spot == self.at).unwrap_or(0);
                    let next = if modifiers.shift { at.checked_sub(1) } else { Some(at + 1) };
                    next.and_then(|next| shown.get(next)).map(|(spot, _)| *spot)
                };
                // Behind the last one comes the next part of the window.
                let Some(next) = next else { return false };
                self.go_to(next, ctx);
            }
            Key::Enter | Key::KeypadEnter | Key::Space => self.press(self.at, ctx),
            Key::Home => self.go_to(Spot::Thing(0), ctx),
            Key::Up | Key::Down | Key::Left | Key::Right => {
                if let Some(next) = self.beside(ctx.bounds, key) {
                    self.go_to(next, ctx);
                }
            }
            Key::Delete => match self.at {
                Spot::Card(at) => return self.forget(at, ctx),
                _ => return false,
            },
            _ => return false,
        }
        true
    }

    fn forget(&mut self, card: usize, ctx: &mut EventCtx) -> bool {
        let forget = self.page.cards.get(card).and_then(|card| card.forget.as_ref());
        let forget = forget.map(|(_, does)| does.clone());
        self.want(forget, ctx)
    }

    fn scroll_by(&mut self, room: Rect, by: f32) -> bool {
        let most = self.laid(room).places.overflow;
        let to = (self.scroll.clamp(0.0, most) + by).clamp(0.0, most);
        let is_new = to != self.scroll;
        self.scroll = to;
        is_new
    }

    /// One part as data.
    fn node_of(&self, spot: Spot, area: Rect) -> Option<AccessNode> {
        let page = &self.page;
        let of_line = |line: &StartLine<D>| {
            let node = AccessNode::new(Role::Button, line.name.clone(), area);
            match &line.end {
                LineEnd::Nothing => node,
                LineEnd::Keys(keys) => node.with_keys(keys.clone()),
                LineEnd::Says(says) => node.describing(says.clone()),
            }
        };
        let mut node = match spot {
            Spot::Thing(at) => of_line(page.things.get(at)?),
            Spot::More(at) => of_line(page.more.get(at)?),
            Spot::All => of_line(page.all.as_ref()?),
            Spot::Step => {
                let steps = page.steps.as_ref()?;
                let says = format!("{}, {} of {}", steps.title, steps.done, steps.of);
                let says = if steps.tip.is_empty() { says } else { format!("{says}\n{}", steps.tip) };
                AccessNode::new(Role::Button, steps.next.clone(), area).describing(says)
            }
            Spot::Card(at) => {
                let card = page.cards.get(at)?;
                let says = if at == 0 { &card.says_large } else { &card.says };
                let says = [says.as_str(), &card.tip].into_iter().filter(|part| !part.is_empty()).collect::<Vec<_>>().join("\n");
                AccessNode::new(Role::Button, card.name.clone(), area).describing(says)
            }
        };
        node.is_focused = self.at == spot;
        Some(node)
    }
}

impl<D: Clone + 'static> Widget for StartView<D> {
    fn access_node(&self, bounds: Rect) -> Option<AccessNode> {
        let laid = self.laid(bounds);
        let parts = laid.shown.iter().filter_map(|(spot, area)| self.node_of(*spot, *area));
        let brand = &self.page.brand;
        let page = AccessNode::new(Role::Group, format!("{}{}", brand.name, brand.name_end), bounds);
        Some(page.describing(brand.version.clone()).with_children(parts.collect::<Vec<_>>()))
    }

    fn focusable(&self) -> bool {
        true
    }

    fn wants_tab(&self) -> bool {
        true
    }

    fn focus_entered(&mut self, reverse: bool) {
        let entered = if reverse { self.spots().last() } else { self.spots().next() };
        self.at = entered.unwrap_or(self.at);
    }

    fn accepts_scroll(&self) -> bool {
        true
    }

    fn measure(&self, _font: &Font, available: Vec2) -> Vec2 {
        available
    }

    fn event(&mut self, ctx: &mut EventCtx, event: &Event) {
        match &event.event {
            InputEvent::Pointer(pointer) => {
                let over = self.spot_at(ctx.bounds, pointer.position);
                match pointer.phase {
                    Phase::Down if pointer.button == MouseButton::Left => {
                        self.held = over;
                        // A press beside everything leaves Enter where it was.
                        self.at = over.unwrap_or(self.at);
                        ctx.focus();
                        if over.is_some() {
                            ctx.capture();
                        }
                        ctx.consume();
                    }
                    Phase::Up if self.held.is_some() => {
                        let held = self.held.take();
                        ctx.release();
                        ctx.consume();
                        if held == over
                            && let Some(spot) = held
                        {
                            self.press(spot, ctx);
                        }
                    }
                    Phase::Cancel => self.held = None,
                    _ => {}
                }
                if over != self.over || pointer.phase != Phase::Move {
                    self.over = over;
                    ctx.redraw();
                }
            }
            InputEvent::MouseMotion(point) => {
                let over = self.spot_at(ctx.bounds, *point);
                if over != self.over {
                    self.over = over;
                    ctx.redraw();
                }
            }
            InputEvent::Scroll(scroll) if ctx.bounds.contains(event.mouse) => {
                if self.scroll_by(ctx.bounds, -scroll.pixels(ctx.bounds.size()).y) {
                    self.over = self.spot_at(ctx.bounds, event.mouse);
                    ctx.redraw();
                    ctx.consume();
                }
            }
            InputEvent::Key { key, down: true, .. } if ctx.focused && self.key(ctx, *key, event.modifiers) => {
                ctx.consume();
                ctx.redraw();
            }
            InputEvent::Focus(_) => ctx.redraw(),
            _ => {}
        }
    }

    fn tick(&mut self, ctx: &mut EventCtx, _dt: f32) {
        if !ctx.hovered && self.held.is_none() && self.over.take().is_some() {
            ctx.redraw();
        }
    }

    fn cursor(&self, bounds: Rect, point: Vec2) -> Option<Cursor> {
        self.spot_at(bounds, point).map(|_| Cursor::Pointer)
    }

    fn tooltip_at(&self, bounds: Rect, point: Vec2) -> Option<String> {
        let said = match self.spot_at(bounds, point)? {
            Spot::Card(at) => &self.page.cards.get(at)?.tip,
            Spot::Step => &self.page.steps.as_ref()?.tip,
            _ => return None,
        };
        (!said.is_empty()).then(|| said.clone())
    }

    fn context_menu_at(&self, bounds: Rect, point: Vec2) -> Vec<ContextMenuEntry> {
        let entry = match self.spot_at(bounds, point) {
            Some(Spot::Card(at)) => {
                let forget = self.page.cards.get(at).and_then(|card| card.forget.as_ref());
                forget.map(|(label, _)| ContextMenuEntry::new(&format!("{FORGET}.{at}"), label))
            }
            Some(Spot::Step) => {
                let hide = self.page.steps.as_ref().and_then(|steps| steps.hide.as_ref());
                hide.map(|(label, _)| ContextMenuEntry::new(HIDE, label))
            }
            _ => None,
        };
        entry.into_iter().collect()
    }

    fn on_context_menu_action(&mut self, id: &str, ctx: &mut EventCtx) -> bool {
        if id == HIDE {
            let hide = self.page.steps.as_ref().and_then(|steps| steps.hide.as_ref());
            let hide = hide.map(|(_, does)| does.clone());
            return self.want(hide, ctx);
        }
        let card = id.strip_prefix(FORGET).and_then(|rest| rest.strip_prefix('.')?.parse().ok());
        card.is_some_and(|card| self.forget(card, ctx))
    }

    fn paint(&self, ctx: &mut Paint<'_>) {
        self.draw(ctx);
    }
}
