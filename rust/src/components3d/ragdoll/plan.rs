//! Which bones of a model become the parts of a figure that falls, how far each of them bends, and how they start from two
//! poses of a clip.

use std::f32::consts::FRAC_PI_2;

use glam::{Affine3A, Quat, Vec3};

use horizon_motion::{Role, Side};

use crate::components3d::Anatomy;
use crate::physics3d::{Bend3D, RagdollPart3D};
use crate::render3d::nanite::mesh3d::rig::{Pose, Rig, turn_of};
use crate::rig3d::{ColliderEdit, LimitEdit};

/// More parts than this say nothing more about how somebody falls. Fingers and toes go with the hand and the foot.
const MOST: usize = 24;
/// Of the height of the model: how large a bone is with all that hangs on it, and how far from the one before it, to be a
/// part of its own.
const LARGE: f32 = 0.08;
/// Of the height of the model: by how much a belly makes the hips thicker, and by how much they go to the front for it. So they
/// stand out by twice as much there, by once to the sides, above and below, and not at all at the back.
const BELLY: f32 = 0.012;
/// Degrees by which the thighs of somebody lean from each other at most.
const SPLITS: f32 = 85.0;
/// Metres a second that a clip moves the hips at most when somebody begins to fall. One that jumps has no speed.
const FASTEST: f32 = 6.0;

/// A part in the space of the model, at rest.
#[derive(Clone, Copy, Debug)]
pub struct Planned {
    pub joint: u32,
    pub parent: Option<u8>,
    pub ends: [Vec3; 2],
    pub radius: f32,
    /// How heavy it is, beside the others.
    pub weight: f32,
    pub bend: Bend3D,
    /// From the pose at rest to the middle of where it can go.
    pub lean: Quat,
    /// The parts that it goes through, by a bit for the number of each.
    pub apart: u32,
}

/// A collider of a ragdoll and the joint that it hangs on, as an editor shows them. Everything is in the space of the model in
/// its bind pose, in metres and radians.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RagdollShape {
    pub joint: u32,
    /// The joint of the collider that it hangs on. The one where the ragdoll begins hangs on none.
    pub parent: Option<u32>,
    /// The two ends of the middle line. The caps go further by the radius.
    pub ends: [Vec3; 2],
    pub radius: f32,
    /// How far it bends. `None` where the ragdoll begins.
    pub limit: Option<Bend3D>,
    /// From the bind pose to the middle of where it can go.
    pub lean: Quat,
}

impl RagdollShape {
    /// Of the whole capsule with both caps.
    pub fn height(&self) -> f32 {
        self.ends[0].distance(self.ends[1]) + self.radius * 2.0
    }
}

/// The colliders of the ragdoll of a model, with what somebody changed about them. Empty for a model that can't have one.
pub fn ragdoll_shapes(rig: &Rig, anatomy: &Anatomy) -> Vec<RagdollShape> {
    let parts = Plan::of(rig, anatomy).parts;
    let shape = |part: &Planned| RagdollShape {
        joint: part.joint,
        parent: part.parent.map(|parent| parts[usize::from(parent)].joint),
        ends: part.ends,
        radius: part.radius,
        limit: part.parent.map(|_| part.bend),
        lean: part.lean,
    };
    parts.iter().map(shape).collect()
}

impl Planned {
    /// Whether the joint of this one is within the other. However it bends, it doesn't get out of it.
    fn is_rooted_in(&self, joint: Vec3, other: &Self) -> bool {
        let [from, to] = other.ends;
        let along = to - from;
        let share = ((joint - from).dot(along) / along.length_squared().max(1.0e-12)).clamp(0.0, 1.0);
        joint.distance(from + along * share) < self.radius + other.radius
    }

    /// Gives it the size that somebody wants. It grows away from its joint, and to both sides if it doesn't begin there, as
    /// with the hips.
    fn resize(&mut self, edit: &ColliderEdit, joint: Vec3) {
        let [from, to] = self.ends;
        let (long, along) = (from.distance(to), (to - from).normalize_or(Vec3::Y));
        self.radius = edit.radius.unwrap_or(self.radius);
        let wanted = edit.height.map_or(long, |height| (height - self.radius * 2.0).max(0.0));
        self.ends = if from.distance(joint) < 0.05 * long.max(self.radius) {
            [from, from + along * wanted]
        } else {
            let middle = (from + to) * 0.5;
            [middle - along * wanted * 0.5, middle + along * wanted * 0.5]
        };
    }

