//! Tangent arcs in the concave corners of a junction's road outline.
use glam::{Mat2, Vec2, Vec3, Vec3Swizzles};

const CLOSE: f32 = 0.001;
const CORNER: f32 = 0.17;

#[derive(Clone, Copy)]
struct Edge {
    index: usize,
    near: Vec2,
    outward: Vec2,
    length: f32,
}

struct Arc {
    first_edge: usize,
    last_edge: usize,
    start: Vec2,
    end: Vec2,
    center: Vec2,
    sweep: f32,
}

pub(super) fn winding(points: &[Vec2]) -> f32 {
    points
        .iter()
        .zip(points.iter().cycle().skip(1))
        .map(|(a, b)| a.perp_dot(*b))
        .sum::<f32>()
        .signum()
}

pub(super) fn fillet(
    points: &[Vec2],
    radius: f32,
    openings: &[[Vec3; 2]],
    winding: f32,
) -> (Vec<Vec2>, Vec<[Vec2; 2]>) {
    if points.len() < 3 {
        return (points.to_vec(), Vec::new());
    }
    let count = points.len();
    let turns: Vec<_> = (0..count)
        .map(|i| {
            let into = (points[i] - points[(i + count - 1) % count]).normalize_or_zero();
            let out = (points[(i + 1) % count] - points[i]).normalize_or_zero();
            into.perp_dot(out).atan2(into.dot(out))
        })
        .collect();
    let mouths: Vec<_> = points
        .iter()
        .map(|p| {
            openings
                .iter()
                .flatten()
                .any(|end| end.xz().distance_squared(*p) < CLOSE * CLOSE)
        })
        .collect();
    let hard: Vec<_> = turns
        .iter()
        .zip(&mouths)
        .map(|(angle, mouth)| *mouth || angle.abs() > CORNER)
        .collect();
    let mut arcs: Vec<_> = (0..count).map(|_| None).collect();
    let mut omit = vec![false; count];
    let mut corner_ends = Vec::new();
    for i in 0..count {
        let turn = turns[i];
        if mouths[i] || turn * winding >= -CORNER {
            continue;
        }
        let arc = if radius > 0.0 {
            let before = arm(points, &hard, &mouths, i, false);
            let after = arm(points, &hard, &mouths, i, true);
            fitted(&before, &after, turn.signum(), radius)
        } else {
            None
        };
        let Some(arc) = arc else {
            corner_ends.push([points[i]; 2]);
            continue;
        };
        corner_ends.push([arc.start, arc.end]);
        let mut index = (arc.first_edge + 1) % count;
        while index != (arc.last_edge + 1) % count {
            omit[index] = true;
            index = (index + 1) % count;
        }
        let first = arc.first_edge;
        arcs[first] = Some(arc);
    }
    let mut rounded = Vec::with_capacity(points.len());
    let mut push = |point: Vec2| {
        if rounded
            .last()
            .is_none_or(|last: &Vec2| last.distance_squared(point) > CLOSE * CLOSE)
        {
            rounded.push(point);
        }
    };
    for (i, point) in points.iter().enumerate() {
        if !omit[i] {
            push(*point);
        }
        if let Some(arc) = &arcs[i] {
            let arm = arc.start - arc.center;
            let angle = arc.sweep.abs();
            let steps = (angle / 0.17)
                .max(angle * arm.length() / 0.4)
                .ceil()
                .max(2.0) as u32;
            push(arc.start);
            for step in 1..steps {
                let rotate = Mat2::from_angle(arc.sweep * step as f32 / steps as f32);
                push(arc.center + rotate * arm);
            }
            push(arc.end);
        }
    }
    if rounded.len() > 3 && rounded[0].distance_squared(*rounded.last().unwrap()) < CLOSE * CLOSE {
        rounded.pop();
    }
    (rounded, corner_ends)
}

