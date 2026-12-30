//! 3D physics: bodies, colliders, queries, the character sweep and spring arms, over `rapier3d`.
//!
//! No rapier type appears in the public API, because rapier brings its own version of `glam`. Everything
//! is in metres, seconds and kilograms, and angular velocities are radians a second. Bodies are handled
//! in the order of their entity ids, so the same input gives the same bits.
//!
//! The public types are frozen after wave 0.
//!
//! The solver, the queries and the character's sweep are rapier's and parry's. This crate adds what they
//! lack: the way between them and the components, what a character does with a platform, a floor and the
//! edge of a step (`character`), spring arms, and snapshots that leave the static shapes out.
#![forbid(unsafe_code)]

use glam::Vec3;
use horizon_scene::{EntityId, SnapshotError, World};

mod character;
mod components;
mod contacts;
mod convert;
mod floats;
#[cfg(test)]
mod floats_tests;
mod ground;
mod joints;
mod near;
mod pieces;
#[cfg(test)]
mod pieces_outside_tests;
#[cfg(test)]
mod pieces_tests;
pub mod pose;
mod query;
#[cfg(test)]
mod quiet_tests;
mod ragdoll;
mod round;
mod rubble;
mod scaled;
mod scene;
mod settle;
mod shapes;
mod snapshot;
mod solver;
mod sync;
#[cfg(test)]
mod tests;
#[cfg(all(feature = "tick-profile", not(target_arch = "wasm32")))]
mod tick_profile;
mod weather;
mod wet;

// The engine turns a mesh of this crate into a `ShapeData::Mesh`.
use horizon_mesh3d as _;

pub use components::{
    BlockCollider3D, BodyKind3D, CharacterBody3D, Collider3D, ColliderShape3D, RigidBody3D, SpringArm3D, TerrainCollider3D,
};
pub use ground::{GroundWanted, WalkSeen};
pub use joints::{Joint3D, JointKind3D};
pub use pieces::{Break3D, Breakable3DSetup, Dust3D, Explosion3D, PiecePlace3D};
pub use ragdoll::{Bend3D, PartPlace3D, Ragdoll3DSetup, RagdollPart3D};
pub use rubble::{Ground3D, settle, settle_cut};
pub use scene::{Problem3D, place};
pub use settle::Settling;
pub use shapes::{Bond3D, Fragment3D, Fragments3D, MeshRay, ShapeData, ShapeKey, ShapePiece, ShapeRegistry, ShapeStore, SharedData};

/// Says what an entity is made of, at a place on it or as a whole. `Auto` when nobody knows.
pub type Kinds3D = fn(&World, EntityId, Option<Vec3>) -> horizon_nature::SurfaceType;

/// Layers are bits, as in 2D. Names belong to the project and are resolved when a document is read.
pub const ALL_LAYERS: u32 = u32::MAX;

/// Static surface queries beyond the small set of shapes kept for contacts.
pub trait LandscapeRay: Send + Sync {
    fn cast(&self, from: Vec3, unit: Vec3, limit: f32) -> Option<(f32, Vec3)>;
}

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
    /// How far that is above the feet. It is below 0 for a moment after a step up.
    pub step_lag: f32,
}

/// How large a character is, upright.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Stature3D {
    pub radius: f32,
    pub height: f32,
    /// Its feet, as seen from the place of the entity.
    pub feet: Vec3,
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

/// Something came into the water during the last step, or it is out of it again. A thing that bobs in waves is out only once all
/// of it has been above the surface for 0.3 seconds, or is 15 cm above it.
#[derive(Clone, Copy, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct WaterTouch3D {
    pub entity: EntityId,
    /// Who has the `Water3D`. It may be gone already when this is the end.
    pub water: EntityId,
    pub began: bool,
    /// On the surface.
    pub point: Vec3,
    /// Metres a second up or down against the water, never below 0, from before the water slowed it down.
    pub speed: f32,
}

/// The physics of one world. It lives in the world's resources.
pub struct Physics3D {
    shapes: ShapeRegistry,
    /// Only away while a tick has it, see [`tick`](Self::tick).
    state: Option<Box<solver::State>>,
    gravity: Vec3,
    prepare: Option<fn(&mut World)>,
    kinds: Option<Kinds3D>,
}

impl Default for Physics3D {
    fn default() -> Self {
        Self {
            shapes: ShapeRegistry::default(),
            state: Some(Box::default()),
            gravity: Vec3::new(0.0, -9.81, 0.0),
            prepare: None,
            kinds: None,
        }
    }
}

const AWAY: &str = "physics can't be queried in the middle of a tick";

impl Physics3D {
    fn state(&self) -> &solver::State {
        self.state.as_deref().expect(AWAY)
    }
    fn state_mut(&mut self) -> &mut solver::State {
        self.state.as_deref_mut().expect(AWAY)
    }

    pub fn new() -> Self {
        Self::default()
    }

    /// Of the steps the world takes by itself. It is part of a snapshot.
    pub fn gravity(&self) -> Vec3 {
        self.gravity
    }
    pub fn set_gravity(&mut self, gravity: Vec3) {
        self.gravity = gravity;
    }

    /// Static shapes by their hash. Snapshots hold the hashes only.
    pub fn shapes(&self) -> &ShapeRegistry {
        &self.shapes
    }
    pub fn shapes_mut(&mut self) -> &mut ShapeRegistry {
        &mut self.shapes
    }

    /// Adds, removes and moves what changed in the world since the last call. A collider whose shape isn't
    /// in the registry yet joins at the first call after it is.
    pub fn sync(&mut self, world: &World) {
        let state = self.state.as_mut().expect(AWAY);
        state.sync(world, &self.shapes, self.kinds);
        state.settle();
    }

