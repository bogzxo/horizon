use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, OnceLock, PoisonError};
use std::sync::atomic::{AtomicU64, Ordering};

use glam::{Quat, Vec3};
use rapier3d::math::Pose;
use rapier3d::parry::shape::{ConvexPolyhedron, SharedShape, TriMesh, TriMeshFlags};

use crate::convert::{pose, vector};

/// The content hash of a static shape. Equal shapes share one key.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord, serde::Serialize, serde::Deserialize)]
pub struct ShapeKey(pub [u8; 32]);

#[derive(Clone, Debug, PartialEq)]
pub enum ShapePiece {
    Box {
        center: Vec3,
        rotation: Quat,
        half_extent: Vec3,
    },
    Ball {
        center: Vec3,
        radius: f32,
    },
    /// Along Y.
    Cylinder {
        center: Vec3,
        half_height: f32,
        radius: f32,
    },
    /// Along Y. `half_height` is that of the straight part.
    Capsule {
        center: Vec3,
        half_height: f32,
        radius: f32,
    },
    /// The hull of these points.
    Convex {
        points: Vec<Vec3>,
    },
}

#[derive(Clone, Debug, PartialEq)]
pub enum ShapeData {
    /// Triangles, such as the collision section of a `.hmesh`, which is shared with whoever read it.
    Mesh { positions: Arc<[[f32; 3]]>, indices: Arc<[[u32; 3]]> },
    /// What a prototype block is made of.
    Pieces(Vec<ShapePiece>),
}

/// Every static shape a world may use. It is filled from cooked meshes and blocks, never from a snapshot.
#[derive(Clone, Debug)]
pub struct ShapeRegistry {
    shapes: BTreeMap<ShapeKey, SharedData>,
    losses: u64,
}

/// A static shape and what was worked out from it, for a [`ShapeRegistry`]. Its copies share both, so one thread can work out
/// what the world of another one will ask for.
#[derive(Clone, Debug)]
pub struct SharedData {
    data: Arc<ShapeData>,
    worked_out: Arc<WorkedOut>,
}

/// What was worked out from the triangles of a shape at their own size. Things that stand around are of all sizes, and
/// working it out for each took seconds in a level with a few hundred boulders. Worlds that share a shape share this too.
#[derive(Default)]
struct WorkedOut {
    mesh: OnceLock<Option<Arc<TriMesh>>>,
    hull: OnceLock<Option<ConvexPolyhedron>>,
    /// Those of [`SharedData::work_out`] until somebody takes them, by scale and whether it is the hull.
    ahead: Mutex<Vec<(Vec3, bool, Option<SharedShape>)>>,
}

impl std::fmt::Debug for WorkedOut {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let has = |is_there: bool| if is_there { "worked out" } else { "not yet" };
        write!(f, "mesh {}, hull {}", has(self.mesh.get().is_some()), has(self.hull.get().is_some()))
    }
}

impl SharedData {
    pub fn new(data: impl Into<Arc<ShapeData>>) -> Self {
        Self { data: data.into(), worked_out: Arc::default() }
    }

    /// Works out the triangles, or with `true` the hull, at each of these scales. The first world that asks for one of them
    /// has it at once.
    pub fn work_out(&self, wanted: &[(Vec3, bool)]) {
        for (scale, hull) in wanted {
            if self.ahead().iter().any(|(of, is_hull, _)| of == scale && is_hull == hull) {
                continue;
            }
            let shape = self.triangles(*scale, *hull);
            self.ahead().push((*scale, *hull, shape));
        }
    }

    fn ahead(&self) -> std::sync::MutexGuard<'_, Vec<(Vec3, bool, Option<SharedShape>)>> {
        self.worked_out.ahead.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn take_ahead(&self, scale: Vec3, hull: bool) -> Option<Option<SharedShape>> {
        let mut ahead = self.ahead();
        let at = ahead.iter().position(|(of, is_hull, _)| *of == scale && *is_hull == hull)?;
        Some(ahead.swap_remove(at).2)
    }

