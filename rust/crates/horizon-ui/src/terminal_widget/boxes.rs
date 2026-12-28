//! Characters that only fit together when they fill their cell: the lines and corners of boxes, blocks and shades, and the
//! arrows and caps of a Powerline prompt. A font has them as tall as its own lines, so they fall apart once the rows stand
//! further from each other. The pane draws them itself, in whole pixels of the display.

use std::f32::consts::FRAC_PI_2;

use glam::Vec2;
use horizon_core::{Color, Rect};
use horizon_graphics::Canvas;

/// How wide a thin line is, as a part of the cell's width.
const THIN: f32 = 0.11;
/// Into how many pieces a quarter of a circle is cut.
const PIECES: usize = 6;

const LIGHT: u8 = 1;
const HEAVY: u8 = 2;
const DOUBLE: u8 = 3;

/// What goes from the middle of a cell to its left, up, to its right and down in U+2500 to U+257F, two bits for each. It is 0
/// for those that are dashed, round or slanted.
#[rustfmt::skip]
const ARMS: [u8; 128] = [
    0x11, 0x22, 0x44, 0x88, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x50, 0x60, 0x90, 0xa0,
    0x41, 0x42, 0x81, 0x82, 0x14, 0x24, 0x18, 0x28, 0x05, 0x06, 0x09, 0x0a, 0x54, 0x64, 0x58, 0x94,
    0x98, 0x68, 0xa4, 0xa8, 0x45, 0x46, 0x49, 0x85, 0x89, 0x4a, 0x86, 0x8a, 0x51, 0x52, 0x61, 0x62,
    0x91, 0x92, 0xa1, 0xa2, 0x15, 0x16, 0x25, 0x26, 0x19, 0x1a, 0x29, 0x2a, 0x55, 0x56, 0x65, 0x66,
    0x59, 0x95, 0x99, 0x5a, 0x69, 0x96, 0xa5, 0x6a, 0xa6, 0x9a, 0xa9, 0xaa, 0x00, 0x00, 0x00, 0x00,
    0x33, 0xcc, 0x70, 0xd0, 0xf0, 0x43, 0xc1, 0xc3, 0x34, 0x1c, 0x3c, 0x07, 0x0d, 0x0f, 0x74, 0xdc,
    0xfc, 0x47, 0xcd, 0xcf, 0x73, 0xd1, 0xf3, 0x37, 0x1d, 0x3f, 0x77, 0xdd, 0xff, 0x00, 0x00, 0x00,
    0x00, 0x00, 0x00, 0x00, 0x01, 0x04, 0x10, 0x40, 0x02, 0x08, 0x20, 0x80, 0x21, 0x84, 0x12, 0x48,
];

/// The quarters of a cell that U+2596 to U+259F fill: 1 is the upper left one, 2 the upper right, 4 the lower left, 8 the lower
/// right.
const QUARTERS: [u8; 10] = [4, 8, 1, 13, 9, 7, 11, 2, 6, 14];

/// Whether the pane draws a character itself.
pub(super) const fn is_drawn(ch: char) -> bool {
    matches!(ch, '\u{2500}'..='\u{259f}' | '\u{e0b0}'..='\u{e0b7}')
}

/// Draws a character over a cell. False for one that is left to the font.
pub(super) fn paint(canvas: &mut Canvas, ch: char, cell: Rect, ink: Color, scale: f32) -> bool {
    if !is_drawn(ch) {
        return false;
    }
    let cell = Pixels::new(cell, scale);
    match ch {
        '\u{256d}'..='\u{2573}' => cell.paint_slanted(canvas, ch, ink),
        '\u{2591}'..='\u{2593}' => {
            let shade = (u32::from(ch) - 0x2590) as f32 * 0.25;
            canvas.fill_rect(
                cell.rect([cell.left, cell.top, cell.right, cell.bottom]),
                ink.with_alpha(ink.a * shade),
            );
        }
        '\u{e0b0}'..='\u{e0b7}' => cell.paint_prompt(canvas, ch, ink),
        _ => cell.each_bar(ch, &mut |bar| canvas.fill_rect(cell.rect(bar), ink)),
    }
    true
}

