use crate::{BlendMode, Canvas, Color, Rect};
use bytemuck::{Pod, Zeroable};
use glam::{Affine2, Vec2};
use std::f32::consts::TAU;

/// Returns points along a circular arc centered at `center`.
///
/// `start_angle` and `end_angle` are radians. When `end_angle` is less than
/// `start_angle`, the arc sweeps clockwise. `segments` is clamped to at least 1.
pub fn arc_points(
    center: Vec2,
    radius: f32,
    start_angle: f32,
    end_angle: f32,
    segments: usize,
) -> Vec<Vec2> {
    let mut points = Vec::new();
    arc_points_into(
        &mut points,
        center,
        radius,
        start_angle,
        end_angle,
        segments,
    );
    points
}

/// [`arc_points`] into a vector that is cleared first, so a caller can reuse its storage.
pub(crate) fn arc_points_into(
    out: &mut Vec<Vec2>,
    center: Vec2,
    radius: f32,
    start_angle: f32,
    end_angle: f32,
    segments: usize,
) {
    let segments = segments.max(1);
    let step = (end_angle - start_angle) / segments as f32;
    out.clear();
    out.extend((0..=segments).map(|i| {
        let angle = start_angle + step * i as f32;
        center + Vec2::new(angle.cos(), angle.sin()) * radius
    }));
}

/// Returns points along an ellipse centered at `center` with axis radii `radii`.
///
/// Angles are radians. `segments` is clamped to at least 3.
pub fn ellipse_points(
    center: Vec2,
    radii: Vec2,
    start_angle: f32,
    end_angle: f32,
    segments: usize,
) -> Vec<Vec2> {
    let mut points = Vec::new();
    ellipse_points_into(&mut points, center, radii, start_angle, end_angle, segments);
    points
}

fn ellipse_points_into(
    out: &mut Vec<Vec2>,
    center: Vec2,
    radii: Vec2,
    start_angle: f32,
    end_angle: f32,
    segments: usize,
) {
    let segments = segments.max(3);
    let step = (end_angle - start_angle) / segments as f32;
    out.clear();
    out.extend((0..=segments).map(|i| {
        let angle = start_angle + step * i as f32;
        center + Vec2::new(angle.cos() * radii.x, angle.sin() * radii.y)
    }));
}

pub fn quadratic_bezier_point(p0: Vec2, p1: Vec2, p2: Vec2, t: f32) -> Vec2 {
    let mt = 1.0 - t;
    p0 * (mt * mt) + p1 * (2.0 * mt * t) + p2 * (t * t)
}

/// Returns points along a quadratic bezier curve.
///
/// `segments` is clamped to at least 1.
pub fn quadratic_bezier_points(p0: Vec2, p1: Vec2, p2: Vec2, segments: usize) -> Vec<Vec2> {
    let mut points = Vec::new();
    quadratic_bezier_points_into(&mut points, p0, p1, p2, segments);
    points
}

fn quadratic_bezier_points_into(
    out: &mut Vec<Vec2>,
    p0: Vec2,
    p1: Vec2,
    p2: Vec2,
    segments: usize,
) {
    let segments = segments.max(1);
    out.clear();
    out.extend(
        (0..=segments).map(|i| quadratic_bezier_point(p0, p1, p2, i as f32 / segments as f32)),
    );
}

pub fn cubic_bezier_point(p0: Vec2, p1: Vec2, p2: Vec2, p3: Vec2, t: f32) -> Vec2 {
    let mt = 1.0 - t;
    p0 * (mt * mt * mt) + p1 * (3.0 * mt * mt * t) + p2 * (3.0 * mt * t * t) + p3 * (t * t * t)
}

/// Returns points along a cubic bezier curve.
///
/// `segments` is clamped to at least 1.
pub fn cubic_bezier_points(p0: Vec2, p1: Vec2, p2: Vec2, p3: Vec2, segments: usize) -> Vec<Vec2> {
    let mut points = Vec::new();
    cubic_bezier_points_into(&mut points, p0, p1, p2, p3, segments);
    points
}

fn cubic_bezier_points_into(
    out: &mut Vec<Vec2>,
    p0: Vec2,
    p1: Vec2,
    p2: Vec2,
    p3: Vec2,
    segments: usize,
) {
    let segments = segments.max(1);
    out.clear();
    out.extend(
        (0..=segments).map(|i| cubic_bezier_point(p0, p1, p2, p3, i as f32 / segments as f32)),
    );
}

/// Segments of a full circle, for a radius in output pixels.
pub(crate) fn tessellation_segments_for_radius(radius: f32) -> usize {
    // Approximate a circle within a quarter of a pixel.
    let angle = (1.0 - 0.25 / radius.abs().max(0.25)).acos();
    ((TAU / (2.0 * angle)).ceil() as usize).clamp(16, 512)
}

fn tessellation_segments_for_curve(length_hint: f32) -> usize {
    ((length_hint.abs() * 0.15).ceil() as usize).clamp(8, 96)
}

/// A dash pattern that would take more dashes than this along a stroke is drawn solid, a
/// pattern a hundredth of a pixel long would otherwise stall a frame on one long line.
const MAX_DASHES: f32 = 8192.;

