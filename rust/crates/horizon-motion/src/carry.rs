//! Carries a clip over from one figure to another.
//!
//! Both are turned the same way first, up and forwards. What counts is how a joint is turned against the pose in which its
//! figure stands, in the space of the model: which way the axes of a bone point is different in every program. Arms and legs
//! that hang in another direction in that pose are laid on each other before, so a T pose goes with an A pose. The way of the
//! hips is as much longer or shorter as the legs are. At last the legs are bent once more until the feet are where the same
//! scale puts them, so a foot that stands still in the file stands still on the figure.

use std::collections::BTreeMap;

use glam::{Affine3A, Mat3, Quat, Vec3};
use horizon_mesh3d::rig::{Clip, Placement, Rig, Track, turn_of};
use serde::{Deserialize, Serialize};

use crate::body::{Body, FINGERS, Role, SIDES, Side};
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
    /// Bends the legs so that the feet are where they are in the file, and holds those still that stand.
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
/// Part of its length that a leg is stretched to at most. A straight one snaps when it bends again.
const STRETCH: f32 = 0.998;
/// What keys may be off, in radians and in lengths of a leg.
const NEAR_TURN: f32 = 0.0009;
const NEAR_PLACE: f32 = 0.0002;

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
}

/// Makes a clip of `from` into one of `to`. `body` says what the joints of the file are, and `own` those of the figure.
pub fn carry_over(from: &Motion, body: &Body, clip: &Clip, to: &Motion, own: &Body, how: &Carry) -> Result<Clip, MotionError> {
    for (body, rig) in [(body, &from.rig), (own, &to.rig)] {
        let missing = body.missing();
        if !missing.is_empty() || !body.is_sound(rig) {
            return Err(MotionError::Unknown { missing });
        }
    }
    let odd = |message: &str| MotionError::Damaged { name: clip.name.clone(), message: message.into() };
    let flat = || odd("one of the two figures has no legs that one could measure");
    let (to, rest) = (&to.rig, &to.stance);
    let (theirs, ours) = (axes(&from.stance, body).ok_or_else(flat)?, axes(rest, own).ok_or_else(flat)?);
    let turn = Quat::from_mat3(&(ours * theirs.transpose())).normalize();
    let source = Stand::of(&from.stance, body, &from.rig, turn).ok_or_else(flat)?;
    // Upright, so that its ground is a height.
    let upright = Quat::from_rotation_arc(ours.y_axis.normalize(), Vec3::Y);
    let source = Stand { turn: upright * source.turn, ..Stand::of(&from.stance, body, &from.rig, upright * turn).ok_or(odd("it doesn't stand"))? };
    let target = Stand::of(rest, own, to, upright).ok_or_else(flat)?;

    let whole = clip.seconds.max(0.0);
    let [starts, ends] = how.part.map_or([0.0, whole], |part| part.map(|time| time.clamp(0.0, whole)));
    let seconds = (ends - starts).abs();
    // A pose that stands still has no length, and all of it may be taken.
    if how.part.is_some() && (seconds.is_nan() || seconds <= 0.0) {
        return Err(odd("nothing of it lies in the part that is wanted"));
    }
    let rate = if how.rate.is_finite() { how.rate.clamp(1.0, 240.0) } else { 30.0 };
    let steps = (seconds * rate).ceil().max(1.0);
    if steps as usize > MOST_FRAMES {
        return Err(odd("it is longer than an hour"));
    }
    let times: Vec<f32> = (0..=steps as usize).map(|step| seconds * step as f32 / steps).collect();
    let apart = (seconds / steps).max(1.0e-4);

    let scale = target.leg / source.leg;
    let map = |at: Vec3| Vec3::new(at.x * scale, target.ground + target.ankle + (at.y - source.ankle) * scale, at.z * scale);
    let joint = |role: Role| body.get(role).unwrap_or_default();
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
        frames.push(Frame {
            since: since.collect(),
            legs: map((at(Role::UpperLeg(Side::Left)) + at(Role::UpperLeg(Side::Right))) * 0.5),
            feet: SIDES.map(|side| map(at(Role::Foot(side)))),
            toes: SIDES.map(|side| toes(side) * scale),
        });
    }
    if frames.iter().any(|f| !f.legs.is_finite() || f.feet.iter().any(|foot| !foot.is_finite()) || f.since.iter().any(|q| !q.is_finite())) {
        return Err(odd("its joints go to places that are not finite"));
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
    let mut figure = Figure::new(to, own, &target);
    let mut turned: BTreeMap<usize, Vec<Quat>> = from_where.keys().map(|joint| (*joint, vec![])).collect();
    let hips = own.get(Role::Hips).unwrap_or_default();
    let mut hips_at = vec![];
    for frame in &frames {
        figure.stand(frame, &from_where);
        if how.feet {
            figure.put_feet(frame);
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
    Ok(Clip { name: clip.name.clone(), seconds, tracks })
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

/// Holds each foot still for as long as it stands, and lets it go again within a moment.
fn hold_feet(frames: &mut [Frame], apart: f32, target: &Stand) {
    let eases = ((EASES / apart).round() as usize).max(1);
    for side in 0..2 {
        let stands: Vec<bool> = (0..frames.len())
            .map(|at| {
                let (before, after) = (at.saturating_sub(1), (at + 1).min(frames.len() - 1));
                let way = frames[after].feet[side] - frames[before].feet[side];
                let fast = way.length() / ((after - before).max(1) as f32 * apart * target.leg);
                fast < STANDS && frames[at].feet[side].y < target.ground + target.ankle + LOW * target.leg
            })
            .collect();
        let mut at = 0;
        while at < frames.len() {
            let end = at + stands[at..].iter().take_while(|stands| **stands).count();
            if end - at > 2 {
                let still = frames[at..end].iter().map(|frame| frame.feet[side]).sum::<Vec3>() / (end - at) as f32;
                let last = frames.len();
                for (number, frame) in frames[at..end].iter_mut().enumerate() {
                    // A clip that begins or ends while the foot stands may go round, and there it isn't let go.
                    let into = if at == 0 { eases } else { number + 1 };
                    let out = if end == last { eases } else { end - at - number };
                    let held = (into.min(out) as f32 / eases as f32).min(1.0);
                    let held = held * held * (3.0 - 2.0 * held);
                    let foot = &mut frame.feet[side];
                    *foot = foot.lerp(Vec3::new(still.x, foot.y, still.z), held);
                }
            }
            at = end.max(at + 1);
        }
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
    /// Where the hips are, seen from the middle between the thighs.
    above: Vec3,
    hips_at: Vec3,
}

impl<'a> Figure<'a> {
    fn new(rig: &'a Rig, own: &Body, target: &'a Stand) -> Self {
        let legs = SIDES.map(|side| {
            [Role::UpperLeg(side), Role::LowerLeg(side), Role::Foot(side), Role::Toes(side)].map(|role| own.get(role))
        });
        let hips = own.get(Role::Hips).unwrap_or_default();
        let thigh = |side: usize| legs[side][0].map_or(Vec3::ZERO, |joint| target.places[joint]);
        let above = target.places[hips] - (thigh(0) + thigh(1)) * 0.5;
        Self { rig, target, pose: vec![], places: vec![], turns: BTreeMap::new(), hips, legs, above, hips_at: Vec3::ZERO }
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

    /// Bends the legs until the ankles are where they belong. The knee stays on its side.
    fn put_feet(&mut self, frame: &Frame) {
        let at = |figure: &Self, joint: usize| Vec3::from(figure.places[joint].translation);
        for (side, leg) in self.legs.into_iter().enumerate() {
            let [Some(thigh), Some(shin), Some(foot), toes] = leg else { continue };
            let (top, knee, ankle) = (at(self, thigh), at(self, shin), at(self, foot));
            let mut goal = frame.feet[side];
            // Toes of another length would go through the ground, unless they are below it in the file as well.
            if let Some(toes) = toes {
                let lowest = (self.target.places[toes].y).min(self.target.ground + frame.toes[side].max(-0.05 * self.target.leg));
                let is = goal.y + at(self, toes).y - ankle.y;
                goal.y += (lowest - is).clamp(0.0, 0.1 * self.target.leg);
            }
            let (upper, lower) = (top.distance(knee), knee.distance(ankle));
            let reach = goal - top;
            let far = reach.length().clamp((upper - lower).abs() + 1.0e-4 * self.target.leg, (upper + lower) * STRETCH);
            let Some(along) = reach.try_normalize() else { continue };
            let Some(was) = (ankle - top).try_normalize() else { continue };
            let swing = Quat::from_rotation_arc(was, along);
            // Where the knee points, and for a straight leg where the toes do.
            let forward = toes.map_or(Vec3::ZERO, |toes| at(self, toes) - ankle);
            let mut points = swing * (knee - top).reject_from_normalized(was);
            if points.length() < 0.01 * upper {
                points += (swing * forward).reject_from_normalized(along).normalize_or_zero() * 0.01 * upper;
            }
            let Some(points) = points.reject_from_normalized(along).try_normalize() else { continue };
            let share = ((upper * upper + far * far - lower * lower) / (2.0 * upper * far)).clamp(-1.0, 1.0);
            let bent = top + (along * share + points * (1.0 - share * share).sqrt()) * upper;
            let ends = top + along * far;
            let turn = |from: Vec3, to: Vec3| Quat::from_rotation_arc(from.normalize_or(Vec3::Y), to.normalize_or(Vec3::Y));
            for (joint, by) in [(thigh, turn(knee - top, bent - top)), (shin, turn(ankle - knee, ends - bent))] {
                if let Some(turn) = self.turns.get_mut(&joint) {
                    *turn = (by * *turn).normalize();
                }
            }
        }
        self.place();
    }
}
