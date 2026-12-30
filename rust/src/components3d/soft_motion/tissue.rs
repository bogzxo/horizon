//! What is soft on a body: each region is a weight on a spring toward its place on the skin. It stays behind when the bone under it
//! gets faster, swings past it and comes to rest, and is held back the more, the farther it goes.

use glam::{Affine3A, Mat3, Quat, Vec3};
use serde::{Deserialize, Serialize};

use super::spring::{Spring, within};
use super::{Asked, Moves, SoftBuild3D, SoftMotion3D, SoftRegion3D};
use crate::render3d::nanite::mesh3d::rig::{Rig, SoftBody, SoftPart, SoftRegion, turn_of};

const GRAVITY: f32 = 9.81;
/// Metres that somebody is high for whom the values are meant.
const HEIGHT: f32 = 1.7;
/// Metres a second by which a bone gets faster within a tick at most. More than that is a clip that was cut.
const HARDEST: f32 = 2.5;
/// Metres, and metres a second, below which it is where it belongs.
const STILL: [f32; 2] = [1.0e-4, 1.0e-3];
/// How far it goes into the body, against the way out of it.
const INWARD: f32 = 0.5;
/// How much longer it gets along its way for each reach that it goes, and at most. It gets thinner for that.
const STRETCHES: [f32; 2] = [0.35, 0.12];
/// The left one and the right one don't swing alike: by how much of itself one is faster than the other.
const APART: f32 = 0.07;
/// How much of what shakes a buttock comes from the thigh below it. So each of them feels its own foot come down.
const BESIDE: f32 = 0.3;
/// Metres of a swing below which it is damped more and more, and how much more at most, as a share. The last of it is lost in skin and clothes, and nobody
/// who stands still goes on for a second.
const CALMS: (f32, f32) = (0.012, 1.3);
/// In how many parts a tick goes for a spring that isn't the same above its place and below it.
const PARTS: usize = 4;
/// Seconds in which muscles get firm and loose again, and how much faster and less they swing then.
const TENSES: [f32; 2] = [0.4, 1.2];
const FIRMER: [f32; 2] = [0.45, 0.6];
/// Metres a second at which somebody uses all their strength.
const RUNS: f32 = 5.0;
/// How much of its limit its own weight takes at most, so that there is always some left to swing in.
const HANGS: f32 = 0.15;
/// Metres that anything goes at most, whatever a script wants.
const FARTHEST: f32 = 0.12;

/// How a part swings and how far, for one that is firm and flat and for one that is large. The limits are in metres, and nobody who
/// runs gets there by the values as they come.
struct Usual {
    hertz: [f32; 2],
    damping: f32,
    limit: [f32; 2],
    /// How much faster it swings below its place than above it, and how fast it swings to a side beside up and down.
    uneven: f32,
    aside: f32,
    /// How far it goes out of the body for each metre up. It hangs by its upper edge, so its way up and down is an arc.
    arc: f32,
    /// Whether it is a muscle.
    tenses: bool,
}

