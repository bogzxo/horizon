//! Bones and clips of a model that moves, and the poses they give.
//!
//! Every node of the model is a joint, whether a skin names it or not, so a stiff part that hangs on a moving node is
//! the same as a skin with one bone. A [`Bone`] is a joint together with the way from the mesh to it. Vertices name
//! bones, and a vertex goes to the mean of the places its bones would put it.

use glam::{Affine3A, Mat3, Quat, Vec3};
use serde::{Deserialize, Serialize};

mod zones;
pub use zones::{BandLayout, BodyRegion, BodyZone, BodyZones, BoneZones};

/// A vertex names its bones with 8 bits.
pub const MAX_BONES: usize = 256;

/// The bones a vertex goes with and how much, which adds up to 255. One without weight counts for nothing.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct Influence {
    pub bones: [u8; 4],
    pub weights: [u8; 4],
}

impl Influence {
    /// Goes with one bone only.
    pub fn stiff(bone: u8) -> Self {
        Self { bones: [bone, 0, 0, 0], weights: [255, 0, 0, 0] }
    }

    /// The four that count most, with weights that add up to exactly 255. The same bones with the same weights give the
    /// same bytes, whatever their order. `None` if nothing counts.
    pub fn of(weights: impl IntoIterator<Item = (u8, f32)>) -> Option<Self> {
        let mut sums: Vec<(u8, f32)> = vec![];
        for (bone, weight) in weights.into_iter().filter(|(_, weight)| weight.is_finite() && *weight > 0.0) {
            match sums.iter_mut().find(|(known, _)| *known == bone) {
                Some((_, sum)) => *sum += weight,
                None => sums.push((bone, weight)),
            }
        }
        sums.sort_by(|a, b| b.1.total_cmp(&a.1).then(a.0.cmp(&b.0)));
        sums.truncate(4);
        let whole: f32 = sums.iter().map(|(_, weight)| weight).sum();
        if sums.is_empty() || !whole.is_finite() {
            return None;
        }
        let mut found = Self::default();
        for (place, (bone, weight)) in sums.iter().enumerate() {
            (found.bones[place], found.weights[place]) = (*bone, (weight / whole * 255.0).round() as u8);
        }
        // What rounding gave or took goes to the largest, which has at least a quarter.
        let rest = found.weights[1..].iter().map(|weight| u32::from(*weight)).sum::<u32>();
        found.weights[0] = 255u32.saturating_sub(rest) as u8;
        for place in 0..4 {
            if found.weights[place] == 0 {
                found.bones[place] = 0;
            }
        }
        Some(found)
    }
}

/// Where a joint is, seen from its parent.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Placement {
    pub translation: Vec3,
    pub rotation: Quat,
    pub scale: Vec3,
}

impl Placement {
    pub const IDENTITY: Self = Self { translation: Vec3::ZERO, rotation: Quat::IDENTITY, scale: Vec3::ONE };

    pub fn of(place: &Affine3A) -> Self {
        let (scale, rotation, translation) = place.to_scale_rotation_translation();
        // What is scaled to nothing has no turn.
        let rotation = if rotation.is_finite() { rotation.normalize() } else { Quat::IDENTITY };
        Self { translation, rotation, scale }
    }

    pub fn matrix(&self) -> Affine3A {
        Affine3A::from_scale_rotation_translation(self.scale, self.rotation, self.translation)
    }

