//! What a pose gets after its clips: feet that stand on the ground that is there, a head that looks at something, a hand
//! that reaches for it. All of it is worked out once a tick, after physics, and a frame goes from one tick to the next.

use glam::{Affine3A, BVec3, Quat, Vec3};
use horizon_motion::{Role, Side};
use serde::{Deserialize, Serialize};

use crate::physics3d::{ALL_LAYERS, CharacterBody3D, Collider3D, Filter, Physics3D, RigidBody3D, place};
use crate::render3d::nanite::mesh3d::rig::{Pose, Rig, turn_of};
use crate::scene::{Component, Context, EntityId, World};

use crate::assets3d::AssetPath;

use super::{Anatomy, Animator3D, BoneAttachment3D, Mesh3D, Poses, Rigs3D, attach_to_bone};

/// Seconds in which a bone begins and ends to do what a script wants of it.
const EASE: f32 = 0.2;
/// Radians a second at which a bone turns after what it looks at.
const LOOK_SPEED: f32 = 7.0;
/// How far a bone turns to the side and up or down to look at something, and from where on it gives up. In radians.
const LOOK_SIDE: f32 = 1.3;
const LOOK_UP: f32 = 0.8;
const LOOK_LOST: f32 = 2.2;
/// The steepest that a foot is laid on a slope, in radians.
const MOST_TILT: f32 = 0.7;
/// Metres above the place it has at rest from which on a foot is in the air and isn't laid on the ground.
const IN_THE_AIR: f32 = 0.15;
/// Metres that the toes are higher than the slope under the heel says, for it to be an edge.
const EDGE: f32 = 0.03;
/// The part of a foot in front of the ankle that may be over a step for the foot to be put back. With more of it there, it
/// goes up.
const MOST_BACK: f32 = 0.6;
/// How much of it stays free in front of a step.
const FREE: f32 = 0.05;
/// Seconds in which a figure that lands or jumps begins and ends to keep its soles out of the ground.
const LANDS: f32 = 0.1;
/// A foot this much of [`IN_THE_AIR`] above the ground is on its way, and goes up.
const SWINGS: f32 = 0.3;

/// Puts the feet of the [`Animator3D`] beside it on the ground that is there: both feet on their own step of a stair, and
/// laid flat on a slope. A foot whose toes would be inside of the next step stands a little further back, or on that step if
/// most of it is over it. The body goes down as far as the lower foot needs. It also takes the jerk out of the steps that a
/// [`CharacterBody3D`] above it goes up and down.
///
/// The clips are made for flat ground at the height of the entity. In the air the feet are as in the clip.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct FootPlacement3D {
    /// The bone of the left ankle, by its name in the file of the model. Without one it is looked for by the usual names, and by where
    /// it lies. A model with four legs has none unless it is named here.
    pub left: String,
    /// The bone of the right ankle.
    pub right: String,
    /// How far above and below its own height the ground may be, in metres.
    pub max_offset: f32,
    /// How fast a foot finds its height. 15 is usual, and half of it takes twice as long.
    pub speed: f32,
    /// How much a foot is laid on a slope, from 0 for as in the clip to 1.
    pub slope_weight: f32,
    /// The layers of the colliders it stands on.
    pub layer: u32,
}

impl Default for FootPlacement3D {
    fn default() -> Self {
        Self { left: String::new(), right: String::new(), max_offset: 0.4, speed: 15.0, slope_weight: 1.0, layer: ALL_LAYERS }
    }
}

impl Component for FootPlacement3D {
    fn initialize(&mut self, ctx: &mut Context<'_>) {
        place(ctx);
    }
    fn fixed_update(&mut self, ctx: &mut Context<'_>, dt: f32) {
        ask(ctx, dt, true);
    }
}

/// Whose limbs are to be looked at after the physics of this tick, and whether that is for the feet.
#[derive(Default)]
pub struct Limbs3D(Vec<(EntityId, bool)>);

pub(super) fn ask(ctx: &mut Context<'_>, dt: f32, feet: bool) {
    ctx.resources.get_or_default::<Limbs3D>().0.push((ctx.entity, feet));
    ctx.commands.observe_fixed::<Limbs3D>(move |world| {
        let mut asked = std::mem::take(&mut world.resources.get_or_default::<Limbs3D>().0);
        asked.sort_unstable();
        // The last of the same entity is the one that asks for its feet, if any does.
        for at in 0..asked.len() {
            if asked.get(at + 1).is_none_or(|next| next.0 != asked[at].0) {
                settle(world, asked[at].0, asked[at].1, dt);
            }
        }
        asked.clear();
        world.resources.get_or_default::<Limbs3D>().0 = asked;
    });
}

/// What a script wants of a bone.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub(super) enum Aim {
    /// Turned beside what the clip does, about the axes of the model.
    Turn(Quat),
    /// What looks where its model does at rest is turned to a place in the world.
    Look(Vec3),
    /// The bone is at a place in the world, and the limb that it ends bends for it.
    Reach(Vec3),
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
struct Hold {
    bone: String,
    aim: Aim,
    /// How much of it there is to be, and how much there is. Now, and one tick before.
    goal: f32,
    share: [f32; 2],
    /// In the space of the model.
    turn: [Quat; 2],
    place: [Vec3; 2],
    joint: Option<u32>,
    /// The limb that it ends, for one that reaches.
    limb: Option<Bends>,
}

/// A limb that turns at one joint and bends at another, so that its end comes to a place.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub(super) struct Bends {
    top: u32,
    middle: u32,
    end: u32,
    /// What it bends about when it is straight, in the space of the model.
    about: Vec3,
}

impl Bends {
    pub fn end(&self) -> u32 {
        self.end
    }

    /// `None` for a bone that has no two above it.
    pub fn of(rig: &Rig, anatomy: &Anatomy, end: usize) -> Option<Self> {
        let [top, middle] = anatomy.above(rig, end)?.map(|joint| joint as u32);
        // A knee bends to the front, and an elbow to the back.
        let about = if anatomy.is_knee(middle as usize) { anatomy.left() } else { -anatomy.left() };
        Some(Self { top, middle, end: end as u32, about })
    }
}

/// All heights in the units of the model.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
struct Foot {
    joint: u32,
    leg: Bends,
    /// Height of the joint at rest.
    rest: f32,
    /// The tip of the toes seen from the joint, at rest as high as the joint is. Zero if nobody can tell.
    tip: Vec3,
    /// The ends of its sole in front and behind, seen from the joint.
    sole: [Vec3; 2],
    /// Of the ground under it, from where the body would be without the jerk of a step.
    ground: f32,
    /// How far it is above the place in the clip. Now, and one tick before.
    lift: [f32; 2],
    /// How far it is put back before a step, in the same two moments.
    shift: [Vec3; 2],
    tilt: [Quat; 2],
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
struct Feet {
    /// What both legs hang on.
    hips: Option<u32>,
    each: [Foot; 2],
    low: f32,
    /// How much of a tick on the ground there is, from 0 in the air to 1.
    stood: f32,
    /// How far the body is above its place in the clip. Now, and one tick before.
    sink: [f32; 2],
}

/// Belongs to an [`Animator3D`].
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub(super) struct Limbs {
    holds: Vec<Hold>,
    feet: Option<Feet>,
}

impl Limbs {
    pub fn is_empty(&self) -> bool {
        self.holds.is_empty() && self.feet.is_none()
    }

