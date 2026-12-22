//! Silhouette and polygon text wrap-around regions (`UIWrapShape` / `UIWrapArea` parity)
//! plus horizontal interval subtraction helpers for flowing text around sprites, circles,
//! or arbitrary polygon obstacles.

use glam::Vec2;

use crate::{Canvas, Color, Image, Rect};

/// Minimum pixel alpha (out of 255) considered opaque enough to block text (`UIWrapShape.SOLID`).
pub const SOLID: u8 = 32;

/// Horizontal silhouette of a shape as normalized `[0.0..=1.0]` row spans (`left`, `right`)
/// from top row (`0`) to bottom row (`rows - 1`). Empty rows encode `left > right`.
#[derive(Clone, Debug, PartialEq)]
pub struct WrapShape {
    left: Vec<f32>,
    right: Vec<f32>,
}

/// A positioned wrap obstacle with a rounded margin around its silhouette (`UIWrapArea`).
#[derive(Clone, Debug, PartialEq)]
pub struct WrapArea {
    pub shape: WrapShape,
    pub bounds: Rect,
    pub margin: f32,
}

impl WrapArea {
    #[must_use]
    pub const fn new(shape: WrapShape, bounds: Rect, margin: f32) -> Self {
        Self {
            shape,
            bounds,
            margin,
        }
    }
}

/// Unobstructed horizontal segment on a text line after subtracting [`WrapArea`] obstacles.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TextBand {
    pub x: f32,
    pub width: f32,
    pub top: f32,
    pub bottom: f32,
}

impl TextBand {
    #[must_use]
    pub fn rect(self) -> Rect {
        Rect::new(
            self.x,
            self.top,
            self.width,
            (self.bottom - self.top).max(0.0),
        )
    }
}

impl WrapShape {
    /// Solid rectangle filling 100% of whatever box it is placed in (`UIWrapShape.Box()`).
    #[must_use]
    pub fn box_shape() -> Self {
        Self {
            left: vec![0.0],
            right: vec![1.0],
        }
    }

    /// Circular silhouette discretized into `rows` horizontal slices.
    #[must_use]
    pub fn from_circle(rows: u32) -> Self {
        let count = rows.max(1) as usize;
        let mut left = Vec::with_capacity(count);
        let mut right = Vec::with_capacity(count);
        for row in 0..count {
            let y_norm = ((row as f32 + 0.5) / count as f32) * 2.0 - 1.0;
            let half = (1.0 - y_norm * y_norm).max(0.0).sqrt() * 0.5;
            left.push((0.5 - half).clamp(0.0, 1.0));
            right.push((0.5 + half).clamp(0.0, 1.0));
        }
        Self { left, right }
    }

    /// Extracts per-row opaque horizontal extent from RGBA pixels (`UIWrapShape.FromPixels`).
    #[must_use]
    pub fn from_rgba(rgba: &[u8], width: u32, height: u32, solid: u8) -> Self {
        let w = width as usize;
        let h = height as usize;
        if w == 0 || h == 0 || rgba.len() < w.saturating_mul(h).saturating_mul(4) {
            return Self {
                left: Vec::new(),
                right: Vec::new(),
            };
        }

        let mut left = Vec::with_capacity(h);
        let mut right = Vec::with_capacity(h);
        let wf = w as f32;
        for y in 0..h {
            let mut from: Option<usize> = None;
            let mut to = 0usize;
            let row = y * w * 4;
            for x in 0..w {
                if rgba[row + x * 4 + 3] < solid {
                    continue;
                }
                if from.is_none() {
                    from = Some(x);
                }
                to = x;
            }
            match from {
                Some(f) => {
                    left.push(f as f32 / wf);
                    right.push((to + 1) as f32 / wf);
                }
                None => {
                    left.push(1.0);
                    right.push(0.0);
                }
            }
        }
        Self { left, right }
    }

    /// Extracts a wrap silhouette from an [`Image`]'s RGBA alpha channel.
    #[must_use]
    pub fn from_image(image: &Image, solid: u8) -> Self {
        Self::from_rgba(&image.rgba(), image.width(), image.height(), solid)
    }

