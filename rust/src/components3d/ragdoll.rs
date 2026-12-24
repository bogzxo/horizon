//! Lets a figure fall: the bones of its model become bodies that hang together, and once it gets up again its clips take over
//! from the way it lay. Where the parts are is worked out by [`Physics3D`], and here the pose is made of it once a tick.

use glam::{Affine3A, Quat, Vec3};
use serde::{Deserialize, Serialize};

use crate::physics3d::{
    ALL_LAYERS, Bend3D, CharacterBody3D, PartPlace3D, Physics3D, Ragdoll3DSetup, RagdollPart3D, place,
};
use crate::render3d::nanite::mesh3d::rig::{Pose, Rig, turn_of};
use crate::scene::{Component, Context, EntityId, Resources, World};

use super::{Animator3D, BoneAttachment3D, NaniteMesh3D, Poses, Rigs3D, attach_to_bone};

/// More parts than this say nothing more about how somebody falls. Fingers and toes go with the hand and the foot.
const MOST: usize = 24;
/// Of the height of the model: how large a bone is with all that hangs on it, and how far from the one before it, to be a part of
/// its own.
const LARGE: f32 = 0.08;
const APART: f32 = 0.04;
/// Metres a second, and radians a second, that a part has at most when it begins to fall. A clip that jumps has no speed.
const FASTEST: f32 = 25.0;
const MOST_SPIN: f32 = 15.0;
/// Pushes that wait for the next tick. A script that goes on pushing somebody who stands gets no more.
const MOST_PUSHES: usize = 16;

/// Lets the model beside it go limp and fall. It takes the bones of the [`NaniteMesh3D`] and goes on from the pose and the speed
/// that the [`Animator3D`] gives them. A [`CharacterBody3D`] on the same entity or above it goes along on the ground and walks
/// again once the figure isn't limp any more.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Ragdoll3D {
    /// Whether it lies or falls. Off, the clips take over again from the way it lies.
    pub limp: bool,
    /// Seconds in which the clips take over.
    pub fade: f32,
    /// Kilograms of all of it.
    pub mass: f32,
    /// How hard it tries to keep the pose of its clip while it falls, from 0 for limp to 1 for stiff.
    pub muscles: f32,
    /// How much it holds on to what it lies on. 0 slides like on ice.
    pub friction: f32,
    /// The layer its parts are on.
    pub layer: u32,
    /// The layers of what its parts touch.
    pub mask: u32,
    still: bool,
    face_up: bool,
    pushes: Vec<(Vec3, Option<Vec3>)>,
    lying: Option<Lying>,
}

/// What is known of one that is limp.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
struct Lying {
    /// The joint of each part, and all joints when it began to fall. Those that are no parts stay as they were on theirs.
    joints: Vec<u32>,
    base: Pose,
    /// Where the front of the first part is, as seen from it.
    front: Vec3,
}

/// What an [`Animator3D`] shows over its clips, as long as somebody lies or gets up. Now, and one tick before.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(super) struct Fall {
    pub pose: [Pose; 2],
    pub share: [f32; 2],
    /// Seconds in which it goes away.
    pub fade: f32,
    /// Somebody said in the last tick that it goes on.
    pub holds: bool,
}

impl Fall {
    /// One tick, before physics. `false` once nothing of it is left.
    pub fn go_on(&mut self, seconds: f32) -> bool {
        let [now, before] = &mut self.pose;
        before.clone_from(now);
        self.share[1] = self.share[0];
        if !std::mem::take(&mut self.holds) {
            self.share[0] = if self.fade > 0.0 { (self.share[0] - seconds / self.fade).max(0.0) } else { 0.0 };
        }
        self.share != [0.0; 2]
    }

    pub fn is_moving(&self) -> bool {
        self.share[0] != self.share[1] || self.pose[0] != self.pose[1]
    }
}

/// Who asked for a look after the physics of this tick.
#[derive(Default)]
pub struct Ragdolls3D(Vec<EntityId>);

impl Default for Ragdoll3D {
    fn default() -> Self {
        Self {
            limp: false,
            fade: 0.4,
            mass: 70.0,
            muscles: 0.0,
            friction: 0.6,
            layer: 1,
            mask: ALL_LAYERS,
            still: false,
            face_up: false,
            pushes: vec![],
            lying: None,
        }
    }
}

impl Ragdoll3D {
    /// Whether it is limp and has been lying still for a moment.
    pub fn still(&self) -> bool {
        self.still
    }

    /// Whether it is limp with its front to the sky, for the clip with which it gets up.
    pub fn face_up(&self) -> bool {
        self.face_up
    }

    /// An impulse in newton seconds on the part that is nearest to a place, such as where a shot hit, or on its middle. It counts
    /// in the next tick, and only if it is limp then.
    pub fn push(&mut self, impulse: Vec3, at: Option<Vec3>) {
        if impulse.is_finite() && self.pushes.len() < MOST_PUSHES {
            self.pushes.push((impulse, at));
        }
    }
}

