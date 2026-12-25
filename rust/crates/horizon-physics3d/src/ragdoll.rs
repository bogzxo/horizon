//! Limp figures: a body for each larger part of somebody, held together by joints that bend as far as limbs do. Who has
//! bones works out the parts, and reads after each step where they are.

use glam::{Mat3, Quat, Vec3};
use horizon_scene::EntityId;
use rapier3d::dynamics::{
    CoefficientCombineRule, GenericJoint, GenericJointBuilder, ImpulseJointHandle, IntegrationParameters, JointAxesMask,
    JointAxis, MassProperties, RigidBody, RigidBodyBuilder, RigidBodyHandle, SpringCoefficients,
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
/// `CREEPS` seconds only rocks where it lies. Joints that are bent as far as they go push against what the figure lies on
/// and give it back as much speed as it loses, so within `BRAKES` seconds it gets this much damping on top of its own. With
/// 30 instead of 200 a foot below the hips went on creeping by 5 cm a second.
const SLOW: f32 = 0.5;
const SLOW_TURN: f32 = 2.5;
const CREEPS: f32 = 1.0;
const BRAKES: f32 = 1.0;
const DRAG: f32 = 200.0;
/// What a figure touches carries it if it pushes up by at least this much of a push. Less is a wall.
const CARRIES: f32 = 0.5;
/// Metres a second from which on something loose that carries a figure is on its way.
const DRIFTS: f32 = 0.05;
/// The damping of a part that falls, of its way and of its turning.
const DAMPING: [f32; 2] = [0.05, 0.8];
/// How often a second, in radians, a part swings about where muscles of full strength hold it. Weaker ones hold it with
/// less.
const PULL: f32 = 60.0;
/// How the joints pull together what has come apart, in swings a second, and how much that is damped.
///
/// By itself a joint of rapier makes good all of what is wrong in every small step, however hard it has to pull. In somebody
/// who lands that puts in more than the fall did, and a doll that fell from half a metre flew up again by more than that.
/// Softer ones let limbs come apart, harder ones throw them again.
const HOLDS: [f32; 2] = [60.0, 2.0];
/// How fast at most, in metres or radians a second, something is put right that is wrong. The usual 3 are too few for a leg
/// that somebody falls on. It stayed bent the wrong way for good, although its joint did push.
const RIGHTS: f32 = 25.0;
/// How often in each small step the joints and contacts are gone through, and how often once more to take away the speed that
/// putting things right has left. A limp figure is a long chain, and once is not enough for all of it.
const PASSES: [usize; 2] = [2, 4];
/// In how many steps rapier takes one of the engine's as long as somebody falls. It looks for what touches only once in each. In
/// a whole one a foot under the rest of somebody sank in so far that it shot out again at 27 m/s and took the legs along.
const SHARES: usize = 2;
/// No part weighs less than so much of all of them. The tip of a tail between the floor and a heavy hip shot off at 40 m/s
/// and took the figure along.
const LIGHTEST: f32 = 0.01;
/// A clip bends limbs further than a joint does. The joint lets them be as they are at first, and closes in on them within
/// so many seconds. If it did so at once, it would throw the limbs about.
const CLOSES: f32 = 0.8;
/// Radians by which the axis of a knee may lean out of its place for good. Clips are never exact.
const PLAY: f32 = 0.15;
/// The inertia of a part about its own length is at least as much of that across it. A thin one would spin like a needle.
const ROUND: f32 = 0.3;
const TURNS: [JointAxis; 3] = [JointAxis::AngX, JointAxis::AngY, JointAxis::AngZ];
const LEANS: JointAxesMask = JointAxesMask::ANG_Y.union(JointAxesMask::ANG_Z);
/// A part right where a push hits gets faster by so many times more than one that is far away, and a part so many metres
/// from there by about a third of that.
const HIT: f32 = 2.0;
const REACH: f32 = 0.35;
/// How far below the hips the ground is looked for, in metres.
const DEEP: f32 = 3.0;

/// How a part moves on the one it hangs on.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Bend3D {
    /// About one axis of its own, from an angle to another. 0 is how it is at rest.
    Hinge { axis: Vec3, from: f32, to: f32 },
    /// From the way it has at rest to `front` and to the back by one angle, to the sides by another, and about itself.
    Ball { along: Vec3, front: Vec3, swing: f32, side: f32, twist: f32 },
}

