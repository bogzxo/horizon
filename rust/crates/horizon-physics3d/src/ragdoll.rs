//! Limp figures: a body for each larger part of somebody, held together by joints that bend as far as limbs do. Who has
//! bones works out the parts, and reads after each step where they are.

use glam::{Quat, Vec3};
use horizon_scene::EntityId;
use rapier3d::dynamics::{
    CoefficientCombineRule, GenericJoint, GenericJointBuilder, JointAxesMask, JointAxis, RigidBodyBuilder, RigidBodyHandle,
};
use rapier3d::geometry::{
    ActiveCollisionTypes, ColliderBuilder, ColliderHandle, Group, InteractionGroups, SolverFlags,
};
use rapier3d::math::Pose;
use rapier3d::parry::query::intersection_test;
use rapier3d::pipeline::{ActiveEvents, ActiveHooks, PairFilterContext, PhysicsHooks};

use crate::convert::{pose, quat, vec3, vector};
use crate::solver::{Kind, Source, State};
use crate::{Filter, Physics3D};

/// Where [`Limp`] has the bits of the parts that one never touches.
const APART: u32 = 72;
/// No figure has more parts.
pub const MOST_PARTS: usize = 32;
/// A figure lies still when for so many seconds no part has gone further than so many metres or turned by more than so many
/// radians. How fast one is doesn't count: where a limb is wedged in, its joint and what it lies on push it to and fro
/// without end, too little to be seen.
const REST: f32 = 0.5;
const NEAR: f32 = 0.03;
const TURN: f32 = 0.2;
/// A figure that touches something and whose parts are all slower than this, in metres and radians a second, for longer than
/// `CREEPS` seconds only rocks where it lies. Joints that are bent as far as they go push against what the figure lies on and give it back as much speed as it
/// loses, so within `BRAKES` seconds it gets this much damping on top of its own.
const SLOW: f32 = 0.5;
const SLOW_TURN: f32 = 2.5;
const CREEPS: f32 = 1.0;
const BRAKES: f32 = 1.0;
const DRAG: f32 = 30.0;
/// What is slower than this stands still for whoever lies on it. Friction holds a braked figure on it easily.
const STANDS: f32 = 0.05;
/// The damping of a part that falls, of its way and of its turning.
const DAMPING: [f32; 2] = [0.05, 0.8];
/// How fast a part turns to where its muscles want it, in radians a second for each radian, and at most.
const PULL: f32 = 14.0;
const PULL_MOST: f32 = 12.0;
/// How far below the hips the ground is looked for, in metres.
const DEEP: f32 = 3.0;

/// How a part moves on the one it hangs on.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Bend3D {
    /// About one axis of its own, from an angle to another. 0 is how it is at rest.
    Hinge { axis: Vec3, from: f32, to: f32 },
    /// To all sides from the way it has at rest, and about itself.
    Ball { along: Vec3, swing: f32, twist: f32 },
}

/// A part of a figure. Angles are in radians, everything else in metres, seconds and the world.
#[derive(Clone, Debug, PartialEq)]
pub struct RagdollPart3D {
    /// What it hangs on, one before it in the list. The first part hangs on nothing.
    pub parent: Option<u8>,
    /// Its joint, about which it bends.
    pub position: Vec3,
    pub rotation: Quat,
    pub velocity: Vec3,
    pub spin: Vec3,
    /// The two ends of a capsule, as seen from the joint, and how thick it is.
    pub ends: [Vec3; 2],
    pub radius: f32,
    /// How it is turned at rest, as seen from its parent.
    pub rest: Quat,
    pub bend: Bend3D,
}

/// A whole figure that is about to fall.
#[derive(Clone, Debug, PartialEq)]
pub struct Ragdoll3DSetup {
    pub parts: Vec<RagdollPart3D>,
    /// Kilograms of all of it.
    pub mass: f32,
    pub friction: f32,
    pub layer: u32,
    pub mask: u32,
    /// Somebody with a `CharacterBody3D` who is this figure. As long as it is limp, they neither walk nor stand in the way,
    /// and go along on the ground below it.
    pub carrier: Option<EntityId>,
}

/// Where a part is now.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PartPlace3D {
    pub position: Vec3,
    pub rotation: Quat,
}

#[derive(Clone, Copy, Debug, serde::Serialize, serde::Deserialize)]
struct Part {
    body: RigidBodyHandle,
    collider: ColliderHandle,
    parent: Option<u8>,
}