/// The chest is measured. Running at 10 km/h it goes 78 mm up and down without support, 51 mm in an everyday bra and 40 mm in a sports
/// bra (Scurr et al. 2011). It swings five times a second with 0.317 kg and a damping of 0.2 (Zhou et al. 2014), three times as fast
/// below its place as above it (Cai et al. 2018, 73.5 and 658 N/m), and to the sides nearly as far as up and down (Milligan and Scurr
/// 2015), for which it has to be softer there. The one here is a little softer than the softer of the two,
/// with which somebody of the usual size goes as far as those who ran. To the front
/// it goes 0.7 times as far as up. The trunk moves too little that way for it, and braking with each foot adds a millimetre, so nearly
/// all of it is the arc.
///
/// For the other parts nobody has published how far they go beside the bone. Their values are derived: a calf that is relaxed shakes
/// about 15 times a second, a part with more on it more slowly, and a muscle more quickly than fat.
fn usual(part: SoftPart) -> Usual {
    let of = |hertz, damping, limit, tenses| Usual { hertz, damping, limit, uneven: 1.0, aside: 1.0, arc: 0.0, tenses };
    match part {
        SoftPart::Chest => Usual { uneven: 3.0, aside: 0.7, arc: 0.6, ..of([9.0, 3.35], 0.22, [0.015, 0.09], false) },
        SoftPart::Belly => of([8.0, 4.5], 0.25, [0.02, 0.075], false),
        SoftPart::Buttocks => of([5.5; 2], 0.22, [0.055; 2], true),
        SoftPart::Thigh => of([12.0; 2], 0.25, [0.05; 2], true),
        SoftPart::Calf => of([15.0; 2], 0.3, [0.03; 2], true),
        SoftPart::UpperArm => of([6.5; 2], 0.25, [0.04; 2], true),
        SoftPart::Cheek => of([11.0; 2], 0.4, [0.01; 2], false),
        SoftPart::Neck => of([3.2; 2], 0.3, [0.08; 2], false),
    }
}

/// Kilograms of a cubic metre of it, and kilograms of the chest whose spring was measured.
const DENSITY: f32 = 980.0;
const MEASURED: f32 = 0.317;

/// How much of what it would do is left with that much support: 0.65 at a half, as in an everyday bra, and 0.5 at 0.63, as in a
/// sports bra.
fn support(cover: f32) -> f32 {
    1.0 - cover.powf(1.5)
}

/// What a build does to the limits and to how fast it swings.
fn build(build: SoftBuild3D, body: &SoftBody) -> [f32; 2] {
    const SLIM: [f32; 2] = [0.6, 1.15];
    const HEAVY: [f32; 2] = [1.5, 0.75];
    match build {
        SoftBuild3D::Slim => SLIM,
        SoftBuild3D::Muscular => [0.7, 1.3],
        SoftBuild3D::Heavy => HEAVY,
        SoftBuild3D::Older => [1.2, 0.8],
        // The waist says how heavy somebody is, but not what of it are muscles.
        SoftBuild3D::Auto if body.waist > 0.0 => {
            let waist = body.waist / body.tall;
            let share = |from: f32, to: f32| ((waist - from) / (to - from)).clamp(0.0, 1.0);
            let (slim, heavy) = (share(0.076, 0.064), share(0.084, 0.106));
            [0, 1].map(|at| 1.0 + (SLIM[at] - 1.0) * slim + (HEAVY[at] - 1.0) * heavy)
        }
        SoftBuild3D::Auto => [1.0; 2],
    }
}

/// How the regions of a model swing now, with all that somebody wrote about them.
#[derive(Clone, Copy, Debug)]
pub(super) struct Swing {
    pub spring: Spring,
    /// See [`Usual`].
    uneven: f32,
    pub aside: f32,
    arc: f32,
    pub limit: f32,
    /// How much of what the body does it feels.
    amount: f32,
    /// How far its weight pulls it, for each metre a second in a second. Firm muscles hang no higher, or it would go on for seconds.
    hangs: f32,
}

