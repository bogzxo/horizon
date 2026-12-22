//! 3D physics: bodies, colliders, queries, the character sweep and spring arms, over `rapier3d`.
//!
//! No rapier type appears in the public API, because rapier brings its own version of `glam`. Everything
//! is in metres, seconds and kilograms, and angular velocities are radians a second. Bodies are handled
//! in the order of their entity ids, so the same input gives the same bits.
//!
//! The public types are frozen after wave 0. Slot 1F fills the crate; until then a world has no bodies
//! and every query misses.
#![forbid(unsafe_code)]

use glam::Vec3;
use horizon_scene::{EntityId, SnapshotError, World};

mod components;
pub mod pose;
mod shapes;

// Named here for slot 1F, which builds the solver and its snapshots on them.
use bincode as _;
use horizon_mesh3d as _;
use rapier3d as _;

pub use components::{
    BlockCollider3D, BodyKind3D, CharacterBody3D, Collider3D, ColliderShape3D, RigidBody3D, SpringArm3D,
};
pub use shapes::{ShapeData, ShapeKey, ShapePiece, ShapeRegistry};

/// Layers are bits, as in 2D. Names belong to the project and are resolved when a document is read.
pub const ALL_LAYERS: u32 = u32::MAX;

/// What a query may hit.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Filter {
    /// Layers it may hit.
    pub mask: u32,
    /// Leaves out one entity, usually the one that asks, with everything below it.
    pub exclude: Option<EntityId>,
    pub sensors: bool,
}

impl Default for Filter {
    /// Every solid collider.
    fn default() -> Self {
        Self { mask: ALL_LAYERS, exclude: None, sensors: false }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Hit3D {
    pub point: Vec3,
    /// Points away from what was hit.
    pub normal: Vec3,
    /// How far the ray or shape travelled.
    pub distance: f32,
    pub entity: EntityId,
}

/// Where a character stands after the last step.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct CharacterState3D {
    pub on_floor: bool,
    pub on_wall: bool,
    pub on_ceiling: bool,
    /// Zero in the air.
    pub floor_normal: Vec3,
    /// Of the body the character stands on, at the contact point.
    pub platform_velocity: Vec3,
    /// Height of the feet after smoothing out steps, for the camera.
    pub smooth_height: f32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ContactPhase3D {
    Began,
    Ended,
}

/// Two colliders began or stopped touching during the last step. `a` is the smaller id.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Contact3D {
    pub phase: ContactPhase3D,
    pub a: EntityId,
    pub b: EntityId,
    /// One of the two is a sensor.
    pub sensor: bool,
    pub point: Vec3,
    /// From `a` to `b`.
    pub normal: Vec3,
}

/// The physics of one world. It lives in the world's resources.
#[derive(Default)]
pub struct Physics3D {
    shapes: ShapeRegistry,
}

impl Physics3D {
    pub fn new() -> Self {
        Self::default()
    }

    /// Static shapes by their hash. Snapshots hold the hashes only.
    pub fn shapes(&self) -> &ShapeRegistry {
        &self.shapes
    }
    pub fn shapes_mut(&mut self) -> &mut ShapeRegistry {
        &mut self.shapes
    }

    /// Adds, removes and moves what changed in the world since the last call.
    pub fn sync(&mut self, _world: &World) {}

    /// Kinematic platforms, then bodies, then characters, then spring arms.
    pub fn step(&mut self, _dt: f32, _gravity: Vec3) {}

    /// Puts poses and velocities back into the world.
    pub fn write_back(&self, _world: &mut World) {}

    pub fn raycast(&self, _from: Vec3, _direction: Vec3, _distance: f32, _filter: Filter) -> Option<Hit3D> {
        None
    }

    pub fn spherecast(
        &self,
        _from: Vec3,
        _direction: Vec3,
        _distance: f32,
        _radius: f32,
        _filter: Filter,
    ) -> Option<Hit3D> {
        None
    }

    /// Sweeps an upright capsule. `from` is its middle and `height` its whole height.
    pub fn capsulecast(
        &self,
        _from: Vec3,
        _direction: Vec3,
        _distance: f32,
        _radius: f32,
        _height: f32,
        _filter: Filter,
    ) -> Option<Hit3D> {
        None
    }

    /// Adds every entity within `radius` of `at` to `into`, in the order of their ids.
    pub fn overlap(&self, _at: Vec3, _radius: f32, _filter: Filter, _into: &mut Vec<EntityId>) {}

    /// `None` for an entity without a `CharacterBody3D`.
    pub fn character(&self, _entity: EntityId) -> Option<CharacterState3D> {
        None
    }

    /// The character jumps: the next step doesn't hold it to the floor.
    pub fn leave_floor(&mut self, _entity: EntityId) {}

    /// An impulse in newton seconds on a dynamic body, at its centre of mass unless a point is given.
    pub fn push(&mut self, _entity: EntityId, _impulse: Vec3, _at: Option<Vec3>) {}

    /// How long a spring arm is right now, or `None` for an entity without one.
    pub fn arm_length(&self, _entity: EntityId) -> Option<f32> {
        None
    }

    /// What began and ended during the last step, in the order of the ids.
    pub fn contacts(&self) -> &[Contact3D] {
        &[]
    }

    /// Everything the next step depends on, but not the static shapes.
    pub fn encode(&self, _out: &mut Vec<u8>) {}

    /// Replaces the whole state. It fails when `shapes` lacks one the state names, and then nothing changes.
    pub fn decode(&mut self, bytes: &[u8], _shapes: &ShapeRegistry) -> Result<(), SnapshotError> {
        if bytes.is_empty() {
            return Ok(());
        }
        Err(SnapshotError::CodecDecode {
            kind: "resource",
            tag: "horizon.physics3d".into(),
            message: "3D physics is not built yet".into(),
        })
    }
}