/// One that is limp right now.
#[derive(Clone, Debug, Default, serde::Serialize, serde::Deserialize)]
pub struct Ragdoll {
    parts: Vec<Part>,
    pub carrier: Option<EntityId>,
    /// How high the first part was above the feet of the carrier.
    height: f32,
    /// From 0 for limp to 1, and how each part shall be turned, as seen from its parent.
    strength: f32,
    wanted: Vec<Quat>,
    /// Seconds for which it has been lying still, and where the parts were at the beginning of it.
    calm: f32,
    lay: Vec<(Vec3, Quat)>,
    /// Seconds for which it has been lying somewhere with every part slow.
    slow: f32,
}

impl Ragdoll {
    pub fn colliders(&self) -> impl Iterator<Item = ColliderHandle> + '_ {
        self.parts.iter().map(|part| part.collider)
    }
}

/// Keeps the parts of one figure from touching where they always do, at their joints.
pub struct Limp;

impl PhysicsHooks for Limp {
    fn filter_contact_pair(&self, context: &PairFilterContext) -> Option<SolverFlags> {
        let data = |handle| context.colliders.get(handle).map_or(0, |collider| collider.user_data);
        let (one, other) = (data(context.collider1), data(context.collider2));
        // Whose they are, and one more, so that 0 is nobody's.
        let same = one as u64 != 0 && one as u64 == other as u64;
        let number = (other >> 64) as u8;
        let apart = same && one >> (APART + u32::from(number)) & 1 == 1;
        (!apart).then_some(SolverFlags::COMPUTE_RIGID_IMPULSES)
    }
}

impl RagdollPart3D {
    fn pose(&self) -> Pose {
        pose(self.position, self.rotation)
    }

    fn joint(&self, parent: &Self) -> GenericJoint {
        let (axis, locked) = match self.bend {
            Bend3D::Hinge { axis, .. } => (axis, JointAxesMask::LOCKED_REVOLUTE_AXES),
            Bend3D::Ball { along, .. } => (along, JointAxesMask::LOCKED_SPHERICAL_AXES),
        };
        let frame = Quat::from_rotation_arc(Vec3::X, axis.try_normalize().unwrap_or(Vec3::Y));
        let anchor = parent.rotation.inverse() * (self.position - parent.position);
        let builder = GenericJointBuilder::new(locked)
            .local_frame1(pose(anchor, (self.rest * frame).normalize()))
            .local_frame2(pose(Vec3::ZERO, frame))
            .contacts_enabled(false);
        match self.bend {
            Bend3D::Hinge { from, to, .. } => builder.limits(JointAxis::AngX, [from.min(to), to.max(from)]),
            Bend3D::Ball { swing, twist, .. } => builder
                .limits(JointAxis::AngX, [-twist, twist])
                .limits(JointAxis::AngY, [-swing, swing])
                .limits(JointAxis::AngZ, [-swing, swing]),
        }
        .build()
    }
}

impl State {
    /// Whether the entity is limp, or somebody whose figure is.
    fn is_limp(&self, id: EntityId) -> bool {
        self.ragdolls.values().any(|ragdoll| ragdoll.carrier == Some(id))
    }