    /// Rasterizes a closed simple polygon (`points`) inside `bounds` into `rows` horizontal spans.
    #[must_use]
    pub fn from_polygon(points: &[Vec2], bounds: Rect, rows: u32) -> Self {
        let count = rows.max(1) as usize;
        if points.len() < 3 || bounds.is_empty() {
            return Self {
                left: Vec::new(),
                right: Vec::new(),
            };
        }

        let mut left = vec![1.0f32; count];
        let mut right = vec![0.0f32; count];
        let inv_w = 1.0 / bounds.width;
        let row_h = bounds.height / count as f32;
        let mut xs = Vec::with_capacity(points.len());

        for r in 0..count {
            let y_mid = bounds.y + (r as f32 + 0.5) * row_h;
            xs.clear();
            for i in 0..points.len() {
                let a = points[i];
                let b = points[(i + 1) % points.len()];
                if (a.y <= y_mid && b.y > y_mid) || (b.y <= y_mid && a.y > y_mid) {
                    let t = (y_mid - a.y) / (b.y - a.y);
                    xs.push(a.x + t * (b.x - a.x));
                }
            }
            if let (Some(&min_x), Some(&max_x)) = (
                xs.iter().min_by(|a, b| a.total_cmp(b)),
                xs.iter().max_by(|a, b| a.total_cmp(b)),
            ) {
                let l = ((min_x - bounds.x) * inv_w).clamp(0.0, 1.0);
                let r_norm = ((max_x - bounds.x) * inv_w).clamp(0.0, 1.0);
                if r_norm >= l {
                    left[r] = l;
                    right[r] = r_norm;
                }
            }
        }

        Self { left, right }
    }

    #[must_use]
    pub fn rows(&self) -> usize {
        self.left.len()
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.left.is_empty()
    }

    /// Returns normalized `[left, right]` shares for `row` if non-empty.
    #[must_use]
    pub fn row_span(&self, row: usize) -> Option<(f32, f32)> {
        let l = *self.left.get(row)?;
        let r = *self.right.get(row)?;
        (l <= r).then_some((l, r))
    }

    /// Horizontal blocked range `[from, to]` across the vertical Y-down band `[y0, y1]` inside `placed`,
    /// offset outward by a circular `margin` (mirrors `UIWrapShape.Across` in canvas coordinates).
    #[must_use]
    pub fn across(&self, placed: Rect, y0: f32, y1: f32, margin: f32) -> Option<(f32, f32)> {
        let top = y0.min(y1);
        let bottom = y0.max(y1);
        let margin = margin.max(0.0);
        let rows = self.rows();
        if rows == 0
            || placed.width <= 0.0
            || placed.height <= 0.0
            || bottom + margin <= placed.top()
            || top - margin >= placed.bottom()
        {
            return None;
        }

        let row_h = placed.height / rows as f32;
        let first_row = (((top - margin - placed.y) / row_h).floor() as isize)
            .clamp(0, rows as isize - 1) as usize;
        let last_row = (((bottom + margin - placed.y) / row_h).ceil() as isize - 1)
            .clamp(0, rows as isize - 1) as usize;

        let mut from = f32::MAX;
        let mut to = f32::MIN;
        for row in first_row..=last_row {
            if self.left[row] > self.right[row] {
                continue;
            }
            let row_top = placed.y + (row as f32) * row_h;
            let row_bottom = row_top + row_h;
            let apart = if row_bottom <= top {
                top - row_bottom
            } else if row_top >= bottom {
                row_top - bottom
            } else {
                0.0
            };
            if apart > margin {
                continue;
            }
            let reach = if margin > 0.0 {
                (margin * margin - apart * apart).max(0.0).sqrt()
            } else {
                0.0
            };
            from = from.min(placed.x + self.left[row] * placed.width - reach);
            to = to.max(placed.x + self.right[row] * placed.width + reach);
        }

        (to >= from).then_some((from, to))
    }

    /// Y-up variant matching C# `UIWrapShape.Across(UIRect placed, float bottom, float top, float margin)`.
    #[must_use]
    pub fn across_y_up(
        &self,
        placed_min: Vec2,
        placed_max: Vec2,
        bottom: f32,
        top: f32,
        margin: f32,
    ) -> Option<(f32, f32)> {
        let width = placed_max.x - placed_min.x;
        let height = placed_max.y - placed_min.y;
        let rows = self.rows();
        let margin = margin.max(0.0);
        if rows == 0
            || width <= 0.0
            || height <= 0.0
            || top + margin <= placed_min.y
            || bottom - margin >= placed_max.y
        {
            return None;
        }

        let row_h = height / rows as f32;
        let first_row =
            (((placed_max.y - top - margin) / row_h) as isize).clamp(0, rows as isize - 1) as usize;
        let last_row = (((placed_max.y - bottom + margin) / row_h).ceil() as isize - 1)
            .clamp(0, rows as isize - 1) as usize;

        let mut from = f32::MAX;
        let mut to = f32::MIN;
        for row in first_row..=last_row {
            if self.left[row] > self.right[row] {
                continue;
            }
            let row_top = placed_max.y - (row as f32) * row_h;
            let row_bottom = row_top - row_h;
            let apart = if row_bottom >= top {
                row_bottom - top
            } else if bottom >= row_top {
                bottom - row_top
            } else {
                0.0
            };
            if apart > margin {
                continue;
            }
            let reach = if margin > 0.0 {
                (margin * margin - apart * apart).max(0.0).sqrt()
            } else {
                0.0
            };
            from = from.min(placed_min.x + self.left[row] * width - reach);
            to = to.max(placed_min.x + self.right[row] * width + reach);
        }

        (to >= from).then_some((from, to))
    }

