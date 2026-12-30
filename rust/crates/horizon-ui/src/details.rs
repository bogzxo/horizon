//! What there is to know about one thing and what can be done with it, such as an extension with its settings, a language with the
//! tools that it needs, or a device that asks to come in.
//!
//! The program describes it as a [`Page`]: a title, and [`Block`]s below each other. It describes the page again whenever something
//! is different, and what somebody typed, where the keyboard is and how far it was scrolled stay as long as the page has the same id.
//! Nothing here changes a value. [`DetailsEvent`] says what somebody wants, and the next page shows what came of it.
mod access;
mod color;
mod draw;
mod fold;
mod held;
mod place;
#[cfg(test)]
mod tests;

use std::cell::RefCell;
use std::rc::Rc;

use glam::Vec2;
use horizon_core::{Color, Rect};
use horizon_graphics::{Font, Image};
use horizon_input::{Event, InputEvent, Key, MouseButton, Phase, ScrollUnit};
use horizon_syntax::SyntaxSpan;

use crate::accessibility::AccessNode;
use crate::controls::Tool;
use crate::menus::{InnerMenu, MenuAnswer, MenuEntries};
use crate::motion::Glide;
use crate::theme::Tone;
use crate::units::Unit;
use crate::{Action, Cursor, EventCtx, Paint, Theme, Widget};
use color::{Picked, Picking};
use held::Slot;
use place::Laid;

/// How far one turn of the wheel goes.
const WHEEL: f32 = 60.0;

/// A line of code in its colors.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct CodeLine {
    pub text: String,
    pub spans: Vec<SyntaxSpan>,
}

impl CodeLine {
    pub fn new(text: impl Into<String>, spans: Vec<SyntaxSpan>) -> Self {
        Self { text: text.into(), spans }
    }
}

/// What a [`PageRow`] holds.
#[derive(Clone, Debug, Default, PartialEq)]
pub enum Holds {
    #[default]
    Nothing,
    /// Words in a column of their own beside the name, and behind them in quiet code where it is or what it was made from.
    Value {
        says: String,
        /// `None` is the ink of the names.
        tone: Option<Tone>,
        place: String,
    },
    /// The keys that do the same.
    Keys(String),
    Switch(bool),
    Text {
        text: String,
        hint: String,
        is_code: bool,
        is_wrong: bool,
    },
    Number {
        value: f64,
        range: [f64; 2],
        /// How far an arrow goes, 0 leaves it to the control.
        step: f64,
        unit: Unit,
        has_slider: bool,
        is_whole: bool,
    },
    Choice { names: Vec<String>, chosen: usize },
    /// A color, for which a card opens beside the row.
    Color {
        /// Where the card begins, also while there is no color yet.
        color: Color,
        /// What it says in place of a color as long as none is set.
        usual: String,
        /// Whether it can be seen through.
        has_opacity: bool,
        /// Colors to take one of, and what they are.
        offers: Vec<Color>,
        title: String,
    },
    /// A button in the place of a value, such as one that says what is chosen and opens more [below](PageRow::below).
    Button(Tool),
}

/// One line of facts, or one setting.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct PageRow {
    /// What the events call it.
    pub id: String,
    pub name: String,
    /// What it means, in quiet words below the name.
    pub help: String,
    /// The same as a tooltip of the name, for a page where such words have no room.
    pub tip: String,
    /// It differs from what it is by default, which a point before the name says.
    pub is_changed: bool,
    pub holds: Holds,
    /// Buttons at the end of the row.
    pub tools: Vec<Tool>,
    /// What there is to say about it below, in the column of the values.
    pub below: Vec<Block>,
}

impl PageRow {
    pub fn new(id: impl Into<String>, name: impl Into<String>, holds: Holds) -> Self {
        Self { id: id.into(), name: name.into(), holds, ..Self::default() }
    }

    /// A row that says what something is.
    pub fn value(name: impl Into<String>, says: impl Into<String>) -> Self {
        Self::new("", name, Holds::Value { says: says.into(), tone: None, place: String::new() })
    }

