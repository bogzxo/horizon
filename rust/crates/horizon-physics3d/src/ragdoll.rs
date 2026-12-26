//! Limp figures: a body for each larger part of somebody, held together by joints that bend as far as limbs do. Who has
//! bones works out the parts, and reads after each step where they are.

use glam::{Mat3, Quat, Vec3};
use horizon_scene::EntityId;
use rapier3d::dynamics::{
    CoefficientCombineRule, GenericJoint, GenericJointBuilder, ImpulseJointHandle, IntegrationParameters, JointAxesMask,
    JointAxis, MassProperties, RigidBody, RigidBodyBuilder, RigidBodyHandle, RigidBodySet, SpringCoefficients,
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
/// A figure lies still when for so many seconds its parts have gone no further than so many metres and turned by no more
/// than so many radians. That is the mean of all parts by their mass, so a hand that still slides doesn't keep somebody from
/// getting up. How fast a part is doesn't count: where a limb is wedged in, its joint and what it lies on push it to and
/// fro without end, too little to be seen.
const REST: f32 = 0.3;
const NEAR: f32 = 0.02;
const TURN: f32 = 0.13;
/// One that lies still has to go this many times as far to be falling again. Otherwise it would change between the two while
/// it settles.
const WAKES: f32 = 4.0;
/// Somebody who gets faster by so many metres a second than at their slowest is about to roll on, so the time doesn't count.
/// Between 0.75 and 1.25 cm a second all of 23 recorded falls came out alike. With more a fox and a robot stood up while they
/// rolled over.
const GAINS: f32 = 0.01;
/// Seconds over which the speed of the figure is averaged. Trembling goes to and fro and cancels out.
const GLIDES: f32 = 0.03;
/// So many seconds more until one that has hardly moved since it became limp counts as lying still, or is braked. It may
/// stand upright and only be about to topple, which takes two seconds if it leans by less than half a degree.
const TOPPLES: f32 = 2.0;
/// A figure that touches something and whose parts are all slower than this, in metres and radians a second, for longer than
/// `CREEPS` seconds only rocks where it lies. Joints that are bent as far as they go push against what the figure lies on
/// and give it back as much speed as it loses, so within `BRAKES` seconds it gets this much damping on top of its own. With
/// 30 instead of 200 a foot below the hips went on creeping by 5 cm a second. Most figures are that slow a third of a second
/// after they have landed, and only creep from then on.
const SLOW: f32 = 0.5;
const SLOW_TURN: f32 = 2.5;
const CREEPS: f32 = 0.5;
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
/// Somebody who falls holds out their arms after so many seconds.
const REACTS: f32 = 0.1;
/// How fast the trunk goes down when they begin to, and when they try as hard as they can, in metres a second.
const DROPS: [f32; 2] = [0.3, 0.9];
/// How far out to the side they hold them, against how far they reach to where the shoulders fall.
const ASIDE: f32 = 0.6;
/// Radians by which their elbows stay bent.
const ELBOW: f32 = 0.4;
/// How far the knees of somebody who goes limp bend and how far their thighs go to the front, in radians, and in how many
/// seconds.
const KNEEL: [f32; 2] = [1.9, 1.0];
const GIVES: f32 = 0.3;
/// How much of that the other leg does. Nobody goes down on both knees at once.
const OTHER: f32 = 0.8;
/// Only a leg gives way that stands under somebody: how much of its length goes down, and how far the ground is from the foot
/// at most, against that length.
const STANDS: f32 = 0.6;
const NEAR_GROUND: f32 = 0.1;
/// Seconds after which no leg begins with that any more. Who runs has both feet in the air for a moment.
const LATEST: f32 = 1.0;
/// How well legs grip, against the rest of the figure. Thighs that lean stand by friction alone, up to the angle whose tangent
/// it is. With 0.6 on legs as well somebody who fell over their knees stayed on them, with the hips 46 cm above the ground.
/// Once nobody has to slide from their knees any more they grip like the rest.
const GRIP: f32 = 0.25;
/// Whoever lies over their knees slides down from them: between which heights of the hip above the knee the legs begin to
/// stretch and do it as hard as they gave way, in lengths of a leg, and until how many seconds after the fall. A few models
/// stay up without it, since their hips bend as far as they go there.
const STEEP: [f32; 2] = [0.15, 0.3];
const FLAT: f32 = 2.5;
/// Metres a second at which the hips go up when the legs stretch no more. They shall slide away below somebody and lift nobody:
/// a giant of five metres stood up on one leg by it for half a second.
const LIFTS: f32 = 0.3;
/// Radians from the middle of what a hip can do back to where the thigh goes on along the trunk.
const BACK: f32 = 0.6;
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
    pub settle_strength: f32,
    pub settle_time: f32,
    /// How hard it reaches for the ground with its arms while it falls, from 0 for not at all to 1. The arms are those parts,
    /// an upper arm and the forearm that hangs on it.
    pub brace_strength: f32,
    pub arms: [Option<(u8, Option<u8>)>; 2],
    /// How hard its knees and hips bend when it goes limp, from 0 for not at all to 1. The legs are those parts, a thigh and
    /// the shin that hangs on it.
    pub buckle_strength: f32,
    pub legs: [Option<(u8, u8)>; 2],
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
    /// How hard that was in the last step, with its load. Less than 0 before the first one.
    pull: f32,
    limits: Limits,
    /// The middle of all that it can do as seen from the parent, and the same as seen from itself, with its axis along X.
    frames: [Quat; 2],
}