    /// The triangles or their hull at a scale. `None` without a volume and triangles, and for a shape of another kind.
    fn triangles(&self, scale: Vec3, hull: bool) -> Option<SharedShape> {
        let ShapeData::Mesh { positions, indices } = &*self.data else { return None };
        let points = |scale| positions.iter().map(|p| vector(Vec3::from_array(*p) * scale)).collect::<Vec<_>>();
        // `scaled` of a mesh and of a hull turns their normals the wrong way when the sides grow by different amounts.
        let evenly = scale.x > 0.0 && scale == Vec3::splat(scale.x);
        if hull {
            let whole = self.worked_out.hull.get_or_init(|| {
                if positions.len() < 4 { None } else { ConvexPolyhedron::from_convex_hull(&points(Vec3::ONE)) }
            });
            let whole = whole.as_ref()?;
            if evenly {
                return whole.clone().scaled(vector(scale)).map(SharedShape::new);
            }
            // The corners of the hull are those of the scaled one too, and few.
            return SharedShape::convex_hull(&whole.points().iter().map(|p| *p * vector(scale)).collect::<Vec<_>>());
        }
        // Mirrored triangles go round the other way, and their insides would be the side that counts.
        let is_mirrored = |scale: Vec3| scale.x * scale.y * scale.z < 0.0;
        let around = |scale| match is_mirrored(scale) {
            true => indices.iter().map(|[a, b, c]| [*a, *c, *b]).collect(),
            false => indices.to_vec(),
        };
        // Without the fix a body that slides over a flat floor trips on the edges inside it.
        let mesh = |scale| TriMesh::with_flags(points(scale), around(scale), TriMeshFlags::FIX_INTERNAL_EDGES).ok();
        if !evenly {
            return mesh(scale).map(SharedShape::new);
        }
        let whole = self.worked_out.mesh.get_or_init(|| mesh(Vec3::ONE).map(Arc::new)).as_ref()?;
        if scale == Vec3::ONE {
            return Some(SharedShape(whole.clone()));
        }
        Some(SharedShape::new(TriMesh::clone(whole).scaled(vector(scale))))
    }
}

impl Default for ShapeRegistry {
    fn default() -> Self {
        Self { shapes: BTreeMap::new(), losses: next() }
    }
}

/// One counter for all registries, so that a new one is never taken for the one before.
fn next() -> u64 {
    static LAST: AtomicU64 = AtomicU64::new(0);
    LAST.fetch_add(1, Ordering::Relaxed) + 1
}

impl ShapeRegistry {
    pub fn insert(&mut self, key: ShapeKey, shape: impl Into<Arc<ShapeData>>) {
        self.insert_shared(key, SharedData::new(shape));
    }
    /// The same with what is worked out from the shape already.
    pub fn insert_shared(&mut self, key: ShapeKey, shape: SharedData) {
        self.shapes.insert(key, shape);
    }
    pub fn get(&self, key: ShapeKey) -> Option<&Arc<ShapeData>> {
        self.shapes.get(&key).map(|shape| &shape.data)
    }
    pub fn remove(&mut self, key: ShapeKey) -> bool {
        let was = self.shapes.remove(&key).is_some();
        if was {
            self.losses = next();
        }
        was
    }
    /// Takes over every shape of `other`.
    pub fn merge(&mut self, other: &Self) {
        for (key, shape) in &other.shapes {
            self.shapes.entry(*key).or_insert_with(|| shape.clone());
        }
    }
    /// Another number whenever a shape was taken out, and in every new registry. While it stays the same, a shape that
    /// was there is there.
    pub fn losses(&self) -> u64 {
        self.losses
    }
    pub fn len(&self) -> usize {
        self.shapes.len()
    }
    pub fn is_empty(&self) -> bool {
        self.shapes.is_empty()
    }
}

/// Which registered shape a collider has, in a snapshot and in the cache of built shapes.
#[derive(Clone, Copy, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub(crate) struct Built {
    pub key: ShapeKey,
    pub scale: Vec3,
    /// The hull of the shape instead of the shape.
    pub hull: bool,
    /// Whether it goes along with a body or a character, and so moves in every tick.
    pub carried: bool,
}

pub(crate) type Order = (ShapeKey, [u32; 3], [bool; 2]);

/// From this many corners on, a hull that is carried gets a list around it.
const MANY: usize = 32;

impl Built {
    /// The same with a total order.
    pub fn order(&self) -> Order {
        (self.key, self.scale.to_array().map(f32::to_bits), [self.hull, self.carried])
    }

