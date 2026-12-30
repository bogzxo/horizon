//! Where the parts of a palette are, and how they are painted.
use horizon_core::{Color, Rect};
use horizon_graphics::{Canvas, Font};

use super::{CommandPalette, PaletteRow, side};
use crate::lists::LineSign;
use crate::look::{FAINT, Icon, Ink, State, control, corner, height, icon, line, parts, space, text};
use crate::theme::{Elevation, Tone};
use crate::{Paint, Theme, Widget};

/// How tall the line to type in is, and the last line.
pub(super) const FIELD: f32 = height::BAR + space::TIGHT;
pub(super) const FOOT: f32 = height::BUTTON + space::HAIR;
/// How far the words are from the sides, and a row and what is in it.
const EDGE: f32 = space::STEP;
const ROW: f32 = space::NEAR;
const IN_ROW: f32 = space::GAP + space::HAIR;

pub(super) struct Places {
    /// All of it: as tall as it has to be, whatever room it was given.
    pub card: Rect,
    /// The first line, and the part of it that is typed in.
    pub head: Rect,
    pub field: Rect,
    pub list: Rect,
    /// What stands beside the rows, without a width if there is nothing.
    pub side: Rect,
    pub foot: Rect,
}

impl CommandPalette {
    fn found_words(&self) -> Option<String> {
        self.found
            .filter(|_| !self.query().is_empty())
            .map(|found| format!("{found} found"))
    }

    pub(super) fn places(&self, bounds: Rect) -> Places {
        let card = Rect::new(bounds.x, bounds.y, bounds.width, self.height().min(bounds.height));
        let head = Rect::new(card.x, card.y, card.width, FIELD);
        let x = card.x + EDGE + icon::USUAL + IN_ROW;
        let said = self
            .found_words()
            .map_or(0.0, |said| Font::ui().measure(&said, text::SIDE).x.ceil() + space::GAP);
        let field = Rect::new(x, head.y, (card.right() - EDGE - said - x).max(0.0), head.height);
        let foot = Rect::new(card.x, card.bottom() - FOOT, card.width, FOOT);
        let top = head.bottom() + space::NEAR;
        let wide = if self.side.is_some() { side::WIDE.min(card.width * 0.5) } else { 0.0 };
        let side = Rect::new(card.right() - wide, head.bottom(), wide, (foot.y - head.bottom()).max(0.0));
        let list = Rect::new(card.x, top, card.width - wide, (foot.y - space::NEAR - top).max(0.0));
        Places {
            card,
            head,
            field,
            list,
            side,
            foot,
        }
    }

    /// The thumb of the scroll bar, if there is more than fits.
    pub(super) fn thumb(&self, list: Rect) -> Option<Rect> {
        let whole = self.whole();
        let most = (whole - list.height).max(0.0);
        (most > 0.0 && list.height > 0.0).then(|| {
            let high = (list.height * list.height / whole).max(height::BUTTON).min(list.height);
            let y = list.y + (list.height - high) * (self.scroll / most).clamp(0.0, 1.0);
            let wide = control::TRACK + line::MARK;
            Rect::new(list.right() - wide - space::HAIR, y, wide, high)
        })
    }

    /// Where the words of a row begin and how much room they have.
    fn words(&self, row: &PaletteRow, wide: f32) -> (f32, f32) {
        let x = ROW + IN_ROW + icon::USUAL + IN_ROW + row.depth as f32 * space::STEP;
        let keys = if row.keys.is_empty() {
            0.0
        } else {
            keys_width(&Font::ui(), &row.keys) + space::GAP
        };
        (x, (wide - ROW - IN_ROW - keys - x).max(0.0))
    }

    /// Whether the words of a row don't fit.
    pub(super) fn is_cut(&self, row: &PaletteRow, wide: f32) -> bool {
        let font = Font::ui();
        let mut needed = font.measure(&row.name, text::NAME).x + behind_name(&font, row);
        if !row.says.is_empty() {
            needed += space::GAP + font.measure(&row.says, text::SIDE).x;
        }
        !row.is_head && needed > self.words(row, wide).1 + line::THIN
    }

