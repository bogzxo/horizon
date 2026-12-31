//! The cells of a grid that the surface of a mesh runs through. A brush goes from one to the next, so it doesn't matter whether the
//! triangles of an imported model hang together.

use std::cmp::Ordering;
use std::collections::BinaryHeap;

use glam::{IVec3, Vec3};

use crate::hash::{GridBuildHasher, GridMap};

/// Samples of the surface to the length of a cell.
const FINE: f32 = 2.0;
/// The most cells of one mesh. With more of them they are larger.
const MOST: f32 = 1_000_000.0;
/// Two sides of a thin wall in one cell cancel each other out. Below this length their normal says nothing.
const THIN: f32 = 0.3;
/// The cosine of the sharpest edge that a brush goes around in one step. The other side of a thin wall is behind it.
const AROUND: f32 = -0.4;

/// A piece of the surface.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Cell {
    /// The middle of the surface in it.
    pub at: Vec3,
    /// Where it faces, 1 long. Zero where two sides of a thin wall are in the same cell.
    pub normal: Vec3,
    /// Square metres of surface in it.
    pub area: f32,
    /// How much it is in a corner, from 0 for a wall or an edge to 1. It stays damp there.
    pub nook: f32,
}

/// A cell that a brush gets to.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Reached {
    pub cell: IVec3,
    /// Metres along the surface.
    pub away: f32,
}

/// The surface of a mesh, cut into cells.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Cells {
    size: f32,
    cells: GridMap<Cell>,
}

/// Square metres of a triangle.
pub(crate) fn area([a, b, c]: [Vec3; 3]) -> f32 {
    (b - a).cross(c - a).length() * 0.5
}

/// The corners of the faces that have an area. Files of models have some without one, and some that name corners they don't have.
pub(crate) fn triangles<'a>(points: &'a [Vec3], faces: &'a [[u32; 3]]) -> impl Iterator<Item = (usize, [Vec3; 3])> + 'a {
    faces.iter().enumerate().filter_map(|(number, face)| {
        let [a, b, c] = face.map(|corner| points.get(corner as usize).copied());
        let corners = [a?, b?, c?];
        (corners.iter().all(|corner| corner.is_finite()) && area(corners) > 1e-12).then_some((number, corners))
    })
}

impl Cells {
    /// Cuts a mesh into cells that are `size` metres wide, or larger if there would be too many of them.
    #[must_use]
    pub fn new(points: &[Vec3], faces: &[[u32; 3]], size: f32) -> Self {
        let whole: f32 = triangles(points, faces).map(|(_, corners)| area(corners)).sum();
        let size = size.max(1e-3).max((whole / MOST).sqrt());
        let inv_size = 1.0 / size;
        let expected = ((whole * inv_size * inv_size) * 1.5).min(MOST) as usize;
        let mut cells: GridMap<Cell> = GridMap::with_capacity_and_hasher(expected, GridBuildHasher);
        let step = size / FINE;
        let offset_scale = size * 0.002;
        for (_, corners) in triangles(points, faces) {
            let cross = (corners[1] - corners[0]).cross(corners[2] - corners[0]);
            let len = cross.length();
            let normal = if len > 0.0 { cross / len } else { Vec3::ZERO };
            let offset = normal * offset_scale;
            sample(corners, len * 0.5, step, |at, share| {
                let key = ((at - offset) * inv_size).floor().as_ivec3();
                let cell = cells.entry(key).or_insert(Cell { at: Vec3::ZERO, normal: Vec3::ZERO, area: 0.0, nook: 0.0 });
                cell.at += at * share;
                cell.normal += normal * share;
                cell.area += share;
            });
        }
        for cell in cells.values_mut() {
            let inv_area = 1.0 / cell.area;
            cell.at *= inv_area;
            cell.normal = if cell.normal.length_squared() < (THIN * cell.area).powi(2) {
                Vec3::ZERO
            } else {
                cell.normal.normalize_or_zero()
            };
        }
        let mut whole = Self { size, cells };
        let nooks: Vec<_> = whole
            .cells
            .iter()
            .filter_map(|(number, cell)| {
                let nook = whole.nook(*number, cell);
                (nook > 0.0).then_some((*number, nook))
            })
            .collect();
        for (number, nook) in nooks {
            if let Some(cell) = whole.cells.get_mut(&number) {
                cell.nook = nook;
            }
        }
        whole
    }

