//! How the lines of a list are drawn.

use std::ops::Range;

use glam::Vec2;
use horizon_core::Rect;
use horizon_graphics::{Canvas, Font};
use horizon_syntax::SyntaxKind;

use super::{LineList, LineSign, ListLine};
use crate::look::{
    Face, Ink, State, Variant, control, corner, height, icon, line, parts, space, text,
};
use crate::theme::{READABLE_CONTRAST, composite, ensure_contrast};
use crate::{Paint, Theme, Widget};

/// How much of the accent lies behind the marked part of a line of code.
const MARKED: f32 = 0.28;
/// How much of its color lies behind a label.
const LABEL: f32 = 0.2;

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
    let from = code
        .char_indices()
        .find(kept)
        .map_or(marked.start, |(at, _)| at.min(marked.start));
    let more = "\u{2026}";
    let moved = |at: usize| at - from + more.len();
    (
        format!("{more}{}", &code[from..]),
        moved(marked.start)..moved(marked.end),
    )
}

/// What every line is drawn with.
struct Drawn<'a> {
    font: &'a Font,
    t: &'a Theme,
    bounds: Rect,
    pointer: Option<Vec2>,
    over: Option<usize>,
    /// Whether the keyboard is here and seen.
    has_keyboard: bool,
}

impl LineList {
    pub(super) fn paint_all(&self, ctx: &mut Paint<'_>) {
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
        let pointer = self.pointer.filter(|_| ctx.hovered);
        let drawn = Drawn {
            font: ctx.font,
            t: ctx.theme,
            bounds,
            pointer,
            over: pointer.and_then(|point| self.at(bounds, point)),
            has_keyboard: ctx.focus_visible(),
        };
        ctx.canvas.clipped(bounds, |canvas| {
            for (at, place) in self.in_sight(bounds) {
                self.paint_line(canvas, &drawn, at, place);
            }
        });
        let Some(place) = self.typed_place(bounds) else {
            return;
        };
        let Some(typed) = &self.typed else { return };
        let is_over = pointer.is_some_and(|point| place.contains(point));
        typed.field.paint(&mut Paint {
            canvas: &mut *ctx.canvas,
            font: &self.code,
            bounds: place,
            hovered: is_over,
            ..*ctx
        });
    }

    fn paint_line(&self, canvas: &mut Canvas, drawn: &Drawn<'_>, at: usize, place: Rect) {
        let (font, t) = (drawn.font, drawn.t);
        let line = &self.lines[at];
        if line.is_head && at > 0 {
            let y = place.y - (self.gap(at) * 0.5).round();
            parts::rule(canvas, t, drawn.bounds.x, y, drawn.bounds.width);
        }
        let is_over = drawn.over == Some(at);
        let is_chosen = self.chosen == Some(at);
        parts::row(canvas, t, place, is_chosen, if is_over { 1.0 } else { 0.0 });
        let ink = match (is_chosen, line.is_quiet) {
            (true, _) => t.chosen_ink(),
            (false, true) => t.quiet(),
            (false, false) => t.ink(),
        };
        let mut x = line.from(place);
        let before = Rect::new(x, place.y, icon::ARROW, place.height);
        if let Some(is_open) = line.opens {
            parts::fold(canvas, t, before, is_open);
        } else if let Some((tone, is_filled)) = line.point {
            let (ink, middle) = (t.ink_of(tone), before.center());
            if is_filled {
                canvas.circle(middle, control::POINT, ink);
            } else {
                let ring = Rect::from_center_size(middle, Vec2::splat(control::POINT * 2.0));
                canvas.stroke_rect(ring, control::POINT, line::CARET, ink);
            }
        }
        if line.has_room() {
            x += icon::ARROW + space::NEAR;
        }
        let area = Rect::new(x, place.y, icon::USUAL, place.height);
        match line.sign {
            Some(LineSign::Icon(sign, by)) => {
                let ink = if by == Ink::Code(SyntaxKind::Name) {
                    ink
                } else {
                    t.ink_by(by)
                };
                parts::sign(canvas, area, sign, icon::USUAL, ink);
            }
            Some(LineSign::File(kind)) => {
                kind.paint(canvas, area, icon::USUAL, kind.color(t));
            }
            None => {}
        }
        let is_lit = self.is_lit(at, drawn.over, drawn.has_keyboard);
        self.paint_labels(canvas, drawn, at, self.behind_sign(place, at, is_lit));
        let mut room = self.words(place, at, is_lit);
        if is_lit {
            self.paint_what_it_does(canvas, drawn, place, at);
        }
        if self.typed.as_ref().is_some_and(|typed| typed.at == at) {
            // What stands behind the field would shine through at its ends.
            let kept = self.typed_place(drawn.bounds).map_or(0.0, |typed| typed.x);
            room.width = (kept - space::TIGHT - room.x).max(0.0);
            parts::word(canvas, font, room, &line.name, text::NAME, ink);
        } else if line.is_code {
            self.paint_said(canvas, drawn, line, &mut room, is_chosen);
            self.paint_code(canvas, t, line, room, ink);
        } else if line.value.is_some() {
            self.paint_value(canvas, drawn, line, room, ink);
        } else {
            // The line under the pointer needs the room for what can be done with it.
            if !is_lit || (line.tools.is_empty() && self.offers.is_none()) {
                self.paint_said(canvas, drawn, line, &mut room, is_chosen);
            }
            let end = parts::word(canvas, font, room, &line.name, text::NAME, ink);
            Self::paint_note(canvas, drawn, line, room, end);
        }
    }