    /// The joints that somebody aims with, and how much. A limb that reaches begins at its top.
    pub fn aims(&self) -> impl Iterator<Item = (u32, f32)> + '_ {
        self.holds.iter().filter_map(|hold| Some((hold.limb.map_or(hold.joint?, |limb| limb.top), smooth(hold.share[0]))))
    }

    pub fn is_moving(&self) -> bool {
        let differs = |two: &[f32; 2]| two[0] != two[1];
        self.holds.iter().any(|h| differs(&h.share) || h.turn[0] != h.turn[1] || h.place[0] != h.place[1])
            || self.feet.is_some_and(|feet| {
                differs(&feet.sink) || feet.each.iter().any(|foot| {
                    differs(&foot.lift) || foot.shift[0] != foot.shift[1] || foot.tilt[0] != foot.tilt[1]
                })
            })
    }

    /// `share` is how much of it there is to be.
    pub fn hold(&mut self, bone: &str, aim: Aim, share: f32) {
        let goal = if share.is_finite() { share.clamp(0.0, 1.0) } else { 1.0 };
        let same = |hold: &&mut Hold| {
            hold.bone == bone && std::mem::discriminant(&hold.aim) == std::mem::discriminant(&aim)
        };
        match self.holds.iter_mut().find(same) {
            Some(hold) => (hold.aim, hold.goal) = (aim, goal),
            None => self.holds.push(Hold {
                bone: bone.to_owned(),
                aim,
                goal,
                share: [0.0; 2],
                turn: [Quat::IDENTITY; 2],
                place: [Vec3::ZERO; 2],
                joint: None,
                limb: None,
            }),
        }
    }

    /// The clip has the bone to itself again in a moment.
    pub fn release(&mut self, bone: &str) {
        self.holds.iter_mut().filter(|hold| hold.bone == bone).for_each(|hold| hold.goal = 0.0);
    }

    /// Puts all of it into a pose with the places of its joints. `moved` is room to be used again.
    pub fn apply(&self, rig: &Rig, alpha: f32, (pose, places): (&mut Pose, &mut Vec<Affine3A>), moved: &mut Vec<bool>) {
        if self.is_empty() {
            return;
        }
        let mut body = Body { rig, pose, places, moved };
        let holds = || self.holds.iter().filter_map(|hold| Some((hold, hold.joint? as usize)));
        let between = |two: &[f32; 2]| two[1] + (two[0] - two[1]) * alpha;
        for (hold, joint) in holds().filter(|(hold, _)| !matches!(hold.aim, Aim::Reach(_))) {
            let turn = hold.turn[1].slerp(hold.turn[0], alpha);
            body.turn(joint, Quat::IDENTITY.slerp(turn, smooth(between(&hold.share))));
        }
        if let Some(feet) = &self.feet {
            let was = feet.each.map(|foot| body.places.get(foot.joint as usize).copied().unwrap_or(Affine3A::IDENTITY));
            if let Some(hips) = feet.hips {
                body.shift(hips as usize, Vec3::Y * between(&feet.sink));
            }
            for (foot, was) in feet.each.iter().zip(was) {
                let joint = foot.joint as usize;
                let moved = foot.shift[1].lerp(foot.shift[0], alpha) + Vec3::Y * between(&foot.lift);
                body.reach(&foot.leg, Vec3::from(was.translation) + moved);
                // The shin has taken the foot along.
                let wanted = foot.tilt[1].slerp(foot.tilt[0], alpha) * turn_of(&was);
                body.turn(joint, wanted * body.turn_at(joint).inverse());
            }
        }
        for (hold, joint) in holds().filter(|(hold, _)| matches!(hold.aim, Aim::Reach(_))) {
            let Some(limb) = &hold.limb else { continue };
            let is = body.place_at(joint);
            let goal = hold.place[1].lerp(hold.place[0], alpha);
            body.reach(limb, is.lerp(goal, smooth(between(&hold.share))));
        }
    }
}

/// Slow at both ends, so that nothing jerks.
pub(super) fn smooth(share: f32) -> f32 {
    let share = share.clamp(0.0, 1.0);
    share * share * (3.0 - 2.0 * share)
}

/// A pose together with where its joints are in the space of the model.
struct Body<'a> {
    rig: &'a Rig,
    pose: &'a mut Pose,
    places: &'a mut Vec<Affine3A>,
    moved: &'a mut Vec<bool>,
}

impl Body<'_> {
    fn place_at(&self, joint: usize) -> Vec3 {
        self.places.get(joint).map_or(Vec3::ZERO, |place| place.translation.into())
    }

    fn turn_at(&self, joint: usize) -> Quat {
        self.places.get(joint).map_or(Quat::IDENTITY, turn_of)
    }

    fn above(&self, joint: usize) -> Option<usize> {
        self.rig.joints.get(joint)?.parent.map(|parent| parent as usize)
    }

    fn matrix_above(&self, joint: usize) -> Affine3A {
        self.above(joint).and_then(|parent| self.places.get(parent)).copied().unwrap_or(Affine3A::IDENTITY)
    }

    /// Finds the places of a joint and of all that hangs on it. Joints come after their parents.
    fn place_from(&mut self, joint: usize) {
        let end = self.places.len().min(self.pose.len());
        self.moved.clear();
        self.moved.resize(end, false);
        for at in joint..end {
            if at == joint || self.above(at).is_some_and(|parent| self.moved[parent]) {
                self.moved[at] = true;
                self.places[at] = self.matrix_above(at) * self.pose[at].matrix();
            }
        }
    }

    /// Turns a joint where it is, about the axes of the model.
    fn turn(&mut self, joint: usize, by: Quat) {
        if joint >= self.pose.len() || !by.is_finite() || by == Quat::IDENTITY {
            return;
        }
        let above = turn_of(&self.matrix_above(joint));
        let place = &mut self.pose[joint];
        place.rotation = (above.inverse() * by * above * place.rotation).normalize();
        self.place_from(joint);
    }

    fn shift(&mut self, joint: usize, by: Vec3) {
        let above = self.matrix_above(joint);
        if joint >= self.pose.len() || by == Vec3::ZERO || above.matrix3.determinant().abs() < 1e-12 {
            return;
        }
        self.pose[joint].translation += above.inverse().transform_vector3(by);
        self.place_from(joint);
    }

    /// Bends a limb at its middle and turns it at its top, until its end is at `goal` or as near as it gets. What lies between
    /// these joints goes along.
    fn reach(&mut self, limb: &Bends, goal: Vec3) {
        let [top, middle, end] = [limb.top, limb.middle, limb.end].map(|joint| joint as usize);
        let axis = limb.about;
        let [a, b, c] = [top, middle, end].map(|joint| self.place_at(joint));
        let (upper, lower) = (b - a, c - b);
        let (long, short) = (upper.length(), lower.length());
        // Never quite straight, or the knee would snap.
        let (nearest, farthest) = ((long - short).abs() * 1.001 + 1e-5, (long + short) * 0.9995);
        // A joint that nearly lies on the one above it, such as those that only twist, can't bend a limb.
        let bends = nearest < farthest;
        if !goal.is_finite() || !bends || goal.distance_squared(c) < 1e-12 {
            return;
        }
        let far = (goal - a).length().clamp(nearest, farthest);
        let wanted = ((far * far - long * long - short * short) / (2.0 * long * short)).clamp(-1.0, 1.0).acos();
        let is = upper.angle_between(lower);
        let across = upper.cross(lower);
        let about = if is > 0.02 { across.normalize_or(axis) } else { axis };
        self.turn(middle, Quat::from_axis_angle(about, wanted - is));
        let (from, to) = (self.place_at(end) - a, goal - a);
        if let (Some(from), Some(to)) = (from.try_normalize(), to.try_normalize()) {
            self.turn(top, Quat::from_rotation_arc(from, to));
        }
    }
}