    /// Looks two cells away for surface that rises in front of this one.
    fn nook(&self, number: IVec3, cell: &Cell) -> f32 {
        if cell.normal == Vec3::ZERO {
            return 0.0;
        }
        let limit_sq = (self.size * 2.5).powi(2);
        let mut best = 0.0f32;
        for scale in [1, 2] {
            for beside in NEIGHBORS {
                let Some(other) = self.cells.get(&(number + beside * scale)) else { continue };
                let along = other.at - cell.at;
                let dist_sq = along.length_squared();
                if dist_sq <= 0.0 || dist_sq > limit_sq {
                    continue;
                }
                let toward = cell.normal.dot(along);
                if toward <= 0.0 {
                    continue;
                }
                let facing = other.normal.dot(-along);
                if facing <= 0.0 {
                    continue;
                }
                best = best.max((toward * facing) / dist_sq);
            }
        }
        best.sqrt()
    }

    /// Metres from one side of a cell to the other.
    #[must_use]
    pub fn size(&self) -> f32 {
        self.size
    }

    #[must_use]
    pub fn len(&self) -> usize {
        self.cells.len()
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.cells.is_empty()
    }

    #[must_use]
    pub fn get(&self, cell: IVec3) -> Option<&Cell> {
        self.cells.get(&cell)
    }

    /// All of them, in no order.
    pub fn iter(&self) -> impl Iterator<Item = (IVec3, &Cell)> {
        self.cells.iter().map(|(at, cell)| (*at, cell))
    }

    /// The number of the cell with this place.
    #[must_use]
    pub fn cell_of(&self, at: Vec3) -> IVec3 {
        cell_of(at, self.size)
    }

    /// The cells that a brush gets to from `at`, where the surface faces `normal`, up to `radius` metres along the surface. It goes
    /// around edges, but not through a wall to its other side. Those that are nearer come first.
    #[must_use]
    pub fn reach(&self, at: Vec3, normal: Vec3, radius: f32) -> Vec<Reached> {
        let Some(start) = self.nearest(at, normal) else { return Vec::new() };
        let mut best = GridMap::default();
        let first = self.cells[&start].at.distance(at);
        best.insert(start, first);
        let mut next = BinaryHeap::from([Next(first, start)]);
        let mut reached = Vec::new();
        while let Some(Next(away, number)) = next.pop() {
            if best[&number] < away {
                continue;
            }
            reached.push(Reached { cell: number, away });
            let here = self.cells[&number];
            // Whoever goes on from here would be on both sides of the wall.
            if here.normal == Vec3::ZERO && number != start {
                continue;
            }
            for beside in around() {
                let number = number + beside;
                let Some(there) = self.cells.get(&number) else { continue };
                let from = if here.normal == Vec3::ZERO { normal } else { here.normal };
                if from.dot(there.normal) < AROUND {
                    continue;
                }
                // Never less than the straight line, whatever the way from middle to middle adds up to.
                let away = (away + here.at.distance(there.at)).max(there.at.distance(at));
                if away <= radius && best.get(&number).is_none_or(|before| away < *before) {
                    best.insert(number, away);
                    next.push(Next(away, number));
                }
            }
        }
        reached
    }

    /// The cell with this place, or one beside it that faces the same way.
    fn nearest(&self, at: Vec3, normal: Vec3) -> Option<IVec3> {
        let middle = self.cell_of(at);
        let fits = |number: &IVec3| self.cells.get(number).is_some_and(|cell| cell.normal.dot(normal) >= AROUND);
        let all = std::iter::once(middle).chain(around().map(|beside| middle + beside)).filter(fits);
        all.min_by(|a, b| self.cells[a].at.distance(at).total_cmp(&self.cells[b].at.distance(at)).then_with(|| order(*a, *b)))
    }
}

fn cell_of(at: Vec3, size: f32) -> IVec3 {
    (at / size).floor().as_ivec3()
}

/// A surface on a grid plane belongs to the cell just inside the face. Without the offset, floating-point interpolation puts
/// samples of the same flat face into two different layers of cells.
pub(crate) fn surface_cell(at: Vec3, normal: Vec3, size: f32) -> IVec3 {
    cell_of(at - normal * (size * 0.002), size)
}

/// The 26 cells around one, in exact `x` fastest, `z` slowest order.
pub(crate) const NEIGHBORS: [IVec3; 26] = [
    IVec3::new(-1, -1, -1), IVec3::new(0, -1, -1), IVec3::new(1, -1, -1),
    IVec3::new(-1, 0, -1),  IVec3::new(0, 0, -1),  IVec3::new(1, 0, -1),
    IVec3::new(-1, 1, -1),  IVec3::new(0, 1, -1),  IVec3::new(1, 1, -1),
    IVec3::new(-1, -1, 0),  IVec3::new(0, -1, 0),  IVec3::new(1, -1, 0),
    IVec3::new(-1, 0, 0),                          IVec3::new(1, 0, 0),
    IVec3::new(-1, 1, 0),   IVec3::new(0, 1, 0),   IVec3::new(1, 1, 0),
    IVec3::new(-1, -1, 1),  IVec3::new(0, -1, 1),  IVec3::new(1, -1, 1),
    IVec3::new(-1, 0, 1),   IVec3::new(0, 0, 1),   IVec3::new(1, 0, 1),
    IVec3::new(-1, 1, 1),   IVec3::new(0, 1, 1),   IVec3::new(1, 1, 1),
];