/// A part of a figure. Angles are in radians, everything else in metres, seconds and the world.
#[derive(Clone, Debug, PartialEq)]
pub struct RagdollPart3D {
    /// What it hangs on, one before it in the list. The first part hangs on nothing.
    pub parent: Option<u8>,
    /// Its joint, about which it bends.
    pub position: Vec3,
    pub rotation: Quat,
    /// Of its joint.
    pub velocity: Vec3,
    pub spin: Vec3,
    /// How heavy it is, beside the others.
    pub weight: f32,
    /// The two ends of a capsule, as seen from the joint, and how thick it is.
    pub ends: [Vec3; 2],
    pub radius: f32,
    /// How it is turned at rest, as seen from its parent.
    pub rest: Quat,
    pub bend: Bend3D,
    /// The parts that it goes through, by a bit for the number of each. Those it hangs on and those that hang on it are
    /// always among them, and so are the ones that it is in when it begins to fall.
    pub apart: u32,
}

/// A whole figure that is about to fall.
#[derive(Clone, Debug, PartialEq)]
pub struct Ragdoll3DSetup {
    pub parts: Vec<RagdollPart3D>,
    /// Two parts that never lean further from each other than so many radians, such as thighs. What each of them can do at
    /// the hips is right for one, but both together would do the splits.
    pub pair: Option<([u8; 2], f32)>,
    /// Kilograms of all of it.
    pub mass: f32,
    pub friction: f32,
    /// How hard its muscles hold the pose it has now, from 0 to 1, and the seconds in which they give way.
    pub tone: f32,
    pub tone_fade: f32,
    /// How quickly the joints stop turning, by the second.
    pub damping: f32,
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
    link: Option<Link>,
}

/// What holds a part to the one it hangs on.
#[derive(Clone, Copy, Debug, serde::Serialize, serde::Deserialize)]
struct Link {
    /// Holds it there, and limits how far it turns about its axis.
    joint: ImpulseJointHandle,
    /// How far it leans. What is in both cones goes further one way than the other. A hinge has none.
    cones: [Option<ImpulseJointHandle>; 2],
    /// Turns it to `held`, as seen from the parent.
    muscle: ImpulseJointHandle,
    held: Quat,
    limits: Limits,
    /// The middle of all that it can do as seen from the parent, and the same as seen from itself, with its axis along X.
    frames: [Quat; 2],
}

/// What keeps two parts together that don't hang on one another.
#[derive(Clone, Copy, Debug, serde::Serialize, serde::Deserialize)]
struct Pair {
    joint: ImpulseJointHandle,
    /// How far they lean from each other, and by how much more they did when they fell.
    lean: f32,
    over: f32,
}

/// How far a part turns about its axis and how far it leans, and by how much more it did when it fell.
#[derive(Clone, Copy, Debug, serde::Serialize, serde::Deserialize)]
struct Limits {
    turn: [f32; 2],
    past: [f32; 2],
    lean: f32,
    over: [f32; 2],
    /// How the axis of a hinge leaned out of its place when it fell.
    askew: Quat,
}

impl Limits {
    fn are_kept(&self) -> bool {
        self.past == [0.0; 2] && self.over == [0.0; 2] && self.askew == self.askew(0.0)
    }

    /// `share` is how much of what it was bent too far it may still be.
    fn turn(&self, share: f32) -> [f32; 2] {
        [self.turn[0] + self.past[0] * share, self.turn[1] + self.past[1] * share]
    }

    fn askew(&self, share: f32) -> Quat {
        let angle = self.askew.angle_between(Quat::IDENTITY);
        if angle <= PLAY { self.askew } else { Quat::IDENTITY.slerp(self.askew, share + (1.0 - share) * PLAY / angle) }
    }

    fn lean(&self, cone: usize, share: f32) -> [f32; 2] {
        [-1.0, self.lean + self.over[cone] * share]
    }
}