    /// The value in a color, such as the amber of something that is missing.
    #[must_use]
    pub fn in_tone(mut self, by: Tone) -> Self {
        if let Holds::Value { tone, .. } = &mut self.holds {
            *tone = Some(by);
        }
        self
    }

    /// Where the value is, in quiet code behind it.
    #[must_use]
    pub fn at(mut self, whereabouts: impl Into<String>) -> Self {
        if let Holds::Value { place, .. } = &mut self.holds {
            *place = whereabouts.into();
        }
        self
    }

    #[must_use]
    pub fn helped(mut self, help: impl Into<String>) -> Self {
        self.help = help.into();
        self
    }

    #[must_use]
    pub fn tipped(mut self, tip: impl Into<String>) -> Self {
        self.tip = tip.into();
        self
    }

    #[must_use]
    pub const fn changed(mut self, is_changed: bool) -> Self {
        self.is_changed = is_changed;
        self
    }

    #[must_use]
    pub fn with_tool(mut self, tool: Tool) -> Self {
        self.tools.push(tool);
        self
    }

    #[must_use]
    pub fn with_below(mut self, below: Vec<Block>) -> Self {
        self.below = below;
        self
    }
}

/// A part of a [`Page`].
#[derive(Clone, Debug, PartialEq)]
pub enum Block {
    /// `None` is the ink of the names, [`Tone::Neutral`] a quiet one.
    Words { says: String, tone: Option<Tone> },
    /// The name of what comes below it, over a line.
    Section { title: String, note: String },
    /// The same for a part that opens and closes, under a line. What is in it comes below it as long as it is open. A press says
    /// [`DetailsEvent::Pressed`] with its id.
    Fold { id: String, title: String, note: String, is_open: bool },
    Row(PageRow),
    /// On a ground of its own, for what somebody has to decide. The path is shown in full.
    Card { title: String, tone: Tone, says: String, path: String, tools: Vec<Tool> },
    Code { lines: Vec<CodeLine>, is_framed: bool },
    /// A line to run, with what can be done with it behind it. All of it can be read.
    Command { text: String, tools: Vec<Tool> },
    /// What a tool said, in quiet code.
    Output(String),
    /// A thumbnail over the whole width.
    Picture(PagePicture),
    /// Pictures that open choices, placed beside each other.
    PictureChoices(Vec<PictureChoice>),
    /// Two columns of compact fields, each row named by a button on its left.
    Fields { title: String, columns: [&'static str; 2], rows: Vec<(Tool, [PageRow; 2])> },
    /// How much of something is done. With `None` nobody knows it.
    Progress { says: String, share: Option<f32> },
    Tools(Vec<Tool>),
}

#[derive(Clone, Debug, PartialEq)]
pub struct PictureChoice {
    pub id: String,
    pub picture: PagePicture,
    pub caption: String,
    pub names: Vec<String>,
    pub chosen: usize,
}

impl Block {
    pub fn words(says: impl Into<String>) -> Self {
        Self::Words { says: says.into(), tone: None }
    }

    pub fn quiet(says: impl Into<String>) -> Self {
        Self::Words { says: says.into(), tone: Some(Tone::Neutral) }
    }

    pub fn section(title: impl Into<String>) -> Self {
        Self::Section { title: title.into(), note: String::new() }
    }

    pub fn noted(title: impl Into<String>, note: impl Into<String>) -> Self {
        Self::Section { title: title.into(), note: note.into() }
    }
}

/// What a [`Details`] shows.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Page {
    /// What it is about. A page with another id begins at its top.
    pub id: String,
    pub title: String,
    /// The title is a name in code.
    pub is_code: bool,
    /// Quiet, below the title.
    pub says: String,
    /// Before the title, such as the mark of a program or of an extension.
    pub image: Option<PageImage>,
    /// Beside the title, at the right.
    pub tools: Vec<Tool>,
    pub blocks: Vec<Block>,
    /// It is in a small card. The names have a column, what they hold has the rest of the width, and there are no lines between them.
    pub is_small: bool,
}

/// An image at the head of a [`Page`], a square with this side.
#[derive(Clone, Debug)]
pub struct PageImage {
    pub image: Image,
    pub side: f32,
}

impl PartialEq for PageImage {
    /// Another image of the same size counts as the same one. The [id](Page::id) of a page says whose it is.
    fn eq(&self, other: &Self) -> bool {
        self.side == other.side && self.image.size() == other.image.size()
    }
}

/// A thumbnail over the whole width of a [`Page`], with two lines of words in its lower corner.
#[derive(Clone, Debug, Default)]
pub struct PagePicture {
    /// `None` while it is still to come, which leaves its place as it is.
    pub image: Option<Image>,
    pub high: f32,
    pub name: String,
    /// The quiet line below the name.
    pub says: String,
}

impl PartialEq for PagePicture {
    fn eq(&self, other: &Self) -> bool {
        let is_same = match (&self.image, &other.image) {
            (Some(own), Some(other)) => own.is_same(other),
            (own, other) => own.is_none() && other.is_none(),
        };
        is_same
            && self.high == other.high
            && (&self.name, &self.says) == (&other.name, &other.says)
    }
}

impl Page {
    pub fn new(id: impl Into<String>, title: impl Into<String>, says: impl Into<String>) -> Self {
        Self { id: id.into(), title: title.into(), says: says.into(), ..Self::default() }
    }
}

/// What somebody wants of a [`Details`]. A row and a button are called by their id.
#[derive(Clone, Debug, PartialEq)]
pub enum DetailsEvent {
    /// A button or a link was pressed.
    Pressed(String),
    /// A switch, with what it shall be.
    Switched(String, bool),
    /// The text of a row is another one, as it is typed.
    Typed(String, String),
    /// Enter was pressed in the field of a row.
    Entered(String),
    /// Somebody typed in the field of a row and the keyboard is elsewhere now, for what counts only when it is all there. A program that
    /// shows a page with another id meanwhile isn't told, it knows what was typed.
    Left(String),
    Number(String, f64),
    Chose(String, usize),
    /// Another color, as it is picked. All of them until the card closes belong together.
    Colored(String, Color),
    /// The card with the colors is closed.
    Picked(String),
}

/// A [`Page`] that is read and used. See the [module](self).
///
/// Tab goes from one control to the next, also those that have to be scrolled into view. [`Action::Changed`] says that
/// [`take_events`](Self::take_events) has something.
pub struct Details {
    page: Page,
    slots: Vec<Slot>,
    laid: RefCell<Option<(f32, Rc<Laid>)>>,
    code: Font,
    theme: Option<Theme>,
    /// The control that has the keyboard, by its number.
    at: Option<usize>,
    /// What was pressed, until it is let go.
    held: Option<usize>,
    pointer: Option<Vec2>,
    /// The names to choose from for a row, and which row.
    menu: Option<(String, InnerMenu<usize>)>,
    /// The colors to choose from for a row.
    picking: Option<Picking>,
    scroll: f32,
    glide: Glide,
    /// The control with the keyboard comes into view with the next frame.
    follows: bool,
    beat: f32,
    events: Vec<DetailsEvent>,
    /// The row somebody types in.
    typing: Option<String>,
}

impl Default for Details {
    fn default() -> Self {
        Self::new()
    }
}

impl Details {
    #[must_use]
    pub fn new() -> Self {
        Self {
            page: Page::default(),
            slots: Vec::new(),
            laid: RefCell::default(),
            code: Font::mono(),
            theme: None,
            at: None,
            held: None,
            pointer: None,
            menu: None,
            picking: None,
            scroll: 0.0,
            glide: Glide::default(),
            follows: false,
            beat: 0.0,
            events: Vec::new(),
            typing: None,
        }
    }

