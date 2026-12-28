//! Which joint of a skeleton is a hand and which a foot. The usual programs all have names of their own for them, and this
//! knows those of Mixamo, Unreal, Unity, Blender's Rigify, 3ds Max, Character Creator, VRM, Rokoko, Quaternius, Mesh2Motion,
//! Poser and the archives of CMU and ACCAD.

use std::collections::BTreeMap;

use glam::Vec3;
use horizon_mesh3d::rig::{Joint, Rig};
use serde::{Deserialize, Serialize};

use crate::mapping::{ByHand, Mapping};
use crate::{at_rest, place};

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum Side {
    Left,
    Right,
}

pub(crate) const SIDES: [Side; 2] = [Side::Left, Side::Right];

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum Finger {
    Thumb,
    Index,
    Middle,
    Ring,
    Little,
}

pub(crate) const FINGERS: [Finger; 5] = [Finger::Thumb, Finger::Index, Finger::Middle, Finger::Ring, Finger::Little];

/// What a joint is to the body. The joint of an upper arm is in the shoulder, and that of a lower one in the elbow.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum Role {
    Hips,
    /// From the hips up, counted from 0.
    Spine(u8),
    Neck(u8),
    Head,
    Clavicle(Side),
    UpperArm(Side),
    LowerArm(Side),
    Hand(Side),
    /// From the hand on, counted from 0.
    Finger(Side, Finger, u8),
    UpperLeg(Side),
    LowerLeg(Side),
    Foot(Side),
    Toes(Side),
}

impl Role {
    /// Without these there is no telling how a figure moves.
    pub const NEEDED: [Self; 11] = [
        Self::Hips,
        Self::UpperArm(Side::Left),
        Self::UpperArm(Side::Right),
        Self::LowerArm(Side::Left),
        Self::LowerArm(Side::Right),
        Self::UpperLeg(Side::Left),
        Self::UpperLeg(Side::Right),
        Self::LowerLeg(Side::Left),
        Self::LowerLeg(Side::Right),
        Self::Foot(Side::Left),
        Self::Foot(Side::Right),
    ];

    /// The same on the other side. What is in the middle has none.
    pub fn mirrored(&self) -> Option<Self> {
        let other = |side: &Side| if *side == Side::Left { Side::Right } else { Side::Left };
        Some(match self {
            Self::Hips | Self::Spine(_) | Self::Neck(_) | Self::Head => return None,
            Self::Clavicle(side) => Self::Clavicle(other(side)),
            Self::UpperArm(side) => Self::UpperArm(other(side)),
            Self::LowerArm(side) => Self::LowerArm(other(side)),
            Self::Hand(side) => Self::Hand(other(side)),
            Self::Finger(side, finger, number) => Self::Finger(other(side), *finger, *number),
            Self::UpperLeg(side) => Self::UpperLeg(other(side)),
            Self::LowerLeg(side) => Self::LowerLeg(other(side)),
            Self::Foot(side) => Self::Foot(other(side)),
            Self::Toes(side) => Self::Toes(other(side)),
        })
    }

    /// How a file writes it: `left_upper_arm`, `spine_1`, `right_index_2`.
    pub fn id(&self) -> String {
        let of = |side: &Side, what: &str| match side {
            Side::Left => format!("left_{what}"),
            Side::Right => format!("right_{what}"),
        };
        match self {
            Self::Hips => "hips".into(),
            Self::Spine(number) => format!("spine_{}", u32::from(*number) + 1),
            Self::Neck(number) => format!("neck_{}", u32::from(*number) + 1),
            Self::Head => "head".into(),
            Self::Clavicle(side) => of(side, "clavicle"),
            Self::UpperArm(side) => of(side, "upper_arm"),
            Self::LowerArm(side) => of(side, "lower_arm"),
            Self::Hand(side) => of(side, "hand"),
            Self::Finger(side, finger, number) => {
                of(side, &format!("{}_{}", format!("{finger:?}").to_lowercase(), u32::from(*number) + 1))
            }
            Self::UpperLeg(side) => of(side, "upper_leg"),
            Self::LowerLeg(side) => of(side, "lower_leg"),
            Self::Foot(side) => of(side, "foot"),
            Self::Toes(side) => of(side, "toes"),
        }
    }

    /// The other way round.
    pub fn of_id(id: &str) -> Option<Self> {
        Self::all().find(|role| role.id() == id)
    }

