//! Where a ray meets a shape. The particles use it as well, for thousands of short rays a step.

use glam::Vec2;

use crate::shape::ColliderShape;

pub(crate) fn raycast_shape(
    shape: &ColliderShape,
    body_pos: Vec2,
    origin: Vec2,
    dir: Vec2,
    max_dist: f32,
) -> Option<(f32, Vec2)> {
    match shape {
        ColliderShape::Rectangle { min, max } => {
            raycast_aabb(origin, dir, max_dist, body_pos + *min, body_pos + *max)
        }
        ColliderShape::Circle { center, radius } => {
            raycast_circle(origin, dir, max_dist, body_pos + *center, *radius)
        }
        ColliderShape::Polygon {
            vertices, normals, ..
        } => raycast_polygon(origin, dir, max_dist, vertices, normals, body_pos),
        ColliderShape::Capsule { a, b, radius } => {
            raycast_capsule(origin, dir, max_dist, *a + body_pos, *b + body_pos, *radius)
        }
        ColliderShape::Edge {
            vertices,
            closed,
            half_thickness,
        } => raycast_edge(
            origin,
            dir,
            max_dist,
            vertices,
            *closed,
            *half_thickness,
            body_pos,
        ),
        ColliderShape::Outline { points } => {
            raycast_outline(origin, dir, max_dist, points, body_pos)
        }
    }
}

fn raycast_aabb(
    origin: Vec2,
    dir: Vec2,
    max_dist: f32,
    min: Vec2,
    max: Vec2,
) -> Option<(f32, Vec2)> {
    let mut tmin = 0.0f32;
    let mut tmax = max_dist;
    let mut normal = Vec2::ZERO;

    if dir.x.abs() < 1e-8 {
        if origin.x < min.x || origin.x > max.x {
            return None;
        }
    } else {
        let inv = 1.0 / dir.x;
        let mut t1 = (min.x - origin.x) * inv;
        let mut t2 = (max.x - origin.x) * inv;
        let n = Vec2::new(-dir.x.signum(), 0.0);
        if t1 > t2 {
            std::mem::swap(&mut t1, &mut t2);
        }
        if t1 > tmin {
            tmin = t1;
            normal = n;
        }
        tmax = tmax.min(t2);
        if tmin > tmax {
            return None;
        }
    }
    if dir.y.abs() < 1e-8 {
        if origin.y < min.y || origin.y > max.y {
            return None;
        }
    } else {
        let inv = 1.0 / dir.y;
        let mut t1 = (min.y - origin.y) * inv;
        let mut t2 = (max.y - origin.y) * inv;
        let n = Vec2::new(0.0, -dir.y.signum());
        if t1 > t2 {
            std::mem::swap(&mut t1, &mut t2);
        }
        if t1 > tmin {
            tmin = t1;
            normal = n;
        }
        tmax = tmax.min(t2);
        if tmin > tmax {
            return None;
        }
    }
    if normal == Vec2::ZERO {
        normal = -dir;
    }
    Some((tmin, normal))
}

fn raycast_circle(
    origin: Vec2,
    dir: Vec2,
    max_dist: f32,
    center: Vec2,
    radius: f32,
) -> Option<(f32, Vec2)> {
    let m = origin - center;
    let b = m.dot(dir);
    let c = m.dot(m) - radius * radius;
    if c > 0.0 && b > 0.0 {
        return None;
    }
    let discr = b * b - c;
    if discr < 0.0 {
        return None;
    }
    let t = (-b - discr.sqrt()).max(0.0);
    if t > max_dist {
        return None;
    }
    let hit = origin + dir * t;
    let delta = hit - center;
    let n = if delta.length_squared() > 1e-8 {
        delta.normalize()
    } else {
        -dir
    };
    Some((t, n))
}

