//! What the clips of a walk do with the feet, and which of them together make up a speed and a direction.

use std::f32::consts::{PI, TAU};

use glam::{Vec2, Vec3};

use super::super::Anatomy;
use super::super::limbs::smooth;
use crate::render3d::nanite::mesh3d::rig::{Clip, Pose, Rig};

/// Moments at which a clip is looked at.
const LOOKS: usize = 48;
/// A foot stands on the ground up to this height, between the lowest and the highest place of its joint.
const STANDS: f32 = 0.2;
/// A clip goes nowhere that makes less than this a second, and has no steps if no foot goes this much higher than the other
/// one. Both in lengths of a leg.
const SLOWEST: f32 = 0.15;
const LOWEST: f32 = 0.01;
/// How much slower and faster than it was made a clip is played at most. Below that the steps get shorter.
const PACES: [f32; 2] = [0.75, 1.8];
/// Clips to the side are made for a slow step. Where they and those that go ahead would have to be played so many times as fast
/// as they were made to do a speed together, the legs turn more and more into the way instead, and walk ahead. The end of it is
/// the last of `PACES`, as the feet would slide from there on.
const TURNS: [f32; 2] = [1.2, PACES[1]];
/// Radians from ahead up to which legs that are turned walk ahead, and not backwards. The second one counts for somebody who
/// did so in the tick before.
const AHEAD: [f32; 2] = [1.4, 1.9];
/// Backwards a clip is played that goes ahead, if it is this much faster than those that were made for that.
const FASTER: f32 = 1.25;

/// A clip with steps.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Gait {
    pub clip: String,
    /// Seconds of one round, which is a step with each foot.
    pub seconds: f32,
    /// Where in the clip the left foot is highest above the right one, and how much of the clip a round is. In lengths of the
    /// clip, and below 0 for one that is played backwards.
    pub from: f32,
    pub each: f32,
    /// Whether it walks away from where it began.
    pub travels: bool,
    /// How fast somebody goes whose feet stand still on the ground, to the left and ahead, in the units of the model.
    pub velocity: Vec2,
}

impl Gait {
    /// `None` for a clip without steps, or one that goes nowhere.
    pub fn of(rig: &Rig, clip: &Clip, feet: [usize; 2], front: Vec3, leg: f32) -> Option<Self> {
        if clip.seconds <= 0.0 || leg <= 0.0 {
            return None;
        }
        let travel = rig.travel(clip, f64::from(clip.seconds), false).length();
        let travels = travel > SLOWEST * leg * clip.seconds;
        let (wanted, left) = (rig.carriers_of(feet), Vec3::Y.cross(front));
        let (mut pose, mut places) = (Pose::default(), vec![]);
        let mut seen = [[Vec3::ZERO; 2]; LOOKS];
        for (look, seen) in seen.iter_mut().enumerate() {
            let time = clip.seconds * look as f32 / LOOKS as f32;
            rig.sample_some(clip, time, &mut pose, |joint| wanted[joint]);
            if travels {
                rig.stay(clip, time, &mut pose);
            }
            rig.joints_into(&pose, &mut places);
            *seen = feet.map(|foot| places[foot].translation.into());
        }
        // How often in the clip one foot goes up after the other, and when the left one does.
        let differs = |look: usize| seen[look][0].y - seen[look][1].y;
        let wave = |rounds: usize| {
            (0..LOOKS).fold(Vec2::ZERO, |all, look| {
                all + Vec2::from_angle(TAU * (rounds * look) as f32 / LOOKS as f32) * differs(look) * 2.0 / LOOKS as f32
            })
        };
        let (rounds, wave) = (1..=4).map(|rounds| (rounds, wave(rounds))).max_by(|a, b| a.1.length().total_cmp(&b.1.length()))?;
        if wave.length() < LOWEST * leg {
            return None;
        }
        // A foot that stands goes as fast below the hips as those go over the ground.
        let between = clip.seconds * 2.0 / LOOKS as f32;
        let mut ways = [vec![], vec![]];
        for foot in 0..2 {
            let heights = || seen.iter().map(|places| places[foot].y);
            let (low, high) = (heights().fold(f32::MAX, f32::min), heights().fold(f32::MIN, f32::max));
            for look in (0..LOOKS).filter(|look| seen[*look][foot].y <= low + (high - low) * STANDS) {
                let way = (seen[(look + LOOKS - 1) % LOOKS][foot] - seen[(look + 1) % LOOKS][foot]) / between;
                ways[0].push(way.dot(left));
                ways[1].push(way.dot(front));
            }
        }
        let [to_left, ahead] = ways.map(|mut ways| {
            ways.sort_unstable_by(f32::total_cmp);
            ways[ways.len() / 2]
        });
        let velocity = Vec2::new(to_left, ahead);
        let each = 1.0 / rounds as f32;
        let from = wave.to_angle() / TAU * each;
        let gait = Self { clip: clip.name.clone(), seconds: clip.seconds * each, from, each, travels, velocity };
        (velocity.length() > SLOWEST * leg).then_some(gait)
    }

