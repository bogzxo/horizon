//! A list of single lines, each with an icon, a name and what is said of it at the right. Lines can open to others below them.

use std::ops::Range;

use glam::Vec2;
use horizon_core::Rect;
use horizon_graphics::{Canvas, Font};
use horizon_input::{Event, InputEvent, Key, MouseButton, Phase, ScrollUnit};
use horizon_syntax::SyntaxKind;

use crate::look::{Density, Face, Icon, State, Variant, height, icon, line, parts, space, text};
use crate::motion::ScrollEase;
use crate::rich_text::syntax_color;
use crate::theme::Tone;
use crate::{Action, Cursor, EventCtx, Paint, Theme, Widget};

/// How much of the accent lies behind the marked part of a line of code.
const MARKED: f32 = 0.28;

/// One line of a [`LineList`].
#[derive(Clone, Debug, Default)]
pub struct ListLine {
    /// An icon, in the color that the kind has in code. [`SyntaxKind::Name`] is the ink of the name.
    pub sign: Option<(Icon, SyntaxKind)>,
    pub name: String,
    /// At the right, as it is read. Left out where there is no room for it beside the name.
    pub says: Vec<(String, Tone)>,
    /// How far in it stands.
    pub depth: usize,
    /// Whether it opens to the lines below it, and whether it is open. Its arrow, or Left and Right on the keyboard, say
    /// [`Action::Command`] with its number, and whoever owns the list changes the lines.
    pub opens: Option<bool>,
    /// The name of a group, that opens wherever it is pressed and has a line above it.
    pub is_head: bool,
    /// The name is code. It gives way to what stands at the right, and starts where the marked part can be seen.
    pub is_code: bool,
    /// The part of the name with the accent behind it, in bytes.
    pub marked: Range<usize>,
}

impl ListLine {
    /// Where its text begins without the arrow and the icon.
    fn from(&self, place: Rect) -> f32 {
        place.x + space::INNER + self.depth as f32 * space::STEP
    }

    /// Whether a press at `x` is on what opens it.
    fn is_opened_at(&self, place: Rect, x: f32) -> bool {
        self.opens.is_some() && (self.is_head || x < self.from(place) + icon::ARROW + space::TIGHT)
    }
}

/// The part of a long line of code that fits into `room` with its marked part, and where that part is now.
fn near(font: &Font, code: &str, marked: &Range<usize>, room: f32) -> (String, Range<usize>) {
    let whole = || (code.to_owned(), marked.clone());
    let wide = |text: &str| font.measure(text, text::SIDE).x;
    let Some(until) = code.get(..marked.end) else {
        return (code.to_owned(), 0..0);
    };
    if marked.is_empty() || wide(until) <= room {
        return whole();
    }
    // Some of what is before it is kept, so that it can be read.
    let kept = |&(at, _): &(usize, char)| wide(&code[at..marked.end]) <= room * 0.7;
    let from = code.char_indices().find(kept).map_or(marked.start, |(at, _)| at.min(marked.start));
    let more = "\u{2026}";
    let moved = |at: usize| at - from + more.len();
    (format!("{more}{}", &code[from..]), moved(marked.start)..moved(marked.end))
}

/// Lines to choose from, such as the names in a file or what was done last. [`Action::Selected`] has the number of the one
/// that was pressed, and with the keyboard the arrow keys choose and Enter takes one.
pub struct LineList {
    code: Font,
    lines: Vec<ListLine>,
    /// What it says without a line.
    empty: String,
    /// What the line under the pointer has a button for.
    offers: Option<String>,
    chosen: Option<usize>,
    pointer: Option<Vec2>,
    scroll_y: f32,
    scroll_ease: ScrollEase,
    /// Another line is chosen and comes into view with the next tick.
    follows: bool,
    high: f32,
}

impl LineList {
    /// `empty` is what it says without a line.
    pub fn new(empty: impl Into<String>) -> Self {
        Self {
            code: Font::mono(),
            lines: Vec::new(),
            empty: empty.into(),
            offers: None,
            chosen: None,
            pointer: None,
            scroll_y: 0.0,
            scroll_ease: ScrollEase::new(),
            follows: false,
            high: Density::default().row() - line::THIN,
        }
    }