/// A cell in pixels of the display.
#[derive(Clone, Copy)]
struct Pixels {
    left: i32,
    top: i32,
    right: i32,
    bottom: i32,
    thin: i32,
    scale: f32,
}

impl Pixels {
    /// Cells that touch have the same edge, since each edge is rounded by itself.
    fn new(cell: Rect, scale: f32) -> Self {
        let whole = |at: f32| (at * scale).round() as i32;
        Self {
            left: whole(cell.x),
            top: whole(cell.y),
            right: whole(cell.right()),
            bottom: whole(cell.bottom()),
            thin: whole(cell.width * THIN).max(1),
            scale,
        }
    }

    fn rect(&self, [left, top, right, bottom]: [i32; 4]) -> Rect {
        let at = |pixels: i32| pixels as f32 / self.scale;
        Rect::new(at(left), at(top), at(right - left), at(bottom - top))
    }

    fn size(&self) -> [i32; 2] {
        [self.right - self.left, self.bottom - self.top]
    }

    /// Where a thin line through the middle begins, from the left and from the top.
    fn middle(&self) -> [i32; 2] {
        let [wide, high] = self.size();
        [self.left + (wide - self.thin) / 2, self.top + (high - self.thin) / 2]
    }

    const fn width_of(&self, kind: u8) -> i32 {
        if kind == HEAVY { self.thin * 2 } else { self.thin }
    }

    /// The upright bars that a character is made of, as left, top, right and bottom.
    fn each_bar(&self, ch: char, draw: &mut dyn FnMut([i32; 4])) {
        let code = u32::from(ch);
        match code {
            0x2504..=0x250b | 0x254c..=0x254f => self.each_dash(code, draw),
            0x2500..=0x257f => self.each_arm(ARMS[(code - 0x2500) as usize], draw),
            _ => self.each_block(code, draw),
        }
    }

    fn each_dash(&self, code: u32, draw: &mut dyn FnMut([i32; 4])) {
        let count = match code {
            0x2504..=0x2507 => 3,
            0x2508..=0x250b => 4,
            _ => 2,
        };
        let is_upright = code & 2 != 0;
        let width = self.width_of(if code & 1 == 0 { LIGHT } else { HEAVY });
        let [x, y] = self.middle().map(|at| at - (width - self.thin) / 2);
        let long = self.size()[usize::from(is_upright)];
        let gap = (long / (count * 3)).max(1);
        for piece in 0..count {
            let from = long * piece / count + gap / 2;
            let to = long * (piece + 1) / count - (gap - gap / 2);
            draw(if is_upright {
                [x, self.top + from, x + width, self.top + to]
            } else {
                [self.left + from, y, self.left + to, y + width]
            });
        }
    }

    fn each_arm(&self, arms: u8, draw: &mut dyn FnMut([i32; 4])) {
        let [x, y] = self.middle();
        let kind = |at: usize| arms >> (at * 2) & 3;
        for at in (0..4).filter(|at| kind(*at) != 0) {
            // The arms that it crosses: the one before it (up or left) and the one after it.
            let across = [kind((at + 1) % 2), kind((at + 1) % 2 + 2)];
            // Over the whole width of a heavy line, or a corner would have a notch.
            let more = across.map(|kind| self.width_of(kind)).into_iter().max().unwrap_or(self.thin) - self.thin;
            self.each_line(kind(at), kind((at + 2) % 4), across, &mut |aside, from, width| {
                let [near_x, near_y] = [x, y].map(|middle| middle + aside - (width - self.thin) / 2);
                let begins = from - more / 2;
                let ends = self.thin - from + (more - more / 2);
                draw(match at {
                    0 => [self.left, near_y, x + ends, near_y + width],
                    1 => [near_x, self.top, near_x + width, y + ends],
                    2 => [x + begins, near_y, self.right, near_y + width],
                    _ => [near_x, y + begins, near_x + width, self.bottom],
                });
            });
        }
    }