    /// `None` when the registry lacks the shape or it has no volume and no triangles.
    pub fn build(&self, registry: &ShapeRegistry) -> Option<SharedShape> {
        let shape = registry.shapes.get(&self.key)?;
        match (&*shape.data, self.hull) {
            (ShapeData::Mesh { .. }, hull) => {
                shape.take_ahead(self.scale, hull).unwrap_or_else(|| shape.triangles(self.scale, hull))
            }
            (ShapeData::Pieces(pieces), false) => {
                let mut parts: Vec<_> = pieces.iter().filter_map(|piece| part(piece, self.scale)).collect();
                match parts.len() {
                    0 => None,
                    // One piece in the middle needs no list around it.
                    // But rapier turns every corner of a hull to find the box around it, each time it moves. A list
                    // knows its own box, and only that is turned.
                    1 if parts[0].0 == Pose::IDENTITY && !(self.carried && corners_of(&parts[0].1) >= MANY) => {
                        parts.pop().map(|(_, shape)| shape)
                    }
                    _ => Some(SharedShape::compound(parts)),
                }
            }
            (ShapeData::Pieces(pieces), true) => hull(pieces.iter().flat_map(corners).map(|p| p * self.scale)),
        }
    }
}

fn corners_of(shape: &SharedShape) -> usize {
    shape.as_convex_polyhedron().map_or(0, |hull| hull.points().len())
}

fn hull(points: impl Iterator<Item = Vec3>) -> Option<SharedShape> {
    let points: Vec<_> = points.map(vector).collect();
    if points.len() < 4 { None } else { SharedShape::convex_hull(&points) }
}

fn part(piece: &ShapePiece, scale: Vec3) -> Option<(Pose, SharedShape)> {
    let size = scale.abs();
    let around = size.x.max(size.z);
    let at = |center: &Vec3, rotation: Quat| pose(*center * scale, rotation);
    Some(match piece {
        ShapePiece::Box { center, rotation, half_extent } => {
            let half = *half_extent * size;
            (at(center, *rotation), SharedShape::cuboid(half.x, half.y, half.z))
        }
        ShapePiece::Ball { center, radius } => {
            (at(center, Quat::IDENTITY), SharedShape::ball(radius * size.max_element()))
        }
        ShapePiece::Cylinder { center, half_height, radius } => {
            (at(center, Quat::IDENTITY), SharedShape::cylinder(half_height * size.y, radius * around))
        }
        ShapePiece::Capsule { center, half_height, radius } => {
            (at(center, Quat::IDENTITY), SharedShape::capsule_y(half_height * size.y, radius * around))
        }
        ShapePiece::Convex { points } => (Pose::IDENTITY, hull(points.iter().map(|p| *p * scale))?),
    })
}

