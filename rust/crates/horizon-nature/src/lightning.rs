//! Lightning: when it strikes, how bright each moment of it is, the shape of the bolt and when its thunder is heard.
//!
//! All of it follows from the number of a strike and the time of the weather. So two runs have the same, a game that goes back
//! has it again, and nothing of the picture or the sound has to be kept.

use std::collections::VecDeque;

use glam::Vec3;
use serde::{Deserialize, Serialize};

use crate::chance;
use crate::clouds::HEIGHT;

/// Metres a second of sound.
pub const SOUND: f32 = 343.0;
/// Seconds between two strikes that come by themselves in the worst storm, on average, and at least. Many flashes one right
/// after the other can harm people.
const EVERY: f32 = 5.0;
const AT_LEAST: f32 = 1.5;
/// Metres from the eye to those that come by themselves.
const NEAREST: f32 = 500.0;
const FARTHEST: f32 = 3_500.0;
/// Seconds that a strike is remembered, which is longer than its thunder takes from any distance at which it is heard.
const REMEMBERED: f64 = 20.0;
/// The most strikes that are remembered. A script can call more.
const MOST: usize = 24;
/// Seconds in which one of its strokes is down to a third, and after which nothing of a strike is seen, in a hard and in a soft one.
const FADES: f32 = 0.035;
const OVER: f32 = 0.4;
const OVER_SOFT: f32 = 1.2;
/// The most strokes of a strike. More than three flashes in a second are too many.
const STROKES: u32 = 3;
/// Seconds that the return stroke takes to the cloud. A real one is there in less than a thousandth of one, and nobody would see it.
const CLIMBS: f32 = 0.025;
/// The share of the height that it has at once, and over which it goes over into the leader above it.
const CLIMBS_FROM: f32 = 0.4;
const CLIMB_EDGE: f32 = 0.15;
/// How bright the leader is.
const LEADER: f32 = 0.15;
/// A strike that is asked for higher up than this share of the way to the clouds stays in them.
const UP: f32 = 0.7;
/// How bright a soft one gets.
const SOFT: f32 = 0.15;
/// Lux below the open sky from a strike right above, and the metres at which half of that is left.
const LUX: f32 = 8_000.0;
const HALF: f32 = 300.0;

/// Where a strike comes down.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub enum Ground {
    /// At this place of the world, because somebody asked for it.
    At(Vec3),
    /// So far from whoever looks. It came by itself, and nothing that changes the game may follow from it.
    FromEye(Vec3),
}