    pub fn set_code_font(&mut self, font: &Font) {
        self.code = font.clone();
        self.laid.take();
    }

    /// Shows a page. True when it is another one than before.
    pub fn show(&mut self, page: Page) -> bool {
        if page == self.page {
            return false;
        }
        if page.id != self.page.id {
            (self.scroll, self.menu, self.held, self.at) = (0.0, None, None, None);
            (self.picking, self.typing) = (None, None);
            // What was typed was for the other one.
            self.slots.clear();
        }
        let key_of = |at: Option<usize>| at.and_then(|at| self.slots.get(at)).map(|slot| slot.key.clone());
        let (kept, held) = (key_of(self.at), key_of(self.held));
        self.page = page;
        self.slots = held::slots(&self.page, std::mem::take(&mut self.slots), self.theme.as_ref());
        let find = |key: Option<String>| self.slots.iter().position(|slot| Some(&slot.key) == key.as_ref());
        (self.at, self.held) = (find(kept), find(held));
        self.laid.take();
        true
    }

    #[must_use]
    pub const fn page(&self) -> &Page {
        &self.page
    }

    pub fn take_events(&mut self) -> Vec<DetailsEvent> {
        std::mem::take(&mut self.events)
    }

    /// Whether a list or a card is open that has the pointer and the keyboard to itself.
    #[must_use]
    pub const fn has_menu(&self) -> bool {
        self.menu.is_some() || self.picking.is_some()
    }

