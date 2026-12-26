//! Whether somebody who is pushed stays on their feet, and where the next foot has to be put down for it.
//!
//! The body is taken for a weight on a stick without weight, as in "The condition for dynamic stability" by Hof, Gazendam and
//! Sinke (2005) and "Capturability-based analysis and control of legged locomotion" by Koolen and others (2012). Such a weight
//! comes to rest over a foot that stands at its capture point: where it is, and further along by how fast it goes. All of it is
//! seen from above, with `y` for the z of the world.

use glam::Vec2;
use serde::{Deserialize, Serialize};

use super::super::limbs::smooth;

/// How high the middle of the body is, against the length of a leg.
const HIGH: f32 = 1.15;
/// How far the ground bears a foot in front of the ankle, behind it and to each side, in lengths of a leg.
const SOLE: [f32; 3] = [0.2, 0.07, 0.05];
/// How much further than the capture point somebody presses to come back over the middle between their feet.
const RIGHTS: f32 = 0.6;
/// How long a step takes, and how much shorter it is for somebody who is fast. The time counts in how long such a body takes to
/// topple, which is 0.31 s for a grown person, and the speed in lengths of a leg in that time.
const SWINGS: f32 = 0.95;
const HURRIES: f32 = 0.25;
const FAST: f32 = 0.37;
/// How far beside the way of the body a foot comes down, and how far from the other one at least. In lengths of a leg.
const BESIDE: f32 = 0.09;
const APART: f32 = 0.16;
/// See [`Stature::catches`], ahead, backwards and to the side. Tried out with the steps below, in the same measure as [`FAST`].
const CATCHES: [f32; 3] = [0.84, 0.69, 0.39];
/// A foot that the body leaves behind tips over its ball, which is so far in front of the ankle, or over another edge of the sole.
/// In lengths of a leg.
const BALL: f32 = 0.17;
const EDGE: f32 = 0.08;
/// How far from the hips it is when it begins to tip and when it is as far over as it goes, and how many radians that are.
const TIPS: [f32; 2] = [0.4, 0.9];
const OVER: f32 = 1.1;
/// How high the hips have to be over the nearest foot that bears, against a straight leg. Nobody holds themselves any lower. The
/// other foot is dragged along before it pulls them down further than the second.
const LOWEST: [f32; 2] = [0.6, 0.7];
/// How slow the body is, and how near to the middle between the feet, when it is over. In the same measures.
const RESTS: [f32; 2] = [0.012, 0.03];

/// What somebody brings with them, in metres of the world.
#[derive(Clone, Copy, Debug)]
pub(super) struct Stature {
    pub leg: f32,
    pub gravity: f32,
    /// How sure-footed they are, from 0 to 1.
    pub skill: f32,
    /// Where they look.
    pub front: Vec2,
}

impl Stature {
    /// How quickly such a body falls over, by the second.
    fn topples(&self) -> f32 {
        (self.gravity.max(0.1) / (self.leg * HIGH).max(1.0e-3)).sqrt()
    }
    fn left(&self) -> Vec2 {
        Vec2::new(self.front.y, -self.front.x)
    }
    /// Metres a second at which it goes the length of a leg while it topples.
    pub fn fast(&self) -> f32 {
        self.leg * self.topples()
    }
    /// Metres a second in a direction out of which somebody of middling skill, 0.5, only just catches themselves.
    pub fn catches(&self, toward: Vec2) -> f32 {
        let toward = toward.normalize_or(self.front);
        let (ahead, aside) = (toward.dot(self.front), toward.dot(self.left()));
        let along = ahead / if ahead > 0.0 { CATCHES[0] } else { CATCHES[1] };
        self.fast() / along.hypot(aside / CATCHES[2])
    }
    /// The edge over which a foot tips when the body is on that side of it, in lengths of a leg from the ankle.
    pub fn edge(&self, way: Vec2) -> f32 {
        (BALL * way.dot(self.front)).max(EDGE)
    }
    /// By how many radians a foot tips that is so many lengths of a leg away from the hips.
    pub fn tips(&self, far: f32) -> f32 {
        OVER * ((far - TIPS[0]) / (TIPS[1] - TIPS[0])).clamp(0.0, 1.0)
    }
    /// How high the hips are over a foot from which the body is on a side, so many lengths of a leg away, with a straight leg.
    fn hips(&self, way: Vec2, far: f32) -> f32 {
        let (edge, angle) = (self.edge(way), self.tips(far));
        let near = far - edge * (1.0 - angle.cos());
        (1.0 - near * near).max(0.0).sqrt() + edge * angle.sin()
    }
    /// Drags the foot along that is further away from the body than the other one, if it would pull the hips down too far.
    pub fn drags(&self, at: Vec2, mut feet: [Vec2; 2]) -> [Vec2; 2] {
        let foot = usize::from(feet[1].distance_squared(at) > feet[0].distance_squared(at));
        let (far, way) = (feet[foot].distance(at) / self.leg, (at - feet[foot]).normalize_or_zero());
        if self.hips(way, far) < LOWEST[1] {
            let halves = (0..12).fold((TIPS[0], far), |(near, far), _| {
                let middle = (near + far) * 0.5;
                if self.hips(way, middle) < LOWEST[1] { (near, middle) } else { (middle, far) }
            });
            feet[foot] = at - way * halves.0 * self.leg;
        }
        feet
    }
    /// Seconds until the first step begins.
    fn reacts(&self) -> f32 {
        (0.57 - 0.38 * self.skill) / self.topples()
    }
    /// How far a foot is put down from the body, in lengths of a leg.
    fn reaches(&self) -> f32 {
        0.45 + 0.3 * self.skill
    }
    /// Steps after which they give up.
    fn most_steps(&self) -> u32 {
        (self.skill * 8.0).round() as u32
    }
}

