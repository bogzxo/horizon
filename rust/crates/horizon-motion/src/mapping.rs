//! Which bone of a model was taken for what, how that was found, and what looks wrong about it. Somebody can say it by hand
//! where the engine is wrong, and what they say counts before everything else.

use std::collections::BTreeMap;

use glam::Vec3;
use horizon_mesh3d::rig::{Joint, Rig};
use serde::{Deserialize, Serialize};

use crate::at_rest;
use crate::body::{Body, Role, SIDES, Side, is_below};
use crate::place;

/// Bones that somebody mapped by hand, by their names in the model. An empty name says that there is none, whatever the engine
/// would find.
pub type ByHand = BTreeMap<Role, String>;
/// The same as joints of one model, without those it doesn't have.
type Said = BTreeMap<Role, Option<u32>>;

/// How a bone was found.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum MappedBy {
    Hand,
    Name,
    /// By where it lies and what hangs on it, since its name says nothing.
    Position,
}

/// What an editor shows of a bone.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum MappingState {
    Mapped,
    /// Somebody should look at it, see [`Mapping::doubt`].
    NeedsReview,
    /// Without it no clip can be retargeted.
    Missing,
    /// The model has none, and nothing needs it.
    Optional,
}

/// Why somebody should look at a bone.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Doubt {
    ByPosition,
    /// It is this many times as long as the one on the other side.
    Uneven(f32),
    /// A foot above its knee, or a knee above its hip.
    TooHigh,
    /// A hand that is no further from the shoulder than the elbow is.
    Folded,
    /// It was mapped by hand, but doesn't hang on this one, or this one not on it, so it can't be used yet. A model hangs them
    /// together when it is cooked again.
    Beside(Role),
    /// It was mapped by hand to a bone that the model doesn't have.
    Unknown,
    /// It was mapped by hand, and the two hang on each other the wrong way round.
    Reversed(Role),
}

/// Two bones on both sides that differ by more than this in length aren't both right.
const UNEVEN: f32 = 1.15;

/// The humanoid bones of a model.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Mapping {
    pub body: Body,
    pub by: BTreeMap<Role, MappedBy>,
    doubts: BTreeMap<Role, Doubt>,
}

impl Mapping {
    /// By hand first, then by the names of the joints, and what is left by where they lie. What somebody said counts for the
    /// bones around it as well: a forearm that hangs on another upper arm than the one they chose is looked for again.
    pub fn of(rig: &Rig, by_hand: &ByHand) -> Self {
        let joints = &rig.joints;
        let mut body = Body::by_name(rig);
        let said = said(joints, by_hand);
        lay_over(&mut body, &said);
        let mut doubts = beside(joints, &body, &said);
        doubts.extend(by_hand.keys().filter(|role| !said.contains_key(role)).map(|role| (*role, Doubt::Unknown)));
        body.keep_what_hangs_together(joints);
        let mut by_place = place::fill(&mut body, rig);
        // Fill doesn't know which ones shall stay empty, nor that a joint is taken which somebody chose for a place it doesn't
        // hang at yet.
        let is_taken = |role: &Role, joint: u32| said.iter().any(|(other, at)| other != role && *at == Some(joint));
        body.joints.retain(|role, joint| said.get(role) != Some(&None) && !is_taken(role, *joint));
        body.keep_what_hangs_together(joints);
        by_place.retain(|role| body.joints.contains_key(role));
        let by = body.joints.iter().map(|(role, joint)| {
            let by = match said.get(role) {
                Some(said) if *said == Some(*joint) => MappedBy::Hand,
                _ if by_place.contains(role) => MappedBy::Position,
                _ => MappedBy::Name,
            };
            (*role, by)
        });
        let by: BTreeMap<Role, MappedBy> = by.collect();
        for role in &by_place {
            doubts.entry(*role).or_insert(Doubt::ByPosition);
        }
        let places: Vec<Vec3> = at_rest(joints).iter().map(|place| place.translation.into()).collect();
        if !place::has_four_legs(&places, &body) {
            for (role, doubt) in odd(&places, &body) {
                // Whoever chose it by hand has seen where it is.
                if by.get(&role) != Some(&MappedBy::Hand) {
                    doubts.insert(role, doubt);
                }
            }
        }
        Self { body, by, doubts }
    }

    pub fn state(&self, role: Role) -> MappingState {
        match (self.body.get(role), self.doubts.contains_key(&role)) {
            (_, true) => MappingState::NeedsReview,
            (Some(_), false) => MappingState::Mapped,
            (None, false) if Role::NEEDED.contains(&role) => MappingState::Missing,
            (None, false) => MappingState::Optional,
        }
    }

    pub fn doubt(&self, role: Role) -> Option<Doubt> {
        self.doubts.get(&role).copied()
    }

