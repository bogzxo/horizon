//! A running bond in the scaled model. The boundary of a cut and the rubble inside it share its joint grid.

use std::sync::Arc;

use glam::{Affine3A, DMat3, DVec3, Vec2, Vec3};
use horizon_mesh3d::convex::Convex;
use horizon_mesh3d::{MaterialSlot, TriMesh};

use super::cells::{Cell, Dice};
use super::{MOST_PIECES, Part, Piece, PiecesError, Run, apart, each, hull};
use crate::csg::{Stock, snapped};

/// The dimensions of one repeat in metres, and the model-space corner of the first course.
/// Alternate courses shift by half a unit horizontally, including on return walls.
#[derive(Clone, Copy, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Masonry {
    pub unit: Vec3,
    pub origin: Vec3,
}

/// Minimum brick dimension in metres along any axis.
pub const MASONRY_MIN: f32 = 0.025;
/// Maximum brick dimension in metres along any axis.
pub const MASONRY_MAX: f32 = 0.6;
const LONGEST: f64 = MASONRY_MAX as f64;
const MOST_COURSES: i64 = 64;
const MOST_GRID_CELLS: f64 = 150_000.0;

#[derive(Clone, Copy)]
pub(super) struct Courses {
    origin: DVec3,
    axes: DMat3,
    joint: DVec3,
    unit: Vec3,
}

impl Courses {
    pub(super) fn new(masonry: Masonry, scale: Vec3, along: Vec3, up: Vec3) -> Option<Self> {
        if !masonry.unit.is_finite()
            || masonry.unit.min_element() < MASONRY_MIN
            || masonry.unit.max_element() > MASONRY_MAX
            || !masonry.origin.is_finite()
        {
            return None;
        }
        let unit = masonry.unit.as_dvec3();
        let x = along.reject_from_normalized(up).try_normalize()?;
        let axes = DMat3::from_cols(x.as_dvec3(), up.as_dvec3(), x.cross(up).as_dvec3());
        let joint = unit * DVec3::new(0.5, 1.0, 0.5);
        Some(Self { origin: (masonry.origin * scale).as_dvec3(), axes, joint, unit: masonry.unit })
    }

    fn into_courses(self, at: DVec3) -> DVec3 {
        self.axes.transpose() * (at - self.origin)
    }

    fn into_model(self, at: DVec3) -> DVec3 {
        snapped(self.axes * at + self.origin)
    }

    fn to_model(self, mesh: &mut TriMesh) {
        mesh.positions.iter_mut().for_each(|p| *p = self.into_model(p.as_dvec3()).as_vec3());
        mesh.normals.iter_mut().for_each(|n| *n = (self.axes * n.as_dvec3()).as_vec3());
    }

    pub(super) fn fits(self, center: DVec3, half: DVec3) -> bool {
        let center = self.into_courses(center) / self.joint;
        let half = half / self.joint;
        let cells = (2.0 * half + DVec3::splat(3.0)).ceil();
        center.abs().max_element() <= 1e7 && cells.y <= MOST_COURSES as f64 && cells.element_product() <= MOST_GRID_CELLS
    }