/// Somebody who has lost their balance.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub(super) struct Balance {
    /// Metres a second of the body over the ground.
    pub velocity: Vec2,
    /// Whether they are still at it.
    pub is_lost: bool,
    /// Where the body will be over the feet, seen from the middle between those, in lengths of a leg. How far they lean.
    pub off: Vec2,
    steps: u32,
    waits: f32,
}

/// What they do next.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Next {
    /// Nothing but pressing on the ground.
    Sways,
    /// Puts down a foot at a place in so many seconds. The left one is 0.
    Steps { foot: usize, to: Vec2, seconds: f32 },
    /// No step helps any more.
    Falls,
    /// They stand again.
    Rests,
}

impl Balance {
    /// Something made the body faster by so much.
    pub fn push(&mut self, by: Vec2, stature: &Stature) {
        self.velocity += by;
        if !self.is_lost {
            (self.is_lost, self.steps, self.waits) = (true, 0, stature.reacts());
        }
    }

    /// One tick of a body that is at a place over its feet. `swings` is the foot that is in the air, which bears nothing.
    pub fn go_on(&mut self, stature: &Stature, at: Vec2, feet: [Vec2; 2], swings: Option<usize>, dt: f32) -> Next {
        let topples = stature.topples();
        let ground = Ground::below(stature, (0..2).filter(|foot| swings != Some(*foot)).map(|foot| feet[foot]));
        let caught = at + self.velocity / topples;
        let middle = match swings {
            Some(foot) => feet[1 - foot],
            None => (feet[0] + feet[1]) * 0.5,
        };
        self.off = (caught - middle) / stature.leg;
        let (pressed, _) = ground.nearest(caught + (caught - middle) * RIGHTS);
        self.velocity += (at - pressed) * topples * topples * dt;
        self.waits -= dt;
        let bears = (0..2).filter(|foot| swings != Some(*foot)).map(|foot| {
            let way = at - feet[foot];
            stature.hips(way.normalize_or_zero(), way.length() / stature.leg)
        });
        if bears.fold(0.0, f32::max) < LOWEST[0] {
            return Next::Falls;
        }
        let (_, out) = ground.nearest(caught);
        if swings.is_some() || out <= 0.01 * stature.leg {
            let is_over = self.velocity.length() < RESTS[0] * stature.fast() && at.distance(middle) < RESTS[1] * stature.leg;
            if swings.is_some() || !is_over {
                return Next::Sways;
            }
            *self = Self::default();
            return Next::Rests;
        }
        if self.waits > 0.0 {
            return Next::Sways;
        }
        if self.steps >= stature.most_steps() {
            return Next::Falls;
        }
        self.steps += 1;
        let (foot, to, seconds) = self.step(stature, at, feet);
        Next::Steps { foot, to, seconds }
    }

    /// Which foot is put down where, and in how many seconds.
    fn step(&self, stature: &Stature, at: Vec2, feet: [Vec2; 2]) -> (usize, Vec2, f32) {
        let topples = stature.topples();
        let caught = at + self.velocity / topples;
        let falls = (caught - (feet[0] + feet[1]) * 0.5).normalize_or(stature.front);
        // The one further behind overtakes the other. Whoever falls to a side puts out the leg that is there.
        let suits = |foot: usize| {
            let side = if foot == 0 { stature.left() } else { -stature.left() };
            falls.dot(side) * 0.6 - feet[foot].dot(falls) / stature.leg
        };
        let foot = usize::from(suits(1) > suits(0));
        let (stands, side) = (feet[1 - foot], if foot == 0 { stature.left() } else { -stature.left() });
        let hurries = (self.velocity.length() / stature.fast() / FAST - 1.0).clamp(0.0, 1.0);
        let seconds = SWINGS * (1.0 - HURRIES * hurries) / topples;
        // Until then only the other one bears the body.
        let (pressed, _) = Ground::below(stature, [stands].into_iter()).nearest(caught);
        let grows = (topples * seconds).exp();
        let lands = pressed + (caught - pressed) * grows;
        let body = pressed + (at - pressed) * (grows + 1.0 / grows) * 0.5 + self.velocity / topples * (grows - 1.0 / grows) * 0.5;
        // The body comes to rest over the middle of the sole, which is in front of the ankle.
        let mut to = lands - stature.front * (SOLE[0] - SOLE[1]) * 0.5 * stature.leg + side * BESIDE * stature.leg;
        // The legs don't cross.
        let apart = (to - stands).dot(side);
        to += side * (APART * stature.leg - apart).max(0.0);
        (foot, body + (to - body).clamp_length_max(stature.reaches() * stature.leg), seconds)
    }
}