    /// Lets it bend as far as somebody wants. What isn't said about the kind of its joint stays as it is.
    fn limit(&mut self, edit: &LimitEdit) {
        match &mut self.bend {
            Bend3D::Hinge { from, to, .. } => {
                let [min, max] = [edit.min.map_or(*from, f32::to_radians), edit.max.map_or(*to, f32::to_radians)];
                (*from, *to) = (min.min(max), max.max(min));
            }
            Bend3D::Ball { swing, side, .. } => {
                if let Some(wanted) = edit.swing.map(f32::to_radians) {
                    (*side, *swing) = ((*side * wanted / swing.max(1.0e-3)).min(wanted.max(FRAC_PI_2)), wanted);
                }
            }
        }
    }
}

/// Which bones of a model become parts.
#[derive(Debug)]
pub struct Plan {
    /// Each after the one it hangs on. The first are the hips.
    pub parts: Vec<Planned>,
    pub front: Vec3,
    /// The joint of the head.
    pub head: Option<u32>,
    /// The two thighs, and how far they lean from each other at most, in radians.
    pub thighs: Option<([u8; 2], f32)>,
    /// The upper arms, and the forearm on each of them. Nobody on four legs has any.
    pub arms: [Option<(u8, Option<u8>)>; 2],
    /// The thighs with the shin on each of them. Nobody on four legs has any.
    pub legs: [Option<(u8, u8)>; 2],
}

/// What a bone is, as far as its name says.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Limb {
    Hips,
    Spine,
    Neck,
    Head,
    Collar,
    UpperArm,
    Forearm,
    Hand,
    Thigh,
    /// Its name doesn't say which half of a leg it is.
    Leg,
    Shin,
    Foot,
    Other,
}

impl Limb {
    /// By the names that Mixamo, Unreal, 3ds Max, VRM and Blender's rigs give them.
    pub fn of(name: &str) -> Self {
        let name: String = name.chars().filter(|c| c.is_alphanumeric()).collect::<String>().to_lowercase();
        let known: [(&[&str], Self); 12] = [
            (&["armature"], Self::Other),
            (&["forearm", "lowerarm", "elbow"], Self::Forearm),
            (&["upperarm"], Self::UpperArm),
            (&["upleg", "upperleg", "thigh"], Self::Thigh),
            (&["lowerleg", "calf", "shin", "knee"], Self::Shin),
            (&["clavicle", "shoulder", "collar"], Self::Collar),
            (&["hand", "fist", "wrist"], Self::Hand),
            (&["foot", "ankle"], Self::Foot),
            (&["head"], Self::Head),
            (&["neck"], Self::Neck),
            (&["hips", "pelvis"], Self::Hips),
            (&["spine", "chest", "torso", "abdomen"], Self::Spine),
        ];
        let found = known.iter().find(|(words, _)| words.iter().any(|word| name.contains(word)));
        match found {
            Some((_, limb)) => *limb,
            None if name.contains("arm") => Self::UpperArm,
            None if name.contains("leg") => Self::Leg,
            None => Self::Other,
        }
    }

    /// What all of them are. Mixamo calls a shin "Leg" and has "UpLeg" above it. Where nothing says that it is a thigh, the
    /// leg is one itself.
    pub fn all(rig: &Rig) -> Vec<Self> {
        let mut limbs: Vec<Self> = vec![];
        for joint in &rig.joints {
            let mut above = std::iter::successors(joint.parent, |at| rig.joints[*at as usize].parent);
            let limb = match Self::of(&joint.name) {
                Self::Leg if above.any(|at| limbs[at as usize] == Self::Thigh) => Self::Shin,
                Self::Leg => Self::Thigh,
                limb => limb,
            };
            limbs.push(limb);
        }
        limbs
    }