    /// For a model whose feet nobody knows: a clip that goes ahead, at the speed it has over the ground or else at `speed`.
    pub fn guessed(rig: &Rig, clip: &Clip, speed: f32) -> Self {
        let seconds = clip.seconds.max(1.0e-3);
        let travel = rig.travel(clip, f64::from(clip.seconds), false).length() / seconds;
        let travels = travel > speed * 0.1;
        let velocity = Vec2::Y * if travels { travel } else { speed };
        Self { clip: clip.name.clone(), seconds, from: 0.0, each: 1.0, travels, velocity }
    }

    pub fn speed(&self) -> f32 {
        self.velocity.length()
    }

    fn backwards(&self) -> Self {
        Self { each: -self.each, velocity: -self.velocity, ..self.clone() }
    }
}

/// The clips of somebody who stands and walks, or of somebody who does so crouched.
#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct Gaits {
    /// Empty without one.
    pub idle: String,
    /// Ahead, to the left, backwards and to the right, from slow to fast.
    pub ways: [Vec<Gait>; 4],
}

/// What somebody does with their legs.
#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct Mix {
    /// A way of [`Gaits`], one of its clips and how much of it there is. All of them and `idle` make 1.
    pub shares: Vec<(usize, usize, f32)>,
    pub idle: f32,
    /// Rounds a second.
    pub pace: f32,
    /// Radians by which the legs are turned to the left, and whether they walk ahead there.
    pub turned: f32,
    pub ahead: bool,
}

impl Gaits {
    /// `names` are those of the clips with steps. Which way each goes is seen from its feet.
    pub fn of(rig: &Rig, anatomy: &Anatomy, feet: [usize; 2], leg: f32, idle: &str, names: &[&str]) -> Self {
        let mut ways: [Vec<Gait>; 4] = Default::default();
        for name in names {
            let gait = rig.clip(name).and_then(|clip| Gait::of(rig, clip, feet, anatomy.front, leg));
            let Some(gait) = gait else { continue };
            let turned = gait.velocity.x.atan2(gait.velocity.y);
            ways[(turned / (PI * 0.5)).round().rem_euclid(4.0) as usize].push(gait);
        }
        let by_speed = |a: &Gait, b: &Gait| a.speed().total_cmp(&b.speed());
        ways.iter_mut().for_each(|way| way.sort_by(by_speed));
        let fastest = ways[2].last().map_or(0.0, Gait::speed);
        let others: Vec<Gait> = ways[0].iter().filter(|gait| gait.speed() > fastest * FASTER).map(Gait::backwards).collect();
        ways[2].extend(others);
        Self { idle: idle.into(), ways }
    }

    pub fn is_empty(&self) -> bool {
        self.ways.iter().all(Vec::is_empty)
    }