pub(super) fn swing(body: &SoftBody, region: &SoftRegion, own: &SoftMotion3D, asked: &Asked, size: f32, effort: f32) -> Option<Swing> {
    let of: &SoftRegion3D = match region.part {
        SoftPart::Chest => &own.chest,
        SoftPart::Belly => &own.belly,
        SoftPart::Buttocks => &own.buttocks,
        SoftPart::Thigh => &own.thighs,
        SoftPart::Calf => &own.calves,
        SoftPart::UpperArm => &own.arms,
        SoftPart::Cheek => &own.cheeks,
        SoftPart::Neck => &own.neck,
    };
    let sound = |value: f32, low: f32, high: f32| if value.is_finite() { value.clamp(low, high) } else { low };
    let usual = usual(region.part);
    // The belly has its values for slim and heavy already, by the waist or by what somebody says.
    let full = match (region.part, own.build) {
        (SoftPart::Belly, SoftBuild3D::Slim | SoftBuild3D::Muscular) => 0.0,
        (SoftPart::Belly, SoftBuild3D::Heavy) => 1.0,
        (SoftPart::Belly, SoftBuild3D::Older) => region.full.max(0.4),
        _ => region.full.clamp(0.0, 1.0),
    };
    let mix = |two: [f32; 2]| two[0] + (two[1] - two[0]) * full;
    let [further, faster] = match region.part {
        SoftPart::Belly => [1.0; 2],
        // How large a chest is says the mesh. What a build adds to that is less than for the rest.
        SoftPart::Chest => build(own.build, body).map(|by| 1.0 + (by - 1.0) * 0.5),
        _ => build(own.build, body),
    };
    // Something twice as large swings slower and goes further.
    let tall = (body.tall * size / HEIGHT).clamp(0.05, 20.0);
    let side = match region.is_left {
        Some(true) => sound(of.left, 0.0, 2.0),
        Some(false) => sound(of.right, 0.0, 2.0),
        None => 1.0,
    };
    let cover = sound(of.cover, 0.0, 1.0);
    let limit = of.limit.map_or(mix(usual.limit) * further * tall, |limit| sound(limit, 0.0, FARTHEST * tall));
    let amount = asked.amount * sound(of.amount, 0.0, 3.0) * side * support(cover);
    if limit < STILL[0] || amount < 1.0e-3 {
        return None;
    }
    let tense = if usual.tenses { effort * sound(own.tension, 0.0, 1.0) } else { 0.0 };
    // The mass of somebody of the height that the values are for.
    let mass = (region.volume * DENSITY * (size / tall).powi(3)).clamp(0.01, 20.0);
    let slow = if region.part == SoftPart::Chest { (MEASURED / mass.clamp(0.1, 1.0)).sqrt() } else { 1.0 };
    let hertz = of.stiffness.map_or(mix([usual.hertz[0], usual.hertz[1] * slow]) * faster / tall.sqrt(), |hertz| sound(hertz, 1.0, 20.0));
    // The same spring with something else on it.
    let hertz = of.mass.map_or(hertz, |own| hertz * (mass * tall.powi(3) / sound(own, 0.01, 50.0)).sqrt());
    let turns = Spring::new(hertz, 1.0).turns();
    let hertz = hertz * (1.0 + FIRMER[0] * tense) * match region.is_left {
            Some(true) => 1.0 + APART * 0.5,
            Some(false) => 1.0 - APART * 0.5,
            None => 1.0,
        };
    let damping = of.damping.map_or(usual.damping, |damping| sound(damping, 0.05, 1.0)) * (1.0 + FIRMER[1] * tense);
    Some(Swing {
        spring: Spring::new(hertz, damping + (1.0 - damping).max(0.0) * cover.powi(4)),
        uneven: 1.0 + (usual.uneven - 1.0) * full,
        aside: 1.0 + (usual.aside - 1.0) * full,
        arc: usual.arc * full,
        limit,
        amount,
        hangs: amount * sound(of.gravity, 0.0, 2.0) / (turns * turns),
    })
}