    /// What all of them are to the body, and by their names where it says nothing. The second says which lie between two parts
    /// of an arm or a leg and go along with the upper one, as the halves do that Rigify makes.
    pub fn known(rig: &Rig, anatomy: &Anatomy) -> (Vec<Self>, Vec<bool>) {
        let mut limbs = Self::all(rig);
        if let Some(hips) = anatomy.joint(Role::Hips) {
            limbs.iter_mut().enumerate().filter(|(at, limb)| *at != hips && **limb == Self::Hips).for_each(|(_, limb)| *limb = Self::Other);
        }
        for (role, joint) in &anatomy.mapping.body.joints {
            limbs[*joint as usize] = match role {
                Role::Hips => Self::Hips,
                Role::Spine(_) => Self::Spine,
                Role::Neck(_) => Self::Neck,
                Role::Head => Self::Head,
                Role::Clavicle(_) => Self::Collar,
                Role::UpperArm(_) => Self::UpperArm,
                Role::LowerArm(_) => Self::Forearm,
                Role::Hand(_) => Self::Hand,
                Role::UpperLeg(_) => Self::Thigh,
                Role::LowerLeg(_) => Self::Shin,
                Role::Foot(_) => Self::Foot,
                Role::Finger(..) | Role::Toes(_) => continue,
            };
        }
        let mut along = vec![false; limbs.len()];
        for side in [Side::Left, Side::Right] {
            for (above, below) in [
                (Role::Clavicle(side), Role::UpperArm(side)),
                (Role::UpperArm(side), Role::LowerArm(side)),
                (Role::LowerArm(side), Role::Hand(side)),
                (Role::UpperLeg(side), Role::LowerLeg(side)),
                (Role::LowerLeg(side), Role::Foot(side)),
            ] {
                let (Some(above), Some(below)) = (anatomy.joint(above), anatomy.joint(below)) else { continue };
                let up = |joint: usize| rig.joints[joint].parent.map(|parent| parent as usize);
                for joint in std::iter::successors(up(below), |joint| up(*joint)).take_while(|joint| *joint > above) {
                    along[joint] = true;
                }
            }
        }
        (limbs, along)
    }

    /// Of a hundred kilograms of somebody, how many are in it, on both sides together.
    fn weighs(self) -> Option<f32> {
        Some(match self {
            Self::Hips => 14.0,
            Self::Spine => 34.0,
            Self::Neck => 2.0,
            Self::Head => 6.0,
            Self::Collar => 3.0,
            Self::UpperArm => 5.4,
            Self::Forearm => 3.2,
            Self::Hand => 1.2,
            Self::Thigh | Self::Leg => 20.0,
            Self::Shin => 9.3,
            Self::Foot => 2.9,
            Self::Other => return None,
        })
    }

    /// How far it is at least from the part above it, as a part of the height, to be one itself. Many short and light ones
    /// in a row give way under a heavy body, so necks and collarbones go with the chest.
    fn apart(self) -> f32 {
        match self {
            Self::Neck | Self::Collar => f32::MAX,
            Self::Spine | Self::Other => 0.08,
            _ => 0.04,
        }
    }

    fn is_trunk(self) -> bool {
        matches!(self, Self::Hips | Self::Spine | Self::Neck | Self::Head | Self::Collar)
    }

    /// How thick it is at most, as a part of the height.
    fn thick(self) -> f32 {
        match self {
            Self::Hips | Self::Spine => 0.08,
            Self::Head => 0.06,
            Self::Thigh | Self::Leg => 0.05,
            Self::Shin => 0.035,
            Self::Neck | Self::Collar | Self::UpperArm => 0.03,
            Self::Forearm | Self::Hand | Self::Foot => 0.025,
            Self::Other => 0.07,
        }
    }

    /// Degrees to the front and to the back, to the sides, and about itself.
    fn bends(self) -> (f32, f32, f32) {
        match self {
            // A back is one or two parts, whatever bones there are.
            Self::Hips | Self::Spine => (35.0, 25.0, 25.0),
            Self::Neck => (25.0, 25.0, 25.0),
            // With the neck, which is no part of its own.
            Self::Head => (50.0, 40.0, 50.0),
            Self::Collar => (10.0, 10.0, 5.0),
            Self::UpperArm => (85.0, 85.0, 45.0),
            Self::Hand => (45.0, 25.0, 20.0),
            Self::Thigh | Self::Leg => (60.0, 30.0, 25.0),
            Self::Foot => (35.0, 15.0, 15.0),
            Self::Shin | Self::Forearm | Self::Other => (30.0, 30.0, 20.0),
        }
    }
}

