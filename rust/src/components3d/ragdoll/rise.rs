//! Lets somebody who lay there get up with a clip of their model. The clip is planted in the world where they lie, so that
//! no hand and no foot slides, and the character goes along below their hips.

use glam::{Affine3A, Quat, Vec3};
use horizon_motion::{Role, Side};
use serde::{Deserialize, Serialize};

use super::{Lying, Ragdoll3D, carrier_of};
use crate::components3d::limbs::{Bends, smooth};
use crate::components3d::{Anatomy, Animator3D, NaniteMesh3D, Rigs3D};
use crate::physics3d::Physics3D;
use crate::render3d::nanite::mesh3d::rig::{Clip, Placement, Pose, Rig, turn_of};
use crate::scene::{EntityId, World};

/// Metres a second at which arms and legs go at most to where the clip has them at its beginning, and the most seconds for that.
const GENTLE: f32 = 2.25;
const LONGEST: f32 = 1.2;
/// In how many steps their way there is measured.
const STEPS: usize = 12;
/// Metres that hips and head are apart over the ground at least to say in which direction somebody lies.
const LIES: f32 = 0.15;
/// Metres a second that the character goes at most to stay below the hips.
const FASTEST: f32 = 4.0;
/// How quickly the clip takes the height of the ground below the character, by the second.
const SETTLES: f32 = 8.0;

/// The clip with which somebody gets up, over their other clips.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(in crate::components3d) struct Up {
    pub clip: String,
    /// Now, and one tick before, as all of these.
    pub time: [f64; 2],
    pub share: [f32; 2],
    /// Where the clip is, as seen from the model.
    pub place: [Placement; 2],
    /// Seconds in which the other clips take over.
    pub fade: f32,
    /// Somebody said in the last tick that it goes on.
    pub holds: bool,
    pub ends: [End; 4],
}

/// A hand or a foot of somebody who gets up. Empty where there is none.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub(in crate::components3d) struct End {
    /// The wrist or the ankle first.
    pub joints: Vec<u32>,
    /// The arm or the leg that it is on.
    pub limb: Option<Bends>,
}

impl Up {
    /// One tick, before physics, of which it plays a part. `false` once nothing of it is left.
    pub fn go_on(&mut self, seconds: f32, pace: f32) -> bool {
        (self.time[1], self.share[1], self.place[1]) = (self.time[0], self.share[0], self.place[0]);
        self.time[0] += f64::from(seconds * pace);
        if !std::mem::take(&mut self.holds) {
            self.share[0] = if self.fade > 0.0 { (self.share[0] - seconds / self.fade).max(0.0) } else { 0.0 };
        }
        self.share != [0.0; 2]
    }

    pub fn is_moving(&self) -> bool {
        self.time[0] != self.time[1] || self.share[0] != self.share[1] || self.place[0] != self.place[1]
    }
}

/// What a [`Ragdoll3D`] knows of a figure that gets up.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(super) struct Rising {
    /// The character that goes along.
    carrier: Option<EntityId>,
    hips: u32,
    /// Where the clip is planted in the world.
    at: Vec3,
    turn: Quat,
    size: Vec3,
    /// How the figure is turned on the character. Whoever steers meanwhile doesn't turn somebody who lies on the ground.
    facing: Option<Quat>,
    /// How fast the character goes to be below the hips.
    speed: Vec3,
}

impl Rising {
    fn matrix(&self) -> Affine3A {
        Affine3A::from_scale_rotation_translation(self.size, self.turn, self.at)
    }

    /// Before the physics of a tick: the character goes along.
    pub fn lead(&self, physics: &mut Physics3D) {
        if let Some(carrier) = self.carrier {
            physics.lead_character(carrier, self.speed);
        }
    }
}

fn flat(way: Vec3) -> Vec3 {
    Vec3::new(way.x, 0.0, way.z)
}

/// Both hands and both feet, the left one first.
pub(super) fn hands_and_feet(rig: &Rig, anatomy: &Anatomy) -> [End; 4] {
    let joints = &anatomy.mapping.body.joints;
    [Role::Hand(Side::Left), Role::Hand(Side::Right), Role::Foot(Side::Left), Role::Foot(Side::Right)].map(|end| {
        let Some(first) = joints.get(&end) else { return End::default() };
        let is_on_it = |role: &Role| match (end, *role) {
            (Role::Hand(side), Role::Finger(whose, ..)) | (Role::Foot(side), Role::Toes(whose)) => side == whose,
            _ => false,
        };
        let rest = joints.iter().filter(|(role, _)| is_on_it(role)).map(|(_, joint)| *joint);
        End { joints: std::iter::once(*first).chain(rest).collect(), limb: Bends::of(rig, anatomy, *first as usize) }
    })
}