    /// The clips of one way for a speed, how much of each there is, how fast they go together and how long a round is.
    fn along(&self, way: usize, speed: f32) -> Option<(Vec<(usize, f32)>, f32, f32)> {
        let gaits = &self.ways[way];
        let after = gaits.iter().position(|gait| gait.speed() >= speed).unwrap_or(gaits.len());
        let shares = match (after.checked_sub(1), gaits.get(after)) {
            (None, None) => return None,
            (None, Some(_)) => vec![(0, 1.0)],
            (Some(before), None) => vec![(before, 1.0)],
            (Some(before), Some(next)) => {
                let slow = gaits[before].speed();
                let share = (speed - slow) / (next.speed() - slow).max(1.0e-6);
                vec![(before, 1.0 - share), (after, share)]
            }
        };
        let sum = |of: fn(&Gait) -> f32| shares.iter().map(|(at, share)| of(&gaits[*at]) * share).sum::<f32>();
        let (speed, seconds) = (sum(Gait::speed), sum(|gait| gait.seconds));
        Some((shares, speed, seconds))
    }

    /// For somebody who goes that fast to their left and ahead, in the units of the model. `walked_ahead` is what the last
    /// one said, so that nobody who goes right to the side changes between two ways of doing so.
    pub fn mix(&self, velocity: Vec2, walked_ahead: bool) -> Mix {
        let speed = velocity.length();
        // Whoever has stood goes straight to the side ahead, and not backwards.
        let stands = Mix { idle: 1.0, ahead: true, ..Default::default() };
        if self.is_empty() || !(speed > 1.0e-4) {
            return stands;
        }
        let way = velocity.x.atan2(velocity.y);
        let beside = if way >= 0.0 { 1 } else { 3 };
        let made_for = self.ways[beside].last().map_or(0.0, Gait::speed);
        let can = [0, 2].map(|way: usize| !self.ways[way].is_empty());
        let main = if velocity.y >= 0.0 && can[0] || !can[1] { 0 } else { 2 };
        let legs_turn = if made_for > 0.0 {
            let along = self.along(main, speed).map_or(0.0, |(_, made_for, _)| velocity.y.abs() / made_for);
            let pace = velocity.x.abs() / made_for + along;
            smooth(((pace - TURNS[0]) / (TURNS[1] - TURNS[0])).clamp(0.0, 1.0))
        } else {
            1.0
        };
        let ahead = can[0] && (!can[1] || way.abs() < AHEAD[usize::from(walked_ahead)]);
        let turned = if !can[0] && !can[1] { 0.0 } else { (way - if ahead { 0.0 } else { PI.copysign(way) }) * legs_turn };
        // What is left of the way for the clips.
        let (across, along) = (way - turned).sin_cos();
        let main = if along >= 0.0 { 0 } else { 2 };
        let main = if can[main / 2] { main } else { 2 - main };
        let parts = [(main, along.abs()), (beside, across.abs())];
        let parts = parts.into_iter().filter(|(_, share)| *share > 1.0e-3);
        let parts: Vec<_> = parts.filter_map(|(way, share)| Some((way, share, self.along(way, speed)?))).collect();
        // Each does as much of it as its own speed needs, so that both together go right that way.
        let whole: f32 = parts.iter().map(|(_, share, (_, made_for, _))| share / made_for).sum();
        if whole <= 0.0 {
            return stands;
        }
        let mut mix = Mix { turned, ahead, ..Default::default() };
        let mut seconds = 0.0;
        for (way, share, (clips, made_for, long)) in parts {
            let share = share / made_for / whole;
            seconds += long * share;
            mix.shares.extend(clips.into_iter().map(|(clip, part)| (way, clip, part * share)));
        }
        let pace = speed * whole;
        let walks = (pace / PACES[0]).min(1.0);
        mix.idle = 1.0 - walks;
        mix.shares.iter_mut().for_each(|(.., share)| *share *= walks);
        mix.pace = pace.clamp(PACES[0], PACES[1]) / seconds.max(1.0e-3);
        mix
    }
}

/// What a clip is for, and by which names files call it. Only letters and digits count, and a `loop` at the end doesn't.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum For {
    Idle,
    Walk,
    Run,
    Sprint,
    Back,
    Left,
    Right,
    Crouch,
    CrouchWalk,
    Jump,
    Fall,
}