/// Whether the name says that a bone only helps others, or carries hair and clothes. Those go with what they hang on.
pub fn helps(name: &str) -> bool {
    const ALONE: [&str; 5] = ["ik", "pole", "roll", "target", "ctrl"];
    const INSIDE: [&str; 9] = ["twist", "hair", "skirt", "cloth", "cape", "ribbon", "weapon", "breast", "ponytail"];
    words(name).iter().any(|word| ALONE.contains(&word.as_str()) || INSIDE.iter().any(|part| word.contains(part)))
}

/// The words in the name of a bone, in small letters and without its numbers.
pub fn words(name: &str) -> Vec<String> {
    let mut words: Vec<String> = vec![];
    let mut before = ' ';
    for c in name.chars() {
        // A new word begins after a mark and at a large letter behind a small one.
        let goes_on = c.is_alphabetic() && before.is_alphabetic() && !(c.is_uppercase() && before.is_lowercase());
        if c.is_alphabetic() {
            if !goes_on {
                words.push(String::new());
            }
            words.last_mut().into_iter().for_each(|word| word.extend(c.to_lowercase()));
        }
        before = c;
    }
    words
}

/// A box that begins empty.
#[derive(Clone, Copy, Debug)]
struct Room {
    low: Vec3,
    high: Vec3,
}

impl Room {
    const NONE: Self = Self { low: Vec3::MAX, high: Vec3::MIN };

    fn take(&mut self, point: Vec3) {
        (self.low, self.high) = (self.low.min(point), self.high.max(point));
    }
    fn is_empty(&self) -> bool {
        !self.low.cmple(self.high).all()
    }
    fn size(&self) -> Vec3 {
        if self.is_empty() { Vec3::ZERO } else { self.high - self.low }
    }
    fn middle(&self) -> Vec3 {
        (self.low + self.high) * 0.5
    }
}

