//! A formula in a place of its own.

use std::sync::Arc;

use glam::Vec2;
use horizon_core::Rect;
use horizon_graphics::{Font, TextLayout, TextOptions, TextWrap};
use horizon_input::{Event, InputEvent, MouseButton, Phase};

use super::{Formula, Mistake};
use crate::editor_services::draw_squiggle;
use crate::look::{Face, Icon, State, Variant, corner, height, icon, line, parts, space, text};
use crate::{Action, ContextMenuEntry, Cursor, EventCtx, Paint, Widget};

const COPY: &str = "Copy LaTeX";

/// A formula in the middle of its room. Under the pointer it lies on a plate with a button that copies its LaTeX, after which
/// it reports [`Action::Submitted`] with it. One with a mistake shows its source instead, with what is wrong marked and
/// said, so that nothing somebody wrote goes missing.
#[derive(Clone, Debug)]
pub struct FormulaView {
    latex: String,
    /// The size of the text it stands in.
    pub font_size: f32,
    place: Option<String>,
    over: Option<Spot>,
    pressed: Option<Spot>,
    is_copied: bool,
}

/// What the pointer is on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Spot {
    /// The formula itself or its plate.
    Plate,
    Copy,
    /// The link to where the mistake is.
    Place,
}

/// What a formula with a mistake shows, and where.
struct Refused {
    icon: Rect,
    said: (Arc<TextLayout>, Vec2),
    place: Option<Rect>,
    source: (Arc<TextLayout>, Vec2),
    /// The part of the source that is wrong, in bytes.
    wrong: std::ops::Range<usize>,
    height: f32,
}

impl FormulaView {
    /// `latex` is without its dollars.
    #[must_use]
    pub fn new(latex: impl Into<String>) -> Self {
        Self {
            latex: latex.into(),
            font_size: text::NAME,
            place: None,
            over: None,
            pressed: None,
            is_copied: false,
        }
    }

    #[must_use]
    pub fn with_size(mut self, px: f32) -> Self {
        self.font_size = px;
        self
    }

    /// Says where the formula was written, such as `line 23`. It's a link beside a mistake that reports
    /// [`Action::Pressed`].
    #[must_use]
    pub fn with_place(mut self, place: impl Into<String>) -> Self {
        self.place = Some(place.into()).filter(|place| !place.is_empty());
        self
    }

    #[must_use]
    pub fn latex(&self) -> &str {
        &self.latex
    }

    pub fn set_latex(&mut self, latex: impl Into<String>) {
        self.latex = latex.into();
        self.is_copied = false;
    }

    /// The formula at the size it has in a room, or what is wrong with it.
    fn formula(&self, font: &Font, width: f32) -> Result<Arc<Formula>, Mistake> {
        let room = (width - space::GAP * 2.0).max(1.0);
        Formula::within(font, &self.latex, true, self.font_size, room)
    }

    fn copy_place(area: Rect) -> Rect {
        let side = height::BUTTON;
        Rect::new(
            area.right() - side - space::NEAR,
            area.y + space::NEAR,
            side,
            side,
        )
    }

    fn refused(&self, font: &Font, mistake: &Mistake, area: Rect) -> Refused {
        let line_height = font.line_height(text::SIDE);
        let icon = Rect::new(
            area.x + space::GAP,
            area.y + space::GAP,
            icon::USUAL,
            line_height,
        );
        let mut room = Rect::new(icon.right() + space::NEAR, icon.y, 0.0, line_height);
        room.width = (area.right() - space::GAP - room.x).max(1.0);
        let place = self.place.as_deref().map(|place| {
            let wide = font.measure(place, text::SIDE).x;
            room.width = (room.width - wide - space::GAP).max(1.0);
            Rect::new(area.right() - space::GAP - wide, icon.y, wide, line_height)
        });
        let wrapped = |wrap: TextWrap, width: f32| TextOptions {
            max_width: Some(width),
            wrap,
            ..TextOptions::default()
        };
        let said = font.layout_shared(
            &mistake.text,
            text::SIDE,
            &wrapped(TextWrap::Word, room.width),
        );
        let under = room.y + said.size.y + space::TIGHT;
        let before = self.latex.len() - self.latex.trim_start().len();
        let latex = self.latex.trim();
        let options = wrapped(TextWrap::Anywhere, (area.width - space::GAP * 2.0).max(1.0));
        let source = Font::mono().layout_shared(latex, text::SIDE, &options);
        let within = |at: usize| at.saturating_sub(before).min(latex.len());
        Refused {
            icon,
            place,
            wrong: within(mistake.range.start)..within(mistake.range.end),
            height: under + source.size.y + space::GAP - area.y,
            said: (said, room.min()),
            source: (source, Vec2::new(area.x + space::GAP, under)),
        }
    }