/// The cell itself followed by its 26 neighbours.
pub(crate) const NEIGHBORS_WITH_SELF: [IVec3; 27] = [
    IVec3::ZERO,
    IVec3::new(-1, -1, -1), IVec3::new(0, -1, -1), IVec3::new(1, -1, -1),
    IVec3::new(-1, 0, -1),  IVec3::new(0, 0, -1),  IVec3::new(1, 0, -1),
    IVec3::new(-1, 1, -1),  IVec3::new(0, 1, -1),  IVec3::new(1, 1, -1),
    IVec3::new(-1, -1, 0),  IVec3::new(0, -1, 0),  IVec3::new(1, -1, 0),
    IVec3::new(-1, 0, 0),                          IVec3::new(1, 0, 0),
    IVec3::new(-1, 1, 0),   IVec3::new(0, 1, 0),   IVec3::new(1, 1, 0),
    IVec3::new(-1, -1, 1),  IVec3::new(0, -1, 1),  IVec3::new(1, -1, 1),
    IVec3::new(-1, 0, 1),   IVec3::new(0, 0, 1),   IVec3::new(1, 0, 1),
    IVec3::new(-1, 1, 1),   IVec3::new(0, 1, 1),   IVec3::new(1, 1, 1),
];

/// The 26 cells around one.
pub(crate) fn around() -> impl Iterator<Item = IVec3> {
    NEIGHBORS.into_iter()
}

pub(crate) fn order(a: IVec3, b: IVec3) -> Ordering {
    a.to_array().cmp(&b.to_array())
}

/// Places all over a triangle that are at most `step` apart, each with the square metres that it stands for. They lie in rows along
/// the longest side, so a long and thin triangle has no more of them than its area needs.
fn sample(corners: [Vec3; 3], whole: f32, step: f32, mut each: impl FnMut(Vec3, f32)) {
    let long = |side: usize| corners[side].distance_squared(corners[(side + 1) % 3]);
    let side = (0..3).max_by(|a, b| long(*a).total_cmp(&long(*b))).unwrap_or(0);
    let [a, b, c] = [0, 1, 2].map(|corner| corners[(side + corner) % 3]);
    let high = 2.0 * whole / a.distance(b);
    let inv_step = 1.0 / step;
    let rows = (high * inv_step).ceil().max(1.0);
    let inv_rows = 1.0 / rows;
    for row in 0..rows as u32 {
        let r = row as f32;
        let low = 1.0 - r * inv_rows;
        let middle = 1.0 - (r + 0.5) * inv_rows;
        let up = 1.0 - (r + 1.0) * inv_rows;
        let (from, to) = (c.lerp(a, middle), c.lerp(b, middle));
        let count = (from.distance(to) * inv_step).ceil().max(1.0);
        let inv_count = 1.0 / count;
        let share = whole * (low * low - up * up) * inv_count;
        for place in 0..count as u32 {
            each(from.lerp(to, (place as f32 + 0.5) * inv_count), share);
        }
    }
}

/// The nearest one comes first.
struct Next(f32, IVec3);