fn normalize_dash(dash: f32, gap: f32) -> Option<(f32, f32)> {
    let dash = if dash.is_finite() { dash.max(0.0) } else { 0.0 };
    let gap = if gap.is_finite() { gap.max(0.0) } else { 0.0 };
    if dash <= 0.0 || dash + gap <= f32::EPSILON {
        return None;
    }
    Some((dash, if gap <= 0.0 { dash } else { gap }))
}

impl Canvas {
    /// Strokes a straight line as alternating dash/gap segments.
    ///
    /// `offset` shifts the dash pattern along the line. Non-positive or invalid
    /// dash/gap values fall back to a solid line.
    pub fn dashed_line(
        &mut self,
        from: Vec2,
        to: Vec2,
        width: f32,
        color: Color,
        dash: f32,
        gap: f32,
        offset: f32,
    ) {
        let delta = to - from;
        let len = delta.length();
        if len <= f32::EPSILON || width <= 0.0 {
            return;
        }
        let Some((dash, gap)) = normalize_dash(dash, gap) else {
            self.line(from, to, width, color);
            return;
        };
        if len / (dash + gap) > MAX_DASHES {
            self.line(from, to, width, color);
            return;
        }
        let dir = delta / len;
        let period = dash + gap;
        let mut t = -((offset % period) + period) % period;
        while t < len {
            let start = t.max(0.0);
            let end = (t + dash).min(len);
            if end > start {
                self.line(from + dir * start, from + dir * end, width, color);
            }
            if t + period <= t {
                break;
            }
            t += period;
        }
    }

    /// Strokes a polyline as alternating dash/gap segments, keeping the dash
    /// pattern continuous across vertices.
    pub fn dashed_polyline(
        &mut self,
        points: &[Vec2],
        width: f32,
        color: Color,
        dash: f32,
        gap: f32,
        offset: f32,
    ) {
        if points.len() < 2 || width <= 0.0 {
            return;
        }
        let Some((dash, gap)) = normalize_dash(dash, gap) else {
            self.polyline(points, width, color);
            return;
        };

        let period = dash + gap;
        let length: f32 = points.windows(2).map(|w| (w[1] - w[0]).length()).sum();
        if !(length / period <= MAX_DASHES) {
            self.polyline(points, width, color);
            return;
        }
        let pattern_pos = ((offset % period) + period) % period;
        let mut drawing = pattern_pos < dash;
        let mut remaining = if drawing {
            dash - pattern_pos
        } else {
            period - pattern_pos
        };

        for pair in points.windows(2) {
            let mut from = pair[0];
            let to = pair[1];
            let delta = to - from;
            let seg_len = delta.length();
            if seg_len <= f32::EPSILON {
                continue;
            }
            let dir = delta / seg_len;
            let mut left = seg_len;
            while left > f32::EPSILON {
                let step = remaining.min(left);
                if left - step >= left {
                    break;
                }
                let next = from + dir * step;
                if drawing {
                    self.line(from, next, width, color);
                }
                from = next;
                left -= step;
                remaining -= step;
                if remaining <= f32::EPSILON {
                    drawing = !drawing;
                    remaining = if drawing { dash } else { gap };
                }
            }
        }
    }

    /// Strokes a circular arc.
    ///
    /// Angles are radians. A negative sweep (end < start) is preserved.
    pub fn stroke_arc(
        &mut self,
        center: Vec2,
        radius: f32,
        start_angle: f32,
        end_angle: f32,
        width: f32,
        color: Color,
    ) {
        if radius <= 0.0 || width <= 0.0 || !radius.is_finite() {
            return;
        }
        let sweep = end_angle - start_angle;
        if !sweep.is_finite() || sweep.abs() <= f32::EPSILON {
            return;
        }
        let segments = ((self.circle_segments(radius) as f32) * (sweep.abs() / TAU))
            .ceil()
            .clamp(1.0, 4096.0) as usize;
        let mut points = std::mem::take(&mut self.points);
        arc_points_into(
            &mut points,
            center,
            radius,
            start_angle,
            end_angle,
            segments,
        );
        self.polyline(&points, width, color);
        self.points = points;
    }

    /// Strokes a full circle outline.
    pub fn stroke_circle(&mut self, center: Vec2, radius: f32, width: f32, color: Color) {
        if radius <= 0.0 || width <= 0.0 {
            return;
        }
        let segments = self.circle_segments(radius);
        let mut points = std::mem::take(&mut self.points);
        arc_points_into(&mut points, center, radius, 0.0, TAU, segments);
        self.polyline(&points, width, color);
        self.points = points;
    }

    /// Strokes an ellipse outline.
    pub fn stroke_ellipse(&mut self, center: Vec2, radii: Vec2, width: f32, color: Color) {
        let rx = radii.x.abs();
        let ry = radii.y.abs();
        if rx <= 0.0 || ry <= 0.0 || width <= 0.0 {
            return;
        }
        let segments = self.circle_segments(rx.max(ry));
        let mut points = std::mem::take(&mut self.points);
        ellipse_points_into(&mut points, center, Vec2::new(rx, ry), 0.0, TAU, segments);
        self.polyline(&points, width, color);
        self.points = points;
    }