    /// The closed envelope of a box or round cut. Only its joint lines are present on the envelope.
    pub(super) fn envelope(
        self, center: DVec3, half: DVec3, round: bool, jaggedness: f32, seed: u32, slot: u8, slots: Vec<MaterialSlot>,
    ) -> TriMesh {
        let center = self.into_courses(center) / self.joint;
        let half = half / self.joint;
        let bottom = (center.y - half.y).round() as i64;
        let top = ((center.y + half.y).round() as i64).max(bottom + 1);
        let mut dice = Dice::new(seed);
        let faces: Vec<_> = (bottom..top).map(|y| {
            let height = ((y as f64 + 0.5 - center.y) / half.y).clamp(-1.0, 1.0);
            let radius = if round { (1.0 - height * height).sqrt() } else { 1.0 };
            let phase = y.rem_euclid(2);
            let rough = (dice.roll() - 0.5) * f64::from(jaggedness.clamp(0.0, 1.0));
            let x = joints(center.x, (half.x * radius + rough).max(0.0), phase);
            let strips = if round {
                (x[0]..x[1]).step_by(2).map(|start| {
                    let along = (start as f64 + 1.0 - center.x) / half.x;
                    let radius = (radius * radius - along * along).max(0.0).sqrt();
                    let z = joints(center.z, (half.z * radius + rough).max(0.0), phase);
                    Strip { x: [start, start + 2], z }
                }).collect()
            } else {
                vec![Strip { x, z: joints(center.z, (half.z + rough).max(0.0), phase) }]
            };
            Course(strips)
        }).collect();
        let lines = |get: fn(&Strip) -> [i64; 2]| {
            let mut breaks: Vec<_> = faces.iter().flat_map(|row| row.0.iter()).flat_map(get).collect();
            breaks.sort_unstable();
            breaks.dedup();
            breaks
        };
        let (xs, zs) = (lines(|one| one.x), lines(|one| one.z));
        let mut mesh = TriMesh { slots, ..TriMesh::default() };
        for (index, course) in faces.iter().enumerate() {
            let y = bottom + index as i64;
            let next_joint = |lines: &[i64], index: usize| [lines[index], lines[index + 1]];
            for i in 0..xs.len() - 1 {
                let x = next_joint(&xs, i);
                for j in 0..zs.len() - 1 {
                    let z = next_joint(&zs, j);
                    if !course.contains(x, z) {
                        continue;
                    }
                    let low = DVec3::new(x[0] as f64, y as f64, z[0] as f64) * self.joint;
                    let high = DVec3::new(x[1] as f64, (y + 1) as f64, z[1] as f64) * self.joint;
                    let below = index.checked_sub(1).and_then(|other| faces.get(other)).is_some_and(|other| other.contains(x, z));
                    let above = faces.get(index + 1).is_some_and(|other| other.contains(x, z));
                    let left = i > 0 && course.contains(next_joint(&xs, i - 1), z);
                    let right = i + 2 < xs.len() && course.contains(next_joint(&xs, i + 1), z);
                    let back = j > 0 && course.contains(x, next_joint(&zs, j - 1));
                    let front = j + 2 < zs.len() && course.contains(x, next_joint(&zs, j + 1));
                    for (axis, far, exposed) in [
                        (0, false, !left), (0, true, !right),
                        (1, false, !below), (1, true, !above),
                        (2, false, !back), (2, true, !front),
                    ] {
                        if exposed {
                            face(&mut mesh, low, high, axis, far, slot);
                        }
                    }
                }
            }
        }
        self.to_model(&mut mesh);
        mesh
    }

    pub(super) fn break_out(self, mesh: &TriMesh, wanted: u32, seed: u32, run: &Run) -> Result<Vec<Piece>, PiecesError> {
        let mut mesh = mesh.clone();
        let back = self.axes.transpose();
        mesh.positions.iter_mut().for_each(|p| *p = snapped(self.into_courses(p.as_dvec3())).as_vec3());
        mesh.normals.iter_mut().for_each(|n| *n = (back * n.as_dvec3()).as_vec3());
        let stock = Arc::new(Stock::new(&mesh, &Affine3A::IDENTITY).map_err(|_| PiecesError::Torn)?);
        let slots = stock.slots();
        let (low, high) = stock.bounds();
        let boxes = self.boxes(low, high, wanted, seed)?;
        let interior = Arc::new(vec![MaterialSlot::opaque("masonry joint")]);
        let pieces = each(run, boxes.len(), move |index| -> Result<Vec<Piece>, PiecesError> {
            let (low, high) = boxes[index];
            let mut body = TriMesh { slots: (*interior).clone(), ..TriMesh::default() };
            for axis in 0..3 {
                for far in [false, true] {
                    face(&mut body, low, high, axis, far, 0);
                }
            }
            let Some(part) = stock.inside(&body).map_err(|_| PiecesError::Torn)? else { return Ok(Vec::new()) };
            let cell = Cell { body: Convex::block(low, high), tags: Convex::BOX.to_vec() };
            let pieces = apart(part, cell, slots).into_iter().filter_map(|part: Part| {
                let hull = hull::of(&part, slots)?;
                (part.volume > f64::from(super::region::LEAST)).then(|| part.finish(hull, slots, Vec3::ONE))
            }).collect::<Vec<_>>();
            Ok(pieces)
        })?;
        let mut rubble = Vec::new();
        for pieces in pieces {
            for mut piece in pieces? {
                self.to_model(&mut piece.mesh);
                piece.hull.points.iter_mut().for_each(|p| *p = self.into_model(p.as_dvec3()).as_vec3());
                piece.middle = (self.axes * piece.middle.as_dvec3() + self.origin).as_vec3();
                rubble.push(piece);
            }
        }
        if rubble.len() > MOST_PIECES {
            rubble.sort_by(|a, b| b.volume.total_cmp(&a.volume));
            rubble.truncate(MOST_PIECES);
        }
        Ok(rubble)
    }

