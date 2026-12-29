//! Cards that tell or ask something: what it is about, a path in full where one is meant, the reason, and what can be done.
//!
//! A question has its answers in a foot of their own, and all of them weigh the same, so that nobody is led to one of them. What
//! only tells something has its one button beside the words. The color of the sign says how serious it is.
//!
//! [`NoticeCard`] is one card, which a program places where it likes. [`NotificationFeed`] is a stack of them in a corner that come,
//! go by themselves and can be pushed away, which a layout calls `compositor.notifications`.
//! [`NoticeBar`] is one line over what it is about.

mod bar;
mod feed;

use std::sync::LazyLock;

use glam::Vec2;
use horizon_core::Rect;
use horizon_graphics::{Canvas, Font};
use horizon_input::{Event, InputEvent, Key, MouseButton, Phase};

pub use bar::NoticeBar;
pub use feed::{NotificationCard, NotificationFeed};

use crate::accessibility::{AccessNode, Role};
use crate::look::parts::{self, Face};
use crate::look::{Icon, State, Variant, control, corner, height, icon, line, space, text};
use crate::theme::{Elevation, Theme, Tone};
use crate::{Action, Cursor, EventCtx, Paint, Widget};

/// [`Action::Custom`] of a press on a choice, with its number behind it, and of the cross.
const PRESSED: &str = "notice.choice:";
const CLOSED: &str = "notice.close";

/// The room above the first line and below the last.
const TOP: f32 = 11.0;
/// The longest reason a card shows, unless it says otherwise.
const LINES: usize = 12;
/// A button beside the words is no wider than this, or it goes into a foot.
const BESIDE: f32 = 150.0;

/// What a press on a card meant.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Pressed {
    Choice(usize),
    Closed,
}

impl Pressed {
    /// What an action of a [`NoticeCard`] says, `None` for one that isn't from a card.
    #[must_use]
    pub fn of(action: &Action) -> Option<Self> {
        let Action::Custom(said) = action else {
            return None;
        };
        if said == CLOSED {
            return Some(Self::Closed);
        }
        said.strip_prefix(PRESSED)?.parse().ok().map(Self::Choice)
    }

    #[must_use]
    pub fn action(self) -> Action {
        Action::Custom(match self {
            Self::Choice(index) => format!("{PRESSED}{index}"),
            Self::Closed => CLOSED.to_owned(),
        })
    }
}

/// The words of a card.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Words {
    pub title: String,
    /// A path in full, in the font of the code. A name alone can be anybody's.
    pub place: String,
    pub reason: String,
}

impl Words {
    /// The first line is what it is about, or the first sentence of one line that has more.
    #[must_use]
    pub fn of(said: &str) -> Self {
        let said = said.trim();
        let sentence = || {
            let ends = said.match_indices(". ").map(|(at, _)| at);
            let next = |at: usize| said[at + 2..].starts_with(char::is_uppercase);
            ends.take_while(|&at| at <= 110)
                .find(|&at| next(at))
                .map(|at| (&said[..at], &said[at + 2..]))
        };
        let (title, reason) = said
            .split_once('\n')
            .or_else(sentence)
            .unwrap_or((said, ""));
        Self {
            title: title.trim_end().to_owned(),
            place: String::new(),
            reason: reason.trim().to_owned(),
        }
    }

    /// All of them, as a list of what was said has them.
    #[must_use]
    pub fn text(&self) -> String {
        let parts = [&self.title, &self.place, &self.reason];
        parts
            .into_iter()
            .filter(|part| !part.is_empty())
            .cloned()
            .collect::<Vec<_>>()
            .join("\n")
    }
}

/// Where everything is on a card of some width.
#[derive(Clone, Debug, Default)]
struct Places {
    title: Vec<String>,
    place: Vec<String>,
    reason: Vec<String>,
    choices: Vec<Rect>,
    cross: Rect,
    /// How far what is under way has come.
    bar: Rect,
    /// The top of the foot, 0 without one.
    foot: f32,
    height: f32,
}

