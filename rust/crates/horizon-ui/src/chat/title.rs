//! The line above a chat: the chats it belongs to as a way back, its name, what is said of it, and buttons at both ends.

use glam::Vec2;
use horizon_core::Rect;
use horizon_graphics::Font;
use horizon_input::{Event, InputEvent, Key, MouseButton, Phase};

use super::{host, said_by};
use crate::accessibility::{AccessNode, Role};
use crate::controls::{Breadcrumbs, Tool, Toolbar};
use crate::look::{Icon, height, icon, line, parts, space, text};
use crate::theme::Tone;
use crate::{Action, Cursor, EventCtx, Paint, Widget};

/// How much of the line the way back takes at most. The name of the chat that is shown counts more.
const WAY: f32 = 0.45;
/// What is said of a chat is left out where only a few letters of it would be there.
const SAID: f32 = height::FOOT;

/// What the person wants.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ChatTitleEvent {
    /// The button with this id was pressed.
    Tool(String),
    /// One of the chats above is to be shown.
    Above(u64),
}

/// The parts that take events, from the left to the right.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Spot {
    Before,
    Way,
    Behind,
}

struct Places {
    before: Rect,
    /// The arrow that leads back to the nearest chat above.
    back: Rect,
    way: Rect,
    /// The name and what is said of the chat.
    name: Rect,
    behind: Rect,
}

/// The line above a chat. It is filled with [`Self::set`] and [`Self::set_tools`], and [`Self::take_events`] says what the
/// person wants. [`Action::Changed`] tells that there is something to take.
///
/// The arrow keys go from the first button to the last one, over the chats above.
#[derive(Clone, Debug, Default)]
pub struct ChatTitle {
    above: Vec<u64>,
    way: Breadcrumbs,
    name: String,
    about: String,
    tone: Tone,
    before: Toolbar,
    behind: Toolbar,
    at: Option<Spot>,
    held: Option<Spot>,
    /// It has another content than when it was painted last.
    is_new: bool,
    events: Vec<ChatTitleEvent>,
}

impl ChatTitle {
    /// How high the line is, with the rule below it.
    pub const HIGH: f32 = height::BAR + space::TIGHT;

    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// The name of the chat, what is said of it, and the chats that it belongs to from the outermost to the nearest.
    pub fn set(&mut self, above: &[(u64, String)], name: &str, about: &str, tone: Tone) {
        let is_same = self.above.len() == above.len()
            && (self.above.iter().zip(self.way.parts()))
                .zip(above)
                .all(|((id, name), above)| *id == above.0 && *name == above.1);
        self.is_new |= !is_same || name != self.name || about != self.about || tone != self.tone;
        if !is_same {
            self.above = above.iter().map(|(id, _)| *id).collect();
            self.way.set(above.iter().map(|(_, name)| name.as_str()));
        }
        name.clone_into(&mut self.name);
        about.clone_into(&mut self.about);
        self.tone = tone;
    }

    /// The buttons at the left and at the right end.
    pub fn set_tools(&mut self, before: Vec<Tool>, behind: Vec<Tool>) {
        self.before.set_tools(before);
        self.behind.set_tools(behind);
        self.is_new = true;
    }

    /// What the person wanted since this was asked last.
    pub fn take_events(&mut self) -> Vec<ChatTitleEvent> {
        std::mem::take(&mut self.events)
    }

    #[must_use]
    pub fn name(&self) -> &str {
        &self.name
    }

    #[must_use]
    pub fn about(&self) -> &str {
        &self.about
    }

    /// The names of the chats above.
    #[must_use]
    pub fn above(&self) -> &[String] {
        self.way.parts()
    }

    /// The buttons from the left to the right.
    pub fn tools(&self) -> impl Iterator<Item = &Tool> {
        self.before.tools().iter().chain(self.behind.tools())
    }

    /// Where a button is while the line has `bounds`, such as for the menu that it opens.
    #[must_use]
    pub fn tool_place(&self, font: &Font, bounds: Rect, id: &str) -> Option<Rect> {
        let places = self.places(font, bounds);
        let before = self.before.place(font, places.before, id);
        before.or_else(|| self.behind.place(font, places.behind, id))
    }

    /// Where the way back is while the line has `bounds`, with the arrow before it. Nothing for a chat that belongs to none.
    #[must_use]
    pub fn way_place(&self, font: &Font, bounds: Rect) -> Option<Rect> {
        let places = self.places(font, bounds);
        let whole = Rect::new(places.back.x, places.way.y, places.way.right() - places.back.x, places.way.height);
        (!self.above.is_empty()).then_some(whole)
    }