impl Ground {
    /// For an eye or an ear at this place.
    pub fn seen_from(self, eye: Vec3) -> Vec3 {
        match self {
            Self::At(place) => place,
            Self::FromEye(way) => eye + way,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Strike {
    /// No other of the same weather has it, and its shape and its strokes follow from it.
    pub number: u64,
    pub ground: Ground,
    /// The seconds of the weather when it struck.
    pub begun: f64,
}

impl Strike {
    /// Whether it goes from cloud to cloud, so that nobody sees a bolt but only the clouds that it lights from inside.
    pub fn stays_up(&self) -> bool {
        matches!(self.ground, Ground::At(place) if place.y > HEIGHT * UP)
    }

    /// Metres to it from an eye or an ear at this place. One that comes down is as near as the ground where it does.
    pub fn away(&self, from: Vec3) -> f32 {
        let way = self.ground.seen_from(from) - from;
        if self.stays_up() { way.length() } else { way.with_y(0.0).length() }
    }

    /// How bright it is so many seconds after it began, from 0 to 1. A `soft` one swells and fades once and stays far below that.
    pub fn bright(&self, passed: f32, soft: bool) -> f32 {
        if passed < 0.0 {
            return 0.0;
        }
        if soft {
            let part = passed / OVER_SOFT;
            return if part < 1.0 { SOFT * (part.sqrt() * std::f32::consts::PI).sin().max(0.0) } else { 0.0 };
        }
        if passed >= OVER {
            return 0.0;
        }
        let any = |which: u64| self.any(which);
        let strokes = 1 + (any(1) * STROKES as f32) as u32;
        let mut begins = 0.0;
        let mut bright = 0.0_f32;
        for stroke in 0..strokes.min(STROKES) {
            let of_it = u64::from(stroke);
            if stroke > 0 {
                begins += 0.05 + 0.06 * any(2 + of_it);
            }
            let strong = if stroke == 0 { 1.0 } else { 0.5 + 0.4 * any(6 + of_it) };
            if passed >= begins {
                bright = bright.max(strong * libm::expf((begins - passed) / FADES));
            }
        }
        // It ends at nothing and not at a rest.
        bright * (1.0 - passed / OVER)
    }

    /// Lux that arrive below the open sky while it is as bright as it gets, so many metres away.
    pub fn lux(away: f32) -> f32 {
        LUX / (1.0 + away.max(0.0) / HALF)
    }

    /// When its thunder is heard so many metres away, in seconds of the weather.
    pub fn heard(&self, away: f32) -> f64 {
        self.begun + f64::from(away.max(0.0) / SOUND)
    }

    /// The bolt from a cloud this many metres up, seen from where it comes down, so many seconds after it began. The main channel
    /// first, from above to below, and then its branches, each with its own forks right behind it.
    pub fn bolt(&self, height: f32, passed: f32) -> Vec<Piece> {
        let mut next = 16;
        let mut any = || {
            next += 1;
            self.any(next)
        };
        let from = Vec3::new((any() - 0.5) * 0.5 * height, height, (any() - 0.5) * 0.5 * height);
        let channel = crooked(from, Vec3::ZERO, CHANNEL, 0.1, &mut any);
        let mut pieces = Vec::with_capacity(PIECES);
        lay(&mut pieces, &channel, |along| (climbed(passed, 1.0 - along), 1.0 - 0.5 * along));
        let first_turn = any() * std::f32::consts::TAU;
        for branch in 0..BRANCHES {
            // Every other one is large and forks once more. They leave the channel one below the other and to all sides, and end in
            // the air.
            let large = branch % 2 == 0;
            let count = if large { 32 } else { 16 };
            let at = 16 + ((branch as f32 + any()) * 30.0) as usize;
            let turn = first_turn + 2.4 * branch as f32 + any();
            let far = height * if large { 0.16 + 0.16 * any() } else { 0.06 + 0.08 * any() };
            let end = aside_and_down(channel[at], turn, far, 0.6 + any());
            let strong = if large { 0.35 + 0.25 * any() } else { 0.2 + 0.2 * any() };
            // It lights up when the return stroke gets to where it leaves the channel.
            let (strong, wide) = (strong * pieces[at].strong, 0.5 * pieces[at].wide);
            let line = crooked(channel[at], end, count, 0.13, &mut any);
            let start = pieces.len();
            lay(&mut pieces, &line, |along| (strong * (1.0 - along), wide * (1.0 - 0.7 * along)));
            if !large {
                continue;
            }
            let side = if any() < 0.5 { 1.0 } else { -1.0 };
            for (fork, side) in [side, -side].into_iter().enumerate() {
                let at = 6 + ((fork as f32 + any()) * 9.0) as usize;
                let turn = turn + side * (0.6 + 0.6 * any());
                let far = far * (0.25 + 0.2 * any());
                let end = aside_and_down(line[at], turn, far, 0.5 + any());
                let Piece { strong, wide, .. } = pieces[start + at];
                let line = crooked(line[at], end, 8, 0.13, &mut any);
                lay(&mut pieces, &line, |along| (0.7 * strong * (1.0 - along), 0.6 * wide * (1.0 - 0.7 * along)));
            }
        }
        pieces
    }

    fn any(&self, which: u64) -> f32 {
        chance(self.number.wrapping_mul(0x1_0000).wrapping_add(which)) as f32
    }
}

/// The pieces of the main channel, a few metres each, and how many branches leave it.
const CHANNEL: usize = 256;
const BRANCHES: usize = 6;
/// The pieces of a bolt: the main channel, three branches of 32 with two forks of 8 each, and three branches of 16.
pub const PIECES: usize = CHANNEL + BRANCHES / 2 * (32 + 2 * 8 + 16);

/// A straight piece of a bolt, in metres.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Piece {
    pub from: Vec3,
    pub to: Vec3,
    /// How bright it is, 1 for the main channel.
    pub strong: f32,
    /// How wide it is, 1 for the main channel where it leaves the cloud.
    pub wide: f32,
}

/// How bright the main channel is at this share of its way up, so many seconds after the strike began. The return stroke climbs from
/// the ground to the cloud, and above it there is only the faint leader that came down before it.
fn climbed(passed: f32, up: f32) -> f32 {
    let top = CLIMBS_FROM + (1.0 + CLIMB_EDGE - CLIMBS_FROM) * passed / CLIMBS;
    LEADER + (1.0 - LEADER) * ((top - up) / CLIMB_EDGE).clamp(0.0, 1.0)
}

/// Midpoint displacement: a line that is bent in its middle by `rough` of its length at most, and each half of it again. `pieces`
/// is a power of two. The bends shrink a little less than the pieces do, so it is rough at every scale.
fn crooked(from: Vec3, to: Vec3, pieces: usize, rough: f32, any: &mut impl FnMut() -> f32) -> Vec<Vec3> {
    let mut line = vec![Vec3::ZERO; pieces + 1];
    (line[0], line[pieces]) = (from, to);
    let mut step = pieces;
    let mut aside = from.distance(to) * rough;
    while step > 1 {
        for start in (0..pieces).step_by(step) {
            let middle = (line[start] + line[start + step]) * 0.5;
            let bend = Vec3::new(any() - 0.5, (any() - 0.5) * 0.4, any() - 0.5) * 2.0 * aside;
            line[start + step / 2] = middle + bend;
        }
        step /= 2;
        aside *= 0.57;
    }
    line
}

/// Where a branch ends that goes `far` to one side and `down` times as far down, but not into the ground.
fn aside_and_down(start: Vec3, turn: f32, far: f32, down: f32) -> Vec3 {
    start + Vec3::new(libm::cosf(turn), 0.0, libm::sinf(turn)) * far - Vec3::Y * (far * down).min(start.y * 0.9)
}

/// Adds a line. `looks` says how bright and how wide it is at a share of its length.
fn lay(pieces: &mut Vec<Piece>, line: &[Vec3], looks: impl Fn(f32) -> (f32, f32)) {
    let count = (line.len() - 1) as f32;
    pieces.extend(line.windows(2).enumerate().map(|(at, ends)| {
        let (strong, wide) = looks(at as f32 / count);
        Piece { from: ends[0], to: ends[1], strong, wide }
    }));
}

/// The strikes of a weather.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Lightning {
    /// How many there were.
    count: u64,
    /// How often it was asked by chance whether one comes.
    asked: u64,
    strikes: VecDeque<Strike>,
}

impl Lightning {
    /// One step on. `seconds` is the time of the weather after it, and `often` from 0 for none to 1 says how many come by
    /// themselves.
    pub(crate) fn step(&mut self, seconds: f64, dt: f32, often: f32) {
        self.strikes.retain(|strike| seconds - strike.begun < REMEMBERED);
        if often <= 0.0 {
            return;
        }
        if self.strikes.back().is_some_and(|last| seconds - last.begun < f64::from(AT_LEAST)) {
            return;
        }
        // What the pause takes away is made up for, so that it is `EVERY` on average.
        if self.any(0) < dt * often / (EVERY - AT_LEAST * often) {
            self.strike_somewhere(seconds);
        }
    }