    /// Strokes a circular arc using a dashed pattern.
    pub fn dashed_arc(
        &mut self,
        center: Vec2,
        radius: f32,
        start_angle: f32,
        end_angle: f32,
        width: f32,
        color: Color,
        dash: f32,
        gap: f32,
        offset: f32,
    ) {
        if radius <= 0.0 || width <= 0.0 || !radius.is_finite() {
            return;
        }
        let sweep = end_angle - start_angle;
        if !sweep.is_finite() || sweep.abs() <= f32::EPSILON {
            return;
        }
        let segments = ((self.circle_segments(radius) as f32) * (sweep.abs() / TAU))
            .ceil()
            .clamp(1.0, 4096.0) as usize;
        let mut points = std::mem::take(&mut self.points);
        arc_points_into(
            &mut points,
            center,
            radius,
            start_angle,
            end_angle,
            segments,
        );
        self.dashed_polyline(&points, width, color, dash, gap, offset);
        self.points = points;
    }

    /// Strokes a quadratic bezier curve.
    pub fn stroke_quadratic_bezier(
        &mut self,
        p0: Vec2,
        p1: Vec2,
        p2: Vec2,
        width: f32,
        color: Color,
    ) {
        let approx_len = ((p1 - p0).length() + (p2 - p1).length()) * self.scale_hint();
        let segments = tessellation_segments_for_curve(approx_len);
        let mut points = std::mem::take(&mut self.points);
        quadratic_bezier_points_into(&mut points, p0, p1, p2, segments);
        self.polyline(&points, width, color);
        self.points = points;
    }

    /// Strokes a cubic bezier curve.
    pub fn stroke_cubic_bezier(
        &mut self,
        p0: Vec2,
        p1: Vec2,
        p2: Vec2,
        p3: Vec2,
        width: f32,
        color: Color,
    ) {
        let approx_len =
            ((p1 - p0).length() + (p2 - p1).length() + (p3 - p2).length()) * self.scale_hint();
        let segments = tessellation_segments_for_curve(approx_len);
        let mut points = std::mem::take(&mut self.points);
        cubic_bezier_points_into(&mut points, p0, p1, p2, p3, segments);
        self.polyline(&points, width, color);
        self.points = points;
    }

    /// Strokes a cubic bezier curve using a dashed pattern.
    pub fn dashed_cubic_bezier(
        &mut self,
        p0: Vec2,
        p1: Vec2,
        p2: Vec2,
        p3: Vec2,
        width: f32,
        color: Color,
        dash: f32,
        gap: f32,
        offset: f32,
    ) {
        let approx_len =
            ((p1 - p0).length() + (p2 - p1).length() + (p3 - p2).length()) * self.scale_hint();
        let segments = tessellation_segments_for_curve(approx_len);
        let mut points = std::mem::take(&mut self.points);
        cubic_bezier_points_into(&mut points, p0, p1, p2, p3, segments);
        self.dashed_polyline(&points, width, color, dash, gap, offset);
        self.points = points;
    }

    /// Strokes a polyline and optionally closes it (alias to the Canvas built-in).
    pub fn stroke_polyline_closed(
        &mut self,
        points: &[Vec2],
        width: f32,
        color: Color,
        closed: bool,
    ) {
        self.stroke_polyline(points, width, color, closed);
    }

    /// Strokes a regular polygon centered at `center`.
    ///
    /// `sides` is clamped to at least 3. `rotation` is radians.
    pub fn stroke_regular_polygon(
        &mut self,
        center: Vec2,
        radius: f32,
        sides: usize,
        rotation: f32,
        width: f32,
        color: Color,
    ) {
        if sides < 3 {
            return;
        }
        if radius <= 0.0 || width <= 0.0 {
            return;
        }
        let mut points = Vec::with_capacity(sides);
        for i in 0..sides {
            let angle = rotation + TAU * (i as f32) / (sides as f32);
            points.push(center + Vec2::new(angle.cos(), angle.sin()) * radius);
        }
        self.stroke_polyline(&points, width, color, true);
    }

    /// Strokes a triangle outline.
    pub fn stroke_triangle(&mut self, a: Vec2, b: Vec2, c: Vec2, width: f32, color: Color) {
        let points = [a, b, c];
        self.stroke_polyline(&points, width, color, true);
    }

    /// Draws an arrow from `from` to `to` with a filled triangular head.
    ///
    /// `head` is the head length in logical pixels. The head shrinks for short arrows.
    pub fn arrow(&mut self, from: Vec2, to: Vec2, width: f32, color: Color, head: f32) {
        let delta = to - from;
        let len = delta.length();
        if len <= f32::EPSILON || width <= 0.0 {
            return;
        }
        let dir = delta / len;
        let head = head.max(width * 2.0).min(len * 0.4);
        let shaft_end = to - dir * head;
        self.line(from, shaft_end, width, color);

        let perp = Vec2::new(-dir.y, dir.x) * (head * 0.5);
        let left = shaft_end + perp;
        let right = shaft_end - perp;
        self.fill_triangle(left, to, right, color);
    }

    /// Draws a plus/cross marker centered at `center`.
    pub fn cross(&mut self, center: Vec2, size: f32, width: f32, color: Color) {
        let half = size.abs() * 0.5;
        if half <= 0.0 || width <= 0.0 {
            return;
        }
        self.line(
            Vec2::new(center.x - half, center.y),
            Vec2::new(center.x + half, center.y),
            width,
            color,
        );
        self.line(
            Vec2::new(center.x, center.y - half),
            Vec2::new(center.x, center.y + half),
            width,
            color,
        );
    }

