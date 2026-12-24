use std::collections::BTreeMap;
use std::sync::{Arc, OnceLock};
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
    shapes: BTreeMap<ShapeKey, (Arc<ShapeData>, Arc<Unscaled>)>,
    losses: u64,
}

/// What was worked out from the triangles of a shape at their own size. Things that stand around are of all sizes, and
/// working it out for each took seconds in a level with a few hundred boulders. Worlds that share a shape share this too.
#[derive(Debug, Default)]
struct Unscaled {
    mesh: OnceLock<Option<TriMesh>>,
    hull: OnceLock<Option<ConvexPolyhedron>>,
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
        self.shapes.insert(key, (shape.into(), Arc::default()));
    }
    pub fn get(&self, key: ShapeKey) -> Option<&Arc<ShapeData>> {
        self.shapes.get(&key).map(|(shape, _)| shape)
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
        let (shape, unscaled) = registry.shapes.get(&self.key)?;
        let points = |positions: &[[f32; 3]], scale| positions.iter().map(|p| vector(Vec3::from_array(*p) * scale)).collect::<Vec<_>>();
        // `scaled` of a mesh and of a hull turns their normals the wrong way when the sides grow by different amounts.
        let evenly = self.scale.x > 0.0 && self.scale == Vec3::splat(self.scale.x);
        match (&**shape, self.hull) {
            (ShapeData::Mesh { positions, indices }, false) => {
                // Without the fix a body that slides over a flat floor trips on the edges inside it.
                let mesh = |scale| {
                    TriMesh::with_flags(points(positions, scale), indices.to_vec(), TriMeshFlags::FIX_INTERNAL_EDGES).ok()
                };
                let mesh = if evenly {
                    unscaled.mesh.get_or_init(|| mesh(Vec3::ONE)).clone()?.scaled(vector(self.scale))
                } else {
                    mesh(self.scale)?
                };
                Some(SharedShape::new(mesh))
            }
            (ShapeData::Mesh { positions, .. }, true) => {
                let whole = unscaled.hull.get_or_init(|| {
                    if positions.len() < 4 { None } else { ConvexPolyhedron::from_convex_hull(&points(positions, Vec3::ONE)) }
                });
                let whole = whole.as_ref()?;
                if evenly {
                    return whole.clone().scaled(vector(self.scale)).map(SharedShape::new);
                }
                // The corners of the hull are those of the scaled one too, and few.
                SharedShape::convex_hull(&whole.points().iter().map(|p| *p * vector(self.scale)).collect::<Vec<_>>())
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
        for scale in [Vec3::ONE, Vec3::splat(2.5), Vec3::splat(0.31), Vec3::new(1.0, 3.0, 0.5), Vec3::new(-1.0, 1.0, 1.0)] {
            let points: Vec<_> = positions.iter().map(|p| vector(Vec3::from_array(*p) * scale)).collect();
            let built = |hull| Built { key, scale, hull, carried: false }.build(&registry).unwrap();
            let own = [
                SharedShape::trimesh_with_flags(points.clone(), indices.to_vec(), TriMeshFlags::FIX_INTERNAL_EDGES).unwrap(),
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
        }
        let known = &beside.shapes[&key].1;
        assert!(known.mesh.get().is_some() && known.hull.get().is_some(), "another world works it out again");
    }
}