    pub(super) fn draw(&self, ctx: &mut Paint<'_>) {
        let places = self.places(ctx.bounds);
        let (font, theme) = (&Font::ui(), ctx.theme);
        let card = places.card;
        let radius = theme.popup_radius(corner::FLOAT);
        parts::lifted(ctx.canvas, theme, card, radius, theme.popup(), Elevation::E3);

        let sign = Rect::new(card.x + EDGE, places.head.y, icon::USUAL, places.head.height);
        parts::sign(ctx.canvas, sign, Icon::SEARCH, icon::USUAL, theme.quiet());
        self.field.paint(&mut Paint {
            canvas: &mut *ctx.canvas,
            bounds: places.field,
            font,
            focused: ctx.focused && self.at != Some(side::Part::Secret),
            ..*ctx
        });
        if let Some(said) = self.found_words() {
            let room = Rect::new(
                places.field.right(),
                places.head.y,
                card.right() - EDGE - places.field.right(),
                FIELD,
            );
            parts::word_at_end(ctx.canvas, font, room, &said, text::SIDE, theme.quiet());
        }
        let canvas = &mut *ctx.canvas;
        parts::rule(canvas, theme, card.x, places.head.bottom() - line::THIN, card.width);

        let list = places.list;
        let over = self
            .pointer
            .filter(|_| ctx.hovered && self.held.is_none())
            .and_then(|at| self.row_at(list, at));
        canvas.clipped(list, |canvas| {
            let first = self.tops.partition_point(|&top| top <= self.scroll).saturating_sub(1);
            let kept = self.kept_head();
            if let Some((at, above, _)) = kept {
                let area = Rect::new(list.x, list.y - above, list.width, self.line.line);
                self.draw_row(canvas, font, theme, area, &self.rows[at], (false, false));
            }
            let below = kept.map_or(list.y, |(_, _, seen)| list.y + seen);
            let under_head = Rect::new(list.x, below, list.width, (list.bottom() - below).max(0.0));
            canvas.clipped(under_head, |canvas| {
                for (at, row) in self.rows.iter().enumerate().skip(first) {
                    let y = list.y + self.tops[at] - self.scroll;
                    if y >= list.bottom() {
                        break;
                    }
                    let area = Rect::new(list.x, y, list.width, self.tops[at + 1] - self.tops[at]);
                    self.draw_row(canvas, font, theme, area, row, (self.chosen == Some(at), over == Some(at)));
                }
            });
            if self.rows.is_empty() {
                let area = Rect::new(list.x + EDGE, list.y, (list.width - EDGE * 2.0).max(0.0), self.line.part);
                parts::word(canvas, font, area, &self.empty, text::NAME, theme.quiet());
            }
            if let Some(thumb) = self.thumb(list) {
                let state = if self.held.is_some() { State::Pressed } else { State::Rest };
                parts::scroll(canvas, theme, thumb, state);
            }
        });
        let over = self.pointer.filter(|_| ctx.hovered);
        self.draw_side(canvas, font, theme, places.side, over);
        self.draw_foot(canvas, font, theme, places.foot);
        self.draw_secret(ctx, places.side, over);
    }

    fn draw_row(
        &self,
        canvas: &mut Canvas,
        font: &Font,
        theme: &Theme,
        area: Rect,
        row: &PaletteRow,
        (is_chosen, is_over): (bool, bool),
    ) {
        if row.is_head {
            let words = Rect::new(area.x + EDGE, area.y, (area.width - EDGE * 2.0).max(0.0), area.height);
            let end = parts::word(canvas, font, words, &row.name, text::SIDE, theme.quiet()) + space::INNER;
            let behind = Rect::new(end, area.y, (words.right() - end).max(0.0), area.height);
            parts::word(canvas, font, behind, &row.says, text::SMALL, theme.quiet().with_alpha(FAINT));
            return;
        }
        let is_lit = is_chosen && !self.takes_text;
        let glow = f32::from(is_over && row.can_be_taken() && !self.takes_text);
        let ground = Rect::new(area.x + ROW, area.y, (area.width - ROW * 2.0).max(0.0), area.height);
        parts::row(canvas, theme, ground, is_lit, glow);
        let ink = if row.is_off { theme.quiet() } else { theme.ink() };
        let (x, room) = self.words(row, area.width);
        let place = Rect::new(area.x + x - IN_ROW - icon::USUAL, area.y, icon::USUAL, area.height);
        self.draw_sign(canvas, theme, place, row, is_lit);
        let room = Rect::new(area.x + x, area.y, room, area.height);
        let name = Rect::new(room.x, room.y, (room.width - behind_name(font, row)).max(0.0), room.height);
        let mut end = parts::found(canvas, font, theme, name, &row.name, &row.marks, text::NAME, ink);
        if !row.note.is_empty() {
            let place = Rect::new(end + space::INNER, area.y, (room.right() - end - space::INNER).max(0.0), area.height);
            end = parts::word(canvas, font, place, &row.note, text::SIDE, theme.quiet());
        }
        if !row.tag.is_empty() {
            let wide = tag_width(font, &row.tag);
            let frame = Rect::new(end + space::INNER, area.center().y - height::BADGE * 0.5, wide, height::BADGE);
            let radius = theme.radius(corner::FIELD);
            canvas.stroke_rect(frame, radius, line::THIN, theme.chosen_ink().with_alpha(FAINT));
            parts::word_in_middle(canvas, font, frame, &row.tag, text::SMALL, theme.chosen_ink());
            end = frame.right();
        }
        let mut behind = end + space::GAP;
        if row.says_at_end {
            behind = behind.max(room.right() - font.measure(&row.says, text::SIDE).x.ceil());
        }
        let behind = Rect::new(behind, area.y, (room.right() - behind).max(0.0), area.height);
        parts::found(
            canvas,
            font,
            theme,
            behind,
            &row.says,
            &row.says_marks,
            text::SIDE,
            theme.quiet(),
        );
        if !row.keys.is_empty() {
            draw_keys(canvas, font, theme, ground.right() - IN_ROW, area.center().y, &row.keys);
        }
    }

