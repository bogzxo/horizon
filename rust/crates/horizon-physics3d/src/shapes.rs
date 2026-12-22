use std::collections::BTreeMap;
use std::sync::Arc;

use glam::{Quat, Vec3};

/// The content hash of a static shape. Equal shapes share one key.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord, serde::Serialize, serde::Deserialize)]
pub struct ShapeKey(pub [u8; 32]);

#[derive(Clone, Debug, PartialEq)]
pub enum ShapePiece {
    Box { center: Vec3, rotation: Quat, half_extent: Vec3 },
    Ball { center: Vec3, radius: f32 },
    /// Along Y.
    Cylinder { center: Vec3, half_height: f32, radius: f32 },
    /// Along Y. `half_height` is that of the straight part.
    Capsule { center: Vec3, half_height: f32, radius: f32 },
    /// The hull of these points.
    Convex { points: Vec<Vec3> },
}

#[derive(Clone, Debug, PartialEq)]
pub enum ShapeData {
    /// Triangles, such as the collision section of a `.hmesh`.
    Mesh { positions: Vec<[f32; 3]>, indices: Vec<[u32; 3]> },
    /// What a prototype block is made of.
    Pieces(Vec<ShapePiece>),
}

/// Every static shape a world may use. It is filled from cooked meshes and blocks, never from a snapshot.
#[derive(Clone, Debug, Default)]
pub struct ShapeRegistry {
    shapes: BTreeMap<ShapeKey, Arc<ShapeData>>,
}

impl ShapeRegistry {
    pub fn insert(&mut self, key: ShapeKey, shape: impl Into<Arc<ShapeData>>) {
        self.shapes.insert(key, shape.into());
    }
    pub fn get(&self, key: ShapeKey) -> Option<&Arc<ShapeData>> {
        self.shapes.get(&key)
    }
    pub fn remove(&mut self, key: ShapeKey) -> bool {
        self.shapes.remove(&key).is_some()
    }
    pub fn len(&self) -> usize {
        self.shapes.len()
    }
    pub fn is_empty(&self) -> bool {
        self.shapes.is_empty()
    }
}