    /// Those that somebody may match by hand, with as many joints of the back as most figures have.
    pub fn all() -> impl Iterator<Item = Self> {
        let middle = [Self::Hips].into_iter().chain((0..8).map(Self::Spine)).chain((0..4).map(Self::Neck)).chain([Self::Head]);
        let limbs = |side| {
            let arm = [Self::Clavicle(side), Self::UpperArm(side), Self::LowerArm(side), Self::Hand(side)];
            let fingers = FINGERS.into_iter().flat_map(move |finger| (0..3).map(move |n| Self::Finger(side, finger, n)));
            let leg = [Self::UpperLeg(side), Self::LowerLeg(side), Self::Foot(side), Self::Toes(side)];
            arm.into_iter().chain(fingers).chain(leg)
        };
        middle.chain(SIDES.into_iter().flat_map(limbs))
    }

    /// For people to read.
    pub fn says(&self) -> String {
        let of = |side: &Side, what: &str| match side {
            Side::Left => format!("left {what}"),
            Side::Right => format!("right {what}"),
        };
        match self {
            Self::Hips => "hips".into(),
            Self::Spine(number) => format!("spine {}", number + 1),
            Self::Neck(0) => "neck".into(),
            Self::Neck(number) => format!("neck {}", number + 1),
            Self::Head => "head".into(),
            Self::Clavicle(side) => of(side, "collarbone"),
            Self::UpperArm(side) => of(side, "upper arm"),
            Self::LowerArm(side) => of(side, "forearm"),
            Self::Hand(side) => of(side, "hand"),
            Self::Finger(side, finger, number) => {
                let name = match finger {
                    Finger::Thumb => "thumb",
                    Finger::Index => "index finger",
                    Finger::Middle => "middle finger",
                    Finger::Ring => "ring finger",
                    Finger::Little => "little finger",
                };
                format!("{} {}", of(side, name), number + 1)
            }
            Self::UpperLeg(side) => of(side, "thigh"),
            Self::LowerLeg(side) => of(side, "shin"),
            Self::Foot(side) => of(side, "foot"),
            Self::Toes(side) => of(side, "toes"),
        }
    }
}

/// The joints of a skeleton by what they are.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Body {
    pub joints: BTreeMap<Role, u32>,
}

/// What a name says by itself. Some names mean one thing beside some others and another beside others.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Word {
    Hips,
    /// Along the back, in whatever number.
    Spine,
    Neck,
    Head,
    Clavicle(Side),
    /// The collarbone, or the upper arm if none is called that.
    Shoulder(Side),
    UpperArm(Side),
    LowerArm(Side),
    Hand(Side),
    Finger(Side, Finger),
    UpperLeg(Side),
    /// The thigh if nothing else is one. CMU has a joint of this name above it.
    Hip(Side),
    /// The shin, or the thigh if nothing else is one.
    Leg(Side),
    LowerLeg(Side),
    Foot(Side),
    Toes(Side),
}

impl Body {
    /// By the names of the joints, and what they don't say by where the joints lie. What isn't found is missing from it.
    /// [`Mapping`](crate::Mapping) also says how each was found.
    pub fn of(rig: &Rig) -> Self {
        Mapping::of(rig, &ByHand::new()).body
    }

    /// Whether it goes on four legs, like a horse. It has all the parts, but nothing made for a person fits it.
    pub fn has_four_legs(&self, rig: &Rig) -> bool {
        let places: Vec<Vec3> = at_rest(&rig.joints).iter().map(|place| place.translation.into()).collect();
        place::has_four_legs(&places, self)
    }

    /// Which way it looks at rest, by which of its legs is the left one. `None` without two legs.
    pub fn front(&self, rig: &Rig) -> Option<Vec3> {
        let places = at_rest(&rig.joints);
        let front = place::front(|role| self.get(role).map(|joint| places[joint].translation.into()))?;
        // Files look along an axis, and hardly any has both thighs at the very same depth.
        let nearest = [Vec3::X, Vec3::NEG_X, Vec3::Z, Vec3::NEG_Z].into_iter().find(|axis| axis.dot(front) > 0.95);
        Some(nearest.unwrap_or(front))
    }