/// Brings the end of a limb this much higher, and leaves it turned as it was. A limb that points to the side is turned at its
/// top, as one that is stretched out would snap at the middle. One that points down bends.
pub(super) fn lift(rig: &Rig, (pose, places): (&mut Pose, &mut Vec<Affine3A>), moved: &mut Vec<bool>, limb: &Bends, by: f32) {
    let mut body = Body { rig, pose, places, moved };
    let [top, middle, end] = [limb.top, limb.middle, limb.end].map(|joint| joint as usize);
    let turn = body.turn_at(end);
    let [top, middle, from] = [top, middle, end].map(|joint| body.place_at(joint));
    let out = (from - top).with_y(0.0);
    let (up, flat, far) = (from.y + by - top.y, out.length(), from.distance(top));
    let bent = flat.hypot(up);
    let reach = bent + (far - bent) * smooth((flat / far.max(1.0e-6) - 0.3) / 0.4);
    let goal = top + out.normalize_or_zero() * (reach * reach - up * up).max(0.0).sqrt() + Vec3::Y * up;
    // An elbow bends to the back, and one of an arm that points to the side goes up.
    let along = (middle - top).normalize_or(Vec3::NEG_Y);
    let about = limb.about.reject_from_normalized(along).normalize_or(along.cross(Vec3::NEG_Y));
    body.reach(&Bends { about, ..*limb }, goal);
    body.turn(end, turn * body.turn_at(end).inverse());
}

/// Holds both feet at places in the space of the model, each as much as it says and turned like that. The hips go down as far as
/// the legs need for it.
pub(super) fn plant(
    rig: &Rig,
    (pose, places): (&mut Pose, &mut Vec<Affine3A>),
    moved: &mut Vec<bool>,
    hips: usize,
    feet: [(Bends, Vec3, Quat, f32); 2],
) {
    let mut body = Body { rig, pose, places, moved };
    let goals = feet.map(|(leg, at, _, share)| body.place_at(leg.end as usize).lerp(at, share));
    let room = feet.iter().zip(goals).filter_map(|((leg, ..), goal)| {
        room_for(body.places, leg, goal - body.place_at(leg.end as usize))
    });
    let low = room.fold(0.0, f32::min);
    body.shift(hips, Vec3::Y * low);
    for ((leg, _, turn, share), goal) in feet.into_iter().zip(goals) {
        let foot = leg.end as usize;
        let was = body.turn_at(foot);
        body.reach(&leg, goal);
        // The shin has taken the foot along.
        body.turn(foot, was.slerp(turn, share) * body.turn_at(foot).inverse());
    }
}

/// Turns a joint where it is, about the axes of the model, in a pose without the places of its joints.
pub(super) fn turn_joint(rig: &Rig, pose: &mut Pose, joint: usize, by: Quat) {
    if joint >= pose.len() || !by.is_finite() || by == Quat::IDENTITY {
        return;
    }
    let above = |joint: usize| rig.joints[joint].parent.map(|parent| parent as usize);
    let path = std::iter::successors(above(joint), |joint| above(*joint));
    let above = turn_of(&path.fold(Affine3A::IDENTITY, |all, joint| pose[joint].matrix() * all));
    let own = &mut pose[joint].rotation;
    *own = (above.inverse() * by * above * *own).normalize();
}

/// Works out the limbs of an entity after physics.
fn settle(world: &mut World, id: EntityId, wants_feet: bool, dt: f32) {
    let Some(found) = settled(world, id, wants_feet, dt) else { return };
    // Asking for the animator to change it counts as a change.
    if world.get::<Animator3D>(id).is_some_and(|animator| *animator.limbs() != found) {
        if let Some(animator) = world.get_mut::<Animator3D>(id) {
            *animator.limbs_mut() = found;
        }
        // They took the pose from before.
        for child in world.children_of(id).map(<[_]>::to_vec).unwrap_or_default() {
            if world.get::<BoneAttachment3D>(child).is_some() {
                attach_to_bone(world, child);
            }
        }
    }
}

fn settled(world: &World, id: EntityId, wants_feet: bool, dt: f32) -> Option<Limbs> {
    let animator = world.get::<Animator3D>(id)?;
    let (rigs, asset) = (world.resources.get::<Rigs3D>()?, &world.get::<Mesh3D>(id)?.asset);
    let (rig, anatomy) = (rigs.get(asset)?, rigs.anatomy(asset)?);
    let matrix = Affine3A::from(world.world_matrix(id)?);
    if matrix.matrix3.determinant().abs() < 1e-12 {
        return None;
    }
    let mut limbs = animator.limbs().clone();
    let mut made = Poses::default();
    animator.sways(rig, 1.0, &mut made);
    let places = made.places;
    let inverse = matrix.inverse();
    limbs.holds.iter_mut().for_each(|hold| hold.go_on((rig, anatomy), &places, &inverse, dt));
    limbs.holds.retain(|hold| hold.goal > 0.0 || hold.share != [0.0; 2]);
    let component = world.get::<FootPlacement3D>(id).filter(|_| wants_feet);
    limbs.feet = Ground::under(world, id, component, matrix, inverse).feet((rig, anatomy), &places, limbs.feet, dt);
    Some(limbs)
}

