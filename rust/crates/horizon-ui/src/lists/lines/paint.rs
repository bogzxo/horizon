//! How the lines of a list are drawn.

use std::ops::Range;
use std::rc::Rc;

use glam::Vec2;
use horizon_core::{Color, Rect};
use horizon_graphics::{Canvas, Font, TextOptions};
use horizon_syntax::{SyntaxKind, SyntaxSpan};

use super::{LineGraph, LineList, LineSign, LineTool, ListLine, graph};
use crate::look::{
    Face, Ink, OFF, State, Variant, control, corner, height, icon, line, parts, space, text,
};
use crate::rich_text::syntax_color;
use crate::theme::{READABLE_CONTRAST, Tone, composite, ensure_contrast};
use crate::{Paint, Theme, Widget};

/// How much of its color lies behind the marked part of a line of code.
const MARKED: f32 = 0.24;
/// The same behind what goes and what comes in its place.
const CHANGED: f32 = 0.2;
/// How much of the room is before the marked part where a line doesn't begin at its beginning.
const BEFORE: f32 = 0.35;
const MORE: &str = "\u{2026}";
/// How much of its color lies behind a label.
const LABEL: f32 = 0.2;
/// How much of the ink lies on a line under the pointer that has a ground of its own already.
const OVER: f32 = 0.045;

/// The byte a line of code is shown from so that its marked part is in `room`, `at` the place of a byte: the beginning when it
/// fits, else a word a little before that part, or earlier where the rest of the line is short, so that no room is left over.
fn first_shown(code: &str, marked: &Range<usize>, room: f32, at: impl Fn(usize) -> f32) -> usize {
    if at(marked.end) <= room {
        return 0;
    }
    let before = at(marked.start) - (room - (at(marked.end) - at(marked.start))).max(0.0) * BEFORE;
    let before = before.min(at(code.len()) - room);
    let in_view = |&byte: &usize| byte <= marked.start && at(byte) >= before;
    let words = code.char_indices().filter(|(byte, c)| {
        let last = code[..*byte].chars().next_back();
        !c.is_whitespace() && last.is_some_and(|last| !last.is_alphanumeric())
    });
    words
        .map(|(byte, _)| byte)
        .find(in_view)
        .unwrap_or(marked.start)
}

/// A part of a line in the colors of its spans, each piece where `place` puts it.
fn pieces(
    spans: &[SyntaxSpan],
    part: Range<usize>,
    mut draw: impl FnMut(Range<usize>, Option<SyntaxKind>),
) {
    let mut done = part.start;
    for span in spans {
        let (from, to) = (
            span.start.max(done),
            (span.start + span.length).min(part.end),
        );
        if from < to {
            if done < from {
                draw(done..from, None);
            }
            draw(from..to, Some(span.kind));
            done = to;
        }
    }
    if done < part.end {
        draw(done..part.end, None);
    }
}