    /// Gives the line under the pointer a button. A press on it is [`Action::Custom`] with the number of the line.
    #[must_use]
    pub fn with_offer(mut self, says: impl Into<String>) -> Self {
        self.offers = Some(says.into());
        self
    }

    /// The font of lines that are code.
    pub fn set_code_font(&mut self, font: Font) {
        self.code = font;
    }

    /// How high it is with all its lines.
    pub fn whole(&self) -> f32 {
        self.lines.len().max(1) as f32 * self.high + space::NEAR
    }

    fn max_scroll(&self, view: f32) -> f32 {
        (self.whole() - view).max(0.0)
    }

    pub fn lines(&self) -> &[ListLine] {
        &self.lines
    }

    pub fn set_lines(&mut self, lines: Vec<ListLine>) {
        self.lines = lines;
        self.chosen = self.chosen.filter(|&at| at < self.lines.len());
    }

    pub fn choose(&mut self, at: Option<usize>) {
        let at = at.filter(|&at| at < self.lines.len());
        self.follows |= at.is_some() && self.chosen != at;
        self.chosen = at;
    }

    pub const fn chosen(&self) -> Option<usize> {
        self.chosen
    }

    /// The line that the one at `at` belongs to.
    fn parent(&self, at: usize) -> Option<usize> {
        let depth = self.lines.get(at)?.depth;
        (0..at).rev().find(|&above| {
            let above = &self.lines[above];
            above.opens.is_some() && above.depth < depth
        })
    }

    /// Chooses the line below or above.
    pub fn step(&mut self, down: bool) {
        self.choose(Some(match self.chosen {
            None => 0,
            Some(at) if down => (at + 1).min(self.lines.len().saturating_sub(1)),
            Some(at) => at.saturating_sub(1),
        }));
    }

    fn at(&self, bounds: Rect, point: Vec2) -> Option<usize> {
        let at = ((point.y - bounds.y + self.scroll_y) / self.high).floor();
        (bounds.contains(point) && at >= 0.0 && (at as usize) < self.lines.len())
            .then_some(at as usize)
    }

    fn place(&self, bounds: Rect, at: usize) -> Rect {
        let y = (bounds.y + at as f32 * self.high - self.scroll_y).round();
        Rect::new(
            bounds.x + space::NEAR,
            y,
            (bounds.width - space::NEAR * 2.0).max(0.0),
            self.high,
        )
    }

    /// Where the button of a line is.
    fn offer(&self, place: Rect) -> Option<Rect> {
        let wide = parts::button_width(
            &Font::ui(),
            Face::text(self.offers.as_ref()?),
            Variant::Secondary,
        );
        Some(Rect::new(
            place.right() - wide - line::MARK,
            place.center().y - height::CHIP * 0.5,
            wide,
            height::CHIP,
        ))
    }

