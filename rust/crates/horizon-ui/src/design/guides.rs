use crate::design::arrange::ResizeEdges;
use glam::{Vec2, vec2};
use horizon_core::{Color, Rect};
use horizon_graphics::{Canvas, Font};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GuideAxis {
    Vertical,
    Horizontal,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GuideKind {
    Edge,
    Center,
    Grid,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SnapConfig {
    pub enabled: bool,
    pub snap_to_grid: bool,
    pub grid_size: f32,
    pub snap_to_guides: bool,
    pub threshold: f32,
    pub include_centers: bool,
}

impl Default for SnapConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            snap_to_grid: false,
            grid_size: 8.0,
            snap_to_guides: true,
            threshold: 6.0,
            include_centers: true,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SnapGuide {
    pub axis: GuideAxis,
    pub coord: f32,
    pub span_start: f32,
    pub span_end: f32,
    pub kind: GuideKind,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct SnapOutcome {
    pub delta: Vec2,
    pub guides: Vec<SnapGuide>,
}

/// Computes snapped translation for `moving` against `targets` and optional grid.
pub fn compute_move_snap(moving: Rect, targets: &[Rect], cfg: &SnapConfig) -> SnapOutcome {
    if !cfg.enabled {
        return SnapOutcome::default();
    }

    let mut best_dx = 0.0f32;
    let mut best_dx_dist = cfg.threshold.max(0.0);
    let mut best_x_coord: Option<(f32, GuideKind)> = None;

    let mut best_dy = 0.0f32;
    let mut best_dy_dist = cfg.threshold.max(0.0);
    let mut best_y_coord: Option<(f32, GuideKind)> = None;

    if cfg.snap_to_grid && cfg.grid_size > 0.5 {
        let gx = snap_to_step(moving.left(), cfg.grid_size);
        let dx = gx - moving.left();
        if dx.abs() <= best_dx_dist {
            best_dx = dx;
            best_dx_dist = dx.abs();
            best_x_coord = Some((gx, GuideKind::Grid));
        }

        let gy = snap_to_step(moving.top(), cfg.grid_size);
        let dy = gy - moving.top();
        if dy.abs() <= best_dy_dist {
            best_dy = dy;
            best_dy_dist = dy.abs();
            best_y_coord = Some((gy, GuideKind::Grid));
        }
    }

    if cfg.snap_to_guides {
        let moving_x = axis_anchors(moving.left(), moving.right(), cfg.include_centers);
        let moving_y = axis_anchors(moving.top(), moving.bottom(), cfg.include_centers);

        for target in targets {
            if target.is_empty() {
                continue;
            }
            for &(m, _) in &moving_x {
                for &(t, kind) in &axis_anchors(target.left(), target.right(), cfg.include_centers)
                {
                    let d = (t - m).abs();
                    if d < best_dx_dist - 1e-4 {
                        best_dx_dist = d;
                        best_dx = t - m;
                        best_x_coord = Some((t, kind));
                    }
                }
            }
            for &(m, _) in &moving_y {
                for &(t, kind) in &axis_anchors(target.top(), target.bottom(), cfg.include_centers)
                {
                    let d = (t - m).abs();
                    if d < best_dy_dist - 1e-4 {
                        best_dy_dist = d;
                        best_dy = t - m;
                        best_y_coord = Some((t, kind));
                    }
                }
            }
        }
    }

    let snapped = moving.translate(vec2(best_dx, best_dy));
    let mut guides = Vec::new();

    if let Some((coord, kind)) = best_x_coord {
        let mut span_start = snapped.top();
        let mut span_end = snapped.bottom();
        if kind != GuideKind::Grid {
            for target in targets {
                if matches_axis(target.left(), target.right(), coord, cfg.include_centers) {
                    span_start = span_start.min(target.top());
                    span_end = span_end.max(target.bottom());
                }
            }
        }
        guides.push(SnapGuide {
            axis: GuideAxis::Vertical,
            coord,
            span_start,
            span_end,
            kind,
        });
    }

    if let Some((coord, kind)) = best_y_coord {
        let mut span_start = snapped.left();
        let mut span_end = snapped.right();
        if kind != GuideKind::Grid {
            for target in targets {
                if matches_axis(target.top(), target.bottom(), coord, cfg.include_centers) {
                    span_start = span_start.min(target.left());
                    span_end = span_end.max(target.right());
                }
            }
        }
        guides.push(SnapGuide {
            axis: GuideAxis::Horizontal,
            coord,
            span_start,
            span_end,
            kind,
        });
    }

    SnapOutcome {
        delta: vec2(best_dx, best_dy),
        guides,
    }
}

/// Computes snapped edge adjustments for actively dragged `edges` of `resized`.
pub fn compute_resize_snap(
    resized: Rect,
    edges: ResizeEdges,
    targets: &[Rect],
    cfg: &SnapConfig,
) -> SnapOutcome {
    if !cfg.enabled || edges.is_empty() {
        return SnapOutcome::default();
    }

    let mut dx = 0.0f32;
    let mut dy = 0.0f32;
    let mut guides = Vec::new();

    if edges.has_left() || edges.has_right() {
        let active_edge = if edges.has_right() {
            resized.right()
        } else {
            resized.left()
        };
        if let Some((snap_x, kind, span_start, span_end)) = best_edge_snap(
            active_edge,
            resized.top(),
            resized.bottom(),
            true,
            targets,
            cfg,
        ) {
            dx = snap_x - active_edge;
            guides.push(SnapGuide {
                axis: GuideAxis::Vertical,
                coord: snap_x,
                span_start,
                span_end,
                kind,
            });
        }
    }

    if edges.has_top() || edges.has_bottom() {
        let active_edge = if edges.has_bottom() {
            resized.bottom()
        } else {
            resized.top()
        };
        if let Some((snap_y, kind, span_start, span_end)) = best_edge_snap(
            active_edge,
            resized.left(),
            resized.right(),
            false,
            targets,
            cfg,
        ) {
            dy = snap_y - active_edge;
            guides.push(SnapGuide {
                axis: GuideAxis::Horizontal,
                coord: snap_y,
                span_start,
                span_end,
                kind,
            });
        }
    }

    SnapOutcome {
        delta: vec2(dx, dy),
        guides,
    }
}

pub fn paint_snap_guides(
    canvas: &mut Canvas,
    font: &Font,
    guides: &[SnapGuide],
    accent: Color,
    scale: f32,
) {
    let inv = 1.0 / scale.max(0.25);
    let thickness = (1.25 * inv).max(1.0);
    let tick = 4.0 * inv;

    for guide in guides {
        let color = match guide.kind {
            GuideKind::Edge => accent.with_alpha(0.92),
            GuideKind::Center => Color::rgba(0.98, 0.48, 0.72, 0.92),
            GuideKind::Grid => Color::rgba(0.45, 0.85, 0.95, 0.75),
        };
        match guide.axis {
            GuideAxis::Vertical => {
                let a = vec2(guide.coord, guide.span_start);
                let b = vec2(guide.coord, guide.span_end);
                canvas.line(a, b, thickness, color);
                canvas.line(
                    vec2(a.x - tick, a.y),
                    vec2(a.x + tick, a.y),
                    thickness,
                    color,
                );
                canvas.line(
                    vec2(b.x - tick, b.y),
                    vec2(b.x + tick, b.y),
                    thickness,
                    color,
                );
                let label = format!("{:.0}", guide.coord);
                let tl = font.layout(&label, 11.0);
                let pill = Rect::new(
                    guide.coord + 4.0,
                    guide.span_start + 4.0,
                    tl.size.x + 8.0,
                    tl.size.y + 4.0,
                );
                canvas.rounded_rect(pill, 3.0, Color::rgba8(14, 18, 26, 220));
                canvas.draw_text(font, &tl, pill.min() + vec2(4.0, 2.0), 11.0, scale, color);
            }
            GuideAxis::Horizontal => {
                let a = vec2(guide.span_start, guide.coord);
                let b = vec2(guide.span_end, guide.coord);
                canvas.line(a, b, thickness, color);
                canvas.line(
                    vec2(a.x, a.y - tick),
                    vec2(a.x, a.y + tick),
                    thickness,
                    color,
                );
                canvas.line(
                    vec2(b.x, b.y - tick),
                    vec2(b.x, b.y + tick),
                    thickness,
                    color,
                );
                let label = format!("{:.0}", guide.coord);
                let tl = font.layout(&label, 11.0);
                let pill = Rect::new(
                    guide.span_start + 4.0,
                    guide.coord + 4.0,
                    tl.size.x + 8.0,
                    tl.size.y + 4.0,
                );
                canvas.rounded_rect(pill, 3.0, Color::rgba8(14, 18, 26, 220));
                canvas.draw_text(font, &tl, pill.min() + vec2(4.0, 2.0), 11.0, scale, color);
            }
        }
    }
}

fn best_edge_snap(
    edge: f32,
    cross_min: f32,
    cross_max: f32,
    vertical_guide: bool,
    targets: &[Rect],
    cfg: &SnapConfig,
) -> Option<(f32, GuideKind, f32, f32)> {
    let mut best_dist = cfg.threshold.max(0.0);
    let mut best: Option<(f32, GuideKind)> = None;

    if cfg.snap_to_grid && cfg.grid_size > 0.5 {
        let g = snap_to_step(edge, cfg.grid_size);
        let d = (g - edge).abs();
        if d <= best_dist {
            best_dist = d;
            best = Some((g, GuideKind::Grid));
        }
    }

    if cfg.snap_to_guides {
        for target in targets {
            if target.is_empty() {
                continue;
            }
            let (lo, hi) = if vertical_guide {
                (target.left(), target.right())
            } else {
                (target.top(), target.bottom())
            };
            for &(t, kind) in &axis_anchors(lo, hi, cfg.include_centers) {
                let d = (t - edge).abs();
                if d < best_dist - 1e-4 {
                    best_dist = d;
                    best = Some((t, kind));
                }
            }
        }
    }

    let (coord, kind) = best?;
    let mut span_start = cross_min;
    let mut span_end = cross_max;
    if kind != GuideKind::Grid {
        for target in targets {
            let (lo, hi, c_lo, c_hi) = if vertical_guide {
                (target.left(), target.right(), target.top(), target.bottom())
            } else {
                (target.top(), target.bottom(), target.left(), target.right())
            };
            if matches_axis(lo, hi, coord, cfg.include_centers) {
                span_start = span_start.min(c_lo);
                span_end = span_end.max(c_hi);
            }
        }
    }
    Some((coord, kind, span_start, span_end))
}

fn snap_to_step(value: f32, step: f32) -> f32 {
    (value / step).round() * step
}

fn axis_anchors(lo: f32, hi: f32, include_center: bool) -> Vec<(f32, GuideKind)> {
    if include_center {
        vec![
            (lo, GuideKind::Edge),
            ((lo + hi) * 0.5, GuideKind::Center),
            (hi, GuideKind::Edge),
        ]
    } else {
        vec![(lo, GuideKind::Edge), (hi, GuideKind::Edge)]
    }
}

fn matches_axis(lo: f32, hi: f32, coord: f32, include_center: bool) -> bool {
    (lo - coord).abs() < 0.05
        || (hi - coord).abs() < 0.05
        || (include_center && ((lo + hi) * 0.5 - coord).abs() < 0.05)
}
