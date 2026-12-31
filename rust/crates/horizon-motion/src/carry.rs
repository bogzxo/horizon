//! Carries a clip over from one figure to another.
//!
//! Both are turned the same way first, up and forwards. What counts is how a joint is turned against the pose in which its
//! figure stands, in the space of the model: which way the axes of a bone point is different in every program. Arms and legs
//! that hang in another direction in that pose are laid on each other before, so a T pose goes with an A pose. The way of the
//! hips is as much longer or shorter as the legs are. At last the legs are bent once more until the feet are where the same
//! scale puts them, so a foot that stands still in the file stands still on the figure. Arms are bent once more as well while
//! a hand is on the ground, because who has longer ones would reach through it.
//!
//! Bones that are no part of the body, such as those of a face, go with the bone of the same name in the file, if it has one.

use std::collections::BTreeMap;

use glam::{Affine3A, Mat3, Quat, Vec3};
use horizon_mesh3d::rig::{Between, Clip, Joint, Keys, Placement, Rig, Track, turn_of};
use serde::{Deserialize, Serialize};

use crate::body::{Body, FINGERS, Role, SIDES, Side, is_below, says_end};
use crate::thin::{thin_places, thin_turns};
use crate::{Motion, MotionError, same_side};

/// What becomes of the way over the ground.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Way {
    /// The figure stays on its spot, as for a walk that a script moves.
    #[default]
    InPlace,
    /// The hips take it along, and `Animator3D` can hand it to the character.
    Root,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Carry {
    pub way: Way,
    /// Bends the legs so that the feet are where they are in the file, and holds those still that stand. Hands on the ground
    /// are held on it in the same way.
    pub feet: bool,
    /// Frames a second. Keys that say nothing are left out afterwards.
    pub rate: f32,
    /// The seconds between which the clip is taken. All of it without. If the second is before the first, it goes backwards,
    /// so that somebody who lies down gets up.
    pub part: Option<[f32; 2]>,
}

impl Default for Carry {
    fn default() -> Self {
        Self { way: Way::InPlace, feet: true, rate: 30.0, part: None }
    }
}

/// Frames of one clip. An hour at 30 a second.
const MOST_FRAMES: usize = 108_000;
/// A direction this close to an axis is that axis: figures stand upright, but nobody's head is right above their feet.
const NEARLY: f32 = 0.9;
/// Part of the length of a leg that the lowest joint of a foot may be off the ground of the model.
const GROUND: f32 = 0.15;
/// A foot stands while it is slower than this, in lengths of a leg by the second, and no higher than this above where it is
/// when the figure stands.
const STANDS: f32 = 0.22;
const LOW: f32 = 0.12;
/// Seconds within which a foot is caught and let go.
const EASES: f32 = 0.1;
/// How high the lowest joint of a hand is in the file while the hand counts as one on the ground, and from where on it
/// doesn't at all, in lengths of a leg. The same below the ground, where a hand hangs that holds on to an edge.
const PRESSES: f32 = 0.08;
const HANGS: f32 = 0.3;
const BELOW: f32 = -0.05;
const DEEP: f32 = -0.15;
/// The joints of a hand are inside of it, so the lowest is at least this high.
const PALM: f32 = 0.012;
/// Toes that are no higher than this over where they are on a figure that stands bear on the ground, and from the second on
/// they are in the air.
const BEARS: f32 = 0.03;
const SWINGS: f32 = 0.08;
/// Part of its length that a leg is stretched to at most. A straight one snaps when it bends again.
const STRETCH: f32 = 0.998;
/// What keys may be off, in radians and in lengths of a leg.
const NEAR_TURN: f32 = 0.0009;
const NEAR_PLACE: f32 = 0.0002;
/// The same for the places of bones that are no part of the body. A tenth of a millimetre is seen on an eyelid.
const NEAR_DETAIL: f32 = 0.00003;
/// Keys a second that a curved track of such a bone becomes, between its own.
const FINE: f32 = 60.0;

/// A figure in the pose it stands in, turned into the space both share.
struct Stand {
    /// From the space of its model.
    turn: Quat,
    places: Vec<Vec3>,
    turns: Vec<Quat>,
    /// From the joint of the thigh to that of the ankle.
    leg: f32,
    /// How high the ankles are above the ground.
    ankle: f32,
    ground: f32,
}

/// Right, up and back of a figure.
fn axes(places: &[Affine3A], body: &Body) -> Option<Mat3> {
    let at = |role: Role| body.get(role).map(|joint| Vec3::from(places[joint].translation));
    let middle = |role: fn(Side) -> Role| Some((at(role(Side::Left))? + at(role(Side::Right))?) * 0.5);
    let across = |role: fn(Side) -> Role| Some(at(role(Side::Right))? - at(role(Side::Left))?);
    let axis = |way: Vec3| {
        let way = way.try_normalize()?;
        let snapped = way.abs().max_element();
        let nearest = Vec3::AXES.into_iter().find(|axis| axis.dot(way.abs()) == snapped)?;
        Some(if snapped > NEARLY { nearest * nearest.dot(way).signum() } else { way })
    };
    let up = axis(middle(Role::UpperArm)? - middle(Role::Foot)?)?;
    let right = across(Role::UpperLeg)?.try_normalize()? + across(Role::UpperArm)?.try_normalize()?;
    let right = axis(right.reject_from_normalized(up))?.reject_from_normalized(up).try_normalize()?;
    Some(Mat3::from_cols(right, up, right.cross(up)))
}