/// What stands on a card.
#[derive(Clone, Copy, Debug)]
struct Shown<'a> {
    words: &'a Words,
    sign: Option<Icon>,
    tone: Tone,
    choices: &'a [String],
    asks: bool,
    has_cross: bool,
    /// The choice that has the keyboard.
    keyboard: Option<usize>,
    /// How much of what is under way is done, `NaN` where nobody knows it.
    progress: Option<f32>,
    /// How many lines of the reason are shown.
    most_lines: usize,
    /// The size of the title, which the rest goes by.
    px: f32,
}

/// What is under the pointer and what it holds.
#[derive(Clone, Copy, Debug, Default)]
struct Touched {
    over: Option<Pressed>,
    down: Option<Pressed>,
    is_over_card: bool,
}

impl Touched {
    fn state(self, what: Pressed) -> State {
        match (self.over == Some(what), self.down == Some(what)) {
            (true, true) => State::Pressed,
            (over, false) => State::over(over && self.down.is_none()),
            _ => State::Rest,
        }
    }
}

fn code_font() -> &'static Font {
    static CODE: LazyLock<Font> = LazyLock::new(Font::mono);
    &CODE
}

fn lines(font: &Font, said: &str, px: f32, room: f32) -> Vec<String> {
    said.lines()
        .flat_map(|line| {
            font.wrap(line, px, room)
                .into_iter()
                .map(|range| line[range].trim_end().to_owned())
        })
        .collect()
}

impl<'a> Shown<'a> {
    /// A size of the table for the size the title has.
    fn sized(self, size: f32) -> f32 {
        if self.px == text::NAME {
            size
        } else {
            (size * self.px / text::NAME).round()
        }
    }