/// The ground that bears somebody, between all corners of their soles.
struct Ground(Vec<Vec2>);

impl Ground {
    fn below(stature: &Stature, feet: impl Iterator<Item = Vec2>) -> Self {
        let [toes, heel, side] = SOLE.map(|far| far * stature.leg);
        let (front, left) = (stature.front, stature.left());
        let sole = [front * toes + left * side, front * toes - left * side, -front * heel - left * side, -front * heel + left * side];
        let mut corners: Vec<Vec2> = feet.flat_map(|foot| sole.map(|corner| foot + corner)).collect();
        corners.sort_unstable_by(|a, b| a.x.total_cmp(&b.x).then(a.y.total_cmp(&b.y)));
        // Around it, once along its lower and once along its upper side.
        let mut around: Vec<Vec2> = vec![];
        for back in [false, true] {
            let begins = around.len();
            let mut add = |corner: Vec2| {
                while around.len() >= begins + 2 {
                    let [a, b] = [around[around.len() - 2], around[around.len() - 1]];
                    if (b - a).perp_dot(corner - b) > 0.0 {
                        break;
                    }
                    around.pop();
                }
                around.push(corner);
            };
            if back { corners.iter().rev().copied().for_each(&mut add) } else { corners.iter().copied().for_each(&mut add) }
            // The last one is the first of the other side.
            around.pop();
        }
        Self(around)
    }

    /// The place on it nearest to another, and how far that is outside of it.
    fn nearest(&self, place: Vec2) -> (Vec2, f32) {
        let edges = || self.0.iter().zip(self.0.iter().cycle().skip(1)).map(|(a, b)| (*a, *b));
        if self.0.len() > 2 && edges().all(|(a, b)| (b - a).perp_dot(place - a) >= 0.0) {
            return (place, 0.0);
        }
        let on = |(a, b): (Vec2, Vec2)| {
            let way = b - a;
            a + way * ((place - a).dot(way) / way.length_squared().max(1.0e-12)).clamp(0.0, 1.0)
        };
        let nearest = edges().map(on).min_by(|a, b| a.distance_squared(place).total_cmp(&b.distance_squared(place)));
        nearest.map_or((place, 0.0), |nearest| (nearest, nearest.distance(place)))
    }
}

/// Where a foot is that has been on its way for a share of its step, and how high above the ground, in lengths of a leg.
pub(super) fn swings(from: Vec2, to: Vec2, share: f32, leg: f32) -> (Vec2, f32) {
    let high = 0.06 + 0.1 * (from.distance(to) / leg.max(1.0e-3)).min(1.0);
    (from.lerp(to, smooth(share)), high * (share * std::f32::consts::PI).sin().max(0.0))
}

#[cfg(test)]
mod tests {
    use super::*;

    const DT: f32 = 1.0 / 60.0;

    /// What becomes of somebody who stands with both feet beside each other: how many steps they take, whether they stay on
    /// their feet, and how far they come.
    fn pushed(by: Vec2, stature: Stature) -> (u32, bool, f32) {
        let half = stature.left() * 0.12 * stature.leg;
        let (mut at, mut feet, mut swing) = (stature.front * 0.05 * stature.leg, [half, -half], None::<(usize, Vec2, Vec2, f32, f32)>);
        let (begins, mut balance, mut steps) = (at, Balance::default(), 0);
        balance.push(by, &stature);
        for _ in 0..600 {
            if let Some((foot, from, to, time, seconds)) = &mut swing {
                *time += DT;
                feet[*foot] = swings(*from, *to, *time / *seconds, stature.leg).0;
                if time >= seconds {
                    swing = None;
                }
            }
            if swing.is_none() {
                feet = stature.drags(at, feet);
            }
            match balance.go_on(&stature, at, feet, swing.map(|swing| swing.0), DT) {
                Next::Sways => {}
                Next::Steps { foot, to, seconds } => {
                    (swing, steps) = (Some((foot, feet[foot], to, 0.0, seconds)), steps + 1);
                }
                Next::Falls => return (steps, false, at.distance(begins)),
                Next::Rests => return (steps, true, at.distance(begins)),
            }
            at += balance.velocity * DT;
        }
        panic!("pushed by {by} it never ends: {balance:?} at {at}, feet {feet:?}");
    }