    /// The one or two lines of an arm: how far each is aside of the middle, how far from it it begins, and how wide it is.
    ///
    /// A line begins at the line it ends on. That is the middle, and with a double one there it is the nearer or the farther of
    /// its two, so that corners close and the inside of a crossing stays open.
    fn each_line(&self, kind: u8, opposite: u8, across: [u8; 2], line: &mut dyn FnMut(i32, i32, i32)) {
        let aside = if across.contains(&DOUBLE) { self.thin } else { 0 };
        let (near, far) = (aside, -aside);
        let width = self.width_of(kind);
        if kind != DOUBLE {
            let from = match across {
                _ if opposite != 0 => 0,
                [0, 0] => 0,
                [before, after] if before != 0 && after != 0 => near,
                _ => far,
            };
            return line(0, from, width);
        }
        for side in [0, 1] {
            let from = if across[side] != 0 {
                near
            } else if opposite != 0 || across[1 - side] == 0 {
                0
            } else {
                far
            };
            line(if side == 0 { -self.thin } else { self.thin }, from, width);
        }
    }

    fn each_block(&self, code: u32, draw: &mut dyn FnMut([i32; 4])) {
        let Self {
            left,
            top,
            right,
            bottom,
            ..
        } = *self;
        let [wide, high] = self.size();
        // What is above and what is below fill the cell together, and the least of a cell is a pixel.
        let part = |of: i32, eighths: i32| ((of * eighths + 4) / 8).max(1);
        let rest = |of: i32, eighths: i32| if eighths == 0 { of } else { (of - part(of, eighths)).max(1) };
        match code as i32 {
            0x2580 => draw([left, top, right, top + part(high, 4)]),
            lower @ 0x2581..=0x2588 => draw([left, bottom - rest(high, 0x2588 - lower), right, bottom]),
            narrow @ 0x2589..=0x258f => draw([left, top, left + part(wide, 0x2590 - narrow), bottom]),
            0x2590 => draw([left + part(wide, 4), top, right, bottom]),
            0x2594 => draw([left, top, right, top + part(high, 1)]),
            0x2595 => draw([right - part(wide, 1), top, right, bottom]),
            quarters => {
                let filled = usize::try_from(quarters - 0x2596)
                    .ok()
                    .and_then(|at| QUARTERS.get(at))
                    .copied()
                    .unwrap_or(0);
                let (x, y) = (left + part(wide, 4), top + part(high, 4));
                let places = [
                    [left, top, x, y],
                    [x, top, right, y],
                    [left, y, x, bottom],
                    [x, y, right, bottom],
                ];
                for (at, place) in places.into_iter().enumerate() {
                    if filled >> at & 1 != 0 {
                        draw(place);
                    }
                }
            }
        }
    }