    fn face(self, index: usize) -> Face<'a> {
        let mut face = Face::text(&self.choices[index]).at(self.px);
        if self.keyboard == Some(index) {
            face.keys = "Enter";
        }
        face
    }

    fn words_at(self) -> f32 {
        space::EDGE + self.sized(icon::USUAL) + space::GAP
    }

    fn places(self, font: &Font, width: f32) -> Places {
        let widths: Vec<f32> = (0..self.choices.len())
            .map(|index| parts::button_width(font, self.face(index), Variant::Secondary))
            .collect();
        let (name, side) = (self.px, self.sized(text::SIDE));
        let button = self.sized(height::BUTTON);
        let mut places = Places::default();
        let mut right = width - space::EDGE;
        if self.has_cross {
            let cross = icon::USUAL + space::TIGHT;
            places.cross = Rect::new(width - space::INNER - cross, TOP - 1.0, cross, cross);
            right = places.cross.x - space::NEAR;
        }
        let beside = match widths[..] {
            [wide] if !self.asks && wide <= BESIDE.min(width * 0.5) => Some(wide),
            _ => None,
        };
        if let Some(wide) = beside {
            // The cross stands where the words end, and the button has the corner.
            let corner = width - space::GAP - wide;
            places
                .choices
                .push(Rect::new(corner, space::GAP, wide, button));
            places.cross.x = corner - space::NEAR - places.cross.width;
            places.cross.y = space::GAP + (button - places.cross.height) * 0.5;
            right = if self.has_cross {
                places.cross.x
            } else {
                corner
            } - space::NEAR;
        }
        let room = (right - self.words_at()).max(80.0);
        places.title = lines(parts::bold(), &self.words.title, name, room);
        places.place = lines(code_font(), &self.words.place, side, room);
        places.reason = lines(font, &self.words.reason, side, room);
        if places.reason.len() > self.most_lines {
            places.reason.truncate(self.most_lines);
            places.reason.push("\u{2026}".to_owned());
        }
        let mut y = TOP + places.title.len() as f32 * font.line_height(name);
        for (lines, high) in [
            (&places.place, code_font().line_height(side)),
            (&places.reason, font.line_height(side)),
        ] {
            if !lines.is_empty() {
                y += space::TIGHT + lines.len() as f32 * high;
            }
        }
        if self.progress.is_some() {
            places.bar = Rect::new(self.words_at(), y + space::INNER, room, control::TRACK);
            y = places.bar.bottom();
        }
        y += TOP;
        if beside.is_some() {
            y = y.max(button + space::GAP * 2.0);
        } else if !widths.is_empty() {
            places.foot = y.ceil();
            let placed = button_places(&widths, space::GAP, width - space::GAP);
            let row = button + space::NEAR;
            let foot = self.sized(height::BAR);
            let first = places.foot + (foot - button) * 0.5;
            places.choices = placed
                .iter()
                .map(|&(x, line, wide)| Rect::new(x, first + line as f32 * row, wide, button))
                .collect();
            y = places.foot + foot + placed.last().map_or(0, |&(_, line, _)| line) as f32 * row;
        }
        places.height = y.ceil();
        places
    }

    fn hit(self, places: &Places, point: Vec2) -> Option<Pressed> {
        if self.has_cross && places.cross.contains(point) {
            return Some(Pressed::Closed);
        }
        let choice = |choice: &Rect| choice.contains(point);
        places.choices.iter().position(choice).map(Pressed::Choice)
    }

    /// `beat` is how far the bar of something has gone whose end nobody knows, from 0 to 1.
    fn paint(
        self,
        canvas: &mut Canvas,
        t: &Theme,
        font: &Font,
        area: Rect,
        places: &Places,
        touched: Touched,
        beat: f32,
    ) {
        let at = area.min();
        parts::plate(canvas, t, area);
        if let Some(sign) = self.sign {
            let side = self.sized(icon::USUAL);
            let place = Rect::new(
                at.x + space::EDGE,
                at.y + TOP,
                side,
                font.line_height(self.px),
            );
            parts::sign(canvas, place, sign, side, t.ink_of(self.tone));
        }
        // A title with nothing below it is a sentence, and a whole one in bold is loud.
        let title = if places.reason.is_empty() && places.place.is_empty() {
            font
        } else {
            parts::bold()
        };
        let side = self.sized(text::SIDE);
        let mut y = at.y + TOP;
        for (lines, font, px, ink, gap) in [
            (&places.title, title, self.px, t.ink(), 0.0),
            (&places.place, code_font(), side, t.ink(), space::TIGHT),
            (&places.reason, font, side, t.quiet(), space::TIGHT),
        ] {
            if !lines.is_empty() {
                y += gap;
            }
            for said in lines {
                canvas.text(font, said, Vec2::new(at.x + self.words_at(), y), px, ink);
                y += font.line_height(px);
            }
        }
        if let Some(progress) = self.progress {
            let done = progress.is_finite().then_some(progress);
            parts::progress(canvas, t, places.bar.translate(at), done, beat);
        }
        if places.foot > 0.0 {
            parts::rule(
                canvas,
                t,
                area.x + line::THIN,
                area.y + places.foot,
                area.width - line::THIN * 2.0,
            );
        }
        for (index, choice) in places.choices.iter().enumerate() {
            let choice = choice.translate(at);
            let state = touched.state(Pressed::Choice(index));
            let face = self.face(index);
            parts::button(canvas, font, t, choice, face, Variant::Secondary, state);
            if self.keyboard == Some(index) {
                parts::ring(canvas, t, choice, corner::BUTTON);
            }
        }
        if self.has_cross && (touched.is_over_card || self.asks) {
            let ink = if touched.over == Some(Pressed::Closed) {
                t.ink()
            } else {
                t.quiet()
            };
            let cross = places.cross.translate(at);
            parts::sign(canvas, cross, Icon::CLOSE, icon::USUAL, ink);
        }
    }
}

/// Where the choices of a card go, as x, row and width. One that has no room beside the others starts a row.
fn button_places(widths: &[f32], left: f32, right: f32) -> Vec<(f32, usize, f32)> {
    let (mut x, mut row) = (left, 0);
    let mut places = Vec::with_capacity(widths.len());
    for &width in widths {
        let width = width.min(right - left);
        if x > left && x + width > right {
            (x, row) = (left, row + 1);
        }
        places.push((x, row, width));
        x += width + space::NEAR;
    }
    places
}