impl Component for Ragdoll3D {
    fn initialize(&mut self, ctx: &mut Context<'_>) {
        place(ctx);
        Physics3D::keep_going(ctx);
    }
    fn fixed_update(&mut self, ctx: &mut Context<'_>, dt: f32) {
        ctx.resources.get_or_default::<Ragdolls3D>().0.push(ctx.entity);
        ctx.commands.observe_fixed::<Ragdolls3D>(move |world| {
            let mut asked = std::mem::take(&mut world.resources.get_or_default::<Ragdolls3D>().0);
            asked.drain(..).for_each(|id| settle(world, id, dt));
            world.resources.get_or_default::<Ragdolls3D>().0 = asked;
        });
    }
    fn active_changed(&mut self, owner: EntityId, resources: &mut Resources, active: bool) {
        if !active && self.lying.take().is_some() {
            (self.still, self.face_up) = (false, false);
            if let Some(physics) = resources.get_mut::<Physics3D>() {
                physics.remove_ragdoll(owner);
            }
        }
    }
    fn stays_as_it_is(&self) -> bool {
        !self.limp && self.lying.is_none() && self.pushes.is_empty()
    }
}

/// Lets one fall, lie or get up after a step of physics.
fn settle(world: &mut World, id: EntityId, dt: f32) {
    let Some(ragdoll) = world.get::<Ragdoll3D>(id) else { return };
    let (limp, muscles) = (ragdoll.limp, ragdoll.muscles);
    let mut lying = ragdoll.lying.clone();
    let mut parts = vec![];
    if limp {
        let is_there = lying.is_some() && world.resources.get::<Physics3D>().is_some_and(|p| p.ragdoll(id, &mut parts));
        if !is_there {
            let begun = begin(world, id, dt);
            lying = begun.as_ref().map(|(lying, ..)| lying.clone());
            if let Some((_, setup, pose)) = begun {
                let physics = world.resources.get_or_default::<Physics3D>();
                physics.set_ragdoll(id, &setup);
                physics.ragdoll(id, &mut parts);
                if let Some(animator) = world.get_mut::<Animator3D>(id) {
                    *animator.fall_mut() = Some(Fall { pose, share: [1.0; 2], fade: 0.0, holds: true });
                }
            }
        }
    } else if lying.take().is_some() {
        world.resources.get_or_default::<Physics3D>().remove_ragdoll(id);
    }

    let (mut still, mut face_up) = (false, false);
    let mut wanted = vec![];
    if let Some(lying) = &lying {
        let shown = shown(world, id, lying, &parts, muscles, &mut wanted);
        let physics = world.resources.get_or_default::<Physics3D>();
        physics.tense_ragdoll(id, muscles, wanted.into_iter());
        still = physics.ragdoll_rests(id);
        face_up = parts.first().is_some_and(|hips| (hips.rotation * lying.front).y > 0.0);
        if let Some(pose) = shown
            && let Some(animator) = world.get_mut::<Animator3D>(id)
        {
            let fall = animator.fall_mut().get_or_insert_with(|| {
                Fall { pose: [pose.clone(), pose.clone()], share: [1.0; 2], fade: 0.0, holds: true }
            });
            (fall.pose[0], fall.share[0], fall.holds) = (pose, 1.0, true);
        }
    }
    let Some(ragdoll) = world.get_mut::<Ragdoll3D>(id) else { return };
    let fade = if ragdoll.fade.is_finite() { ragdoll.fade.max(0.0) } else { 0.0 };
    let pushes = std::mem::take(&mut ragdoll.pushes);
    let gets_up = ragdoll.lying.is_some() && lying.is_none();
    (ragdoll.still, ragdoll.face_up, ragdoll.lying) = (still, face_up, lying);
    if ragdoll.lying.is_some() {
        let physics = world.resources.get_or_default::<Physics3D>();
        pushes.into_iter().for_each(|(impulse, at)| physics.push_ragdoll(id, impulse, at));
    } else if !gets_up {
        return;
    }
    if gets_up
        && let Some(fall) = world.get_mut::<Animator3D>(id).and_then(|animator| animator.fall_mut().as_mut())
    {
        fall.fade = fade;
    }
    // They took the pose from before.
    for child in world.children_of(id).map(<[_]>::to_vec).unwrap_or_default() {
        if world.get::<BoneAttachment3D>(child).is_some() {
            attach_to_bone(world, child);
        }
    }
}

/// The character that a figure belongs to: its own entity, or the nearest one above it.
fn carrier_of(world: &World, id: EntityId) -> Option<EntityId> {
    let mut next = Some(id);
    while let Some(id) = next {
        let entity = world.entity(id)?;
        if entity.get::<CharacterBody3D>().is_some() {
            return Some(id);
        }
        next = entity.parent();
    }
    None
}