    /// Only by the names, whether or not a hand hangs on its arm.
    pub(crate) fn by_name(rig: &Rig) -> Self {
        let joints = &rig.joints;
        let words: Vec<Option<Word>> = joints.iter().map(|joint| word_of(&joint.name)).collect();
        let has = |wanted: Word| words.contains(&Some(wanted));
        let mut found = Self::default();
        let mut all: Vec<(Role, usize)> = vec![];
        let (mut hips, mut spine, mut neck) = (vec![], vec![], vec![]);
        let mut fingers: BTreeMap<(Side, Finger), Vec<usize>> = BTreeMap::new();
        for (at, word) in words.iter().enumerate() {
            let role = match *word {
                Some(Word::Hips) => {
                    hips.push(at);
                    continue;
                }
                Some(Word::Spine) => {
                    spine.push(at);
                    continue;
                }
                Some(Word::Neck) => {
                    neck.push(at);
                    continue;
                }
                Some(Word::Finger(side, finger)) => {
                    fingers.entry((side, finger)).or_default().push(at);
                    continue;
                }
                Some(Word::Head) => Role::Head,
                Some(Word::Clavicle(side)) => Role::Clavicle(side),
                // What is the collarbone on one side is it on the other too, even if the arm there is called something else.
                Some(Word::Shoulder(side)) if SIDES.into_iter().any(|side| has(Word::UpperArm(side))) => Role::Clavicle(side),
                Some(Word::Shoulder(side)) => Role::UpperArm(side),
                Some(Word::UpperArm(side)) => Role::UpperArm(side),
                Some(Word::LowerArm(side)) => Role::LowerArm(side),
                Some(Word::Hand(side)) => Role::Hand(side),
                Some(Word::UpperLeg(side)) => Role::UpperLeg(side),
                Some(Word::Hip(side)) if has(Word::UpperLeg(side)) => continue,
                Some(Word::Hip(side)) => Role::UpperLeg(side),
                // The mesh of a thigh is called that in some robots, which have a lower leg as well.
                Some(Word::Leg(side)) if has(Word::UpperLeg(side)) && has(Word::LowerLeg(side)) => continue,
                // What is the shin on one side is it on the other too, even if the thigh there is called something else.
                Some(Word::Leg(side)) if SIDES.into_iter().any(|side| has(Word::UpperLeg(side)) || has(Word::Hip(side))) => Role::LowerLeg(side),
                Some(Word::Leg(side)) => Role::UpperLeg(side),
                Some(Word::LowerLeg(side)) => Role::LowerLeg(side),
                Some(Word::Foot(side)) => Role::Foot(side),
                Some(Word::Toes(side)) => Role::Toes(side),
                None => continue,
            };
            all.push((role, at));
        }
        let places = at_rest(joints);
        // The hips are what both legs hang on. A mesh may have the name of a bone as well, and it carries nothing.
        let first = |role: Role| all.iter().find(|(is, _)| *is == role).map(|(_, joint)| *joint);
        let legs = first(Role::UpperLeg(Side::Left)).zip(first(Role::UpperLeg(Side::Right)));
        let carries = |joint: usize| legs.is_some_and(|(l, r)| is_below(joints, l, joint) && is_below(joints, r, joint));
        // One that carries no legs is at least where they begin. The mesh of a whole figure may be called body, and it lies on
        // the ground.
        let shin = SIDES.into_iter().find_map(|side| first(Role::UpperLeg(side)).zip(first(Role::LowerLeg(side))));
        let is_near = |joint: usize| {
            let Some((thigh, shin)) = shin else { return true };
            let at = |joint: usize| Vec3::from(places[joint].translation);
            at(joint).distance(at(thigh)) < at(shin).distance(at(thigh))
        };
        let hips = hips.iter().copied().rfind(|joint| carries(*joint)).or(hips.iter().copied().find(|joint| is_near(*joint)));
        let hangs = |joint: usize| hips.is_none_or(|hips| is_below(joints, joint, hips));
        let mut set = |role: Role, joint: usize| {
            // The one nearest to the hips. Below it there are often more of the same name that only twist or end.
            found.joints.entry(role).or_insert(joint as u32);
        };
        if let Some(hips) = hips {
            set(Role::Hips, hips);
        }
        for (role, joint) in all.iter().filter(|(_, joint)| hangs(*joint)).chain(&all) {
            set(*role, *joint);
        }
        for ((side, finger), all) in fingers {
            // One below the other, and without the tip, which has nothing to bend.
            let chain = longest_chain(joints, &all);
            for (number, joint) in chain.into_iter().take(3).enumerate() {
                set(Role::Finger(side, finger, number as u8), joint);
            }
        }
        let backs = spine;
        let mut spine = longest_chain(joints, &backs);
        let neck = longest_chain(joints, &neck);
        // Rigify calls the hips the first of the spine, and the neck and the head the last of it.
        if hips.is_none() {
            let hips = spine.iter().copied().rfind(|joint| carries(*joint));
            let hips = hips.or_else(|| spine.first().copied().filter(|_| legs.is_some()));
            let shared = || {
                let (l, r) = legs?;
                let mut above = joints[l].parent;
                while let Some(joint) = above.filter(|joint| !is_below(joints, r, *joint as usize)) {
                    above = joints[joint as usize].parent;
                }
                above.map(|joint| joint as usize)
            };
            if let Some(hips) = hips.or_else(shared) {
                found.joints.insert(Role::Hips, hips as u32);
                spine.retain(|joint| is_below(joints, *joint, hips) && *joint != hips);
            }
        }
        if let (None, Some(arm)) = (found.get(Role::Head), found.get(Role::UpperArm(Side::Left))) {
            // Those that carry no arm are above the chest.
            let mut above: Vec<usize> = spine.iter().copied().filter(|joint| !is_below(joints, arm, *joint)).collect();
            if above.len() == spine.len() {
                // The arm hangs on none of them, so what is higher than the shoulder is the neck.
                above.retain(|joint| places[*joint].translation.y > places[arm].translation.y);
            }
            if let (true, Some(chest)) = (above.is_empty(), spine.last()) {
                // Rigify exports the neck and the head beside the back, and their names go on counting.
                let is_higher = |joint: &usize| places[*joint].translation.y > places[*chest].translation.y;
                let beside: Vec<usize> = backs.iter().copied().filter(|joint| !spine.contains(joint) && is_higher(joint)).collect();
                above = longest_chain(joints, &beside);
            }
            if let Some((head, rest)) = above.split_last().filter(|_| neck.is_empty()) {
                found.joints.insert(Role::Head, *head as u32);
                for (number, joint) in rest.iter().enumerate() {
                    found.joints.insert(Role::Neck(number as u8), *joint as u32);
                }
                spine.retain(|joint| !above.contains(joint));
            }
        }
        for (number, joint) in spine.into_iter().take(255).enumerate() {
            found.joints.insert(Role::Spine(number as u8), joint as u32);
        }
        for (number, joint) in neck.into_iter().take(255).enumerate() {
            found.joints.insert(Role::Neck(number as u8), joint as u32);
        }
        found
    }