    pub fn set_ragdoll(&mut self, id: EntityId, setup: &Ragdoll3DSetup) {
        self.remove_ragdoll(id);
        let sound = |part: &RagdollPart3D| {
            let numbers = [part.position, part.velocity, part.spin, part.ends[0], part.ends[1]];
            numbers.iter().all(|v| v.is_finite()) && part.rotation.is_finite() && part.rest.is_finite() && part.radius > 0.0
        };
        let setup_parts = &setup.parts[..setup.parts.len().min(MOST_PARTS)];
        if setup_parts.is_empty() || !setup_parts.iter().all(sound) {
            return;
        }
        let shapes: Vec<_> = setup_parts
            .iter()
            .map(|part| ColliderBuilder::capsule_from_endpoints(vector(part.ends[0]), vector(part.ends[1]), part.radius))
            .collect();
        let room = |part: &RagdollPart3D| {
            let round = part.radius * part.radius * std::f32::consts::PI;
            round * (part.ends[0].distance(part.ends[1]) + part.radius * 4.0 / 3.0)
        };
        let whole: f32 = setup_parts.iter().map(room).sum();
        let groups = InteractionGroups::new(
            Group::from_bits_retain(setup.layer),
            Group::from_bits_retain(setup.mask),
            Default::default(),
        );
        let mut parts: Vec<Part> = Vec::with_capacity(setup_parts.len());
        for (at, (part, shape)) in setup_parts.iter().zip(&shapes).enumerate() {
            // Whatever is in one another now would be thrown apart, such as an arm that lies on the chest.
            let apart = (0..setup_parts.len()).filter(|other| *other != at).fold(0u128, |all, other| {
                let beside = &setup_parts[other];
                let near = part.parent == Some(other as u8) || beside.parent == Some(at as u8) || {
                    let (one, two) = (&*shape.shape.0, &*shapes[other].shape.0);
                    intersection_test(&part.pose(), one, &beside.pose(), two).map_or(true, |touch| touch.intersecting)
                };
                all | u128::from(near) << other
            });
            let builder = RigidBodyBuilder::dynamic()
                .pose(part.pose())
                .linvel(vector(part.velocity))
                .angvel(vector(part.spin))
                .linear_damping(DAMPING[0])
                .angular_damping(DAMPING[1])
                .additional_solver_iterations(4)
                .ccd_enabled(true);
            let body = self.sim.bodies.insert(builder);
            let (slot, version) = parts.first().map_or(body, |first| first.body).into_raw_parts();
            let whose = (u128::from(version) << 32 | u128::from(slot)) + 1;
            let builder = shape
                .clone()
                .mass((setup.whole_mass() * room(part) / whole.max(1.0e-9)).max(0.05))
                .friction(setup.friction.max(0.0))
                .friction_combine_rule(CoefficientCombineRule::GeometricMean)
                .collision_groups(groups)
                .active_collision_types(ActiveCollisionTypes::default())
                .active_events(ActiveEvents::COLLISION_EVENTS)
                .active_hooks(ActiveHooks::FILTER_CONTACT_PAIRS)
                .user_data(whose | (at as u128) << 64 | apart << APART);
            let collider = self.sim.colliders.insert_with_parent(builder, body, &mut self.sim.bodies);
            self.owners.insert(collider.into_raw_parts(), id);
            let parent = part.parent.filter(|parent| usize::from(*parent) < at);
            if let Some(parent) = parent {
                let above = usize::from(parent);
                self.sim.joints.insert(parts[above].body, body, part.joint(&setup_parts[above]), true);
            }
            parts.push(Part { body, collider, parent });
        }
        let feet = setup.carrier.and_then(|carrier| self.records.get(&carrier)).map(|record| {
            let from = record.character.as_ref().map_or(Vec3::ZERO, |walk| walk.feet_from(record.place.rotation));
            record.place.position.y + from.y
        });
        let height = feet.map_or(0.0, |feet| (setup_parts[0].position.y - feet).max(0.0));
        let ragdoll = Ragdoll { parts, carrier: setup.carrier, height, ..Default::default() };
        self.ragdolls.insert(id, ragdoll);
        self.follow_ragdolls();
    }

    pub fn remove_ragdoll(&mut self, id: EntityId) {
        let Some(ragdoll) = self.ragdolls.remove(&id) else { return };
        for part in &ragdoll.parts {
            self.owners.remove(&part.collider.into_raw_parts());
            self.retired.push((part.collider, id, false));
            let sim = &mut self.sim;
            let (joints, multibodies) = (&mut sim.joints, &mut sim.multibodies);
            sim.bodies.remove(part.body, &mut sim.islands, &mut sim.colliders, joints, multibodies, &mut sim.soft, true);
        }
        if let Some(carrier) = ragdoll.carrier.filter(|carrier| !self.is_limp(*carrier)) {
            self.haunt(carrier, false);
        }
    }

    /// Makes the colliders of a character touch nothing, or solid again.
    fn haunt(&mut self, id: EntityId, ghost: bool) {
        let Some(record) = self.records.get(&id) else { return };
        for collider in &record.colliders {
            let Some(handle) = collider.handle else { continue };
            let (layer, mask) = match (&collider.source, ghost) {
                (_, true) => (0, 0),
                (Source::Collider(c), _) => (c.layer, c.mask),
                (Source::Block(b), _) => (b.layer, crate::ALL_LAYERS),
            };
            let groups =
                InteractionGroups::new(Group::from_bits_retain(layer), Group::from_bits_retain(mask), Default::default());
            // Asking for one to change it wakes what lies on it.
            if self.sim.colliders.get(handle).is_some_and(|c| c.collision_groups() != groups)
                && let Some(collider) = self.sim.colliders.get_mut(handle)
            {
                collider.set_collision_groups(groups);
            }
        }
    }