impl Hold {
    fn go_on(&mut self, (rig, anatomy): (&Rig, &Anatomy), places: &[Affine3A], inverse: &Affine3A, dt: f32) {
        self.joint = match self.joint {
            Some(joint) if rig.joints.get(joint as usize).is_some_and(|joint| joint.name == self.bone) => Some(joint),
            _ => rig.joints.iter().position(|joint| joint.name == self.bone).map(|joint| joint as u32),
        };
        if matches!(self.aim, Aim::Reach(_)) {
            self.limb = self.joint.and_then(|joint| Bends::of(rig, anatomy, joint as usize));
        }
        let begins = self.share == [0.0; 2];
        (self.share[1], self.turn[1], self.place[1]) = (self.share[0], self.turn[0], self.place[0]);
        let step = dt / EASE;
        self.share[0] += (self.goal - self.share[0]).clamp(-step, step);
        match self.aim {
            Aim::Turn(turn) => self.turn[0] = if turn.is_finite() { turn.normalize() } else { Quat::IDENTITY },
            Aim::Reach(place) => self.place[0] = inverse.transform_point3(place),
            Aim::Look(place) => {
                let from = self.joint.and_then(|joint| places.get(joint as usize));
                let from = from.map_or(Vec3::ZERO, |place| place.translation.into());
                let goal = looking(inverse.transform_point3(place) - from, anatomy.front);
                self.turn[0] = if begins { goal } else { self.turn[0].rotate_towards(goal, LOOK_SPEED * dt) };
            }
        }
        if begins {
            (self.turn[1], self.place[1]) = (self.turn[0], self.place[0]);
        }
    }
}

/// How something that looks along `front` is turned to look along `way`, without leaning to a side.
fn looking(way: Vec3, front: Vec3) -> Quat {
    let faces = Quat::from_rotation_y(f32::atan2(-front.x, -front.z));
    let Some(way) = (faces.inverse() * way).try_normalize() else { return Quat::IDENTITY };
    let side = f32::atan2(-way.x, -way.z);
    if side.abs() > LOOK_LOST {
        return Quat::IDENTITY;
    }
    let up = way.y.clamp(-1.0, 1.0).asin();
    let turn = Quat::from_rotation_y(side.clamp(-LOOK_SIDE, LOOK_SIDE)) * Quat::from_rotation_x(up.clamp(-LOOK_UP, LOOK_UP));
    faces * turn * faces.inverse()
}

/// What an entity with feet stands on.
struct Ground<'a> {
    component: Option<&'a FootPlacement3D>,
    physics: Option<&'a Physics3D>,
    filter: Filter,
    matrix: Affine3A,
    inverse: Affine3A,
    /// Whether it stands, as far as anybody knows.
    stands: bool,
    /// How far the body would be above its place if it took a step without a jerk, in metres.
    lag: f32,
}

impl<'a> Ground<'a> {
    fn under(
        world: &'a World,
        id: EntityId,
        component: Option<&'a FootPlacement3D>,
        matrix: Affine3A,
        inverse: Affine3A,
    ) -> Self {
        let physics = world.resources.get::<Physics3D>();
        let (mut next, mut own, mut state) = (Some(id), None, None);
        while let Some((id, entity)) = next.and_then(|id| Some((id, world.entity(id)?))) {
            if entity.get::<CharacterBody3D>().is_some() {
                (own, state) = (Some(id), physics.and_then(|physics| physics.character(id)));
                break;
            }
            let is_solid = entity.get::<Collider3D>().is_some() || entity.get::<RigidBody3D>().is_some();
            own = own.or(is_solid.then_some(id));
            next = entity.parent();
        }
        let mask = component.map_or(0, |component| component.layer);
        let filter = Filter { mask, exclude: Some(own.unwrap_or(id)), sensors: false };
        // Lying or hanging, it has no ground below its feet that a clip knows of.
        let is_upright = matrix.transform_vector3(Vec3::Y).normalize_or_zero().y > 0.9;
        let stands = component.is_some() && is_upright && state.is_none_or(|state| state.on_floor);
        Self { component, physics, filter, matrix, inverse, stands, lag: state.map_or(0.0, |state| state.step_lag) }
    }

    /// The height of the ground at a place, from the entity's own, and how it lies.
    fn at(&self, place: Vec3) -> Option<(f32, Vec3)> {
        let reach = self.component?.max_offset.clamp(0.0, 10.0);
        let from = Vec3::new(place.x, self.matrix.translation.y + reach, place.z);
        let hit = self.physics?.raycast(from, Vec3::NEG_Y, reach * 2.0, self.filter)?;
        // A ray that begins inside of something says nothing about its top.
        (hit.normal.y > 0.5 && hit.distance > 0.0).then(|| (reach - hit.distance, hit.normal))
    }

    /// What a foot does about an edge before it: how far it goes back, or how high it goes up. `heel` is below the ankle and
    /// `tip` below the toes, `height` and `normal` are those of the ground at the heel. `None` where nothing is in its way.
    fn before_an_edge(&self, heel: Vec3, tip: Vec3, (height, normal): (f32, Vec3), swings: bool) -> Option<Edge> {
        let slope = |to: Vec3| height - ((to.x - heel.x) * normal.x + (to.z - heel.z) * normal.z) / normal.y;
        let over = |to: Vec3| self.at(to).map(|found| found.0).filter(|over| *over > slope(to) + EDGE);
        let up = over(tip)?;
        // The edge is between the two. Six looks find it to within some millimetres.
        let (mut free, mut inside) = (0.0, 1.0);
        for _ in 0..6 {
            let middle = (free + inside) * 0.5;
            if over(heel.lerp(tip, middle)).is_some() { inside = middle } else { free = middle }
        }
        let back = (heel - tip).with_y(0.0) * (1.0 - free + FREE);
        // Behind it there may be the edge of its own step.
        let has_room = || self.at(heel + back).is_some_and(|found| (found.0 - slope(heel + back)).abs() < EDGE);
        Some(if !swings && 1.0 - free <= MOST_BACK && has_room() { Edge::Back(back) } else { Edge::Up(up) })
    }