/// One that is limp right now.
#[derive(Clone, Debug, Default, serde::Serialize, serde::Deserialize)]
pub struct Ragdoll {
    parts: Vec<Part>,
    pair: Option<Pair>,
    pub carrier: Option<EntityId>,
    /// How high the first part was above the feet of the carrier.
    height: f32,
    /// From 0 for limp to 1, and how each part shall be turned, as seen from its parent.
    strength: f32,
    wanted: Vec<Quat>,
    /// See [`Ragdoll3DSetup`].
    tone: f32,
    tone_fade: f32,
    damping: f32,
    /// Seconds since it fell, and how hard the muscles held on in the last step.
    age: f32,
    held: f32,
    /// Seconds for which it has been lying still, and where the parts were at the beginning of it.
    calm: f32,
    lay: Vec<(Vec3, Quat)>,
    /// Where the parts were before this step. Nobody needs it between two steps.
    #[serde(skip)]
    were: Vec<(Vec3, Quat)>,
    /// Seconds for which it has been lying somewhere with every part slow, against what it lies on.
    slow: f32,
}

impl Ragdoll {
    pub fn colliders(&self) -> impl Iterator<Item = ColliderHandle> + '_ {
        self.parts.iter().map(|part| part.collider)
    }

    pub fn bodies(&self) -> impl Iterator<Item = (RigidBodyHandle, ColliderHandle)> + '_ {
        self.parts.iter().map(|part| (part.body, part.collider))
    }

    /// What it lies on. `None` for one that nothing carries: it may still touch a wall, a door that slides past or its own
    /// arm.
    fn ground(&self, sim: &crate::solver::Sim) -> Option<Ground> {
        let whose = |collider| sim.colliders.get(collider).map_or(0, |collider| collider.user_data as u64);
        let hips = sim.bodies.get(self.parts.first()?.body)?.center_of_mass();
        let (mut stands, mut drifts) = (false, false);
        for part in &self.parts {
            for pair in sim.narrow.contact_pairs_with(part.collider) {
                // The normal goes from the first one to the second.
                let first = pair.collider1 == part.collider;
                let up = if first { -1.0 } else { 1.0 };
                let mut touching = pair.solver_manifolds().iter().filter(|manifold| !manifold.data.solver_contacts.is_empty());
                let carries = touching.any(|manifold| manifold.data.normal.y * up > CARRIES);
                if !carries || whose(pair.collider1) == whose(pair.collider2) {
                    continue;
                }
                let other = if first { pair.collider2 } else { pair.collider1 };
                let other = sim.colliders.get(other).and_then(|other| sim.bodies.get(other.parent()?));
                match other {
                    Some(other) if other.is_kinematic() => {
                        let (speed, spin) = (vec3(other.velocity_at_point(hips)), vec3(other.angvel()));
                        return Some(Ground { speed, spin, drifts: false });
                    }
                    // Something loose gives way itself, and what has no body stands.
                    _ => {
                        let speed = other.map_or(Vec3::ZERO, |other| vec3(other.velocity_at_point(hips)));
                        if speed.length_squared() > DRIFTS * DRIFTS { drifts = true } else { stands = true }
                    }
                }
            }
        }
        // Who lies on the floor with a foot on something that slides is held by the floor.
        (stands || drifts).then_some(Ground { drifts: !stands, ..Ground::default() })
    }

    /// Whether it is held where it lies, because it only rocks.
    #[cfg(test)]
    pub(crate) fn is_braked(&self) -> bool {
        self.slow > CREEPS
    }
}

/// What a figure lies on: how fast that is at its hips, and how fast it turns.
#[derive(Clone, Copy, Debug, Default)]
struct Ground {
    speed: Vec3,
    spin: Vec3,
    /// All of it is loose and on its way, as a raft is. Nobody is held in the world on that, or it would go away below them.
    drifts: bool,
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