impl Plan {
    pub fn of(rig: &Rig, anatomy: &Anatomy) -> Self {
        let none = Self { parts: vec![], front: anatomy.front, head: None, thighs: None, arms: [None; 2], legs: [None; 2] };
        let places = rig.joints_of(&rig.rest());
        let points: Vec<Vec3> = places.iter().map(|place| place.translation.into()).collect();
        // What goes with each joint, and with all that hangs on it.
        let mut own = vec![Room::NONE; places.len()];
        for bone in rig.bones.iter().filter(|bone| bone.low.cmple(bone.high).all()) {
            let place = places[bone.joint as usize] * bone.bind;
            for corner in 0..8 {
                let far = glam::BVec3::new(corner & 1 != 0, corner & 2 != 0, corner & 4 != 0);
                own[bone.joint as usize].take(place.transform_point3(Vec3::select(far, bone.high, bone.low)));
            }
        }
        let mut helps: Vec<bool> = rig.joints.iter().map(|joint| helps(&joint.name)).collect();
        anatomy.mapping.body.joints.values().for_each(|joint| helps[*joint as usize] = false);
        let mut below: Vec<Room> =
            own.iter().zip(&helps).map(|(own, helps)| if *helps { Room::NONE } else { *own }).collect();
        let mut all = Room::NONE;
        for joint in (0..places.len()).rev().collect::<Vec<_>>() {
            if below[joint].is_empty() {
                continue;
            }
            if !helps[joint] {
                below[joint].take(points[joint]);
            }
            let Room { low, high } = below[joint];
            for point in [low, high] {
                all.take(point);
                if let Some(parent) = rig.joints[joint].parent {
                    below[parent as usize].take(point);
                }
            }
        }
        let height = all.size().max_element();
        if !(height.is_finite() && height > 1.0e-6) {
            return none;
        }
        let counts = |joint: usize| !helps[joint] && !below[joint].is_empty();
        let (limbs, along) = Limb::known(rig, anatomy);
        // The hips by their name, or else the joint on which most of the model hangs, as far down as it forks.
        let carries = |joint: usize| below[joint].size().max_element() > 0.6 * height;
        let named = (0..places.len()).find(|joint| counts(*joint) && limbs[*joint] == Limb::Hips && carries(*joint));
        let forks = || {
            let mut at = (0..places.len()).find(|joint| counts(*joint))?;
            loop {
                let mut on = (at + 1..places.len()).filter(|j| rig.joints[*j].parent == Some(at as u32) && counts(*j));
                match (on.next(), on.next()) {
                    (Some(only), None) if own[at].is_empty() => at = only,
                    _ => return Some(at),
                }
            }
        };
        let Some(top) = named.or_else(forks) else { return none };

        // Joints come after their parents.
        let mut holder: Vec<Option<usize>> = vec![None; places.len()];
        let mut kept = vec![top];
        holder[top] = Some(top);
        for joint in top + 1..places.len() {
            let Some(above) = rig.joints[joint].parent.and_then(|parent| holder[parent as usize]) else { continue };
            let is_large = below[joint].size().max_element() >= LARGE * height;
            let is_apart = points[joint].distance(points[above]) >= limbs[joint].apart() * height;
            holder[joint] = Some(if counts(joint) && is_large && is_apart && !along[joint] { joint } else { above });
            if holder[joint] == Some(joint) {
                kept.push(joint);
            }
        }
        if kept.len() > MOST {
            // What hangs on one is never larger than that, so nobody loses the one above.
            let mut by_size = kept.clone();
            by_size.sort_by(|a, b| below[*b].size().max_element().total_cmp(&below[*a].size().max_element()).then(a.cmp(b)));
            by_size.truncate(MOST);
            kept.retain(|joint| *joint == top || by_size.contains(joint));
        }
        let above = |joint: usize| {
            let mut next = rig.joints[joint].parent;
            while let Some(parent) = next {
                if let Some(at) = kept.iter().position(|kept| *kept == parent as usize) {
                    return Some(at);
                }
                next = rig.joints[parent as usize].parent;
            }
            None
        };
        let parents: Vec<Option<usize>> = kept.iter().map(|joint| if *joint == top { None } else { above(*joint) }).collect();

        // Toes point to the front, whichever way the model was made.
        let feet = kept.iter().filter(|joint| limbs[**joint] == Limb::Foot);
        let toes: Vec3 = feet.map(|joint| below[*joint].middle() - points[*joint]).sum();
        let toes = Vec3::new(toes.x, 0.0, toes.z);
        let front = if toes.length() > 0.02 * height { toes.normalize() } else { anatomy.front };

        let parts = kept.iter().enumerate().map(|(at, &joint)| {
            let (limb, from) = (limbs[joint], points[joint]);
            let hangs: Vec<usize> = (0..kept.len()).filter(|on| parents[*on] == Some(at)).map(|on| kept[on]).collect();
            let room = if hangs.is_empty() || own[joint].is_empty() { below[joint] } else { own[joint] };
            let to = match hangs.len() {
                // The box begins about at the joint, so its middle is half of the way.
                0 => from + (room.middle() - from) * 2.0,
                many => hangs.iter().map(|on| points[*on]).sum::<Vec3>() / many as f32,
            };
            let mut ends = [from, to];
            // Hips are wider than they are high. They reach from leg to leg, even if the next part of the back is further away.
            for (number, one) in hangs.iter().enumerate() {
                for other in hangs[number + 1..].iter().filter(|other| limbs[**other] == limbs[*one]) {
                    if points[*one].distance(points[*other]) > ends[0].distance(ends[1]) {
                        ends = [points[*one], points[*other]];
                    }
                }
            }
            let along = (to - from).normalize_or(Vec3::Y);
            let across = (ends[1] - ends[0]).normalize_or(along);
            // Half of the box to the sides, where it is thinner.
            let (side, other) = across.any_orthonormal_pair();
            let half = room.size() * 0.5;
            let thin = side.abs().dot(half).min(other.abs().dot(half)) * 0.8;
            let thick = limb.thick() * height;
            let mut radius = thin.clamp(thick * 0.5, thick);
            if limb == Limb::Other {
                radius = radius.min((ends[0].distance(ends[1]) * 0.35).max(thick * 0.3));
            }
            if limb == Limb::Hips {
                // Without a belly the legs of somebody who lies on a stair on the front stayed in the air.
                ends = ends.map(|end| end + front * BELLY * height);
                radius += BELLY * height;
            }
            if hangs.is_empty() {
                ends[1] -= across * radius.min(ends[0].distance(ends[1]));
            }
            let degrees = |angle: f32| angle.to_radians();
            let hinge = |way: Vec3| {
                Bend3D::Hinge { axis: along.cross(way).normalize_or(Vec3::X), from: degrees(-3.0), to: degrees(140.0) }
            };
            let bend = match limb {
                Limb::Shin => hinge(-front),
                Limb::Forearm => hinge(front),
                _ => {
                    let (swing, side, twist) = limb.bends();
                    Bend3D::Ball { along, front, swing: degrees(swing), side: degrees(side), twist: degrees(twist) }
                }
            };
            // A leg goes further to the front than to the back, and an arm all around where it points to the side.
            let middle = match limb {
                Limb::Thigh => along.rotate_towards(front, degrees(35.0)),
                // Front legs go to the front and back.
                Limb::UpperArm if !anatomy.four_legs => {
                    let side = (from - points[top]).reject_from(Vec3::Y).reject_from(front).normalize_or(along);
                    (side * 0.8 + Vec3::NEG_Y * 0.3 + front * 0.4).normalize_or(along)
                }
                _ => along,
            };
            let lean = Quat::from_rotation_arc(along, middle);
            Planned { joint: joint as u32, parent: parents[at].map(|parent| parent as u8), ends, radius, weight: 1.0, bend, lean, apart: 0 }
        });
        let mut parts: Vec<Planned> = parts.collect();
        // As heavy as those of a person, and what a person doesn't have by its size.
        let room = |part: &Planned| {
            part.radius * part.radius * (part.ends[0].distance(part.ends[1]) + part.radius * 4.0 / 3.0)
        };
        let limb = |part: &Planned| limbs[part.joint as usize];
        let rooms = |wanted: Limb| parts.iter().filter(|part| limb(part) == wanted).map(room).sum::<f32>();
        let mut known = (0.0, 0.0);
        let mut weights = vec![];
        for (at, part) in parts.iter().enumerate() {
            let whole = rooms(limb(part));
            if parts[..at].iter().all(|other| limb(other) != limb(part))
                && let Some(weight) = limb(part).weighs()
            {
                known = (known.0 + weight, known.1 + whole);
            }
            weights.push(limb(part).weighs().map(|weight| weight * room(part) / whole));
        }
        let dense = if known.1 > 0.0 { known.0 / known.1 } else { 1.0 / height.powi(3) };
        for (part, weight) in parts.iter_mut().zip(weights) {
            part.weight = weight.unwrap_or_else(|| room(part) * dense);
        }
        // Somebody's own sizes come after the weights, so nobody gets heavier by a thicker collider.
        for part in &mut parts {
            if let Some(edit) = anatomy.colliders.get(&part.joint) {
                part.resize(edit, points[part.joint as usize]);
            }
            if let Some(edit) = anatomy.limits.get(&part.joint) {
                part.limit(edit);
            }
        }
        // A trunk gives way where a capsule doesn't. If a thigh touched the back that hangs on the same hips, it would push
        // both out of their joints. Hair and tails are too light to lie under somebody, and go through them.
        let is_loose = |part: &Planned| {
            let above = std::iter::successors(part.parent, |at| parts[usize::from(*at)].parent);
            limb(part) == Limb::Other && above.into_iter().any(|at| limb(&parts[usize::from(at)]) != Limb::Other)
        };
        let goes_through = |part: &Planned, other: &Planned| {
            let near = |one: &Planned, other: &Planned| {
                let next = one.parent.and_then(|at| parts[usize::from(at)].parent);
                next.is_some_and(|at| parts[usize::from(at)].joint == other.joint)
                    || one.is_rooted_in(points[one.joint as usize], other)
            };
            let trunks = [part, other].map(|part| limb(part).is_trunk());
            let beside = part.parent == other.parent || near(part, other) || near(other, part);
            is_loose(part) || is_loose(other) || trunks == [true; 2] || trunks.contains(&true) && beside
        };
        let apart: Vec<u32> = parts
            .iter()
            .map(|part| (0..).zip(&parts).filter(|(_, other)| goes_through(part, other)).map(|(at, _)| 1 << at).sum())
            .collect();
        let loose: Vec<bool> = parts.iter().map(is_loose).collect();
        for ((part, apart), loose) in parts.iter_mut().zip(apart).zip(loose) {
            part.apart = apart;
            // Hair is mostly air.
            part.weight *= if loose { 0.2 } else { 1.0 };
        }
        let head = parts.iter().map(|part| part.joint).find(|joint| limbs[*joint as usize] == Limb::Head);
        let mut legs = (0..).zip(&parts).filter(|(_, part)| limb(part) == Limb::Thigh);
        let thighs = legs.next().zip(legs.next()).filter(|((_, one), (_, other))| one.parent == other.parent);
        let thighs = thighs.map(|((one, _), (other, _))| ([one, other], SPLITS.to_radians()));
        let has_arms = !anatomy.four_legs;
        let mut arms = (0..).zip(&parts).filter(|(_, part)| has_arms && limb(part) == Limb::UpperArm).map(|(upper, _)| {
            let is_fore = |part: &Planned| part.parent == Some(upper) && limb(part) == Limb::Forearm;
            (upper, (0..).zip(&parts).find(|(_, part)| is_fore(part)).map(|(fore, _)| fore))
        });
        let arms = [arms.next(), arms.next()];
        let mut legs = (0..).zip(&parts).filter(|(_, part)| has_arms && limb(part) == Limb::Thigh).filter_map(|(thigh, _)| {
            let is_shin = |part: &Planned| part.parent == Some(thigh) && limb(part) == Limb::Shin;
            Some((thigh, (0..).zip(&parts).find(|(_, part)| is_shin(part))?.0))
        });
        let legs = [legs.next(), legs.next()];
        Self { parts, front, head, thighs, arms, legs }
    }