/// An arm that somebody who falls holds out.
#[derive(Clone, Copy, Debug, serde::Serialize, serde::Deserialize)]
struct Arm {
    upper: u8,
    fore: Option<u8>,
    /// Which way the two point, as seen from themselves.
    along: [Vec3; 2],
}

/// A leg that gives way under somebody.
#[derive(Clone, Copy, Debug, serde::Serialize, serde::Deserialize)]
struct Leg {
    /// The thigh and the shin, and how they shall be turned as seen from their parents.
    parts: [u8; 2],
    bent: [Quat; 2],
    /// The same for one that is stretched.
    flat: [Quat; 2],
    /// Where the shin ends, as seen from itself, and how long the whole leg is.
    ankle: Vec3,
    long: f32,
    /// Whether it stands on the ground, and for how many seconds it has given way.
    stands: bool,
    given: f32,
}

/// What an arm or a leg shall do in this step.
#[derive(Clone, Copy, Debug)]
struct Reach {
    part: usize,
    /// How it shall be turned as seen from its parent.
    wanted: Quat,
    /// How hard it tries, from 0 to 1.
    strength: f32,
    /// See [`Ragdoll::load`].
    load: f32,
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
    settle_time: f32,
    damping: f32,
    brace: f32,
    arms: [Option<Arm>; 2],
    buckle: f32,
    legs: [Option<Leg>; 2],
    /// Seconds since it fell.
    age: f32,
    /// Whether the shoulders were above the hips when it fell. Who lies already and goes limp again stays as they lie.
    was_up: bool,
    /// Whether somebody slides down from their knees. It is worked out before each step.
    #[serde(skip)]
    slides: bool,
    /// The parts of the legs, as long as they grip less than the rest, see [`GRIP`].
    slippery: u32,
    rest: Rest,
    /// Where the parts were before this step. Nobody needs it between two steps.
    #[serde(skip)]
    were: Vec<(Vec3, Quat)>,
    /// Seconds for which it has been lying somewhere with every part slow, against what it lies on. It starts below 0, see
    /// [`TOPPLES`].
    slow: f32,
}

