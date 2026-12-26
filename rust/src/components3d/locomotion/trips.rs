//! A foot that meets something on its way.
//!
//! Somebody trips over what lies around, and over the edge of a kerb when they are faster than a walk and don't see it. Stairs and
//! slopes trip nobody, as the foot placement lifts the feet onto those. What they do then goes by "Strategies for recovery from a trip in
//! early and late swing during human walking" by Eng, Winter and Patla (1994).

use glam::{Affine3A, Vec2, Vec3};

use super::balance::Stature;
use super::drives::Body;
use super::{Known, Locomotion3D, along, flat};
use crate::components3d::{Animator3D, Poses};
use crate::physics3d::{Filter, Physics3D, RigidBody3D};
use crate::scene::{EntityId, World};

/// Where the toes are in front of the ankle and above the sole, in lengths of a leg. To the side and behind there is less of a
/// foot.
const TOES: [f32; 2] = [0.17, 0.02];
/// How fast somebody goes who trips over anything, and who no longer walks. In lengths of a leg while the body topples, which is
/// 2.6 m/s for a grown person.
pub(super) const SLOWEST: f32 = 0.3;
const RUNS: f32 = 0.75;
/// Whoever looks where they go sees an edge and steps over it. Nobody does who is faster than this, in the same measure, or who
/// went another way before, or looks elsewhere, both by more than the angle with this cosine.
const SPRINTS: f32 = 2.1;
const ASIDE: f32 = 0.7;
/// Seconds after which a new way is no longer new.
const USED_TO: f32 = 0.3;
/// How fast a foot goes that is on its way, as a part of the speed of the body. One that carries stands still, or slides a little.
/// Whoever runs lifts their feet so high that they get caught only while they come down, and then a foot goes no faster than the
/// body.
const SWINGS: f32 = 0.5;
/// The normal of what a foot runs against points up by less than this.
const STEEP: f32 = 0.5;
/// How high above the ground something is that a foot can get caught on, and how much higher than the toes it has to be. In
/// lengths of a leg.
const HIGH: [f32; 2] = [0.06, 0.5];
const CLEARS: f32 = 0.04;
/// How far behind an edge and before it one looks whether there are more of them, as on stairs, and how high those are. Right
/// before it is the step that the edge belongs to. In the same measure.
const BEHIND: f32 = 0.55;
const BEFORE: f32 = 0.1;
const GOES_UP: f32 = 0.06;
/// Something loose that is lighter than this is kicked away. In weights of the body.
const LIGHT: f32 = 0.04;
/// How much faster somebody who walks falls ahead than they went, in the measure of `SLOWEST`, and how much of what they can
/// catch at all that makes at most.
const THROWS: f32 = 0.3;
const CATCHES: f32 = 0.95;
/// Whoever runs goes on with less of their speed and bends over, as far as somebody whose body is so many lengths of a leg ahead
/// of their feet.
const SLOWS: f32 = 0.25;
const BENDS: f32 = 0.9;
/// How fast that is at most without a fall, for nobody's and for the best skill, over something without any height. In the
/// measure of `SLOWEST`.
const HOLDS: [f32; 2] = [1.25, 2.85];
/// Seconds in which nobody trips again.
const WARY: f32 = 3.5;

/// Where both ankles were in the last tick, for the way they go.
#[derive(Clone, Copy, Debug, Default, PartialEq, serde::Serialize, serde::Deserialize)]
pub(super) struct Toes(Option<[Vec3; 2]>);

/// What a foot has met.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Meets {
    /// Where the ankle is.
    pub ankle: Vec3,
    /// The top of it, seen from the ground that the body stands on, in metres.
    pub high: f32,
}