/// The parts of a figure in the pose it has now, as fast as it is. `None` while the model isn't there.
fn begin(world: &World, id: EntityId, dt: f32) -> Option<(Lying, Ragdoll3DSetup, [Pose; 2])> {
    let (ragdoll, animator) = (world.get::<Ragdoll3D>(id)?, world.get::<Animator3D>(id)?);
    let rig = world.resources.get::<Rigs3D>()?.get(&world.get::<NaniteMesh3D>(id)?.asset)?;
    let matrix = Affine3A::from(world.world_matrix(id)?);
    let size = matrix.matrix3.determinant().abs().cbrt();
    if !(size.is_finite() && size > 1.0e-4) {
        return None;
    }
    let plan = Plan::of(rig);
    if plan.parts.is_empty() {
        return None;
    }
    let mut made = Poses::default();
    let [now, before] = [1.0, 0.0].map(|alpha| {
        animator.pose(rig, alpha, &mut made);
        std::mem::take(&mut made.pose)
    });
    let [is, was] = [&now, &before].map(|pose| rig.joints_of(pose));
    let rest = rig.joints_of(&rig.rest());
    let carrier = carrier_of(world, id);
    let speed = carrier.and_then(|carrier| world.get::<CharacterBody3D>(carrier)).map_or(Vec3::ZERO, |body| body.velocity);
    let rested = |joint: usize| turn_of(&rest[joint]);
    let part = |planned: &Planned| {
        let joint = planned.joint as usize;
        let [here, there] = [&is, &was].map(|places| matrix * places[joint]);
        let (rotation, own) = (turn_of(&here), rested(joint).inverse());
        let moved = Vec3::from(here.translation - there.translation) / dt.max(1.0e-3);
        let turned = rotation * turn_of(&there).inverse();
        let turned = if turned.w < 0.0 { -turned } else { turned };
        let from = Vec3::from(rest[joint].translation);
        RagdollPart3D {
            parent: planned.parent,
            position: here.translation.into(),
            rotation,
            velocity: (speed + moved.clamp_length_max(FASTEST)).clamp_length_max(FASTEST * 4.0),
            spin: (turned.to_scaled_axis() / dt.max(1.0e-3)).clamp_length_max(MOST_SPIN),
            ends: planned.ends.map(|end| own * (end - from) * size),
            radius: planned.radius * size,
            rest: planned.parent.map_or(Quat::IDENTITY, |parent| {
                rested(plan.parts[usize::from(parent)].joint as usize).inverse() * planned.lean * rested(joint)
            }),
            bend: match planned.bend {
                Bend3D::Hinge { axis, from, to } => Bend3D::Hinge { axis: own * axis, from, to },
                Bend3D::Ball { along, swing, twist } => Bend3D::Ball { along: own * along, swing, twist },
            },
        }
    };
    let setup = Ragdoll3DSetup {
        parts: plan.parts.iter().map(part).collect(),
        mass: ragdoll.mass,
        friction: ragdoll.friction,
        layer: ragdoll.layer,
        mask: ragdoll.mask,
        carrier,
    };
    let lying = Lying {
        joints: plan.parts.iter().map(|part| part.joint).collect(),
        front: rested(plan.parts[0].joint as usize).inverse() * plan.front,
        base: now.clone(),
    };
    Some((lying, setup, [now, before]))
}

/// The pose with the parts where they are. With muscles it also gives how each part is turned on the one it hangs on in the clip.
fn shown(
    world: &World,
    id: EntityId,
    lying: &Lying,
    parts: &[PartPlace3D],
    muscles: f32,
    wanted: &mut Vec<Quat>,
) -> Option<Pose> {
    let rig = world.resources.get::<Rigs3D>()?.get(&world.get::<NaniteMesh3D>(id)?.asset)?;
    if parts.len() != lying.joints.len() || lying.base.len() != rig.joints.len() {
        return None;
    }
    let matrix = Affine3A::from(world.world_matrix(id)?);
    if matrix.matrix3.determinant().abs() < 1.0e-12 {
        return None;
    }
    if muscles > 0.0 {
        let mut made = Poses::default();
        world.get::<Animator3D>(id)?.clips(rig, 1.0, &mut made);
        let places = rig.joints_of(&made.pose);
        let above = |joint: u32| {
            let mut next = rig.joints[joint as usize].parent;
            while let Some(parent) = next {
                if lying.joints.contains(&parent) {
                    return turn_of(&places[parent as usize]);
                }
                next = rig.joints[parent as usize].parent;
            }
            Quat::IDENTITY
        };
        wanted.extend(lying.joints.iter().map(|&joint| above(joint).inverse() * turn_of(&places[joint as usize])));
    }
    Some(laid(rig, lying, parts, &matrix))
}

/// All joints with those of the parts turned as these are. The first part also says where it is. The others are where their bones
/// put them, so that no arm gets longer.
fn laid(rig: &Rig, lying: &Lying, parts: &[PartPlace3D], matrix: &Affine3A) -> Pose {
    let (inverse, turned) = (matrix.inverse(), turn_of(matrix).inverse());
    let mut pose = lying.base.clone();
    let mut places: Vec<Affine3A> = Vec::with_capacity(pose.len());
    for (joint, own) in rig.joints.iter().zip(&mut pose) {
        let above = joint.parent.and_then(|parent| places.get(parent as usize)).copied().unwrap_or(Affine3A::IDENTITY);
        if let Some(part) = lying.joints.iter().position(|part| *part as usize == places.len()) {
            own.rotation = (turn_of(&above).inverse() * turned * parts[part].rotation).normalize();
            if part == 0 && above.matrix3.determinant().abs() > 1.0e-12 {
                own.translation = above.inverse().transform_point3(inverse.transform_point3(parts[part].position));
            }
        }
        places.push(above * own.matrix());
    }
    pose
}

/// A part in the space of the model, at rest.
#[derive(Clone, Copy, Debug)]
struct Planned {
    joint: u32,
    parent: Option<u8>,
    ends: [Vec3; 2],
    radius: f32,
    bend: Bend3D,
    /// From the pose at rest to the middle of where it can go.
    lean: Quat,
}

/// Which bones of a model become parts.
#[derive(Debug)]
struct Plan {
    /// Each after the one it hangs on. The first are the hips.
    parts: Vec<Planned>,
    front: Vec3,
}

/// What a bone is, as far as its name says.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Limb {
    Hips,
    Spine,
    Neck,
    Head,
    Collar,
    UpperArm,
    Forearm,
    Hand,
    Thigh,
    Shin,
    Foot,
    Other,
}

