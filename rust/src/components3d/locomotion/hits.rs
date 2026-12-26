//! Limbs that give way where something hits them, and come back.
//!
//! Between the place of the hit and the hips each joint gets a damped spring, as in "Dynamic response for motion capture
//! animation" by Zordan and others (2005). There are no bodies for it in the physics, and the clip goes on below it. All of it
//! is in the space of the model.

use glam::{Affine3A, Vec3};
use horizon_motion::Role;
use serde::{Deserialize, Serialize};

use super::drives::Body;
use super::{Known, Locomotion3D};
use crate::components3d::{Anatomy, Animator3D, Poses};
use crate::render3d::nanite::mesh3d::rig::{Rig, turn_of};
use crate::scene::{EntityId, World};

/// How quickly a joint comes back, by the second, and how much of its swing is damped away. 1 is without any swing.
const BACK: f32 = 13.0;
const DAMPED: f32 = 0.65;
/// Radians a second at which a joint is set off at most, and how far it gives way at most.
const FASTEST: f32 = 13.0;
const FARTHEST: f32 = 0.8;
/// How much a leg that somebody stands on gives way, against all other limbs.
const STANDS: f32 = 0.35;

/// How heavy everything beyond a joint is, against the whole body, and how far that is from the joint on average, in lengths of
/// a leg. From "Biomechanics and motor control of human movement" by Winter.
fn beyond(role: Role) -> Option<(f32, f32)> {
    Some(match role {
        Role::Spine(_) => (0.45, 0.45),
        Role::Neck(_) => (0.081, 0.25),
        Role::Head => (0.081, 0.16),
        Role::UpperArm(_) => (0.05, 0.42),
        Role::LowerArm(_) => (0.022, 0.24),
        Role::Hand(_) => (0.006, 0.1),
        Role::UpperLeg(_) => (0.161, 0.55),
        Role::LowerLeg(_) => (0.061, 0.32),
        _ => return None,
    })
}

/// A joint that gives way, as an axis with the angle for its length, and how fast that changes.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
struct Gives {
    joint: u32,
    turned: Vec3,
    speed: Vec3,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub(super) struct Hits(Vec<Gives>);

impl Hits {
    /// Something hits the limb that is nearest to a place, or the chest. `places` are the joints as they are now, and `by` is
    /// the push divided by the mass of the whole body, in units of the model a second.
    pub fn hit(&mut self, rig: &Rig, anatomy: &Anatomy, places: &[Affine3A], leg: f32, by: Vec3, at: Option<Vec3>) {
        let joints = &anatomy.mapping.body.joints;
        let of = |role: &Role| joints.get(role).map(|joint| *joint as usize).filter(|joint| *joint < places.len());
        let place = |joint: usize| Vec3::from(places[joint].translation);
        let parts = || joints.keys().filter(|role| beyond(**role).is_some());
        // Each reaches from its joint to the next one of the body below it, the last ones on in the same way.
        let end = |role: &Role| {
            let next = match *role {
                Role::Spine(number) => of(&Role::Spine(number + 1)).or_else(|| of(&Role::Neck(0))).or_else(|| of(&Role::Head)),
                Role::Neck(number) => of(&Role::Neck(number + 1)).or_else(|| of(&Role::Head)),
                Role::UpperArm(side) => of(&Role::LowerArm(side)),
                Role::LowerArm(side) => of(&Role::Hand(side)),
                Role::UpperLeg(side) => of(&Role::LowerLeg(side)),
                Role::LowerLeg(side) => of(&Role::Foot(side)),
                _ => None,
            };
            next.map(place)
        };
        let far = |role: &Role, at: Vec3| {
            let Some(begin) = of(role).map(place) else { return f32::MAX };
            let way = end(role).map_or(Vec3::Y * 0.2 * leg * f32::from(*role == Role::Head), |end| end - begin);
            let along = ((at - begin).dot(way) / way.length_squared().max(1.0e-9)).clamp(0.0, 1.0);
            at.distance(begin + way * along)
        };
        let chest = || parts().filter(|role| matches!(role, Role::Spine(_))).max();
        let hit = match at {
            Some(at) => parts().min_by(|a, b| far(a, at).total_cmp(&far(b, at))),
            None => chest(),
        };
        let Some(hit) = hit.and_then(of) else { return };
        let at = at.unwrap_or_else(|| place(hit) + Vec3::Y * 0.15 * leg);
        let above = |joint: usize| rig.joints.get(joint)?.parent.map(|parent| parent as usize);
        let chain: Vec<usize> = std::iter::successors(Some(hit), |joint| above(*joint)).collect();
        let spines = parts().filter(|role| matches!(role, Role::Spine(_))).count().max(1) as f32;
        for role in parts() {
            let (Some(joint), Some((heavy, long))) = (of(role), beyond(*role)) else { continue };
            if !chain.contains(&joint) {
                continue;
            }
            let share = match role {
                Role::Spine(_) => 1.0 / spines,
                Role::UpperLeg(_) | Role::LowerLeg(_) => STANDS,
                _ => 1.0,
            };
            let speed = (at - place(joint)).cross(by) / (heavy * (long * leg).powi(2)).max(1.0e-9);
            // Muscles hold against the hardest hits, so that nothing turns faster than this.
            let speed = speed.normalize_or_zero() * FASTEST * (1.0 - (-speed.length() / FASTEST).exp()) * share;
            match self.0.iter_mut().find(|gives| gives.joint == joint as u32) {
                Some(gives) => gives.speed = (gives.speed + speed).clamp_length_max(FASTEST),
                None => self.0.push(Gives { joint: joint as u32, turned: Vec3::ZERO, speed }),
            }
        }
    }