    fn spot_at(&self, font: &Font, area: Rect, point: Vec2) -> Option<Spot> {
        if !area.contains(point) {
            return None;
        }
        let spot = match self.formula(font, area.width) {
            Ok(_) => Self::copy_place(area).contains(point).then_some(Spot::Copy),
            Err(mistake) => {
                let place = self.refused(font, &mistake, area).place;
                place
                    .is_some_and(|place| place.contains(point))
                    .then_some(Spot::Place)
            }
        };
        Some(spot.unwrap_or(Spot::Plate))
    }

    fn copy(&mut self, ctx: &mut EventCtx) {
        ctx.copy_text(self.latex.clone());
        ctx.emit(Action::Submitted(self.latex.clone()));
        self.is_copied = true;
        ctx.redraw();
    }

    fn state_of(&self, spot: Spot) -> State {
        if self.pressed == Some(spot) && self.over == Some(spot) {
            State::Pressed
        } else {
            State::over(self.over == Some(spot))
        }
    }
}

impl Widget for FormulaView {
    fn measure(&self, font: &Font, available: Vec2) -> Vec2 {
        let is_free = !(available.x.is_finite() && available.x > 0.0);
        let width = if is_free { f32::MAX } else { available.x };
        match self.formula(font, width) {
            Ok(formula) => {
                let wide = if is_free {
                    formula.width() + space::GAP * 2.0
                } else {
                    width
                };
                let high = formula.ascent() + formula.descent() + space::GAP * 2.0;
                Vec2::new(wide, high.max(height::BUTTON + space::NEAR * 2.0).ceil())
            }
            Err(mistake) => {
                let wide = if is_free {
                    crate::look::width::WORDS
                } else {
                    width
                };
                let refused = self.refused(font, &mistake, Rect::new(0.0, 0.0, wide, 0.0));
                Vec2::new(wide, refused.height.ceil())
            }
        }
    }

    fn paint(&self, ctx: &mut Paint<'_>) {
        let (area, t) = (ctx.bounds, ctx.theme);
        let density = ctx.scale.max(1.0);
        let round = t.radius(corner::BUTTON);
        match self.formula(ctx.font, area.width) {
            Ok(formula) => {
                let is_over = ctx.hovered && self.over.is_some();
                if is_over {
                    ctx.canvas.rounded_rect(area, round, t.card());
                }
                let high = formula.ascent() + formula.descent();
                let left = area.x + ((area.width - formula.width()) * 0.5).max(space::GAP);
                let at = Vec2::new(left, area.center().y - high * 0.5 + formula.ascent());
                ctx.canvas
                    .clipped(area, |canvas| formula.paint(canvas, at, t.ink(), density));
                if is_over {
                    let face = Face::icon(if self.is_copied {
                        Icon::CHECK
                    } else {
                        Icon::COPY
                    });
                    let state = self.state_of(Spot::Copy);
                    parts::button(
                        ctx.canvas,
                        ctx.font,
                        t,
                        Self::copy_place(area),
                        face,
                        Variant::Secondary,
                        state,
                    );
                }
            }
            Err(mistake) => {
                let refused = self.refused(ctx.font, &mistake, area);
                ctx.canvas
                    .rounded_rect(area, round, t.wrong().with_alpha(0.12));
                parts::sign(
                    ctx.canvas,
                    refused.icon,
                    Icon::ERROR,
                    icon::USUAL,
                    t.wrong(),
                );
                let (said, at) = &refused.said;
                ctx.canvas
                    .draw_text(ctx.font, said, *at, text::SIDE, density, t.wrong());
                if let (Some(area), Some(place)) = (refused.place, &self.place) {
                    parts::word(ctx.canvas, ctx.font, area, place, text::SIDE, t.link());
                    let under =
                        Rect::new(area.x, area.bottom() - line::THIN, area.width, line::THIN);
                    ctx.canvas.fill_rect(under, t.link());
                }
                let (source, at) = &refused.source;
                ctx.canvas
                    .draw_text(&Font::mono(), source, *at, text::SIDE, density, t.ink());
                for wrong in source.selection_rects(refused.wrong) {
                    let y = at.y + wrong.bottom() - 1.0;
                    draw_squiggle(
                        ctx.canvas,
                        at.x + wrong.x,
                        y,
                        wrong.width,
                        wrong.height,
                        t.wrong(),
                    );
                }
            }
        }
    }