    /// Before a step: turns the parts towards what their muscles want.
    pub fn tense_ragdolls(&mut self, dt: f32) {
        for ragdoll in self.ragdolls.values().filter(|ragdoll| ragdoll.strength > 0.0) {
            let share = 1.0 - (1.0 - ragdoll.strength.min(1.0)).powf(dt * 60.0);
            for (part, wanted) in ragdoll.parts.iter().zip(&ragdoll.wanted) {
                let above = part.parent.and_then(|parent| ragdoll.parts.get(usize::from(parent)));
                let above = above.and_then(|above| self.sim.bodies.get(above.body));
                let (Some(above), Some(body)) = (above, self.sim.bodies.get(part.body)) else { continue };
                let left = quat(*above.rotation()) * *wanted * quat(*body.rotation()).inverse();
                let left = if left.w < 0.0 { -left } else { left };
                let spin = vec3(above.angvel()) + (left.to_scaled_axis() * PULL).clamp_length_max(PULL_MOST);
                let now = vec3(body.angvel());
                let next = now.lerp(spin, share);
                if next.distance_squared(now) > 1.0e-6
                    && let Some(body) = self.sim.bodies.get_mut(part.body)
                {
                    body.set_angvel(vector(next), true);
                }
            }
        }
    }

    /// After a step: sees who lies still, brakes who only rocks, and takes the characters along.
    pub fn watch_ragdolls(&mut self, dt: f32) {
        for ragdoll in self.ragdolls.values_mut() {
            let bodies = ragdoll.parts.iter().filter_map(|part| self.sim.bodies.get(part.body));
            let places = bodies.map(|body| (vec3(body.center_of_mass()), quat(*body.rotation())));
            let is_there = |(now, lay): ((Vec3, Quat), &(Vec3, Quat))| {
                now.0.distance_squared(lay.0) < NEAR * NEAR && now.1.angle_between(lay.1) < TURN
            };
            if ragdoll.lay.len() == ragdoll.parts.len() && places.clone().zip(&ragdoll.lay).all(is_there) {
                ragdoll.calm += dt;
            } else {
                ragdoll.lay.clear();
                ragdoll.lay.extend(places);
                ragdoll.calm = 0.0;
            }
            let mut bodies = ragdoll.parts.iter().filter_map(|part| self.sim.bodies.get(part.body));
            let slow = bodies.all(|body| {
                vec3(body.linvel()).length_squared() < SLOW * SLOW && vec3(body.angvel()).length_squared() < SLOW_TURN * SLOW_TURN
            });
            // One that floats goes on as slowly as it likes. The brake holds it to where it is in the world, so one that is
            // carried away by a platform isn't braked either, or it would be left behind.
            let whose = |collider| self.sim.colliders.get(collider).map_or(0, |collider| collider.user_data as u64);
            let (mut lies, mut rides) = (false, false);
            for part in ragdoll.parts.iter().filter(|_| slow) {
                let at = self.sim.bodies.get(part.body).map(|body| body.center_of_mass());
                for pair in self.sim.narrow.contact_pairs_with(part.collider) {
                    if !pair.has_any_active_contact() || whose(pair.collider1) == whose(pair.collider2) {
                        continue;
                    }
                    let other = if pair.collider1 == part.collider { pair.collider2 } else { pair.collider1 };
                    let other = self.sim.colliders.get(other).and_then(|other| self.sim.bodies.get(other.parent()?));
                    let speed = other.zip(at).map_or(Vec3::ZERO, |(other, at)| vec3(other.velocity_at_point(at)));
                    let stands = speed.length_squared() < STANDS * STANDS;
                    lies |= stands;
                    rides |= !stands && other.is_some_and(|other| other.is_kinematic());
                }
            }
            let slow = slow && lies && !rides;
            let before = ragdoll.slow;
            ragdoll.slow = if slow { (before + dt).min(CREEPS + BRAKES) } else { 0.0 };
            let drag = |slow: f32| (slow - CREEPS).max(0.0) / BRAKES * DRAG;
            if drag(before) != drag(ragdoll.slow) {
                for part in &ragdoll.parts {
                    let Some(body) = self.sim.bodies.get_mut(part.body) else { continue };
                    body.set_linear_damping(DAMPING[0] + drag(ragdoll.slow));
                    body.set_angular_damping(DAMPING[1] + drag(ragdoll.slow));
                }
            }
        }
        self.follow_ragdolls();
    }