/// The point at the right end of a line, and those in colors of its own before that.
fn paint_points(canvas: &mut Canvas, t: &Theme, line: &ListLine, room: &mut Rect) {
    let strength = line.strength.strength();
    let mut point = |radius: f32, gap: f32, ink: Color| {
        let middle = Vec2::new(room.right() - radius, room.center().y);
        canvas.circle(middle, radius, ink.with_alpha(ink.a * strength));
        room.width = (room.width - radius * 2.0 - gap).max(0.0);
    };
    if let Some((tone, _)) = line.mark {
        point(control::DOT, space::NEAR, t.ink_of(tone));
    }
    for (color, _) in line.dots.iter().rev() {
        point(control::POINT, space::HAIR, *color);
    }
    if let Some((color, _)) = line.swatch {
        let side = control::SWATCH;
        let place = Rect::new(room.right() - side, (room.center().y - side * 0.5).round(), side, side);
        parts::swatch(canvas, place, color, t.text.with_alpha(t.text.a * strength));
        room.width = (room.width - side - space::NEAR).max(0.0);
    }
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
        self.paint_titles(ctx.canvas, ctx.font, ctx.theme, bounds);
        if self.many == 0 {
            let x = bounds.x + space::EDGE + icon::ARROW + space::NEAR + line::THIN;
            let place = Rect::new(
                x,
                self.below_titles(bounds).y,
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
        ctx.canvas.clipped(self.below_titles(bounds), |canvas| {
            for (at, place) in self.in_sight(bounds) {
                self.paint_line(canvas, &drawn, at, place);
            }
            // It leads from one line to the next, over the ground of both.
            graph::paint(canvas, drawn.t, bounds, &self.graph(bounds));
        });
        self.paint_below(ctx);
        self.paint_carried(ctx);
        let Some(place) = self.typed_place(bounds) else {
            return;
        };
        let Some(typed) = &self.typed else { return };
        let is_over = pointer.is_some_and(|point| place.contains(point));
        typed.field.paint(&mut Paint {
            canvas: &mut *ctx.canvas,
            font: &self.typed_font(typed),
            bounds: place,
            hovered: is_over,
            ..*ctx
        });
        self.paint_wrong(ctx, place);
    }

    /// The parts of a graph beside the lines in sight, with the one above them.
    fn graph(&self, bounds: Rect) -> Vec<(Rc<LineGraph>, Rect)> {
        let mut lines = self.in_sight(bounds).peekable();
        let above = lines.peek().and_then(|(first, _)| first.checked_sub(1));
        let above = above.map(|at| (at, self.place(bounds, at)));
        let all = above.into_iter().chain(lines);
        all.filter_map(|(at, place)| Some((self.line(at).graph.clone()?, place)))
            .collect()
    }

    fn paint_line(&self, canvas: &mut Canvas, drawn: &Drawn<'_>, at: usize, place: Rect) {
        let (font, t) = (drawn.font, drawn.t);
        let line = &*self.line(at);
        if line.is_head && at > 0 && self.is_ruled {
            let y = place.y - (self.gap(at) * 0.5).round();
            parts::rule(canvas, t, drawn.bounds.x, y, drawn.bounds.width);
        }
        if line.is_label {
            let words = self.words(place, at, false);
            parts::word(canvas, font, words, &line.name, text::SIDE, t.quiet());
            return;
        }
        let is_over = drawn.over == Some(at);
        let is_chosen = line.is_selected || (self.chosen == Some(at) && !self.is_several);
        if self.is_wide {
            Self::paint_wide_ground(canvas, drawn, place, line.is_inner, [is_chosen, is_over]);
        } else {
            parts::row(canvas, t, place, is_chosen, if is_over { 1.0 } else { 0.0 });
        }
        // Where the whole width says it, the words keep their colors.
        let is_chosen = is_chosen && !self.is_wide;
        let strength = line.strength.strength();
        let faded = |ink: Color| ink.with_alpha(ink.a * strength);
        let ink = match (line.tone, is_chosen, line.is_quiet) {
            (Some(tone), ..) => t.ink_of(tone),
            (None, true, _) => t.chosen_ink(),
            (None, false, true) => t.quiet(),
            (None, false, false) => t.ink(),
        };
        let ink = faded(ink);
        if self.is_several && drawn.has_keyboard && self.chosen == Some(at) && !is_chosen {
            parts::ring(canvas, t, place, t.radius(corner::FIELD));
        }
        let row = line.first_row(place);
        let mut x = self.from(line, place);
        if let Some(number) = line.number {
            let end = x - space::GAP;
            let room = Rect::new(place.x, row.y, end - place.x, row.height);
            let said = number.now.to_string();
            parts::word_at_end(canvas, font, room, &said, text::SIDE, t.quiet());
        }
        let before = Rect::new(x, row.y, icon::ARROW, row.height);
        if let Some(is_open) = line.opens {
            parts::fold(canvas, t, before, is_open);
        } else if let Some((tone, is_filled)) = line.point {
            parts::point(canvas, before.center(), t.ink_of(tone), is_filled);
        }
        if line.has_room() {
            x += icon::ARROW + space::NEAR;
        }
        let mut area = Rect::new(x, row.y, icon::USUAL, row.height);
        if line.is_pictured {
            let side = line.picture_side(place);
            area = Rect::new(x, (place.center().y - side * 0.5).round(), side, side);
            canvas.rounded_rect(area, t.radius(corner::FIELD), t.card());
            if let Some(image) = &line.picture {
                canvas.with_opacity(strength, |canvas| parts::image_in(canvas, area.expand(-line::MARK), image));
            }
        } else if let Some(image) = &line.picture {
            let side = Rect::from_center_size(area.center(), Vec2::splat(icon::USUAL));
            parts::see_through(canvas, t, side);
            canvas.with_opacity(strength, |canvas| parts::image_in(canvas, side, image));
        }
        match line.sign.filter(|_| line.picture.is_none()) {
            Some(LineSign::Icon(sign, by)) => {
                let ink = if by == Ink::Code(SyntaxKind::Name) {
                    ink
                } else if is_chosen && by == Ink::Tone(Tone::Neutral) {
                    faded(t.chosen_ink())
                } else {
                    faded(t.ink_by(by))
                };
                parts::sign(canvas, area, sign, icon::USUAL, ink);
            }
            Some(LineSign::File(kind)) => {
                kind.paint(canvas, area, icon::USUAL, faded(kind.color(t)));
            }
            Some(LineSign::Disc(sign, [red, green, blue])) => {
                let side = Rect::from_center_size(area.center(), Vec2::splat(icon::USUAL));
                parts::disc(canvas, side, sign, faded(Color::rgb8(red, green, blue)));
            }
            Some(LineSign::Dot(tone, is_filled)) => {
                let middle = Vec2::new(area.x + control::POINT, area.center().y);
                parts::point(canvas, middle, t.ink_of(tone), is_filled);
            }
            None => {}
        }
        let is_lit = self.is_lit(at, drawn.over, drawn.has_keyboard);
        Self::paint_labels(canvas, drawn, line, self.behind_sign(place, at, is_lit));
        let mut room = self.words(place, at, is_lit);
        if is_lit || line.tools.iter().any(LineTool::stays) {
            self.paint_what_it_does(canvas, drawn, place, at, is_lit);
        }
        if self.typed.as_ref().is_some_and(|typed| typed.at == at) {
            // What stands behind the field would shine through at its ends.
            let kept = self.typed_place(drawn.bounds).map_or(0.0, |typed| typed.x);
            room.width = (kept - space::TIGHT - room.x).max(0.0);
            parts::word(canvas, line.font(font), room, &line.name, text::NAME, ink);
        } else if line.is_code {
            // The code stays where it is when the icons of the line come. They only stand before its end.
            let icons = self.words(place, at, false).width - room.width;
            self.paint_said(canvas, drawn, line, &mut room, is_chosen);
            self.paint_code(canvas, drawn, line, room, icons, ink);
        } else if line.value.is_some() {
            self.paint_value(canvas, drawn, line, room, ink);
        } else {
            // The line under the pointer needs the room for what can be done with it.
            if !line.shows_tools(is_lit) && (!is_lit || self.offers.is_none()) {
                self.paint_said(canvas, drawn, line, &mut room, is_chosen);
                paint_points(canvas, t, line, &mut room);
            }
            let end = parts::word(canvas, line.font(font), room, &line.name, text::NAME, ink);
            self.paint_note(canvas, drawn, line, room, end);
        }
        self.paint_cells(canvas, (font, t), line, place, is_chosen);
        if let Some(second) = &line.second {
            let ink = if is_chosen { ink } else { t.quiet() };
            parts::word(canvas, font, self.second_row(line, place), second, text::SIDE, ink);
        }
    }

    /// The ground of a line that goes from edge to edge, for one that is chosen or under the pointer.
    fn paint_wide_ground(canvas: &mut Canvas, drawn: &Drawn<'_>, place: Rect, is_inner: bool, [is_chosen, is_over]: [bool; 2]) {
        let t = drawn.t;
        let ground = Rect::new(drawn.bounds.x, place.y, drawn.bounds.width, place.height);
        if is_over || is_inner {
            canvas.fill_rect(ground, t.card());
        }
        if is_chosen {
            canvas.fill_rect(ground, t.chosen());
        } else if is_over && is_inner {
            canvas.fill_rect(ground, t.ink().with_alpha(OVER));
        }
    }

    fn paint_labels(canvas: &mut Canvas, drawn: &Drawn<'_>, line: &ListLine, room: Rect) {
        let mut x = room.x;
        for ((said, by), wide) in line.labels.iter().zip(Self::labels(line, room.width)) {
            let from = Vec2::new(x, room.center().y);
            Self::paint_label(canvas, (drawn.font, drawn.t), from, wide, said, *by);
            x += wide + space::NEAR;
        }
    }

    /// A short name on a ground of its own, from the middle of its left side on.
    pub(super) fn paint_label(canvas: &mut Canvas, (font, t): (&Font, &Theme), from: Vec2, wide: f32, said: &str, by: Ink) {
        let color = t.ink_by(by).with_alpha(1.0);
        let area = Rect::new(from.x, (from.y - height::BADGE * 0.5).round(), wide, height::BADGE);
        let ground = color.with_alpha(LABEL);
        canvas.rounded_rect(area, t.radius(corner::FIELD), ground);
        let ink = ensure_contrast(color, composite(ground, t.panel()), READABLE_CONTRAST);
        parts::word_in_middle(canvas, font, area, said, text::SMALL, ink);
    }

    /// The icons or the button of the line that the pointer or the keyboard is on. Of another one only the icons that say how it is.
    fn paint_what_it_does(
        &self,
        canvas: &mut Canvas,
        drawn: &Drawn<'_>,
        place: Rect,
        at: usize,
        is_lit: bool,
    ) {
        let state =
            |area: Rect| State::over(drawn.pointer.is_some_and(|point| area.contains(point)));
        let tools = &self.line(at).tools;
        let seen = tools.iter().zip(self.tools(place, at));
        for (tool, area) in seen.filter(|(tool, _)| is_lit || tool.stays()) {
            let (mut face, variant) = tool.face();
            if tool.is_faint {
                let quiet = drawn.t.quiet();
                face = face.with_ink(quiet.with_alpha(quiet.a * OFF));
            }
            parts::button(
                canvas,
                drawn.font,
                drawn.t,
                area,
                face,
                variant,
                state(area),
            );
        }
        if is_lit
            && tools.is_empty()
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
        // With a second row there is always something to read, so there the name gives way.
        let has_room = line.is_code
            || line.says_first
            || line.second.is_some()
            || line.font(font).measure(&line.name, text::NAME).x + space::GAP + wide <= room.width;
        for (said, tone) in line.says.iter().rev().filter(|_| has_room) {
            let ink = if is_chosen && *tone == Tone::Neutral {
                t.chosen_ink()
            } else {
                t.ink_of(*tone)
            };
            let ink = ink.with_alpha(ink.a * line.strength.strength());
            let area = parts::level(*room, (font, text::SIDE), self.name_font(drawn, line));
            let from = parts::word_at_end(canvas, font, area, said, text::SIDE, ink);
            room.width = (from - space::TIGHT - room.x).max(0.0);
        }
        if line.second.is_some() && !line.says.is_empty() {
            room.width = (room.width - space::TIGHT).max(0.0);
        }
    }

    /// What the name of a line is written with. What is said beside it stands on the same line.
    fn name_font<'a>(&'a self, drawn: &Drawn<'a>, line: &ListLine) -> (&'a Font, f32) {
        if line.is_code { (&self.code, text::SIDE) } else { (line.font(drawn.font), text::NAME) }
    }

    fn paint_note(&self, canvas: &mut Canvas, drawn: &Drawn<'_>, line: &ListLine, room: Rect, end: f32) {
        let x = end + space::GAP;
        if !line.note.is_empty() && x + icon::USUAL < room.right() {
            let place = Rect::new(x, room.y, room.right() - space::TIGHT - x, room.height);
            let font = drawn.font;
            let place = parts::level(place, (font, text::SIDE), self.name_font(drawn, line));
            let ink = drawn.t.ink_of(line.note_tone);
            let ink = ink.with_alpha(ink.a * line.strength.strength());
            parts::word(canvas, font, place, &line.note, text::SIDE, ink);
        }
    }

    fn paint_value(
        &self,
        canvas: &mut Canvas,
        drawn: &Drawn<'_>,
        line: &ListLine,
        room: Rect,
        ink: Color,
    ) {
        let Some(value) = &line.value else { return };
        let (font, t) = (drawn.font, drawn.t);
        let [name, wide] = self.shares(font, line, room.width);
        let area = Rect::new(room.x, room.y, name + 0.5, room.height);
        let end = parts::word(canvas, line.font(font), area, &line.name, text::NAME, ink);
        let area = Rect::new(room.right() - wide, room.y, wide, room.height);
        let mut area = parts::level(area, (&self.code, text::SIDE), self.name_font(drawn, line));
        self.paint_note(
            canvas,
            drawn,
            line,
            Rect::new(room.x, room.y, area.x - space::TIGHT - room.x, room.height),
            end,
        );
        let now = value.tone.map_or(ink, |tone| t.ink_of(tone));
        let led = value.led();
        if !led.is_empty() {
            let mut from = parts::word(canvas, &self.code, area, &led, text::SIDE, t.quiet());
            let measured = |said: &str| self.code.measure(said, text::SIDE).x;
            let whole = measured(&value.said());
            if whole <= wide + 0.5 {
                // The space behind the arrow counts only in the middle of a text.
                from = area.x + whole - measured(&value.now);
            }
            // Dots stand at the end of the first part, when there is no room for the second.
            area.width = (area.right() - from).max(0.0);
            area.x = from;
        }
        area.width += 0.5;
        parts::word(canvas, &self.code, area, &value.now, text::SIDE, now);
    }

    /// A line of code from where its marked part is in sight. What comes in place of that part stands behind it, and a note
    /// behind everything. `icons` is the room that what the line does takes from it.
    fn paint_code(
        &self,
        canvas: &mut Canvas,
        drawn: &Drawn<'_>,
        line: &ListLine,
        mut room: Rect,
        icons: f32,
        ink: Color,
    ) {
        room.width = (room.width - space::TIGHT).max(0.0);
        let (font, t, code) = (&self.code, drawn.t, line.name.as_str());
        let layout = font.layout_shared(code, text::SIDE, &TextOptions::default());
        // The places come from the whole line, as a part that is measured alone loses the space at its end.
        let at = |byte: usize| layout.caret(byte).position.x;
        let marked = match code.get(line.marked.clone()) {
            Some(_) => line.marked.clone(),
            None => 0..0,
        };
        let becomes = line.becomes.as_deref().filter(|_| !marked.is_empty());
        let comes = becomes.map_or(0.0, |text| font.measure(text, text::SIDE).x);
        let dots = font.measure(MORE, text::SIDE).x;
        let whole = at(code.len()) + comes;
        let at_rest = room.width + icons;
        let for_code = if whole > at_rest {
            at_rest - dots
        } else {
            at_rest
        };
        let from = first_shown(code, &marked, (for_code - comes).max(0.0), at);
        let left = room.x - at(from) + if from > 0 { dots } else { 0.0 };
        let is_cut = left + whole > room.right() + 0.5;
        let y = room.center().y - font.line_height(text::SIDE) * 0.5;
        let quiet = |canvas: &mut Canvas, x: f32| {
            canvas.text(font, MORE, Vec2::new(x, y), text::SIDE, t.quiet());
        };
        if from > 0 {
            quiet(canvas, room.x);
        }
        if is_cut {
            quiet(canvas, room.right() - dots);
        }
        let kept = if is_cut {
            room.width - dots
        } else {
            room.width
        };
        canvas.clipped(
            Rect::new(room.x, room.y, kept.max(0.0), room.height),
            |canvas| {
                let (x, wide) = (
                    left + at(marked.start),
                    (at(marked.end) - at(marked.start)).max(line::MARK),
                );
                let mut ground = |x: f32, wide: f32, color: Color| {
                    let area = Rect::new(
                        x,
                        room.y + space::TIGHT,
                        wide,
                        room.height - space::TIGHT * 2.0,
                    );
                    canvas.rounded_rect(area, t.radius(corner::FIELD), color);
                };
                if !marked.is_empty() {
                    let color = if becomes.is_some() {
                        t.wrong().with_alpha(CHANGED)
                    } else {
                        t.held().with_alpha(MARKED)
                    };
                    ground(x, wide, color);
                }
                for part in &line.also_marked {
                    if code.get(part.clone()).is_some() {
                        let (from, to) = (at(part.start), at(part.end));
                        ground(left + comes + from, to - from, t.held().with_alpha(MARKED));
                    }
                }
                if comes > 0.0 {
                    ground(x + wide, comes, t.go().with_alpha(CHANGED));
                }
                for (part, moved) in [
                    (from..marked.end.max(from), 0.0),
                    (marked.end.max(from)..code.len(), comes),
                ] {
                    pieces(&line.spans, part, |piece, kind| {
                        let ink = kind.map_or(ink, |kind| syntax_color(t, kind));
                        if let Some(said) = code.get(piece.clone()) {
                            let corner = Vec2::new(left + moved + at(piece.start), y);
                            canvas.text(font, said, corner, text::SIDE, ink);
                        }
                    });
                }
                if let Some(becomes) = becomes {
                    let middle = room.center().y.round();
                    canvas.fill_rect(Rect::new(x, middle, wide, line::THIN), t.wrong());
                    canvas.text(font, becomes, Vec2::new(x + wide, y), text::SIDE, t.ink());
                }
            },
        );
        if !is_cut {
            self.paint_note(canvas, drawn, line, room, left + whole);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_marked_part_far_to_the_right_is_in_view() {
        // Ten units a letter.
        let at = |byte: usize| byte as f32 * 10.0;
        let line = "me.body.velocity = (me.body.velocity.x, this.jump);";
        let start = line.find("this").expect("the part");
        let marked = start..start + "this.jump".len();
        assert_eq!(first_shown(line, &marked, 1000.0, at), 0);
        let from = first_shown(line, &marked, 200.0, at);
        assert!(from > 0 && from <= start);
        assert!(at(marked.end) - at(from) <= 200.0, "{}", &line[from..]);
        // A short rest leaves its room to what is before.
        let from = first_shown(line, &marked, 400.0, at);
        assert!(from > 0 && at(line.len()) - at(from) > 300.0, "{}", &line[from..]);
        // One wider than the room begins at its edge.
        assert_eq!(first_shown(line, &marked, 30.0, at), start);
        // Letters of more than one byte are not cut.
        let line = "\u{e4}\u{e4}\u{e4} \u{e4}\u{e4} hit";
        let start = line.find("hit").expect("the part");
        let from = first_shown(line, &(start..start + 3), 60.0, at);
        assert!(line.is_char_boundary(from));
    }

    #[test]
    fn the_pieces_of_a_line_are_all_of_it() {
        let span = |start: usize, length: usize| SyntaxSpan {
            start,
            length,
            kind: SyntaxKind::Name,
            modifiers: Default::default(),
        };
        let mut seen = Vec::new();
        let spans = [span(0, 3), span(5, 4), span(12, 9)];
        pieces(&spans, 2..15, |part, kind| {
            seen.push((part, kind.is_some()))
        });
        let all = [
            (2..3, true),
            (3..5, false),
            (5..9, true),
            (9..12, false),
            (12..15, true),
        ];
        assert_eq!(seen, all);
    }
}