    /// Strokes a polygon/polyline with rounded corners.
    ///
    /// `radius` is clamped per corner to half the adjacent edge length. When
    /// `closed` is false, endpoints are left unrounded.
    pub fn stroke_rounded_polygon(
        &mut self,
        points: &[Vec2],
        radius: f32,
        width: f32,
        color: Color,
        closed: bool,
    ) {
        if points.len() < 2 || width <= 0.0 {
            return;
        }
        if radius <= 0.0 {
            self.stroke_polyline(points, width, color, closed);
            return;
        }
        if points.len() == 2 {
            self.line(points[0], points[1], width, color);
            return;
        }

        let n = points.len();
        let mut out: Vec<Vec2> = Vec::new();
        let last_index = if closed { n } else { n.saturating_sub(1) };
        let start_index = if closed { 0 } else { 1 };

        if !closed {
            out.push(points[0]);
        }

        for i in start_index..last_index {
            let prev = points[(i + n - 1) % n];
            let curr = points[i % n];
            let next = points[(i + 1) % n];

            let in_dir = curr - prev;
            let out_dir = next - curr;
            let in_len = in_dir.length();
            let out_len = out_dir.length();
            if in_len <= f32::EPSILON || out_len <= f32::EPSILON {
                if closed || i != 0 {
                    out.push(curr);
                }
                continue;
            }

            let corner_radius = radius.min(in_len * 0.5).min(out_len * 0.5);
            if corner_radius <= f32::EPSILON {
                out.push(curr);
                continue;
            }

            let in_dir_n = in_dir / in_len;
            let out_dir_n = out_dir / out_len;
            let p_start = curr - in_dir_n * corner_radius;
            let p_end = curr + out_dir_n * corner_radius;

            // Approximate round corner with a small arc through the corner direction.
            // Use a quadratic bezier for simplicity/stability.
            let turn = in_dir_n.x * out_dir_n.y - in_dir_n.y * out_dir_n.x;
            let segments = ((corner_radius * 0.5).ceil() as usize).clamp(3, 24);
            if !closed && i == 0 {
                out.push(p_start);
            }
            // Keep convex/concave corners smooth by sampling a quadratic bezier.
            let _ = turn;
            let corner = quadratic_bezier_points(p_start, curr, p_end, segments);
            if let Some((first, rest)) = corner.split_first() {
                if out
                    .last()
                    .map(|p| (*p - *first).length_squared() > 1.0e-6)
                    .unwrap_or(true)
                {
                    out.push(*first);
                }
                for p in rest {
                    if out
                        .last()
                        .map(|q| (*q - *p).length_squared() > 1.0e-6)
                        .unwrap_or(true)
                    {
                        out.push(*p);
                    }
                }
            }
        }

        if !closed {
            if let Some(&last) = points.last() {
                if out
                    .last()
                    .map(|p| (*p - last).length_squared() > 1.0e-6)
                    .unwrap_or(true)
                {
                    out.push(last);
                }
            }
        }

        if out.len() < 2 {
            return;
        }
        self.stroke_polyline(&out, width, color, closed);
    }
}

/// Kind of shape stored in a [`ShapeInstance`], matching C# `ShapeKind`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
#[repr(u32)]
pub enum ShapeKind {
    #[default]
    Rectangle = 0,
    Circle = 1,
    Segment = 2,
    Triangle = 3,
}

/// Packed RGBA 32-bit color matching C# `SpriteItem.PackColor` (R in low byte).
pub fn pack_rgba_u32(color: Color) -> u32 {
    let r = (color.r.clamp(0.0, 1.0) * 255.0).round() as u32;
    let g = (color.g.clamp(0.0, 1.0) * 255.0).round() as u32;
    let b = (color.b.clamp(0.0, 1.0) * 255.0).round() as u32;
    let a = (color.a.clamp(0.0, 1.0) * 255.0).round() as u32;
    r | (g << 8) | (b << 16) | (a << 24)
}

/// Unpacks an RGBA 32-bit integer (R in low byte) into straight-alpha [`Color`].
pub fn unpack_rgba_u32(packed: u32) -> Color {
    Color::rgba8(
        (packed & 0xff) as u8,
        ((packed >> 8) & 0xff) as u8,
        ((packed >> 16) & 0xff) as u8,
        ((packed >> 24) & 0xff) as u8,
    )
}

/// Retained primitive shape snapshot supporting transforms, rounding, outlines,
/// depth sorting, and tick-to-tick interpolation (ported from C# `ShapeInstance`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ShapeInstance {
    pub center: Vec2,
    /// Half width/height for `Rectangle` and `Triangle`, radius in `.x` for `Circle`,
    /// or end point for `Segment`.
    pub size: Vec2,
    pub rotation: f32,
    /// `0.0` = filled shape, `> 0.0` = outline / line thickness.
    pub thickness: f32,
    pub rounding: f32,
    pub depth: f32,
    pub color: Color,
    pub kind: ShapeKind,
}

impl Default for ShapeInstance {
    fn default() -> Self {
        Self::box_shape(Vec2::ZERO, Vec2::ONE, 0.0, Color::WHITE, 0.0, 0.0)
    }
}