fn rig_and_clip<'a>(world: &'a World, id: EntityId, clip: &str) -> Option<(&'a Rig, &'a Clip)> {
    let rig = world.resources.get::<Rigs3D>()?.get(&world.get::<NaniteMesh3D>(id)?.asset)?;
    Some((rig, rig.clip(clip).filter(|clip| clip.seconds > 0.0)?))
}

/// Seconds in which one pose can become the other with no joint faster than [`GENTLE`]. An arm that lies over the head swings
/// around its shoulder and its elbow to get to the side, which is far longer than the straight way. `matrix` goes to the world.
fn seconds_between(rig: &Rig, lies: &Pose, wanted: &Pose, matrix: &Affine3A) -> f32 {
    let (mut pose, mut now, mut last) = (Pose::default(), vec![], vec![]);
    let mut farthest = 0.0f32;
    for step in 0..=STEPS {
        let share = smooth(step as f32 / STEPS as f32);
        pose.clear();
        pose.extend(wanted.iter().zip(lies).map(|(wanted, lies)| wanted.toward(lies, share)));
        std::mem::swap(&mut now, &mut last);
        rig.joints_into(&pose, &mut now);
        let ways = now.iter().zip(&last).map(|(now, last)| matrix.transform_vector3a(now.translation - last.translation).length());
        farthest = ways.fold(farthest, f32::max);
    }
    farthest * STEPS as f32 / GENTLE
}

/// Gives the joints above the hips the places that `like` has them in, and leaves everything else where it is. In many files
/// the hips hang on a joint that lies on the ground. Where two poses have that one turned, the hips go a detour from one pose
/// to the other, although they are at the same place in both: up to 40 cm for somebody who lies the other way around.
fn hang_like(rig: &Rig, pose: &mut Pose, like: &Pose, hips: usize) {
    let above = |joint: usize| rig.joints[joint].parent.map(|parent| parent as usize);
    let chain: Vec<usize> = std::iter::successors(above(hips), |joint| above(*joint)).collect();
    let (places, wanted) = (rig.joints_of(pose), rig.joints_of(like));
    if chain.iter().any(|joint| wanted[*joint].matrix3.determinant().abs() < 1.0e-12) {
        return;
    }
    for (joint, place) in places.iter().enumerate() {
        if chain.contains(&joint) {
            pose[joint] = like[joint];
        } else if let Some(parent) = above(joint).filter(|parent| chain.contains(parent)) {
            pose[joint] = Placement::of(&(wanted[parent].inverse() * *place));
        }
    }
}