impl Stand {
    fn of(places: &[Affine3A], body: &Body, rig: &Rig, turn: Quat) -> Option<Self> {
        let turned: Vec<Vec3> = places.iter().map(|place| turn * Vec3::from(place.translation)).collect();
        let turns: Vec<Quat> = places.iter().map(|place| (turn * turn_of(place)).normalize()).collect();
        let at = |role: Role| body.get(role).map(|joint| turned[joint]);
        let (mut leg, mut ankle, mut lowest) = (0.0, 0.0, f32::MAX);
        for side in SIDES {
            let (thigh, shin, foot) = (at(Role::UpperLeg(side))?, at(Role::LowerLeg(side))?, at(Role::Foot(side))?);
            leg += (thigh.distance(shin) + shin.distance(foot)) * 0.5;
            ankle += foot.y * 0.5;
            lowest = lowest.min(foot.y);
            // Toes, and whatever ends them.
            let foot = body.get(Role::Foot(side))?;
            for (joint, _) in rig.joints.iter().enumerate().skip(foot + 1) {
                let mut above = rig.joints[joint].parent;
                while above.is_some_and(|above| above as usize > foot) {
                    above = rig.joints[above? as usize].parent;
                }
                if above == Some(foot as u32) {
                    lowest = lowest.min(turned[joint].y);
                }
            }
        }
        // Some files have the hips at zero and the feet far below. The joints of the feet are inside of them and not on their
        // soles, so a ground that is about at zero is at zero.
        let ground = if lowest.abs() < GROUND * leg { 0.0 } else { lowest };
        (leg.is_finite() && leg > 1.0e-6).then_some(Self { turn, places: turned, turns, leg, ankle: ankle - ground, ground })
    }
}

/// One of the figure's own joints and how it finds its turn.
enum From {
    /// As a joint of the file, with what lays the one pose on the other.
    Joint { joint: usize, lays: Quat },
    /// Between two joints of a chain that has another number of them.
    Between { from: usize, to: usize, share: f32 },
}

/// How the file moves in one frame, in the space both share.
struct Frame {
    /// What turned each joint since the pose in which the figure stands.
    since: Vec<Quat>,
    /// In the measure of the figure the clip is for.
    legs: Vec3,
    feet: [Vec3; 2],
    toes: [f32; 2],
    /// How far the toes have gone against the ankle since the foot was flat, for a foot that bears on them with its heel up,
    /// and how much it does.
    tips: [Option<(Vec3, f32)>; 2],
    hands: [Vec3; 2],
    /// How high the lowest joint of each hand is above the ground of the file.
    palms: [f32; 2],
    /// What was added to the way over the ground so that the figure is where it belongs.
    shift: Vec3,
}