    pub fn get(&self, role: Role) -> Option<usize> {
        self.joints.get(&role).map(|joint| *joint as usize)
    }

    /// What has to be known and isn't. Nothing for a figure that clips can be carried over to.
    pub fn missing(&self) -> Vec<Role> {
        Role::NEEDED.into_iter().filter(|role| !self.joints.contains_key(role)).collect()
    }

    /// The joints of the back or of the neck, from below.
    pub(crate) fn chain(&self, role: impl Fn(u8) -> Role) -> Vec<usize> {
        (0..=255).map_while(|number| self.get(role(number))).collect()
    }

    /// Whether each number leads to a joint, for one that was put together by hand.
    pub fn is_sound(&self, rig: &Rig) -> bool {
        let mut left = self.clone();
        left.keep_what_hangs_together(&rig.joints);
        left == *self
    }

    /// What has to be above what in the hierarchy.
    pub(crate) fn pairs() -> impl Iterator<Item = (Role, Role)> {
        SIDES.into_iter().flat_map(|side| {
            let limbs = [
                (Role::UpperLeg(side), Role::LowerLeg(side)),
                (Role::LowerLeg(side), Role::Foot(side)),
                (Role::Foot(side), Role::Toes(side)),
                (Role::Clavicle(side), Role::UpperArm(side)),
                (Role::UpperArm(side), Role::LowerArm(side)),
                (Role::LowerArm(side), Role::Hand(side)),
            ];
            let fingers = FINGERS.into_iter().flat_map(move |finger| {
                let next = (0..2).map(move |n| (Role::Finger(side, finger, n), Role::Finger(side, finger, n + 1)));
                std::iter::once((Role::Hand(side), Role::Finger(side, finger, 0))).chain(next)
            });
            limbs.into_iter().chain(fingers)
        })
    }