    fn feet(&self, (rig, anatomy): (&Rig, &Anatomy), places: &[Affine3A], was: Option<Feet>, dt: f32) -> Option<Feet> {
        let mut feet = match (self.component, was) {
            (Some(component), was) => {
                let names = [(component.left.as_str(), Side::Left), (component.right.as_str(), Side::Right)];
                let is = |foot: &Foot, (name, side)| joint_of_foot(rig, anatomy, name, side) == Some(foot.joint as usize);
                match was.filter(|was| was.each.iter().zip(names).all(|(foot, named)| is(foot, named))) {
                    Some(was) => was,
                    None => Feet::of(rig, anatomy, names)?,
                }
            }
            (None, was) => was?,
        };
        let is_new = was.is_none_or(|was| was.each.map(|foot| foot.joint) != feet.each.map(|foot| foot.joint));
        let speed = self.component.map_or(15.0, |component| component.speed);
        let near = if is_new || !speed.is_finite() { 1.0 } else { 1.0 - (-speed.max(0.0) * dt).exp() };
        let tilt = self.component.map_or(0.0, |component| component.slope_weight.clamp(0.0, 1.0));
        // Metres in the units of the model.
        let up = self.inverse.transform_vector3(Vec3::Y).y;
        let mut lowest: Option<f32> = None;
        let step = dt / LANDS;
        feet.stood = if is_new { f32::from(self.stands) } else { (feet.stood + if self.stands { step } else { -step }).clamp(0.0, 1.0) };
        let stood = smooth(feet.stood);
        for foot in &mut feet.each {
            let joint = foot.joint as usize;
            let is = Vec3::from(places.get(joint)?.translation);
            let heel = self.matrix.transform_point3(is);
            let found = if self.stands { self.at(heel) } else { None };
            let lifted = ((is.y - foot.rest) / (IN_THE_AIR * up.abs()).max(1e-6)).clamp(0.0, 1.0);
            let (mut goal, mut back, mut lies) = (0.0, Vec3::ZERO, Quat::IDENTITY);
            if let Some((height, normal)) = found {
                goal = height;
                let tip = self.matrix.transform_point3(places.get(joint)?.transform_point3(foot.tip));
                let edge = if foot.tip == Vec3::ZERO {
                    None
                } else {
                    self.before_an_edge(heel, tip, (height, normal), lifted > SWINGS)
                };
                match edge {
                    // Most of it over a step, it stands on the edge.
                    Some(Edge::Up(over)) => goal = over,
                    edge => {
                        if let Some(Edge::Back(way)) = edge {
                            back = self.inverse.transform_vector3(way);
                        }
                        let normal = self.inverse.transform_vector3(normal).normalize_or(Vec3::Y);
                        lies = Quat::from_rotation_arc(Vec3::Y, normal);
                        lies = Quat::IDENTITY.rotate_towards(lies, MOST_TILT);
                    }
                }
                goal -= self.lag;
                let room = if back == Vec3::ZERO { None } else { room_for(places, &foot.leg, back) };
                // A leg that stands further back needs the hip lower.
                let low = goal + room.map_or(0.0, |room| (room / up).min(0.0));
                lowest = Some(lowest.map_or(low, |other| other.min(low)));
            }
            lies = Quat::IDENTITY.slerp(lies, tilt * (1.0 - lifted));
            foot.ground += (goal * up - foot.ground) * near;
            // A clip that is from somebody with shorter feet has these in the ground, for one that stands on its toes.
            let place = places.get(joint)?;
            let deep = foot.sole.iter().map(|end| -place.transform_point3(*end).y).fold(0.0, f32::max) * stood;
            foot.lift = [foot.ground + self.lag * up + deep, foot.lift[0]];
            foot.shift = [foot.shift[0].lerp(back, near), foot.shift[0]];
            foot.tilt = [foot.tilt[0].slerp(lies, near).normalize(), foot.tilt[0]];
        }
        feet.low += (lowest.unwrap_or(0.0) * up - feet.low) * near;
        feet.sink = [feet.low + self.lag * up, feet.sink[0]];
        if is_new {
            feet.sink[1] = feet.sink[0];
            for foot in &mut feet.each {
                (foot.lift[1], foot.shift[1], foot.tilt[1]) = (foot.lift[0], foot.shift[0], foot.tilt[0]);
            }
        }
        feet.calm(1e-4 * up.abs());
        let is_level =
            |foot: &Foot| foot.lift == [0.0; 2] && foot.shift == [Vec3::ZERO; 2] && foot.tilt == [Quat::IDENTITY; 2];
        let is_over = self.component.is_none() && feet.sink == [0.0; 2] && feet.each.iter().all(is_level);
        (!is_over).then_some(feet)
    }
}

/// How far the top of a leg can go up, or has to go down if it is negative, for the foot to come to a place `by` beside the one
/// in the clip.
fn room_for(places: &[Affine3A], leg: &Bends, by: Vec3) -> Option<f32> {
    let place = |joint: u32| Some(Vec3::from(places.get(joint as usize)?.translation));
    let (top, knee, ankle) = (place(leg.top)?, place(leg.middle)?, place(leg.end)?);
    let long = (top.distance(knee) + knee.distance(ankle)) * 0.9995;
    let goal = ankle + by;
    let across = (goal - top).with_y(0.0).length_squared();
    Some(goal.y + (long * long - across).max(0.0).sqrt() - top.y)
}

/// What a foot does about an edge before it, in the world.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Edge {
    /// It stands this much further back.
    Back(Vec3),
    /// It stands on it, this high.
    Up(f32),
}

/// The feet of a model, for the sounds of its steps.
pub(super) struct Soles {
    asset: AssetPath,
    feet: Feet,
}

/// `None` for a model without two feet, and until its file is read.
pub(super) fn soles(world: &World, id: EntityId) -> Option<Soles> {
    let asset = &world.get::<Mesh3D>(id)?.asset;
    let rigs = world.resources.get::<Rigs3D>()?;
    let (rig, anatomy) = (rigs.get(asset)?, rigs.anatomy(asset)?);
    let none = String::new();
    let names = world.get::<FootPlacement3D>(id).map_or([&none, &none], |feet| [&feet.left, &feet.right]);
    let feet = Feet::of(rig, anatomy, [(names[0].as_str(), Side::Left), (names[1].as_str(), Side::Right)])?;
    Some(Soles { asset: asset.clone(), feet })
}

impl Soles {
    /// Where each ankle is in the world as the clips have it, and how many metres above its height at rest. `None` once the
    /// model is another one.
    pub fn now(&self, world: &World, id: EntityId) -> Option<[(Vec3, f32); 2]> {
        let mesh = world.get::<Mesh3D>(id).filter(|mesh| mesh.asset == self.asset)?;
        let rig = world.resources.get::<Rigs3D>()?.get(&mesh.asset)?;
        let matrix = Affine3A::from(world.world_matrix(id)?);
        let mut made = Poses::default();
        let wanted = rig.carriers_of(self.feet.each.map(|foot| foot.joint as usize));
        world.get::<Animator3D>(id)?.clips_some(rig, 1.0, &mut made, |joint| wanted[joint]);
        let places = rig.joints_of(&made.pose);
        // Metres that a unit of the model is high.
        let up = matrix.transform_vector3(Vec3::Y).length();
        let [left, right] = self.feet.each.map(|foot| {
            let is = places.get(foot.joint as usize)?.translation;
            Some((matrix.transform_point3a(is).into(), (is.y - foot.rest) * up))
        });
        Some([left?, right?])
    }
}