    fn event(&mut self, ctx: &mut EventCtx, event: &Event) {
        let InputEvent::Pointer(pointer) = &event.event else {
            return;
        };
        if !ctx.enabled {
            return;
        }
        let spot = self.spot_at(&ctx.font, ctx.bounds, pointer.position);
        if spot != self.over {
            self.over = spot;
            ctx.redraw();
        }
        match pointer.phase {
            Phase::Down if pointer.button == MouseButton::Left => {
                self.pressed = spot.filter(|spot| *spot != Spot::Plate);
                if self.pressed.is_some() {
                    ctx.capture();
                    ctx.consume();
                    ctx.redraw();
                }
            }
            Phase::Up if pointer.button == MouseButton::Left => {
                let Some(pressed) = self.pressed.take() else {
                    return;
                };
                ctx.release();
                ctx.consume();
                ctx.redraw();
                match pressed {
                    _ if spot != Some(pressed) => {}
                    Spot::Copy => self.copy(ctx),
                    Spot::Place => ctx.emit(Action::Pressed),
                    Spot::Plate => {}
                }
            }
            Phase::Cancel => self.pressed = None,
            _ => {}
        }
    }

    fn tick(&mut self, ctx: &mut EventCtx, _dt: f32) {
        if !ctx.hovered && self.over.is_some() && self.pressed.is_none() {
            self.over = None;
            self.is_copied = false;
            ctx.redraw();
        }
    }

    fn cursor(&self, _bounds: Rect, _point: Vec2) -> Option<Cursor> {
        matches!(self.over, Some(Spot::Copy | Spot::Place)).then_some(Cursor::Pointer)
    }

    fn tooltip_at(&self, _bounds: Rect, _point: Vec2) -> Option<String> {
        (self.over == Some(Spot::Copy))
            .then(|| if self.is_copied { "Copied" } else { COPY }.to_owned())
    }

    fn context_menu_at(&self, _bounds: Rect, _point: Vec2) -> Vec<ContextMenuEntry> {
        vec![ContextMenuEntry::new("copy", COPY)]
    }

    fn on_context_menu_action(&mut self, id: &str, ctx: &mut EventCtx) -> bool {
        if id != "copy" {
            return false;
        }
        self.copy(ctx);
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_formula_takes_its_room_and_a_mistake_shows_its_source() {
        let font = Font::ui();
        let view = FormulaView::new(r"\frac{a}{b}");
        let size = view.measure(&font, Vec2::new(400.0, 1000.0));
        assert!(size.x == 400.0 && size.y >= 42.0, "{size}");
        let own = view.measure(&font, Vec2::splat(f32::INFINITY));
        assert!(own.x < 60.0 && own.y == size.y, "{own}");

        let latex = r"  \alpha + \foo{1}";
        let view = FormulaView::new(latex).with_place("line 23");
        let area = Rect::new(10.0, 20.0, 400.0, 80.0);
        let mistake = view.formula(&font, area.width).unwrap_err();
        let refused = view.refused(&font, &mistake, area);
        assert_eq!(&latex.trim()[refused.wrong.clone()], r"\foo");
        assert_eq!(
            refused
                .source
                .0
                .selection_rects(refused.wrong.clone())
                .len(),
            1
        );
        let place = refused.place.expect("the link");
        assert!(
            place.right() <= area.right() && refused.said.1.x + refused.said.0.size.x < place.x
        );
        assert!(refused.source.1.y >= refused.icon.bottom());
        assert_eq!(view.spot_at(&font, area, place.center()), Some(Spot::Place));
        assert_eq!(view.spot_at(&font, area, area.center()), Some(Spot::Plate));
        assert_eq!(view.spot_at(&font, area, Vec2::ZERO), None);
    }

    #[test]
    fn a_long_mistake_wraps_in_a_narrow_place() {
        let font = Font::ui();
        let view =
            FormulaView::new(r"a^{b}^{c} + d + e + f + g + h + i + j + k + l").with_place("line 2");
        let high = |width: f32| view.measure(&font, Vec2::new(width, 0.0)).y;
        assert!(
            high(160.0) > high(900.0) * 1.8,
            "{} {}",
            high(160.0),
            high(900.0)
        );
        let _ = high(1.0);
    }
}