/// Makes a clip of `from` into one of `to`. `body` says what the joints of the file are, and `own` those of the figure.
pub fn carry_over(from: &Motion, body: &Body, clip: &Clip, to: &Motion, own: &Body, how: &Carry) -> Result<Clip, MotionError> {
    for (body, rig) in [(body, &from.rig), (own, &to.rig)] {
        let missing = body.missing();
        if !missing.is_empty() || !body.is_sound(rig) {
            return Err(MotionError::Unknown { missing });
        }
    }
    // The hands of a person would wave where it has its front legs.
    if body.has_four_legs(&from.rig) != own.has_four_legs(&to.rig) {
        return Err(MotionError::FourLegs);
    }
    let odd = |message: &str| MotionError::Damaged { name: clip.name.clone(), message: message.into() };
    let flat = || odd("one of the characters has no measurable legs");
    let (to, rest) = (&to.rig, &to.stance);
    let (theirs, ours) = (axes(&from.stance, body).ok_or_else(flat)?, axes(rest, own).ok_or_else(flat)?);
    let turn = Quat::from_mat3(&(ours * theirs.transpose())).normalize();
    let source = Stand::of(&from.stance, body, &from.rig, turn).ok_or_else(flat)?;
    // Upright, so that its ground is a height.
    let upright = Quat::from_rotation_arc(ours.y_axis.normalize(), Vec3::Y);
    let source = Stand { turn: upright * source.turn, ..Stand::of(&from.stance, body, &from.rig, upright * turn).ok_or(odd("the character isn't upright"))? };
    let target = Stand::of(rest, own, to, upright).ok_or_else(flat)?;

    let whole = clip.seconds.max(0.0);
    let [starts, ends] = how.part.map_or([0.0, whole], |part| part.map(|time| time.clamp(0.0, whole)));
    let seconds = (ends - starts).abs();
    // A pose that stands still has no length, and all of it may be taken.
    if how.part.is_some() && (seconds.is_nan() || seconds <= 0.0) {
        return Err(odd("the selected range contains no animation"));
    }
    let rate = if how.rate.is_finite() { how.rate.clamp(1.0, 240.0) } else { 30.0 };
    // 1.6 - 0.7 is a little more than 0.9, and that is no reason for one more frame.
    let steps = (seconds * rate - 0.001).ceil().max(1.0);
    if steps as usize > MOST_FRAMES {
        return Err(odd("longer than an hour"));
    }
    let times: Vec<f32> = (0..=steps as usize).map(|step| seconds * step as f32 / steps).collect();
    let apart = (seconds / steps).max(1.0e-4);

    let scale = target.leg / source.leg;
    let map = |at: Vec3| Vec3::new(at.x * scale, target.ground + target.ankle + (at.y - source.ankle) * scale, at.z * scale);
    let joint = |role: Role| body.get(role).unwrap_or_default();
    // The joints of a hand that both have.
    let of_hand = |side: Side| {
        let fingers = FINGERS.into_iter().flat_map(move |finger| (0..3).map(move |number| Role::Finger(side, finger, number)));
        let both = |role: &Role| body.get(*role).and(own.get(*role)).is_some();
        std::iter::once(Role::Hand(side)).chain(fingers).filter(both).collect::<Vec<_>>()
    };
    let hands = SIDES.map(of_hand);
    let mut frames = vec![];
    let (mut pose, mut places) = (vec![], vec![]);
    for time in &times {
        from.rig.sample(clip, if ends < starts { starts - *time } else { starts + *time }, &mut pose);
        from.rig.joints_into(&pose, &mut places);
        let at = |role: Role| source.turn * Vec3::from(places[joint(role)].translation);
        let toes = |side: Side| body.get(Role::Toes(side)).map_or(0.0, |toes| (source.turn * Vec3::from(places[toes].translation)).y);
        let since = places.iter().zip(&source.turns).map(|(place, stood)| {
            (source.turn * turn_of(place) * stood.inverse()).normalize()
        });
        let since: Vec<Quat> = since.collect();
        let tip = |side: Side| {
            let (foot, toes) = (joint(Role::Foot(side)), body.get(Role::Toes(side))?);
            let way = at(Role::Toes(side)) - at(Role::Foot(side)) - heading(since[foot]) * (source.places[toes] - source.places[foot]);
            let share = bears((at(Role::Toes(side)).y - source.places[toes].y) / source.leg);
            (way.y < 0.0 && share > 0.0).then_some((way * scale, share))
        };
        let tips = SIDES.map(tip);
        frames.push(Frame {
            since,
            legs: map((at(Role::UpperLeg(Side::Left)) + at(Role::UpperLeg(Side::Right))) * 0.5),
            feet: SIDES.map(|side| map(at(Role::Foot(side)))),
            toes: SIDES.map(|side| toes(side) * scale),
            tips,
            hands: SIDES.map(|side| map(at(Role::Hand(side)))),
            palms: [0, 1].map(|side: usize| {
                let lowest = hands[side].iter().map(|role| at(*role).y).fold(f32::MAX, f32::min);
                (lowest - source.ground) * scale
            }),
            shift: Vec3::ZERO,
        });
    }
    if frames.iter().any(|f| !f.legs.is_finite() || f.feet.iter().chain(&f.hands).any(|at| !at.is_finite()) || f.since.iter().any(|q| !q.is_finite())) {
        return Err(odd("joint positions aren't finite"));
    }
    for frame in 1..frames.len() {
        let (before, now) = frames.split_at_mut(frame);
        for (turn, last) in now[0].since.iter_mut().zip(&before[frame - 1].since) {
            if turn.dot(*last) < 0.0 {
                *turn = -*turn;
            }
        }
    }
    if how.feet {
        hold_feet(&mut frames, apart, &target);
    }
    set_out(&mut frames, how.way, apart, &target, own);

    let from_where = sources(&source, body, &target, own);
    let mut figure = Figure::new(to, own, &target, upright * ours.z_axis, &hands);
    let mut turned: BTreeMap<usize, Vec<Quat>> = from_where.keys().map(|joint| (*joint, vec![])).collect();
    let hips = own.get(Role::Hips).unwrap_or_default();
    let mut hips_at = vec![];
    // Where the hands of the figure would be, before one is held.
    let mut held: [Vec<Vec3>; 2] = [vec![], vec![]];
    if how.feet && frames.iter().any(|frame| frame.palms.iter().any(|palm| on_ground(*palm, target.leg) > 0.0)) {
        for frame in &frames {
            figure.stand(frame, &from_where);
            figure.put_feet(frame);
            held.iter_mut().zip(figure.hands()).for_each(|(held, hand)| held.push(hand));
        }
        hold_hands(&mut held, &frames, apart, &target);
    }
    for (number, frame) in frames.iter().enumerate() {
        figure.stand(frame, &from_where);
        if how.feet {
            figure.put_feet(frame);
        }
        if let [Some(left), Some(right)] = [0, 1].map(|side: usize| held[side].get(number)) {
            figure.put_hands(frame, [*left, *right]);
        }
        for (joint, turns) in &mut turned {
            turns.push(figure.pose[*joint].rotation);
        }
        hips_at.push(figure.pose[hips].translation);
    }
    let mut tracks = vec![];
    // In the units of the joint that the hips hang on.
    let above = to.joints[hips].parent.map_or(1.0, |above| rest[above as usize].matrix3.determinant().abs().cbrt());
    let near = NEAR_PLACE * target.leg / above.max(1.0e-9);
    tracks.push((hips as u32, Track::Translation(thin_places(&times, &hips_at, near))));
    for (joint, mut turns) in turned {
        same_side(&mut turns);
        tracks.push((joint as u32, Track::Rotation(thin_turns(&times, &turns, NEAR_TURN))));
    }
    let others = Others { from, body, source: &source, to, rest, own, target: &target, from_where: &from_where, scale };
    tracks.extend(others.tracks(clip, [starts, ends]));
    Ok(Clip { name: clip.name.clone(), seconds, tracks })
}

/// What is needed for the bones of both figures that are no part of the body.
struct Others<'a> {
    from: &'a Motion,
    body: &'a Body,
    source: &'a Stand,
    to: &'a Rig,
    rest: &'a [Affine3A],
    own: &'a Body,
    target: &'a Stand,
    from_where: &'a BTreeMap<usize, From>,
    scale: f32,
}