    /// Round corners and slanted lines.
    fn paint_slanted(&self, canvas: &mut Canvas, ch: char, ink: Color) {
        let at = |x: f32, y: f32| Vec2::new(x, y) / self.scale;
        let [left, top, right, bottom] = [self.left, self.top, self.right, self.bottom].map(|at| at as f32);
        let width = self.thin as f32 / self.scale;
        // Where the corner goes to.
        let [to_right, down] = match ch {
            '\u{256d}' => [true, true],
            '\u{256e}' => [false, true],
            '\u{256f}' => [false, false],
            '\u{2570}' => [true, false],
            _ => {
                if ch != '\u{2572}' {
                    canvas.line(at(right, top), at(left, bottom), width, ink);
                }
                if ch != '\u{2571}' {
                    canvas.line(at(left, top), at(right, bottom), width, ink);
                }
                return;
            }
        };
        let [x, y] = self.middle();
        let half = self.thin as f32 * 0.5;
        let middle = Vec2::new(x as f32 + half, y as f32 + half);
        let [wide, high] = self.size();
        let radius = (wide.min(high) / 2) as f32;
        let sign = |is_ahead: bool| if is_ahead { 1.0 } else { -1.0 };
        let towards = Vec2::new(sign(to_right), sign(down));
        let points: [Vec2; PIECES + 1] = std::array::from_fn(|piece| {
            let turn = piece as f32 / PIECES as f32 * FRAC_PI_2;
            (middle + towards * radius * (Vec2::ONE - Vec2::new(turn.cos(), turn.sin()))) / self.scale
        });
        canvas.polyline(&points, width, ink);
        // What is straight stays sharp. In a cell that is wider than high it is the line to the side.
        let reach = (radius as i32, radius as i32);
        let upright = if down {
            [x, y + reach.1, x + self.thin, self.bottom]
        } else {
            [x, self.top, x + self.thin, y + self.thin - reach.1]
        };
        let level = if to_right {
            [x + reach.0, y, self.right, y + self.thin]
        } else {
            [self.left, y, x + self.thin - reach.0, y + self.thin]
        };
        for bar in [upright, level].into_iter().filter(|bar| bar[0] < bar[2] && bar[1] < bar[3]) {
            canvas.fill_rect(self.rect(bar), ink);
        }
    }

