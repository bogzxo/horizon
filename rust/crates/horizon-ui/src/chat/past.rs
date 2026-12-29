//! What can still be taken back in a chat, or is asked beside it: a button at the top right of what was said, and the list that
//! it opens. Its owner says what the lines are.

use std::cell::Cell;

use glam::Vec2;
use horizon_core::Rect;
use horizon_graphics::Font;
use horizon_input::{Event, InputEvent, Key, MouseButton, Phase};

use super::{host, said_by};
use crate::accessibility::{AccessNode, Role};
use crate::lists::{LineList, LinePart, ListLine};
use crate::look::{State, height, parts, space};
use crate::{Action, Cursor, EventCtx, Paint, Theme, Widget};

/// How wide the list is at most.
const WIDE: f32 = 460.0;
/// The least room in which there is a button.
const LEAST: Vec2 = Vec2::new(160.0, 80.0);

/// What the person did with the list.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ChatPastEvent {
    /// A line was taken.
    Took(usize),
    /// The arrow of a line was pressed.
    Switched(usize),
    /// An icon of a line, counted from the left.
    Tool(usize, usize),
    /// Something was typed over a line, after [`ChatPast::write`].
    Wrote(usize, String),
}

/// A button with a list below it. Without a line there is no button.
pub struct ChatPast {
    says: String,
    many: usize,
    list: LineList,
    is_open: bool,
    /// The list has the keyboard, and not the button.
    in_list: bool,
    is_over: bool,
    is_pressed: bool,
    /// It has another content than when it was painted last.
    is_new: bool,
    places: Cell<[Rect; 2]>,
    events: Vec<ChatPastEvent>,
}

impl Default for ChatPast {
    fn default() -> Self {
        Self::new()
    }
}

impl ChatPast {
    #[must_use]
    pub fn new() -> Self {
        Self {
            says: String::new(),
            many: 0,
            list: LineList::new(""),
            is_open: false,
            in_list: false,
            is_over: false,
            is_pressed: false,
            is_new: true,
            places: Cell::default(),
            events: Vec::new(),
        }
    }

    /// What the button says and what is in the list. `now` says at which place a line of before is, so that what is chosen and
    /// what is typed stay with it.
    pub fn set(&mut self, says: impl Into<String>, lines: Vec<ListLine>, now: impl Fn(usize) -> Option<usize>) {
        (self.says, self.many, self.is_new) = (says.into(), lines.len(), true);
        self.list.change_lines(lines, now);
        if self.is_empty() {
            self.show(false);
        }
    }

    #[must_use]
    pub const fn is_open(&self) -> bool {
        self.is_open
    }

    pub fn show(&mut self, is_open: bool) {
        let is_open = is_open && !self.is_empty();
        self.is_new |= is_open != self.is_open;
        self.is_open = is_open;
        self.in_list &= self.is_open;
        if !self.is_open {
            self.list.end_edit();
        }
    }

    /// Lets the person type over a line, which is empty at first. `hint` is there while nothing is.
    pub fn write(&mut self, at: usize, hint: &str) {
        self.show(true);
        self.list.edit(at, LinePart::Name, "", hint);
        self.in_list = true;
    }