/// Whether a figure lies still.
#[derive(Clone, Debug, Default, serde::Serialize, serde::Deserialize)]
pub(crate) struct Rest {
    /// Seconds for which it has, and where the parts were at the beginning of it. It starts below 0, see [`TOPPLES`].
    calm: f32,
    lay: Vec<(Vec3, Quat)>,
    /// How fast the middle of it goes, averaged, and how fast it was at its slowest since the beginning.
    glides: Vec3,
    slowest: f32,
}

impl Rest {
    pub(crate) fn is_there(&self) -> bool {
        self.calm >= REST
    }

    /// What carries somebody away takes the places along that they are compared with.
    fn carry(&mut self, beneath: impl Fn(Vec3) -> Vec3, spin: Vec3, dt: f32) {
        for (at, turn) in &mut self.lay {
            *at += beneath(*at) * dt;
            *turn = (Quat::from_scaled_axis(spin * dt) * *turn).normalize();
        }
    }

    /// One step, with the mass and the place of each part and the speed of the middle of them all, against what carries it.
    /// Says whether it is getting faster.
    pub(crate) fn watch(&mut self, parts: impl Iterator<Item = (f32, (Vec3, Quat))> + Clone, speed: Vec3, dt: f32) -> bool {
        self.glides += (speed - self.glides) * (1.0 - (-dt / GLIDES).exp());
        let fast = self.glides.length();
        let most = if self.is_there() { WAKES } else { 1.0 };
        let (mut count, mut whole, mut way, mut turn) = (0, 0.0, 0.0, 0.0);
        for ((mass, (at, turned)), lay) in parts.clone().zip(&self.lay) {
            count += 1;
            whole += mass;
            way += mass * at.distance_squared(lay.0);
            turn += mass * turned.angle_between(lay.1).powi(2);
        }
        let lies = count > 0 && way < whole * (NEAR * most).powi(2) && turn < whole * (TURN * most).powi(2);
        if !lies {
            // The first time nothing has moved yet.
            self.calm = if self.lay.is_empty() { self.calm } else { 0.0 };
            self.lay.clear();
            self.lay.extend(parts.map(|(_, place)| place));
            self.slowest = fast;
            return false;
        }
        self.slowest = self.slowest.min(fast);
        let gains = fast > self.slowest + GAINS;
        if self.is_there() || !gains {
            self.calm += dt;
        }
        gains
    }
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

    /// How the arms shall be turned as seen from their parents while it falls, by the number of the part, and how hard they
    /// try. They reach for where their shoulders are going, which is the ground on the side to which it falls. Once the
    /// trunk is down they are limp like everything else.
    fn reach(&self, bodies: &RigidBodySet) -> [Option<Reach>; 4] {
        let mut reaches = [None; 4];
        let body = |part: u8| bodies.get(self.parts.get(usize::from(part))?.body);
        let shoulders = self.arms.map(|arm| body(arm?.upper).map(|body| vec3(body.translation())));
        let trunk = self.arms.iter().flatten().find_map(|arm| body(self.parts.get(usize::from(arm.upper))?.parent?));
        let (Some(hips), Some(chest)) = (body(0), trunk) else { return reaches };
        // One that lies on a lift goes down as well.
        if self.brace <= 0.0 || self.age < REACTS || self.rest.is_there() {
            return reaches;
        }
        let down = (hips.linvel().y + chest.linvel().y) * -0.5;
        let share = ((down - DROPS[0]) / (DROPS[1] - DROPS[0])).clamp(0.0, 1.0);
        let share = share * share * (3.0 - 2.0 * share);
        for (number, (arm, shoulder)) in self.arms.iter().zip(shoulders).enumerate() {
            let (Some(arm), Some(shoulder)) = (arm.filter(|_| share > 0.0), shoulder) else { continue };
            let above = self.parts[usize::from(arm.upper)].parent.and_then(body);
            let (Some(above), Some(upper)) = (above, body(arm.upper)) else { continue };
            let (above_turn, turn) = (place(above).1, place(upper).1);
            let aside = shoulders[1 - number].map_or(Vec3::ZERO, |other| (shoulder - other).normalize_or_zero());
            let falls = vec3(above.velocity_at_point(vector(shoulder))).normalize_or(Vec3::NEG_Y);
            let points = (turn * arm.along[0]).normalize_or(Vec3::NEG_Y);
            let to = (falls + aside * ASIDE).normalize_or(points);
            let wanted = above_turn.inverse() * Quat::from_rotation_arc(points, to) * turn;
            let reach = |part: u8, wanted: Quat| {
                let part = usize::from(part);
                Some(Reach { part, wanted: wanted.normalize(), strength: self.brace * share, load: self.load(bodies, part) })
            };
            reaches[number * 2] = reach(arm.upper, wanted);
            let Some((fore, body)) = arm.fore.and_then(|fore| Some((fore, body(fore)?))) else { continue };
            // Opening an elbow turns the forearm about its hinge, so the hinge has nothing against it.
            let own = place(body).1;
            let forearm = (own * arm.along[1]).normalize_or(points);
            let bent = forearm.angle_between(points);
            let opens = Quat::IDENTITY.slerp(Quat::from_rotation_arc(forearm, points), 1.0 - ELBOW / bent.max(ELBOW));
            reaches[number * 2 + 1] = reach(fore, turn.inverse() * opens * own);
        }
        reaches
    }