    /// The arrows and round caps that prompts are put together with, filled and as a line.
    fn paint_prompt(&self, canvas: &mut Canvas, ch: char, ink: Color) {
        let code = u32::from(ch) - 0xe0b0;
        let [is_round, is_left, is_line] = [code & 4 != 0, code & 2 != 0, code & 1 != 0];
        let [left, top, right, bottom] = [self.left, self.top, self.right, self.bottom].map(|at| at as f32 / self.scale);
        let (flat, tip) = if is_left { (right, left) } else { (left, right) };
        let middle = (top + bottom) * 0.5;
        let mut points = [Vec2::ZERO; PIECES * 2 + 1];
        let points = if is_round {
            for (piece, point) in points.iter_mut().enumerate() {
                let turn = piece as f32 / PIECES as f32 * FRAC_PI_2;
                *point = Vec2::new(flat + (tip - flat) * turn.sin(), middle - (bottom - top) * 0.5 * turn.cos());
            }
            &points[..]
        } else {
            points[..3].copy_from_slice(&[Vec2::new(flat, top), Vec2::new(tip, middle), Vec2::new(flat, bottom)]);
            &points[..3]
        };
        if !is_line {
            canvas.fill_convex_polygon(points, ink);
        }
        // The line also smooths the edge of what is filled.
        canvas.polyline(points, self.thin as f32 / self.scale, ink);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const WIDE: i32 = 11;
    const HIGH: i32 = 21;

    /// The pixels of a cell that a character fills, by row and column.
    fn filled(ch: char) -> Vec<Vec<bool>> {
        let cell = Pixels::new(Rect::new(0.0, 0.0, WIDE as f32, HIGH as f32), 1.0);
        let mut pixels = vec![vec![false; WIDE as usize]; HIGH as usize];
        cell.each_bar(ch, &mut |[left, top, right, bottom]| {
            assert!(
                0 <= left && left < right && right <= WIDE && 0 <= top && top < bottom && bottom <= HIGH,
                "{ch} leaves its cell"
            );
            for row in &mut pixels[top as usize..bottom as usize] {
                row[left as usize..right as usize].fill(true);
            }
        });
        pixels
    }

    /// Whether anything is filled at the left, the upper, the right and the lower edge.
    fn edges(pixels: &[Vec<bool>]) -> [bool; 4] {
        let column = |at: usize| pixels.iter().any(|row| row[at]);
        let row = |at: usize| pixels[at].contains(&true);
        [column(0), row(0), column(WIDE as usize - 1), row(HIGH as usize - 1)]
    }

    /// Into how many pieces that don't touch the filled pixels fall.
    fn pieces(mut pixels: Vec<Vec<bool>>) -> usize {
        let mut count = 0;
        while let Some(start) = pixels
            .iter()
            .enumerate()
            .find_map(|(y, row)| Some((row.iter().position(|is| *is)?, y)))
        {
            count += 1;
            let mut open = vec![start];
            while let Some((x, y)) = open.pop() {
                if !pixels.get(y).and_then(|row| row.get(x)).copied().unwrap_or(false) {
                    continue;
                }
                pixels[y][x] = false;
                open.extend([(x + 1, y), (x.wrapping_sub(1), y), (x, y + 1), (x, y.wrapping_sub(1))]);
            }
        }
        count
    }

    fn boxes() -> impl Iterator<Item = (char, u8)> {
        ('\u{2500}'..='\u{257f}').zip(ARMS).filter(|(_, arms)| *arms != 0)
    }

    #[test]
    fn a_line_goes_to_the_edge_where_its_neighbor_goes_on() {
        for (ch, arms) in boxes() {
            let wanted = [0, 1, 2, 3].map(|at| arms >> (at * 2) & 3 != 0);
            assert_eq!(edges(&filled(ch)), wanted, "{ch}");
        }
    }

    #[test]
    fn the_lines_of_a_corner_meet() {
        for (ch, arms) in boxes() {
            let is_double = [0, 1, 2, 3].iter().any(|at| arms >> (at * 2) & 3 == DOUBLE);
            if !is_double {
                assert_eq!(pieces(filled(ch)), 1, "{ch}");
            }
        }
        // Of two lines beside each other each goes on as one, and a crossing leaves its four corners.
        for (ch, count) in [
            ('═', 2),
            ('╔', 2),
            ('╝', 2),
            ('╠', 3),
            ('╦', 3),
            ('╬', 4),
            ('╒', 1),
            ('╖', 1),
            ('╪', 1),
            ('╫', 1),
            ('╤', 2),
            ('╟', 2),
        ] {
            assert_eq!(pieces(filled(ch)), count, "{ch}");
        }
    }

    #[test]
    fn a_block_fills_its_part_of_the_cell() {
        let share = |ch: char| filled(ch).iter().flatten().filter(|is| **is).count() as f32 / (WIDE * HIGH) as f32;
        for (ch, wanted) in [
            ('█', 1.0),
            ('▀', 0.5),
            ('▄', 0.5),
            ('▌', 0.5),
            ('▐', 0.5),
            ('▂', 0.25),
            ('▚', 0.5),
            ('▟', 0.75),
            ('▏', 0.125),
        ] {
            assert!((share(ch) - wanted).abs() < 0.06, "{ch} fills {}", share(ch));
        }
        // Two halves leave no row between them.
        let halves = filled('▀').iter().zip(filled('▄')).all(|(upper, lower)| upper[0] != lower[0]);
        assert!(halves);
    }

    #[test]
    fn all_of_them_are_drawn_at_every_size() {
        let mut canvas = Canvas::new();
        for scale in [1.0, 1.5, 2.0] {
            for ch in ('\u{2500}'..='\u{259f}').chain('\u{e0b0}'..='\u{e0b7}') {
                let before = (canvas.len(), canvas.mesh_vertex_count());
                assert!(paint(&mut canvas, ch, Rect::new(3.3, 5.0, 8.7, 20.0), Color::WHITE, scale));
                assert_ne!((canvas.len(), canvas.mesh_vertex_count()), before, "{ch} at {scale}");
            }
        }
        assert!(!paint(&mut canvas, 'a', Rect::new(0.0, 0.0, 8.0, 20.0), Color::WHITE, 1.0));
    }
}