    /// On the way to another, by the shorter turn.
    pub fn toward(&self, other: &Self, share: f32) -> Self {
        Self {
            translation: self.translation.lerp(other.translation, share),
            rotation: self.rotation.slerp(other.rotation, share),
            scale: self.scale.lerp(other.scale, share),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Joint {
    pub name: String,
    /// Always one before it.
    pub parent: Option<u32>,
    pub rest: Placement,
}

/// A joint as vertices see it. A skin and a stiff part can hang on the same joint in different ways.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Bone {
    pub joint: u32,
    /// From the space of the mesh to that of the joint.
    pub bind: Affine3A,
    /// The box round the vertices that go with it, in the space of the mesh.
    pub low: Vec3,
    pub high: Vec3,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Between {
    /// The key before counts until the next one comes.
    Step,
    /// Straight, and for turns along the shorter way.
    Linear,
    /// Each key has three values: the slope it is reached with, itself, and the slope it is left with.
    Cubic,
}

/// Values at rising times. Before the first and after the last key it stands still.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Keys<T> {
    pub between: Between,
    pub times: Vec<f32>,
    pub values: Vec<T>,
}

impl<T: Copy> Keys<T> {
    /// Whether there is a value for every time, and the times are numbers that rise.
    pub fn is_whole(&self) -> bool {
        let each = if self.between == Between::Cubic { 3 } else { 1 };
        !self.times.is_empty()
            && self.values.len() == self.times.len() * each
            && self.times.iter().all(|time| time.is_finite())
            && self.times.is_sorted_by(|a, b| a < b)
    }

    fn at(&self, time: f32, linear: impl Fn(T, T, f32) -> T, cubic: impl Fn([T; 4], [f32; 4]) -> T) -> Option<T> {
        let middle = |key: usize| match self.between {
            Between::Cubic => self.values.get(key * 3 + 1),
            _ => self.values.get(key),
        };
        let next = self.times.partition_point(|key| *key <= time);
        let (Some(before), true) = (next.checked_sub(1), next < self.times.len()) else {
            return middle(next.min(self.times.len().saturating_sub(1))).copied();
        };
        let length = self.times[next] - self.times[before];
        let share = (time - self.times[before]) / length;
        let (a, b) = (*middle(before)?, *middle(next)?);
        Some(match self.between {
            Between::Step => a,
            Between::Linear => linear(a, b, share),
            Between::Cubic => {
                let (leaving, reaching) = (*self.values.get(before * 3 + 2)?, *self.values.get(next * 3)?);
                let (s, s2, s3) = (share, share * share, share * share * share);
                let shares =
                    [2.0 * s3 - 3.0 * s2 + 1.0, (s3 - 2.0 * s2 + s) * length, 3.0 * s2 - 2.0 * s3, (s3 - s2) * length];
                cubic([a, leaving, b, reaching], shares)
            }
        })
    }
}

impl Keys<Vec3> {
    fn at_time(&self, time: f32) -> Option<Vec3> {
        let curved = |v: [Vec3; 4], s: [f32; 4]| v[0] * s[0] + v[1] * s[1] + v[2] * s[2] + v[3] * s[3];
        self.at(time, |a, b, share| a.lerp(b, share), curved)
    }
}

impl Keys<f32> {
    pub fn at_time(&self, time: f32) -> Option<f32> {
        let curved = |v: [f32; 4], s: [f32; 4]| v[0] * s[0] + v[1] * s[1] + v[2] * s[2] + v[3] * s[3];
        self.at(time, |a, b, share| a + (b - a) * share, curved)
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum Track {
    Translation(Keys<Vec3>),
    Rotation(Keys<Quat>),
    Scale(Keys<Vec3>),
    /// A shape weight on the mesh of the named node, addressed by the shape key name.
    Morph { name: String, keys: Keys<f32> },
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Clip {
    pub name: String,
    pub seconds: f32,
    /// Each with the model node it animates.
    pub tracks: Vec<(u32, Track)>,
}

/// A part of a body that gives way.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum SoftPart {
    Chest,
    Belly,
    Buttocks,
    Thigh,
    Calf,
    UpperArm,
    Cheek,
    /// The skin below the neck of an animal.
    Neck,
}

/// A soft place on a body. The bones that stand for it lie where others of the same joints do, until somebody moves them.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SoftRegion {
    pub part: SoftPart,
    /// `None` for what is in the middle.
    pub is_left: Option<bool>,
    /// What it hangs on. Its middle, the way out of the body and the way down at rest are seen from there.
    pub joint: u32,
    pub middle: Vec3,
    /// A joint beside that one which shakes it as well, as a thigh does with a buttock, and the same middle seen from there.
    pub beside: Option<(u32, Vec3)>,
    pub out: Vec3,
    pub down: Vec3,
    /// How far it goes round its middle, in units of the model.
    pub reach: f32,
    /// How large it is, in cubic units of the model.
    pub volume: f32,
    /// From 0 for one that is firm and flat to 1 for one that is large.
    pub full: f32,
    pub bones: Vec<u8>,
}

/// What of a body is soft.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct SoftBody {
    /// The height of the model, and how far it is round its waist from the middle, both in units of the model.
    pub tall: f32,
    pub waist: f32,
    pub regions: Vec<SoftRegion>,
}

/// The joints of a model, what its vertices go with, and how it can move.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Rig {
    /// Parents come before their children.
    pub joints: Vec<Joint>,
    /// At most [`MAX_BONES`].
    pub bones: Vec<Bone>,
    pub clips: Vec<Clip>,
    /// The optional shape-key table. Cooked meshes store it in a separate section.
    #[serde(skip)]
    pub morphs: Vec<crate::morph::Binding>,
    /// What else belongs to the bones, for whoever has made them. The file of a cooked mesh keeps it as it is.
    #[serde(skip)]
    pub beside: Vec<u8>,
    /// Empty for a model that isn't a body. The file of a cooked mesh keeps it, too.
    #[serde(skip)]
    pub soft: SoftBody,
    /// Boxes for the clusters of a cooked mesh that follow the bones. The cook makes them, and the file keeps them. Empty for a
    /// mesh that isn't cooked.
    #[serde(skip)]
    pub rooms: Vec<[f32; 4]>,
    /// By bone, which zones of a body it goes through. Empty for a model that isn't a body. The file of a cooked mesh keeps it, too.
    #[serde(skip)]
    pub zones: Vec<BoneZones>,
}

/// Where every joint is, seen from its parent.
pub type Pose = Vec<Placement>;

impl Rig {
    pub fn shape_key(&self, name: &str) -> Result<usize, crate::morph::MissingTarget> {
        self.morphs.iter().position(|target| target.name == name).ok_or_else(|| crate::morph::MissingTarget(name.into()))
    }