impl Others<'_> {
    /// The tracks of a face, of hair or of a skirt. Nothing says what such a bone is for, so it turns and moves against its
    /// parent as the one of the same name in the file does. The keys are those of the file and not `rate` a second, because
    /// an eye is shut for less than a frame of that.
    fn tracks(&self, clip: &Clip, part: [f32; 2]) -> Vec<(u32, Track)> {
        let mut tracks = vec![];
        for (joint, theirs) in beside_the_body(&self.from.rig, self.body, self.to, self.own) {
            for (_, track) in clip.tracks.iter().filter(|(moved, _)| *moved as usize == theirs) {
                tracks.extend(self.carried(track, joint, theirs, part).map(|track| (joint as u32, track)));
            }
        }
        tracks
    }

    /// `None` for one that never leaves the pose at rest.
    fn carried(&self, track: &Track, joint: usize, theirs: usize, [starts, ends]: [f32; 2]) -> Option<Track> {
        let (above, their_above) = (self.to.joints[joint].parent? as usize, self.from.rig.joints[theirs].parent? as usize);
        // What the part of the body it hangs on was laid by, see `sources`.
        let mut part = Some(above);
        while part.is_some_and(|part| !self.from_where.contains_key(&part)) {
            part = self.to.joints[part?].parent.map(|parent| parent as usize);
        }
        let lays = match self.from_where.get(&part?)? {
            From::Joint { lays, .. } => *lays,
            From::Between { .. } => Quat::IDENTITY,
        };
        // From the axes of their parent to those of the figure's.
        let across = (self.target.turns[above].inverse() * lays.inverse() * self.source.turns[their_above]).normalize();
        let turn = |stand: &Stand, above: usize, joint: usize| (stand.turns[above].inverse() * stand.turns[joint]).normalize();
        let (their_turn, our_turn) = (turn(self.source, their_above, theirs), turn(self.target, above, joint));
        let place = |places: &[Affine3A], above: usize, joint: usize| Vec3::from((places[above].inverse() * places[joint]).translation);
        let (their_place, our_place) = (place(&self.from.stance, their_above, theirs), place(self.rest, above, joint));
        let size = |places: &[Affine3A], joint: usize| places[joint].matrix3.determinant().abs().cbrt().max(1.0e-9);
        let longer = self.scale * size(&self.from.stance, their_above) / size(self.rest, above);
        let (their_rest, our_rest) = (self.from.rig.joints[theirs].rest, self.to.joints[joint].rest);

        let (between, keys) = match track {
            Track::Translation(keys) | Track::Scale(keys) => (keys.between, &keys.times),
            Track::Rotation(keys) => (keys.between, &keys.times),
            Track::Morph { .. } => return None,
        };
        // A rig of this joint alone, so that not all others are put to rest for every key.
        let alone = Rig { joints: vec![Joint { name: String::new(), parent: None, rest: their_rest }], ..Rig::default() };
        let clip = Clip { name: String::new(), seconds: 0.0, tracks: vec![(0, track.clone())] };
        let mut pose = vec![];
        let mut at = |time: f32| {
            alone.sample(&clip, time, &mut pose);
            pose[0]
        };
        let (low, high) = (starts.min(ends), starts.max(ends));
        let mut moments = vec![low];
        for time in keys.iter().copied().filter(|time| (low..high).contains(time) && *time > low).chain([high]) {
            let before = moments[moments.len() - 1];
            let steps = if between == Between::Cubic { ((time - before) * FINE).ceil().clamp(1.0, MOST_FRAMES as f32) as usize } else { 1 };
            moments.extend((1..=steps).map(|step| before + (time - before) * step as f32 / steps as f32));
        }
        moments.dedup_by(|next, before| *next <= *before);
        if ends < starts {
            moments.reverse();
        }
        let times: Vec<f32> = moments.iter().map(|time| (time - starts).abs()).collect();
        // One that jumps has the value of what comes after the key, whichever way it is played.
        let after = |number: usize| moments.get(number + 1).map_or(moments[number], |next| (moments[number] + next) * 0.5);
        let jumps = between == Between::Step;
        let seen: Vec<Placement> = (0..moments.len()).map(|number| at(if jumps { after(number) } else { moments[number] })).collect();

        let made = if let Track::Rotation(_) = track {
            let turned = |place: &Placement| {
                let since = place.rotation * their_turn.inverse();
                (across * since * across.inverse() * our_turn).normalize()
            };
            let mut turns: Vec<Quat> = seen.iter().map(turned).collect();
            if turns.iter().any(|turn| !turn.is_finite()) || turns.iter().all(|turn| turn.angle_between(our_rest.rotation) <= NEAR_TURN) {
                return None;
            }
            same_side(&mut turns);
            Track::Rotation(if jumps { Keys { between, times, values: turns } } else { thin_turns(&times, &turns, NEAR_TURN) })
        } else {
            let is_size = matches!(track, Track::Scale(_));
            let moved = |place: &Placement| {
                if is_size {
                    let grown = place.scale / their_rest.scale;
                    our_rest.scale * Vec3::select(grown.is_finite_mask(), grown, Vec3::ONE)
                } else {
                    our_place + across * (place.translation - their_place) * longer
                }
            };
            let near = if is_size { NEAR_TURN } else { NEAR_DETAIL * self.target.leg / size(self.rest, above) };
            let places: Vec<Vec3> = seen.iter().map(moved).collect();
            let stays = if is_size { our_rest.scale } else { our_rest.translation };
            if places.iter().any(|place| !place.is_finite()) || places.iter().all(|place| place.distance(stays) <= near) {
                return None;
            }
            let keys = if jumps { Keys { between, times, values: places } } else { thin_places(&times, &places, near) };
            if is_size { Track::Scale(keys) } else { Track::Translation(keys) }
        };
        Some(made)
    }
}

/// The bones that hang on the body and are no part of it, and that both have by the same name. First that of the figure.
fn beside_the_body(from: &Rig, body: &Body, to: &Rig, own: &Body) -> Vec<(usize, usize)> {
    let first = |rig: &Rig, name: &str| rig.joints.iter().position(|joint| joint.name == name);
    // Not what the body hangs on or what is between two parts of it. That would move the body once more.
    let is_beside = |rig: &Rig, body: &Body, joint: usize| {
        let parts = || body.joints.values().map(|part| *part as usize);
        parts().any(|part| part != joint && is_below(&rig.joints, joint, part)) && !parts().any(|part| is_below(&rig.joints, part, joint))
    };
    let named = to.joints.iter().enumerate().filter(|(at, joint)| !joint.name.is_empty() && first(to, &joint.name) == Some(*at));
    named
        .filter(|(at, _)| is_beside(to, own, *at))
        .filter_map(|(at, joint)| Some((at, first(from, &joint.name)?)))
        .filter(|(_, at)| is_beside(from, body, *at))
        .collect()
}