impl Toes {
    /// Looks along the way of both feet in this tick. `heavy` is what the body weighs, in kilograms, `low` how many metres the sole
    /// is below the ankle, and `sees` whether somebody steps over what has been there all along.
    pub fn go_on(
        &mut self,
        world: &World,
        (id, body, stature, [heavy, low]): (EntityId, &Body, &Stature, [f32; 2]),
        ankles: [Vec3; 2],
        (velocity, sees): (Vec2, bool),
        dt: f32,
    ) -> Option<Meets> {
        // Whatever it stands on takes both feet along.
        let platform = body.state.map_or(Vec3::ZERO, |state| state.platform_velocity) * dt;
        let before = self.0.replace(ankles)?.map(|ankle| ankle + platform);
        let (way, speed, leg) = (velocity.normalize_or_zero(), velocity.length(), stature.leg);
        let physics = world.resources.get::<Physics3D>()?;
        let toes = along(way) * TOES[0] * (0.7 + 0.3 * way.dot(body.front)) * leg - Vec3::Y * (low - TOES[1] * leg).max(0.0);
        let ground = body.at.y;
        let filter = Filter { exclude: Some(id), ..Default::default() };
        (0..2).find_map(|foot| {
            let went = flat(ankles[foot] - before[foot]);
            // Not one that stands, and not one that was put somewhere else.
            if dt <= 0.0 || went.dot(way) < speed * SWINGS * dt || went.length() > 0.5 * leg {
                return None;
            }
            let hit = physics.raycast(before[foot] + toes, along(went), went.length() + 0.03 * leg, filter)?;
            if hit.distance <= 0.0 || hit.normal.y > STEEP {
                return None;
            }
            let is_loose = world.get::<RigidBody3D>(hit.entity).is_some();
            let is_light = is_loose && physics.weight(hit.entity).is_some_and(|weight| weight < LIGHT * heavy);
            if is_light || !is_loose && (sees || speed < RUNS * stature.fast()) {
                return None;
            }
            // How high it is so many lengths of a leg behind the edge. Nothing is seen from inside of a wall.
            let height = |behind: f32| {
                let from = (hit.point + along(way) * behind * leg).with_y(ground + leg);
                let below = physics.raycast(from, Vec3::NEG_Y, leg * 1.5, filter).filter(|below| below.distance > 0.0)?;
                Some(below.point.y - ground)
            };
            let high = height(0.02)?;
            let is_edge = (HIGH[0] * leg..HIGH[1] * leg).contains(&high) && ground + high > hit.point.y + CLEARS * leg;
            let is_stairs = !is_loose
                && (height(BEHIND).is_some_and(|next| next > high + GOES_UP * leg)
                    || height(-BEHIND).is_some_and(|last| last < height(-BEFORE).unwrap_or(0.0).max(0.0) - GOES_UP * leg));
            (is_edge && !is_stairs).then_some(Meets { ankle: ankles[foot], high })
        })
    }
}

/// Where the clips have both ankles in the world.
pub(super) fn feet_at(animator: &Animator3D, known: &Known, matrix: &Affine3A) -> Option<[Vec3; 2]> {
    let joints = known.joints.as_ref()?;
    let mut made = Poses::default();
    animator.clips_some(&known.rig, 1.0, &mut made, |joint| known.carriers.get(joint) == Some(&true));
    let places = known.rig.joints_of(&made.pose);
    let [left, right] = joints.legs.map(|leg| Some(matrix.transform_point3(places.get(leg.end() as usize)?.translation.into())));
    Some([left?, right?])
}

impl Locomotion3D {
    /// Whether it looks where it goes. `looks` is the way to what its head is turned to.
    pub(super) fn sees_its_way(&mut self, stature: &Stature, looks: Option<Vec2>, dt: f32) -> bool {
        let now = &mut self.now;
        let way = now.velocity.normalize_or_zero();
        let before = now.course.normalize_or(way);
        now.course += (way - now.course) * (1.0 - (-dt / USED_TO).exp());
        let eyes = looks.map_or(stature.front, |way| way.normalize_or(stature.front));
        now.velocity.length() < SPRINTS * stature.fast() && before.dot(way) > ASIDE && eyes.dot(way) > ASIDE
    }

    /// A foot of somebody on their way gets stuck on something that is so high. Gives whether they can't stay on their feet, which
    /// never happens to one who was told to trip.
    pub(super) fn trips_over(&mut self, stature: &Stature, high: f32, told: bool) -> bool {
        let now = &mut self.now;
        let (way, speed, fast) = (now.velocity.normalize_or(stature.front), now.velocity.length(), stature.fast());
        now.wary = WARY;
        if speed < RUNS * fast {
            let most = (stature.catches(way) * CATCHES - speed).max(0.0);
            now.lost.velocity = now.velocity;
            now.lost.push(way * (THROWS * fast).min(most), stature);
            return false;
        }
        now.bent = way * BENDS;
        now.swept -= way * speed * SLOWS;
        let holds = HOLDS[0] + (HOLDS[1] - HOLDS[0]) * stature.skill;
        !told && speed > holds * (1.0 - high / stature.leg) * fast
    }
}
