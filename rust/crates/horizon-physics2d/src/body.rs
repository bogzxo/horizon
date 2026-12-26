use glam::Vec2;

use crate::shape::ColliderHandle;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[derive(serde::Serialize, serde::Deserialize)]
pub struct BodyHandle {
    pub(crate) index: u32,
    pub(crate) generation: u32,
}

impl BodyHandle {
    pub fn index(self) -> u32 {
        self.index
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[derive(serde::Serialize, serde::Deserialize)]
pub enum BodyKind {
    Static,
    Dynamic,
    Kinematic,
}

#[derive(Debug, Clone, Copy)]
#[derive(serde::Serialize, serde::Deserialize)]
pub struct CollisionFilter {
    /// 32-bit collision category bit.
    pub layer: u32,
    /// 32-bit mask of layers this body interacts with.
    pub mask: u32,
    /// Bodies sharing the same non-zero group do not collide.
    pub group: i32,
}

impl Default for CollisionFilter {
    fn default() -> Self {
        Self {
            layer: 1,
            mask: u32::MAX,
            group: 0,
        }
    }
}

impl CollisionFilter {
    pub fn can_collide(self, other: Self) -> bool {
        !(self.group != 0 && self.group == other.group)
            && (self.layer & other.mask) != 0
            && (other.layer & self.mask) != 0
    }
}

#[derive(Debug, Clone, Copy)]
#[derive(serde::Serialize, serde::Deserialize)]
pub struct BodyMaterial {
    pub restitution: f32,
    pub friction: f32,
    pub linear_drag: f32,
}

impl Default for BodyMaterial {
    fn default() -> Self {
        Self {
            restitution: 0.3,
            friction: 0.0,
            linear_drag: 0.0,
        }
    }
}

#[derive(Debug, Clone)]
#[derive(serde::Serialize, serde::Deserialize)]
pub struct PhysicsBody {
    pub(crate) handle: BodyHandle,
    pub(crate) kind: BodyKind,
    pub(crate) position: Vec2,
    pub(crate) velocity: Vec2,
    pub(crate) force: Vec2,
    pub(crate) mass: f32,
    pub(crate) gravity_scale: f32,
    pub(crate) max_fall_speed: f32,
    pub(crate) character_contacts: bool,
    pub(crate) continuous_collision: bool,
    pub(crate) ignore_one_way: bool,
    pub(crate) material: BodyMaterial,
    pub(crate) filter: CollisionFilter,
    pub(crate) colliders: Vec<ColliderHandle>,
    // internal
    pub(crate) sleeping: bool,
    /// A disabled body is out of the simulation, its colliders, queries and contacts included. It
    /// keeps its place, speed and colliders, switching it on again carries on from there.
    pub(crate) enabled: bool,
    /// Counts up with every body and collider a world makes, so that what lies in any order can be sorted.
    pub(crate) serial: u64,
    pub(crate) rapier: Option<rapier2d::dynamics::RigidBodyHandle>,
    /// Changed since rapier last heard of it, and listed in the world as such.
    pub(crate) touched: bool,
    /// Other bodies that stop flush are walls and floors to it, like everything else.
    pub(crate) blocked: bool,
    /// Whether it ran into something below it, and beside it, in the last step.
    pub(crate) on_floor: bool,
    pub(crate) on_wall: bool,
}

impl PhysicsBody {
    pub fn handle(&self) -> BodyHandle {
        self.handle
    }
    pub fn kind(&self) -> BodyKind {
        self.kind
    }
    pub fn position(&self) -> Vec2 {
        self.position
    }
    pub fn velocity(&self) -> Vec2 {
        self.velocity
    }
    pub fn mass(&self) -> f32 {
        self.mass
    }
    pub fn inverse_mass(&self) -> f32 {
        if self.kind != BodyKind::Dynamic || self.mass <= 0.0 {
            0.0
        } else {
            1.0 / self.mass
        }
    }
    pub fn material(&self) -> BodyMaterial {
        self.material
    }
    pub fn filter(&self) -> CollisionFilter {
        self.filter
    }
    pub fn colliders(&self) -> &[ColliderHandle] {
        &self.colliders
    }
    /// A dynamic body that the world moves itself and rapier doesn't: one that stops flush, as characters do, and
    /// one without a mass, which nothing can push.
    pub(crate) fn walks(&self) -> bool {
        self.kind == BodyKind::Dynamic && (self.character_contacts || self.mass <= 0.0)
    }
    /// Whether the body rests and is left out of the step until something wakes it.
    pub fn is_sleeping(&self) -> bool {
        self.sleeping
    }
    /// Whether the body takes part in the simulation, see `PhysicsWorld::set_body_enabled`.
    pub fn is_enabled(&self) -> bool {
        self.enabled
    }
    pub fn gravity_scale(&self) -> f32 {
        self.gravity_scale
    }
    pub fn max_fall_speed(&self) -> f32 {
        self.max_fall_speed
    }
    pub fn character_contacts(&self) -> bool {
        self.character_contacts
    }
    pub fn continuous_collision(&self) -> bool {
        self.continuous_collision
    }
    pub fn ignore_one_way(&self) -> bool {
        self.ignore_one_way
    }

    pub fn set_position(&mut self, position: Vec2) {
        self.position = position;
    }
    pub fn set_velocity(&mut self, velocity: Vec2) {
        self.velocity = velocity;
    }
    pub fn set_mass(&mut self, mass: f32) {
        self.mass = mass.max(0.0);
    }
    pub fn set_material(&mut self, material: BodyMaterial) {
        self.material = material;
    }
    pub fn set_filter(&mut self, filter: CollisionFilter) {
        self.filter = filter;
    }
    pub fn set_gravity_scale(&mut self, scale: f32) {
        self.gravity_scale = scale;
    }
    pub fn set_max_fall_speed(&mut self, speed: f32) {
        self.max_fall_speed = speed.max(0.0);
    }
    pub fn set_character_contacts(&mut self, value: bool) {
        self.character_contacts = value;
    }
    /// Has other bodies that stop flush stop this one as a wall does. Without it, two that meet keep the distance
    /// they had before the step.
    pub fn set_blocked_by_all(&mut self, value: bool) {
        self.blocked = value;
    }
    pub fn set_continuous_collision(&mut self, value: bool) {
        self.continuous_collision = value;
    }
    pub fn set_ignore_one_way(&mut self, value: bool) {
        self.ignore_one_way = value;
    }

    pub fn apply_force(&mut self, force: Vec2) {
        if self.kind == BodyKind::Dynamic {
            self.force += force;
        }
    }

    pub fn apply_impulse(&mut self, impulse: Vec2) {
        let inv = self.inverse_mass();
        if inv > 0.0 {
            self.velocity += impulse * inv;
        }
    }

    pub fn reset_forces(&mut self) {
        self.force = Vec2::ZERO;
    }
}