    /// Where a button or the control of a row is, by its id, for what a program shows beside it.
    #[must_use]
    pub fn place_of(&self, bounds: Rect, id: &str) -> Option<Rect> {
        let laid = self.laid(bounds.width);
        self.slots.iter().zip(&laid.slots).find_map(|(slot, area)| {
            let area = self.on_screen(bounds, *area);
            slot.place_of(area, id)
        })
    }

    /// How high it is with all of the page in it, in this width.
    #[must_use]
    pub fn height(&self, width: f32) -> f32 {
        self.laid(width).high
    }

    fn laid(&self, width: f32) -> Rc<Laid> {
        let mut laid = self.laid.borrow_mut();
        if let Some((of, laid)) = &*laid
            && *of == width
        {
            return Rc::clone(laid);
        }
        let new = Rc::new(place::lay(&self.page, &self.slots, &self.code, width));
        *laid = Some((width, Rc::clone(&new)));
        new
    }

    fn most(&self, bounds: Rect) -> f32 {
        (self.laid(bounds.width).high - bounds.height).max(0.0)
    }

    /// A place of the page where it is now.
    fn on_screen(&self, bounds: Rect, area: Rect) -> Rect {
        area.translate(bounds.min() - Vec2::new(0.0, self.scroll))
    }

    fn slot_at(&self, bounds: Rect, point: Vec2) -> Option<usize> {
        let laid = self.laid(bounds.width);
        let is_there = |area: &Rect| self.on_screen(bounds, *area).contains(point);
        laid.slots.iter().position(is_there).filter(|_| bounds.contains(point))
    }

    /// The next control that can have the keyboard, `None` is out of the page.
    fn next(&self, is_back: bool) -> Option<usize> {
        let can = |at: &usize| self.slots[*at].widget().focusable();
        let many = self.slots.len();
        match (self.at, is_back) {
            (None, false) => (0..many).find(can),
            (None, true) => (0..many).rev().find(can),
            (Some(at), false) => (at + 1..many).find(can),
            (Some(at), true) => (0..at.min(many)).rev().find(can),
        }
    }

    fn go(&mut self, at: usize, is_back: bool) {
        self.at = Some(at);
        self.follows = true;
        self.slots[at].widget_mut().focus_entered(is_back);
    }

    /// Takes the keyboard to the next control for Tab, or the one before. False when it leaves the page.
    pub fn step(&mut self, is_back: bool) -> bool {
        match self.next(is_back) {
            Some(at) => {
                self.go(at, is_back);
                true
            }
            None => false,
        }
    }

    /// Takes the keyboard to the control of a row or to a button, by its id. False when the page has none that can have it.
    pub fn go_to(&mut self, id: &str) -> bool {
        let is_it = |slot: &Slot| slot.is_for(id) && slot.widget().focusable();
        let Some(at) = self.slots.iter().position(is_it) else { return false };
        self.go(at, false);
        true
    }