    fn places(&self, font: &Font, bounds: Rect) -> Places {
        let row = Rect::new(bounds.x, bounds.y + (bounds.height - height::BUTTON) * 0.5, bounds.width, height::BUTTON);
        let wide = |bar: &Toolbar| if bar.tools().is_empty() { 0.0 } else { bar.measure(font, row.size()).x.ceil() };
        let (before, behind) = (wide(&self.before), wide(&self.behind));
        // Without a button the words begin further in, as the text of the chat does.
        let mut x = bounds.x + if before > 0.0 { space::INNER } else { space::EDGE + space::INNER };
        let before = Rect { x, width: before, ..row };
        if before.width > 0.0 {
            x = before.right() + space::INNER;
        }
        let behind = Rect { x: (bounds.right() - space::EDGE - behind).max(x), width: behind, ..row };
        let right = (behind.x - space::GAP).max(x);
        let line = Rect { y: bounds.y, height: bounds.height - line::THIN, ..bounds };
        let mut back = Rect { x, width: 0.0, ..line };
        let mut way = back;
        if !self.above.is_empty() {
            back.width = icon::ARROW;
            way.x = back.right();
            let most = ((right - way.x) * WAY).max(0.0);
            way.width = self.way.measure(font, line.size()).x.min(most);
            x = way.right() + icon::ARROW + space::TIGHT;
        }
        let name = Rect { x, width: (right - x).max(0.0), ..line };
        Places { before, back, way, name, behind }
    }

    fn spot_at(&self, places: &Places, point: Vec2) -> Option<Spot> {
        if places.before.contains(point) {
            Some(Spot::Before)
        } else if places.behind.contains(point) {
            Some(Spot::Behind)
        } else {
            (places.way.contains(point) || places.back.contains(point)).then_some(Spot::Way)
        }
    }

    fn is_there(&self, spot: Spot) -> bool {
        match spot {
            Spot::Before => self.before.focusable(),
            Spot::Way => !self.above.is_empty(),
            Spot::Behind => self.behind.focusable(),
        }
    }

    /// The part that has the keyboard, the first one there is as long as nobody chose one.
    fn active(&self) -> Option<Spot> {
        let all = [Spot::Behind, Spot::Way, Spot::Before];
        self.at.filter(|at| self.is_there(*at)).or_else(|| all.into_iter().find(|spot| self.is_there(*spot)))
    }

    /// Gives an event to one of the parts and takes what it says.
    fn send(&mut self, spot: Spot, ctx: &mut EventCtx, event: &Event) {
        let places = self.places(&ctx.font, ctx.bounds);
        let holds = self.active() == Some(spot);
        let (said, _) = match spot {
            Spot::Before => host(&mut self.before, places.before, holds, ctx, |part, ctx| part.event(ctx, event)),
            Spot::Way => host(&mut self.way, places.way, holds, ctx, |part, ctx| part.event(ctx, event)),
            Spot::Behind => host(&mut self.behind, places.behind, holds, ctx, |part, ctx| part.event(ctx, event)),
        };
        for action in said {
            match action {
                Action::Custom(id) => self.want(ctx, ChatTitleEvent::Tool(id)),
                Action::Selected(at) => {
                    if let Some(&id) = self.above.get(at) {
                        self.want(ctx, ChatTitleEvent::Above(id));
                    }
                }
                _ => {}
            }
        }
    }

    fn want(&mut self, ctx: &mut EventCtx, event: ChatTitleEvent) {
        self.events.push(event);
        ctx.emit(Action::Changed);
        ctx.redraw();
    }

    /// Goes from one part to the next where the arrow keys have come to the end of it. `false` if it has further to go.
    fn go_over(&mut self, forward: bool) -> bool {
        let Some(at) = self.active() else { return false };
        let is_at_end = match at {
            Spot::Before => self.before.is_at_end(forward),
            Spot::Way => self.way.is_at_end(forward),
            Spot::Behind => self.behind.is_at_end(forward),
        };
        let all = [Spot::Before, Spot::Way, Spot::Behind];
        let next = if forward {
            all.into_iter().skip_while(|spot| *spot != at).skip(1).find(|spot| self.is_there(*spot))
        } else {
            all.into_iter().take_while(|spot| *spot != at).filter(|spot| self.is_there(*spot)).last()
        };
        let Some(next) = next.filter(|_| is_at_end) else { return false };
        self.at = Some(next);
        match next {
            Spot::Before => self.before.go_to_end(!forward),
            Spot::Way => self.way.go_to_end(!forward),
            Spot::Behind => self.behind.go_to_end(!forward),
        }
        true
    }
}

impl Widget for ChatTitle {
    fn access_node(&self, bounds: Rect) -> Option<AccessNode> {
        let places = self.places(&Font::ui(), bounds);
        let bar = |bar: &Toolbar, area: Rect| {
            let is_there = !bar.tools().is_empty();
            is_there.then(|| said_by(bar, area, &self.name)).flatten()
        };
        // Only the whole way has a place, as the names in it are cut where there is no room.
        let above = self.way.parts().iter().map(|name| AccessNode::new(Role::Link, &**name, places.way));
        let title = AccessNode::new(Role::Heading, &*self.name, places.name).describing(&*self.about);
        let parts = bar(&self.before, places.before).into_iter().chain(above).chain([title]).chain(bar(&self.behind, places.behind));
        Some(AccessNode::new(Role::Group, &*self.name, bounds).with_children(parts))
    }

