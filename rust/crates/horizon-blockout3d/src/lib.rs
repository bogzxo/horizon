//! Prototype blocks: parametric shapes, their colliders and distance functions, and CSG between them.
//!
//! The public types of this file are frozen. [`shape`], [`collider`], [`distance`] and [`csg`] are
//! filled by their own slots.
#![forbid(unsafe_code)]

use glam::{Quat, Vec3, Vec4};
use horizon_mesh3d::TriMesh;

pub mod collider;
pub mod csg;
pub mod distance;
pub mod pieces;
pub mod shape;

#[derive(Clone, Debug, Default, PartialEq, serde::Serialize, serde::Deserialize)]
pub enum BlockShape {
    #[default]
    Box,
    Sphere { sides: u16 },
    Cylinder { sides: u16 },
    Capsule { sides: u16 },
    Wedge,
    /// With `open` there is room below: each step is a slab of two steps' height instead of reaching the ground.
    LinearStairs { steps: u16, open: bool },
    /// `angle` in degrees, `open` as for straight stairs.
    CurvedStairs { steps: u16, angle: f32, inner_radius: f32, open: bool },
    Archway { thickness: f32, sides: u16 },
    /// `opening` is x, y, width and height in metres, from the middle of the wall's bottom edge.
    DoorwayWall { opening: Vec4 },
    WindowWall { opening: Vec4 },
    HollowRoom { thickness: f32, openings: Vec<RoomOpening> },
    Corridor { thickness: f32 },
    /// `base` and `capital` are heights in metres.
    Pillar { sides: u16, base: f32, capital: f32 },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
pub enum RoomSide {
    /// -Z
    Front,
    /// +Z
    Back,
    /// -X
    Left,
    /// +X
    Right,
    /// -Y
    Floor,
    /// +Y
    Ceiling,
}

/// A hole through one side of a room.
#[derive(Clone, Copy, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct RoomOpening {
    pub side: RoomSide,
    /// x, y, width and height in metres, as for a doorway wall.
    pub opening: Vec4,
}

#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct BlockSpec {
    pub shape: BlockShape,
    /// Metres along each axis.
    pub size: Vec3,
}

impl Default for BlockSpec {
    fn default() -> Self {
        Self { shape: BlockShape::Box, size: Vec3::ONE }
    }
}

/// Names one cooked block mesh. Lengths are whole millimetres, so equal blocks share a key however they
/// were typed in. Blocks whose mesh doesn't depend on their size all have `size` of 1000.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord, serde::Serialize, serde::Deserialize)]
pub struct BlockKey {
    /// The place of the shape in [`BlockShape`].
    pub shape: u8,
    pub size: [i32; 3],
    /// The shape's own parameters in order: counts as they are, lengths in mm, angles in 1/1000 degree.
    pub parameters: Vec<i32>,
}

/// A piece of a block's collider, in the block's own space and in metres.
#[derive(Clone, Debug, PartialEq)]
pub enum ColliderPiece {
    Box { center: Vec3, rotation: Quat, half_extent: Vec3 },
    Ball { center: Vec3, radius: f32 },
    /// Along Y.
    Cylinder { center: Vec3, half_height: f32, radius: f32 },
    /// Along Y. `half_height` is that of the straight part.
    Capsule { center: Vec3, half_height: f32, radius: f32 },
    /// The hull of these points.
    Convex { points: Vec<Vec3> },
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct BlockCollider {
    pub pieces: Vec<ColliderPiece>,
}

/// One term of a block's distance function.
#[derive(Clone, Debug, PartialEq)]
pub enum DistancePiece {
    Box { center: Vec3, rotation: Quat, half_extent: Vec3 },
    Ellipsoid { center: Vec3, radii: Vec3 },
    /// Along Y, with elliptical ends of these radii.
    Cylinder { center: Vec3, half_height: f32, radius_x: f32, radius_z: f32 },
    Capsule { center: Vec3, half_height: f32, radius: f32 },
    /// The inside of these planes: `dot(normal, p) - distance` is negative in all of them.
    Convex { planes: Vec<Vec4> },
}

/// A block's distance function for the GI cascades: the union of `solid` minus the union of `holes`.
/// Exact, or a lower bound of the true distance. Negative inside.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct BlockDistance {
    pub solid: Vec<DistancePiece>,
    pub holes: Vec<DistancePiece>,
}

impl BlockDistance {
    /// Metres from `point`, which is in the block's own space, to the surface.
    pub fn at(&self, point: Vec3) -> f32 {
        distance::evaluate(self, point)
    }
}

impl BlockSpec {
    /// The mesh to cook and the instance scale that makes it this size.
    pub fn canonical(&self) -> (BlockKey, Vec3) {
        shape::canonical(self)
    }
    /// Closed, two-manifold, outward normals.
    pub fn mesh(&self) -> TriMesh {
        shape::mesh(self)
    }
    /// Primitives where one fits, else convex pieces.
    pub fn collider(&self) -> BlockCollider {
        collider::collider(self)
    }
    /// Exact or bounded, for the GI cascades.
    pub fn distance(&self) -> BlockDistance {
        distance::distance(self)
    }
}