/// Which of the bones that a clip moves come along when it is carried over.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Came {
    pub along: usize,
    /// The names of those that the figure has nothing for.
    pub left: Vec<String>,
}

impl Came {
    /// `24 of 31 moved bones came along, without Lid.L and Lid.R`. `None` if nothing is lost. After `most` names the others are
    /// counted.
    pub fn says(&self, most: usize) -> Option<String> {
        let mut names: Vec<String> = self.left.iter().take(most).cloned().collect();
        let more = self.left.len() - names.len();
        if more > 0 {
            names.push(format!("{more} more"));
        }
        let last = names.pop()?;
        let names = if names.is_empty() { last } else { format!("{} and {last}", names.join(", ")) };
        Some(format!("transferred {} of {} animated bones. Skipped: {names}", self.along, self.along + self.left.len()))
    }
}

/// Tells what [`carry_over`] takes from the clip. A bone that only has keys of its pose at rest isn't moved: programs write such
/// keys for every bone there is. Nor does it count where a bone has its end, such as `head_leaf`: nothing hangs on that.
pub fn moved_bones(from: &Motion, body: &Body, clip: &Clip, to: &Motion, own: &Body) -> Came {
    let joints = &from.rig.joints;
    let beside: Vec<usize> = beside_the_body(&from.rig, body, &to.rig, own).into_iter().map(|(_, theirs)| theirs).collect();
    let hips = body.get(Role::Hips);
    let comes = |joint: usize| {
        let mut roles = body.joints.iter().filter(|(_, at)| **at as usize == joint).map(|(role, _)| *role);
        // The back and the neck of the figure bend as those of the file, however many joints both have. What carries the hips is
        // in their way over the ground.
        roles.any(|role| match role {
            Role::Spine(_) => !own.chain(Role::Spine).is_empty(),
            Role::Neck(_) => !own.chain(Role::Neck).is_empty(),
            role => own.get(role).is_some(),
        }) || beside.contains(&joint)
            || hips.is_some_and(|hips| hips != joint && is_below(joints, hips, joint))
    };
    let mut came = Came::default();
    for (number, joint) in joints.iter().enumerate() {
        let mut tracks = clip.tracks.iter().filter(|(moved, _)| *moved as usize == number).map(|(_, track)| track);
        if !tracks.any(|track| leaves(track, &joint.rest)) || is_an_end(joints, clip, number) {
            continue;
        }
        if comes(number) { came.along += 1 } else { came.left.push(joint.name.clone()) }
    }
    came
}

/// The values of the keys. A curved one has a slope before and behind each.
fn values<T: Copy>(keys: &Keys<T>) -> impl Iterator<Item = T> + '_ {
    let (first, each) = if keys.between == Between::Cubic { (1, 3) } else { (0, 1) };
    keys.values.iter().skip(first).step_by(each).copied()
}

/// Whether a key of the track is anything else than this pose.
fn leaves(track: &Track, pose: &Placement) -> bool {
    let differs = |a: Vec3, b: Vec3| a.distance(b) > b.length() * 0.001 + 1.0e-6;
    match track {
        Track::Rotation(keys) => values(keys).any(|turn| turn.normalize().angle_between(pose.rotation) > NEAR_TURN),
        Track::Translation(keys) => values(keys).any(|place| differs(place, pose.translation)),
        Track::Scale(keys) => values(keys).any(|size| differs(size, pose.scale)),
        Track::Morph { .. } => false,
    }
}

/// Whether the joint only says where the one above it ends. Programs whose bones have no length write such joints, and the clip
/// holds them still.
fn is_an_end(joints: &[Joint], clip: &Clip, number: usize) -> bool {
    let is_still = |track: &Track| {
        let mut first = joints[number].rest;
        match track {
            Track::Rotation(keys) => first.rotation = values(keys).next().unwrap_or(first.rotation).normalize(),
            Track::Translation(keys) => first.translation = values(keys).next().unwrap_or(first.translation),
            Track::Scale(keys) => first.scale = values(keys).next().unwrap_or(first.scale),
            Track::Morph { .. } => {}
        }
        !leaves(track, &first)
    };
    says_end(&joints[number].name)
        && !joints.iter().any(|joint| joint.parent.is_some_and(|parent| parent as usize == number))
        && clip.tracks.iter().filter(|(moved, _)| *moved as usize == number).all(|(_, track)| is_still(track))
}