    /// The same for the legs right after it went limp. Without muscles a leg doesn't bend by itself where somebody is pushed
    /// over: the feet stay behind and pull it straight, and the whole body falls like a board. The one that is bent more
    /// goes down first. A leg without ground below it isn't pulled up, nor that of somebody who lies.
    fn kneel(&self, bodies: &RigidBodySet) -> [Option<Reach>; 4] {
        let mut reaches = [None; 4];
        let legs = self.legs.iter().flatten().filter(|leg| self.buckle > 0.0 && leg.stands && leg.given < GIVES);
        let bends = legs.flat_map(|leg| leg.parts.into_iter().zip(leg.bent).map(|(part, wanted)| (part, wanted, self.buckle)));
        let slides = self.legs.iter().flatten().filter_map(|leg| Some((leg, self.slides(bodies, leg)?)));
        let slides = slides.flat_map(|(leg, strength)| {
            leg.parts.into_iter().zip(leg.flat).map(move |(part, wanted)| (part, wanted, strength))
        });
        for (reach, (part, wanted, strength)) in reaches.iter_mut().zip(bends.chain(slides)) {
            let part = usize::from(part);
            *reach = Some(Reach { part, wanted, strength, load: self.load(bodies, part) });
        }
        reaches
    }

    /// Whether a thigh still stands on its knee.
    fn is_on_knees(&self, bodies: &RigidBodySet) -> bool {
        let height = |part: u8| Some(bodies.get(self.parts.get(usize::from(part))?.body)?.translation().y);
        let steep = |leg: &Leg| Some(height(leg.parts[0])? - height(leg.parts[1])? > STEEP[0] * leg.long);
        self.legs.iter().flatten().any(|leg| steep(leg).unwrap_or(false))
    }

    /// How hard a leg stretches below somebody who lies over their knees: the trunk is down, the thigh stands on the knee, and
    /// the shin lies on the ground.
    fn slides(&self, bodies: &RigidBodySet, leg: &Leg) -> Option<f32> {
        if !self.was_up || self.age > FLAT || leg.stands && leg.given < GIVES {
            return None;
        }
        let place = |part: u8| Some(bodies.get(self.parts.get(usize::from(part))?.body)?.position());
        let at = |part: u8| place(part).map(|place| vec3(place.translation));
        let shoulder = at(self.arms.iter().flatten().next()?.upper)?;
        let (hip, knee) = (at(leg.parts[0])?, at(leg.parts[1])?);
        let ankle = knee + quat(place(leg.parts[1])?.rotation) * leg.ankle;
        let steep = ((hip.y - knee.y) / leg.long - STEEP[0]) / (STEEP[1] - STEEP[0]);
        let lies = shoulder.y < hip.y + 0.1 * leg.long && ankle.y > knee.y - 0.1 * leg.long;
        let up = bodies.get(self.parts.first()?.body)?.linvel().y;
        let stays = 1.0 - (up / LIFTS).clamp(0.0, 1.0);
        Some(self.buckle * steep.min(1.0) * stays).filter(|strength| lies && *strength > 0.0)
    }