impl Feet {
    /// `None` for a model that has no two legs, or whose feet nobody can tell.
    fn of(rig: &Rig, anatomy: &Anatomy, names: [(&str, Side); 2]) -> Option<Self> {
        let rest = rig.joints_of(&rig.rest());
        let above = |joint: usize| rig.joints[joint].parent.map(|parent| parent as usize);
        let find = |(name, side): (&str, Side)| {
            let joint = joint_of_foot(rig, anatomy, name, side)?;
            // One with a name of its own is on a leg as well.
            let leg = Bends { about: anatomy.left(), ..Bends::of(rig, anatomy, joint)? };
            let (high, [tip, heel]) = (rest[joint].translation.y, ends_of(rig, &rest, joint));
            let there = rest[joint].matrix3.determinant().abs() > 1e-12;
            let seen = |way: Vec3| if there { rest[joint].inverse().transform_vector3(way) } else { Vec3::ZERO };
            Some(Foot {
                joint: joint as u32,
                leg,
                rest: high,
                tip: seen(tip),
                // The ground of a model is at 0. One whose feet end above it has nothing below its joints to go by.
                sole: [tip, heel].map(|end| seen(end + Vec3::NEG_Y * high.max(0.0))),
                ground: 0.0,
                lift: [0.0; 2],
                shift: [Vec3::ZERO; 2],
                tilt: [Quat::IDENTITY; 2],
            })
        };
        let each = [find(names[0])?, find(names[1])?];
        let path = |foot: Foot| std::iter::successors(above(foot.joint as usize), |joint| above(*joint));
        let hips = path(each[0]).find(|joint| path(each[1]).any(|other| other == *joint));
        Some(Self { hips: hips.map(|joint| joint as u32), each, low: 0.0, stood: 0.0, sink: [0.0; 2] })
    }

    /// What nobody could see is made to rest, so that nothing has to be drawn anew for a figure that stands.
    fn calm(&mut self, least: f32) {
        let rest = |two: &mut [f32; 2]| {
            if two[0].abs() < least {
                two[0] = 0.0;
            } else if (two[0] - two[1]).abs() < least * 0.1 {
                two[0] = two[1];
            }
        };
        rest(&mut self.sink);
        for foot in &mut self.each {
            rest(&mut foot.lift);
            if foot.shift[0].length() < least {
                foot.shift[0] = Vec3::ZERO;
            } else if foot.shift[0].distance(foot.shift[1]) < least * 0.1 {
                foot.shift[0] = foot.shift[1];
            }
            let is_near = |other: Quat| foot.tilt[0].dot(other).abs() > 1.0 - 1e-7;
            if is_near(Quat::IDENTITY) {
                foot.tilt[0] = Quat::IDENTITY;
            } else if is_near(foot.tilt[1]) {
                foot.tilt[0] = foot.tilt[1];
            }
        }
    }
}

/// The ankle of a side, by the name that is asked for or else by what is known of the body.
fn joint_of_foot(rig: &Rig, anatomy: &Anatomy, name: &str, side: Side) -> Option<usize> {
    if name.is_empty() {
        // Hind legs alone on a step would tilt the whole animal.
        return anatomy.joint(Role::Foot(side)).filter(|_| !anatomy.four_legs);
    }
    rig.joints.iter().position(|joint| joint.name == name)
}

