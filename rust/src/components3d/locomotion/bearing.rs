//! What somebody's legs, trunk, arms and feet do beside their clips.

use glam::{Quat, Vec3};
use horizon_motion::{Role, Side};
use serde::{Deserialize, Serialize};

use super::super::limbs::{Bends, plant, turn_joint};
use super::super::{Anatomy, Poses};
use crate::render3d::nanite::mesh3d::rig::{Pose, Rig};

/// The joints of somebody on two legs that this is about.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(super) struct Joints {
    hips: u32,
    spine: Vec<u32>,
    arms: [Option<u32>; 2],
    pub legs: [Bends; 2],
    front: Vec3,
}

impl Joints {
    /// `None` for a model that isn't built like that.
    pub fn of(rig: &Rig, anatomy: &Anatomy) -> Option<Self> {
        let joint = |role: Role| anatomy.joint(role).map(|joint| joint as u32);
        let leg = |side: Side| Bends::of(rig, anatomy, anatomy.joint(Role::Foot(side))?);
        Some(Self {
            hips: joint(Role::Hips).filter(|_| !anatomy.four_legs)?,
            spine: (0..8).map_while(|number| joint(Role::Spine(number))).collect(),
            arms: [Side::Left, Side::Right].map(|side| joint(Role::UpperArm(side))),
            legs: [leg(Side::Left)?, leg(Side::Right)?],
            front: anatomy.front,
        })
    }
}

/// A foot that is held at a place.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub(super) struct Held {
    pub at: Vec3,
    pub turn: Quat,
}

/// Belongs to an [`Animator3D`](super::super::Animator3D). All of it is in the space of the model.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(in crate::components3d) struct Bearing {
    /// `None` for one without two legs, of which only the limbs that are hit give way.
    pub(super) joints: Option<Joints>,
    /// Now, and one tick before.
    pub(super) now: Stance,
    pub(super) before: Stance,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub(super) struct Stance {
    /// Radians by which the legs are turned to the left, and the trunk back over them.
    pub legs: f32,
    pub trunk: f32,
    /// Which way the trunk leans, as an axis with the angle for its length.
    pub lean: Vec3,
    /// Radians by which both arms are held out.
    pub arms: f32,
    /// Both feet, and how much they are held there.
    pub feet: Option<[Held; 2]>,
    pub held: f32,
    /// Joints that give way because something hit them, and how they are turned, as an axis with the angle for its length.
    pub gives: Vec<(u32, Vec3)>,
}

impl Stance {
    fn turned(&self, joint: u32) -> Option<Vec3> {
        self.gives.iter().find(|gives| gives.0 == joint).map(|gives| gives.1)
    }
}

impl Bearing {
    /// Whether the trunk leans because somebody is about to fall over.
    pub fn leans(&self) -> bool {
        self.now.lean != Vec3::ZERO
    }

    pub fn is_moving(&self) -> bool {
        self.now != self.before
    }

    /// Puts it into a pose. `places` and `moved` are room to be used again.
    pub fn apply(&self, rig: &Rig, alpha: f32, (pose, places): (&mut Pose, &mut Vec<glam::Affine3A>), moved: &mut Vec<bool>) {
        let Self { joints, now, before } = self;
        if pose.len() != rig.joints.len() {
            return;
        }
        // One that only now or only a tick before is turned comes from its place, or goes there.
        let gone = before.gives.iter().filter(|gives| now.turned(gives.0).is_none());
        for (joint, _) in now.gives.iter().chain(gone) {
            let [was, is] = [before, now].map(|stance| stance.turned(*joint).unwrap_or_default());
            turn_joint(rig, pose, *joint as usize, Quat::from_scaled_axis(was.lerp(is, alpha)));
        }
        let Some(joints) = joints else { return };
        let ends = joints.legs.map(|leg| leg.end() as usize);
        if ends.into_iter().chain([joints.hips as usize]).any(|joint| joint >= pose.len()) {
            return;
        }
        let between = |of: fn(&Stance) -> f32| of(before) + (of(now) - of(before)) * alpha;
        turn_joint(rig, pose, joints.hips as usize, Quat::from_rotation_y(between(|stance| stance.legs)));
        let pieces = joints.spine.len().max(1) as f32;
        let back = Quat::from_rotation_y(-between(|stance| stance.trunk) / pieces);
        let lean = Quat::from_scaled_axis(before.lean.lerp(now.lean, alpha) / pieces);
        for joint in &joints.spine {
            turn_joint(rig, pose, *joint as usize, lean * back);
        }
        let out = between(|stance| stance.arms);
        for (joint, out) in joints.arms.iter().zip([out, -out]) {
            if let Some(joint) = joint {
                turn_joint(rig, pose, *joint as usize, Quat::from_axis_angle(joints.front, out));
            }
        }
        let held = between(|stance| stance.held);
        if let Some(feet) = now.feet.filter(|_| held > 0.0) {
            let were = before.feet.unwrap_or(feet);
            rig.joints_into(pose, places);
            let foot = |foot: usize| {
                let (is, was) = (feet[foot], were[foot]);
                (joints.legs[foot], was.at.lerp(is.at, alpha), was.turn.slerp(is.turn, alpha), held)
            };
            plant(rig, (pose, places), moved, joints.hips as usize, [foot(0), foot(1)]);
        }
    }
}

/// Where both ankles are in the clips, in the space of the model.
pub(super) fn ankles(rig: &Rig, joints: &Joints, made: &Poses) -> Option<[Held; 2]> {
    let places = rig.joints_of(&made.pose);
    let [left, right] = joints.legs.map(|leg| {
        let place = places.get(leg.end() as usize)?;
        Some(Held { at: place.translation.into(), turn: crate::render3d::nanite::mesh3d::rig::turn_of(place) })
    });
    Some([left?, right?])
}