    pub fn landscape(&mut self, source: Option<(EntityId, std::sync::Arc<dyn LandscapeRay>)>) {
        self.state_mut().landscape = source;
    }

    /// Sleepers need no new contacts until they wake or their pose changes.
    pub fn awake(&self, id: EntityId, position: Vec3) -> bool {
        let state = self.state();
        state
            .records
            .get(&id)
            .is_none_or(|r| r.place.position != position || r.body.is_none_or(|h| !state.sim.bodies[h].is_sleeping()))
    }

    /// Kinematic platforms, then bodies, then characters, then spring arms.
    pub fn step(&mut self, dt: f32, gravity: Vec3) {
        if dt > 0.0 {
            self.state_mut().step(dt, gravity);
        }
    }

    /// Puts poses and velocities back into the world.
    pub fn write_back(&self, world: &mut World) {
        self.state().write_back(world);
    }

    pub fn raycast(&self, from: Vec3, direction: Vec3, distance: f32, filter: Filter) -> Option<Hit3D> {
        self.state().raycast(from, direction, distance, filter)
    }

    pub fn spherecast(
        &self,
        from: Vec3,
        direction: Vec3,
        distance: f32,
        radius: f32,
        filter: Filter,
    ) -> Option<Hit3D> {
        self.state().shapecast(from, direction, distance, &query::ball(radius), filter)
    }

    /// Sweeps an upright capsule. `from` is its middle and `height` its whole height.
    pub fn capsulecast(
        &self,
        from: Vec3,
        direction: Vec3,
        distance: f32,
        radius: f32,
        height: f32,
        filter: Filter,
    ) -> Option<Hit3D> {
        self.state().shapecast(from, direction, distance, &query::capsule(radius, height), filter)
    }

    /// Whether rain and the sun from straight above reach a place. What moves is no roof, and neither is what the place itself
    /// lies in. It doesn't depend on what is seen.
    pub fn reaches(&self, place: Vec3) -> bool {
        !self.state().is_below(place, weather::SKY)
    }

    /// Kilograms of a body that falls, by its own number or by its size and what it is made of.
    pub fn weight(&self, id: EntityId) -> Option<f32> {
        let state = self.state();
        let body = state.records.get(&id).and_then(|record| state.sim.bodies.get(record.body?))?;
        body.is_dynamic().then(|| body.mass())
    }

    /// Adds every entity within `radius` of `at` to `into`, in the order of their ids.
    pub fn overlap(&self, at: Vec3, radius: f32, filter: Filter, into: &mut Vec<EntityId>) {
        self.state().overlap(at, radius, filter, into);
    }

    /// `None` for an entity without a `CharacterBody3D`.
    pub fn character(&self, entity: EntityId) -> Option<CharacterState3D> {
        self.state().character(entity)
    }

    /// How large a character is and where its feet are. `None` for an entity without a `CharacterBody3D`, and for one that has
    /// nothing to run into things with.
    pub fn stature(&self, entity: EntityId) -> Option<Stature3D> {
        let record = self.state().records.get(&entity)?;
        let character = record.character.as_ref()?;
        let [radius, height, ..] = character.hull?;
        Some(Stature3D { radius, height, feet: character.feet_from(record.place.rotation) })
    }

    /// Everybody with a `CharacterBody3D` and something to run into things with, in the order of their ids: how large they are,
    /// where their entity was after the last step, and how fast they are.
    pub fn characters(&self) -> impl Iterator<Item = (EntityId, Stature3D, Vec3, Vec3)> + '_ {
        let state = self.state();
        state.guided.iter().filter_map(|id| {
            let record = state.records.get(id)?;
            Some((*id, self.stature(*id)?, record.place.position, record.character.as_ref()?.component.velocity))
        })
    }

    /// The character jumps: the next step doesn't hold it to the floor.
    pub fn leave_floor(&mut self, entity: EntityId) {
        self.state_mut().leave_floor(entity);
    }

    /// An impulse in newton seconds on a dynamic body, at its centre of mass unless a point is given. It
    /// acts at the start of the next step, after a velocity that a script has set.
    pub fn push(&mut self, entity: EntityId, impulse: Vec3, at: Option<Vec3>) {
        self.state_mut().push(entity, impulse, at);
    }

    /// How long a spring arm is right now, or `None` for an entity without one.
    pub fn arm_length(&self, entity: EntityId) -> Option<f32> {
        self.state().arm_length(entity)
    }

    /// What began and ended during the last step, in the order of the ids. Where something ended there is
    /// no contact any more, and its normal is zero.
    pub fn contacts(&self) -> &[Contact3D] {
        self.state().contacts()
    }

    /// What came into the water and what left it during the last step, in the order of the ids.
    pub fn water_touches(&self) -> &[WaterTouch3D] {
        &self.state().touches
    }

    /// Everything the next step depends on, but not the static shapes. Two worlds that went the same way
    /// give the same bytes after the first 24, which name the world.
    pub fn encode(&self, out: &mut Vec<u8>) {
        snapshot::encode(self.state(), self.gravity, out);
    }

    /// Replaces the whole state. It fails when `shapes` lacks one the state names, and then nothing changes.
    pub fn decode(&mut self, bytes: &[u8], shapes: &ShapeRegistry) -> Result<(), SnapshotError> {
        let (state, gravity) = snapshot::decode(bytes, shapes)?;
        self.state = Some(Box::new(state));
        self.gravity = gravity;
        self.shapes = shapes.clone();
        Ok(())
    }
}