    fn any(&mut self, which: u64) -> f32 {
        self.asked += u64::from(which == 0);
        chance(self.asked.wrapping_mul(8).wrapping_add(which) ^ 0x7468_756e_6465_7200) as f32
    }

    /// Around whoever looks, as those do that come by themselves.
    pub(crate) fn strike_somewhere(&mut self, seconds: f64) {
        self.any(0);
        let turn = self.any(1) * std::f32::consts::TAU;
        // As many in each metre of distance. By area nearly all would be far away.
        let away = NEAREST + (FARTHEST - NEAREST) * self.any(2);
        self.strike(Ground::FromEye(Vec3::new(libm::cosf(turn) * away, 0.0, libm::sinf(turn) * away)), seconds);
    }

    pub(crate) fn strike(&mut self, ground: Ground, seconds: f64) {
        let place = match ground {
            Ground::At(place) | Ground::FromEye(place) => place,
        };
        if !place.is_finite() {
            return;
        }
        if self.strikes.len() >= MOST {
            self.strikes.pop_front();
        }
        self.count += 1;
        self.strikes.push_back(Strike { number: self.count, ground, begun: seconds });
    }

    /// Those whose thunder may still be on its way, the first one first.
    pub fn strikes(&self) -> impl Iterator<Item = &Strike> {
        self.strikes.iter()
    }

