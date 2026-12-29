//! Lets a figure fall: the bones of its model become bodies that hang together, and once it gets up again its clips take
//! over from the way it lay. Where the parts are is worked out by [`Physics3D`], and here the pose is made of it once a
//! tick.

use glam::{Affine3A, Quat, Vec3};
use serde::{Deserialize, Serialize};

use crate::physics3d::{
    ALL_LAYERS, CharacterBody3D, PartPlace3D, Physics3D, Ragdoll3DSetup, place,
};
use crate::render3d::nanite::mesh3d::rig::{Pose, Rig, turn_of};
use crate::scene::{Component, Context, EntityId, Resources, World};

use super::limbs::smooth;
use super::{Animator3D, BoneAttachment3D, Mesh3D, Poses, Rigs3D, attach_to_bone};

pub(super) mod plan;
mod rise;

use plan::Plan;
pub use plan::{RagdollShape, ragdoll_shapes};
use rise::{Rising, Up};

/// Pushes that wait for the next tick. A script that goes on pushing somebody who stands gets no more.
const MOST_PUSHES: usize = 16;

/// What a figure with a [`Ragdoll3D`] does.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum RagdollState3D {
    /// It moves by its clips.
    #[default]
    Up,
    /// It is limp and something of it still moves.
    Falling,
    /// It is limp and has been lying still for a moment.
    Lying,
    /// It gets up with one of its two clips, and the character goes along with that clip, whatever its script says.
    Rising,
}

impl RagdollState3D {
    /// As scripts write it.
    pub fn name(self) -> &'static str {
        match self {
            Self::Up => "up",
            Self::Falling => "falling",
            Self::Lying => "lying",
            Self::Rising => "rising",
        }
    }
}

/// The figures that do something else since the last tick, with what they do now. It is part of a snapshot, since scripts are
/// told of it only in the tick after that.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RagdollChanges3D(pub Vec<(EntityId, RagdollState3D)>);

impl RagdollChanges3D {
    /// Each figure takes back what it said, so that this holds whoever counts the ticks.
    fn forget(resources: &mut Resources, owner: EntityId) {
        if let Some(changes) = resources.get_mut::<Self>().filter(|changes| !changes.0.is_empty()) {
            changes.0.retain(|(entity, _)| *entity != owner);
        }
    }
}

/// Lets the model beside it go limp and fall. It takes the bones of the [`Mesh3D`] and goes on from the pose and the
/// speed that the [`Animator3D`] gives them. A [`CharacterBody3D`] on the same entity or above it goes along on the ground
/// and walks again once the figure isn't limp any more.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Ragdoll3D {
    /// Whether it lies or falls. Off, the clips take over again from the way it lies.
    pub active: bool,
    /// Seconds in which the clips take over.
    pub fade: f32,
    /// The clip with which it gets up when it lay on its back. Without one the clips that play anyway take over at once.
    pub up_from_back: String,
    /// The clip with which it gets up when it lay on its belly.
    pub up_from_front: String,
    /// Kilograms of all of it.
    pub mass: f32,
    /// How hard it tries to keep the pose of its clip while it falls, from 0 for limp to 1 for stiff.
    pub motor_strength: f32,
    /// How hard it holds the pose it had when it went limp, from 0 to 1. Its muscles give way within `settle_time` seconds, so
    /// that it goes down at its knees and hips instead of dropping like a sack.
    pub settle_strength: f32,
    /// Seconds in which its muscles give way.
    pub settle_time: f32,
    /// How hard it reaches for the ground with its arms while it falls, from 0 for not at all to 1. Set it to 0 for somebody
    /// who can't any more.
    pub brace_strength: f32,
    /// How hard its knees and hips bend when it goes limp while it stands. With 0 somebody who is pushed over falls stiffly
    /// like a board, and with 1 their legs fold up so fast that the feet leave the ground.
    pub buckle_strength: f32,
    /// How quickly its joints stop turning, by the second. With less of it the arms and legs fly about.
    pub damping: f32,
    /// How fast a limb turns at most when it goes limp, in radians a second. The clip may have moved it faster.
    pub max_angular_velocity: f32,
    /// How much it holds on to what it lies on. 0 slides like on ice.
    pub friction: f32,
    /// The layer its parts are on.
    pub layer: u32,
    /// The layers of what its parts touch.
    pub mask: u32,
    state: RagdollState3D,
    face_up: bool,
    pushes: Vec<(Vec3, Option<Vec3>)>,
    lying: Option<Lying>,
    rising: Option<Rising>,
}

/// What is known of one that is limp.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
struct Lying {
    /// The joint of each part, and all joints when it began to fall. Those that are no parts stay as they were on theirs.
    joints: Vec<u32>,
    base: Pose,
    /// Where the front of the first part is, as seen from it.
    front: Vec3,
    /// The joint of its head, if one of the parts is a head.
    head: Option<u32>,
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
    /// The clip with which somebody gets up, between that pose and the other clips.
    pub up: Option<Up>,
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
        // The clip begins as softly as the pose from the ground goes over into it.
        let pace = 1.0 - smooth(self.share[0]);
        if self.up.as_mut().is_some_and(|up| !up.go_on(seconds, pace)) {
            self.up = None;
        }
        self.share != [0.0; 2] || self.up.is_some()
    }

    pub fn is_moving(&self) -> bool {
        self.share[0] != self.share[1] || self.pose[0] != self.pose[1] || self.up.as_ref().is_some_and(Up::is_moving)
    }
}

/// Who asked for a look after the physics of this tick.
#[derive(Default)]
pub struct Ragdolls3D(Vec<EntityId>);

