//! What the joints of a model are to its body. Clips, feet, hands, the look and a fall all go by the same answer.

use glam::Vec3;
use horizon_motion::{Body, Role, Side};

use crate::render3d::nanite::mesh3d::rig::Rig;

#[derive(Clone, Debug, PartialEq)]
pub struct Anatomy {
    pub body: Body,
    /// Which way the model looks at rest. Along -Z if nobody can tell.
    pub front: Vec3,
    /// Clips and feet for two legs don't fit it.
    pub four_legs: bool,
}

impl Anatomy {
    pub fn of(rig: &Rig) -> Self {
        let body = Body::of(rig);
        let (front, four_legs) = (body.front(rig).unwrap_or(Vec3::NEG_Z), body.has_four_legs(rig));
        Self { body, front, four_legs }
    }

    pub fn joint(&self, role: Role) -> Option<usize> {
        self.body.get(role)
    }

    /// To the left of the model. Knees bend about it, and elbows the other way.
    pub fn left(&self) -> Vec3 {
        Vec3::Y.cross(self.front)
    }

    /// The joint that a limb turns at and the one it bends at, for its end. For whatever hangs on a forearm or a shin they are those
    /// of the arm or the leg, however many joints lie between. For anything else they are the two above.
    pub fn above(&self, rig: &Rig, end: usize) -> Option<[usize; 2]> {
        let above = |joint: usize| rig.joints.get(joint)?.parent.map(|parent| parent as usize);
        for side in [Side::Left, Side::Right] {
            for (top, middle) in [(Role::UpperArm(side), Role::LowerArm(side)), (Role::UpperLeg(side), Role::LowerLeg(side))] {
                let (Some(top), Some(middle)) = (self.joint(top), self.joint(middle)) else { continue };
                if std::iter::successors(above(end), |joint| above(*joint)).any(|joint| joint == middle) {
                    return Some([top, middle]);
                }
            }
        }
        let middle = above(end)?;
        Some([above(middle)?, middle])
    }

    /// Whether a joint is that of a knee.
    pub fn is_knee(&self, joint: usize) -> bool {
        [Side::Left, Side::Right].iter().any(|side| self.joint(Role::LowerLeg(*side)) == Some(joint))
    }
}