/// Points whose hull holds the piece. A round piece is held by its box.
fn corners(piece: &ShapePiece) -> Vec<Vec3> {
    let (center, rotation, half) = match piece {
        ShapePiece::Convex { points } => return points.clone(),
        ShapePiece::Box { center, rotation, half_extent } => (*center, *rotation, *half_extent),
        ShapePiece::Ball { center, radius } => (*center, Quat::IDENTITY, Vec3::splat(*radius)),
        ShapePiece::Cylinder { center, half_height, radius } => {
            (*center, Quat::IDENTITY, Vec3::new(*radius, *half_height, *radius))
        }
        ShapePiece::Capsule { center, half_height, radius } => {
            (*center, Quat::IDENTITY, Vec3::new(*radius, half_height + radius, *radius))
        }
    };
    let sign = |bit: i32| if bit == 0 { -1.0 } else { 1.0 };
    (0..8).map(|i| center + rotation * (half * Vec3::new(sign(i & 1), sign(i & 2), sign(i & 4)))).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use rapier3d::parry::query::Ray;

    /// What was worked out ahead is what the first world gets, and nothing of it stays behind.
    #[test]
    fn a_shape_worked_out_ahead_is_taken_once() {
        let ball = horizon_mesh3d::primitives::sphere(1.0, 12);
        let shape = SharedData::new(ShapeData::Mesh {
            positions: ball.positions.iter().map(|p| p.to_array()).collect(),
            indices: ball.indices.into(),
        });
        let wanted = [(Vec3::splat(2.0), true), (Vec3::ONE, false), (Vec3::splat(3.0), false)];
        std::thread::scope(|scope| _ = scope.spawn(|| shape.work_out(&wanted)));
        let mut registry = ShapeRegistry::default();
        registry.insert_shared(ShapeKey([9; 32]), shape.clone());
        for (left, (scale, hull)) in wanted.into_iter().enumerate().map(|(at, wanted)| (2 - at, wanted)) {
            for carried in [false, true] {
                let built = Built { key: ShapeKey([9; 32]), scale, hull, carried }.build(&registry).unwrap();
                assert!((built.compute_local_aabb().maxs.x - scale.x).abs() < 0.05, "{scale}");
                assert_eq!(built.as_trimesh().is_none(), hull);
                assert_eq!(shape.ahead().len(), left);
            }
        }
    }

    /// Things of many sizes share what is worked out at one size, and it is the shape that each would get by itself.
    #[test]
    fn a_scaled_shape_is_the_one_made_of_scaled_corners() {
        let mut lump = horizon_mesh3d::primitives::sphere(1.0, 24);
        for at in &mut lump.positions {
            *at *= 1.0 + 0.2 * (at.x * 5.0).sin() * (at.y * 4.0 + at.z).cos();
        }
        let positions: Arc<[[f32; 3]]> = lump.positions.iter().map(|p| p.to_array()).collect();
        let indices: Arc<[[u32; 3]]> = lump.indices.clone().into();
        let key = ShapeKey([7; 32]);
        let mut registry = ShapeRegistry::default();
        registry.insert(key, ShapeData::Mesh { positions: positions.clone(), indices: indices.clone() });
        let beside = registry.clone();
        let mirrored = [Vec3::new(-1.0, 1.0, 1.0), Vec3::new(2.0, -1.0, -1.5), Vec3::splat(-1.0)];
        let whole = [Vec3::ONE, Vec3::splat(2.5), Vec3::splat(0.31), Vec3::new(1.0, 3.0, 0.5)];
        for scale in whole.into_iter().chain(mirrored) {
            // An odd number of mirrors turns the triangles round.
            let odd = scale.to_array().iter().filter(|side| **side < 0.0).count() % 2 == 1;
            let indices: Vec<_> = indices.iter().map(|[a, b, c]| if odd { [*a, *c, *b] } else { [*a, *b, *c] }).collect();
            let points: Vec<_> = positions.iter().map(|p| vector(Vec3::from_array(*p) * scale)).collect();
            let built = |hull| Built { key, scale, hull, carried: false }.build(&registry).unwrap();
            let own = [
                SharedShape::trimesh_with_flags(points.clone(), indices, TriMeshFlags::FIX_INTERNAL_EDGES).unwrap(),
                SharedShape::convex_hull(&points).unwrap(),
            ];
            for (shared, own) in [built(false), built(true)].iter().zip(&own) {
                let (a, b) = (shared.compute_local_aabb(), own.compute_local_aabb());
                assert!((a.mins - b.mins).length() + (a.maxs - b.maxs).length() < 1e-4, "{scale}: {a:?} and {b:?}");
                for i in 0..200 {
                    let turn = i as f32 * 0.7;
                    let from = Vec3::new(turn.cos() * 9.0, (i as f32 * 0.31).sin() * 6.0, turn.sin() * 9.0);
                    let ray = Ray::new(vector(from), vector((Vec3::new(0.05, 0.1, 0.0) - from).normalize()));
                    let hit = |shape: &SharedShape| shape.cast_local_ray_and_get_normal(&ray, 100.0, true).unwrap();
                    let (a, b) = (hit(shared), hit(own));
                    assert!((a.time_of_impact - b.time_of_impact).abs() < 1e-3, "{scale}: {a:?} and {b:?}");
                    assert!(a.normal.dot(b.normal) > 0.99, "{scale}: {a:?} and {b:?}");
                }
            }
            // Whoever goes by the way the triangles turn finds the outside where it is.
            let whole = built(false);
            for triangle in whole.as_trimesh().unwrap().triangles().step_by(7) {
                if let Some(normal) = triangle.normal() {
                    assert!(normal.dot(triangle.center()) > 0.0, "{scale}: {triangle:?} shows its inside");
                }
            }
        }
        let known = &beside.shapes[&key].worked_out;
        assert!(known.mesh.get().is_some() && known.hull.get().is_some(), "another world works it out again");
    }
}