    #[must_use]
    pub const fn is_writing(&self) -> bool {
        self.is_open && self.list.is_editing()
    }

    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.many == 0
    }

    /// What the person did since this was asked last.
    pub fn take_events(&mut self) -> Vec<ChatPastEvent> {
        std::mem::take(&mut self.events)
    }

    /// Whether the button or the open list is at a point.
    #[must_use]
    pub fn covers(&self, point: Vec2) -> bool {
        self.places.get().iter().any(|place| place.contains(point))
    }

    /// The button and the ground of the list, which are empty as long as they aren't shown.
    fn lay(&self, font: &Font, area: Rect) -> [Rect; 2] {
        if self.is_empty() || area.width < LEAST.x || area.height < LEAST.y {
            return [Rect::ZERO; 2];
        }
        let room = area.width - space::EDGE * 2.0;
        let wide = parts::button_width(font, parts::Face::text(&self.says).that_opens(), parts::Variant::Secondary).min(room);
        let button = Rect::new(area.right() - wide - space::EDGE, area.y + space::INNER, wide, height::BUTTON);
        if !self.is_open {
            return [button, Rect::ZERO];
        }
        let y = button.bottom() + space::TIGHT;
        let high = (self.list.whole() + space::INNER * 2.0).min((area.bottom() - space::EDGE - y).max(height::CHIP));
        let wide = WIDE.min(room);
        [button, Rect::new(area.right() - wide - space::EDGE, y, wide, high)]
    }

    fn list_place(&self) -> Rect {
        let [_, ground] = self.places.get();
        if ground.is_empty() { ground } else { ground.expand(-space::INNER) }
    }

    /// Runs the list and keeps what it says. `true` when it took the event.
    fn run(&mut self, ctx: &mut EventCtx, run: impl FnOnce(&mut LineList, &mut EventCtx)) -> bool {
        let place = self.list_place();
        let (said, is_taken) = host(&mut self.list, place, self.in_list, ctx, run);
        for action in said {
            let event = match &action {
                Action::Selected(at) => Some(ChatPastEvent::Took(*at)),
                Action::Command(at) => usize::try_from(*at).ok().map(ChatPastEvent::Switched),
                Action::Submitted(text) => self.list.edited().map(|at| ChatPastEvent::Wrote(at, text.clone())),
                action => LineList::tool(action).map(|(at, tool)| ChatPastEvent::Tool(at, tool)),
            };
            self.events.extend(event);
        }
        is_taken
    }

    fn press(&mut self, is_open: bool, by_key: bool) {
        self.show(is_open);
        self.in_list = self.is_open && by_key;
        if self.in_list && self.list.chosen().is_none() {
            self.list.step(true);
        }
    }

    fn state(&self) -> State {
        match (self.is_over, self.is_pressed) {
            (true, true) => State::Pressed,
            (true, false) => State::Over,
            _ => State::Rest,
        }
    }
}

/// Its room is all of what it lies on, and it has a place only where [`ChatPast::covers`] says so.
impl Widget for ChatPast {
    fn access_node(&self, bounds: Rect) -> Option<AccessNode> {
        let places = self.lay(&Font::ui(), bounds);
        self.places.set(places);
        if places[0].is_empty() {
            return None;
        }
        let button = AccessNode::new(Role::Button, &*self.says, places[0]).expanded(Some(self.is_open));
        let list = self.is_open.then(|| said_by(&self.list, self.list_place(), &self.says)).flatten();
        Some(AccessNode::new(Role::Group, "", bounds).with_children(std::iter::once(button).chain(list).collect::<Vec<_>>()))
    }

    fn measure(&self, _font: &Font, available: Vec2) -> Vec2 {
        available
    }

    fn focusable(&self) -> bool {
        !self.is_empty()
    }

    fn accepts_text(&self) -> bool {
        self.is_writing()
    }

    fn accepts_scroll(&self) -> bool {
        self.is_open
    }

    fn theme_changed(&mut self, theme: &Theme) {
        self.list.theme_changed(theme);
    }

    fn scale_changed(&mut self, ui_scale: f32, display_scale: f32) {
        self.list.scale_changed(ui_scale, display_scale);
    }

    fn cursor(&self, _bounds: Rect, point: Vec2) -> Option<Cursor> {
        let [button, ground] = self.places.get();
        if button.contains(point) {
            return Some(Cursor::Pointer);
        }
        if ground.contains(point) { self.list.cursor(self.list_place(), point) } else { None }
    }

    fn tooltip_at(&self, _bounds: Rect, point: Vec2) -> Option<String> {
        self.list_place().contains(point).then(|| self.list.tooltip_at(self.list_place(), point)).flatten()
    }