impl Default for Ragdoll3D {
    fn default() -> Self {
        Self {
            active: false,
            fade: 0.4,
            up_from_back: String::new(),
            up_from_front: String::new(),
            mass: 70.0,
            motor_strength: 0.0,
            settle_strength: 0.25,
            settle_time: 0.5,
            brace_strength: 0.2,
            buckle_strength: 0.2,
            damping: 8.0,
            max_angular_velocity: 10.0,
            friction: 0.6,
            layer: 1,
            mask: ALL_LAYERS,
            state: RagdollState3D::Up,
            face_up: false,
            pushes: vec![],
            lying: None,
            rising: None,
        }
    }
}

impl Ragdoll3D {
    pub fn state(&self) -> RagdollState3D {
        self.state
    }

    /// Whether it is limp with its front to the sky, for the clip with which it gets up.
    pub fn face_up(&self) -> bool {
        self.face_up
    }

    /// An impulse in newton seconds on the part that is nearest to a place, such as where a shot hit, or on its middle. It
    /// counts in the next tick, and only if it is limp then. One whose model is still being loaded keeps it until it falls.
    pub fn apply_impulse(&mut self, impulse: Vec3, at: Option<Vec3>) {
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
        if let Some(rising) = &self.rising {
            rising.lead(ctx.resources.get_or_default::<Physics3D>());
        }
        RagdollChanges3D::forget(ctx.resources, ctx.entity);
        ctx.resources.get_or_default::<Ragdolls3D>().0.push(ctx.entity);
        ctx.commands.observe_fixed::<Ragdolls3D>(move |world| {
            let mut asked = std::mem::take(&mut world.resources.get_or_default::<Ragdolls3D>().0);
            asked.drain(..).for_each(|id| settle(world, id, dt));
            world.resources.get_or_default::<Ragdolls3D>().0 = asked;
        });
    }
    fn active_changed(&mut self, owner: EntityId, resources: &mut Resources, active: bool) {
        if !active {
            (self.rising, self.state, self.face_up) = (None, RagdollState3D::Up, false);
            RagdollChanges3D::forget(resources, owner);
        }
        if !active && self.lying.take().is_some() {
            if let Some(physics) = resources.get_mut::<Physics3D>() {
                physics.remove_ragdoll(owner);
            }
        }
    }
    fn stays_as_it_is(&self) -> bool {
        !self.active && self.lying.is_none() && self.rising.is_none() && self.pushes.is_empty()
    }
}

/// Lets one fall, lie or get up after a step of physics.
fn settle(world: &mut World, id: EntityId, dt: f32) {
    let Some(ragdoll) = world.get::<Ragdoll3D>(id) else { return };
    let (limp, muscles) = (ragdoll.active, ragdoll.motor_strength);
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
                    *animator.fall_mut() = Some(Fall { pose, share: [1.0; 2], fade: 0.0, holds: true, up: None });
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
                Fall { pose: [pose.clone(), pose.clone()], share: [1.0; 2], fade: 0.0, holds: true, up: None }
            });
            (fall.pose[0], fall.share[0], fall.holds) = (pose, 1.0, true);
        }
    }
    let Some(ragdoll) = world.get_mut::<Ragdoll3D>(id) else { return };
    let fade = if ragdoll.fade.is_finite() { ragdoll.fade.max(0.0) } else { 0.0 };
    // One that is limp but not there yet, for want of its model, gets them when it is.
    let waits = limp && lying.is_none();
    let pushes = if waits { vec![] } else { std::mem::take(&mut ragdoll.pushes) };
    let lay_face_up = ragdoll.face_up;
    let gets_up = ragdoll.lying.take().filter(|_| lying.is_none());
    let rising = ragdoll.rising.take().filter(|_| lying.is_none());
    (ragdoll.face_up, ragdoll.lying) = (face_up, lying);
    if ragdoll.lying.is_some() {
        let physics = world.resources.get_or_default::<Physics3D>();
        pushes.into_iter().for_each(|(impulse, at)| physics.push_ragdoll(id, impulse, at));
    } else if gets_up.is_none() && rising.is_none() {
        return;
    }
    let rising = if let Some(lay) = gets_up {
        if let Some(fall) = world.get_mut::<Animator3D>(id).and_then(|animator| animator.fall_mut().as_mut()) {
            fall.fade = fade;
        }
        rise::begin(world, id, &lay, lay_face_up)
    } else {
        rising
    };
    let rising = rising.and_then(|rising| rise::go_on(world, id, rising, dt));
    if let Some(ragdoll) = world.get_mut::<Ragdoll3D>(id) {
        let state = match (&ragdoll.lying, &rising) {
            (Some(_), _) if still => RagdollState3D::Lying,
            (Some(_), _) => RagdollState3D::Falling,
            (None, Some(_)) => RagdollState3D::Rising,
            (None, None) => RagdollState3D::Up,
        };
        ragdoll.rising = rising;
        if std::mem::replace(&mut ragdoll.state, state) != state {
            world.resources.get_or_default::<RagdollChanges3D>().0.push((id, state));
        }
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
    let (rigs, asset) = (world.resources.get::<Rigs3D>()?, &world.get::<Mesh3D>(id)?.asset);
    let (rig, anatomy) = (rigs.get(asset)?, rigs.anatomy(asset)?);
    let matrix = Affine3A::from(world.world_matrix(id)?);
    let size = matrix.matrix3.determinant().abs().cbrt();
    if !(size.is_finite() && size > 1.0e-4) {
        return None;
    }
    let plan = Plan::of(rig, anatomy);
    if plan.parts.is_empty() {
        return None;
    }
    let mut made = Poses::default();
    let [now, before] = [1.0, 0.0].map(|alpha| {
        animator.pose(rig, alpha, &mut made);
        std::mem::take(&mut made.pose)
    });
    let rest = rig.joints_of(&rig.rest());
    let carrier = carrier_of(world, id);
    let speed = carrier.and_then(|carrier| world.get::<CharacterBody3D>(carrier)).map_or(Vec3::ZERO, |body| body.velocity);
    let setup = Ragdoll3DSetup {
        parts: plan.start(rig, &matrix, [&now, &before], (speed, ragdoll.max_angular_velocity), dt),
        pair: plan.thighs,
        mass: ragdoll.mass,
        friction: ragdoll.friction,
        settle_strength: ragdoll.settle_strength,
        settle_time: ragdoll.settle_time,
        brace_strength: ragdoll.brace_strength,
        arms: plan.arms,
        buckle_strength: ragdoll.buckle_strength,
        legs: plan.legs,
        damping: ragdoll.damping,
        layer: ragdoll.layer,
        mask: ragdoll.mask,
        carrier,
    };
    let lying = Lying {
        joints: plan.parts.iter().map(|part| part.joint).collect(),
        front: turn_of(&rest[plan.parts[0].joint as usize]).inverse() * plan.front,
        base: now.clone(),
        head: plan.head,
    };
    Some((lying, setup, [now, before]))
}