impl Ord for Next {
    fn cmp(&self, other: &Self) -> Ordering {
        other.0.total_cmp(&self.0).then_with(|| order(other.1, self.1))
    }
}
impl PartialOrd for Next {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}
impl PartialEq for Next {
    fn eq(&self, other: &Self) -> bool {
        self.cmp(other).is_eq()
    }
}
impl Eq for Next {}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// A box with corners of its own for each side, as models with texture coordinates have them.
    pub fn block(low: Vec3, high: Vec3) -> (Vec<Vec3>, Vec<[u32; 3]>) {
        let (mut points, mut faces) = (Vec::new(), Vec::new());
        for axis in 0..3 {
            for up in [false, true] {
                let corner = |u: bool, v: bool| {
                    let mut at = low;
                    at[axis] = if up { high[axis] } else { low[axis] };
                    let (one, other) = ((axis + 1) % 3, (axis + 2) % 3);
                    if u { at[one] = high[one] }
                    if v { at[other] = high[other] }
                    at
                };
                let first = points.len() as u32;
                points.extend([corner(false, false), corner(true, false), corner(true, true), corner(false, true)]);
                let quad = [[0, 1, 2], [0, 2, 3]].map(|face| face.map(|corner| first + corner));
                faces.extend(quad.map(|[a, b, c]| if up { [a, b, c] } else { [a, c, b] }));
            }
        }
        (points, faces)
    }

    #[test]
    fn cells_have_the_area_of_the_mesh_and_face_outward() {
        let (points, faces) = block(Vec3::ZERO, Vec3::new(4.0, 3.0, 0.5));
        let cells = Cells::new(&points, &faces, 0.1);
        let area: f32 = cells.iter().map(|(_, cell)| cell.area).sum();
        assert!((area - 31.0).abs() < 0.01, "{area}");
        for (_, cell) in cells.iter() {
            let outward = (cell.at - Vec3::new(2.0, 1.5, 0.25)) / Vec3::new(2.0, 1.5, 0.25);
            assert!(cell.normal.dot(outward) > 0.5, "{cell:?}");
        }
        // A corner that doesn't exist, and a face without an area.
        let broken = Cells::new(&points, &[[0, 1, 99], [0, 0, 1]], 0.1);
        assert!(broken.is_empty() && broken.reach(Vec3::ZERO, Vec3::Y, 1.0).is_empty());
    }

    #[test]
    fn a_brush_goes_around_a_corner_and_not_through_the_wall() {
        let (points, faces) = block(Vec3::ZERO, Vec3::new(4.0, 3.0, 0.3));
        let cells = Cells::new(&points, &faces, 0.05);
        let normals = |at: Vec3, normal: Vec3, radius: f32| {
            let reached = cells.reach(at, normal, radius);
            assert!(reached.iter().all(|reached| reached.away <= radius) && reached.is_sorted_by(|a, b| a.away <= b.away));
            reached.iter().map(|reached| *cells.get(reached.cell).unwrap()).collect::<Vec<_>>()
        };
        // The other side is nearer than the radius, but the way there is much longer.
        let middle = normals(Vec3::new(2.0, 1.5, 0.3), Vec3::Z, 0.5);
        assert!(middle.len() > 250 && middle.iter().all(|cell| cell.normal.z > 0.9), "{}", middle.len());
        let corner = normals(Vec3::new(3.9, 1.5, 0.3), Vec3::Z, 0.3);
        assert!(corner.iter().any(|cell| cell.normal.x > 0.9) && corner.iter().all(|cell| cell.normal.z > -0.9));
    }

    #[test]
    fn a_sheet_with_two_sides_is_painted_on_the_side_that_was_hit() {
        let (points, faces) = block(Vec3::ZERO, Vec3::new(2.0, 2.0, 0.06));
        let cells = Cells::new(&points, &faces, 0.05);
        let reached = cells.reach(Vec3::new(1.0, 1.0, 0.06), Vec3::Z, 0.4);
        assert!(!reached.is_empty() && reached.iter().all(|reached| cells.get(reached.cell).unwrap().normal.z > 0.9));
    }

    #[test]
    fn parts_that_only_touch_are_one_surface() {
        let [(mut points, mut faces), (others, more)] =
            [0.0, 1.0].map(|x| block(Vec3::new(x, 0.0, 0.0), Vec3::new(x + 1.0, 1.0, 0.4)));
        faces.extend(more.iter().map(|face| face.map(|corner| corner + points.len() as u32)));
        points.extend(others);
        let cells = Cells::new(&points, &faces, 0.05);
        let reached = cells.reach(Vec3::new(0.9, 0.5, 0.4), Vec3::Z, 0.4);
        assert!(reached.iter().any(|reached| cells.get(reached.cell).unwrap().at.x > 1.2));
    }

    #[test]
    fn a_corner_that_goes_inward_is_a_nook_and_an_edge_is_none() {
        let (mut points, mut faces) = block(Vec3::ZERO, Vec3::new(3.0, 2.0, 0.4));
        let (others, more) = block(Vec3::new(1.0, 0.0, 0.4), Vec3::new(1.4, 2.0, 1.5));
        faces.extend(more.iter().map(|face| face.map(|corner| corner + points.len() as u32)));
        points.extend(others);
        let cells = Cells::new(&points, &faces, 0.1);
        let nook = |x: f32, y: f32, z: f32| cells.get(cells.cell_of(Vec3::new(x, y, z) - 0.001)).unwrap().nook;
        println!("nook {:.3}, flat wall {:.3}, outside edge {:.3}", nook(0.95, 1.0, 0.4), nook(2.5, 1.0, 0.4), nook(3.0, 1.0, 0.4));
        assert!(nook(0.95, 1.0, 0.4) > 0.4, "{}", nook(0.95, 1.0, 0.4));
        assert!(nook(2.5, 1.0, 0.4) < 0.05 && nook(3.0, 1.0, 0.4) < 0.05);
    }

    #[test]
    fn a_large_mesh_gets_larger_cells() {
        let (points, faces) = block(Vec3::ZERO, Vec3::splat(100.0));
        let cells = Cells::new(&points, &faces, 0.01);
        assert!(cells.size() > 0.2 && cells.len() < 1_100_000, "{} of {}", cells.len(), cells.size());
    }
}