    /// Copies the model defaults, then applies the shape channels of this clip.
    pub fn sample_shapes(&self, clip: Option<&Clip>, seconds: f32, weights: &mut Vec<f32>) {
        weights.clear();
        if self.morphs.is_empty() {
            return;
        }
        weights.extend(self.morphs.iter().map(|morph| morph.weight));
        for (node, track) in clip.into_iter().flat_map(|clip| &clip.tracks) {
            let Track::Morph { name, keys } = track else { continue };
            let target = self.morphs.iter().position(|target| target.node == *node && target.source == *name);
            if let (Some(target), Some(weight)) = (target, keys.at_time(seconds).filter(|value| value.is_finite())) {
                weights[target] = weight;
            }
        }
    }

    /// Whether all numbers lead somewhere. A rig from a file has to pass before it is used.
    pub fn is_sound(&self) -> bool {
        let joints = self.joints.len();
        if self.morphs.len() > crate::morph::MAX_TARGETS || self.morphs.iter().any(|target| {
            target.node as usize >= joints || target.name.is_empty() || target.source.is_empty()
                || !target.weight.is_finite() || !target.reach.is_finite() || target.reach < 0.0
                || target.room.is_some_and(|[lo, hi]| !lo.is_finite() || !hi.is_finite() || !lo.cmple(hi).all())
        }) {
            return false;
        }
        let whole = |track: &Track| match track {
            Track::Translation(keys) | Track::Scale(keys) => {
                keys.is_whole() && keys.values.iter().all(|value| value.is_finite())
            }
            Track::Rotation(keys) => keys.is_whole() && keys.values.iter().all(|value| value.is_finite()),
            Track::Morph { name, keys } => !name.is_empty() && keys.is_whole() && keys.values.iter().all(|value| value.is_finite()),
        };
        let soft = &self.soft;
        let is_soft = |region: &SoftRegion| {
            (region.joint as usize) < joints
                && region.middle.is_finite()
                && region.beside.is_none_or(|(joint, middle)| (joint as usize) < joints && middle.is_finite())
                && region.out.is_finite()
                && region.down.is_finite()
                && region.reach.is_finite()
                && region.volume.is_finite()
                && region.full.is_finite()
                && region.bones.iter().all(|bone| usize::from(*bone) < self.bones.len())
        };
        self.bones.len() <= MAX_BONES
            && soft.tall.is_finite()
            && soft.waist.is_finite()
            && soft.regions.iter().all(is_soft)
            && (self.zones.is_empty() || self.zones.len() == self.bones.len())
            && self.zones.iter().all(BoneZones::is_sound)
            && self.joints.iter().enumerate().all(|(at, j)| j.parent.is_none_or(|parent| (parent as usize) < at))
            && self.bones.iter().all(|bone| (bone.joint as usize) < joints && bone.bind.is_finite())
            && self.clips.iter().all(|clip| {
                clip.seconds.is_finite()
                    && clip.tracks.iter().all(|(joint, track)| (*joint as usize) < joints && whole(track))
            })
    }