impl For {
    fn names(self) -> &'static [&'static str] {
        match self {
            Self::Idle => &["idle", "breathingidle", "standingidle", "idlebreathing", "idle1", "idle01", "stand", "standing"],
            Self::Walk => &["walk", "walking", "walkforward", "walkfwd", "walkforwards", "walk1", "walk01"],
            Self::Run => &["run", "running", "jog", "jogfwd", "jogforward", "jogging", "runforward", "runfwd", "slowrun"],
            Self::Sprint => &["sprint", "sprinting", "sprintfwd", "sprintforward", "fastrun", "runfast"],
            Self::Back => &["walkback", "walkbackward", "walkbackwards", "walkbwd", "walkingbackwards", "backwardswalk"],
            Self::Left => &["stepleft", "strafeleft", "walkleft", "leftstrafe", "leftstrafewalking", "walkstrafeleft"],
            Self::Right => &["stepright", "straferight", "walkright", "rightstrafe", "rightstrafewalking", "walkstraferight"],
            Self::Crouch => &["crouch", "crouchidle", "crouching", "crouchingidle", "idlecrouch", "idlecrouching"],
            Self::CrouchWalk => &["crouchwalk", "crouchfwd", "crouchforward", "crouchedwalking", "crouchwalking", "sneak"],
            Self::Jump => &["jumpstart", "jump", "jumping", "jumpup"],
            Self::Fall => &["fall", "falling", "fallingidle", "jumploop", "jumpidle", "inair"],
        }
    }

    /// The clip that somebody named, or one that the file calls by a usual name. Empty if there is none.
    pub fn find<'a>(self, rig: &'a Rig, named: &'a str) -> &'a str {
        if !named.is_empty() {
            return named;
        }
        // Some files put the name of the rig in front, as in `Armature|Walk`.
        let plain = |name: &str| {
            let own = name.rsplit('|').next().unwrap_or(name).chars();
            own.filter(char::is_ascii_alphanumeric).map(|letter| letter.to_ascii_lowercase()).collect::<String>()
        };
        let clips: Vec<(String, &str)> = rig.clips.iter().map(|clip| (plain(&clip.name), clip.name.as_str())).collect();
        let is = |plain: &str, name: &str| plain == name || plain != "jumploop" && plain.strip_suffix("loop") == Some(name);
        let found = self.names().iter().find_map(|name| clips.iter().find(|(plain, _)| is(plain, name)));
        found.map_or("", |(_, name)| name)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn gait(clip: &str, to_left: f32, ahead: f32, seconds: f32) -> Gait {
        Gait { clip: clip.into(), seconds, from: 0.0, each: 1.0, travels: false, velocity: Vec2::new(to_left, ahead) }
    }

    fn all() -> Gaits {
        let ahead = vec![gait("walk", 0.0, 1.5, 1.0), gait("run", 0.0, 4.5, 0.7), gait("sprint", 0.0, 7.5, 0.6)];
        let (left, right) = (vec![gait("left", 0.7, 0.0, 1.0)], vec![gait("right", -0.7, 0.0, 1.0)]);
        let mut back = vec![gait("back", 0.0, -0.9, 1.0)];
        back.extend(ahead[1..].iter().map(Gait::backwards));
        Gaits { idle: "idle".into(), ways: [ahead, left, back, right] }
    }

    /// How fast the feet carry somebody with such a mix, to the left and ahead.
    fn goes(gaits: &Gaits, mix: &Mix) -> Vec2 {
        let sum = |of: &dyn Fn(&Gait) -> Vec2| {
            mix.shares.iter().map(|(way, clip, share)| of(&gaits.ways[*way][*clip]) * *share).sum::<Vec2>()
        };
        let whole: f32 = mix.shares.iter().map(|share| share.2).sum();
        let seconds = sum(&|gait| Vec2::splat(gait.seconds)).x / whole.max(1.0e-6);
        // Faster clips go further in each round.
        Vec2::from_angle(-mix.turned).rotate(sum(&|gait| gait.velocity)) * mix.pace * seconds
    }

    #[test]
    fn feet_stay_on_the_ground_at_any_speed_that_the_clips_can_do() {
        let gaits = all();
        for turned in (0..24).map(|at| at as f32 * PI / 12.0) {
            for speed in [0.1, 0.5, 1.0, 1.5, 3.0, 4.5, 6.0, 7.5, 10.0] {
                // `x` is to the left, so an angle to the left goes from `y` to `x`.
                let wanted = Vec2::new(turned.sin(), turned.cos()) * speed;
                let mix = gaits.mix(wanted, true);
                let whole: f32 = mix.shares.iter().map(|share| share.2).sum::<f32>() + mix.idle;
                assert!((whole - 1.0).abs() < 1.0e-4, "{wanted}: {mix:?}");
                let is = goes(&gaits, &mix);
                assert!(is.distance(wanted) < 0.02 * speed.max(1.0), "{wanted} became {is}: {mix:?}");
            }
        }
    }

    #[test]
    fn legs_turn_where_no_clip_goes_to_the_side() {
        let gaits = all();
        assert!(gaits.mix(Vec2::new(0.6, 0.0), true).turned.abs() < 1.0e-4, "there is a clip for that");
        let fast = gaits.mix(Vec2::new(4.5, 0.0), true);
        assert!((fast.turned - PI * 0.5).abs() < 1.0e-3 && fast.ahead, "{fast:?}");
        let without = Gaits { ways: [gaits.ways[0].clone(), vec![], gaits.ways[2].clone(), vec![]], ..gaits.clone() };
        assert!((without.mix(Vec2::new(-0.5, 0.5), true).turned + PI * 0.25).abs() < 1.0e-3);
        let back = without.mix(Vec2::new(0.5, -0.5), false);
        assert!((back.turned + PI * 0.25).abs() < 1.0e-3 && !back.ahead, "{back:?}");
    }

    #[test]
    fn nothing_jumps_while_somebody_turns_or_gets_faster() {
        let gaits = all();
        let of = |mix: &Mix, name: (usize, usize)| {
            mix.shares.iter().filter(|(way, clip, _)| (*way, *clip) == name).map(|share| share.2).sum::<f32>()
        };
        let check = |ways: &mut dyn Iterator<Item = Vec2>| {
            let mut last = gaits.mix(ways.next().unwrap(), true);
            for way in ways {
                let now = gaits.mix(way, last.ahead);
                for name in (0..4).flat_map(|way| (0..gaits.ways[way].len()).map(move |clip| (way, clip))) {
                    let went = (of(&now, name) - of(&last, name)).abs();
                    assert!(went < 0.2 || now.ahead != last.ahead, "at {way} the share of {name:?} went by {went}");
                }
                last = now;
            }
        };
        check(&mut (0..=300).map(|at| Vec2::new(0.0, at as f32 * 0.03)));
        for speed in [0.6, 1.5, 4.5] {
            check(&mut (0..=360).map(|at| (at as f32).to_radians().sin_cos()).map(|(x, y)| Vec2::new(x, y) * speed));
        }
    }

    #[test]
    fn a_clip_is_found_by_its_usual_name() {
        let clip = |name: &str| Clip { name: name.into(), seconds: 1.0, tracks: vec![] };
        let clips = ["Rig|Walk_Loop", "Jog_Fwd_Loop", "Jump_Loop", "Jump_Start", "Crouch_Idle_Loop", "Idle_Loop"];
        let rig = Rig { clips: clips.map(clip).to_vec(), ..Default::default() };
        assert_eq!(For::Walk.find(&rig, ""), "Rig|Walk_Loop");
        assert_eq!(For::Run.find(&rig, ""), "Jog_Fwd_Loop");
        assert_eq!((For::Jump.find(&rig, ""), For::Fall.find(&rig, "")), ("Jump_Start", "Jump_Loop"));
        assert_eq!((For::Crouch.find(&rig, ""), For::Idle.find(&rig, "")), ("Crouch_Idle_Loop", "Idle_Loop"));
        assert_eq!((For::Sprint.find(&rig, ""), For::Sprint.find(&rig, "mine")), ("", "mine"));
    }
}