    fn tick(&mut self, ctx: &mut EventCtx, dt: f32) {
        self.places.set(self.lay(&ctx.font, ctx.bounds));
        if self.is_open {
            self.run(ctx, |list, ctx| list.tick(ctx, dt));
        }
        if std::mem::take(&mut self.is_new) {
            ctx.redraw();
        }
    }

    fn event(&mut self, ctx: &mut EventCtx, event: &Event) {
        self.places.set(self.lay(&ctx.font, ctx.bounds));
        let [button, ground] = self.places.get();
        if button.is_empty() {
            return;
        }
        match &event.event {
            InputEvent::Pointer(pointer) if pointer.phase == Phase::Down => {
                if button.contains(pointer.position) {
                    if pointer.button == MouseButton::Left {
                        self.is_pressed = true;
                        ctx.capture();
                    }
                    ctx.consume();
                } else if ground.contains(pointer.position) {
                    self.in_list = true;
                    self.run(ctx, |list, ctx| list.event(ctx, event));
                    ctx.consume();
                } else {
                    // A press elsewhere still does what it would.
                    self.show(false);
                }
                ctx.redraw();
            }
            InputEvent::Pointer(pointer) if matches!(pointer.phase, Phase::Up | Phase::Cancel) => {
                if std::mem::take(&mut self.is_pressed) {
                    ctx.release();
                    ctx.consume();
                    ctx.redraw();
                    if pointer.phase == Phase::Up && button.contains(pointer.position) {
                        self.press(!self.is_open, false);
                    }
                } else if self.is_open {
                    self.run(ctx, |list, ctx| list.event(ctx, event));
                }
            }
            InputEvent::MouseMotion(_) | InputEvent::Pointer(_) => {
                let is_over = button.contains(event.mouse);
                if is_over != self.is_over {
                    self.is_over = is_over;
                    ctx.redraw();
                }
                if self.is_open {
                    self.run(ctx, |list, ctx| list.event(ctx, event));
                }
            }
            InputEvent::Scroll(_) if ground.contains(event.mouse) => {
                self.run(ctx, |list, ctx| list.event(ctx, event));
                ctx.consume();
            }
            InputEvent::Key { key, down: true, .. } if ctx.focused => {
                if self.in_list && self.run(ctx, |list, ctx| list.event(ctx, event)) {
                    return;
                }
                match key {
                    Key::Escape if self.is_open => self.press(false, true),
                    Key::Enter | Key::KeypadEnter | Key::Space if !self.in_list => self.press(!self.is_open, true),
                    Key::Down if !self.in_list => self.press(true, true),
                    _ => return,
                }
                ctx.consume();
                ctx.redraw();
            }
            InputEvent::Focus(false) => {
                (self.is_pressed, self.is_over) = (false, false);
                self.run(ctx, |list, ctx| list.event(ctx, event));
                ctx.redraw();
            }
            _ if self.in_list => {
                self.run(ctx, |list, ctx| list.event(ctx, event));
            }
            _ => {}
        }
    }

    fn paint(&self, ctx: &mut Paint<'_>) {
        let (t, font) = (*ctx.theme, ctx.font.clone());
        let places = self.lay(&font, ctx.bounds);
        self.places.set(places);
        let [button, ground] = places;
        if button.is_empty() {
            return;
        }
        let face = parts::Face::text(&self.says).that_opens();
        let variant = if self.is_open { parts::Variant::Lit } else { parts::Variant::Secondary };
        parts::button(ctx.canvas, &font, &t, button, face, variant, self.state());
        if ctx.focus_visible() && !self.in_list {
            parts::ring(ctx.canvas, &t, button, t.radius(crate::look::corner::BUTTON));
        }
        if ground.is_empty() {
            return;
        }
        parts::popup(ctx.canvas, &t, ground);
        let focused = ctx.focused && self.in_list;
        self.list.paint(&mut Paint { canvas: &mut *ctx.canvas, bounds: self.list_place(), focused, ..*ctx });
    }
}