    fn draw_sign(&self, canvas: &mut Canvas, theme: &Theme, place: Rect, row: &PaletteRow, is_lit: bool) {
        if row.id == Self::ANSWER
            && let Some(color) = self.answer.as_ref().and_then(|answer| answer.color)
        {
            let side = control::SWATCH;
            let swatch = Rect::from_center_size(place.center(), glam::Vec2::splat(side));
            canvas.rounded_rect(swatch, theme.radius(corner::FIELD), color);
            canvas.stroke_rect(swatch, theme.radius(corner::FIELD), line::THIN, theme.line());
            return;
        }
        match row.sign {
            Some(LineSign::Icon(sign, by)) => {
                let is_quiet = by == Ink::Tone(Tone::Neutral);
                let ink = if is_lit && is_quiet {
                    theme.chosen_ink()
                } else {
                    theme.ink_by(by)
                };
                let ink = if row.is_off { theme.quiet() } else { ink };
                parts::sign(canvas, place, sign, icon::USUAL, ink);
            }
            Some(LineSign::File(kind)) => kind.paint(canvas, place, icon::USUAL, kind.color(theme)),
            Some(LineSign::Disc(sign, [red, green, blue])) => parts::disc(canvas, place, sign, Color::rgb8(red, green, blue)),
            Some(LineSign::Dot(tone, is_filled)) => parts::point(canvas, place.center(), theme.ink_of(tone), is_filled),
            None => {}
        }
    }

    fn draw_foot(&self, canvas: &mut Canvas, font: &Font, theme: &Theme, foot: Rect) {
        parts::rule(canvas, theme, foot.x, foot.y, foot.width);
        let (keys, says) = &self.foot;
        let room = Rect::new(foot.x + EDGE, foot.y, (foot.width - EDGE * 2.0).max(0.0), foot.height);
        let begin = parts::word_at_end(canvas, font, room, says, text::SIDE, theme.quiet());
        let mut x = room.x;
        let copies = self.chosen().is_some_and(|row| row.id == Self::ANSWER);
        for (keys, does) in keys {
            let does = if copies && keys == "Enter" { "copy" } else { does };
            let wide = parts::keys_width(font, keys);
            let words = x + wide + space::NEAR;
            let end = words + font.measure(does, text::SIDE).x;
            if end + space::GAP > begin {
                break;
            }
            parts::keys(canvas, font, theme, x + wide, foot.center().y, keys);
            let area = Rect::new(words, foot.y, begin - words, foot.height);
            parts::word(canvas, font, area, does, text::SIDE, theme.quiet());
            x = end + space::EDGE;
        }
    }
}

fn tag_width(font: &Font, tag: &str) -> f32 {
    font.measure(tag, text::SMALL).x + space::NEAR * 2.0
}

/// How much room the note and the tag behind the name of a row take.
fn behind_name(font: &Font, row: &PaletteRow) -> f32 {
    let mut wide = 0.0;
    if !row.note.is_empty() {
        wide += space::INNER + font.measure(&row.note, text::SIDE).x;
    }
    if !row.tag.is_empty() {
        wide += space::INNER + tag_width(font, &row.tag);
    }
    wide
}

/// Keys that are pressed one after the other have a cap each.
fn strokes(keys: &str) -> impl DoubleEndedIterator<Item = &str> {
    keys.split(' ').filter(|stroke| !stroke.is_empty())
}

fn keys_width(font: &Font, keys: &str) -> f32 {
    let caps = strokes(keys).map(|stroke| parts::keys_width(font, stroke) + space::TIGHT);
    (caps.sum::<f32>() - space::TIGHT).max(0.0)
}

fn draw_keys(canvas: &mut Canvas, font: &Font, theme: &Theme, right: f32, middle: f32, keys: &str) {
    let mut end = right;
    for stroke in strokes(keys).rev() {
        end = parts::keys(canvas, font, theme, end, middle, stroke).x - space::TIGHT;
    }
}