    pub fn clip(&self, name: &str) -> Option<&Clip> {
        self.clips.iter().find(|clip| clip.name == name)
    }

    pub fn rest(&self) -> Pose {
        self.joints.iter().map(|joint| joint.rest).collect()
    }

    /// The pose of a clip at a time, which stays inside the clip. Joints it doesn't move are at rest.
    pub fn sample(&self, clip: &Clip, time: f32, into: &mut Pose) {
        self.sample_some(clip, time, into, |_| true);
    }

    /// The same for some of the joints. The others are at rest.
    pub fn sample_some(&self, clip: &Clip, time: f32, into: &mut Pose, wanted: impl Fn(usize) -> bool) {
        into.clear();
        into.extend(self.joints.iter().map(|joint| joint.rest));
        for (joint, track) in clip.tracks.iter().filter(|(joint, _)| wanted(*joint as usize)) {
            let Some(place) = into.get_mut(*joint as usize) else { continue };
            match track {
                Track::Translation(keys) => {
                    place.translation = keys.at_time(time).unwrap_or(place.translation);
                }
                Track::Scale(keys) => place.scale = keys.at_time(time).unwrap_or(place.scale),
                Track::Morph { .. } => {}
                Track::Rotation(keys) => {
                    let curved = |v: [Quat; 4], s: [f32; 4]| v[0] * s[0] + v[1] * s[1] + v[2] * s[2] + v[3] * s[3];
                    let turned = keys.at(time, |a, b, share| a.normalize().slerp(b.normalize(), share), curved);
                    place.rotation = turned
                        .and_then(|q| (q.length_squared() > 1e-12).then(|| q.normalize()))
                        .unwrap_or(place.rotation);
                }
            }
        }
    }

    /// The joint that carries the whole model along in a clip, with its way over the ground in the space of the model: the
    /// first one that goes anywhere. `None` for a clip on the spot.
    fn carrier<'a>(&self, clip: &'a Clip) -> Option<(usize, &'a Keys<Vec3>, Affine3A)> {
        let goes = |keys: &Keys<Vec3>| match (keys.at_time(0.0), keys.at_time(clip.seconds)) {
            (Some(first), Some(last)) => first.distance_squared(last) > 1e-10,
            _ => false,
        };
        let moved = clip.tracks.iter().filter_map(|(joint, track)| match track {
            Track::Translation(keys) if goes(keys) => Some((*joint as usize, keys)),
            _ => None,
        });
        let (joint, keys) = moved.min_by_key(|(joint, _)| *joint)?;
        let (mut above, mut next) = (Affine3A::IDENTITY, self.joints.get(joint)?.parent);
        while let Some(parent) = next.and_then(|parent| self.joints.get(parent as usize)) {
            above = parent.rest.matrix() * above;
            next = parent.parent;
        }
        let there = above.transform_vector3(keys.at_time(clip.seconds)? - keys.at_time(0.0)?);
        (above.matrix3.determinant().abs() > 1e-12 && Vec3::new(there.x, 0.0, there.z).length_squared() > 1e-6)
            .then_some((joint, keys, above))
    }

    /// How far a clip has carried the model over its ground, so many seconds after its start. Those may be many rounds of
    /// one that loops.
    pub fn travel(&self, clip: &Clip, seconds: f64, looping: bool) -> Vec3 {
        let Some((_, keys, above)) = self.carrier(clip) else { return Vec3::ZERO };
        let length = f64::from(clip.seconds);
        let (rounds, inside) = if looping && length > 0.0 {
            ((seconds / length).floor(), seconds.rem_euclid(length))
        } else {
            (0.0, seconds.clamp(0.0, length))
        };
        let first = keys.at_time(0.0).unwrap_or_default();
        let way = |time: f32| keys.at_time(time).unwrap_or(first) - first;
        let way = above.transform_vector3(way(inside as f32) + way(clip.seconds) * rounds as f32);
        Vec3::new(way.x, 0.0, way.z)
    }