    /// The joint that holds it, the cones that it leans in, and how far.
    ///
    /// rapier can limit each axis of a joint by itself. It pushes about the axes of the parent then, which is wrong as soon
    /// as something is bent about two of them, and twists a bent knee out of its joint. So a knee is a real hinge, and what
    /// else there is leans in cones and has the axis about which it turns set anew before each step, see [`between`].
    fn joints(&self, parent: &Self) -> (GenericJoint, [Option<GenericJoint>; 2], Limits, [Quat; 2]) {
        let (axis, front) = match self.bend {
            Bend3D::Hinge { axis, .. } => (axis, Vec3::ZERO),
            Bend3D::Ball { along, front, .. } => (along, front),
        };
        let axis = axis.try_normalize().unwrap_or(Vec3::Y);
        // About the last axis it swings to the front and to the back, and about the one before it to the sides.
        let across = axis.cross(front).try_normalize().unwrap_or_else(|| axis.any_orthonormal_vector());
        let frame = Quat::from_mat3(&Mat3::from_cols(axis, across.cross(axis), across));
        let middle = (self.rest * frame).normalize();
        let bent = (parent.rotation * middle).inverse() * self.rotation * frame;
        let about = about(bent);
        let joint = |axes, middle: Quat| {
            GenericJointBuilder::new(axes)
                .local_frame1(pose(self.anchor(parent), middle.normalize()))
                .local_frame2(pose(Vec3::ZERO, frame))
                .contacts_enabled(false)
        };
        let past = |[from, to]: [f32; 2]| [(about - from).min(0.0), (about - to).max(0.0)];
        match self.bend {
            Bend3D::Hinge { from, to, .. } => {
                let turn = [from.min(to), to.max(from)];
                // No clip bends a knee about its axis alone. If the hinge didn't begin as it is, it would snap in.
                let askew = (bent * Quat::from_rotation_x(-about)).normalize();
                let askew = if askew.w < 0.0 { -askew } else { askew };
                let limits = Limits { turn, past: past(turn), lean: 0.0, over: [0.0; 2], askew };
                let mut hinge = joint(JointAxesMask::LOCKED_REVOLUTE_AXES, middle * askew).build();
                hinge.set_limits(JointAxis::AngX, limits.turn(1.0));
                (hinge, [None; 2], limits, [middle, frame])
            }
            Bend3D::Ball { swing, side, twist, .. } => {
                let (less, more) = (swing.min(side).max(0.01), swing.max(side).max(0.01));
                // Two cones that lean apart by twice as much have exactly both angles in common.
                let apart = ((less.cos() - more.cos()) / less.sin()).atan();
                let tilt = |angle: f32| if side < swing { Quat::from_rotation_y(angle) } else { Quat::from_rotation_z(angle) };
                let middles = [middle * tilt(apart), middle * tilt(-apart)];
                let lean = less + apart;
                let over = middles.map(|middle| {
                    let leans = (parent.rotation * middle * Vec3::X).angle_between(self.rotation * axis);
                    (leans - lean).max(0.0)
                });
                let turn = [-twist, twist];
                let limits = Limits { turn, past: past(turn), lean, over, askew: Quat::IDENTITY };
                let mut ball = joint(JointAxesMask::LOCKED_SPHERICAL_AXES, middle).build();
                ball.set_limits(JointAxis::AngX, limits.turn(1.0));
                let cone = |number: usize| {
                    let mut cone = joint(JointAxesMask::empty(), middles[number]).coupled_axes(LEANS).build();
                    cone.set_limits(JointAxis::AngY, limits.lean(number, 1.0));
                    cone
                };
                (ball, [Some(cone(0)), (apart > 0.01).then(|| cone(1))], limits, [middle, frame])
            }
        }
    }

    /// Where it hangs, as seen from its parent.
    fn anchor(&self, parent: &Self) -> Vec3 {
        parent.rotation.inverse() * (self.position - parent.position)
    }

    /// A capsule is thinner than what it stands for, so it gets some more inertia about its own length.
    fn mass(&self, kilograms: f32) -> MassProperties {
        let along = self.ends[1] - self.ends[0];
        let (long, round) = (along.length() + self.radius, self.radius * self.radius);
        let across = kilograms * (long * long / 12.0 + round / 4.0);
        let about = (kilograms * round / 2.0).max(across * ROUND);
        let turn = Quat::from_rotation_arc(Vec3::Y, along.normalize_or(Vec3::Y));
        let middle = (self.ends[0] + self.ends[1]) * 0.5;
        let frame = pose(Vec3::ZERO, turn).rotation;
        MassProperties::with_principal_inertia_frame(vector(middle), kilograms, vector(Vec3::new(across, about, across)), frame)
    }
}

/// Where the middle of a part is, and how it is turned.
fn place(body: &RigidBody) -> (Vec3, Quat) {
    (vec3(body.center_of_mass()), quat(*body.rotation()))
}

/// How far something is turned about its first axis, the way a joint measures it.
fn about(turn: Quat) -> f32 {
    let turn = if turn.w < 0.0 { -turn } else { turn };
    turn.x.atan2(turn.w) * 2.0
}