/// Takes the pose of somebody who isn't limp any more over into the clip that goes with the way they lie. `None` without
/// such a clip, and then the clips that play anyway take over at once.
pub(super) fn begin(world: &mut World, id: EntityId, lying: &Lying, face_up: bool) -> Option<Rising> {
    let ragdoll = world.get::<Ragdoll3D>(id)?;
    let name = if face_up { &ragdoll.up_from_back } else { &ragdoll.up_from_front }.clone();
    let (rig, clip) = rig_and_clip(world, id, &name)?;
    let matrix = Affine3A::from(world.world_matrix(id)?);
    if matrix.matrix3.determinant().abs() < 1.0e-12 {
        return None;
    }
    let mut first = Pose::default();
    rig.sample(clip, 0.0, &mut first);
    let fall = world.get::<Animator3D>(id)?.fall().as_ref().filter(|fall| fall.pose[0].len() == first.len())?;
    let [lies, wanted] = [&fall.pose[0], &first].map(|pose| {
        rig.joints_of(pose).into_iter().map(|place| matrix * place).collect::<Vec<Affine3A>>()
    });
    let ends = hands_and_feet(rig, world.resources.get::<Rigs3D>()?.anatomy(&world.get::<NaniteMesh3D>(id)?.asset)?);
    let hips = *lying.joints.first()?;
    let points = |places: &[Affine3A]| {
        let hips = &places[hips as usize];
        let up = lying.head.map_or(Vec3::ZERO, |head| flat((places[head as usize].translation - hips.translation).into()));
        // Somebody who sits there has no such direction, but looks somewhere.
        (up, flat(turn_of(hips) * lying.front))
    };
    let ((head, front), (first_head, first_front)) = (points(&lies), points(&wanted));
    let (from, to) = if head.length().min(first_head.length()) > LIES { (first_head, head) } else { (first_front, front) };
    let turned = Quat::from_rotation_y((from.z * to.x - from.x * to.z).atan2(from.dot(to)));
    let around = |place: Vec3| Affine3A::from_translation(place) * Affine3A::from_quat(turned);
    let origin = Vec3::from(matrix.translation);
    let after = around(origin) * Affine3A::from_mat3(matrix.matrix3.into());
    // The hips of the clip are where those of the one who lies there are, and its ground is that of the character.
    let there = turned * (Vec3::from(wanted[hips as usize].translation) - origin);
    let at = origin + flat(Vec3::from(lies[hips as usize].translation) - origin - there);
    let planted = Affine3A::from_translation(at - origin) * after;
    // What stays where it is in the world is somewhere else as seen from a figure that has turned.
    let roots: Vec<usize> = rig.joints.iter().enumerate().filter(|(_, joint)| joint.parent.is_none()).map(|(at, _)| at).collect();
    let (seen, place) = (after.inverse() * matrix, Placement::of(&(after.inverse() * planted)));
    let moved = |pose: &mut Pose, by: &Affine3A| {
        for root in &roots {
            pose[*root] = Placement::of(&(*by * pose[*root].matrix()));
        }
    };
    moved(&mut first, &place.matrix());
    let lay = fall.pose.clone().map(|mut pose| {
        moved(&mut pose, &seen);
        hang_like(rig, &mut pose, &first, hips as usize);
        pose
    });
    let seconds = seconds_between(rig, &lay[0], &first, &after).min(LONGEST);
    let carrier = carrier_of(world, id);
    if !world.set_world_matrix(id, after.into()) {
        return None;
    }
    // It lies as it did, so a picture between the two ticks must not turn it.
    world.snap(id);
    let facing = world.entity(id)?.transform3d().filter(|_| carrier != Some(id)).map(|own| own.rotation);
    let fall = world.get_mut::<Animator3D>(id)?.fall_mut().as_mut()?;
    fall.pose = lay;
    let fade = fall.fade;
    fall.up = Some(Up { clip: name, time: [0.0; 2], share: [1.0; 2], place: [place; 2], fade, holds: true, ends });
    fall.fade = fall.fade.max(seconds);
    let Placement { translation: at, rotation: turn, scale: size } = Placement::of(&planted);
    Some(Rising { carrier, hips, at, turn, size, facing, speed: Vec3::ZERO })
}

/// One tick after physics. `None` once the other clips take over.
pub(super) fn go_on(world: &mut World, id: EntityId, mut rising: Rising, dt: f32) -> Option<Rising> {
    let up = world.get::<Animator3D>(id)?.fall().as_ref()?.up.as_ref()?;
    let (rig, clip) = rig_and_clip(world, id, &up.clip)?;
    let time = up.time[0] as f32;
    if time >= clip.seconds - up.fade {
        return None;
    }
    let mut pose = Pose::default();
    rig.sample(clip, time, &mut pose);
    let hips = rising.hips as usize;
    let place = rig.joints_of(&pose).get(hips).copied()?;
    let rest = rig.joints_of(&rig.rest())[hips];
    if let Some(facing) = rising.facing
        && world.entity(id)?.transform3d()?.rotation != facing
    {
        world.entity_mut(id)?.transform3d_mut()?.rotation = facing;
    }
    let matrix = Affine3A::from(world.world_matrix(id)?);
    if matrix.matrix3.determinant().abs() < 1.0e-12 {
        return None;
    }
    let physics = world.resources.get::<Physics3D>();
    let state = rising.carrier.and_then(|carrier| physics?.character(carrier));
    // What moves below them takes them along.
    rising.at += flat(state.map_or(Vec3::ZERO, |state| state.platform_velocity)) * dt;
    rising.at.y += (matrix.translation.y - rising.at.y) * (1.0 - (-SETTLES * dt).exp());
    let planted = rising.matrix();
    // At the end the hips are above the character as they are when it stands.
    let way = (planted * place).translation - (matrix * rest).translation;
    let speed = (flat(way.into()) / dt.max(1.0e-4)).clamp_length_max(FASTEST);
    let falls = match (state, physics) {
        (Some(state), Some(physics)) if !state.on_floor => rising.speed.y + physics.gravity().y * dt,
        _ => 0.0,
    };
    rising.speed = speed + Vec3::Y * falls;
    let seen = Placement::of(&(matrix.inverse() * planted));
    let up = world.get_mut::<Animator3D>(id)?.fall_mut().as_mut()?.up.as_mut()?;
    (up.place[0], up.holds) = (seen, true);
    Some(rising)
}
