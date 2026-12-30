//! How a page looks.
use glam::Vec2;
use horizon_core::{Color, Rect};
use horizon_graphics::Font;

use super::Details;
use super::place::{Item, Letters};
use crate::Paint;
use crate::look::{State, control, corner, height, icon, parts, space, text};

impl Details {
    pub(super) fn draw(&self, ctx: &mut Paint<'_>) {
        let (t, bounds) = (ctx.theme, ctx.bounds);
        let laid = self.laid(bounds.width);
        let from = bounds.min() - Vec2::new(0.0, self.scroll);
        let is_seen = |top: f32, bottom: f32| bottom > bounds.y && top < bounds.bottom();
        let usual = Font::ui();
        ctx.canvas.clipped(bounds, |canvas| {
            for item in &laid.items {
                match item {
                    Item::Words { said, at, px, letters, tone } => {
                        let at = *at + from;
                        let font = match letters {
                            Letters::Usual => &usual,
                            Letters::Bold => parts::bold(),
                            Letters::Code => &self.code,
                        };
                        if is_seen(at.y, at.y + font.line_height(*px)) {
                            canvas.text(font, said, at, *px, tone.map_or(t.ink(), |tone| t.ink_of(tone)));
                        }
                    }
                    Item::Code { line, area } => {
                        let area = area.translate(from);
                        if is_seen(area.y, area.bottom()) {
                            parts::code(canvas, &self.code, t, area, &line.text, &line.spans, text::NAME);
                        }
                    }
                    Item::Image(image, area) => canvas.image(image, area.translate(from), Color::WHITE),
                    Item::Rule(y) => parts::rule(canvas, t, bounds.x, (y + from.y).round(), bounds.width),
                    Item::Ground(area) => canvas.rounded_rect(area.translate(from), t.radius(corner::BUTTON), t.field()),
                    Item::Card(area) => canvas.rounded_rect(area.translate(from), t.radius(corner::BUTTON), t.card()),
                    Item::Dot(at) => canvas.circle(*at + from, control::POINT, t.accent),
                    Item::Keys { right, middle, keys } => {
                        parts::keys(canvas, &usual, t, right + from.x, middle + from.y, keys);
                    }
                    Item::Sign(area, sign, tone) => parts::sign(canvas, area.translate(from), *sign, icon::USUAL, t.ink_of(*tone)),
                    Item::Progress(track, share) => parts::progress(canvas, t, track.translate(from), *share, self.beat),
                }
            }
            for (at, (slot, area)) in self.slots.iter().zip(&laid.slots).enumerate() {
                let area = area.translate(from);
                if !is_seen(area.y, area.bottom()) {
                    continue;
                }
                let is_over = self.pointer.is_some_and(|point| area.contains(point) && bounds.contains(point));
                slot.widget().paint(&mut Paint {
                    canvas: &mut *canvas,
                    font: if slot.is_code { &self.code } else { &usual },
                    bounds: area,
                    hovered: ctx.hovered && is_over,
                    focused: ctx.focused && self.at == Some(at),
                    ..*ctx
                });
            }
        });
        let most = (laid.high - bounds.height).max(0.0);
        if most > 0.0 {
            let high = (bounds.height * bounds.height / laid.high).max(height::BADGE);
            let way = self.scroll / most * (bounds.height - high);
            let thumb = Rect::new(bounds.right() - space::NEAR, bounds.y + way, space::TIGHT, high);
            parts::scroll(ctx.canvas, t, thumb, State::Rest);
        }
    }
}