    fn paint_labels(&self, canvas: &mut Canvas, drawn: &Drawn<'_>, at: usize, room: Rect) {
        let t = drawn.t;
        let mut x = room.x;
        for ((said, by), wide) in self.lines[at]
            .labels
            .iter()
            .zip(self.labels(at, room.width))
        {
            let color = t.ink_by(*by).with_alpha(1.0);
            let area = Rect::new(
                x,
                (room.center().y - height::BADGE * 0.5).round(),
                wide,
                height::BADGE,
            );
            let ground = color.with_alpha(LABEL);
            canvas.rounded_rect(area, t.radius(corner::FIELD), ground);
            let ink = ensure_contrast(color, composite(ground, t.panel()), READABLE_CONTRAST);
            parts::word_in_middle(canvas, drawn.font, area, said, text::SMALL, ink);
            x += wide + space::NEAR;
        }
    }

    /// The icons or the button of the line that the pointer or the keyboard is on.
    fn paint_what_it_does(&self, canvas: &mut Canvas, drawn: &Drawn<'_>, place: Rect, at: usize) {
        let state =
            |area: Rect| State::over(drawn.pointer.is_some_and(|point| area.contains(point)));
        let tools = &self.lines[at].tools;
        for (tool, area) in tools.iter().zip(self.tools(place, at)) {
            let face = Face::icon(tool.icon);
            parts::button(
                canvas,
                drawn.font,
                drawn.t,
                area,
                face,
                Variant::Ghost,
                state(area),
            );
        }
        if tools.is_empty()
            && let (Some(says), Some(area)) = (&self.offers, self.offer(place))
        {
            let face = Face::text(says);
            parts::button(
                canvas,
                drawn.font,
                drawn.t,
                area,
                face,
                Variant::Secondary,
                state(area),
            );
        }
    }

    /// What is said of a line at its right end, if there is room for it beside the name.
    fn paint_said(
        &self,
        canvas: &mut Canvas,
        drawn: &Drawn<'_>,
        line: &ListLine,
        room: &mut Rect,
        is_chosen: bool,
    ) {
        let (font, t) = (drawn.font, drawn.t);
        let said = line.says.iter();
        let wide: f32 = said
            .map(|(said, _)| font.measure(said, text::SIDE).x + space::TIGHT)
            .sum();
        // A name is worth more than what is said of it. Of a line of code there is mostly enough to see either way.
        let has_room = line.is_code
            || font.measure(&line.name, text::NAME).x + space::GAP + wide <= room.width;
        for (said, tone) in line.says.iter().rev().filter(|_| has_room) {
            let ink = if is_chosen && *tone == crate::theme::Tone::Neutral {
                t.chosen_ink()
            } else {
                t.ink_of(*tone)
            };
            let from = parts::word_at_end(canvas, font, *room, said, text::SIDE, ink);
            room.width = (from - space::TIGHT - room.x).max(0.0);
        }
    }

    fn paint_note(canvas: &mut Canvas, drawn: &Drawn<'_>, line: &ListLine, room: Rect, end: f32) {
        let x = end + space::GAP;
        if !line.note.is_empty() && x + icon::USUAL < room.right() {
            let place = Rect::new(x, room.y, room.right() - space::TIGHT - x, room.height);
            parts::word(
                canvas,
                drawn.font,
                place,
                &line.note,
                text::SIDE,
                drawn.t.quiet(),
            );
        }
    }

    fn paint_value(
        &self,
        canvas: &mut Canvas,
        drawn: &Drawn<'_>,
        line: &ListLine,
        room: Rect,
        ink: horizon_core::Color,
    ) {
        let Some(value) = &line.value else { return };
        let (font, t) = (drawn.font, drawn.t);
        let [name, wide] = self.shares(font, line, room.width);
        let area = Rect::new(room.x, room.y, name + 0.5, room.height);
        let end = parts::word(canvas, font, area, &line.name, text::NAME, ink);
        let mut area = Rect::new(room.right() - wide, room.y, wide, room.height);
        Self::paint_note(
            canvas,
            drawn,
            line,
            Rect::new(room.x, room.y, area.x - space::TIGHT - room.x, room.height),
            end,
        );
        let now = value.tone.map_or(ink, |tone| t.ink_of(tone));
        let led = value.led();
        if !led.is_empty() {
            let from = parts::word(canvas, &self.code, area, &led, text::SIDE, t.quiet());
            // Dots stand at the end of the first part, when there is no room for the second.
            area.width = (area.right() - from).max(0.0);
            area.x = from;
        }
        area.width += 0.5;
        parts::word(canvas, &self.code, area, &value.now, text::SIDE, now);
    }

    fn paint_code(
        &self,
        canvas: &mut Canvas,
        t: &Theme,
        line: &ListLine,
        mut room: Rect,
        ink: horizon_core::Color,
    ) {
        room.width = (room.width - space::TIGHT).max(0.0);
        let (code, marked) = near(&self.code, &line.name, &line.marked, room.width);
        if code
            .get(marked.clone())
            .is_some_and(|name| !name.is_empty())
        {
            // A measured text ends before its last spaces, so both ends are places in the whole line.
            let [from, to] = [marked.start, marked.end]
                .map(|at| room.x + self.code.offset_of(&code, at, text::SIDE));
            let mark = Rect::new(
                from,
                room.y + space::TIGHT,
                (to.min(room.right()) - from).max(0.0),
                room.height - space::TIGHT * 2.0,
            );
            canvas.fill_rect(mark, t.accent.with_alpha(MARKED));
        }
        parts::word(canvas, &self.code, room, &code, text::SIDE, ink);
    }
}