    /// A hand that isn't below its arm is a handle or something else of the same name.
    pub(crate) fn keep_what_hangs_together(&mut self, joints: &[Joint]) {
        self.joints.retain(|_, joint| (*joint as usize) < joints.len());
        for (above, below) in Self::pairs() {
            if let (Some(a), Some(b)) = (self.get(above), self.get(below))
                && (a == b || !is_below(joints, b, a))
            {
                // A collarbone counts for less than an arm.
                self.joints.remove(if matches!(above, Role::Clavicle(_)) { &above } else { &below });
            }
        }
    }
}

/// Whether a joint hangs on another one, or is that one.
pub(crate) fn is_below(joints: &[Joint], joint: usize, above: usize) -> bool {
    let mut next = Some(joint);
    while let Some(at) = next {
        if at == above {
            return true;
        }
        next = joints[at].parent.map(|parent| parent as usize);
    }
    false
}

/// The most of some joints that hang on each other, from above.
fn longest_chain(joints: &[Joint], among: &[usize]) -> Vec<usize> {
    let mut best: Vec<usize> = vec![];
    for last in among {
        let mut chain = vec![];
        let mut next = Some(*last);
        while let Some(at) = next {
            if among.contains(&at) {
                chain.push(at);
            }
            next = joints[at].parent.map(|parent| parent as usize);
        }
        if chain.len() > best.len() {
            best = chain;
        }
    }
    best.reverse();
    best
}

/// The words of a name, in small letters: `mixamorig:LeftUpLeg` is left, up, leg.
fn words_of(name: &str) -> Vec<String> {
    // What stands in front says where it is from.
    let name = name.rsplit([':', '|']).next().unwrap_or(name);
    let mut words: Vec<String> = vec![];
    let mut before = ' ';
    let letters: Vec<char> = name.chars().take(100).collect();
    for (at, letter) in letters.iter().copied().enumerate() {
        let next_is_small = letters.get(at + 1).is_some_and(|next| next.is_lowercase());
        let begins = !before.is_alphanumeric()
            || letter.is_numeric() != before.is_numeric()
            || (letter.is_uppercase() && (before.is_lowercase() || next_is_small));
        if letter.is_alphanumeric() {
            match words.last_mut().filter(|_| !begins) {
                Some(word) => word.extend(letter.to_lowercase()),
                None => words.push(letter.to_lowercase().collect()),
            }
        }
        before = letter;
    }
    words
}

/// Joints that only help others, by their names.
const HELPERS: [&str; 26] = [
    "ik", "fk", "pole", "target", "ctrl", "control", "twist", "roll", "helper", "socket", "weapon", "prop", "nub", "end",
    "leaf", "tip", "corrective", "mch", "org", "vis", "attach", "holder", "mesh", "tweak", "parent", "offset",
];

/// Whether a name says that the joint only helps others. The ends of a limb count, as they say how long it is.
pub(crate) fn carries_nothing(name: &str) -> bool {
    words_of(name).iter().any(|word| HELPERS.contains(&word.as_str()) && !["end", "tip", "leaf", "nub"].contains(&word.as_str()))
}

/// Whether a name says that the joint is the end of another one.
pub(crate) fn says_end(name: &str) -> bool {
    words_of(name).iter().any(|word| ["end", "leaf", "nub"].contains(&word.as_str()))
}

/// Left or right, for a name that says nothing else.
pub(crate) fn side_of(name: &str) -> Option<Side> {
    words_of(name).iter().find_map(|word| match word.as_str() {
        "l" | "left" => Some(Side::Left),
        "r" | "right" => Some(Side::Right),
        _ => None,
    })
}