/// The pose with the parts where they are. With muscles it also gives how each part is turned on the one it hangs on in the
/// clip.
fn shown(
    world: &World,
    id: EntityId,
    lying: &Lying,
    parts: &[PartPlace3D],
    muscles: f32,
    wanted: &mut Vec<Quat>,
) -> Option<Pose> {
    let rig = world.resources.get::<Rigs3D>()?.get(&world.get::<Mesh3D>(id)?.asset)?;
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

/// All joints with those of the parts turned as these are. The first part also says where it is. The others are where their
/// bones put them, so that no arm gets longer.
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

#[cfg(test)]
pub(crate) mod tests {
    use std::sync::Arc;

    use super::plan::{Limb, helps};
    use super::rise::End;
    use super::*;
    use crate::assets3d::AssetPath;
    use crate::components3d::{Anatomy, provide_rig};
    use crate::physics3d::{Bend3D, Collider3D, ColliderShape3D};
    use crate::render3d::nanite::mesh3d::rig::{Between, Bone, Clip, Joint, Keys, Placement, Track};
    use crate::scene::{Spatial, Transform3D};

    /// A figure of 1.75 m with its arms to the sides, in centimetres below a root, as models from Mixamo are. It has
    /// fingers, a ponytail and a bone that helps the forearm, which are no parts of their own, and neither are its neck and
    /// the bone right above its hips.
    pub(crate) fn rig() -> Arc<Rig> {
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
        // Two clips from the ground, one from the back and one from the belly. The hips lie half a metre from where they stand.
        for (name, side) in [("from the back", 1.0f32), ("from the belly", -1.0)] {
            let times = vec![0.0, 0.2, 1.7, 2.0];
            let (lies, stands) = (Vec3::new(0.0, 12.0, side * 50.0), Vec3::new(0.0, 95.0, 0.0));
            let turned = Quat::from_rotation_x(side * std::f32::consts::FRAC_PI_2);
            let places = Keys { between: Between::Linear, times: times.clone(), values: vec![lies, lies, stands, stands] };
            let turns = Keys { between: Between::Linear, times, values: vec![turned, turned, Quat::IDENTITY, Quat::IDENTITY] };
            let tracks = vec![(hips, Track::Translation(places)), (hips, Track::Rotation(turns))];
            rig.clips.push(Clip { name: name.into(), seconds: 2.0, tracks });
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
        world.add(figure, Mesh3D { asset: asset.clone(), ..Default::default() });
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
        let plan = Plan::of(&rig, &Anatomy::of(&rig));
        let names: Vec<&str> = plan.parts.iter().map(|part| rig.joints[part.joint as usize].name.as_str()).collect();
        let wanted = ["Hips", "Spine2", "Head"].map(|name| format!("mixamorig:{name}")).to_vec();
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
            ("mixamorig:LeftUpLeg", Limb::Thigh), ("mixamorig:LeftLeg", Limb::Leg), ("LegLeft", Limb::Leg),
            ("mixamorig:LeftArm", Limb::UpperArm),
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
    fn a_leg_is_a_thigh_where_nothing_else_is() {
        let mut other = (*rig()).clone();
        for joint in &mut other.joints {
            joint.name = joint.name.replace("mixamorig:", "").replace("LeftLeg", "ShinLeft").replace("RightLeg", "ShinRight");
            joint.name = joint.name.replace("LeftUpLeg", "LegLeft").replace("RightUpLeg", "LegRight");
        }
        let mixamo = rig();
        let others = ["Left", "Right"].map(|side| (&other, format!("Leg{side}"), format!("Shin{side}")));
        for (rig, thigh, shin) in others.into_iter().chain([(&*mixamo, "LeftUpLeg".to_string(), "LeftLeg".to_string())]) {
            let (thigh, shin) = (thigh.as_str(), shin.as_str());
            let plan = Plan::of(rig, &Anatomy::of(rig));
            let bend = |name: &str| {
                plan.parts.iter().find(|part| rig.joints[part.joint as usize].name.ends_with(name)).unwrap().bend
            };
            assert!(matches!(bend(thigh), Bend3D::Ball { .. }), "{thigh}: {:?}", bend(thigh));
            assert!(matches!(bend(shin), Bend3D::Hinge { .. }), "{shin}: {:?}", bend(shin));
        }
    }

    #[test]
    fn the_parts_are_as_heavy_as_those_of_a_person() {
        let rig = rig();
        let plan = Plan::of(&rig, &Anatomy::of(&rig));
        let whole: f32 = plan.parts.iter().map(|part| part.weight).sum();
        let share = |name: &str| {
            let own = plan.parts.iter().filter(|part| rig.joints[part.joint as usize].name.ends_with(name));
            own.map(|part| part.weight).sum::<f32>() / whole
        };
        let wanted = [("Hips", 0.12, 0.18), ("Head", 0.05, 0.08), ("LeftUpLeg", 0.08, 0.12), ("RightHand", 0.004, 0.01)];
        for (name, least, most) in wanted {
            assert!((least..most).contains(&share(name)), "{name} has {} of it", share(name));
        }
    }

    #[test]
    fn a_collider_of_another_size_weighs_the_same_and_bends_as_somebody_wants() {
        use crate::rig3d::{ColliderEdit, LimitEdit, RigFile};
        let rig = rig();
        let before = Plan::of(&rig, &Anatomy::of(&rig));
        let mut file = RigFile::default();
        file.colliders.insert("head".into(), ColliderEdit { radius: Some(0.2), height: None });
        file.colliders.insert("left_lower_leg".into(), ColliderEdit { radius: Some(0.09), height: Some(0.52) });
        file.colliders.insert("hips".into(), ColliderEdit { radius: None, height: Some(0.5) });
        file.limits.insert("left_lower_leg".into(), LimitEdit { min: Some(-3.0), max: Some(100.0), swing: None });
        file.limits.insert("head".into(), LimitEdit { swing: Some(20.0), ..LimitEdit::default() });
        let after = Plan::of(&rig, &Anatomy::with(&rig, &file));
        assert_eq!(after.parts.len(), before.parts.len());
        let find = |plan: &Plan, name: &str| {
            plan.parts.iter().find(|part| rig.joints[part.joint as usize].name.ends_with(name)).unwrap().clone()
        };
        for (was, is) in before.parts.iter().zip(&after.parts) {
            assert!((was.weight - is.weight).abs() < 1.0e-6, "{was:?} and {is:?}");
        }
        let shin = find(&after, "LeftLeg");
        let height = shin.ends[0].distance(shin.ends[1]) + shin.radius * 2.0;
        assert!((shin.radius - 0.09).abs() < 1.0e-6 && (height - 0.52).abs() < 1.0e-5, "{shin:?}");
        assert_eq!(shin.ends[0], find(&before, "LeftLeg").ends[0], "it goes away from the knee");
        let Bend3D::Hinge { from, to, .. } = shin.bend else { panic!("{:?}", shin.bend) };
        assert!((from.to_degrees() + 3.0).abs() < 1.0e-3 && (to.to_degrees() - 100.0).abs() < 1.0e-3, "{from} to {to}");
        let Bend3D::Ball { swing, .. } = find(&after, "Head").bend else { panic!("a head hangs on a ball joint") };
        assert!((swing.to_degrees() - 20.0).abs() < 1.0e-3, "{swing}");
        // The hips lie across, so they grow to both sides.
        let [was, is] = [&before, &after].map(|plan| find(plan, "Hips").ends);
        assert!(((was[0] + was[1]) - (is[0] + is[1])).length() < 1.0e-5, "{was:?} and {is:?}");
        assert_eq!(find(&after, "RightLeg").ends, find(&before, "RightLeg").ends, "nobody touched the other side");
    }

    #[test]
    fn somebody_limp_falls_down_and_gets_up_again() {
        let (mut world, hero, figure) = world(0.0);
        go_on(&mut world, 20);
        let stood = joints(&world, figure, 1.0);
        ragdoll(&mut world, figure).active = true;
        ragdoll(&mut world, figure).apply_impulse(Vec3::new(0.0, 0.0, 60.0), Some(Vec3::new(0.0, 1.4, 0.0)));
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
        let lies = |world: &World| world.get::<Ragdoll3D>(figure).unwrap().state() == RagdollState3D::Lying;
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

        ragdoll(&mut world, figure).active = false;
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
    fn the_hips_stay_where_they_lie_until_the_clip_begins() {
        let rig = rig();
        let hips = rig.joints.iter().position(|joint| joint.name.ends_with("Hips")).unwrap();
        // The character has turned meanwhile, so somebody lies there the other way around as well.
        for (push, turned) in [(Vec3::Z, 0.0), (Vec3::Z, 180.0), (Vec3::NEG_Z, 120.0), (Vec3::X, 0.0), (Vec3::new(0.8, 0.0, 0.6), 0.0)] {
            let (mut world, _, figure) = world(0.0);
            let own = world.entity_mut(figure).unwrap().transform3d_mut().unwrap();
            own.rotation = Quat::from_rotation_y(f32::to_radians(turned));
            go_on(&mut world, 20);
            let ragdoll = ragdoll(&mut world, figure);
            (ragdoll.up_from_back, ragdoll.up_from_front) = ("from the back".into(), "from the belly".into());
            ragdoll.active = true;
            ragdoll.apply_impulse(push * 70.0, Some(Vec3::Y * 1.4));
            go_on(&mut world, 360);
            let lay = joints(&world, figure, 1.0)[hips];
            self::ragdoll(&mut world, figure).active = false;
            let (mut ticks, mut most) = (0, 0.0f32);
            loop {
                let fall = world.get::<Animator3D>(figure).unwrap().fall();
                if fall.as_ref().is_some_and(|fall| fall.share == [0.0; 2]) {
                    break;
                }
                // The clip begins softly meanwhile, and its hips are on their way after a fifth of a second.
                let course = fall.as_ref().and_then(|fall| fall.up.as_ref()).map_or(0.0, |up| {
                    let clip = rig.clip(&up.clip).unwrap();
                    let [from, to] = [0.0, up.time[0] as f32].map(|time| {
                        let mut pose = Pose::default();
                        rig.sample(clip, time, &mut pose);
                        Vec3::from(rig.joints_of(&pose)[hips].translation)
                    });
                    (to - from).with_y(0.0).length()
                });
                most = most.max((joints(&world, figure, 1.0)[hips] - lay).with_y(0.0).length() - course);
                go_on(&mut world, 1);
                ticks += 1;
                assert!(ticks < 120, "push {push}, turned by {turned}: the clip never begins");
            }
            assert!(ticks > 5 && most < 0.02, "push {push}, turned by {turned}: the hips went {most} m more than the clip in {ticks} ticks");
        }
    }

    #[test]
    fn somebody_gets_up_with_the_clip_for_the_way_they_lie() {
        let rig = rig();
        let named = |name: &str| rig.joints.iter().position(|joint| joint.name.ends_with(name)).unwrap();
        let (hips, head) = (named("Hips"), named("Head"));
        for (push, front_up) in [(Vec3::Z, true), (Vec3::NEG_Z, false), (Vec3::new(0.8, 0.0, 0.6), true), (Vec3::new(-0.6, 0.0, -0.8), false)] {
            let (mut world, hero, figure) = world(0.0);
            go_on(&mut world, 20);
            let ragdoll = ragdoll(&mut world, figure);
            (ragdoll.up_from_back, ragdoll.up_from_front) = ("from the back".into(), "from the belly".into());
            ragdoll.active = true;
            ragdoll.apply_impulse(push * 70.0, Some(Vec3::Y * 1.4));
            go_on(&mut world, 360);
            let lay = joints(&world, figure, 1.0);
            assert_eq!(world.get::<Ragdoll3D>(figure).unwrap().face_up(), front_up, "push {push}");
            let lies = (lay[head] - lay[hips]) * Vec3::new(1.0, 0.0, 1.0);

            self::ragdoll(&mut world, figure).active = false;
            let (mut last, mut ticks, mut way) = (lay.clone(), 0, Vec3::ZERO);
            loop {
                go_on(&mut world, 1);
                ticks += 1;
                let [before, now] = [0.0, 1.0].map(|alpha| joints(&world, figure, alpha));
                // What the hips hang on is where the clip has it at once. Nobody sees that, since in this rig nothing else hangs on it.
                for (at, ((now, before), last)) in now.iter().zip(&before).zip(&last).enumerate().skip(hips) {
                    let name = &rig.joints[at].name;
                    assert!(now.distance(*last) < 0.08, "push {push}, tick {ticks}: {name} went from {last} to {now}");
                    // The character goes along by less than this in a tick.
                    assert!(before.distance(*last) < 0.08, "push {push}, tick {ticks}: {name} at {last} was shown at {before}");
                }
                last = now;
                if world.get::<Ragdoll3D>(figure).unwrap().state() != RagdollState3D::Rising {
                    break;
                }
                if way == Vec3::ZERO && world.get::<Animator3D>(figure).unwrap().fall().as_ref().is_some_and(|f| f.share == [0.0; 2]) {
                    // It lies as the clip begins, with the head where it was.
                    way = (last[head] - last[hips]) * Vec3::new(1.0, 0.0, 1.0);
                    assert!(way.normalize().dot(lies.normalize()) > 0.95, "push {push}: it lay along {lies} and turned to {way}");
                }
                // Whoever holds a key down meanwhile moves nobody, and turns nobody. In the tick in which getting up ends
                // the turn counts again, and moves a hand that is held out by 3 cm.
                world.get_mut::<CharacterBody3D>(hero).unwrap().velocity = Vec3::new(5.0, 0.0, 0.0);
                let turned = world.entity_mut(figure).unwrap().transform3d_mut().unwrap();
                turned.rotation = Quat::from_rotation_y(0.05) * turned.rotation;
                let feet = Vec3::from(world.world_matrix(hero).unwrap().translation);
                assert!(ticks < 20 || (last[hips] - feet).with_y(0.0).length() < 0.1, "push {push}, tick {ticks}: {feet} below {}", last[hips]);
            }
            assert!((90..240).contains(&ticks), "push {push}: it took {ticks} ticks");
            assert!(way != Vec3::ZERO);
            world.get_mut::<CharacterBody3D>(hero).unwrap().velocity = Vec3::ZERO;
            go_on(&mut world, 60);
            let stands = joints(&world, figure, 1.0);
            let feet = Vec3::from(world.world_matrix(hero).unwrap().translation);
            assert!((stands[head] - feet - Vec3::Y * 1.57).length() < 0.05, "it stands: {}", stands[head]);
            // The clip went half a metre from the hips on, against the way the head lay.
            let went = (stands[hips] - lay[hips]) * Vec3::new(1.0, 0.0, 1.0);
            assert!((went + lies.normalize() * 0.5).length() < 0.15, "push {push}: it lay along {lies} and went {went}");
            assert!(world.get_mut::<Animator3D>(figure).unwrap().fall_mut().is_none());
        }
    }

    #[test]
    fn hands_and_feet_stay_over_the_ground_while_somebody_begins_to_get_up() {
        fn still<T>(value: T) -> Keys<T> {
            Keys { between: Between::Linear, times: vec![0.0], values: vec![value] }
        }
        let mut rig = (*rig()).clone();
        let named = |name: &str| rig.joints.iter().position(|joint| joint.name.ends_with(name)).unwrap();
        let hips = named("Hips");
        // The arms lie on the ground to the sides. Then the shoulders are 63 cm up, and the hands below them.
        let mut lies = rig.rest();
        lies[hips].translation.y = 95.0 - 138.0;
        let mut tracks = vec![(hips as u32, Track::Translation(still(Vec3::Y * (95.0 - 80.0))))];
        for (arm, turn) in [("LeftArm", 1.0f32), ("RightArm", -1.0)] {
            let turn = Quat::from_rotation_z(turn * std::f32::consts::FRAC_PI_2);
            tracks.push((named(arm) as u32, Track::Rotation(still(turn))));
        }
        // The right leg lies turned out to the side. Then it lies behind, and goes round below the hips on the way there.
        let mut turned_out = rig.rest();
        turned_out[hips].translation.y = 95.0 - 80.0;
        let mut prone = vec![(hips as u32, Track::Translation(still(Vec3::Y * (95.0 - 80.0))))];
        let quarter = std::f32::consts::FRAC_PI_2;
        for (leg, out) in [("LeftUpLeg", Quat::from_rotation_x(-quarter)), ("RightUpLeg", Quat::from_rotation_z(quarter))] {
            turned_out[named(leg)].rotation = out;
            prone.push((named(leg) as u32, Track::Rotation(still(Quat::from_rotation_x(-quarter)))));
        }
        rig.clips.push(Clip { name: "leans".into(), seconds: 1.0, tracks });
        rig.clips.push(Clip { name: "prone".into(), seconds: 1.0, tracks: prone });
        let ends = rise::hands_and_feet(&rig, &Anatomy::of(&rig));
        assert_eq!(ends.each_ref().map(|end| end.joints.len()), [2; 4]);
        let shown = |(lies, clip): (&Pose, &str), share: f32, ends: [End; 4]| {
            let (clip, place) = (clip.to_string(), [Placement::IDENTITY; 2]);
            let up = Up { clip, time: [0.0; 2], share: [1.0; 2], place, fade: 0.2, holds: true, ends };
            let mut animator = Animator3D::default();
            *animator.fall_mut() =
                Some(Fall { pose: [lies.clone(), lies.clone()], share: [share; 2], fade: 1.0, holds: true, up: Some(up) });
            let mut made = Poses::default();
            animator.pose(&rig, 1.0, &mut made);
            assert!(made.places.iter().zip(rig.joints_of(&made.pose)).all(|(is, own)| is.abs_diff_eq(own, 1.0e-4)));
            made.places.iter().map(|place| Vec3::from(place.translation)).collect::<Vec<_>>()
        };
        for (way, which) in [((&lies, "leans"), 0..2), ((&turned_out, "prone"), 2..4)] {
            let all: Vec<u32> = ends[which].iter().flat_map(|end| end.joints.clone()).collect();
            let lowest = |places: &[Vec3]| all.iter().map(|joint| places[*joint as usize].y).fold(f32::MAX, f32::min);
            // Who lies on the belly has the toes a little lower than the ankles.
            let floor = [0.0, 1.0].map(|share| lowest(&shown(way, share, ends.clone()))).into_iter().fold(0.0, f32::min);
            let sunk = lowest(&shown(way, 0.5, Default::default()));
            assert!(sunk < floor - 0.05, "{}: they would go through the ground, and are at {sunk}", way.1);
            let mut last = shown(way, 0.0, ends.clone());
            for step in 0..=40 {
                let now = shown(way, step as f32 / 40.0, ends.clone());
                assert!(lowest(&now) > floor - 0.002, "{}, step {step}: one is at {}, the ground at {floor}", way.1, lowest(&now));
                let most = now.iter().zip(&last).map(|(a, b)| a.distance(*b)).fold(0.0, f32::max);
                assert!(most < 0.08, "{}, step {step}: it jumped by {most} m", way.1);
                last = now;
            }
        }
    }

    #[test]
    fn somebody_who_is_hit_while_getting_up_falls_again() {
        let (mut world, _, figure) = world(0.0);
        self::ragdoll(&mut world, figure).up_from_back = "from the back".into();
        self::ragdoll(&mut world, figure).up_from_front = "from the belly".into();
        ragdoll(&mut world, figure).active = true;
        go_on(&mut world, 300);
        ragdoll(&mut world, figure).active = false;
        go_on(&mut world, 80);
        assert_eq!(world.get::<Ragdoll3D>(figure).unwrap().state(), RagdollState3D::Rising);
        let last = joints(&world, figure, 1.0);
        ragdoll(&mut world, figure).active = true;
        go_on(&mut world, 1);
        assert_eq!(world.get::<Ragdoll3D>(figure).unwrap().state(), RagdollState3D::Falling);
        let most = joints(&world, figure, 1.0).iter().zip(&last).map(|(a, b)| a.distance(*b)).fold(0.0, f32::max);
        assert!(most < 0.15, "it jumped by {most} m");
        go_on(&mut world, 300);
        assert_eq!(world.get::<Ragdoll3D>(figure).unwrap().state(), RagdollState3D::Lying);
        // A name that the model has no clip for is as good as none.
        ragdoll(&mut world, figure).up_from_back = "nothing".into();
        ragdoll(&mut world, figure).up_from_front = "nothing".into();
        ragdoll(&mut world, figure).active = false;
        go_on(&mut world, 40);
        assert!(world.get_mut::<Animator3D>(figure).unwrap().fall_mut().is_none());
    }

    #[test]
    fn a_push_throws_nobody_into_the_air() {
        for push in [Vec3::ZERO, Vec3::Z * 60.0, Vec3::new(20.0, 40.0, -160.0), Vec3::new(-160.0, 40.0, 20.0)] {
            let (mut world, _, figure) = world(0.0);
            go_on(&mut world, 20);
            ragdoll(&mut world, figure).active = true;
            ragdoll(&mut world, figure).apply_impulse(push, Some(Vec3::Y * 1.4));
            let rig = rig();
            let named = |name: &str| rig.joints.iter().position(|joint| joint.name.ends_with(name)).unwrap();
            let (hips, head) = (named("Hips"), named("Head"));
            let mut last = joints(&world, figure, 1.0);
            let stood = last[hips].y;
            for tick in 1..=30 {
                go_on(&mut world, 1);
                let now = joints(&world, figure, 1.0);
                // What the push gives to all of it, more of that where it hits, and what falling adds. Arms reach for the
                // ground by themselves, and since the knees give way they do so while the body has hardly begun to fall. The
                // tips of the fingers go ahead of it by up to 2.1 m/s then.
                let most = push.length() / 70.0 * 2.5 + 9.81 * tick as f32 / 60.0 + 1.0;
                let is_arm = |at: usize| ["Arm", "Hand"].iter().any(|part| rig.joints[at].name.contains(part));
                for (at, (now, last)) in now.iter().zip(&last).enumerate() {
                    let speed = now.distance(*last) * 60.0;
                    let most = if is_arm(at) { most + 1.5 } else { most };
                    assert!(speed < most, "push {push}, tick {tick}: {} has {speed} m/s", rig.joints[at].name);
                }
                assert!(now[hips].y < stood + 0.05, "push {push}, tick {tick}: the hips are {} m up", now[hips].y);
                assert!(now[head].y > now[hips].y, "push {push}, tick {tick}: it stands on its head");
                last = now;
            }
        }
    }

    #[test]
    fn who_is_stiff_keeps_the_pose_and_who_is_limp_folds() {
        let folds = |muscles: f32| {
            let (mut world, _, figure) = world(6.0);
            go_on(&mut world, 1);
            let rig = rig();
            let ragdoll = ragdoll(&mut world, figure);
            (ragdoll.active, ragdoll.motor_strength) = (true, muscles);
            ragdoll.apply_impulse(Vec3::new(60.0, 0.0, 30.0), Some(Vec3::new(0.0, 7.4, 0.0)));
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
    fn somebody_who_falls_reaches_for_the_ground_with_their_arms() {
        let rig = rig();
        let named = |name: &str| rig.joints.iter().position(|joint| joint.name.ends_with(name)).unwrap();
        let [chest, arms, hands] = [["Spine2"; 2], ["LeftArm", "RightArm"], ["LeftHand", "RightHand"]].map(|names| names.map(named));
        // On the back, on the belly and to a side. Says how far the hands were ahead of the shoulders on the way down, and how
        // fast they went there.
        let ahead = |push: Vec3, brace: f32| {
            let (mut world, _, figure) = world(0.0);
            go_on(&mut world, 20);
            let ragdoll = self::ragdoll(&mut world, figure);
            (ragdoll.active, ragdoll.brace_strength) = (true, brace);
            ragdoll.apply_impulse(push * 70.0, Some(Vec3::Y * 1.4));
            let (mut most, mut fastest, mut before) = (f32::MIN, 0.0f32, None);
            for tick in 0..90 {
                go_on(&mut world, 1);
                let now = joints(&world, figure, 1.0);
                if now[chest[0]].y < 0.5 {
                    return (most, fastest);
                }
                let held = [0, 1].map(|side: usize| now[hands[side]] - now[arms[side]]);
                let way = held.map(|held| held.dot((push + Vec3::NEG_Y).normalize()));
                most = if tick < 20 { most } else { most.max((way[0] + way[1]) * 0.5) };
                let went = before.replace(held).map_or(0.0, |before: [Vec3; 2]| (held[0] - before[0]).length() * 60.0);
                fastest = fastest.max(went);
            }
            panic!("pushed by {push} it doesn't fall");
        };
        let all = [Vec3::Z, Vec3::NEG_Z, Vec3::new(0.8, 0.0, 0.6)].map(|push| {
            let hands = [0.0, 0.1, 0.2, 0.3, 0.5].map(|brace| {
                let (ahead, fastest) = ahead(push, brace);
                println!("pushed by {push} with a brace of {brace} the hands are {ahead:.3} m ahead, at up to {fastest:.1} m/s");
                ahead
            });
            (push, hands[0], hands[2])
        });
        for (push, limp, braces) in all {
            assert!(braces > limp + 0.1 && braces > 0.25, "pushed by {push}: {limp} m limp, {braces} m braced");
        }
    }

    /// Of 42 healthy people who fainted on film, one half went down with their knees bent by more than 90 degrees and the
    /// other half fell stiffly with their legs straight (Lempert, Bauer and Schmidt, Annals of Neurology 1994).
    #[test]
    fn the_knees_of_somebody_who_is_pushed_over_give_way() {
        let rig = rig();
        let named = |name: &str| rig.joints.iter().position(|joint| joint.name.ends_with(name)).unwrap();
        let legs = [["LeftUpLeg", "LeftLeg", "LeftFoot"], ["RightUpLeg", "RightLeg", "RightFoot"]];
        let legs = legs.map(|names| names.map(named));
        // How far a knee bends at most until the hips are down, in degrees, how far a foot goes up meanwhile, and how high the
        // hips are after at most a second and a half. Somebody may stay on their knees for a while.
        let bends = |push: Vec3, high: f32, buckle: f32| {
            let (mut world, _, figure) = world(0.0);
            go_on(&mut world, 20);
            let stood = joints(&world, figure, 1.0);
            let ragdoll = self::ragdoll(&mut world, figure);
            (ragdoll.active, ragdoll.buckle_strength) = (true, buckle);
            ragdoll.apply_impulse(push * 70.0, Some(Vec3::Y * high));
            let (mut most, mut up) = (0.0f32, 0.0f32);
            for tick in 0..90 {
                go_on(&mut world, 1);
                let now = joints(&world, figure, 1.0);
                for [thigh, shin, foot] in legs {
                    most = most.max((now[shin] - now[thigh]).angle_between(now[foot] - now[shin]).to_degrees());
                    up = up.max(if tick < 18 { now[foot].y - stood[foot].y } else { 0.0 });
                }
                if now[legs[0][0]].y < 0.3 || tick == 89 {
                    return (most, up, now[legs[0][0]].y);
                }
            }
            unreachable!()
        };
        let mut all = vec![];
        // At the chest, the head and the knees.
        for high in [1.4, 1.7, 0.5] {
            for push in [Vec3::Z, Vec3::NEG_Z, Vec3::X].into_iter().flat_map(|way| [way * 0.7, way * 1.5, way * 2.8]) {
                let own = [0.0, 0.1, 0.2, 0.3].map(|buckle| bends(push, high, buckle));
                println!("pushed by {push} at {high} m, buckle 0, 0.1, 0.2 and 0.3: knees, feet up, hips {own:.2?}");
                all.push((push, high, own[0].1, own[2]));
            }
        }
        for (push, high, limp, (knees, up, hips)) in all {
            assert!(hips < 0.5, "pushed by {push} at {high} m its hips are still {hips} m up");
            assert!(knees > 90.0, "pushed by {push} at {high} m the knees only bend by {knees} degrees");
            // Who is hit at the knees loses the ground anyway.
            let most = (limp + 0.04).max(0.08);
            assert!(up < most, "pushed by {push} at {high} m it pulls up its feet by {up} m, at most {most}");
        }
    }

    #[test]
    fn nobody_stays_on_their_knees_with_the_hips_in_the_air() {
        let rig = rig();
        let hips = rig.joints.iter().position(|joint| joint.name.ends_with("Hips")).unwrap();
        let mut all = vec![];
        for high in [1.4, 1.7, 0.5] {
            let ways = [Vec3::Z, Vec3::NEG_Z, Vec3::X, Vec3::new(0.7, 0.0, -0.7)];
            for push in ways.into_iter().flat_map(|way| [0.0, 0.7, 1.0, 1.5, 2.0, 2.8].map(|speed| way * speed)) {
                let (mut world, _, figure) = world(0.0);
                go_on(&mut world, 20);
                let ragdoll = self::ragdoll(&mut world, figure);
                ragdoll.active = true;
                ragdoll.apply_impulse(push * 70.0, Some(Vec3::Y * high));
                go_on(&mut world, 120);
                let now = joints(&world, figure, 1.0);
                // An arm may still slide off the body for a while, and then nothing moves any more.
                go_on(&mut world, 150);
                let before = joints(&world, figure, 1.0);
                go_on(&mut world, 30);
                let went = joints(&world, figure, 1.0).iter().zip(&before).map(|(a, b)| a.distance(*b)).fold(0.0, f32::max);
                all.push((push, high, now[hips].y, went));
            }
        }
        all.iter().for_each(|(push, high, up, went)| println!("pushed by {push} at {high} m: hips {up:.2} m, then {went:.3} m"));
        for (push, high, up, went) in all {
            assert!(up < 0.25, "pushed by {push} at {high} m the hips are {up} m up after two seconds");
            assert!(went < 0.03, "pushed by {push} at {high} m something still goes {went} m in half a second");
        }
    }

    #[test]
    fn nobody_pulls_up_their_legs_in_the_air_or_where_they_lie() {
        // How far any joint is from where it would be without that, half a second after it went limp.
        let differs = |feet: f32, lies: bool| {
            let [with, without] = [0.5, 0.0].map(|buckle| {
                let (mut world, _, figure) = world(feet);
                go_on(&mut world, 1);
                if lies {
                    ragdoll(&mut world, figure).active = true;
                    go_on(&mut world, 300);
                    ragdoll(&mut world, figure).active = false;
                    go_on(&mut world, 1);
                }
                let ragdoll = ragdoll(&mut world, figure);
                (ragdoll.active, ragdoll.buckle_strength) = (true, buckle);
                go_on(&mut world, 30);
                joints(&world, figure, 1.0)
            });
            with.iter().zip(&without).map(|(a, b)| a.distance(*b)).fold(0.0, f32::max)
        };
        assert!(differs(0.0, false) > 0.05, "who stands gives way at the knees");
        assert!(differs(6.0, false) < 1.0e-3, "in the air it would pull up its legs");
        assert!(differs(0.0, true) < 1.0e-3, "it lies already");
    }

    #[test]
    fn a_figure_that_goes_away_leaves_nothing_behind() {
        let (mut world, _, figure) = world(0.0);
        ragdoll(&mut world, figure).active = true;
        go_on(&mut world, 30);
        let ragdoll = world.entity(figure).unwrap().component_infos().last().unwrap().id;
        world.remove(ragdoll);
        go_on(&mut world, 60);
        assert!(!world.resources.get::<Physics3D>().unwrap().ragdoll(figure, &mut vec![]));
        assert!(world.get_mut::<Animator3D>(figure).unwrap().fall_mut().is_none(), "its clips have it back");
    }
}