    pub fn go_on(&mut self, dt: f32) {
        self.0.retain_mut(|Gives { turned, speed, .. }| {
            *speed -= (*turned * BACK * BACK + *speed * 2.0 * DAMPED * BACK) * dt;
            *turned = (*turned + *speed * dt).clamp_length_max(FARTHEST);
            turned.length() > 1.0e-3 || speed.length() > 1.0e-2
        });
    }

    /// Every joint that isn't where the clip has it, and how it is turned beside that.
    pub fn turned(&self) -> impl Iterator<Item = (u32, Vec3)> + '_ {
        self.0.iter().map(|gives| (gives.joint, gives.turned))
    }
}

impl Locomotion3D {
    /// Something hits the model at a place in the world, or at its chest, and would make the whole body faster by so many metres
    /// a second.
    pub(super) fn is_hit(&mut self, world: &World, (model, body, known): (EntityId, &Body, &Known), by: Vec3, at: Option<Vec3>) {
        let Some(animator) = world.get::<Animator3D>(model).filter(|_| known.leg > 0.0) else { return };
        let mut made = Poses::default();
        animator.pose(&known.rig, 1.0, &mut made);
        let places = known.rig.joints_of(&made.pose);
        let by = turn_of(&body.matrix).inverse() * by / body.size;
        let at = at.map(|at| body.matrix.inverse().transform_point3(at));
        self.now.hits.hit(&known.rig, &known.anatomy, &places, known.leg, by, at);
    }
}

#[cfg(test)]
mod tests {
    use glam::Quat;

    use super::*;
    use crate::components3d::somebody_for_tests;

    fn hit(by: Vec3, at: Option<Vec3>) -> (Hits, std::sync::Arc<Rig>) {
        let rig = somebody_for_tests();
        let anatomy = Anatomy::of(&rig);
        let mut hits = Hits::default();
        hits.hit(&rig, &anatomy, &rig.joints_of(&rig.rest()), 0.82, by, at);
        (hits, rig)
    }

    fn turned(hits: &Hits, rig: &Rig, name: &str) -> Vec3 {
        let turned = hits.turned().find(|(joint, _)| rig.joints[*joint as usize].name.ends_with(name));
        turned.map_or(Vec3::ZERO, |turned| turned.1)
    }

    #[test]
    fn a_limb_gives_way_where_it_is_hit_and_comes_back() {
        // A fist in the face, 20 Ns on 70 kg. It looks along -Z.
        let (mut hits, rig) = hit(Vec3::Z * 0.28, Some(Vec3::new(0.0, 1.68, -0.1)));
        let (mut most, mut when) = (0.0, 0);
        for tick in 0..60 {
            hits.go_on(1.0 / 60.0);
            let far = turned(&hits, &rig, "Head").length();
            if far > most {
                (most, when) = (far, tick);
                let up = Quat::from_scaled_axis(turned(&hits, &rig, "Head")) * Vec3::Y;
                assert!(up.z > 0.0, "the head goes to the back: {up}");
            }
            assert_eq!(turned(&hits, &rig, "LeftArm"), Vec3::ZERO, "the arms weren't hit");
        }
        assert!((0.12..0.6).contains(&most) && when < 12, "{most} after {when} ticks");
        assert!(turned(&hits, &rig, "Head").length() < 0.01, "back again after a second");
    }

    #[test]
    fn the_nearer_to_the_hips_the_less_it_gives_way() {
        let (mut hits, rig) = hit(Vec3::Z * 0.28, Some(Vec3::new(-0.6, 1.43, -0.05)));
        (0..5).for_each(|_| hits.go_on(1.0 / 60.0));
        let [forearm, arm, chest] = ["LeftForeArm", "LeftArm", "Spine2"].map(|name| turned(&hits, &rig, name).length());
        assert!(forearm > 0.05 && arm > chest && chest > 0.0, "{forearm} {arm} {chest}");
        assert_eq!(turned(&hits, &rig, "RightArm"), Vec3::ZERO);
        // Without a place it is the chest.
        let (mut hits, rig) = hit(Vec3::Z * 0.57, None);
        (0..5).for_each(|_| hits.go_on(1.0 / 60.0));
        assert!(turned(&hits, &rig, "Spine2").length() > 0.01 && turned(&hits, &rig, "Head") == Vec3::ZERO);
    }
}