impl ShapeInstance {
    const TELEPORT_DISTANCE: f32 = 256.0;

    pub fn box_shape(
        center: Vec2,
        size: Vec2,
        rotation: f32,
        color: Color,
        thickness: f32,
        rounding: f32,
    ) -> Self {
        Self {
            center,
            size: size * 0.5,
            rotation,
            thickness,
            rounding,
            depth: 0.0,
            color,
            kind: ShapeKind::Rectangle,
        }
    }

    pub fn disc(center: Vec2, radius: f32, color: Color, thickness: f32) -> Self {
        Self {
            center,
            size: Vec2::splat(radius),
            rotation: 0.0,
            thickness,
            rounding: 0.0,
            depth: 0.0,
            color,
            kind: ShapeKind::Circle,
        }
    }

    pub fn line(from: Vec2, to: Vec2, width: f32, color: Color) -> Self {
        Self {
            center: from,
            size: to,
            rotation: 0.0,
            thickness: width,
            rounding: 0.0,
            depth: 0.0,
            color,
            kind: ShapeKind::Segment,
        }
    }

    pub fn triangle(center: Vec2, size: Vec2, rotation: f32, color: Color, thickness: f32) -> Self {
        Self {
            center,
            size: size * 0.5,
            rotation,
            thickness,
            rounding: 0.0,
            depth: 0.0,
            color,
            kind: ShapeKind::Triangle,
        }
    }

    pub fn with_depth(mut self, depth: f32) -> Self {
        self.depth = if depth.is_finite() { depth } else { 0.0 };
        self
    }

    /// Packed 64-byte std430 representation mirroring C# `ShapeInstance`.
    pub fn to_gpu_shape(self) -> GpuShapeInstance {
        GpuShapeInstance {
            center: self.center.to_array(),
            size: self.size.to_array(),
            rotation: self.rotation,
            thickness: self.thickness,
            rounding: self.rounding,
            depth: self.depth,
            color: pack_rgba_u32(self.color),
            kind: self.kind as u32,
            _padding: [0.0; 6],
        }
    }

    /// Whether `self` can smoothly interpolate into `next` (matching C# `CanBlend`).
    pub fn can_blend(&self, next: &Self) -> bool {
        self.kind == next.kind
            && (next.center - self.center).length_squared()
                <= Self::TELEPORT_DISTANCE * Self::TELEPORT_DISTANCE
    }

    /// Interpolates two shape snapshots at `amount` in `[0.0, 1.0]` (matching C# `Blend`).
    pub fn blend(&self, next: &Self, amount: f32) -> Self {
        if amount >= 1.0 || !self.can_blend(next) {
            return *next;
        }
        let t = amount.clamp(0.0, 1.0);
        let mut delta = next.rotation - self.rotation;
        while delta > std::f32::consts::PI {
            delta -= TAU;
        }
        while delta < -std::f32::consts::PI {
            delta += TAU;
        }
        Self {
            center: self.center.lerp(next.center, t),
            size: self.size.lerp(next.size, t),
            rotation: self.rotation + delta * t,
            thickness: self.thickness + (next.thickness - self.thickness) * t,
            rounding: self.rounding + (next.rounding - self.rounding) * t,
            depth: self.depth + (next.depth - self.depth) * t,
            color: Color::rgba(
                self.color.r + (next.color.r - self.color.r) * t,
                self.color.g + (next.color.g - self.color.g) * t,
                self.color.b + (next.color.b - self.color.b) * t,
                self.color.a + (next.color.a - self.color.a) * t,
            ),
            kind: next.kind,
        }
    }

    /// Emits this primitive shape into `canvas`.
    pub fn draw(&self, canvas: &mut Canvas) {
        if self.color.a <= 0.0 {
            return;
        }
        match self.kind {
            ShapeKind::Rectangle => {
                let half = self.size.abs();
                let rect = Rect::from_min_size(-half, half * 2.0);
                if rect.is_empty() {
                    return;
                }
                let xform =
                    Affine2::from_translation(self.center) * Affine2::from_angle(self.rotation);
                canvas.transformed(xform, |c| {
                    if self.thickness > 0.0 {
                        c.stroke_rect(rect, self.rounding.max(0.0), self.thickness, self.color);
                    } else {
                        c.rounded_rect(rect, self.rounding.max(0.0), self.color);
                    }
                });
            }
            ShapeKind::Circle => {
                let r = self.size.x.abs();
                if r <= 0.0 {
                    return;
                }
                if self.thickness > 0.0 {
                    canvas.stroke_circle(self.center, r, self.thickness, self.color);
                } else {
                    canvas.circle(self.center, r, self.color);
                }
            }
            ShapeKind::Segment => {
                canvas.line(self.center, self.size, self.thickness.max(0.0), self.color);
            }
            ShapeKind::Triangle => {
                let half = self.size.abs();
                if half.x <= 0.0 || half.y <= 0.0 {
                    return;
                }
                // Tip up (+Y) when rotation is 0, matching C# ShapeKind.Triangle.
                let tip = Vec2::new(0.0, half.y);
                let left = Vec2::new(-half.x, -half.y);
                let right = Vec2::new(half.x, -half.y);
                let xform =
                    Affine2::from_translation(self.center) * Affine2::from_angle(self.rotation);
                canvas.transformed(xform, |c| {
                    if self.thickness > 0.0 {
                        c.stroke_triangle(tip, left, right, self.thickness, self.color);
                    } else {
                        c.fill_triangle(tip, left, right, self.color);
                    }
                });
            }
        }
    }
}