    pub fn is_empty(&self) -> bool {
        self.strikes.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const DT: f32 = 1.0 / 60.0;

    fn run(often: f32, seconds: u32) -> (Lightning, Vec<Strike>) {
        let mut all = Lightning::default();
        let mut found: Vec<Strike> = vec![];
        for tick in 1..=seconds * 60 {
            all.step(f64::from(tick) / 60.0, DT, often);
            if let Some(last) = all.strikes().last().filter(|last| found.last().is_none_or(|known| known.number < last.number)) {
                found.push(*last);
            }
        }
        (all, found)
    }

    #[test]
    fn it_comes_by_chance_and_the_same_way_each_time() {
        let (one, strikes) = run(1.0, 600);
        assert_eq!(run(1.0, 600), (one, strikes.clone()));
        assert!((90..150).contains(&strikes.len()), "{} in ten minutes", strikes.len());
        assert!(strikes.windows(2).all(|two| two[1].begun - two[0].begun >= 1.49));
        for strike in &strikes {
            let Ground::FromEye(way) = strike.ground else { panic!("nobody asked for it") };
            assert!((NEAREST - 1.0..FARTHEST + 1.0).contains(&way.length()));
        }
        let few = run(0.2, 600).1.len();
        assert!((10..40).contains(&few), "{few} in a mild one");
        assert!(run(0.0, 60).1.is_empty());
    }

    #[test]
    fn a_strike_is_short_and_a_soft_one_never_flashes() {
        let mut strokes = [0; 4];
        for number in 1..200 {
            let strike = Strike { number, ground: Ground::At(Vec3::ZERO), begun: 5.0 };
            assert_eq!(strike.bright(0.0, false), 1.0);
            assert_eq!([strike.bright(-0.01, false), strike.bright(OVER, false), strike.bright(OVER_SOFT, true)], [0.0; 3]);
            let at = |ms: i32, soft: bool| strike.bright(ms as f32 / 1000.0, soft);
            let flashes = (1..400).filter(|ms| at(*ms, false) > at(ms - 1, false) + 0.05).count();
            assert!(flashes <= 2, "{flashes} more flashes in one strike");
            strokes[flashes] += 1;
            let most = (0..1200).map(|ms| at(ms, true)).fold(0.0, f32::max);
            assert!((most - SOFT).abs() < 0.01);
            assert!((1..1200).all(|ms| (at(ms, true) - at(ms - 1, true)).abs() < 0.02));
        }
        assert!(strokes[..3].iter().all(|count| *count > 20), "{strokes:?}");
    }

    #[test]
    fn a_bolt_goes_from_the_cloud_to_the_ground_without_a_gap() {
        for number in 1..50 {
            let strike = Strike { number, ground: Ground::At(Vec3::ZERO), begun: 0.0 };
            let bolt = strike.bolt(900.0, OVER);
            assert_eq!((bolt.len(), &bolt), (PIECES, &strike.bolt(900.0, OVER)));
            let (channel, branches) = bolt.split_at(CHANNEL);
            assert_eq!((channel[0].from.y, channel[CHANNEL - 1].to), (900.0, Vec3::ZERO));
            assert!(channel.windows(2).all(|two| two[0].to == two[1].from && two[0].wide > two[1].wide && two[1].strong == 1.0));
            let on = |line: &[Piece], from: Vec3| *line.iter().find(|piece| piece.from == from).expect("it leaves the other one");
            let thins = |line: &[Piece], of: Piece| {
                assert!(line[0].strong < of.strong && line[0].wide < of.wide);
                assert!(line.windows(2).all(|two| two[0].to == two[1].from && two[0].strong > two[1].strong && two[0].wide > two[1].wide));
            };
            for pair in branches.chunks(64) {
                let (large, small) = pair.split_at(48);
                for line in [&large[..32], small] {
                    thins(line, on(channel, line[0].from));
                }
                for fork in large[32..].chunks(8) {
                    thins(fork, on(&large[..32], fork[0].from));
                }
            }
            assert!(bolt.iter().all(|piece| piece.to.length() < 1_500.0 && piece.to.y > -60.0 && piece.wide > 0.0));
        }
        let [one, other] = [1, 2].map(|number| Strike { number, ground: Ground::At(Vec3::ZERO), begun: 0.0 }.bolt(900.0, OVER));
        assert_ne!(one, other);
    }

    /// Straight lines with a few hard bends look drawn. A bolt turns by about as much from one stretch to the next whether these
    /// are long or short.
    #[test]
    fn a_bolt_is_rough_at_every_scale() {
        for step in [1, 4, 16, 64] {
            let (mut turned, mut length, mut count) = (0.0, 0.0, 0.0);
            for number in 1..40 {
                let bolt = Strike { number, ground: Ground::At(Vec3::ZERO), begun: 0.0 }.bolt(900.0, OVER);
                let places: Vec<Vec3> = bolt[..CHANNEL].iter().step_by(step).map(|piece| piece.from).chain([Vec3::ZERO]).collect();
                for three in places.windows(3) {
                    let [one, two] = [three[1] - three[0], three[2] - three[1]];
                    (turned, length, count) = (turned + one.angle_between(two).to_degrees(), length + one.length(), count + 1.0);
                }
            }
            let (turned, length) = (turned / count, length / count);
            println!("{turned} degrees after {length} m");
            assert!((10.0..50.0).contains(&turned), "{turned} degrees after {length} m");
            assert!(step > 1 || length < 8.0, "{length} m");
        }
    }

    #[test]
    fn the_return_stroke_climbs_within_two_frames() {
        let at = |frame: f32| [0.0, 0.5, 1.0].map(|up| climbed(frame / 60.0, up));
        assert_eq!((at(0.0), at(2.0)), ([1.0, LEADER, LEADER], [1.0; 3]));
        for ms in 1..50 {
            let [before, now] = [ms - 1, ms].map(|ms| [0.0, 0.3, 0.6, 1.0].map(|up| climbed(ms as f32 / 1000.0, up)));
            assert!(now.windows(2).all(|two| two[0] >= two[1]) && before.iter().zip(now).all(|(before, now)| *before <= now));
        }
        // Only the light climbs. The bolt has its shape from the first moment on.
        let strike = Strike { number: 7, ground: Ground::At(Vec3::ZERO), begun: 0.0 };
        let [first, later] = [0.0, OVER].map(|passed| strike.bolt(900.0, passed));
        assert!(first.iter().zip(&later).all(|(first, later)| Piece { strong: later.strong, ..*first } == *later));
        assert!(first[0].strong < 0.2 * later[0].strong && first[CHANNEL - 1] == later[CHANNEL - 1]);
    }

    #[test]
    fn one_in_the_clouds_is_as_far_away_as_they_are() {
        let at = |place: Vec3| Strike { number: 1, ground: Ground::At(place), begun: 0.0 };
        let (up, down) = (at(Vec3::new(800.0, 1_000.0, 0.0)), at(Vec3::new(800.0, 300.0, 0.0)));
        assert!(up.stays_up() && !down.stays_up());
        assert!((up.away(Vec3::new(0.0, 400.0, 0.0)) - 1_000.0).abs() < 0.01 && (down.away(Vec3::ZERO) - 800.0).abs() < 0.01);
        let by_chance = Strike { number: 1, ground: Ground::FromEye(Vec3::new(600.0, 0.0, 0.0)), begun: 0.0 };
        assert!(!by_chance.stays_up() && by_chance.away(Vec3::Y * 2_000.0) == 600.0, "from a high mountain they still come down");
    }

    #[test]
    fn thunder_comes_after_its_way_and_nothing_is_kept_for_ever() {
        let mut all = Lightning::default();
        all.strike(Ground::At(Vec3::new(1_029.0, 0.0, 0.0)), 10.0);
        all.strike(Ground::At(Vec3::NAN), 10.0);
        let strike = *all.strikes().next().unwrap();
        assert!((strike.heard(1_029.0) - 13.0).abs() < 1.0e-4);
        assert_eq!(all.strikes().count(), 1, "a place that is no number is none");
        (0..100).for_each(|_| all.strike(Ground::At(Vec3::ONE), 11.0));
        assert_eq!(all.strikes().count(), MOST);
        all.step(40.0, DT, 0.0);
        assert!(all.is_empty());
        assert!(Strike::lux(300.0) > 2.0 * Strike::lux(1_500.0));
    }
}