    /// Says it when the keyboard went out of the field that somebody types in.
    fn note_who_left(&mut self, ctx: &mut EventCtx) {
        let is_in = |row: &String| ctx.focused && self.at.and_then(|at| self.slots.get(at)).is_some_and(|slot| slot.is_for(row));
        if let Some(row) = self.typing.take_if(|row| !is_in(row)) {
            self.events.push(DetailsEvent::Left(row));
            ctx.emit(Action::Changed);
        }
    }

    /// Gives an event to the controls that `wants` names, and notes what came of it.
    fn run(&mut self, ctx: &mut EventCtx, wants: impl Fn(usize) -> bool, mut each: impl FnMut(&mut dyn Widget, &mut EventCtx)) {
        let laid = self.laid(ctx.bounds.width);
        let mut opens = None;
        for at in 0..self.slots.len() {
            if !wants(at) {
                continue;
            }
            let area = self.on_screen(ctx.bounds, laid.slots[at]);
            let mut child = ctx.nested(area);
            child.focused = ctx.focused && self.at == Some(at);
            child.pressed = self.held == Some(at);
            let is_over = self.pointer.is_some_and(|point| area.contains(point) && ctx.bounds.contains(point));
            child.hovered = ctx.hovered && is_over;
            let slot = &mut self.slots[at];
            child.font = if slot.is_code { self.code.clone() } else { Font::ui() };
            each(slot.widget_mut(), &mut child);
            let actions = child.take_actions();
            ctx.absorb(child);
            for action in actions {
                match slot.said(&action) {
                    Some(held::Said::Event(event)) => {
                        if let DetailsEvent::Typed(row, _) = &event {
                            self.typing = Some(row.clone());
                        }
                        self.events.push(event);
                    }
                    Some(held::Said::Opens { row, names, chosen }) => opens = Some((area, row, names, chosen)),
                    Some(held::Said::Picks { row, holds }) => {
                        self.picking = Picking::open(row, &holds, area);
                        ctx.redraw();
                    }
                    None => {}
                }
            }
        }
        if let Some((area, row, names, chosen)) = opens {
            let mut entries = MenuEntries::new();
            for (at, name) in names.into_iter().enumerate() {
                entries.add(name, at).checked = at == chosen;
            }
            self.menu = InnerMenu::open_at(entries, Vec2::new(area.x, area.bottom())).map(|menu| (row, menu));
            ctx.redraw();
        }
    }

    /// Gives the card with the colors an event. False when there is none.
    fn picking_takes(&mut self, ctx: &mut EventCtx, event: &Event) -> bool {
        let Some(picking) = &mut self.picking else { return false };
        let Picked { color, is_done } = picking.event(ctx, event);
        if let Some(color) = color {
            self.events.push(DetailsEvent::Colored(picking.row.clone(), color));
        }
        if is_done && let Some(picking) = self.picking.take() {
            self.events.push(DetailsEvent::Picked(picking.row));
            ctx.redraw();
        }
        true
    }

    /// Gives an open list an event. False when the page goes on with it.
    fn menu_takes(&mut self, ctx: &mut EventCtx, event: &Event) -> bool {
        let Some((row, menu)) = &mut self.menu else { return false };
        let answer = menu.event(ctx, event);
        if matches!(answer, MenuAnswer::Open) {
            return true;
        }
        if let MenuAnswer::Picked(at) = answer {
            self.events.push(DetailsEvent::Chose(std::mem::take(row), at));
        }
        self.menu = None;
        ctx.redraw();
        !matches!(answer, MenuAnswer::Passed)
    }