/// Exact 64-byte GPU-ready packed layout mirroring C# `ShapeInstance` (`std430`).
#[derive(Clone, Copy, Debug, PartialEq, Pod, Zeroable)]
#[repr(C)]
pub struct GpuShapeInstance {
    pub center: [f32; 2],
    pub size: [f32; 2],
    pub rotation: f32,
    pub thickness: f32,
    pub rounding: f32,
    pub depth: f32,
    pub color: u32,
    pub kind: u32,
    pub _padding: [f32; 6],
}

/// Retained ordered list of [`ShapeInstance`] primitives with transform, clip,
/// blend, opacity, and depth-sorted drawing (ported from C# `ShapeList`).
#[derive(Clone, Debug)]
pub struct ShapeList {
    shapes: Vec<ShapeInstance>,
    pub transform: Affine2,
    pub clip: Option<Rect>,
    pub blend: BlendMode,
    pub opacity: f32,
}

impl Default for ShapeList {
    fn default() -> Self {
        Self::new()
    }
}

impl ShapeList {
    pub fn new() -> Self {
        Self {
            shapes: Vec::with_capacity(64),
            transform: Affine2::IDENTITY,
            clip: None,
            blend: BlendMode::Alpha,
            opacity: 1.0,
        }
    }

    pub fn len(&self) -> usize {
        self.shapes.len()
    }

    pub fn is_empty(&self) -> bool {
        self.shapes.is_empty()
    }

    pub fn clear(&mut self) {
        self.shapes.clear();
    }

    pub fn reserve(&mut self, additional: usize) {
        self.shapes.reserve(additional);
    }

    pub fn add(&mut self, shape: ShapeInstance) {
        self.shapes.push(shape);
    }

    pub fn as_slice(&self) -> &[ShapeInstance] {
        &self.shapes
    }

    pub fn as_mut_slice(&mut self) -> &mut [ShapeInstance] {
        &mut self.shapes
    }

    pub fn copy_to(&self, other: &mut Self) {
        other.shapes.clear();
        other.shapes.extend_from_slice(&self.shapes);
        other.transform = self.transform;
        other.clip = self.clip;
        other.blend = self.blend;
        other.opacity = self.opacity;
    }

    pub fn add_box(
        &mut self,
        center: Vec2,
        size: Vec2,
        rotation: f32,
        color: Color,
        rounding: f32,
    ) {
        self.add(ShapeInstance::box_shape(
            center, size, rotation, color, 0.0, rounding,
        ));
    }

    #[allow(clippy::too_many_arguments)]
    pub fn box_outline(
        &mut self,
        center: Vec2,
        size: Vec2,
        rotation: f32,
        thickness: f32,
        color: Color,
        rounding: f32,
    ) {
        self.add(ShapeInstance::box_shape(
            center,
            size,
            rotation,
            color,
            thickness.max(0.0001),
            rounding,
        ));
    }

    pub fn fill_rect(&mut self, min: Vec2, max: Vec2, color: Color, rounding: f32) {
        self.add_box((min + max) * 0.5, max - min, 0.0, color, rounding);
    }

    pub fn rect_outline(
        &mut self,
        min: Vec2,
        max: Vec2,
        thickness: f32,
        color: Color,
        rounding: f32,
    ) {
        self.box_outline(
            (min + max) * 0.5,
            max - min,
            0.0,
            thickness,
            color,
            rounding,
        );
    }

    pub fn fill_circle(&mut self, center: Vec2, radius: f32, color: Color) {
        self.add(ShapeInstance::disc(center, radius, color, 0.0));
    }

    pub fn circle_outline(&mut self, center: Vec2, radius: f32, thickness: f32, color: Color) {
        self.add(ShapeInstance::disc(
            center,
            radius,
            color,
            thickness.max(0.0001),
        ));
    }

    pub fn line(&mut self, from: Vec2, to: Vec2, width: f32, color: Color) {
        self.add(ShapeInstance::line(from, to, width, color));
    }

    pub fn line_at_depth(&mut self, from: Vec2, to: Vec2, width: f32, color: Color, depth: f32) {
        self.add(ShapeInstance::line(from, to, width, color).with_depth(depth));
    }

    pub fn polyline(&mut self, points: &[Vec2], width: f32, color: Color, closed: bool) {
        for pair in points.windows(2) {
            self.line(pair[0], pair[1], width, color);
        }
        if closed && points.len() > 2 {
            self.line(points[points.len() - 1], points[0], width, color);
        }
    }

    pub fn triangle(&mut self, center: Vec2, size: Vec2, rotation: f32, color: Color) {
        self.add(ShapeInstance::triangle(center, size, rotation, color, 0.0));
    }

    pub fn triangle_outline(
        &mut self,
        center: Vec2,
        size: Vec2,
        rotation: f32,
        thickness: f32,
        color: Color,
    ) {
        self.add(ShapeInstance::triangle(
            center,
            size,
            rotation,
            color,
            thickness.max(0.0001),
        ));
    }