/// One card. A press on it is an [`Action`] that [`Pressed::of`] reads.
#[derive(Debug)]
pub struct NoticeCard {
    pub words: Words,
    sign: Icon,
    tone: Tone,
    choices: Vec<String>,
    asks: bool,
    /// Which choice the keyboard is at.
    at: usize,
    has_cross: bool,
    /// Which of the questions that wait it is, such as "1 of 2".
    pub queue: String,
    /// How the keyboard comes here, shown while it is somewhere else.
    pub hint: String,
    /// How much of it is there while it comes and goes, from 0 to 1.
    pub strength: f32,
    /// So many lines of the reason are shown, and an ellipsis for the rest.
    pub most_lines: usize,
    touched: Touched,
}

impl NoticeCard {
    /// One that tells something. It has a cross.
    #[must_use]
    pub fn new(words: Words, sign: Icon, tone: Tone) -> Self {
        Self {
            words,
            sign,
            tone,
            choices: Vec::new(),
            asks: false,
            at: 0,
            has_cross: true,
            queue: String::new(),
            hint: String::new(),
            strength: 1.0,
            most_lines: LINES,
            touched: Touched::default(),
        }
    }

    /// What can be done about it.
    #[must_use]
    pub fn with_choices(mut self, choices: Vec<String>) -> Self {
        self.choices = choices;
        self
    }

    /// It waits for an answer. `careful` is the choice that changes nothing, for a question whose other answer runs something
    /// foreign or can't be taken back. The keyboard begins there, and the card needs no cross.
    #[must_use]
    pub fn that_asks(mut self, careful: Option<usize>) -> Self {
        self.asks = true;
        self.has_cross = careful.is_none();
        self.at = careful.unwrap_or(0);
        self
    }

    fn shown(&self, has_keyboard: bool) -> Shown<'_> {
        Shown {
            words: &self.words,
            sign: Some(self.sign),
            tone: self.tone,
            choices: &self.choices,
            asks: self.asks,
            has_cross: self.has_cross,
            keyboard: has_keyboard.then_some(self.at),
            progress: None,
            most_lines: self.most_lines,
            px: text::NAME,
        }
    }

    /// How high it is at a width.
    #[must_use]
    pub fn height(&self, font: &Font, width: f32, has_keyboard: bool) -> f32 {
        self.shown(has_keyboard).places(font, width).height
    }

    /// What stands at the right of the foot, as far as the choices of its first row leave room for it.
    fn paint_foot(&self, ctx: &mut Paint<'_>, places: &Places) {
        let (area, t, font) = (ctx.bounds, ctx.theme, ctx.font);
        let first = places.choices.first().map_or(0.0, |choice| choice.y);
        let used = places
            .choices
            .iter()
            .filter(|choice| choice.y == first)
            .map(|choice| choice.right())
            .fold(0.0, f32::max);
        let mut room = Rect::new(
            area.x + used + space::GAP,
            area.y + places.foot,
            area.width - used - space::GAP - space::EDGE,
            height::BAR,
        );
        let hint = if self.asks && !ctx.focused {
            &self.hint
        } else {
            ""
        };
        for said in [&self.queue, hint] {
            if !said.is_empty() && font.measure(said, text::SIDE).x <= room.width {
                let from = parts::word_at_end(ctx.canvas, font, room, said, text::SIDE, t.quiet());
                room.width = from - space::EDGE - room.x;
            }
        }
    }
}

impl Widget for NoticeCard {
    fn access_node(&self, bounds: Rect) -> Option<AccessNode> {
        let role = if self.asks {
            Role::AlertDialog
        } else {
            Role::Alert
        };
        let words = &self.words;
        let more = [&words.place, &words.reason, &self.queue];
        let more: Vec<_> = more.into_iter().filter(|said| !said.is_empty()).collect();
        let more: Vec<_> = more.into_iter().map(String::as_str).collect();
        let places = self.shown(false).places(&Font::ui(), bounds.width);
        let choices = self.choices.iter().zip(&places.choices).enumerate();
        let choices = choices.map(|(at, (choice, place))| {
            let place = place.translate(bounds.min());
            AccessNode::new(Role::Button, &**choice, place).selected(self.at == at)
        });
        let cross = places.cross.translate(bounds.min());
        let cross = AccessNode::new(Role::Button, "Close", cross);
        let card = AccessNode::new(role, &*words.title, bounds).describing(more.join(", "));
        Some(
            card.with_children(choices)
                .with_children(self.has_cross.then_some(cross)),
        )
    }