    fn key(&mut self, ctx: &mut EventCtx, event: &Event, key: Key) {
        let page = (ctx.bounds.height - WHEEL).max(WHEEL);
        match key {
            Key::Tab if !event.modifiers.primary() && !event.modifiers.alt => {
                if self.step(event.modifiers.shift) {
                    ctx.consume();
                    ctx.redraw();
                }
                return;
            }
            _ => {}
        }
        let mut is_taken = false;
        if let Some(at) = self.at {
            let consumed = ctx.consumed();
            self.run(ctx, |other| other == at, |widget, child| {
                widget.event(child, event);
                is_taken = child.consumed();
            });
            is_taken |= ctx.consumed() && !consumed;
        }
        let is_plain = !event.modifiers.primary() && !event.modifiers.alt;
        if is_taken || !is_plain {
            return;
        }
        // What the control has no use for moves the page.
        let most = self.most(ctx.bounds);
        let by = match key {
            Key::Up => -WHEEL,
            Key::Down => WHEEL,
            Key::PageUp => -page,
            Key::PageDown => page,
            _ => return,
        };
        if self.glide.wheel(self.scroll, by, most) {
            ctx.request_smooth();
            ctx.consume();
        }
    }

    fn press(&mut self, ctx: &mut EventCtx, point: Vec2, button: MouseButton, event: &Event) {
        let at = self.slot_at(ctx.bounds, point);
        if button == MouseButton::Left {
            ctx.focus();
            ctx.consume();
            self.held = at;
            if let Some(at) = at.filter(|at| self.slots[*at].widget().focusable()) {
                self.at = Some(at);
            }
            ctx.redraw();
        }
        if at.is_some() {
            self.run(ctx, |other| Some(other) == at, |widget, child| widget.event(child, event));
        }
    }

    fn follow(&mut self, bounds: Rect) {
        let laid = self.laid(bounds.width);
        let Some(area) = self.at.and_then(|at| laid.slots.get(at)) else { return };
        let most = self.most(bounds);
        let room = crate::look::space::APART;
        let lowest = area.bottom() + room - bounds.height;
        self.scroll = self.scroll.min(area.y - room).max(lowest).clamp(0.0, most);
    }
}

impl Widget for Details {
    fn access_node(&self, bounds: Rect) -> Option<AccessNode> {
        Some(self.said_aloud(bounds))
    }

    fn theme_changed(&mut self, theme: &Theme) {
        self.theme = Some(theme.clone());
        self.slots.iter_mut().for_each(|slot| slot.widget_mut().theme_changed(theme));
        self.laid.take();
    }

    fn measure(&self, _font: &Font, available: Vec2) -> Vec2 {
        available
    }

    fn paint(&self, ctx: &mut Paint<'_>) {
        self.draw(ctx);
    }

    fn focusable(&self) -> bool {
        self.slots.iter().any(|slot| slot.widget().focusable())
    }

    fn focus_entered(&mut self, reverse: bool) {
        self.at = None;
        self.step(reverse);
    }

    fn wants_tab(&self) -> bool {
        true
    }

    fn accepts_text(&self) -> bool {
        if let Some(picking) = &self.picking {
            return picking.accepts_text();
        }
        self.at.and_then(|at| self.slots.get(at)).is_some_and(|slot| slot.widget().accepts_text())
    }

    fn accepts_scroll(&self) -> bool {
        true
    }

    fn cursor(&self, bounds: Rect, point: Vec2) -> Option<Cursor> {
        if let Some(picking) = &self.picking {
            return picking.cursor(point);
        }
        let at = self.held.or_else(|| self.slot_at(bounds, point))?;
        let area = self.on_screen(bounds, self.laid(bounds.width).slots[at]);
        self.slots[at].cursor(area, point)
    }

    fn tooltip_at(&self, bounds: Rect, point: Vec2) -> Option<String> {
        if let Some(picking) = &self.picking {
            return picking.tooltip_at(point);
        }
        let laid = self.laid(bounds.width);
        let Some(at) = self.slot_at(bounds, point) else {
            let is_there = |(area, _): &&(Rect, String)| self.on_screen(bounds, *area).contains(point);
            return laid.tips.iter().find(is_there).filter(|_| bounds.contains(point)).map(|(_, tip)| tip.clone());
        };
        let area = self.on_screen(bounds, laid.slots[at]);
        self.slots[at].tooltip_at(area, point)
    }