    /// Puts those whose figure is limp on the ground below it.
    fn follow_ragdolls(&mut self) {
        let carried: Vec<_> = self
            .ragdolls
            .values()
            .filter_map(|ragdoll| Some((ragdoll.carrier?, ragdoll.parts.first()?.body, ragdoll.height)))
            .collect();
        for (id, hips, height) in carried {
            self.haunt(id, true);
            let Some(hips) = self.sim.bodies.get(hips).map(|body| vec3(body.translation())) else { continue };
            let Some(record) = self.records.get(&id).filter(|record| record.kind == Kind::Character) else { continue };
            let mask = record.colliders.iter().find_map(|collider| match &collider.source {
                Source::Collider(collider) => Some(collider.mask),
                Source::Block(_) => None,
            });
            let filter = Filter { mask: mask.unwrap_or(crate::ALL_LAYERS), exclude: Some(id), sensors: false };
            let hit = self.raycast(hips, Vec3::NEG_Y, DEEP.max(height), filter);
            // In the air it hangs as far below as it stood.
            let feet = hit.map_or(hips.y - height, |hit| hit.point.y.max(hips.y - height));
            if let Some(record) = self.records.get_mut(&id) {
                let mut from = Vec3::ZERO;
                if let Some(walk) = &mut record.character {
                    walk.lie_down(feet);
                    from = walk.feet_from(record.place.rotation);
                    // It touches nothing any more. Its parts do.
                    for other in walk.touching.drain(..) {
                        self.contacts.end(id, other, false, record.place.position);
                    }
                }
                record.place.position = Vec3::new(hips.x, feet, hips.z) - from;
                let (place, body) = (record.place.pose(), record.body);
                if let Some(body) = body.and_then(|body| self.sim.bodies.get_mut(body)) {
                    body.set_position(place, false);
                }
            }
        }
    }

    /// Whether somebody takes no steps of their own because their figure is limp.
    pub fn lies(&self, id: EntityId) -> bool {
        !self.ragdolls.is_empty() && self.is_limp(id)
    }
}

impl Ragdoll3DSetup {
    fn whole_mass(&self) -> f32 {
        if self.mass.is_finite() { self.mass.max(0.1) } else { 70.0 }
    }
}

impl Physics3D {
    /// Lets a figure fall. Its parts belong to `entity`, so whatever hits one of them has hit that.
    pub fn set_ragdoll(&mut self, entity: EntityId, setup: &Ragdoll3DSetup) {
        self.state_mut().set_ragdoll(entity, setup);
    }

    /// Takes the parts away again. A character stands where it lay.
    pub fn remove_ragdoll(&mut self, entity: EntityId) {
        self.state_mut().remove_ragdoll(entity);
    }

    /// Where the parts are after the last step, in the order they were given. `false` for one that isn't limp.
    pub fn ragdoll(&self, entity: EntityId, into: &mut Vec<PartPlace3D>) -> bool {
        into.clear();
        let state = self.state();
        let Some(ragdoll) = state.ragdolls.get(&entity) else { return false };
        into.extend(ragdoll.parts.iter().filter_map(|part| {
            let body = state.sim.bodies.get(part.body)?;
            Some(PartPlace3D { position: vec3(body.translation()), rotation: quat(*body.rotation()) })
        }));
        into.len() == ragdoll.parts.len()
    }

    /// Whether every part of it has been lying still for a moment.
    pub fn ragdoll_rests(&self, entity: EntityId) -> bool {
        self.state().ragdolls.get(&entity).is_some_and(|ragdoll| ragdoll.calm >= REST)
    }

    /// Gives the parts muscles: how each shall be turned as seen from its parent, and how hard they try, from 0 for limp
    /// to 1.
    pub fn tense_ragdoll(&mut self, entity: EntityId, strength: f32, wanted: impl Iterator<Item = Quat>) {
        if let Some(ragdoll) = self.state_mut().ragdolls.get_mut(&entity) {
            ragdoll.strength = if strength.is_finite() { strength.clamp(0.0, 1.0) } else { 0.0 };
            ragdoll.wanted.clear();
            ragdoll.wanted.extend(wanted);
        }
    }

    /// An impulse in newton seconds on the part that is nearest to a place, such as where a shot hit.
    pub fn push_ragdoll(&mut self, entity: EntityId, impulse: Vec3, at: Option<Vec3>) {
        let state = self.state_mut();
        let Some(ragdoll) = state.ragdolls.get(&entity).filter(|_| impulse.is_finite()) else { return };
        let away = |part: &&Part| match (at, state.sim.bodies.get(part.body)) {
            (Some(at), Some(body)) => vec3(body.center_of_mass()).distance_squared(at),
            _ => 0.0,
        };
        let Some(part) = ragdoll.parts.iter().min_by(|a, b| away(a).total_cmp(&away(b))) else { return };
        if let Some(body) = state.sim.bodies.get_mut(part.body) {
            match at.filter(|at| at.is_finite()) {
                Some(at) => body.apply_impulse_at_point(vector(impulse), vector(at), true),
                None => body.apply_impulse(vector(impulse), true),
            }
        }
    }
}