impl Limb {
    /// By the names that Mixamo, Unreal, 3ds Max, VRM and Blender's rigs give them.
    fn of(name: &str) -> Self {
        let name: String = name.chars().filter(|c| c.is_alphanumeric()).collect::<String>().to_lowercase();
        let known: [(&[&str], Self); 12] = [
            (&["armature"], Self::Other),
            (&["forearm", "lowerarm", "elbow"], Self::Forearm),
            (&["upperarm"], Self::UpperArm),
            (&["upleg", "upperleg", "thigh"], Self::Thigh),
            (&["lowerleg", "calf", "shin", "knee"], Self::Shin),
            (&["clavicle", "shoulder", "collar"], Self::Collar),
            (&["hand", "fist", "wrist"], Self::Hand),
            (&["foot", "ankle"], Self::Foot),
            (&["head"], Self::Head),
            (&["neck"], Self::Neck),
            (&["hips", "pelvis"], Self::Hips),
            (&["spine", "chest", "torso", "abdomen"], Self::Spine),
        ];
        let found = known.iter().find(|(words, _)| words.iter().any(|word| name.contains(word)));
        match found {
            Some((_, limb)) => *limb,
            None if name.contains("arm") => Self::UpperArm,
            None if name.contains("leg") => Self::Shin,
            None => Self::Other,
        }
    }

    /// How thick it is at most, as a part of the height.
    fn thick(self) -> f32 {
        match self {
            Self::Hips | Self::Spine => 0.08,
            Self::Head => 0.06,
            Self::Thigh => 0.05,
            Self::Shin => 0.035,
            Self::Neck | Self::Collar | Self::UpperArm => 0.03,
            Self::Forearm | Self::Hand | Self::Foot => 0.025,
            Self::Other => 0.07,
        }
    }

    /// Degrees to all sides, and about itself.
    fn bends(self) -> (f32, f32) {
        match self {
            Self::Hips | Self::Spine => (15.0, 12.0),
            Self::Neck => (25.0, 25.0),
            Self::Head => (40.0, 40.0),
            Self::Collar => (10.0, 5.0),
            Self::UpperArm => (85.0, 45.0),
            Self::Hand => (45.0, 20.0),
            Self::Thigh => (70.0, 25.0),
            Self::Foot => (35.0, 15.0),
            Self::Shin | Self::Forearm | Self::Other => (30.0, 20.0),
        }
    }
}

/// Whether the name says that a bone only helps others, or carries hair and clothes. Those go with what they hang on.
fn helps(name: &str) -> bool {
    let mut words: Vec<String> = vec![];
    let mut before = ' ';
    for c in name.chars() {
        // A new word begins after a mark and at a large letter behind a small one.
        let goes_on = c.is_alphabetic() && before.is_alphabetic() && !(c.is_uppercase() && before.is_lowercase());
        if c.is_alphabetic() {
            if !goes_on {
                words.push(String::new());
            }
            words.last_mut().into_iter().for_each(|word| word.extend(c.to_lowercase()));
        }
        before = c;
    }
    const ALONE: [&str; 5] = ["ik", "pole", "roll", "target", "ctrl"];
    const INSIDE: [&str; 9] = ["twist", "hair", "skirt", "cloth", "cape", "ribbon", "weapon", "breast", "ponytail"];
    words.iter().any(|word| ALONE.contains(&word.as_str()) || INSIDE.iter().any(|part| word.contains(part)))
}

/// A box that begins empty.
#[derive(Clone, Copy, Debug)]
struct Room {
    low: Vec3,
    high: Vec3,
}

impl Room {
    const NONE: Self = Self { low: Vec3::MAX, high: Vec3::MIN };

    fn take(&mut self, point: Vec3) {
        (self.low, self.high) = (self.low.min(point), self.high.max(point));
    }
    fn is_empty(&self) -> bool {
        !self.low.cmple(self.high).all()
    }
    fn size(&self) -> Vec3 {
        if self.is_empty() { Vec3::ZERO } else { self.high - self.low }
    }
    fn middle(&self) -> Vec3 {
        (self.low + self.high) * 0.5
    }
}