impl Swing {
    /// One tick. `down` is where its weight pulls it at rest and `out` the way out of the body, both in the axes of the world.
    fn go_on(&self, now: [Vec3; 2], rests: Vec3, [out, down]: [Vec3; 2], dt: f32) -> [Vec3; 2] {
        // How far it still swings, with what is in its speed.
        let far = now[0].distance(rests).hypot(now[1].length() / self.spring.turns());
        let damping = self.spring.damping * (1.0 + CALMS.1 * (1.0 - far / CALMS.0).max(0.0));
        let own = Spring::new(self.spring.hertz, damping);
        if self.uneven == 1.0 && self.aside == 1.0 {
            return own.go_on(now, rests, dt);
        }
        let of = |by: f32| Spring::new(own.hertz * by, damping);
        // Half of a swing above and half of it below take as long as a whole one of an even spring.
        let (above, below, beside) = (of((1.0 + 1.0 / self.uneven) * 0.5), of((1.0 + self.uneven) * 0.5), of(self.aside));
        let out = out.reject_from_normalized(down).normalize_or(down.any_orthonormal_vector());
        let left = down.cross(out);
        let along = |[at, speed]: [Vec3; 2], way: Vec3| [way * (at - rests).dot(way), way * speed.dot(way)];
        (0..PARTS).fold(now, |now, _| {
            let high = along(now, down);
            let upright = if high[0].dot(down) < 0.0 { above } else { below };
            let dt = dt / PARTS as f32;
            let all = [upright.go_on(high, Vec3::ZERO, dt), own.go_on(along(now, out), Vec3::ZERO, dt), beside.go_on(along(now, left), Vec3::ZERO, dt)];
            [rests + all[0][0] + all[1][0] + all[2][0], all[0][1] + all[1][1] + all[2][1]]
        })
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
struct Shake {
    /// Where the place was that shakes it, and how fast that went. `None` until somebody can know.
    was: Option<Vec3>,
    speed: Option<Vec3>,
    /// How far it is from there and how fast it goes beside it, in the axes of the world.
    off: [Vec3; 2],
    /// What one sees of it, in units of the model and in the axes of its joint. Now, and one tick before.
    shown: [Vec3; 2],
}

/// The soft parts of a body in motion. It belongs to an [`Animator3D`](crate::components3d::Animator3D).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub(super) struct Shakes {
    regions: Vec<Shake>,
    /// How firm the muscles are.
    effort: f32,
}

impl Shakes {
    pub fn new(body: &SoftBody) -> Self {
        Self { regions: vec![Shake::default(); body.regions.len()], effort: 0.0 }
    }

    pub fn is_of(&self, body: &SoftBody) -> bool {
        self.regions.len() == body.regions.len()
    }

    pub fn forget(&mut self) {
        self.regions.iter_mut().for_each(|shake| *shake = Shake::default());
    }

    pub fn hold(&mut self) {
        self.regions.iter_mut().for_each(|shake| (shake.shown[1], shake.was, shake.speed) = (shake.shown[0], None, None));
    }

    pub fn is_moving(&self) -> bool {
        self.regions.iter().any(|shake| shake.shown[0] != shake.shown[1])
    }

    /// One tick. `places` are the joints as they are shown at its end, and `matrix` is the one of the model.
    pub fn go_on(&mut self, body: &SoftBody, places: &[Affine3A], matrix: &Affine3A, moves: &Moves, own: &SoftMotion3D, asked: &Asked) {
        let dt = moves.dt;
        let goal = if moves.is_aloft { 1.0 } else { (moves.speed / RUNS).min(1.0) };
        let near = 1.0 - (-dt / TENSES[usize::from(goal < self.effort)]).exp();
        self.effort += (goal - self.effort) * near;
        if goal == 0.0 && self.effort < 1.0e-3 {
            self.effort = 0.0;
        }
        for (shake, region) in self.regions.iter_mut().zip(&body.regions) {
            let place = places[region.joint as usize];
            let mut at = matrix.transform_point3(place.transform_point3(region.middle));
            if let Some((joint, middle)) = region.beside {
                at = at.lerp(matrix.transform_point3(places[joint as usize].transform_point3(middle)), BESIDE);
            }
            let turn = turn_of(&(*matrix * place));
            let Some(swing) = swing(body, region, own, asked, moves.size, self.effort).filter(|_| at.is_finite()) else {
                *shake = Shake { shown: [Vec3::ZERO, shake.shown[0]], ..Shake::default() };
                continue;
            };
            let is_new = shake.was.is_none() && shake.off == [Vec3::ZERO; 2];
            let speed = shake.was.replace(at).map(|was| (at - was) / dt);
            let gets = speed.zip(std::mem::replace(&mut shake.speed, speed)).map_or(Vec3::ZERO, |(now, before)| now - before);
            // The model has its weight in it already. Only what its weight pulls to another side now is new.
            let weight = Vec3::NEG_Y - turn * region.down;
            let rests = within(weight * GRAVITY * swing.hangs, swing.limit * HANGS);
            let speed = shake.off[1] - gets.clamp_length_max(HARDEST) * swing.amount;
            // One that nobody has seen yet, or that was put somewhere else, hangs there already.
            let ways = [turn * region.out, turn * region.down];
            let mut now = if is_new { [rests, Vec3::ZERO] } else { swing.go_on([shake.off[0], speed], rests, ways, dt) };
            // Beyond what anybody sees of it, it doesn't go on.
            let far = swing.limit * 3.0;
            if now[0].length_squared() > far * far {
                let way = now[0].normalize();
                now = [way * far, now[1] - way * now[1].dot(way).max(0.0)];
            }
            if now[0].distance_squared(rests) < STILL[0] * STILL[0] && now[1].length_squared() < STILL[1] * STILL[1] {
                now = [rests, Vec3::ZERO];
            }
            shake.off = now;
            let [out, down] = ways;
            let seen = now[0] - out * now[0].dot(out).min(0.0) * (1.0 - INWARD);
            let seen = within(seen - out.reject_from_normalized(down) * seen.dot(down) * swing.arc, swing.limit);
            let seen = turn.inverse() * seen / moves.size;
            let seen = if seen.is_finite() { seen } else { Vec3::ZERO };
            shake.shown = [seen, if is_new { seen } else { shake.shown[0] }];
        }
    }