    /// Builds a closed outer silhouette polygon in `placed` coordinates, expanded horizontally by `margin`.
    #[must_use]
    pub fn silhouette_polygon(&self, placed: Rect, margin: f32) -> Vec<Vec2> {
        let rows = self.rows();
        if rows == 0 || placed.is_empty() {
            return Vec::new();
        }
        let m = margin.max(0.0);
        let row_h = placed.height / rows as f32;
        let mut right_edge: Vec<Vec2> = Vec::with_capacity(rows);
        let mut left_edge: Vec<Vec2> = Vec::with_capacity(rows);

        for row in 0..rows {
            if self.left[row] > self.right[row] {
                continue;
            }
            let y_top = placed.y + (row as f32) * row_h;
            let y_bot = y_top + row_h;
            let x_l = placed.x + self.left[row] * placed.width - m;
            let x_r = placed.x + self.right[row] * placed.width + m;

            if let Some(last) = right_edge.last_mut()
                && (last.x - x_r).abs() <= f32::EPSILON
                && (last.y - y_top).abs() <= 1.0e-3
            {
                last.y = y_bot;
            } else {
                right_edge.push(Vec2::new(x_r, y_top));
                right_edge.push(Vec2::new(x_r, y_bot));
            }

            if let Some(last) = left_edge.last_mut()
                && (last.x - x_l).abs() <= f32::EPSILON
                && (last.y - y_top).abs() <= 1.0e-3
            {
                last.y = y_bot;
            } else {
                left_edge.push(Vec2::new(x_l, y_top));
                left_edge.push(Vec2::new(x_l, y_bot));
            }
        }

        if right_edge.is_empty() {
            return Vec::new();
        }
        let mut poly = Vec::with_capacity(right_edge.len() + left_edge.len());
        poly.extend(right_edge);
        poly.extend(left_edge.into_iter().rev());
        poly
    }

    /// Fills the wrap region silhouette onto `canvas` via ear-clipped polygon tessellation.
    pub fn draw_region(&self, canvas: &mut Canvas, placed: Rect, margin: f32, color: Color) {
        let poly = self.silhouette_polygon(placed, margin);
        if poly.len() >= 3 {
            canvas.fill_polygon(&poly, color);
        }
    }

    /// Strokes the wrap region silhouette onto `canvas`.
    pub fn draw_outline(
        &self,
        canvas: &mut Canvas,
        placed: Rect,
        margin: f32,
        width: f32,
        color: Color,
    ) {
        let poly = self.silhouette_polygon(placed, margin);
        if poly.len() >= 2 && width > 0.0 {
            canvas.stroke_polyline(&poly, width, color, true);
        }
    }
}

/// Computes unobstructed `[start_x, end_x]` intervals on `[line_left, line_right]` across
/// `[band_top, band_bottom]` after subtracting all intersecting [`WrapArea`] obstacles.
#[must_use]
pub fn available_spans(
    line_left: f32,
    line_right: f32,
    band_top: f32,
    band_bottom: f32,
    areas: &[WrapArea],
) -> Vec<(f32, f32)> {
    if line_right <= line_left {
        return Vec::new();
    }
    let mut intervals = vec![(line_left, line_right)];
    let mut next = Vec::new();

    for area in areas {
        let Some((block_from, block_to)) =
            area.shape
                .across(area.bounds, band_top, band_bottom, area.margin)
        else {
            continue;
        };
        if block_to <= block_from {
            continue;
        }
        next.clear();
        for &(s, e) in &intervals {
            if block_to <= s || block_from >= e {
                next.push((s, e));
            } else {
                if block_from > s {
                    next.push((s, block_from));
                }
                if block_to < e {
                    next.push((block_to, e));
                }
            }
        }
        std::mem::swap(&mut intervals, &mut next);
        if intervals.is_empty() {
            break;
        }
    }
    intervals
}

/// Splits a text box vertically by `line_height` rows and emits unobstructed [`TextBand`] runs
/// wider than `min_span_width` around all `areas`.
#[must_use]
pub fn flow_text_bands(
    box_rect: Rect,
    line_height: f32,
    min_span_width: f32,
    areas: &[WrapArea],
) -> Vec<TextBand> {
    if box_rect.is_empty() || line_height <= 0.0 || !line_height.is_finite() {
        return Vec::new();
    }
    let min_w = min_span_width.max(1.0);
    let mut bands = Vec::new();
    let mut y = box_rect.y;
    let max_y = box_rect.bottom();

    while y + line_height <= max_y + 0.01 {
        let bot = (y + line_height).min(max_y);
        for (s, e) in available_spans(box_rect.x, box_rect.right(), y, bot, areas) {
            let w = e - s;
            if w >= min_w {
                bands.push(TextBand {
                    x: s,
                    width: w,
                    top: y,
                    bottom: bot,
                });
            }
        }
        y += line_height;
    }
    bands
}