    fn paint_line(
        &self,
        canvas: &mut Canvas,
        font: &Font,
        t: &Theme,
        bounds: Rect,
        at: usize,
        pointer: Option<Vec2>,
    ) {
        let line = &self.lines[at];
        let place = self.place(bounds, at);
        if line.is_head && at > 0 {
            parts::rule(canvas, t, bounds.x, place.y, bounds.width);
        }
        let is_over = pointer.is_some_and(|point| self.at(bounds, point) == Some(at));
        let is_chosen = self.chosen == Some(at);
        parts::row(canvas, t, place, is_chosen, if is_over { 1.0 } else { 0.0 });
        let ink = if is_chosen { t.chosen_ink() } else { t.ink() };
        let mut x = line.from(place);
        if let Some(is_open) = line.opens {
            let arrow = Rect::new(x, place.y, icon::ARROW, place.height);
            parts::fold(canvas, t, arrow, is_open);
            x += icon::ARROW + space::NEAR;
        }
        if let Some((sign, kind)) = line.sign {
            let ink = if kind == SyntaxKind::Name {
                ink
            } else {
                syntax_color(t, kind)
            };
            parts::sign(
                canvas,
                Rect::new(x, place.y, icon::USUAL, place.height),
                sign,
                icon::USUAL,
                ink,
            );
            x += icon::USUAL + space::INNER;
        }
        let mut room = Rect::new(
            x,
            place.y,
            (place.right() - space::INNER - x).max(0.0),
            place.height,
        );
        if let Some(offer) = self.offer(place).filter(|_| is_over) {
            let state = State::over(pointer.is_some_and(|point| offer.contains(point)));
            parts::button(
                canvas,
                font,
                t,
                offer,
                Face::text(self.offers.as_deref().unwrap_or_default()),
                Variant::Secondary,
                state,
            );
            room.width = (offer.x - space::INNER - x).max(0.0);
        } else {
            let wide: f32 = line
                .says
                .iter()
                .map(|(said, _)| font.measure(said, text::SIDE).x + space::TIGHT)
                .sum();
            // A name is worth more than what is said of it. Of a line of code there is mostly enough to see either way.
            if line.is_code
                || font.measure(&line.name, text::NAME).x + space::GAP + wide <= room.width
            {
                for (said, tone) in line.says.iter().rev() {
                    let ink = if is_chosen {
                        t.chosen_ink()
                    } else {
                        t.ink_of(*tone)
                    };
                    room.width = (parts::word_at_end(canvas, font, room, said, text::SIDE, ink)
                        - space::TIGHT
                        - x)
                        .max(0.0);
                }
            }
        }
        if !line.is_code {
            parts::word(canvas, font, room, &line.name, text::NAME, ink);
            return;
        }
        room.width = (room.width - space::TIGHT).max(0.0);
        let (code, marked) = near(&self.code, &line.name, &line.marked, room.width);
        if let (Some(before), Some(name)) = (code.get(..marked.start), code.get(marked)) {
            let wide = |text: &str| self.code.measure(text, text::SIDE).x;
            let from = room.x + wide(before);
            let mark = Rect::new(
                from,
                place.y + space::TIGHT,
                wide(name).min(room.right() - from).max(0.0),
                place.height - space::TIGHT * 2.0,
            );
            canvas.fill_rect(mark, t.accent.with_alpha(MARKED));
        }
        parts::word(canvas, &self.code, room, &code, text::SIDE, ink);
    }
}

impl Widget for LineList {
    fn theme_changed(&mut self, theme: &Theme) {
        self.high = theme.rows().list;
    }

    fn can_autoscroll_at(&self, bounds: Rect, point: Vec2) -> (bool, bool) {
        (
            false,
            bounds.contains(point) && self.max_scroll(bounds.height) > 0.0,
        )
    }

    fn autoscroll_at(&mut self, bounds: Rect, anchor: Vec2, delta_px: Vec2) -> bool {
        if !bounds.contains(anchor) {
            return false;
        }
        self.scroll_ease.stop();
        let before = self.scroll_y;
        self.scroll_y = (before + delta_px.y).clamp(0.0, self.max_scroll(bounds.height));
        self.scroll_y != before
    }

    fn tick(&mut self, ctx: &mut EventCtx, dt: f32) {
        let most = self.max_scroll(ctx.bounds.height);
        if std::mem::take(&mut self.follows)
            && let Some(at) = self.chosen
        {
            let top = at as f32 * self.high;
            let lowest = (top + self.high - ctx.bounds.height).max(0.0);
            let shown = self.scroll_y.clamp(lowest.min(top), top);
            if shown != self.scroll_y {
                self.scroll_ease.stop();
                self.scroll_y = shown;
                ctx.redraw();
            }
        }
        if self.scroll_y > most {
            self.scroll_y = most;
            ctx.redraw();
        }
        if self.scroll_ease.needs_frame() || self.scroll_ease.goal.is_some() {
            self.scroll_ease.clamp(most);
            self.scroll_ease.take_needs_frame();
            let next = self
                .scroll_ease
                .step(self.scroll_y, dt, 1.0)
                .clamp(0.0, most);
            if next != self.scroll_y {
                self.scroll_y = next;
                ctx.redraw();
            }
            if self.scroll_ease.needs_frame() || self.scroll_ease.goal.is_some() {
                ctx.request_smooth();
            }
        }
    }

    fn measure(&self, _font: &Font, available: Vec2) -> Vec2 {
        Vec2::new(available.x.max(120.0), self.whole())
    }