fn word_of(name: &str) -> Option<Word> {
    // What programs put in front of every name.
    const FROM: [&str; 14] = [
        "mixamorig", "bip", "biped", "valve", "def", "cc", "base", "bone", "rig", "jnt", "joint", "armature", "sk", "skeleton",
    ];
    let mut words = words_of(name);
    if words.iter().any(|word| HELPERS.contains(&word.as_str())) {
        return None;
    }
    words.retain(|word| !FROM.contains(&word.as_str()) && !word.chars().all(char::is_numeric));
    // VRM names begin with J_Bip_C_, J_Bip_L_ or J_Bip_R_, and others with b_ for a bone.
    if words.len() > 1 && ["j", "b"].contains(&words[0].as_str()) {
        words.remove(0);
    }
    let mut side = None;
    words.retain(|word| {
        let is = match word.as_str() {
            "l" | "left" => Some(Side::Left),
            "r" | "right" => Some(Side::Right),
            _ => None,
        };
        side = side.or(is);
        is.is_none() && word != "c"
    });
    let mut whole = words.concat();
    let known = |whole: &str| meaning(whole, Side::Left).is_some_and(|word| sided(word).is_some());
    // "leftarm" and "lthigh" in one word.
    if side.is_none() {
        for (start, is) in [("left", Side::Left), ("right", Side::Right), ("l", Side::Left), ("r", Side::Right)] {
            if let Some(rest) = whole.strip_prefix(start).filter(|rest| known(rest)) {
                (side, whole) = (Some(is), rest.to_string());
                break;
            }
        }
    }
    let word = meaning(&whole, side.unwrap_or(Side::Left))?;
    match sided(word) {
        // An arm has to say which one it is.
        Some(_) => side.map(|_| word),
        // A thigh is called a hip in some files.
        None if word == Word::Hips && side.is_some() => side.map(Word::Hip),
        None => side.is_none().then_some(word),
    }
}

fn sided(word: Word) -> Option<Side> {
    match word {
        Word::Hips | Word::Spine | Word::Neck | Word::Head => None,
        Word::Clavicle(side)
        | Word::Shoulder(side)
        | Word::UpperArm(side)
        | Word::LowerArm(side)
        | Word::Hand(side)
        | Word::Finger(side, _)
        | Word::UpperLeg(side)
        | Word::Hip(side)
        | Word::Leg(side)
        | Word::LowerLeg(side)
        | Word::Foot(side)
        | Word::Toes(side) => Some(side),
    }
}

/// `whole` has neither a side nor a number any more.
fn meaning(whole: &str, side: Side) -> Option<Word> {
    // Fingers have many endings: Proximal, Metacarpal, Meta.
    let finger = |whole: &str| {
        let whole = whole.strip_prefix("hand").filter(|rest| !rest.is_empty()).unwrap_or(whole);
        let whole = whole.strip_prefix('f').filter(|rest| meaning_of_finger(rest).is_some()).unwrap_or(whole);
        meaning_of_finger(whole)
    };
    Some(match whole {
        "hips" | "hip" | "pelvis" | "body" | "cog" => Word::Hips,
        "spine" | "chest" | "upperchest" | "torso" | "abdomen" | "abdomenlower" | "abdomenupper" | "chestlower"
        | "chestupper" | "lowerback" | "waist" | "tospine" | "spinelower" | "spineupper" | "thorax" | "ribs" => Word::Spine,
        "neck" | "necklower" | "neckupper" => Word::Neck,
        "head" => Word::Head,
        "clavicle" | "collar" | "collarbone" => Word::Clavicle(side),
        "shoulder" => Word::Shoulder(side),
        "upperarm" | "uparm" | "arm" | "shldr" | "shldrbend" | "armupper" | "humerus" => Word::UpperArm(side),
        "forearm" | "lowerarm" | "elbow" | "forearmbend" | "armlower" | "lowarm" => Word::LowerArm(side),
        "hand" | "wrist" | "palm" => Word::Hand(side),
        "upleg" | "upperleg" | "thigh" | "thighbend" | "legupper" | "femur" => Word::UpperLeg(side),
        "leg" => Word::Leg(side),
        "shin" | "calf" | "lowerleg" | "knee" | "leglower" | "lowleg" | "shank" => Word::LowerLeg(side),
        "foot" | "ankle" => Word::Foot(side),
        "toe" | "toes" | "toebase" | "ball" | "football" => Word::Toes(side),
        _ => Word::Finger(side, finger(whole)?),
    })
}

fn meaning_of_finger(whole: &str) -> Option<Finger> {
    let names = [
        ("thumb", Finger::Thumb),
        ("index", Finger::Index),
        ("point", Finger::Index),
        ("middle", Finger::Middle),
        ("mid", Finger::Middle),
        ("ring", Finger::Ring),
        ("pinky", Finger::Little),
        ("pinkie", Finger::Little),
        ("little", Finger::Little),
    ];
    let (name, finger) = names.into_iter().find(|(name, _)| whole.starts_with(name))?;
    let rest = whole[name.len()..].trim_start_matches("finger");
    // Within the palm, which only the thumb moves.
    let palm = ["metacarpal", "meta"].contains(&rest) && finger == Finger::Thumb;
    (palm || ["", "proximal", "intermediate", "distal", "a", "b", "c"].contains(&rest)).then_some(finger)
}
