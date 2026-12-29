//! How a run of cells with one look is drawn, for the terminal and for the output of a program in a page.

use glam::Vec2;
use horizon_core::{Color, Rect};
use horizon_graphics::{Canvas, Font};

use super::{TermAttrs, TermColor, TermStyle, TerminalPalette, UnderlineKind};
use crate::theme::towards;

/// The size of a cell, and where its text stands in it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct CellMetrics {
    pub size: Vec2,
    /// How far below the top of the cell its text begins, so that it is in the middle where rows stand apart.
    pub text_top: f32,
    /// From the top of the cell to the baseline.
    pub baseline: f32,
    /// How far the glyphs reach below the baseline.
    descent: f32,
}

impl CellMetrics {
    pub fn of(font: &Font, px: f32, spacing: f32) -> Self {
        // The advance of a long run of M so that rounding in the layout doesn't skew a single one
        const PROBE: usize = 16;
        let or = |value: f32, otherwise: f32| {
            if value.is_finite() && value > 0.0 {
                value
            } else {
                otherwise
            }
        };
        let width = font.measure(&"M".repeat(PROBE), px).x / PROBE as f32;
        let height = or((font.line_height(px) * spacing).round(), px * 1.2 * spacing);
        let line = font.line_height(px).round();
        let text_top = if spacing > 1.0 && line.is_finite() {
            ((height - line) * 0.5).floor().max(0.0)
        } else {
            0.0
        };
        let ascent = font.ascent(px);
        Self {
            size: Vec2::new(or(width, px * 0.6), height),
            text_top,
            baseline: if ascent.is_finite() && ascent > 0.0 {
                (text_top + ascent).min(height)
            } else {
                height * 0.8
            },
            descent: or(font.descent(px).abs(), height * 0.2),
        }
    }

    /// The top of the underline of a cell whose top is `top`: just under the baseline, a
    /// little way into the descent, and never out of the cell.
    pub fn underline_at(&self, top: f32, thickness: f32) -> f32 {
        (top + self.baseline + self.descent * 0.4).min(top + self.size.y - thickness * 2.0)
    }
}

/// The ink and ground of a style after inverse, reverse video and dim.
pub(crate) fn colors(
    style: &TermStyle,
    palette: &TerminalPalette,
    reverse: bool,
) -> (Color, Color) {
    let mut ink = palette.resolve(style.fg, true);
    let mut ground = palette.resolve(style.bg, false);
    if style.has(TermAttrs::INVERSE) != reverse {
        std::mem::swap(&mut ink, &mut ground);
    }
    if style.has(TermAttrs::DIM) {
        ink = towards(ink, ground, 0.5);
    }
    (ink, ground)
}

/// What decides how a run of cells is drawn.
#[derive(Clone, Copy, PartialEq)]
pub(crate) struct Face {
    pub ink: Color,
    pub bold: bool,
    pub italic: bool,
    pub underline: UnderlineKind,
    pub underline_color: Color,
    pub strike: bool,
    pub overline: bool,
    pub hidden: bool,
}

impl Face {
    pub fn of(
        style: &TermStyle,
        palette: &TerminalPalette,
        reverse: bool,
        blink_lit: bool,
    ) -> Self {
        let (ink, _) = colors(style, palette, reverse);
        let underline_color = match style.underline_color {
            TermColor::Default => ink,
            other => palette.resolve(other, true),
        };
        Self {
            ink,
            bold: style.has(TermAttrs::BOLD),
            italic: style.has(TermAttrs::ITALIC),
            underline: style.underline_kind(),
            underline_color,
            strike: style.has(TermAttrs::STRIKETHROUGH),
            overline: style.has(TermAttrs::OVERLINE),
            hidden: style.has(TermAttrs::INVISIBLE) || (style.has(TermAttrs::BLINK) && !blink_lit),
        }
    }

    /// The lines under, through and over a run from `x0` to `x1`.
    pub fn lines(&self, canvas: &mut Canvas, cell: &CellMetrics, x0: f32, x1: f32, top: f32) {
        let t = (cell.size.y * 0.06).max(1.0);
        let under = cell.underline_at(top, t);
        let line = |canvas: &mut Canvas, y: f32, color: Color| {
            canvas.fill_rect(Rect::new(x0, y, x1 - x0, t), color);
        };
        match self.underline {
            UnderlineKind::None => {}
            UnderlineKind::Single => line(canvas, under, self.underline_color),
            UnderlineKind::Double => {
                line(canvas, under - t, self.underline_color);
                line(canvas, under + t, self.underline_color);
            }
            UnderlineKind::Curly | UnderlineKind::Dotted | UnderlineKind::Dashed => {
                let (on, off) = match self.underline {
                    UnderlineKind::Dotted => (t, t),
                    UnderlineKind::Dashed => (cell.size.x * 0.5, cell.size.x * 0.25),
                    _ => (cell.size.x * 0.25, 0.0),
                };
                let mut x = x0;
                let mut up = false;
                while x < x1 {
                    let w = on.min(x1 - x);
                    let y = under - if up { t } else { 0.0 };
                    canvas.fill_rect(Rect::new(x, y, w, t), self.underline_color);
                    x += on + off;
                    up = !up;
                }
            }
        }
        if self.strike {
            // Through the middle of the lower-case letters, a third of the ascent over the baseline
            let above = cell.text_top;
            line(canvas, top + above + (cell.baseline - above) * 0.68 - t * 0.5, self.ink);
        }
        if self.overline {
            line(canvas, top, self.ink);
        }
    }
}