/// Where each joint of the figure gets its turns from.
fn sources(source: &Stand, body: &Body, target: &Stand, own: &Body) -> BTreeMap<usize, From> {
    let mut found = BTreeMap::new();
    let mut lays_of: BTreeMap<Role, Quat> = BTreeMap::new();
    let way = |stand: &Stand, body: &Body, from: Role, to: Role| {
        (stand.places[body.get(to)?] - stand.places[body.get(from)?]).try_normalize()
    };
    // Turns the figure's bone into the direction of the file's, by the shortest way after what its parent does already.
    let lay = |before: Quat, from: Role, to: Role| {
        let (theirs, ours) = (way(source, body, from, to), way(target, own, from, to));
        match (theirs, ours) {
            (Some(theirs), Some(ours)) => (Quat::from_rotation_arc(before * ours, theirs) * before).normalize(),
            _ => before,
        }
    };
    for side in SIDES {
        let arm = lay(Quat::IDENTITY, Role::UpperArm(side), Role::LowerArm(side));
        let forearm = lay(arm, Role::LowerArm(side), Role::Hand(side));
        let first = |finger| Role::Finger(side, finger, 0);
        // The four fingers say which way a palm looks, if both have them.
        let both = |finger: &crate::Finger| body.get(first(*finger)).and(own.get(first(*finger))).is_some();
        let known: Vec<_> = FINGERS[1..].iter().copied().filter(both).collect();
        let hand = known.get(known.len() / 2).map_or(forearm, |middle| lay(forearm, Role::Hand(side), first(*middle)));
        let palm = match (known.first(), known.last()) {
            (Some(one), Some(other)) if one != other => {
                let along = known.get(known.len() / 2).and_then(|middle| way(source, body, Role::Hand(side), first(*middle)));
                let theirs = way(source, body, first(*one), first(*other));
                let ours = way(target, own, first(*one), first(*other));
                along.zip(theirs).zip(ours).and_then(|((along, theirs), ours)| {
                    let theirs = theirs.reject_from_normalized(along).try_normalize()?;
                    let ours = (hand * ours).reject_from_normalized(along).try_normalize()?;
                    Some((Quat::from_axis_angle(along, ours.cross(theirs).dot(along).atan2(ours.dot(theirs))) * hand).normalize())
                })
            }
            _ => None,
        };
        let hand = palm.unwrap_or(hand);
        lays_of.extend([(Role::UpperArm(side), arm), (Role::LowerArm(side), forearm), (Role::Hand(side), hand)]);
        for finger in FINGERS {
            let mut before = hand;
            for number in 0..3 {
                let (this, next) = (Role::Finger(side, finger, number), Role::Finger(side, finger, number + 1));
                if number < 2 {
                    before = lay(before, this, next);
                }
                lays_of.insert(this, before);
            }
        }
        let thigh = lay(Quat::IDENTITY, Role::UpperLeg(side), Role::LowerLeg(side));
        let shin = lay(thigh, Role::LowerLeg(side), Role::Foot(side));
        // Both soles are flat on the ground, however high the ankles are above it. Only where the toes point can differ.
        let flat = |way: Option<Vec3>| way.and_then(|way| way.with_y(0.0).try_normalize());
        let toes = (Role::Foot(side), Role::Toes(side));
        let foot = flat(way(source, body, toes.0, toes.1)).zip(flat(way(target, own, toes.0, toes.1)));
        let foot = foot.map_or(Quat::IDENTITY, |(theirs, ours)| Quat::from_rotation_arc(ours, theirs));
        lays_of.extend([(Role::UpperLeg(side), thigh), (Role::LowerLeg(side), shin), (toes.0, foot), (toes.1, foot)]);
    }
    for (role, joint) in &own.joints {
        if !matches!(role, Role::Spine(_) | Role::Neck(_))
            && let Some(theirs) = body.get(*role)
        {
            let lays = lays_of.get(role).copied().unwrap_or(Quat::IDENTITY);
            found.insert(*joint as usize, From::Joint { joint: theirs, lays });
        }
    }
    // The back and the neck have any number of joints. Each of the figure's stands at the same part of the way.
    let hips = body.get(Role::Hips).unwrap_or_default();
    let mut back = vec![hips];
    back.extend(body.chain(Role::Spine));
    let mut neck = vec![*back.last().unwrap_or(&hips)];
    neck.extend(body.chain(Role::Neck));
    let nothing = neck.len() == 1;
    // Without a neck of its own, the file's head bends that of the figure as well.
    neck.extend(body.get(Role::Head).filter(|_| nothing));
    for (theirs, ours, open) in [(back, own.chain(Role::Spine), false), (neck, own.chain(Role::Neck), nothing)] {
        let count = if open { ours.len() + 1 } else { ours.len() };
        for (number, joint) in ours.into_iter().enumerate() {
            let along = (number + 1) as f32 / count as f32 * (theirs.len() - 1) as f32;
            let before = (along as usize).min(theirs.len() - 1);
            let after = (before + 1).min(theirs.len() - 1);
            let share = (along - before as f32).clamp(0.0, 1.0);
            found.insert(joint, From::Between { from: theirs[before], to: theirs[after], share });
        }
    }
    found
}

/// Holds each foot still for as long as it stands, and lets it go again within a moment. With the heel up it stands on the
/// toes, and the ankle goes on.
fn hold_feet(frames: &mut [Frame], apart: f32, target: &Stand) {
    for side in 0..2 {
        let tip = |frame: &Frame| frame.tips[side].map_or(Vec3::ZERO, |(way, share)| way * share);
        let mut feet: Vec<Vec3> = frames.iter().map(|frame| frame.feet[side] + tip(frame)).collect();
        let low = target.ground + target.ankle + LOW * target.leg;
        let stands: Vec<bool> = (0..feet.len()).map(|at| is_slow(&feet, at, apart, target) && feet[at].y < low).collect();
        hold(&mut feet, &stands, apart);
        frames.iter_mut().zip(feet).for_each(|(frame, foot)| frame.feet[side] = foot - tip(frame));
    }
}

/// The same for hands that are on the ground and still in the file. `held` is where the figure has its own. They are held over
/// the ground of the file, where a figure that crawls goes along, and are put back to where it is shown.
fn hold_hands(held: &mut [Vec<Vec3>; 2], frames: &[Frame], apart: f32, target: &Stand) {
    for (side, held) in held.iter_mut().enumerate() {
        let theirs: Vec<Vec3> = frames.iter().map(|frame| frame.hands[side]).collect();
        let presses = |at: usize| on_ground(frames[at].palms[side], target.leg) >= 1.0;
        let stands: Vec<bool> = (0..theirs.len()).map(|at| is_slow(&theirs, at, apart, target) && presses(at)).collect();
        held.iter_mut().zip(frames).for_each(|(hand, frame)| *hand -= frame.shift);
        hold(held, &stands, apart);
        held.iter_mut().zip(frames).for_each(|(hand, frame)| *hand += frame.shift);
    }
}