    /// Takes the way over the ground out of a pose of [`sample`](Self::sample), so that the model stays where it is.
    pub fn stay(&self, clip: &Clip, time: f32, pose: &mut Pose) {
        let Some((joint, keys, above)) = self.carrier(clip) else { return };
        let (Some(first), Some(now)) = (keys.at_time(0.0), keys.at_time(time)) else { return };
        let way = above.transform_vector3(now - first);
        if let Some(place) = pose.get_mut(joint) {
            place.translation -= above.inverse().transform_vector3(Vec3::new(way.x, 0.0, way.z));
        }
    }

    /// Where each joint is in the space of the model.
    pub fn joints_of(&self, pose: &Pose) -> Vec<Affine3A> {
        let mut places = Vec::new();
        self.joints_into(pose, &mut places);
        places
    }

    /// The same in room that is there already.
    pub fn joints_into(&self, pose: &Pose, places: &mut Vec<Affine3A>) {
        places.clear();
        places.reserve(self.joints.len());
        for (joint, place) in self.joints.iter().zip(pose) {
            let parent = joint.parent.and_then(|parent| places.get(parent as usize)).copied();
            places.push(parent.unwrap_or(Affine3A::IDENTITY) * place.matrix());
        }
    }

    /// Those of some joints and of everything they hang on, by the numbers of the joints.
    pub fn carriers_of(&self, joints: impl IntoIterator<Item = usize>) -> Vec<bool> {
        let mut found = vec![false; self.joints.len()];
        for joint in joints {
            let mut next = Some(joint);
            while let Some(at) = next.filter(|at| found.get(*at) == Some(&false)) {
                found[at] = true;
                next = self.joints[at].parent.map(|parent| parent as usize);
            }
        }
        found
    }

    /// What each bone does to the vertices of the mesh.
    pub fn bones_of(&self, joints: &[Affine3A]) -> Vec<Affine3A> {
        let mut bones = Vec::new();
        self.bones_into(joints, &mut bones);
        bones
    }

    /// The same in room that is there already.
    pub fn bones_into(&self, joints: &[Affine3A], bones: &mut Vec<Affine3A>) {
        let place = |bone: &Bone| joints.get(bone.joint as usize).copied().unwrap_or(Affine3A::IDENTITY) * bone.bind;
        bones.clear();
        bones.extend(self.bones.iter().map(place));
    }

    /// A box that holds every vertex of the mesh. A vertex lies between the places its bones would put it, and each of
    /// those is in the moved box of that bone.
    pub fn bounds_of(&self, bones: &[Affine3A]) -> (Vec3, Vec3) {
        let mut all = (Vec3::MAX, Vec3::MIN);
        for (bone, place) in self.bones.iter().zip(bones).filter(|(bone, _)| bone.low.cmple(bone.high).all()) {
            let (middle, half) = ((bone.low + bone.high) * 0.5, (bone.high - bone.low) * 0.5);
            let m = place.matrix3;
            let middle = place.transform_point3(middle);
            let half = Vec3::from(m.x_axis.abs() * half.x + m.y_axis.abs() * half.y + m.z_axis.abs() * half.z);
            all = (all.0.min(middle - half), all.1.max(middle + half));
        }
        if all.0.cmple(all.1).all() { all } else { (Vec3::ZERO, Vec3::ZERO) }
    }
}