fn raycast_polygon(
    origin: Vec2,
    dir: Vec2,
    max_dist: f32,
    verts: &[Vec2],
    normals: &[Vec2],
    offset: Vec2,
) -> Option<(f32, Vec2)> {
    let mut t_enter = 0.0f32;
    let mut t_exit = max_dist;
    let mut normal = -dir;
    for i in 0..verts.len() {
        let n = normals[i];
        let denom = n.dot(dir);
        let numer = n.dot((verts[i] + offset) - origin);
        if denom.abs() < 1e-8 {
            if numer < 0.0 {
                return None;
            }
        } else {
            let t = numer / denom;
            if denom < 0.0 {
                if t > t_enter {
                    t_enter = t;
                    normal = n;
                }
            } else {
                if t < t_exit {
                    t_exit = t;
                }
            }
            if t_enter > t_exit {
                return None;
            }
        }
    }
    if t_enter >= 0.0 && t_enter <= max_dist {
        Some((t_enter, normal))
    } else {
        None
    }
}

fn raycast_capsule(
    origin: Vec2,
    dir: Vec2,
    max_dist: f32,
    a: Vec2,
    b: Vec2,
    radius: f32,
) -> Option<(f32, Vec2)> {
    let mut best: Option<(f32, Vec2)> = None;
    let mut limit = max_dist;
    if let Some((d, n)) = raycast_circle(origin, dir, limit, a, radius) {
        limit = d;
        best = Some((d, n));
    }
    if let Some((d, n)) = raycast_circle(origin, dir, limit, b, radius) {
        limit = d;
        best = Some((d, n));
    }
    let ab = b - a;
    let len = ab.length();
    if len > 1e-6 {
        let axis = ab / len;
        let perp = Vec2::new(-axis.y, axis.x);
        let box_pts = vec![
            a + perp * radius,
            b + perp * radius,
            b - perp * radius,
            a - perp * radius,
        ];
        if let Some(poly) = ColliderShape::polygon(box_pts) {
            if let ColliderShape::Polygon {
                vertices, normals, ..
            } = &poly
            {
                if let Some((d, n)) =
                    raycast_polygon(origin, dir, limit, vertices, normals, Vec2::ZERO)
                {
                    best = Some((d, n));
                }
            }
        }
    }
    best
}

fn raycast_edge(
    origin: Vec2,
    dir: Vec2,
    max_dist: f32,
    vertices: &[Vec2],
    closed: bool,
    _half: f32,
    offset: Vec2,
) -> Option<(f32, Vec2)> {
    let mut best: Option<(f32, Vec2)> = None;
    let mut limit = max_dist;
    let segs = if closed {
        vertices.len()
    } else {
        vertices.len().saturating_sub(1)
    };
    for i in 0..segs {
        let a = vertices[i] + offset;
        let b = vertices[(i + 1) % vertices.len()] + offset;
        let seg = b - a;
        let denom = dir.x * seg.y - dir.y * seg.x;
        if denom.abs() < 1e-8 {
            continue;
        }
        let diff = a - origin;
        let t = (diff.x * seg.y - diff.y * seg.x) / denom;
        let u = (diff.x * dir.y - diff.y * dir.x) / denom;
        if t >= 0.0 && t <= limit && u >= 0.0 && u <= 1.0 {
            let mut n = Vec2::new(-seg.y, seg.x);
            let nlen = n.length();
            n = if nlen > 1e-6 { n / nlen } else { -dir };
            if n.dot(dir) > 0.0 {
                n = -n;
            }
            limit = t;
            best = Some((t, n));
        }
    }
    best
}

fn raycast_outline(
    origin: Vec2,
    dir: Vec2,
    max_dist: f32,
    points: &[Vec2],
    offset: Vec2,
) -> Option<(f32, Vec2)> {
    let mut best: Option<(f32, Vec2)> = None;
    let mut limit = max_dist;
    let count = points.len() & !1;
    let mut i = 0;
    while i + 1 < count {
        let a = points[i] + offset;
        let b = points[i + 1] + offset;
        let seg = b - a;
        let denom = dir.x * seg.y - dir.y * seg.x;
        if denom.abs() >= 1e-8 {
            let diff = a - origin;
            let t = (diff.x * seg.y - diff.y * seg.x) / denom;
            let u = (diff.x * dir.y - diff.y * dir.x) / denom;
            if t >= 0.0 && t <= limit && u >= 0.0 && u <= 1.0 {
                let mut n = Vec2::new(-seg.y, seg.x);
                let nlen = n.length();
                n = if nlen > 1e-6 { n / nlen } else { -dir };
                if n.dot(dir) > 0.0 {
                    n = -n;
                }
                limit = t;
                best = Some((t, n));
            }
        }
        i += 2;
    }
    best
}