    fn overlay_bounds(&self, _bounds: Rect, viewport: Rect) -> Option<Rect> {
        match &self.picking {
            Some(picking) => Some(picking.card(viewport)),
            None => self.menu.as_ref()?.1.bounds(viewport),
        }
    }

    fn paint_overlay(&self, ctx: &mut Paint<'_>) {
        if let Some(picking) = &self.picking {
            picking.paint(ctx);
        } else if let Some((_, menu)) = &self.menu {
            menu.paint(ctx);
        }
    }

    fn tick(&mut self, ctx: &mut EventCtx, dt: f32) {
        let was = self.scroll;
        if !ctx.hovered {
            self.pointer = None;
        }
        if std::mem::take(&mut self.follows) {
            self.follow(ctx.bounds);
        }
        let most = self.most(ctx.bounds);
        self.scroll = self.scroll.clamp(0.0, most);
        if self.glide.step(&mut self.scroll, most, dt) {
            ctx.request_smooth();
        }
        if self.scroll != was {
            ctx.redraw();
        }
        self.run(ctx, |_| true, |widget, child| widget.tick(child, dt));
        if let Some((_, menu)) = &mut self.menu {
            menu.tick(ctx, dt);
        }
        if let Some(picking) = &mut self.picking {
            picking.tick(ctx, dt);
        }
        if self.laid(ctx.bounds.width).is_busy {
            self.beat = (self.beat + dt * 0.6).fract();
            ctx.redraw();
        }
        self.note_who_left(ctx);
    }

    fn event(&mut self, ctx: &mut EventCtx, event: &Event) {
        let before = self.events.len();
        if !self.picking_takes(ctx, event) && !self.menu_takes(ctx, event) {
            self.take(ctx, event);
        }
        if self.events.len() > before {
            ctx.emit(Action::Changed);
            ctx.redraw();
        }
    }
}

impl Details {
    fn take(&mut self, ctx: &mut EventCtx, event: &Event) {
        match &event.event {
            InputEvent::MouseMotion(point) => self.moved(ctx, *point, event),
            InputEvent::Pointer(pointer) => match pointer.phase {
                Phase::Move => self.moved(ctx, pointer.position, event),
                Phase::Down if ctx.bounds.contains(pointer.position) => self.press(ctx, pointer.position, pointer.button, event),
                Phase::Up | Phase::Cancel => {
                    let to = self.held.or_else(|| self.slot_at(ctx.bounds, pointer.position));
                    self.run(ctx, |at| Some(at) == to, |widget, child| widget.event(child, event));
                    self.held = None;
                }
                Phase::Down => {}
            },
            InputEvent::Scroll(scroll) => {
                let most = self.most(ctx.bounds);
                if scroll.unit == ScrollUnit::Lines {
                    if self.glide.wheel(self.scroll, -scroll.delta.y * WHEEL, most) {
                        ctx.request_smooth();
                        ctx.consume();
                    }
                } else {
                    let was = self.scroll;
                    self.scroll = (was - scroll.pixels(ctx.bounds.size()).y).clamp(0.0, most);
                    if self.scroll != was {
                        ctx.consume();
                        ctx.redraw();
                    }
                }
            }
            InputEvent::Focus(_) => self.run(ctx, |_| true, |widget, child| widget.event(child, event)),
            InputEvent::Key { key, down: true, .. } if ctx.focused => self.key(ctx, event, *key),
            _ if ctx.focused => {
                let to = self.at;
                self.run(ctx, |at| Some(at) == to, |widget, child| widget.event(child, event));
            }
            _ => {}
        }
    }

    fn moved(&mut self, ctx: &mut EventCtx, point: Vec2, event: &Event) {
        self.pointer = Some(point);
        let held = self.held;
        self.run(ctx, |at| held.is_none_or(|held| held == at), |widget, child| widget.event(child, event));
    }
}