    fn visual_outset(&self) -> f32 {
        Elevation::E2.outset()
    }

    fn measure(&self, font: &Font, available: Vec2) -> Vec2 {
        Vec2::new(available.x, self.height(font, available.x, false))
    }

    fn focusable(&self) -> bool {
        !self.choices.is_empty()
    }

    fn cursor(&self, _bounds: Rect, _point: Vec2) -> Option<Cursor> {
        self.touched.over.map(|_| Cursor::Pointer)
    }

    fn paint(&self, ctx: &mut Paint<'_>) {
        if self.strength <= 0.01 {
            return;
        }
        let shown = self.shown(ctx.focused);
        let places = shown.places(ctx.font, ctx.bounds.width);
        let Paint {
            font,
            theme,
            bounds,
            viewport,
            scale,
            focused,
            hovered,
            pressed,
            enabled,
            ..
        } = *ctx;
        ctx.canvas.with_opacity(self.strength, |canvas| {
            shown.paint(canvas, theme, font, bounds, &places, self.touched, 0.0);
            if places.foot > 0.0 {
                self.paint_foot(
                    &mut Paint {
                        canvas,
                        font,
                        theme,
                        bounds,
                        viewport,
                        scale,
                        focused,
                        hovered,
                        pressed,
                        enabled,
                    },
                    &places,
                );
            }
        });
    }

    fn event(&mut self, ctx: &mut EventCtx, event: &Event) {
        match &event.event {
            InputEvent::Pointer(pointer) => {
                let shown = self.shown(ctx.focused);
                let places = shown.places(&ctx.font, ctx.bounds.width);
                let over = shown.hit(&places, pointer.position - ctx.bounds.min());
                let is_over_card = ctx.bounds.contains(pointer.position);
                let touched = &mut self.touched;
                if (over, is_over_card) != (touched.over, touched.is_over_card) {
                    (touched.over, touched.is_over_card) = (over, is_over_card);
                    ctx.redraw();
                }
                match pointer.phase {
                    Phase::Down if is_over_card => {
                        // The words of a card are nobody's to press, and what is behind it doesn't get the press either.
                        ctx.consume();
                        if pointer.button == MouseButton::Left && over.is_some() {
                            touched.down = over;
                            ctx.capture();
                            ctx.redraw();
                        }
                    }
                    Phase::Up if touched.down.is_some() && pointer.button == MouseButton::Left => {
                        let down = touched.down.take();
                        ctx.release();
                        ctx.redraw();
                        ctx.consume();
                        if let Some(pressed) = down.filter(|_| down == over) {
                            ctx.emit(pressed.action());
                        }
                    }
                    Phase::Cancel if touched.down.take().is_some() => {
                        ctx.release();
                        ctx.redraw();
                    }
                    _ => {}
                }
            }
            InputEvent::Key {
                key, down: true, ..
            } if ctx.focused && !self.choices.is_empty() => {
                let count = self.choices.len();
                let step = match key {
                    Key::Right | Key::Down => 1,
                    Key::Tab if !event.modifiers.shift => 1,
                    Key::Left | Key::Up | Key::Tab => count - 1,
                    Key::Enter | Key::KeypadEnter | Key::Space => {
                        ctx.emit(Pressed::Choice(self.at).action());
                        0
                    }
                    Key::Escape => {
                        ctx.emit(Pressed::Closed.action());
                        0
                    }
                    _ => return,
                };
                self.at = (self.at + step) % count;
                ctx.consume();
                ctx.redraw();
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests;