    fn cursor(&self, bounds: Rect, point: Vec2) -> Option<Cursor> {
        self.at(bounds, point).map(|_| Cursor::Pointer)
    }

    fn accepts_scroll(&self) -> bool {
        true
    }

    fn focusable(&self) -> bool {
        true
    }

    fn paint(&self, ctx: &mut Paint<'_>) {
        let bounds = ctx.bounds;
        if self.lines.is_empty() {
            let x = bounds.x + space::EDGE + icon::ARROW + space::NEAR + line::THIN;
            let place = Rect::new(
                x,
                bounds.y,
                (bounds.right() - space::EDGE - x).max(0.0),
                self.high,
            );
            parts::word(
                ctx.canvas,
                ctx.font,
                place,
                &self.empty,
                text::SIDE,
                ctx.theme.quiet(),
            );
            return;
        }
        let first = (self.scroll_y / self.high).floor().max(0.0) as usize;
        let last = (first + (bounds.height / self.high).ceil() as usize + 1).min(self.lines.len());
        let (font, t, pointer) = (ctx.font, ctx.theme, self.pointer.filter(|_| ctx.hovered));
        ctx.canvas.clipped(bounds, |canvas| {
            for at in first..last {
                self.paint_line(canvas, font, t, bounds, at, pointer);
            }
        });
    }

    fn event(&mut self, ctx: &mut EventCtx, event: &Event) {
        match &event.event {
            InputEvent::MouseMotion(point) => {
                if self.pointer != Some(*point) {
                    self.pointer = Some(*point);
                    ctx.redraw();
                }
            }
            InputEvent::Scroll(scroll) if ctx.bounds.contains(event.mouse) => {
                let most = self.max_scroll(ctx.bounds.height);
                if scroll.unit == ScrollUnit::Lines {
                    self.scroll_ease
                        .wheel(self.scroll_y, -scroll.delta.y * 3.0 * self.high, most);
                    ctx.request_smooth();
                } else {
                    self.scroll_y =
                        (self.scroll_y - scroll.pixels(ctx.bounds.size()).y).clamp(0.0, most);
                    self.scroll_ease.stop();
                    ctx.redraw();
                }
                ctx.consume();
            }
            InputEvent::Pointer(pointer)
                if pointer.phase == Phase::Down && pointer.button == MouseButton::Left =>
            {
                let Some(at) = self.at(ctx.bounds, pointer.position) else {
                    return;
                };
                let place = self.place(ctx.bounds, at);
                let offer = self.offer(place);
                if self.lines[at].is_opened_at(place, pointer.position.x) {
                    self.chosen = Some(at);
                    ctx.emit(Action::Command(at as u64));
                } else if offer.is_some_and(|offer| offer.contains(pointer.position)) {
                    ctx.emit(Action::Custom(at.to_string()));
                } else {
                    self.chosen = Some(at);
                    ctx.emit(Action::Selected(at));
                }
                ctx.consume();
                ctx.redraw();
            }
            InputEvent::Key {
                key: key @ (Key::Up | Key::Down),
                down: true,
                ..
            } if ctx.focused => {
                self.step(*key == Key::Down);
                ctx.consume();
                ctx.redraw();
            }
            InputEvent::Key {
                key: Key::Enter | Key::KeypadEnter,
                down: true,
                ..
            } if ctx.focused => {
                if let Some(at) = self.chosen {
                    ctx.emit(if self.lines[at].is_head {
                        Action::Command(at as u64)
                    } else {
                        Action::Selected(at)
                    });
                    ctx.consume();
                }
            }
            InputEvent::Key {
                key: key @ (Key::Left | Key::Right),
                down: true,
                ..
            } if ctx.focused => {
                let Some(at) = self.chosen else { return };
                match (self.lines[at].opens, *key == Key::Right) {
                    (Some(is_open), wanted) if is_open != wanted => {
                        ctx.emit(Action::Command(at as u64));
                    }
                    (Some(_), true) => self.step(true),
                    (_, false) if self.parent(at).is_some() => self.choose(self.parent(at)),
                    _ => return,
                }
                ctx.consume();
                ctx.redraw();
            }
            _ => {}
        }
    }
}