    /// The parts in the pose they have now, as fast as they are. `poses` are those of now and of one tick before, `speed` is
    /// what moves all of it, and no part turns faster than `max_angular_velocity`.
    pub fn start(
        &self,
        rig: &Rig,
        matrix: &Affine3A,
        poses: [&Pose; 2],
        (speed, max_angular_velocity): (Vec3, f32),
        dt: f32,
    ) -> Vec<RagdollPart3D> {
        let size = matrix.matrix3.determinant().abs().cbrt();
        let [is, was] = poses.map(|pose| rig.joints_of(pose));
        let rest = rig.joints_of(&rig.rest());
        let rested = |joint: usize| turn_of(&rest[joint]);
        let mut parts: Vec<RagdollPart3D> = Vec::with_capacity(self.parts.len());
        for planned in &self.parts {
            let joint = planned.joint as usize;
            let [here, there] = [&is, &was].map(|places| *matrix * places[joint]);
            let (rotation, own) = (turn_of(&here), rested(joint).inverse());
            let position = Vec3::from(here.translation);
            let turned = rotation * turn_of(&there).inverse();
            let turned = if turned.w < 0.0 { -turned } else { turned };
            let from = Vec3::from(rest[joint].translation);
            let above = planned.parent.map(usize::from);
            // What hangs on another is as fast there as that one, or the joint would have to stop it.
            let velocity = match above.and_then(|above| parts.get(above)) {
                Some(above) => above.velocity + above.spin.cross(position - above.position),
                None => speed + (Vec3::from(here.translation - there.translation) / dt.max(1.0e-3)).clamp_length_max(FASTEST),
            };
            parts.push(RagdollPart3D {
                parent: planned.parent,
                position,
                rotation,
                velocity,
                spin: (turned.to_scaled_axis() / dt.max(1.0e-3)).clamp_length_max(max_angular_velocity.max(0.0)),
                weight: planned.weight,
                ends: planned.ends.map(|end| own * (end - from) * size),
                radius: planned.radius * size,
                rest: above.map_or(Quat::IDENTITY, |above| {
                    rested(self.parts[above].joint as usize).inverse() * planned.lean * rested(joint)
                }),
                bend: match planned.bend {
                    Bend3D::Hinge { axis, from, to } => Bend3D::Hinge { axis: own * axis, from, to },
                    Bend3D::Ball { along, front, swing, side, twist } => {
                        Bend3D::Ball { along: own * along, front: own * front, swing, side, twist }
                    }
                },
                apart: planned.apart,
            });
        }
        parts
    }
}