/// The same turn of a part about itself for a joint whose axis lies halfway between that of the parent and its own, as seen
/// from both. Only about that one a part turns about itself without leaning.
fn between([parent, part]: [Quat; 2], [middle, frame]: [Quat; 2]) -> [Quat; 2] {
    let (above, own) = (parent * middle, part * frame);
    let lean = Quat::from_rotation_arc((above * Vec3::X).normalize(), (own * Vec3::X).normalize());
    let half = Quat::IDENTITY.slerp(lean, 0.5);
    [(parent.inverse() * half * above).normalize(), (part.inverse() * half.inverse() * own).normalize()]
}

/// `strength` is from 0 to 1.
fn set_muscle(joint: &mut GenericJoint, strength: f32, damping: f32) {
    let pull = strength * PULL;
    for axis in TURNS {
        joint.set_motor_position(axis, 0.0, pull * pull, pull * 2.0 + damping);
    }
    // rapier takes a motor without any strength for one that nothing can move.
    if pull * 2.0 + damping < 1.0e-3 {
        joint.motor_axes = JointAxesMask::empty();
    }
}

impl State {
    #[cfg(test)]
    pub(crate) fn ragdoll_bodies(&self, id: EntityId) -> impl Iterator<Item = &RigidBody> {
        self.ragdolls[&id].parts.iter().filter_map(|part| self.sim.bodies.get(part.body))
    }

    /// Whether the entity is limp, or somebody whose figure is.
    fn is_limp(&self, id: EntityId) -> bool {
        self.ragdolls.values().any(|ragdoll| ragdoll.carrier == Some(id))
    }