/// The ways from the joint of a foot to the tip of its toes and to the back of its heel, along the ground. What is drawn with the
/// foot says where they are, also in a model whose feet have no toes to move. Without that the joint of the toes does, which lies
/// where they begin.
fn ends_of(rig: &Rig, rest: &[Affine3A], foot: usize) -> [Vec3; 2] {
    let is_of = |mut joint: usize| loop {
        if joint == foot {
            return true;
        }
        match rig.joints[joint].parent {
            Some(parent) => joint = parent as usize,
            None => return false,
        }
    };
    let ankle = Vec3::from(rest[foot].translation);
    let mut corners = vec![];
    for bone in rig.bones.iter().filter(|bone| bone.low.cmple(bone.high).all() && is_of(bone.joint as usize)) {
        let place = rest[bone.joint as usize] * bone.bind;
        corners.extend((0..8).map(|corner| {
            let at = Vec3::select(BVec3::from_array([1, 2, 4].map(|bit| corner & bit != 0)), bone.high, bone.low);
            (place.transform_point3(at) - ankle).with_y(0.0)
        }));
    }
    if corners.is_empty() {
        let toes = rig.joints.iter().position(|joint| joint.parent == Some(foot as u32));
        // They go on for about half of the way that it is to where they begin.
        [toes.map_or(Vec3::ZERO, |toes| (Vec3::from(rest[toes].translation) - ankle).with_y(0.0) * 1.5), Vec3::ZERO]
    } else {
        let front = (corners.iter().sum::<Vec3>() / corners.len() as f32).normalize_or(Vec3::NEG_Z);
        let along = || corners.iter().map(|corner| corner.dot(front));
        [front * along().fold(0.0, f32::max), front * along().fold(0.0, f32::min)]
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;
    use crate::components3d::provide_rig;
    use crate::render3d::nanite::mesh3d::rig::{Joint, Placement};
    use crate::scene::{Spatial, Transform3D};

    /// Two legs of 0.4 + 0.4 m under hips at 0.9 m, with slightly bent knees, an arm and a head, below a root in centimetres.
    fn rig() -> Arc<Rig> {
        let root = Placement { scale: Vec3::splat(0.01), ..Placement::IDENTITY };
        let mut joints = vec![Joint { name: "Armature".into(), parent: None, rest: root }];
        let mut add = |name: &str, parent: u32, (x, y, z): (f32, f32, f32)| {
            let rest = Placement { translation: Vec3::new(x, y, z) * 100.0, ..Placement::IDENTITY };
            joints.push(Joint { name: name.into(), parent: Some(parent), rest });
            joints.len() as u32 - 1
        };
        let hips = add("mixamorig:Hips", 0, (0.0, 0.9, 0.0));
        for (side, x) in [("Left", -0.1), ("Right", 0.1)] {
            let leg = add(&format!("mixamorig:{side}UpLeg"), hips, (x, 0.0, 0.0));
            let shin = add(&format!("mixamorig:{side}Leg"), leg, (0.0, -0.4, -0.02));
            let foot = add(&format!("mixamorig:{side}Foot"), shin, (0.0, -0.4, 0.02));
            add(&format!("mixamorig:{side}ToeBase"), foot, (0.0, -0.08, -0.15));
        }
        let arm = add("mixamorig:RightArm", hips, (0.2, 0.5, 0.0));
        let forearm = add("mixamorig:RightForeArm", arm, (0.0, -0.3, 0.02));
        add("mixamorig:RightHand", forearm, (0.0, -0.3, -0.02));
        add("mixamorig:Head", hips, (0.0, 0.7, 0.0));
        Arc::new(Rig { joints, ..Default::default() })
    }

    /// A figure at the origin, and boxes as its ground, each by its middle and size.
    fn world(ground: &[(Vec3, Vec3, Quat)]) -> (World, EntityId) {
        let mut world = World::new();
        for (at, size, rotation) in ground {
            let id = world.spawn("ground");
            world.set_spatial(id, Spatial::D3(Transform3D { rotation: *rotation, ..Transform3D::at(*at) }));
            world.add(id, Collider3D { size: *size, ..Default::default() });
        }
        let hero = world.spawn("Hero");
        world.set_spatial(hero, Spatial::D3(Transform3D::default()));
        let asset = AssetPath::new("hero.glb");
        world.add(hero, Mesh3D { asset: asset.clone(), ..Default::default() });
        world.add(hero, Animator3D::default());
        world.add(hero, FootPlacement3D::default());
        provide_rig(&mut world, &asset, Some(&rig()));
        (world, hero)
    }

    fn go_on(world: &mut World, ticks: usize) {
        (0..ticks).for_each(|_| world.fixed_update(1.0 / 60.0));
    }

    fn bone(world: &World, id: EntityId, name: &str) -> (Vec3, Quat) {
        let (rig, mut made) = (rig(), Poses::default());
        world.get::<Animator3D>(id).unwrap().pose(&rig, 1.0, &mut made);
        let joint = rig.joints.iter().position(|joint| joint.name == format!("mixamorig:{name}")).unwrap();
        let places = rig.joints_of(&made.pose);
        assert!(made.places == places, "the places go along with the pose");
        let place = places[joint];
        (place.translation.into(), turn_of(&place))
    }

    #[test]
    fn a_limb_with_a_joint_on_top_of_another_stays_as_it_is() {
        for (short, bends) in [(0.4, true), (0.01, true), (2e-4, false), (2e-6, false), (0.0, false)] {
            let mut rig = Rig::clone(&rig());
            let foot = rig.joints.iter().position(|joint| joint.name == "mixamorig:LeftFoot").unwrap();
            rig.joints[foot].rest.translation = Vec3::new(0.0, -short * 100.0, 0.0);
            let mut pose: Pose = rig.joints.iter().map(|joint| joint.rest).collect();
            let mut places = rig.joints_of(&pose);
            let before = places.clone();
            let mut body = Body { rig: &rig, pose: &mut pose, places: &mut places, moved: &mut vec![] };
            let goal = body.place_at(foot) + Vec3::new(0.05, 0.05, 0.0);
            let [top, middle, end] = [foot - 2, foot - 1, foot].map(|joint| joint as u32);
            let limb = Bends { top, middle, end, about: Vec3::X };
            body.reach(&limb, goal);
            assert!(places.iter().all(|place| place.is_finite()), "{short}");
            assert_eq!(places != before, bends, "{short}");
        }
    }

    /// glTF says that models look along +Z, and many do.
    #[test]
    fn a_model_looks_and_bends_to_its_own_front() {
        let mut rig = Rig::clone(&rig());
        rig.joints[0].rest.rotation = Quat::from_rotation_y(std::f32::consts::PI);
        // Straight legs, so that the pose doesn't say where the knee goes.
        rig.joints.iter_mut().filter(|joint| joint.name.contains("Leg") || joint.name.contains("Foot")).for_each(|joint| {
            joint.rest.translation.z = 0.0;
        });
        let anatomy = Anatomy::of(&rig);
        assert!(anatomy.front.distance(Vec3::Z) < 1e-4, "{}", anatomy.front);
        assert!(looking(Vec3::Z * 3.0, anatomy.front).angle_between(Quat::IDENTITY) < 1e-3, "it looks there already");
        for way in [Vec3::new(1.0, 0.2, 1.0), Vec3::new(-0.7, -0.3, 1.0)] {
            assert!((looking(way, anatomy.front) * Vec3::Z).angle_between(way) < 1e-3, "{way}");
        }
        let foot = rig.joints.iter().position(|joint| joint.name == "mixamorig:LeftFoot").unwrap();
        let mut pose = rig.rest();
        let mut places = rig.joints_of(&pose);
        let mut body = Body { rig: &rig, pose: &mut pose, places: &mut places, moved: &mut vec![] };
        let goal = body.place_at(foot) + Vec3::Y * 0.2;
        body.reach(&Bends::of(&rig, &anatomy, foot).unwrap(), goal);
        assert!(body.place_at(foot).distance(goal) < 1e-3 && body.place_at(foot - 1).z > 0.1, "{}", body.place_at(foot - 1));
    }

    #[test]
    fn a_thigh_of_two_bones_stays_straight() {
        let joint = |(at, (name, y)): (usize, (&str, f32))| Joint {
            name: name.into(),
            parent: at.checked_sub(1).map(|above| above as u32),
            rest: Placement { translation: Vec3::Y * y, ..Placement::IDENTITY },
        };
        let names = [("DEF-spine", 0.9), ("DEF-thigh.L", 0.0), ("DEF-thigh.L.001", -0.2), ("DEF-shin.L", -0.2), ("DEF-shin.L.001", -0.2), ("DEF-foot.L", -0.2)];
        let rig = Rig { joints: names.into_iter().enumerate().map(joint).collect(), ..Default::default() };
        let anatomy = Anatomy::of(&rig);
        assert_eq!(anatomy.above(&rig, 5), Some([1, 3]));
        let mut pose = rig.rest();
        let mut places = rig.joints_of(&pose);
        let mut body = Body { rig: &rig, pose: &mut pose, places: &mut places, moved: &mut vec![] };
        body.reach(&Bends::of(&rig, &anatomy, 5).unwrap(), Vec3::Y * 0.4);
        assert!(body.place_at(5).distance(Vec3::Y * 0.4) < 1e-3, "{}", body.place_at(5));
        for (top, half, end) in [(1, 2, 3), (3, 4, 5)] {
            let [top, half, end] = [top, half, end].map(|at| body.place_at(at));
            assert!(half.distance((top + end) * 0.5) < 1e-4, "{top} {half} {end}");
        }
    }

    #[test]
    fn each_foot_stands_on_its_own_step() {
        // The right one has a step of 0.2 m under it, the left one is on the ground.
        let ground = [
            (Vec3::new(0.0, -0.5, 0.0), Vec3::new(4.0, 1.0, 4.0), Quat::IDENTITY),
            (Vec3::new(1.0, 0.1, 0.0), Vec3::new(2.0, 0.2, 4.0), Quat::IDENTITY),
        ];
        let (mut world, hero) = world(&ground);
        go_on(&mut world, 60);
        let (left, right) = (bone(&world, hero, "LeftFoot").0, bone(&world, hero, "RightFoot").0);
        assert!((left.y - 0.1).abs() < 2e-3 && (right.y - 0.3).abs() < 2e-3, "{left} {right}");
        assert!(left.x < -0.09 && right.x > 0.09 && right.z.abs() < 0.01, "{left} {right}");
        let knee = bone(&world, hero, "RightLeg").0;
        assert!(knee.z < -0.1, "it bends forwards: {knee}");
        assert!((bone(&world, hero, "Hips").0.y - 0.9).abs() < 1e-3);
        // Nothing has to be drawn anew once it stands.
        assert!(!world.get::<Animator3D>(hero).unwrap().limbs().is_moving());

        // The entity stands on the step now, so its body has to go down for the left foot.
        world.entity_mut(hero).unwrap().transform3d_mut().unwrap().position.y = 0.2;
        go_on(&mut world, 60);
        let (left, right) = (bone(&world, hero, "LeftFoot").0, bone(&world, hero, "RightFoot").0);
        assert!((left.y + 0.1).abs() < 2e-3 && (right.y - 0.1).abs() < 2e-3, "{left} {right}");
        assert!((bone(&world, hero, "Hips").0.y - 0.7).abs() < 2e-3);

        // Without the component the clip has its feet back, and nothing is left of it.
        let component = world.entity(hero).unwrap().component_infos().last().unwrap().id;
        world.remove(component);
        go_on(&mut world, 120);
        assert!(world.get::<Animator3D>(hero).unwrap().limbs().is_empty());
        assert!((bone(&world, hero, "LeftFoot").0.y - 0.1).abs() < 1e-4);
    }

    /// A step of 0.2 m whose edge is at `edge` metres before the ankles.
    fn at_a_step(edge: f32) -> (World, EntityId) {
        let ground = [
            (Vec3::new(0.0, -0.5, 0.0), Vec3::new(4.0, 1.0, 4.0), Quat::IDENTITY),
            (Vec3::new(0.0, 0.1, -edge - 1.0), Vec3::new(4.0, 0.2, 2.0), Quat::IDENTITY),
        ];
        let (mut world, hero) = world(&ground);
        go_on(&mut world, 60);
        (world, hero)
    }

    #[test]
    fn toes_never_stick_into_the_next_step() {
        // The toes begin at 0.15 m and end at 0.225 m.
        for side in ["LeftFoot", "RightFoot"] {
            for edge in [0.3, 0.23] {
                let (world, hero) = at_a_step(edge);
                let at = bone(&world, hero, side).0;
                assert!((at.y - 0.1).abs() < 2e-3 && at.z.abs() < 2e-3, "{edge} m is far enough: {at}");
            }
            for edge in [0.2, 0.15, 0.1] {
                let (world, hero) = at_a_step(edge);
                let at = bone(&world, hero, side).0;
                assert!((at.y - 0.1).abs() < 2e-3, "{edge}: {at}");
                assert!((0.0..0.025).contains(&(edge + at.z - 0.225)), "{edge}: the toes are just before it, {at}");
                assert!(!world.get::<Animator3D>(hero).unwrap().limbs().is_moving());
            }
            let (world, hero) = at_a_step(0.05);
            let at = bone(&world, hero, side).0;
            assert!((at.y - 0.3).abs() < 2e-3 && at.z.abs() < 2e-3, "most of it is over the step: {at}");
        }
    }

    #[test]
    fn a_foot_without_toes_to_move_ends_where_it_is_drawn() {
        use crate::render3d::nanite::mesh3d::rig::Bone;
        let mut rig = Rig::clone(&rig());
        let rest = rig.joints_of(&rig.rest());
        let foot = rig.joints.iter().position(|joint| joint.name == "mixamorig:LeftFoot").unwrap();
        let tip = |rig: &Rig| ends_of(rig, &rest, foot)[0];
        assert!(tip(&rig).distance(Vec3::NEG_Z * 0.225) < 1e-5, "{}", tip(&rig));
        rig.joints.iter_mut().for_each(|joint| joint.name = joint.name.replace("ToeBase", "Buckle"));
        let bind = rest[foot].inverse();
        let bone = Bone { joint: foot as u32, bind, low: Vec3::new(-0.15, 0.0, -0.18), high: Vec3::new(-0.05, 0.1, 0.09) };
        rig.bones.push(bone);
        assert!(tip(&rig).distance(Vec3::NEG_Z * 0.18) < 1e-5, "{}", tip(&rig));
    }

    #[test]
    fn feet_lie_flat_on_a_slope() {
        let slope = Quat::from_rotation_z(0.35);
        let (mut world, hero) = world(&[(slope * Vec3::NEG_Y * 0.5, Vec3::new(6.0, 1.0, 6.0), slope)]);
        go_on(&mut world, 60);
        for side in ["LeftFoot", "RightFoot"] {
            let (at, turn) = bone(&world, hero, side);
            assert!(turn.angle_between(slope) < 0.01, "{side}: {turn}");
            assert!((at.y - 0.1 - at.x * 0.35f32.tan()).abs() < 5e-3, "{side}: {at}");
        }
    }

    #[test]
    fn a_hand_reaches_and_a_head_looks() {
        let (mut world, hero) = world(&[]);
        let place = Vec3::new(0.3, 1.5, -0.3);
        world.entity_mut(hero).unwrap().transform3d_mut().unwrap().position = Vec3::X * 5.0;
        let animator = world.get_mut::<Animator3D>(hero).unwrap();
        animator.ik_to("mixamorig:RightHand", place + Vec3::X * 5.0, 1.0);
        animator.look_at("mixamorig:Head", Vec3::new(8.0, 1.6, 0.0), 1.0);
        go_on(&mut world, 5);
        let on_its_way = bone(&world, hero, "RightHand").0;
        assert!(on_its_way.distance(place) > 0.05, "it takes a moment");
        go_on(&mut world, 60);
        let (hand, elbow) = (bone(&world, hero, "RightHand").0, bone(&world, hero, "RightForeArm").0);
        assert!(hand.distance(place) < 1e-3, "{hand}");
        assert!((elbow.distance(hand) - 0.3).abs() < 2e-3, "arms don't get longer");
        // To its right, as far as a neck goes.
        let looks = bone(&world, hero, "Head").1 * Vec3::NEG_Z;
        assert!(looks.x > 0.9 && looks.y.abs() < 0.05, "{looks}");
        let animator = world.get_mut::<Animator3D>(hero).unwrap();
        animator.release_bone("mixamorig:RightHand");
        animator.release_bone("mixamorig:Head");
        go_on(&mut world, 30);
        assert!(bone(&world, hero, "Head").1.angle_between(Quat::IDENTITY) < 1e-3);
        assert!(bone(&world, hero, "RightHand").0.distance(Vec3::new(0.2, 0.8, 0.0)) < 1e-3);
    }
}