    pub fn arrow(&mut self, from: Vec2, to: Vec2, width: f32, color: Color, head: f32) {
        let along = to - from;
        let length = along.length();
        if length <= 0.0 {
            return;
        }
        let dir = along / length;
        let angle = dir.y.atan2(dir.x);
        let head = head.min(length * 0.4);
        self.line(from, to - dir * head, width, color);
        self.triangle(
            to - dir * (head * 0.5),
            Vec2::splat(head),
            angle - std::f32::consts::FRAC_PI_2,
            color,
        );
    }

    /// Interpolates matching shape snapshots into `out`.
    pub fn blend_into(from: &Self, to: &Self, amount: f32, out: &mut Self) {
        out.clear();
        if amount >= 1.0 || from.shapes.len() != to.shapes.len() {
            to.copy_to(out);
            return;
        }
        out.transform = to.transform;
        out.clip = to.clip;
        out.blend = to.blend;
        out.opacity = from.opacity + (to.opacity - from.opacity) * amount.clamp(0.0, 1.0);
        out.reserve(to.shapes.len());
        for (a, b) in from.shapes.iter().zip(to.shapes.iter()) {
            out.add(a.blend(b, amount));
        }
    }

    /// Emits all shapes into `canvas`, sorted stably by ascending `depth` and
    /// respecting `transform`, `clip`, `blend`, and `opacity`.
    pub fn draw(&self, canvas: &mut Canvas) {
        let opacity = self.opacity.clamp(0.0, 1.0);
        if opacity <= 0.0 || self.shapes.is_empty() {
            return;
        }
        let mut order: Vec<usize> = (0..self.shapes.len()).collect();
        order.sort_by(|&a, &b| {
            self.shapes[a]
                .depth
                .total_cmp(&self.shapes[b].depth)
                .then_with(|| a.cmp(&b))
        });

        let emit = |c: &mut Canvas| {
            c.blended(self.blend, |bc| {
                // It knows that a premultiplied color fades as a whole.
                bc.with_opacity(opacity, |oc| {
                    oc.transformed(self.transform, |tc| {
                        order.iter().for_each(|&idx| self.shapes[idx].draw(tc));
                    });
                });
            });
        };
        if let Some(clip) = self.clip {
            canvas.clipped(clip, emit);
        } else {
            emit(canvas);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::f32::consts::PI;

    fn v(x: f32, y: f32) -> Vec2 {
        Vec2::new(x, y)
    }

    fn canvas() -> Canvas {
        Canvas::new()
    }

    #[test]
    fn arc_points_include_endpoints() {
        let points = arc_points(Vec2::ZERO, 10.0, 0.0, PI * 0.5, 4);
        assert_eq!(points.len(), 5);
        assert!((points[0] - v(10.0, 0.0)).length() < 0.001);
        assert!((points[4] - v(0.0, 10.0)).length() < 0.001);
    }

    #[test]
    fn quadratic_bezier_hits_endpoints() {
        let points = quadratic_bezier_points(v(0.0, 0.0), v(10.0, 20.0), v(20.0, 0.0), 8);
        assert_eq!(points.len(), 9);
        assert!((points[0] - v(0.0, 0.0)).length() < 0.001);
        assert!((points[8] - v(20.0, 0.0)).length() < 0.001);
        assert!(points[4].y > 5.0);
    }

    #[test]
    fn cubic_bezier_hits_endpoints() {
        let points =
            cubic_bezier_points(v(0.0, 0.0), v(0.0, 10.0), v(10.0, 10.0), v(10.0, 0.0), 12);
        assert_eq!(points.len(), 13);
        assert!((points[0] - v(0.0, 0.0)).length() < 0.001);
        assert!((points[12] - v(10.0, 0.0)).length() < 0.001);
        assert!(points[6].y > 5.0);
    }

    #[test]
    fn dashed_line_emits_segments() {
        let mut c = canvas();
        c.dashed_line(
            v(0.0, 0.0),
            v(100.0, 0.0),
            2.0,
            Color::WHITE,
            10.0,
            10.0,
            0.0,
        );
        assert_eq!(c.len(), 5);
    }

    #[test]
    fn dashed_line_falls_back_to_solid_for_invalid_pattern() {
        let mut c = canvas();
        c.dashed_line(v(0.0, 0.0), v(10.0, 0.0), 2.0, Color::WHITE, 0.0, 5.0, 0.0);
        assert_eq!(c.len(), 1);
    }

    #[test]
    fn dashed_polyline_is_continuous_across_vertices() {
        let mut c = canvas();
        let points = [v(0.0, 0.0), v(10.0, 0.0), v(10.0, 10.0)];
        c.dashed_polyline(&points, 1.0, Color::WHITE, 10.0, 5.0, 0.0);
        // First segment full dash (10), second starts in gap (5 left) then draws 5.
        assert_eq!(c.len(), 2);
    }

    #[test]
    fn stroke_arc_draws_polyline_segments() {
        let mut c = canvas();
        c.stroke_arc(Vec2::ZERO, 20.0, 0.0, PI, 2.0, Color::WHITE);
        assert!(c.len() >= 8);
    }

    #[test]
    fn stroke_circle_draws_full_outline() {
        let mut c = canvas();
        c.stroke_circle(Vec2::ZERO, 16.0, 2.0, Color::WHITE);
        assert!(c.len() >= 8);
    }

    #[test]
    fn stroke_ellipse_draws_outline() {
        let mut c = canvas();
        c.stroke_ellipse(v(10.0, 5.0), v(20.0, 10.0), 2.0, Color::WHITE);
        assert!(c.len() >= 8);
    }

    #[test]
    fn stroke_beziers_draw() {
        let mut c = canvas();
        c.stroke_quadratic_bezier(v(0.0, 0.0), v(10.0, 10.0), v(20.0, 0.0), 2.0, Color::WHITE);
        c.stroke_cubic_bezier(
            v(0.0, 0.0),
            v(0.0, 10.0),
            v(10.0, 10.0),
            v(10.0, 0.0),
            2.0,
            Color::WHITE,
        );
        assert!(c.len() >= 16);
    }

    #[test]
    fn stroke_polyline_closed_adds_closing_segment_and_joins() {
        let mut c = canvas();
        let points = [v(0.0, 0.0), v(10.0, 0.0), v(10.0, 10.0)];
        c.stroke_polyline(&points, 2.0, Color::WHITE, true);
        // 3 segments + 3 round joins
        assert_eq!(c.len(), 6);
    }

    #[test]
    fn arrow_draws_shaft_and_head() {
        let mut c = canvas();
        c.arrow(v(0.0, 0.0), v(20.0, 0.0), 2.0, Color::WHITE, 6.0);
        assert_eq!(c.len(), 1); // shaft
        assert_eq!(c.mesh_vertex_count(), 3); // filled head
    }

    #[test]
    fn cross_draws_two_lines() {
        let mut c = canvas();
        c.cross(v(5.0, 5.0), 10.0, 2.0, Color::WHITE);
        assert_eq!(c.len(), 2);
    }

    #[test]
    fn stroke_regular_polygon_uses_requested_side_count() {
        let mut c = canvas();
        c.stroke_regular_polygon(Vec2::ZERO, 10.0, 6, 0.0, 2.0, Color::WHITE);
        // 6 segments + 6 round joins
        assert_eq!(c.len(), 12);
    }

    #[test]
    fn stroke_rounded_polygon_draws_more_segments_than_plain_polygon() {
        let points = [v(0.0, 0.0), v(40.0, 0.0), v(40.0, 30.0), v(0.0, 30.0)];
        let mut plain = canvas();
        plain.stroke_polyline(&points, 2.0, Color::WHITE, true);
        let mut rounded = canvas();
        rounded.stroke_rounded_polygon(&points, 5.0, 2.0, Color::WHITE, true);
        assert!(rounded.len() > plain.len());
    }

    #[test]
    fn dashed_arc_and_dashed_bezier_emit_segments() {
        let mut c = canvas();
        c.dashed_arc(Vec2::ZERO, 20.0, 0.0, PI, 2.0, Color::WHITE, 4.0, 2.0, 0.0);
        c.dashed_cubic_bezier(
            v(0.0, 0.0),
            v(0.0, 20.0),
            v(20.0, 20.0),
            v(20.0, 0.0),
            2.0,
            Color::WHITE,
            4.0,
            2.0,
            0.0,
        );
        assert!(c.len() > 10);
    }

    #[test]
    fn zero_size_primitives_do_not_emit_quads() {
        let mut c = canvas();
        c.stroke_arc(Vec2::ZERO, 0.0, 0.0, PI, 2.0, Color::WHITE);
        c.stroke_circle(Vec2::ZERO, 0.0, 2.0, Color::WHITE);
        c.stroke_ellipse(Vec2::ZERO, Vec2::ZERO, 2.0, Color::WHITE);
        c.stroke_regular_polygon(Vec2::ZERO, 10.0, 2, 0.0, 2.0, Color::WHITE);
        c.arrow(v(0.0, 0.0), v(0.0, 0.0), 2.0, Color::WHITE, 6.0);
        c.cross(Vec2::ZERO, 0.0, 2.0, Color::WHITE);
        assert!(c.is_empty());
    }

    #[test]
    fn shape_instance_pack_blend_and_list_draw() {
        let packed = pack_rgba_u32(Color::rgba8(12, 34, 56, 200));
        let unpacked = unpack_rgba_u32(packed);
        assert!((unpacked.r - 12.0 / 255.0).abs() < 1e-4);
        assert!((unpacked.a - 200.0 / 255.0).abs() < 1e-4);
        assert_eq!(std::mem::size_of::<GpuShapeInstance>(), 64);

        let a = ShapeInstance::box_shape(Vec2::ZERO, Vec2::splat(20.0), 0.0, Color::RED, 0.0, 2.0);
        let b = ShapeInstance::box_shape(
            Vec2::new(20.0, 0.0),
            Vec2::splat(40.0),
            0.5,
            Color::BLUE,
            0.0,
            4.0,
        );
        assert!(a.can_blend(&b));
        let mid = a.blend(&b, 0.5);
        assert!((mid.center.x - 10.0).abs() < 1e-4);

        let mut list = ShapeList::new();
        list.arrow(Vec2::ZERO, Vec2::new(20.0, 0.0), 2.0, Color::WHITE, 8.0);
        let mut c = Canvas::new();
        list.draw(&mut c);
        assert!(!c.is_empty());
    }
}