    fn person(skill: f32) -> Stature {
        Stature { leg: 0.84, gravity: 9.81, skill, front: Vec2::NEG_Y }
    }

    #[test]
    fn a_small_push_makes_somebody_sway_a_larger_one_step_and_a_hard_one_fall() {
        for way in (0..8).map(|at| Vec2::from_angle(at as f32 * std::f32::consts::FRAC_PI_4)) {
            let all: Vec<_> = (1..=20).map(|speed| pushed(way * speed as f32 * 0.15, person(0.5))).collect();
            println!("to {way:.1}: {all:?}");
            assert!(all[0].0 == 0 && all[0].1, "to {way}: {:?} after 0.15 m/s", all[0]);
            let steps = all.iter().filter(|(steps, stands, _)| *steps > 0 && *stands).count();
            assert!(steps >= 4, "to {way}: only {steps} pushes end in a step");
            assert!(!all[19].1, "to {way}: nobody stands 3 m/s");
            let first = all.iter().position(|(_, stands, _)| !stands).unwrap();
            assert!(first >= 6 && all[first..].iter().all(|(_, stands, _)| !stands), "to {way}: {all:?}");
        }
    }

    #[test]
    fn a_foot_that_is_left_behind_tips_and_a_far_one_is_dragged() {
        let person = Stature { leg: 1.0, ..person(0.5) };
        // Over the ball the hips stay higher than over a flat foot, which is so far away that the leg would hardly reach it.
        let flat = |far: f32| (1.0 - far * far).max(0.0).sqrt();
        assert!((person.hips(person.front, 0.3) - flat(0.3)).abs() < 1.0e-6);
        assert!(person.hips(person.front, 0.9) > flat(0.9) + 0.2 && person.hips(-person.front, 0.9) > flat(0.9));
        let feet = [Vec2::new(-0.1, 0.0), Vec2::new(0.1, 1.4)];
        let dragged = person.drags(Vec2::ZERO, feet);
        assert_eq!(dragged[0], feet[0]);
        assert!((0.8..1.0).contains(&dragged[1].length()) && dragged[1].perp_dot(feet[1]).abs() < 1.0e-5, "{dragged:?}");
        let near = [Vec2::new(-0.1, 0.0), Vec2::new(0.1, 0.6)];
        assert_eq!(person.drags(Vec2::ZERO, near), near);
        // One foot alone that far away bears nobody.
        let mut balance = Balance::default();
        balance.push(person.front * 0.5, &person);
        assert_eq!(balance.go_on(&person, Vec2::ZERO, feet, Some(0), DT), Next::Falls);
    }

    #[test]
    fn whoever_is_more_sure_footed_stands_more() {
        let most = |skill: f32| (1..=30).take_while(|speed| pushed(Vec2::Y * *speed as f32 * 0.1, person(skill)).1).count();
        let all = [0.0, 0.25, 0.5, 1.0].map(most);
        println!("{all:?}");
        assert!(all[0] >= 1 && all.windows(2).all(|two| two[0] < two[1]), "{all:?}");
    }

    #[test]
    fn it_goes_by_the_size_of_a_body() {
        // All speeds grow with the root of a length.
        for size in [0.5, 3.0f32] {
            for speed in [0.2, 0.6, 1.0, 1.6, 2.4] {
                let small = pushed(Vec2::X * speed, person(0.5));
                let large = pushed(Vec2::X * speed * size.sqrt(), Stature { leg: 0.84 * size, ..person(0.5) });
                assert_eq!(small.1, large.1, "{speed} m/s at {size} times the size: {small:?} and {large:?}");
            }
        }
    }

    #[test]
    fn the_ground_is_all_that_lies_between_the_soles() {
        let ground = Ground::below(&person(0.5), [Vec2::new(-0.2, 0.0), Vec2::new(0.2, 0.0)].into_iter());
        assert_eq!(ground.nearest(Vec2::ZERO), (Vec2::ZERO, 0.0));
        let (place, out) = ground.nearest(Vec2::new(0.0, -1.0));
        assert!(place.distance(Vec2::new(0.0, -0.168)) < 1.0e-4 && (out - 0.832).abs() < 1.0e-4, "{place} {out}");
        let (place, _) = ground.nearest(Vec2::new(5.0, 5.0));
        assert!(place.distance(Vec2::new(0.242, 0.0588)) < 1.0e-4, "{place}");
    }
}