impl Plan {
    fn of(rig: &Rig) -> Self {
        let none = Self { parts: vec![], front: Vec3::NEG_Z };
        let places = rig.joints_of(&rig.rest());
        let points: Vec<Vec3> = places.iter().map(|place| place.translation.into()).collect();
        // What goes with each joint, and with all that hangs on it.
        let mut own = vec![Room::NONE; places.len()];
        for bone in rig.bones.iter().filter(|bone| bone.low.cmple(bone.high).all()) {
            let place = places[bone.joint as usize] * bone.bind;
            for corner in 0..8 {
                let far = glam::BVec3::new(corner & 1 != 0, corner & 2 != 0, corner & 4 != 0);
                own[bone.joint as usize].take(place.transform_point3(Vec3::select(far, bone.high, bone.low)));
            }
        }
        let helps: Vec<bool> = rig.joints.iter().map(|joint| helps(&joint.name)).collect();
        let mut below: Vec<Room> =
            own.iter().zip(&helps).map(|(own, helps)| if *helps { Room::NONE } else { *own }).collect();
        let mut all = Room::NONE;
        for joint in (0..places.len()).rev().collect::<Vec<_>>() {
            if below[joint].is_empty() {
                continue;
            }
            if !helps[joint] {
                below[joint].take(points[joint]);
            }
            let Room { low, high } = below[joint];
            for point in [low, high] {
                all.take(point);
                if let Some(parent) = rig.joints[joint].parent {
                    below[parent as usize].take(point);
                }
            }
        }
        let height = all.size().max_element();
        if !(height.is_finite() && height > 1.0e-6) {
            return none;
        }
        let counts = |joint: usize| !helps[joint] && !below[joint].is_empty();
        let limbs: Vec<Limb> = rig.joints.iter().map(|joint| Limb::of(&joint.name)).collect();
        // The hips by their name, or else the joint on which most of the model hangs, as far down as it forks.
        let carries = |joint: usize| below[joint].size().max_element() > 0.6 * height;
        let named = (0..places.len()).find(|joint| counts(*joint) && limbs[*joint] == Limb::Hips && carries(*joint));
        let forks = || {
            let mut at = (0..places.len()).find(|joint| counts(*joint))?;
            loop {
                let mut on = (at + 1..places.len()).filter(|j| rig.joints[*j].parent == Some(at as u32) && counts(*j));
                match (on.next(), on.next()) {
                    (Some(only), None) if own[at].is_empty() => at = only,
                    _ => return Some(at),
                }
            }
        };
        let Some(top) = named.or_else(forks) else { return none };

        // Joints come after their parents.
        let mut holder: Vec<Option<usize>> = vec![None; places.len()];
        let mut kept = vec![top];
        holder[top] = Some(top);
        for joint in top + 1..places.len() {
            let Some(above) = rig.joints[joint].parent.and_then(|parent| holder[parent as usize]) else { continue };
            let is_large = below[joint].size().max_element() >= LARGE * height;
            let is_apart = points[joint].distance(points[above]) >= APART * height;
            holder[joint] = Some(if counts(joint) && is_large && is_apart { joint } else { above });
            if holder[joint] == Some(joint) {
                kept.push(joint);
            }
        }
        if kept.len() > MOST {
            // What hangs on one is never larger than that, so nobody loses the one above.
            let mut by_size = kept.clone();
            by_size.sort_by(|a, b| below[*b].size().max_element().total_cmp(&below[*a].size().max_element()).then(a.cmp(b)));
            by_size.truncate(MOST);
            kept.retain(|joint| *joint == top || by_size.contains(joint));
        }
        let above = |joint: usize| {
            let mut next = rig.joints[joint].parent;
            while let Some(parent) = next {
                if let Some(at) = kept.iter().position(|kept| *kept == parent as usize) {
                    return Some(at);
                }
                next = rig.joints[parent as usize].parent;
            }
            None
        };
        let parents: Vec<Option<usize>> = kept.iter().map(|joint| if *joint == top { None } else { above(*joint) }).collect();

        // Toes point to the front, whichever way the model was made.
        let feet = kept.iter().filter(|joint| limbs[**joint] == Limb::Foot);
        let toes: Vec3 = feet.map(|joint| below[*joint].middle() - points[*joint]).sum();
        let toes = Vec3::new(toes.x, 0.0, toes.z);
        let front = if toes.length() > 0.02 * height { toes.normalize() } else { Vec3::NEG_Z };

        let parts = kept.iter().enumerate().map(|(at, &joint)| {
            let (limb, from) = (limbs[joint], points[joint]);
            let hangs: Vec<Vec3> = (0..kept.len()).filter(|on| parents[*on] == Some(at)).map(|on| points[kept[on]]).collect();
            let room = if hangs.is_empty() || own[joint].is_empty() { below[joint] } else { own[joint] };
            let to = match hangs.len() {
                // The box begins about at the joint, so its middle is half of the way.
                0 => from + (room.middle() - from) * 2.0,
                many => hangs.iter().sum::<Vec3>() / many as f32,
            };
            let mut ends = [from, to];
            // Hips are wider than they are high.
            for (number, one) in hangs.iter().enumerate() {
                for other in &hangs[number + 1..] {
                    if one.distance(*other) > ends[0].distance(ends[1]) {
                        ends = [*one, *other];
                    }
                }
            }
            let along = (to - from).normalize_or(Vec3::Y);
            let across = (ends[1] - ends[0]).normalize_or(along);
            // Half of the box to the sides, where it is thinner.
            let (side, other) = across.any_orthonormal_pair();
            let half = room.size() * 0.5;
            let thin = side.abs().dot(half).min(other.abs().dot(half)) * 0.8;
            let thick = limb.thick() * height;
            let mut radius = thin.clamp(thick * 0.5, thick);
            if limb == Limb::Other {
                radius = radius.min((ends[0].distance(ends[1]) * 0.35).max(thick * 0.3));
            }
            if hangs.is_empty() {
                ends[1] -= across * radius.min(ends[0].distance(ends[1]));
            }
            let degrees = |angle: f32| angle.to_radians();
            let hinge = |way: Vec3| {
                Bend3D::Hinge { axis: along.cross(way).normalize_or(Vec3::X), from: degrees(-3.0), to: degrees(140.0) }
            };
            let bend = match limb {
                Limb::Shin => hinge(-front),
                Limb::Forearm => hinge(front),
                _ => {
                    let (swing, twist) = limb.bends();
                    Bend3D::Ball { along, swing: degrees(swing), twist: degrees(twist) }
                }
            };
            // A leg goes further to the front than to the back, and an arm all around where it points to the side.
            let middle = match limb {
                Limb::Thigh => along.rotate_towards(front, degrees(35.0)),
                Limb::UpperArm => {
                    let side = (from - points[top]).reject_from(Vec3::Y).reject_from(front).normalize_or(along);
                    (side * 0.8 + Vec3::NEG_Y * 0.3 + front * 0.4).normalize_or(along)
                }
                _ => along,
            };
            let lean = Quat::from_rotation_arc(along, middle);
            Planned { joint: joint as u32, parent: parents[at].map(|parent| parent as u8), ends, radius, bend, lean }
        });
        Self { parts: parts.collect(), front }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;
    use crate::assets3d::AssetPath;
    use crate::components3d::provide_rig;
    use crate::physics3d::{Collider3D, ColliderShape3D};
    use crate::render3d::nanite::mesh3d::rig::{Bone, Joint, Placement};
    use crate::scene::{Spatial, Transform3D};

    /// A figure of 1.75 m with its arms to the sides, in centimetres below a root, as models from Mixamo are. It has fingers, a
    /// ponytail and a bone that helps the forearm, which are no parts of their own.
    fn rig() -> Arc<Rig> {
        let root = Placement { scale: Vec3::splat(0.01), ..Placement::IDENTITY };
        let mut rig = Rig { joints: vec![Joint { name: "Armature".into(), parent: None, rest: root }], ..Default::default() };
        let mut points = vec![Vec3::ZERO];
        // Where the joint is in metres, and the box of what goes with it as seen from there.
        let mut add = |name: &str, parent: u32, at: [f32; 3], low: [f32; 3], high: [f32; 3]| {
            let at = Vec3::from(at);
            let rest = Placement { translation: (at - points[parent as usize]) * 100.0, ..Placement::IDENTITY };
            rig.joints.push(Joint { name: name.into(), parent: Some(parent), rest });
            points.push(at);
            let joint = rig.joints.len() as u32 - 1;
            let bind = Affine3A::from_scale_rotation_translation(Vec3::splat(100.0), Quat::IDENTITY, at * -100.0);
            rig.bones.push(Bone { joint, bind, low: at + Vec3::from(low), high: at + Vec3::from(high) });
            joint
        };
        let hips = add("mixamorig:Hips", 0, [0.0, 0.95, 0.0], [-0.17, -0.1, -0.1], [0.17, 0.1, 0.12]);
        let spine = add("mixamorig:Spine", hips, [0.0, 1.07, 0.0], [-0.15, -0.05, -0.1], [0.15, 0.15, 0.1]);
        let chest = add("mixamorig:Spine2", spine, [0.0, 1.25, 0.0], [-0.17, -0.05, -0.12], [0.17, 0.22, 0.12]);
        let neck = add("mixamorig:Neck", chest, [0.0, 1.48, 0.0], [-0.05, -0.03, -0.05], [0.05, 0.1, 0.05]);
        let head = add("mixamorig:Head", neck, [0.0, 1.57, 0.0], [-0.08, 0.0, -0.1], [0.08, 0.18, 0.1]);
        add("Ponytail01", head, [0.0, 1.7, 0.1], [-0.04, -0.4, 0.0], [0.04, 0.05, 0.1]);
        for (side, x) in [("Left", -1.0f32), ("Right", 1.0)] {
            // A box to the side, from one x to another.
            let lies = |to: f32, thick: f32| {
                let (a, b) = ((x * to).min(0.0), (x * to).max(0.0));
                ([a, -thick, -thick], [b, thick, thick])
            };
            let (low, high) = lies(0.28, 0.05);
            let arm = add(&format!("mixamorig:{side}Arm"), chest, [x * 0.19, 1.43, 0.0], low, high);
            let (low, high) = lies(0.25, 0.04);
            let forearm = add(&format!("mixamorig:{side}ForeArm"), arm, [x * 0.47, 1.43, 0.0], low, high);
            add(&format!("mixamorig:{side}ForeArmTwist"), forearm, [x * 0.6, 1.43, 0.0], low, high);
            let (low, high) = lies(0.1, 0.03);
            let hand = add(&format!("mixamorig:{side}Hand"), forearm, [x * 0.72, 1.43, 0.0], low, high);
            let (low, high) = lies(0.08, 0.01);
            add(&format!("mixamorig:{side}HandIndex1"), hand, [x * 0.82, 1.43, 0.0], low, high);
            let up = |to: f32, thick: f32| ([-thick, -to, -thick], [thick, 0.02, thick]);
            let (low, high) = up(0.42, 0.08);
            let leg = add(&format!("mixamorig:{side}UpLeg"), hips, [x * 0.1, 0.9, 0.0], low, high);
            let (low, high) = up(0.42, 0.06);
            let shin = add(&format!("mixamorig:{side}Leg"), leg, [x * 0.1, 0.49, -0.01], low, high);
            let foot = add(&format!("mixamorig:{side}Foot"), shin, [x * 0.1, 0.08, 0.0], [-0.04, -0.08, -0.12], [0.04, 0.03, 0.06]);
            add(&format!("mixamorig:{side}ToeBase"), foot, [x * 0.1, 0.02, -0.12], [-0.04, -0.02, -0.07], [0.04, 0.02, 0.0]);
        }
        assert!(rig.is_sound());
        Arc::new(rig)
    }

    /// A character with the figure below it, on ground whose top is at 0, or in the air.
    fn world(feet: f32) -> (World, EntityId, EntityId) {
        let mut world = World::new();
        let ground = world.spawn("ground");
        world.set_spatial(ground, Spatial::D3(Transform3D::at(Vec3::NEG_Y * 0.5)));
        world.add(ground, Collider3D { size: Vec3::new(40.0, 1.0, 40.0), ..Default::default() });
        let hero = world.spawn("Hero");
        world.set_spatial(hero, Spatial::D3(Transform3D::at(Vec3::Y * feet)));
        world.add(hero, CharacterBody3D::default());
        let shape = ColliderShape3D::Capsule;
        let offset = Vec3::Y * 0.9;
        world.add(hero, Collider3D { shape, radius: 0.3, height: 1.8, offset, ..Default::default() });
        let figure = world.spawn_child(hero, "Figure").unwrap();
        world.set_spatial(figure, Spatial::D3(Transform3D::default()));
        let asset = AssetPath::new("hero.glb");
        world.add(figure, NaniteMesh3D { asset: asset.clone(), ..Default::default() });
        world.add(figure, Animator3D::default());
        world.add(figure, Ragdoll3D::default());
        provide_rig(&mut world, &asset, Some(&rig()));
        (world, hero, figure)
    }

    fn go_on(world: &mut World, ticks: usize) {
        (0..ticks).for_each(|_| world.fixed_update(1.0 / 60.0));
    }

    /// Where every joint is in the world.
    fn joints(world: &World, figure: EntityId, alpha: f32) -> Vec<Vec3> {
        let (rig, mut made) = (rig(), Poses::default());
        world.get::<Animator3D>(figure).unwrap().pose(&rig, alpha, &mut made);
        let matrix = Affine3A::from(world.world_matrix(figure).unwrap());
        rig.joints_of(&made.pose).iter().map(|place| (matrix * *place).translation.into()).collect()
    }

    fn ragdoll(world: &mut World, figure: EntityId) -> &mut Ragdoll3D {
        world.get_mut::<Ragdoll3D>(figure).unwrap()
    }

    #[test]
    fn a_figure_has_the_parts_that_somebody_has() {
        let rig = rig();
        let plan = Plan::of(&rig);
        let names: Vec<&str> = plan.parts.iter().map(|part| rig.joints[part.joint as usize].name.as_str()).collect();
        let wanted = ["Hips", "Spine", "Spine2", "Neck", "Head"].map(|name| format!("mixamorig:{name}")).to_vec();
        let sides = ["Left", "Right"].iter().flat_map(|side| {
            ["Arm", "ForeArm", "Hand", "UpLeg", "Leg", "Foot"].map(|name| format!("mixamorig:{side}{name}"))
        });
        assert_eq!(names, wanted.into_iter().chain(sides).collect::<Vec<_>>());
        assert!(plan.front.dot(Vec3::NEG_Z) > 0.99, "{}", plan.front);
        let part = |name: &str| &plan.parts[names.iter().position(|own| own.ends_with(name)).unwrap()];
        for part in &plan.parts {
            assert!(part.radius > 0.015 && part.radius < 0.16, "{part:?}");
        }
        // A knee bends the shin to the back, and an elbow the forearm to the front.
        for (name, way) in [("LeftLeg", Vec3::Z), ("RightLeg", Vec3::Z), ("LeftForeArm", Vec3::NEG_Z), ("RightForeArm", Vec3::NEG_Z)] {
            let part = part(name);
            let Bend3D::Hinge { axis, to, .. } = part.bend else { panic!("{name} is no hinge") };
            let bent = Quat::from_axis_angle(axis, to * 0.5) * (part.ends[1] - part.ends[0]);
            assert!(bent.dot(way) > 0.1, "{name}: {bent}");
        }
        // The hips lie across, from leg to leg.
        let hips = part("Hips");
        assert!((hips.ends[1] - hips.ends[0]).x.abs() > 0.15, "{hips:?}");
        assert!(part("Head").ends[1].y > 1.6);
    }

    #[test]
    fn names_say_what_a_bone_is() {
        for (name, limb) in [
            ("mixamorig:LeftUpLeg", Limb::Thigh), ("mixamorig:LeftLeg", Limb::Shin), ("mixamorig:LeftArm", Limb::UpperArm),
            ("mixamorig:LeftForeArm", Limb::Forearm), ("calf_l", Limb::Shin), ("lowerarm_r", Limb::Forearm),
            ("clavicle_l", Limb::Collar), ("spine_03", Limb::Spine), ("J_Bip_L_UpperLeg", Limb::Thigh), ("Bip001 Pelvis", Limb::Hips),
            ("UpperArm.L", Limb::UpperArm), ("shin.R", Limb::Shin), ("Armature", Limb::Other), ("Tail", Limb::Other),
        ] {
            assert_eq!(Limb::of(name), limb, "{name}");
        }
        for name in ["ik_foot_l", "upperarm_twist_01_l", "LeftForeArmRoll", "J_Sec_Hair1_01", "Skirt_Front", "HandIK.L"] {
            assert!(helps(name), "{name}");
        }
        for name in ["Spike", "Bike", "LeftHand", "Controller", "spine_01"] {
            assert!(!helps(name), "{name}");
        }
    }

    #[test]
    fn somebody_limp_falls_down_and_gets_up_again() {
        let (mut world, hero, figure) = world(0.0);
        go_on(&mut world, 20);
        let stood = joints(&world, figure, 1.0);
        ragdoll(&mut world, figure).limp = true;
        ragdoll(&mut world, figure).push(Vec3::new(0.0, 0.0, 60.0), Some(Vec3::new(0.0, 1.4, 0.0)));
        go_on(&mut world, 1);
        let begins = joints(&world, figure, 1.0);
        let most = stood.iter().zip(&begins).map(|(a, b)| a.distance(*b)).fold(0.0, f32::max);
        assert!(most < 0.15, "it jumped by {most} m");

        let mut last = joints(&world, figure, 1.0);
        for tick in 0..360 {
            go_on(&mut world, 1);
            let [before, now] = [0.0, 1.0].map(|alpha| joints(&world, figure, alpha));
            for (at, ((now, before), last)) in now.iter().zip(&before).zip(&last).enumerate() {
                assert!(now.is_finite() && now.distance(*last) < 0.4, "tick {tick}, joint {at}: {last} to {now}");
                // Its entity has moved since, and the picture takes that along between the two ticks.
                assert!(before.distance(*last) < 0.15, "tick {tick}, joint {at}: {last} was shown as {before}");
            }
            last = now;
        }
        let lies = |world: &World| world.get::<Ragdoll3D>(figure).unwrap().still();
        assert!(lies(&world), "it doesn't come to rest");
        assert!(world.get::<Ragdoll3D>(figure).unwrap().face_up(), "pushed from the front it lies on its back");
        let rig = rig();
        let named = |name: &str| rig.joints.iter().position(|joint| joint.name.ends_with(name)).unwrap();
        for name in ["Hips", "Head", "LeftLeg", "RightHand", "LeftFoot"] {
            let height = last[named(name)].y;
            assert!(height > -0.03 && height < 0.45, "{name} is {height} m up");
        }
        // No arm and no leg has become longer.
        for (at, joint) in rig.joints.iter().enumerate().skip(2) {
            let parent = joint.parent.unwrap() as usize;
            let (is, was) = (last[at].distance(last[parent]), stood[at].distance(stood[parent]));
            assert!((is - was).abs() < 0.002, "{}: {is} m and not {was}", joint.name);
        }
        // The character went along and is on the ground below it.
        let feet = Vec3::from(world.world_matrix(hero).unwrap().translation);
        let hips = last[named("Hips")];
        assert!(feet.y.abs() < 0.03 && Vec3::new(hips.x - feet.x, 0.0, hips.z - feet.z).length() < 0.05, "{feet} below {hips}");
        // It lies there like that, and nobody has to draw it anew.
        go_on(&mut world, 200);
        assert!(!world.get::<Animator3D>(figure).unwrap().is_moving());

        ragdoll(&mut world, figure).limp = false;
        go_on(&mut world, 1);
        assert!(!lies(&world));
        let mut last = joints(&world, figure, 1.0);
        for _ in 0..40 {
            go_on(&mut world, 1);
            let now = joints(&world, figure, 1.0);
            let most = now.iter().zip(&last).map(|(a, b)| a.distance(*b)).fold(0.0, f32::max);
            assert!(most < 0.25, "it jumped by {most} m while it got up");
            last = now;
        }
        let feet = Vec3::from(world.world_matrix(hero).unwrap().translation);
        assert!((last[named("Head")] - feet - Vec3::Y * 1.57).length() < 0.05, "it stands: {}", last[named("Head")]);
        assert!(world.get_mut::<Animator3D>(figure).unwrap().fall_mut().is_none());
        // It walks and stands in the way again.
        let hit = world.resources.get::<Physics3D>().unwrap().raycast(
            feet + Vec3::new(0.0, 1.0, 5.0),
            Vec3::NEG_Z,
            10.0,
            crate::physics3d::Filter::default(),
        );
        assert_eq!(hit.map(|hit| hit.entity), Some(hero));
    }

    #[test]
    fn who_is_stiff_keeps_the_pose_and_who_is_limp_folds() {
        let folds = |muscles: f32| {
            let (mut world, _, figure) = world(6.0);
            go_on(&mut world, 1);
            let rig = rig();
            let ragdoll = ragdoll(&mut world, figure);
            (ragdoll.limp, ragdoll.muscles) = (true, muscles);
            ragdoll.push(Vec3::new(60.0, 0.0, 30.0), Some(Vec3::new(0.0, 7.4, 0.0)));
            go_on(&mut world, 40);
            let mut made = Poses::default();
            world.get::<Animator3D>(figure).unwrap().pose(&rig, 1.0, &mut made);
            // How far all joints but the hips are from where the clip has them.
            made.pose.iter().zip(rig.rest()).skip(2).map(|(is, rest)| is.rotation.angle_between(rest.rotation)).sum::<f32>()
        };
        let (limp, stiff) = (folds(0.0), folds(1.0));
        assert!(stiff < limp * 0.4, "stiff {stiff}, limp {limp}");
    }

    #[test]
    fn a_figure_that_goes_away_leaves_nothing_behind() {
        let (mut world, _, figure) = world(0.0);
        ragdoll(&mut world, figure).limp = true;
        go_on(&mut world, 30);
        let ragdoll = world.entity(figure).unwrap().component_infos().last().unwrap().id;
        world.remove(ragdoll);
        go_on(&mut world, 60);
        assert!(!world.resources.get::<Physics3D>().unwrap().ragdoll(figure, &mut vec![]));
        assert!(world.get_mut::<Animator3D>(figure).unwrap().fall_mut().is_none(), "its clips have it back");
    }
}