// A mouth must stay exact. Two nearby corners get half of the boundary between them each.
fn arm(points: &[Vec2], hard: &[bool], mouths: &[bool], corner: usize, forward: bool) -> Vec<Edge> {
    let mut edges = Vec::new();
    let mut at = corner;
    let mut length = 0.0;
    for _ in 1..points.len() {
        let next = if forward {
            (at + 1) % points.len()
        } else {
            (at + points.len() - 1) % points.len()
        };
        let segment = points[next] - points[at];
        let size = segment.length();
        if size > CLOSE {
            let index = if forward { at } else { next };
            edges.push(Edge {
                index,
                near: points[at],
                outward: segment / size,
                length: size,
            });
            length += size;
        }
        if hard[next] {
            if !mouths[next] {
                let mut space = length * 0.5;
                edges.retain_mut(|edge| {
                    let kept = edge.length.min(space);
                    space -= kept;
                    edge.length = kept;
                    kept > CLOSE
                });
            }
            break;
        }
        at = next;
    }
    edges
}

fn fitted(before: &[Edge], after: &[Edge], side: f32, radius: f32) -> Option<Arc> {
    if let Some(arc) = at_radius(before, after, side, radius) {
        return Some(arc);
    }
    // A short approach or another adjoining corner can leave no room for the requested arc.
    let (mut low, mut high, mut best) = (0.0, radius, None);
    for _ in 0..8 {
        let middle = (low + high) * 0.5;
        if let Some(arc) = at_radius(before, after, side, middle) {
            low = middle;
            best = Some(arc);
        } else {
            high = middle;
        }
    }
    best
}

fn at_radius(before: &[Edge], after: &[Edge], side: f32, radius: f32) -> Option<Arc> {
    let normal = |along: Vec2| along.perp() * side * radius;
    for into in before {
        let a = normal(-into.outward);
        let first = into.near + a;
        for out in after {
            let determinant = into.outward.perp_dot(out.outward);
            if determinant * side > -0.0001 {
                continue;
            }
            let b = normal(out.outward);
            let second = out.near + b;
            let first_distance = (second - first).perp_dot(out.outward) / determinant;
            if !(-CLOSE..=into.length + CLOSE).contains(&first_distance) {
                continue;
            }
            let center = first + into.outward * first_distance;
            let last_distance = (center - second).dot(out.outward);
            if !(-CLOSE..=out.length + CLOSE).contains(&last_distance) {
                continue;
            }
            let start = center - a;
            let end = center - b;
            let sweep = a.perp_dot(b).atan2(a.dot(b));
            return Some(Arc {
                first_edge: into.index,
                last_edge: out.index,
                start,
                end,
                center,
                sweep,
            });
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_arc_keeps_2_4_and_6_metre_radii_at_three_angles_across_short_samples() {
        for degrees in [60.0_f32, 90.0, 120.0] {
            let angle = degrees.to_radians();
            let incoming = Vec2::X;
            let outgoing = Vec2::from_angle(angle);
            let corner = Vec2::ZERO;
            let step = 0.2;
            let points: Vec<_> = (-100..=0)
                .map(|i| incoming * (i as f32 * step))
                .chain((1..=100).map(|i| outgoing * (i as f32 * step)))
                .chain([Vec2::new(25.0, -50.0), Vec2::new(-25.0, -50.0)])
                .collect();
            let as_3d = |p: Vec2| Vec3::new(p.x, 0.0, p.y);
            let openings = [
                [as_3d(points[0]), as_3d(points[201])],
                [as_3d(points[200]), as_3d(points[202])],
            ];
            for radius in [2.0_f32, 4.0, 6.0] {
                let (output, _) = fillet(&points, radius, &openings, winding(&points));
                let distance = radius * (angle * 0.5).tan();
                let start = corner - incoming * distance;
                let end = corner + outgoing * distance;
                let center = start + incoming.perp() * radius;
                let index = |p: Vec2| {
                    output
                        .iter()
                        .position(|at| at.distance(p) < 0.002)
                        .unwrap_or_else(|| {
                            panic!(
                                "missing tangent point {p} at {degrees} degrees and radius {radius}"
                            )
                        })
                };
                let (from, to) = (index(start), index(end));
                assert!(to > from + 2);
                for point in &output[from..=to] {
                    assert!((point.distance(center) - radius).abs() < 0.002);
                }
                assert!(!output.contains(&corner));
            }
        }
    }
}