    pub fn set_ragdoll(&mut self, id: EntityId, setup: &Ragdoll3DSetup) {
        self.remove_ragdoll(id);
        let sound = |part: &RagdollPart3D| {
            let numbers = [part.position, part.velocity, part.spin, part.ends[0], part.ends[1]];
            numbers.iter().all(|v| v.is_finite()) && part.rotation.is_finite() && part.rest.is_finite() && part.radius > 0.0
                && part.weight > 0.0 && part.weight.is_finite()
        };
        let setup_parts = &setup.parts[..setup.parts.len().min(MOST_PARTS)];
        if setup_parts.is_empty() || !setup_parts.iter().all(sound) {
            return;
        }
        let shapes: Vec<_> = setup_parts
            .iter()
            .map(|part| ColliderBuilder::capsule_from_endpoints(vector(part.ends[0]), vector(part.ends[1]), part.radius))
            .collect();
        let least = setup_parts.iter().map(|part| part.weight).sum::<f32>() * LIGHTEST;
        let whole: f32 = setup_parts.iter().map(|part| part.weight.max(least)).sum();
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
                let near = part.parent == Some(other as u8)
                    || beside.parent == Some(at as u8)
                    || (part.apart >> other | beside.apart >> at) & 1 == 1
                    || {
                    let (one, two) = (&*shape.shape.0, &*shapes[other].shape.0);
                    intersection_test(&part.pose(), one, &beside.pose(), two).map_or(true, |touch| touch.intersecting)
                };
                all | u128::from(near) << other
            });
            let middle = part.rotation * (part.ends[0] + part.ends[1]) * 0.5;
            let builder = RigidBodyBuilder::dynamic()
                .pose(part.pose())
                // The solver wants to know how fast its middle is.
                .linvel(vector(part.velocity + part.spin.cross(middle)))
                .additional_mass_properties(part.mass((setup.whole_mass() * part.weight.max(least) / whole).max(0.001)))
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
                .density(0.0)
                .friction(setup.friction.max(0.0))
                .friction_combine_rule(CoefficientCombineRule::GeometricMean)
                .collision_groups(groups)
                .active_collision_types(ActiveCollisionTypes::default())
                .active_events(ActiveEvents::COLLISION_EVENTS)
                .active_hooks(ActiveHooks::FILTER_CONTACT_PAIRS)
                .user_data(whose | (at as u128) << 64 | apart << APART);
            let collider = self.sim.colliders.insert_with_parent(builder, body, &mut self.sim.bodies);
            self.owners.insert(collider.into_raw_parts(), id);
            // A push may come before the next step, and until then rapier takes it for one without mass that nothing moves.
            if let Some(body) = self.sim.bodies.get_mut(body) {
                body.recompute_mass_properties_from_colliders(&self.sim.colliders);
            }
            let parent = part.parent.filter(|parent| usize::from(*parent) < at);
            let link = parent.map(|parent| {
                let (above, joints) = (usize::from(parent), &mut self.sim.joints);
                let (joint, cones, limits, frames) = part.joints(&setup_parts[above]);
                let held = (setup_parts[above].rotation.inverse() * part.rotation).normalize();
                let muscle = GenericJointBuilder::new(JointAxesMask::empty()).contacts_enabled(false);
                let muscle = muscle.local_frame1(pose(part.anchor(&setup_parts[above]), held)).build();
                let mut hold = |mut joint: GenericJoint| {
                    joint.set_enabled(false);
                    let [natural_frequency, damping_ratio] = HOLDS;
                    joint.softness = SpringCoefficients { natural_frequency, damping_ratio };
                    joints.insert(parts[above].body, body, joint, true)
                };
                let (joint, muscle) = (hold(joint), hold(muscle));
                Link { joint, cones: cones.map(|cone| cone.map(&mut hold)), muscle, held, limits, frames }
            });
            parts.push(Part { body, collider, parent, link });
        }
        let feet = setup.carrier.and_then(|carrier| self.records.get(&carrier)).map(|record| {
            let from = record.character.as_ref().map_or(Vec3::ZERO, |walk| walk.feet_from(record.place.rotation));
            record.place.position.y + from.y
        });
        let height = feet.map_or(0.0, |feet| (setup_parts[0].position.y - feet).max(0.0));
        let pair = setup.pair.and_then(|(pair, lean)| {
            let [one, other] = pair.map(usize::from);
            let (first, second) = (setup_parts.get(one)?, setup_parts.get(other).filter(|_| one != other)?);
            let along = |part: &RagdollPart3D| (part.ends[1] - part.ends[0]).normalize_or(Vec3::Y);
            let over = (first.rotation * along(first)).angle_between(second.rotation * along(second)) - lean;
            let over = over.max(0.0);
            let frame = |part: &RagdollPart3D| pose(Vec3::ZERO, Quat::from_rotation_arc(Vec3::X, along(part)));
            let cone = GenericJointBuilder::new(JointAxesMask::empty()).coupled_axes(LEANS);
            let mut cone = cone.local_frame1(frame(first)).local_frame2(frame(second)).build();
            cone.set_limits(JointAxis::AngY, [-1.0, lean + over]);
            let [natural_frequency, damping_ratio] = HOLDS;
            cone.softness = SpringCoefficients { natural_frequency, damping_ratio };
            cone.set_enabled(false);
            Some(Pair { joint: self.sim.joints.insert(parts[one].body, parts[other].body, cone, true), lean, over })
        });
        let ragdoll = Ragdoll { parts, pair, carrier: setup.carrier, height, held: -1.0, ..setup.muscles() };
        self.ragdolls.insert(id, ragdoll);
        self.follow_ragdolls();
    }

    pub fn remove_ragdoll(&mut self, id: EntityId) {
        let Some(ragdoll) = self.ragdolls.remove(&id) else { return };
        for part in &ragdoll.parts {
            self.owners.remove(&part.collider.into_raw_parts());
            if let Some(collider) = self.sim.colliders.get_mut(part.collider) {
                collider.set_collision_groups(InteractionGroups::new(Group::NONE, Group::NONE, Default::default()));
            }
            self.leaving.push((part.body, part.collider, id));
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

    /// How the next step is worked out, and in how many of rapier's. As long as a figure falls, that takes more care, for all
    /// there is.
    pub fn care(&self) -> (IntegrationParameters, usize) {
        let falls = |ragdoll: &Ragdoll| {
            ragdoll.parts.iter().filter_map(|part| self.sim.bodies.get(part.body)).any(|body| !body.is_sleeping())
        };
        let mut params = self.sim.params;
        if self.ragdolls.values().any(falls) {
            [params.num_internal_pgs_iterations, params.num_internal_stabilization_iterations] = PASSES;
            params.normalized_max_corrective_velocity = RIGHTS;
            params.dt /= SHARES as f32;
            return (params, SHARES);
        }
        (params, 1)
    }

    /// Before a step: takes out what somebody was made of who isn't limp any more, and switches on the joints of those who fall
    /// now. rapier only notes what joints come and go until its next step, and a snapshot doesn't have these notes. So
    /// nothing of that is done between two steps, where somebody may save the game.
    pub fn change_ragdolls(&mut self) {
        for (body, collider, id) in std::mem::take(&mut self.leaving) {
            self.retired.push((collider, id, false));
            let sim = &mut self.sim;
            let (joints, multibodies) = (&mut sim.joints, &mut sim.multibodies);
            sim.bodies.remove(body, &mut sim.islands, &mut sim.colliders, joints, multibodies, &mut sim.soft, true);
        }
        for ragdoll in self.ragdolls.values().filter(|ragdoll| ragdoll.held < 0.0) {
            let of_link = |link: Link| [Some(link.joint), link.cones[0], link.cones[1], Some(link.muscle)];
            let joints = ragdoll.parts.iter().filter_map(|part| part.link).flat_map(of_link).flatten();
            for joint in joints.chain(ragdoll.pair.map(|pair| pair.joint)) {
                if let Some(joint) = self.sim.joints.get_mut(joint, true) {
                    joint.data.set_enabled(true);
                }
            }
        }
    }

    /// Before a step: the joints close in on limbs that are bent too far, and the muscles hold on as hard as they still do.
    pub fn tense_ragdolls(&mut self, dt: f32) {
        let (joints, bodies) = (&mut self.sim.joints, &self.sim.bodies);
        for ragdoll in self.ragdolls.values_mut() {
            ragdoll.were.clear();
            ragdoll.were.extend(ragdoll.parts.iter().filter_map(|part| bodies.get(part.body)).map(place));
            for part in &ragdoll.parts {
                let Some((parent, link)) = part.parent.zip(part.link.filter(|link| link.cones[0].is_some())) else { continue };
                let turns = [ragdoll.parts[usize::from(parent)].body, part.body].map(|body| bodies.get(body));
                let [Some(above), Some(body)] = turns else { continue };
                if body.is_sleeping() {
                    continue;
                }
                let frames = between([quat(*above.rotation()), quat(*body.rotation())], link.frames);
                if let Some(joint) = joints.get_mut(link.joint, false) {
                    [joint.data.local_frame1.rotation, joint.data.local_frame2.rotation] =
                        frames.map(|frame| pose(Vec3::ZERO, frame).rotation);
                }
            }
            let before = ragdoll.age;
            ragdoll.age += dt;
            let tone = if ragdoll.tone_fade > 0.0 { ragdoll.tone * (1.0 - before / ragdoll.tone_fade).max(0.0) } else { 0.0 };
            let strength = ragdoll.strength.max(tone);
            let changed = strength != ragdoll.held;
            ragdoll.held = strength;
            if let Some(pair) = ragdoll.pair.filter(|pair| pair.over > 0.0 && before < CLOSES)
                && let Some(joint) = joints.get_mut(pair.joint, true)
            {
                let share = (1.0 - ragdoll.age / CLOSES).max(0.0);
                joint.data.set_limits(JointAxis::AngY, [-1.0, pair.lean + pair.over * share]);
            }
            for (at, part) in ragdoll.parts.iter_mut().enumerate() {
                let Some(link) = &mut part.link else { continue };
                if before < CLOSES && !link.limits.are_kept() {
                    let share = (1.0 - ragdoll.age / CLOSES).max(0.0);
                    if let Some(joint) = joints.get_mut(link.joint, true) {
                        joint.data.set_limits(JointAxis::AngX, link.limits.turn(share));
                        if link.cones[0].is_none() {
                            let middle = link.frames[0] * link.limits.askew(share);
                            joint.data.local_frame1.rotation = pose(Vec3::ZERO, middle.normalize()).rotation;
                        }
                    }
                    for (number, cone) in link.cones.iter().enumerate() {
                        if let Some(joint) = cone.and_then(|cone| joints.get_mut(cone, true)) {
                            joint.data.set_limits(JointAxis::AngY, link.limits.lean(number, share));
                        }
                    }
                }
                let wanted = ragdoll.wanted.get(at).filter(|_| ragdoll.strength > 0.0).copied().unwrap_or(link.held);
                let turned = wanted.angle_between(link.held) > 1.0e-3;
                if (changed || turned)
                    && let Some(joint) = joints.get_mut(link.muscle, true)
                {
                    link.held = wanted;
                    joint.data.local_frame1.rotation = pose(Vec3::ZERO, wanted).rotation;
                    set_muscle(&mut joint.data, strength, ragdoll.damping);
                }
            }
        }
    }

    /// After a step: sees who lies still, brakes who only rocks, and takes the characters along.
    pub fn watch_ragdolls(&mut self, dt: f32) {
        for ragdoll in self.ragdolls.values_mut() {
            let bodies = ragdoll.parts.iter().filter_map(|part| self.sim.bodies.get(part.body));
            let places = bodies.map(place);
            // One that is carried away lies still as well, so it is seen from what carries it.
            let ground = ragdoll.ground(&self.sim);
            let Ground { speed, spin, .. } = ground.unwrap_or_default();
            let hips = places.clone().next().map_or(Vec3::ZERO, |(at, _)| at);
            let beneath = |at: Vec3| speed + spin.cross(at - hips);
            for (at, turn) in &mut ragdoll.lay {
                *at += beneath(*at) * dt;
                *turn = (Quat::from_scaled_axis(spin * dt) * *turn).normalize();
            }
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
            // One that floats goes on as slowly as it likes. How fast the others are is seen from the way they went. A foot that
            // is wedged in trembles, and has a high speed for the solver although it hardly moves.
            let bodies = ragdoll.parts.iter().filter_map(|part| self.sim.bodies.get(part.body));
            let slow = ground.is_some_and(|ground| !ground.drifts)
                && bodies.map(place).zip(&ragdoll.were).all(|((at, turn), (from, before))| {
                    let own = (at - *from) / dt - beneath(at);
                    let turned = turn.angle_between(Quat::from_scaled_axis(spin * dt) * *before);
                    own.length_squared() < SLOW * SLOW && turned < SLOW_TURN * dt
                });
            ragdoll.slow = if slow { (ragdoll.slow + dt).min(CREEPS + BRAKES) } else { 0.0 };
            let share = 1.0 - (-dt * DRAG * (ragdoll.slow - CREEPS).max(0.0) / BRAKES).exp();
            for part in ragdoll.parts.iter().filter(|_| share > 0.0) {
                let Some(body) = self.sim.bodies.get_mut(part.body).filter(|body| !body.is_sleeping()) else { continue };
                let along = beneath(vec3(body.center_of_mass()));
                body.set_linvel(vector(vec3(body.linvel()).lerp(along, share)), false);
                body.set_angvel(vector(vec3(body.angvel()).lerp(spin, share)), false);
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

    fn muscles(&self) -> Ragdoll {
        let sound = |number: f32| if number.is_finite() { number.max(0.0) } else { 0.0 };
        let (tone, tone_fade, damping) = (sound(self.tone).min(1.0), sound(self.tone_fade), sound(self.damping));
        Ragdoll { tone, tone_fade, damping, ..Default::default() }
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

    /// How fast a character goes in the next step, in place of the velocity its component has then. So it stays below a
    /// figure that gets up, while its script steers already.
    pub fn lead_character(&mut self, entity: EntityId, velocity: Vec3) {
        if velocity.is_finite() {
            self.state_mut().led.push((entity, velocity));
        }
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

    /// An impulse in newton seconds at a place, such as where a shot hit, or on all of it. A person is no chain of loose
    /// parts: what is hit goes first, and takes the rest along. If one part got all of a push that is meant for somebody of
    /// 70 kg, it would tear the others round.
    pub fn push_ragdoll(&mut self, entity: EntityId, impulse: Vec3, at: Option<Vec3>) {
        let state = self.state_mut();
        let Some(ragdoll) = state.ragdolls.get(&entity).filter(|_| impulse.is_finite()) else { return };
        let bodies = &mut state.sim.bodies;
        let at = at.filter(|at| at.is_finite());
        let parts = ragdoll.parts.iter().filter_map(|part| {
            let body = bodies.get(part.body)?;
            let share = at.map_or(1.0, |at| 1.0 + HIT * (-vec3(body.center_of_mass()).distance(at) / REACH).exp());
            Some((part.body, share, share * body.mass()))
        });
        let parts: Vec<_> = parts.collect();
        let whole: f32 = parts.iter().map(|(_, _, mass)| mass).sum();
        for (body, share, _) in parts.into_iter().filter(|_| whole > 0.0) {
            if let Some(body) = bodies.get_mut(body) {
                let speed = vec3(body.linvel()) + impulse * share / whole;
                body.set_linvel(vector(speed), true);
            }
        }
    }
}