    /// What an editor says about a bone, as a sentence.
    pub fn says(&self, role: Role) -> String {
        let needed = Role::NEEDED.contains(&role);
        match (self.doubts.get(&role), self.by.get(&role)) {
            (Some(Doubt::ByPosition), _) => "Mapped by position and hierarchy, because the name of the bone is unknown.".into(),
            (Some(Doubt::Uneven(times)), _) => {
                format!("It is {times:.1} times as long as the one on the other side. One of the two is probably another bone.")
            }
            (Some(Doubt::TooHigh), _) => "It is higher than the bone that it hangs on. Legs go down from the hips in the bind pose.".into(),
            (Some(Doubt::Folded), _) => "It is no further from the shoulder than the elbow is.".into(),
            // Two bones that don't fit together are one doubt, at the one that somebody chose. That can be the upper one.
            (Some(Doubt::Beside(other)), _) if is_above(role, *other) => {
                format!("The {} isn't below this bone in the hierarchy. It is moved there when the model is imported again.", other.says())
            }
            (Some(Doubt::Beside(above)), _) => {
                format!("The bone isn't below the {} in the hierarchy. It is moved there when the model is imported again.", above.says())
            }
            (Some(Doubt::Unknown), _) => "The rig file names a bone that the model doesn't have.".into(),
            (Some(Doubt::Reversed(other)), _) if is_above(role, *other) => {
                format!("The bone is below the {} in the hierarchy, so it can't be used here.", other.says())
            }
            (Some(Doubt::Reversed(above)), _) => format!("The bone is above the {} in the hierarchy, so it can't be used here.", above.says()),
            (None, Some(MappedBy::Hand)) => "Mapped by you.".into(),
            (None, Some(MappedBy::Name)) => "Mapped by name.".into(),
            (None, Some(MappedBy::Position)) => "Mapped by position.".into(),
            (None, None) if needed => "Missing. Retargeting needs it.".into(),
            (None, None) => "Optional. The model has none, so its motion goes to the parent bone.".into(),
        }
    }

    /// The part of the body that a joint is.
    pub fn role_of(&self, joint: usize) -> Option<Role> {
        self.body.joints.iter().find(|(_, at)| **at as usize == joint).map(|(role, _)| *role)
    }
}

/// The joints that somebody meant. Of two with one name it is the first.
pub(crate) fn said(joints: &[Joint], by_hand: &ByHand) -> Said {
    let find = |name: &String| joints.iter().position(|joint| joint.name == *name).map(|joint| Some(joint as u32));
    by_hand.iter().filter_map(|(role, name)| Some((*role, if name.is_empty() { None } else { find(name)? }))).collect()
}

/// Puts what somebody said over what the names say. A joint that somebody named is nothing else any more.
pub(crate) fn lay_over(body: &mut Body, said: &Said) {
    body.joints.retain(|role, joint| !said.iter().any(|(other, at)| other == role || *at == Some(*joint)));
    body.joints.extend(said.iter().filter_map(|(role, joint)| Some((*role, (*joint)?))));
}

/// Whether one is what the other has to hang on.
fn is_above(role: Role, other: Role) -> bool {
    Body::pairs().any(|pair| pair == (role, other))
}

/// The bones by hand that don't hang where they belong.
fn beside(joints: &[Joint], body: &Body, said: &Said) -> BTreeMap<Role, Doubt> {
    let mut found = BTreeMap::new();
    for (above, below) in Body::pairs() {
        let (Some(a), Some(b)) = (body.get(above), body.get(below)) else { continue };
        if a >= joints.len() || b >= joints.len() || a != b && is_below(joints, b, a) {
            continue;
        }
        let is_said = |role: Role| said.get(&role).is_some_and(Option::is_some);
        let reversed = is_below(joints, a, b);
        // What is wrong is said once, at the one that somebody chose.
        let (role, other) = if is_said(below) { (below, above) } else { (above, below) };
        if is_said(role) {
            found.entry(role).or_insert(if reversed { Doubt::Reversed(other) } else { Doubt::Beside(other) });
        }
    }
    found
}

/// Bones that can't be what they were taken for, going by where they lie in the bind pose.
fn odd(places: &[Vec3], body: &Body) -> Vec<(Role, Doubt)> {
    let at = |role: Role| body.get(role).map(|joint| places[joint]);
    let long = |role: Role, next: Role| Some(at(role)?.distance(at(next)?)).filter(|long| *long > 1.0e-6);
    let mut found = vec![];
    type Of = fn(Side) -> Role;
    let bones: [(Of, Of); 4] =
        [(Role::UpperArm, Role::LowerArm), (Role::LowerArm, Role::Hand), (Role::UpperLeg, Role::LowerLeg), (Role::LowerLeg, Role::Foot)];
    for (role, next) in bones {
        let [left, right] = SIDES.map(|side| long(role(side), next(side)));
        let Some((left, right)) = left.zip(right) else { continue };
        let (longer, times) = if left > right { (Side::Left, left / right) } else { (Side::Right, right / left) };
        if times > UNEVEN {
            // The joint where the bone ends is the one that is wrong.
            found.push((next(longer), Doubt::Uneven(times)));
        }
    }
    for side in SIDES {
        for (above, below) in [(Role::UpperLeg(side), Role::LowerLeg(side)), (Role::LowerLeg(side), Role::Foot(side))] {
            if at(above).zip(at(below)).is_some_and(|(above, below)| below.y >= above.y) {
                found.push((below, Doubt::TooHigh));
            }
        }
        if let (Some(shoulder), Some(elbow), Some(hand)) = (at(Role::UpperArm(side)), at(Role::LowerArm(side)), at(Role::Hand(side)))
            && hand.distance(shoulder) <= elbow.distance(shoulder)
        {
            found.push((Role::Hand(side), Doubt::Folded));
        }
    }
    found
}

/// The joint on the other side of the model, for what somebody does to one side only.
pub fn mirrored(rig: &Rig, joint: usize) -> Option<usize> {
    place::mirrored(&rig.joints, joint)
}
