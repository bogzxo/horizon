//! What physics takes for a piece: a convex body with few sides that stays in the piece's cell.

use glam::{DVec3, Vec3};
use horizon_mesh3d::convex::{Convex, Cut, Plane};

use super::Part;

/// Metres that a piece keeps away from the borders of its cell, so that two never touch when the thing breaks. It is less than
/// half of what rapier lets things be in each other.
const GAP: f64 = 0.0005;
/// A plane has to take away at least this share of the body. More sides make contacts dear.
const WORTH: f64 = 0.02;
/// No hull has more sides than this, apart from those of its cell.
const MOST_SIDES: usize = 10;

/// A closed convex body.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Hull {
    pub points: Vec<Vec3>,
    /// Counter-clockwise from outside.
    pub triangles: Vec<[u32; 3]>,
}

impl Hull {
    /// Metres between the two corners that are furthest apart.
    pub fn length(&self) -> f64 {
        let far = |a: &Vec3| self.points.iter().map(|b| a.distance_squared(*b)).fold(0.0, f32::max);
        f64::from(self.points.iter().map(far).fold(0.0, f32::max).sqrt())
    }

    pub fn scaled(mut self, by: Vec3) -> Self {
        self.points.iter_mut().for_each(|p| *p *= by);
        self
    }
}

/// Along the edges and the corners of a cube, one of each two that are opposite.
pub fn directions() -> impl Iterator<Item = DVec3> {
    [
        [1, 0, 0], [0, 1, 0], [0, 0, 1], [1, 1, 0], [1, -1, 0], [1, 0, 1], [1, 0, -1], [0, 1, 1], [0, 1, -1],
        [1, 1, 1], [1, 1, -1], [1, -1, 1], [1, -1, -1],
    ]
    .into_iter()
    .map(|to| DVec3::from_array(to.map(f64::from)).normalize())
}

/// `None` for something so thin that nothing of it is left.
pub fn of(part: &Part, slots: usize) -> Option<Hull> {
    let mesh = &part.mesh;
    let points: Vec<DVec3> = mesh.positions.iter().map(|p| p.as_dvec3()).collect();
    let (low, high) = points.iter().fold((DVec3::INFINITY, DVec3::NEG_INFINITY), |(l, h), p| (l.min(*p), h.max(*p)));
    let mut body = Convex::block(low, high);
    // A thin piece of glass must not lose half of itself.
    let gap = GAP.min((high - low).min_element() * 0.02);
    for side in &part.cell.body.sides {
        let plane = Plane { normal: side.plane.normal, distance: side.plane.distance - gap };
        if body.cut(plane, 0) == Cut::Gone {
            return None;
        }
    }
    // Then along the faces of the model, the largest first, and what else is worth it.
    let mut faces: Vec<(f64, DVec3)> = Vec::new();
    for (corners, _) in mesh.indices.iter().zip(&mesh.triangle_slots).filter(|(_, slot)| usize::from(**slot) < slots) {
        let [a, b, c] = corners.map(|corner| points[corner as usize]);
        let area = (b - a).cross(c - a);
        let Some(normal) = area.try_normalize() else { continue };
        if let Some((sum, _)) = faces.iter_mut().find(|(_, known)| known.dot(normal) > 0.97) {
            *sum += area.length();
        } else if faces.len() < 64 {
            faces.push((area.length(), normal));
        }
    }
    faces.sort_by(|a, b| b.0.total_cmp(&a.0));
    let others = directions().flat_map(|direction| [direction, -direction]);
    let mut volume = body.volume().0;
    let mut sides = 0;
    for normal in faces.into_iter().map(|(_, normal)| normal).chain(others) {
        if sides == MOST_SIDES {
            break;
        }
        let reach = points.iter().map(|p| normal.dot(*p)).fold(f64::NEG_INFINITY, f64::max);
        let mut less = body.clone();
        if less.cut(Plane { normal, distance: reach }, 0) != Cut::Cut {
            continue;
        }
        let is = less.volume().0;
        if is < volume * (1.0 - WORTH) && is > 0.0 {
            (body, volume, sides) = (less, is, sides + 1);
        }
    }
    let hull = Hull {
        points: body.points.iter().map(|p| p.as_vec3()).collect(),
        triangles: body.sides.iter().flat_map(|side| side.triangles()).collect(),
    };
    (volume > 0.0).then_some(hull)
}