    /// Moves the bones of a mesh that stand for something soft. `places` are the joints in the pose, and `bones` what each bone does
    /// to the mesh. Those that aren't moved do the very same as the bone beside them.
    pub fn bend(&self, rig: &Rig, alpha: f32, strength: f32, places: &[Affine3A], bones: &mut [Affine3A]) {
        for (shake, region) in self.regions.iter().zip(&rig.soft.regions) {
            let off = shake.shown[1].lerp(shake.shown[0], alpha) * strength;
            if off == Vec3::ZERO {
                continue;
            }
            let Some(place) = places.get(region.joint as usize) else { continue };
            let off = turn_of(place) * off;
            let moved = pushed(place.transform_point3(region.middle), off, region.reach);
            for bone in &region.bones {
                if let Some(bone) = bones.get_mut(usize::from(*bone)) {
                    *bone = moved * *bone;
                }
            }
        }
    }

    /// Where a region is on its spring, before what one sees of it is limited.
    #[cfg(test)]
    pub fn swings(&self, number: usize) -> Vec3 {
        self.regions[number].off[0]
    }

    /// How far out of the body, to a side and up a region is from its place, as one sees it.
    #[cfg(test)]
    pub fn along(&self, rig: &Rig, number: usize) -> Vec3 {
        let (region, shown) = (&rig.soft.regions[number], self.regions[number].shown[0]);
        let out = region.out.reject_from(region.down).normalize();
        Vec3::new(shown.dot(out), shown.dot(region.down.cross(out)), -shown.dot(region.down))
    }

    /// How far each region is from its place, in metres for a model of this size.
    #[cfg(test)]
    pub fn far(&self, size: f32) -> Vec<f32> {
        self.regions.iter().map(|shake| shake.shown[0].length() * size).collect()
    }
}

/// Moves something that is `reach` large round a place, and makes it longer along its way and thinner across, so that it stays as
/// large as it is.
fn pushed(middle: Vec3, off: Vec3, reach: f32) -> Affine3A {
    let far = off.length();
    let long = 1.0 + (far / reach.max(1.0e-6) * STRETCHES[0]).min(STRETCHES[1]);
    let thin = long.sqrt().recip();
    let along = Quat::from_rotation_arc(Vec3::X, off / far.max(1.0e-12));
    let turn = Mat3::from_quat(along);
    let size = turn * Mat3::from_diagonal(Vec3::new(long, thin, thin)) * turn.transpose();
    Affine3A::from_mat3_translation(size, middle + off - size * middle)
}