/// How a place is turned. Models have joints of any size, which may be uneven or mirrored, and only the turn counts here.
pub fn turn_of(place: &Affine3A) -> Quat {
    let m = place.matrix3;
    let x = Vec3::from(m.x_axis).normalize_or(Vec3::X);
    let y = Vec3::from(m.y_axis).reject_from_normalized(x).normalize_or(x.any_orthonormal_vector());
    Quat::from_mat3(&Mat3::from_cols(x, y, x.cross(y))).normalize()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn weights_add_up_and_the_smallest_go() {
        let mixed = Influence::of([(7, 0.1), (2, 0.4), (9, 0.05), (4, 0.3), (1, 0.15)]).unwrap();
        assert_eq!(mixed.bones, [2, 4, 1, 7]);
        assert_eq!(mixed.weights.iter().map(|w| u32::from(*w)).sum::<u32>(), 255);
        assert_eq!(Influence::of([(3, 0.5), (3, 0.5)]), Some(Influence::stiff(3)));
        assert_eq!(Influence::of([(1, 0.5), (2, 0.5)]), Influence::of([(2, 0.5), (1, 0.5)]));
        assert_eq!(Influence::of([(1, 0.0), (2, f32::NAN)]), None);
        // Three that round up by a half each.
        let thirds = Influence::of([(0, 1.0), (1, 1.0), (2, 1.0)]).unwrap();
        assert_eq!(thirds.weights, [85, 85, 85, 0]);
    }

    #[test]
    fn keys_hold_at_their_ends_and_meet_in_between() {
        let keys = |between, values: &[f32]| Keys {
            between,
            times: vec![1.0, 3.0],
            values: values.iter().map(|v| Vec3::splat(*v)).collect(),
        };
        let at = |keys: &Keys<Vec3>, time| keys.at_time(time).unwrap().x;
        let linear = keys(Between::Linear, &[2.0, 6.0]);
        assert_eq!([0.0, 1.0, 2.0, 3.0, 9.0].map(|time| at(&linear, time)), [2.0, 2.0, 4.0, 6.0, 6.0]);
        let step = keys(Between::Step, &[2.0, 6.0]);
        assert_eq!([0.0, 2.9, 3.0].map(|time| at(&step, time)), [2.0, 2.0, 6.0]);
        // A curve with the slope of the straight line is that line.
        let cubic = keys(Between::Cubic, &[0.0, 2.0, 2.0, 2.0, 6.0, 0.0]);
        for time in [1.0, 1.5, 2.0, 2.7, 3.0] {
            assert!((at(&cubic, time) - (2.0 + (time - 1.0) * 2.0)).abs() < 1e-5, "{time}");
        }
        assert!(!Keys { times: vec![1.0, 1.0], ..linear }.is_whole());
    }

    /// The hips go forwards by two metres a round and bob, below a root that is turned and in centimetres.
    #[test]
    fn a_clip_that_walks_away_is_kept_on_the_spot() {
        let root = Placement {
            rotation: Quat::from_rotation_x(-std::f32::consts::FRAC_PI_2),
            scale: Vec3::splat(0.01),
            ..Placement::IDENTITY
        };
        let joint = |name: &str, parent, rest| Joint { name: name.into(), parent, rest };
        let keys = Keys {
            between: Between::Linear,
            times: vec![0.0, 1.0, 2.0],
            // Y of the file goes forwards, along -Z of the model, and Z up.
            values: vec![Vec3::new(0.0, 0.0, 90.0), Vec3::new(0.0, 100.0, 95.0), Vec3::new(0.0, 200.0, 90.0)],
        };
        let clip = Clip { name: "Walk".into(), seconds: 2.0, tracks: vec![(1, Track::Translation(keys))] };
        let rig = Rig {
            joints: vec![joint("Root", None, root), joint("Hips", Some(0), Placement::IDENTITY)],
            clips: vec![clip.clone()],
            ..Default::default()
        };
        for (time, wanted) in [(0.0, 0.0), (0.5, -0.5), (2.0, -2.0), (7.0, -7.0), (-0.5, 0.5)] {
            let is = rig.travel(&clip, time, true);
            assert!(is.distance(Vec3::Z * wanted) < 1e-4, "{time}: {is}");
        }
        assert!(rig.travel(&clip, 9.0, false).distance(Vec3::NEG_Z * 2.0) < 1e-4);
        let mut pose = vec![];
        rig.sample(&clip, 1.0, &mut pose);
        rig.stay(&clip, 1.0, &mut pose);
        let hips = Vec3::from(rig.joints_of(&pose)[1].translation);
        assert!(hips.distance(Vec3::Y * 0.95) < 1e-4, "it still bobs: {hips}");
        let still = Clip { tracks: vec![], ..clip };
        assert_eq!(rig.travel(&still, 1.0, true), Vec3::ZERO);
    }
}