/// Up to 1 for a hand whose lowest joint is this high above the ground.
fn on_ground(palm: f32, leg: f32) -> f32 {
    let palm = palm / leg;
    let share = ((HANGS - palm) / (HANGS - PRESSES)).min((palm - DEEP) / (BELOW - DEEP)).clamp(0.0, 1.0);
    share * share * (3.0 - 2.0 * share)
}

/// 1 for toes on the ground, 0 for those in the air, by how much higher than usual they are in lengths of a leg.
fn bears(risen: f32) -> f32 {
    let share = ((SWINGS - risen) / (SWINGS - BEARS)).clamp(0.0, 1.0);
    share * share * (3.0 - 2.0 * share)
}

/// The part of a turn that goes about the upright axis.
fn heading(turn: Quat) -> Quat {
    let upright = Quat::from_xyzw(0.0, turn.y, 0.0, turn.w);
    if upright.length() > 1.0e-4 { upright.normalize() } else { Quat::IDENTITY }
}

fn is_slow(places: &[Vec3], at: usize, apart: f32, target: &Stand) -> bool {
    let (before, after) = (at.saturating_sub(1), (at + 1).min(places.len() - 1));
    let way = places[after] - places[before];
    way.length() / ((after - before).max(1) as f32 * apart * target.leg) < STANDS
}

/// Leaves what `stands` in one place over the ground.
fn hold(places: &mut [Vec3], stands: &[bool], apart: f32) {
    let eases = ((EASES / apart).round() as usize).max(1);
    let last = places.len();
    let mut at = 0;
    while at < last {
        let end = at + stands[at..].iter().take_while(|stands| **stands).count();
        if end - at > 2 {
            let still = places[at..end].iter().sum::<Vec3>() / (end - at) as f32;
            for (number, place) in places[at..end].iter_mut().enumerate() {
                // A clip that begins or ends while it stands may go round, and there it isn't let go.
                let into = if at == 0 { eases } else { number + 1 };
                let out = if end == last { eases } else { end - at - number };
                let held = (into.min(out) as f32 / eases as f32).min(1.0);
                let held = held * held * (3.0 - 2.0 * held);
                *place = place.lerp(Vec3::new(still.x, place.y, still.z), held);
            }
        }
        at = end.max(at + 1);
    }
}

/// Puts the beginning where the figure stands, and takes the way over the ground out if it is to stay there.
fn set_out(frames: &mut [Frame], way: Way, apart: f32, target: &Stand, own: &Body) {
    let stood = |role: Role| own.get(role).map_or(Vec3::ZERO, |joint| target.places[joint]);
    let stands = (stood(Role::UpperLeg(Side::Left)) + stood(Role::UpperLeg(Side::Right))) * 0.5;
    let path: Vec<Vec3> = frames.iter().map(|frame| frame.legs.with_y(0.0)).collect();
    let (Some(first), Some(last)) = (path.first().copied(), path.last().copied()) else { return };
    let mut gone: Vec<Vec3> = match way {
        Way::Root => vec![first; path.len()],
        Way::InPlace => (0..path.len()).map(|at| first.lerp(last, at as f32 / (path.len() - 1).max(1) as f32)).collect(),
    };
    // Who sets off, stops or turns back doesn't go at one speed. Then only the sway of a step is left.
    let strays = path.iter().zip(&gone).map(|(at, gone)| at.distance(*gone)).fold(0.0, f32::max);
    if way == Way::InPlace && strays > 0.4 * target.leg {
        let half = (0.5 / apart) as usize;
        gone = (0..path.len())
            .map(|at| {
                let reach = half.min(at).min(path.len() - 1 - at);
                let near = &path[at - reach..=at + reach];
                near.iter().sum::<Vec3>() / near.len() as f32
            })
            .collect();
    }
    for (frame, gone) in frames.iter_mut().zip(gone) {
        let shift = stands.with_y(0.0) - gone;
        frame.shift = shift;
        frame.legs += shift;
        frame.feet.iter_mut().for_each(|foot| *foot += shift);
    }
}

/// The figure that the clip is for, in one frame after the other.
struct Figure<'a> {
    rig: &'a Rig,
    target: &'a Stand,
    pose: Vec<Placement>,
    /// In the space both share, without the size of the joints.
    places: Vec<Affine3A>,
    /// How each joint that the clip moves is turned in that space.
    turns: BTreeMap<usize, Quat>,
    hips: usize,
    legs: [[Option<usize>; 4]; 2],
    /// Upper arm, forearm and hand.
    arms: [[Option<usize>; 3]; 2],
    /// The joints of each hand that count for how high it is.
    palms: [Vec<usize>; 2],
    /// Where it has its back.
    back: Vec3,
    /// Where the hips are, seen from the middle between the thighs.
    above: Vec3,
    hips_at: Vec3,
}

impl<'a> Figure<'a> {
    fn new(rig: &'a Rig, own: &Body, target: &'a Stand, back: Vec3, hands: &[Vec<Role>; 2]) -> Self {
        let legs = SIDES.map(|side| {
            [Role::UpperLeg(side), Role::LowerLeg(side), Role::Foot(side), Role::Toes(side)].map(|role| own.get(role))
        });
        let arms = SIDES.map(|side| [Role::UpperArm(side), Role::LowerArm(side), Role::Hand(side)].map(|role| own.get(role)));
        let palms = [0, 1].map(|side: usize| hands[side].iter().filter_map(|role| own.get(*role)).collect());
        let hips = own.get(Role::Hips).unwrap_or_default();
        let thigh = |side: usize| legs[side][0].map_or(Vec3::ZERO, |joint| target.places[joint]);
        let above = target.places[hips] - (thigh(0) + thigh(1)) * 0.5;
        let (pose, places, turns) = (vec![], vec![], BTreeMap::new());
        Self { rig, target, pose, places, turns, hips, legs, arms, palms, back, above, hips_at: Vec3::ZERO }
    }