    fn boxes(self, low: DVec3, high: DVec3, wanted: u32, seed: u32) -> Result<Vec<(DVec3, DVec3)>, PiecesError> {
        let size = (high - low).abs().as_vec3();
        let low = low / self.joint;
        let high = high / self.joint;
        if low.abs().max_element().max(high.abs().max_element()) > 1e7 || (high - low).max_element() > 512.0 {
            return Err(PiecesError::TooManyBricks { unit: self.unit, size });
        }
        let first = low.y.floor() as i64;
        let last = high.y.ceil() as i64;
        let long = if (high.x - low.x) * self.joint.x >= (high.z - low.z) * self.joint.z { 0 } else { 2 };
        let thin = 2 - long;
        let transverse = 2.0 * self.joint[thin];
        let length = (LONGEST * LONGEST - transverse * transverse - self.joint.y * self.joint.y).max(0.0).sqrt();
        let most = (length / (2.0 * self.joint[long])).floor().clamp(1.0, 3.0) as i64;
        let bricks = (high - low).element_product() / 4.0;
        let large = (bricks / f64::from(wanted.max(1)) / most as f64).clamp(0.2, 0.8);
        let mut dice = Dice::new(seed);
        let mut boxes = Vec::new();
        for course in first..last {
            let phase = course.rem_euclid(2);
            let mut across = before_joint(low[thin], phase);
            while (across as f64) < high[thin] {
                let mut from = before_joint(low[long], phase);
                while (from as f64) < high[long] {
                    let run = if dice.roll() < large { most } else { 1 + (dice.bits() % most as u64) as i64 };
                    let to = from + 2 * run;
                    let (mut a, mut b) = (DVec3::ZERO, DVec3::ZERO);
                    (a[long], b[long]) = (from as f64, to as f64);
                    (a[thin], b[thin]) = (across as f64, (across + 2) as f64);
                    (a.y, b.y) = (course as f64, (course + 1) as f64);
                    boxes.push((a * self.joint, b * self.joint));
                    if boxes.len() > 4096 {
                        return Err(PiecesError::TooManyBricks { unit: self.unit, size });
                    }
                    from = to;
                }
                across += 2;
            }
        }
        Ok(boxes)
    }
}

struct Strip {
    x: [i64; 2],
    z: [i64; 2],
}

struct Course(Vec<Strip>);

impl Course {
    fn contains(&self, x: [i64; 2], z: [i64; 2]) -> bool {
        let first = self.0.partition_point(|strip| strip.x[1] <= x[0]);
        self.0.get(first).is_some_and(|strip| strip.x[0] <= x[0] && x[1] <= strip.x[1] && strip.z[0] <= z[0] && z[1] <= strip.z[1])
    }
}

fn before_joint(at: f64, phase: i64) -> i64 {
    ((at - phase as f64) * 0.5).floor() as i64 * 2 + phase
}

fn joints(at: f64, half: f64, phase: i64) -> [i64; 2] {
    let near = |at: f64| ((at - phase as f64) * 0.5).round() as i64 * 2 + phase;
    let center = before_joint(at, phase);
    [near(at - half).min(center), near(at + half).max(center + 2)]
}

fn face(mesh: &mut TriMesh, low: DVec3, high: DVec3, axis: usize, far: bool, slot: u8) {
    let (u, v) = ((axis + 1) % 3, (axis + 2) % 3);
    let normal = DVec3::AXES[axis] * if far { 1.0 } else { -1.0 };
    let across = if axis == 1 { DVec3::X } else { DVec3::Y.cross(normal) };
    let up = normal.cross(across);
    let first = mesh.positions.len() as u32;
    for (horizontal, vertical) in [(false, false), (true, false), (true, true), (false, true)] {
        let mut p = low;
        p[axis] = if far { high[axis] } else { low[axis] };
        if horizontal { p[u] = high[u]; }
        if vertical { p[v] = high[v]; }
        mesh.positions.push(snapped(p).as_vec3());
        mesh.normals.push(normal.as_vec3());
        mesh.uvs.push(Vec2::new(across.dot(p) as f32, -up.dot(p) as f32));
    }
    let faces = if far { [[0, 1, 2], [0, 2, 3]] } else { [[0, 2, 1], [0, 3, 2]] };
    mesh.indices.extend(faces.map(|corners| corners.map(|at| first + at)));
    mesh.triangle_slots.extend([slot; 2]);
}