    fn measure(&self, _font: &Font, available: Vec2) -> Vec2 {
        Vec2::new(available.x, Self::HIGH)
    }

    fn focusable(&self) -> bool {
        self.active().is_some()
    }

    /// A press does something, and the keyboard goes there with it.
    fn leaves_focus(&self) -> bool {
        true
    }

    fn focus_entered(&mut self, reverse: bool) {
        self.at = None;
        self.behind.go_to_end(reverse);
    }

    fn cursor(&self, bounds: Rect, point: Vec2) -> Option<Cursor> {
        self.spot_at(&self.places(&Font::ui(), bounds), point).map(|_| Cursor::Pointer)
    }

    fn tooltip_at(&self, bounds: Rect, point: Vec2) -> Option<String> {
        let font = Font::ui();
        let places = self.places(&font, bounds);
        match self.spot_at(&places, point) {
            Some(Spot::Before) => self.before.tooltip_at(places.before, point),
            Some(Spot::Behind) => self.behind.tooltip_at(places.behind, point),
            Some(Spot::Way) => None,
            None => {
                let name = parts::bold().measure(&self.name, text::NAME).x;
                let wide = name + space::GAP + font.measure(&self.about, text::SIDE).x;
                let is_cut = places.name.contains(point) && wide > places.name.width;
                is_cut.then(|| format!("{}\n{}", self.name, self.about).trim_end().to_owned())
            }
        }
    }

    fn tick(&mut self, ctx: &mut EventCtx, _dt: f32) {
        if std::mem::take(&mut self.is_new) {
            ctx.redraw();
        }
    }

    fn event(&mut self, ctx: &mut EventCtx, event: &Event) {
        let all = [Spot::Before, Spot::Way, Spot::Behind];
        match &event.event {
            InputEvent::Pointer(pointer) => {
                let places = self.places(&ctx.font, ctx.bounds);
                let over = self.spot_at(&places, pointer.position);
                match pointer.phase {
                    Phase::Down if pointer.button == MouseButton::Left => {
                        // The arrow is a way of its own to the nearest one.
                        if places.back.contains(pointer.position) {
                            if let Some(&id) = self.above.last() {
                                self.want(ctx, ChatTitleEvent::Above(id));
                            }
                            ctx.consume();
                        } else if let Some(over) = over {
                            self.held = Some(over);
                            self.send(over, ctx, event);
                        }
                    }
                    Phase::Up | Phase::Cancel => {
                        if let Some(held) = self.held.take() {
                            self.send(held, ctx, event);
                        }
                    }
                    _ => {
                        for spot in all {
                            self.send(spot, ctx, event);
                        }
                    }
                }
            }
            InputEvent::MouseMotion(_) => {
                for spot in all {
                    self.send(spot, ctx, event);
                }
            }
            InputEvent::Key { key: key @ (Key::Left | Key::Right), down: true, .. } if ctx.focused && self.go_over(*key == Key::Right) => {
                ctx.consume();
                ctx.redraw();
            }
            InputEvent::Key { .. } if ctx.focused => {
                if let Some(at) = self.active() {
                    self.send(at, ctx, event);
                }
            }
            _ => {}
        }
    }

    fn paint(&self, ctx: &mut Paint<'_>) {
        let (t, places) = (*ctx.theme, self.places(ctx.font, ctx.bounds));
        ctx.canvas.fill_rect(ctx.bounds, t.background);
        parts::rule(ctx.canvas, &t, ctx.bounds.x, ctx.bounds.bottom() - line::THIN, ctx.bounds.width);
        let (focused, active) = (ctx.focused, self.active());
        for (part, area, spot) in [
            (&self.before as &dyn Widget, places.before, Spot::Before),
            (&self.way, places.way, Spot::Way),
            (&self.behind, places.behind, Spot::Behind),
        ] {
            if area.width > 0.0 {
                part.paint(&mut Paint { canvas: &mut *ctx.canvas, bounds: area, focused: focused && active == Some(spot), ..*ctx });
            }
        }
        if !self.above.is_empty() {
            parts::sign(ctx.canvas, places.back, Icon::LEFT, icon::ARROW, t.quiet());
            let between = Rect { x: places.way.right(), width: icon::ARROW, ..places.way };
            parts::sign(ctx.canvas, between, Icon::RIGHT, icon::ARROW, t.quiet());
        }
        let room = places.name;
        let end = parts::word(ctx.canvas, parts::bold(), room, &self.name, text::NAME, t.ink());
        let rest = Rect { x: end + space::GAP, width: (room.right() - end - space::GAP).max(0.0), ..room };
        if rest.width > SAID {
            parts::word(ctx.canvas, ctx.font, rest, &self.about, text::SIDE, t.ink_of(self.tone));
        }
    }
}