    /// How many times as hard it is to turn a part about where it hangs, with everything that hangs on it, as rapier takes it
    /// to be.
    ///
    /// A motor of rapier only knows the two parts that it sits between, and how hard each is to turn about its own middle. An
    /// arm that is held out is many times as hard to turn as that. Without this the hands of somebody who falls were only 4 cm
    /// closer to the ground than limp ones when the chest was down.
    fn load(&self, bodies: &RigidBodySet, at: usize) -> f32 {
        let body = |part: usize| bodies.get(self.parts.get(part)?.body);
        let above = self.parts[at].parent.and_then(|parent| body(usize::from(parent)));
        let (Some(own), Some(above)) = (body(at), above) else { return 1.0 };
        let hard = |body: &RigidBody| vec3(body.mass_properties().local_mprops.principal_inertia()).max_element();
        let from = vec3(own.translation());
        let (mut hangs, mut whole) = (0u128, 0.0);
        // A part always comes after the one it hangs on.
        for (number, part) in self.parts.iter().enumerate().skip(at) {
            let on_it = number == at || part.parent.is_some_and(|parent| hangs >> parent & 1 == 1);
            let Some(body) = body(number).filter(|_| on_it) else { continue };
            hangs |= 1 << number;
            whole += hard(body) + body.mass() * vec3(body.center_of_mass()).distance_squared(from);
        }
        (whole / hard(own) + whole / hard(above)).clamp(1.0, 100.0)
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

/// How the legs of somebody bend who goes limp now.
fn legs(parts: &[RagdollPart3D], legs: [Option<(u8, u8)>; 2]) -> [Option<Leg>; 2] {
    let legs = legs.map(|leg| {
        let (thigh, shin) = leg?;
        let (thigh, shin) = (parts.get(usize::from(thigh))?, parts.get(usize::from(shin))?);
        let Bend3D::Hinge { axis, from, to } = shin.bend else { return None };
        let axis = axis.try_normalize()?;
        let turned = (thigh.rotation * shin.rest).inverse() * shin.rotation;
        let turned = if turned.w < 0.0 { -turned } else { turned };
        let bent = Vec3::new(turned.x, turned.y, turned.z).dot(axis).atan2(turned.w) * 2.0;
        Some((leg?, [parts.get(usize::from(thigh.parent?))?, thigh, shin], axis, [from, to], bent))
    });
    let knee = |number: usize| legs[number].map_or(-1.0, |(.., bent)| bent);
    let first = usize::from(knee(1) > knee(0));
    std::array::from_fn(|number| {
        let ((upper, lower), [hips, thigh, shin], axis, [from, to], bent) = legs[number]?;
        let share = if number == first { 1.0 } else { OTHER };
        // As seen from the hips.
        let held = (hips.rotation.inverse() * thigh.rotation).normalize();
        let (along, front, rests) = match thigh.bend {
            Bend3D::Ball { along, front, .. } => (held * along, thigh.rest * front, thigh.rest * along),
            Bend3D::Hinge { .. } => return None,
        };
        let points = along.normalize_or(Vec3::NEG_Y).rotate_towards(front.normalize_or(Vec3::NEG_Z), KNEEL[1] * share);
        let knee = (KNEEL[0] * share).max(bent).clamp(from.min(to), to.max(from));
        let thigh_to = |points: Vec3| (Quat::from_rotation_arc(along.normalize_or(Vec3::NEG_Y), points) * held).normalize();
        let straight = rests.normalize_or(Vec3::NEG_Y).rotate_towards(front.normalize_or(Vec3::NEG_Z), -BACK);
        let shin_now = thigh.rotation.inverse() * shin.rotation;
        let shin_to = |knee: f32| (shin_now * Quat::from_axis_angle(axis, knee - bent)).normalize();
        Some(Leg {
            parts: [upper, lower],
            ankle: shin.ends[1],
            long: thigh.position.distance(shin.position) + shin.ends[1].length(),
            stands: false,
            given: 0.0,
            bent: [thigh_to(points), shin_to(knee)],
            flat: [thigh_to(straight), shin_to(0.0f32.clamp(from.min(to), to.max(from)))],
        })
    })
}

/// `strength` is from 0 to 1, and `load` is what [`Ragdoll::load`] says of the part if it has to get there in time.
fn set_muscle(joint: &mut GenericJoint, strength: f32, damping: f32, load: f32) {
    let pull = strength * PULL;
    for axis in TURNS {
        joint.set_motor_position(axis, 0.0, pull * pull * load, pull * 2.0 * load + damping);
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
        let on = |firsts: Vec<u8>| setup_parts.iter().enumerate().fold(0u32, |all, (at, part)| {
            all | u32::from(firsts.contains(&(at as u8)) || part.parent.is_some_and(|parent| all >> parent & 1 == 1)) << at
        });
        let on_legs = on(setup.legs.iter().flatten().map(|leg| leg.0).collect());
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
                .friction(setup.friction.max(0.0) * if on_legs >> at & 1 == 1 { GRIP } else { 1.0 })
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
                Link { joint, cones: cones.map(|cone| cone.map(&mut hold)), muscle, held, pull: -1.0, limits, frames }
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
        let along = |part: u8| setup_parts.get(usize::from(part)).map(|part| (part.ends[1] - part.ends[0]).normalize_or(Vec3::NEG_Y));
        let arms = setup.arms.map(|arm| {
            let (upper, fore) = arm?;
            Some(Arm { upper, fore, along: [along(upper)?, fore.and_then(along).unwrap_or(Vec3::NEG_Y)] })
        });
        let legs = legs(setup_parts, setup.legs);
        let place = |part: u8| setup_parts.get(usize::from(part)).map(|part| part.position);
        let shoulder = arms.iter().flatten().next().and_then(|arm: &Arm| place(arm.upper));
        let hip = legs.iter().flatten().next().and_then(|leg| place(leg.parts[0]));
        let was_up = shoulder.zip(hip).is_some_and(|(shoulder, hip)| shoulder.y - hip.y > 0.5 * shoulder.distance(hip));
        let (carrier, slippery) = (setup.carrier, on_legs);
        let ragdoll = Ragdoll { parts, pair, arms, legs, was_up, slippery, carrier, height, ..setup.motor_strength() };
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
                (Source::Terrain(t), _) => (t.layer, crate::ALL_LAYERS),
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
        for ragdoll in self.ragdolls.values().filter(|ragdoll| ragdoll.age <= 0.0) {
            let of_link = |link: Link| [Some(link.joint), link.cones[0], link.cones[1], Some(link.muscle)];
            let joints = ragdoll.parts.iter().filter_map(|part| part.link).flat_map(of_link).flatten();
            for joint in joints.chain(ragdoll.pair.map(|pair| pair.joint)) {
                if let Some(joint) = self.sim.joints.get_mut(joint, true) {
                    joint.data.set_enabled(true);
                }
            }
        }
    }

    /// Whether a leg stands under somebody, with the ground right below its foot.
    fn stands(&self, id: EntityId, ragdoll: &Ragdoll, leg: &Leg) -> bool {
        let [thigh, shin] = leg.parts.map(|part| ragdoll.parts.get(usize::from(part)));
        let body = |part: Option<&Part>| self.sim.bodies.get(part?.body);
        let (Some(upper), Some(lower)) = (body(thigh), body(shin)) else { return false };
        let ankle = vec3(lower.translation()) + quat(*lower.rotation()) * leg.ankle;
        let along = ankle - vec3(upper.translation());
        if -along.y < along.length() * STANDS {
            return false;
        }
        // The lowest of the shin and all that hangs on it.
        let (mut hangs, mut lowest, mut mask) = (1u128 << leg.parts[1], ankle.y, crate::ALL_LAYERS);
        for (number, part) in ragdoll.parts.iter().enumerate().skip(usize::from(leg.parts[1])) {
            hangs |= u128::from(part.parent.is_some_and(|parent| hangs >> parent & 1 == 1)) << number;
            let collider = self.sim.colliders.get(part.collider).filter(|_| hangs >> number & 1 == 1);
            let Some(collider) = collider else { continue };
            (lowest, mask) = (lowest.min(collider.compute_aabb().mins.y), collider.collision_groups().filter.bits());
        }
        let filter = Filter { mask, exclude: Some(ragdoll.carrier.unwrap_or(id)), sensors: false };
        self.raycast(ankle, Vec3::NEG_Y, ankle.y - lowest + leg.long * NEAR_GROUND, filter).is_some()
    }

    /// Before a step: the joints close in on limbs that are bent too far, and the muscles hold on as hard as they still do.
    pub fn tense_ragdolls(&mut self, dt: f32) {
        let falls = self.ragdolls.iter().filter(|(_, ragdoll)| ragdoll.buckle > 0.0 && ragdoll.age < LATEST);
        let stands = |id: EntityId, ragdoll: &Ragdoll| {
            ragdoll.legs.map(|leg| leg.is_some_and(|leg| leg.given < GIVES && self.stands(id, ragdoll, &leg)))
        };
        let stand: Vec<_> = falls.map(|(id, ragdoll)| (*id, stands(*id, ragdoll))).collect();
        for ragdoll in self.ragdolls.values_mut() {
            ragdoll.legs.iter_mut().flatten().for_each(|leg| leg.stands = false);
        }
        for (id, stand) in stand {
            let legs = self.ragdolls.get_mut(&id).into_iter().flat_map(|ragdoll| ragdoll.legs.iter_mut().zip(stand));
            legs.for_each(|(leg, stands)| *leg = leg.map(|leg| Leg { stands, ..leg }));
        }
        let (joints, bodies, colliders) = (&mut self.sim.joints, &self.sim.bodies, &mut self.sim.colliders);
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
            let tone = if ragdoll.settle_time > 0.0 { ragdoll.tone * (1.0 - before / ragdoll.settle_time).max(0.0) } else { 0.0 };
            let (reaches, kneels) = (ragdoll.reach(bodies), ragdoll.kneel(bodies));
            ragdoll.slides = ragdoll.legs.iter().flatten().any(|leg| ragdoll.slides(bodies, leg).is_some());
            // Changing one that sleeps would wake it, and it doesn't slide anywhere.
            let moves = ragdoll.parts.first().and_then(|part| bodies.get(part.body)).is_some_and(|body| !body.is_sleeping());
            if ragdoll.slippery != 0 && ragdoll.age > FLAT && moves && !ragdoll.is_on_knees(bodies) {
                for (_, part) in ragdoll.parts.iter().enumerate().filter(|(at, _)| ragdoll.slippery >> at & 1 == 1) {
                    if let Some(collider) = colliders.get_mut(part.collider) {
                        collider.set_friction(collider.friction() / GRIP);
                    }
                }
                ragdoll.slippery = 0;
            }
            let mut gave = 0u128;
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
                // Whoever plays a clip while they fall knows better what arms and legs shall do. And they hold on to the pose
                // they had until they reach harder than that.
                let reach = reaches.iter().chain(&kneels).flatten().find(|reach| reach.part == at);
                let reach = reach.filter(|reach| reach.strength > ragdoll.strength.max(tone / reach.load.sqrt()));
                gave |= u128::from(reach.is_some()) << at;
                let (wanted, strength, load) = match reach {
                    Some(reach) => (reach.wanted, reach.strength, reach.load),
                    None => (wanted, ragdoll.strength.max(tone), 1.0),
                };
                let turned = wanted.angle_between(link.held) > 1.0e-3;
                if (strength * load != link.pull || turned)
                    && let Some(joint) = joints.get_mut(link.muscle, true)
                {
                    (link.held, link.pull) = (wanted, strength * load);
                    joint.data.local_frame1.rotation = pose(Vec3::ZERO, wanted).rotation;
                    set_muscle(&mut joint.data, strength, ragdoll.damping, load);
                }
            }
            for leg in ragdoll.legs.iter_mut().flatten().filter(|leg| leg.stands && gave >> leg.parts[1] & 1 == 1) {
                leg.given += dt;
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
            ragdoll.rest.carry(beneath, spin, dt);
            let bodies = ragdoll.parts.iter().filter_map(|part| self.sim.bodies.get(part.body));
            let parts = bodies.map(|body| (body.mass(), place(body)));
            let (mut whole, mut middle, mut before) = (0.0, Vec3::ZERO, Vec3::ZERO);
            for ((mass, (at, _)), (was, _)) in parts.clone().zip(&ragdoll.were) {
                (whole, middle, before) = (whole + mass, middle + at * mass, before + *was * mass);
            }
            let whole = whole.max(f32::MIN_POSITIVE);
            let (middle, before) = (middle / whole, before / whole);
            let gains = ragdoll.rest.watch(parts, (middle - before) / dt - beneath(middle), dt);
            // One that floats goes on as slowly as it likes. How fast the others are is seen from the way they went. A foot that
            // is wedged in trembles, and has a high speed for the solver although it hardly moves.
            let bodies = ragdoll.parts.iter().filter_map(|part| self.sim.bodies.get(part.body));
            let slow = ground.is_some_and(|ground| !ground.drifts)
                && bodies.map(place).zip(&ragdoll.were).all(|((at, turn), (from, before))| {
                    let own = (at - *from) / dt - beneath(at);
                    let turned = turn.angle_between(Quat::from_scaled_axis(spin * dt) * *before);
                    own.length_squared() < SLOW * SLOW && turned < SLOW_TURN * dt
                });
            ragdoll.slow = match (slow, gains || ragdoll.slides) {
                (false, _) => 0.0,
                // Who rolls over isn't held halfway, nor who slides down from their knees.
                (true, true) => ragdoll.slow,
                (true, false) => (ragdoll.slow + dt).min(CREEPS + BRAKES),
            };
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
                Source::Block(_) | Source::Terrain(_) => None,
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

    fn motor_strength(&self) -> Ragdoll {
        let sound = |number: f32| if number.is_finite() { number.max(0.0) } else { 0.0 };
        let (tone, settle_time, damping) = (sound(self.settle_strength).min(1.0), sound(self.settle_time), sound(self.damping));
        let (brace, buckle) = (sound(self.brace_strength).min(1.0), sound(self.buckle_strength).min(1.0));
        let rest = Rest { calm: -TOPPLES, ..Default::default() };
        Ragdoll { tone, settle_time, damping, brace, buckle, rest, slow: -TOPPLES, ..Default::default() }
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

    /// Whether it has been lying still for a moment. A hand or a foot of it may still slide.
    pub fn ragdoll_rests(&self, entity: EntityId) -> bool {
        self.state().ragdolls.get(&entity).is_some_and(|ragdoll| ragdoll.rest.is_there())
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