    fn stand(&mut self, frame: &Frame, from: &BTreeMap<usize, From>) {
        self.turns.clear();
        for (joint, from) in from {
            let since = match from {
                From::Joint { joint, lays } => frame.since[*joint] * *lays,
                From::Between { from, to, share } => frame.since[*from].slerp(frame.since[*to], *share),
            };
            self.turns.insert(*joint, (since * self.target.turns[*joint]).normalize());
        }
        let hips = self.turns.get(&self.hips).copied().unwrap_or(self.target.turns[self.hips]);
        self.hips_at = frame.legs + hips * self.target.turns[self.hips].inverse() * self.above;
        self.place();
    }

    /// Finds the pose that has the turns, joint by joint from above.
    fn place(&mut self) {
        self.pose.clear();
        self.places.clear();
        for (at, joint) in self.rig.joints.iter().enumerate() {
            let above = joint.parent.map_or(Affine3A::from_quat(self.target.turn), |parent| self.places[parent as usize]);
            let mut place = joint.rest;
            if let Some(turn) = self.turns.get(&at) {
                place.rotation = (turn_of(&above).inverse() * *turn).normalize();
            }
            if at == self.hips && above.matrix3.determinant().abs() > 1.0e-18 {
                place.translation = above.inverse().transform_point3(self.hips_at);
            }
            self.places.push(above * place.matrix());
            self.pose.push(place);
        }
    }

    fn at(&self, joint: usize) -> Vec3 {
        self.places[joint].translation.into()
    }

    fn hands(&self) -> [Vec3; 2] {
        self.arms.map(|arm| arm[2].map_or(Vec3::ZERO, |hand| self.at(hand)))
    }

    /// Bends the legs until the ankles are where they belong. The knee stays on its side.
    fn put_feet(&mut self, frame: &Frame) {
        for (side, leg) in self.legs.into_iter().enumerate() {
            let [Some(thigh), Some(shin), Some(foot), toes] = leg else { continue };
            let ankle = self.at(foot);
            let mut goal = frame.feet[side];
            // Somebody who pushes off turns the foot about the toes. How far the ankle goes by that depends on how the foot is
            // made, so on one of other proportions the toes would hover and slide.
            if let (Some(toes), Some((way, share))) = (toes, frame.tips[side]) {
                let turned = self.turns.get(&foot).map_or(Quat::IDENTITY, |turn| *turn * self.target.turns[foot].inverse());
                let flat = heading(turned) * (self.target.places[toes] - self.target.places[foot]);
                goal += ((way - (self.at(toes) - ankle - flat)) * share).clamp_length_max(0.2 * self.target.leg);
            }
            // Toes of another length would go through the ground, unless they are below it in the file as well.
            if let Some(toes) = toes {
                let lowest = (self.target.places[toes].y).min(self.target.ground + frame.toes[side].max(-0.05 * self.target.leg));
                let is = goal.y + self.at(toes).y - ankle.y;
                goal.y += (lowest - is).clamp(0.0, 0.1 * self.target.leg);
            }
            // A straight leg bends to where the toes point.
            let forward = toes.map_or(Vec3::ZERO, |toes| self.at(toes) - ankle);
            self.bend([thigh, shin, foot], goal, forward);
        }
        self.place();
    }

    /// Bends the arms until hands that are on the ground in the file are on it here. `held` is where they are over it.
    fn put_hands(&mut self, frame: &Frame, held: [Vec3; 2]) {
        for (side, arm) in self.arms.into_iter().enumerate() {
            let [Some(upper), Some(lower), Some(hand)] = arm else { continue };
            let share = on_ground(frame.palms[side], self.target.leg);
            if share <= 0.0 {
                continue;
            }
            let lowest = self.palms[side].iter().map(|joint| self.at(*joint).y).fold(f32::MAX, f32::min);
            let wanted = self.target.ground + frame.palms[side].max(PALM * self.target.leg);
            let goal = held[side] + Vec3::Y * (wanted - lowest) * share;
            // A straight arm bends with the elbow to the back, as it is turned.
            let back = self.turns.get(&upper).map_or(self.back, |turn| *turn * self.target.turns[upper].inverse() * self.back);
            self.bend([upper, lower, hand], goal, back);
        }
        self.place();
    }

    /// Turns the two bones between three joints until the last of them is at `goal`, or as near as they reach. The joint in
    /// the middle stays on its side, or goes `forward` if there is none.
    fn bend(&mut self, [upper, lower, end]: [usize; 3], goal: Vec3, forward: Vec3) {
        let (top, middle, last) = (self.at(upper), self.at(lower), self.at(end));
        let (above, below) = (top.distance(middle), middle.distance(last));
        let reach = goal - top;
        let far = reach.length().clamp((above - below).abs() + 1.0e-4 * self.target.leg, (above + below) * STRETCH);
        let Some(along) = reach.try_normalize() else { return };
        let Some(was) = (last - top).try_normalize() else { return };
        let swing = Quat::from_rotation_arc(was, along);
        let mut points = swing * (middle - top).reject_from_normalized(was);
        if points.length() < 0.01 * above {
            points += (swing * forward).reject_from_normalized(along).normalize_or_zero() * 0.01 * above;
        }
        let Some(points) = points.reject_from_normalized(along).try_normalize() else { return };
        let share = ((above * above + far * far - below * below) / (2.0 * above * far)).clamp(-1.0, 1.0);
        let bent = top + (along * share + points * (1.0 - share * share).sqrt()) * above;
        let ends = top + along * far;
        let turn = |from: Vec3, to: Vec3| Quat::from_rotation_arc(from.normalize_or(Vec3::Y), to.normalize_or(Vec3::Y));
        for (joint, by) in [(upper, turn(middle - top, bent - top)), (lower, turn(last - middle, ends - bent))] {
            if let Some(turn) = self.turns.get_mut(&joint) {
                *turn = (by * *turn).normalize();
            }
        }
    }
}
