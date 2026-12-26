//! What a joint is by where it lies, for bones whose names say nothing, and which joints hang on something they don't belong to.
//!
//! All of it goes by the pose at rest in the space of the model, where up is Y. Sizes are parts of the height of the skeleton.

use glam::{Affine3A, Vec3};
use horizon_mesh3d::import::ImportedModel;
use horizon_mesh3d::rig::{Between, Clip, Joint, Keys, Placement, Rig, Track};

use crate::at_rest;
use crate::mapping::{ByHand, MappedBy, Mapping, lay_over, said};
use crate::body::{Body, Role, SIDES, Side, carries_nothing, is_below, side_of};
use crate::thin::{thin_places, thin_turns};

/// Two joints that mirror each other are at most this far from it.
const MIRRORED: f32 = 0.04;
/// Legs end below this, and hands above it.
const LOW: f32 = 0.12;
/// The next joint of a limb is at least this part of its longest bone away. A shorter one belongs to the hand or the foot.
const BONE: f32 = 0.3;
/// Front legs are about as long as the hind legs, at least this part of it.
const ALIKE: f32 = 0.7;
/// Keys a second for a clip whose joints hang on others now.
const RATE: f32 = 30.0;

/// A skeleton at rest.
struct Bones<'a> {
    joints: &'a [Joint],
    at: Vec<Vec3>,
    /// Those that hang on each joint, without those that only help.
    on: Vec<Vec<usize>>,
    low: f32,
    height: f32,
    middle: f32,
}

impl<'a> Bones<'a> {
    fn of(joints: &'a [Joint]) -> Option<Self> {
        let at: Vec<Vec3> = at_rest(joints).iter().map(|place| place.translation.into()).collect();
        let counts: Vec<bool> = joints.iter().map(|joint| !carries_nothing(&joint.name)).collect();
        let mut on = vec![vec![]; joints.len()];
        for (joint, parent) in joints.iter().enumerate().filter_map(|(at, joint)| Some((at, joint.parent? as usize))) {
            if counts[joint] {
                on[parent].push(joint);
            }
        }
        // A root on the ground between the feet is as good as the ground.
        let heights = || at.iter().zip(&counts).filter(|(_, counts)| **counts).map(|(at, _)| at.y);
        let (low, high) = (heights().fold(f32::MAX, f32::min), heights().fold(f32::MIN, f32::max));
        let height = high - low;
        let middle = at.iter().zip(&counts).filter(|(_, counts)| **counts).fold((0.0f32, 0.0f32), |sum, (at, _)| (sum.0 + at.x, sum.1 + 1.0));
        (height.is_finite() && height > 1.0e-6).then(|| Self { joints, at, on, low, height, middle: middle.0 / middle.1.max(1.0) })
    }

    /// From a joint down to the farthest end of what hangs on it, measured along the bones.
    fn path(&self, from: usize) -> Vec<usize> {
        // Joints come after their parents, so what is below is known first.
        let mut long = vec![0.0f32; self.joints.len()];
        let mut next = vec![None; self.joints.len()];
        for joint in (from..self.joints.len()).rev() {
            for below in &self.on[joint] {
                let far = long[*below] + self.at[joint].distance(self.at[*below]);
                if far > long[joint] {
                    (long[joint], next[joint]) = (far, Some(*below));
                }
            }
        }
        std::iter::successors(Some(from), |at| next[*at]).collect()
    }

    /// The path without what lies on the joint before it.
    fn limb(&self, from: usize) -> Vec<usize> {
        let mut limb: Vec<usize> = vec![];
        for joint in self.path(from) {
            if limb.last().is_none_or(|last| self.at[*last].distance(self.at[joint]) > 0.004 * self.height) {
                limb.push(joint);
            }
        }
        limb
    }

    /// The joint between two others of a limb that is nearest to half of the way, by the length of the bones.
    fn half(&self, limb: &[usize]) -> Option<usize> {
        let far = |to: usize| limb[..=to].windows(2).map(|two| self.at[two[0]].distance(self.at[two[1]])).sum::<f32>();
        let whole = far(limb.len().checked_sub(1)?);
        (1..limb.len().checked_sub(1)?).min_by(|a, b| (far(*a) - whole * 0.5).abs().total_cmp(&(far(*b) - whole * 0.5).abs()))
    }

    /// Knee, ankle and toes of a leg that begins at a joint.
    fn leg(&self, thigh: usize) -> Option<[Option<usize>; 3]> {
        let limb = self.limb(thigh);
        let bones: Vec<f32> = limb.windows(2).map(|two| self.at[two[0]].distance(self.at[two[1]])).collect();
        let long = bones.iter().copied().fold(0.0, f32::max);
        // The foot begins where the last long bone that goes down ends.
        let down = |at: usize| self.at[limb[at]].y - self.at[limb[at + 1]].y > 0.6 * bones[at];
        let ankle = (0..bones.len()).rfind(|at| bones[*at] >= BONE * long && down(*at))? + 1;
        let knee = self.half(&limb[..=ankle])?;
        Some([Some(limb[knee]), Some(limb[ankle]), limb.get(ankle + 1).copied()])
    }

    /// Collarbone, upper arm, forearm and hand of an arm that begins at a joint. `is_upper` if that is the upper arm for sure.
    fn arm(&self, from: usize, is_upper: bool) -> Option<[Option<usize>; 4]> {
        let limb = self.limb(from);
        let bones: Vec<f32> = limb.windows(2).map(|two| self.at[two[0]].distance(self.at[two[1]])).collect();
        let long = bones.iter().copied().fold(0.0, f32::max);
        // Fingers fork, and without them the last long bone ends in the hand.
        let forks = (1..limb.len()).find(|at| self.on[limb[*at]].len() > 2);
        let hand = forks.or_else(|| Some((0..bones.len()).rfind(|at| bones[*at] >= BONE * long)? + 1))?;
        let has_collar = !is_upper && hand >= 3 && bones[0] < 0.75 * bones[1];
        let upper = usize::from(has_collar);
        let elbow = upper + self.half(&limb[upper..=hand])?;
        Some([has_collar.then(|| limb[0]), Some(limb[upper]), Some(limb[elbow]), Some(limb[hand])])
    }

    /// Limbs that mirror each other, by the joints at their tops, those with the greater distance from the end first.
    fn pairs(&self) -> Vec<[usize; 2]> {
        let near = MIRRORED * self.height;
        let mirror = |a: usize, b: usize| {
            let (a, b) = (self.at[a], self.at[b]);
            // Each has a side of its own. A joint of the back lies in the middle and mirrors nothing beside it.
            let apart = (a.x - b.x).abs();
            let is_even = (a.x + b.x - 2.0 * self.middle).abs() < (2.0 * near).min(0.5 * apart);
            is_even && (a.y - b.y).abs() < near && (a.z - b.z).abs() < near && apart > near
        };
        let beside = |joint: usize| self.joints[joint].parent.map(|parent| parent as usize);
        let counts = |joint: &usize| !carries_nothing(&self.joints[*joint].name);
        let mut found: Vec<[usize; 2]> = vec![];
        for a in (0..self.joints.len()).filter(counts) {
            for b in (a + 1..self.joints.len()).filter(counts).filter(|b| mirror(a, *b)) {
                // Only the tops: what they hang on is one joint, or two that don't mirror each other.
                let is_top = match (beside(a), beside(b)) {
                    (Some(one), Some(other)) => one == other || !mirror(one, other),
                    _ => true,
                };
                let taken = || found.iter().flatten().any(|top| *top == a || *top == b);
                if is_top && !is_below(self.joints, b, a) && !taken() {
                    found.push([a, b]);
                }
            }
        }
        found
    }

    fn end(&self, top: usize) -> Vec3 {
        self.limb(top).last().map_or(self.at[top], |joint| self.at[*joint])
    }

    /// The lowest place of a limb.
    fn sole(&self, top: usize) -> f32 {
        self.limb(top).iter().map(|joint| self.at[*joint].y).fold(f32::MAX, f32::min) - self.low
    }
}

/// Finds what names didn't say and puts it into the body. What it gives back are the parts it found, which somebody should
/// look at.
pub(crate) fn fill(body: &mut Body, rig: &Rig) -> Vec<Role> {
    let Some(bones) = Bones::of(&rig.joints) else { return vec![] };
    let joints = &rig.joints;
    let mut found = vec![];
    let known = |body: &Body, role: Role| body.get(role);
    let mut set = |body: &mut Body, role: Role, joint: Option<usize>| {
        if let Some(joint) = joint
            && !body.joints.contains_key(&role)
            && !body.joints.values().any(|taken| *taken == joint as u32)
        {
            body.joints.insert(role, joint as u32);
            found.push(role);
        }
    };
    let has_both = |body: &Body, role: fn(Side) -> Role| SIDES.iter().all(|side| known(body, role(*side)).is_some());
    let pairs = if has_both(body, Role::UpperLeg) && has_both(body, Role::UpperArm) { vec![] } else { bones.pairs() };
    if !has_both(body, Role::UpperLeg) {
        // The longest that end on the ground and begin well above it.
        let is_leg = |pair: &&[usize; 2]| {
            pair.iter().all(|top| bones.sole(*top) < LOW * bones.height && bones.at[*top].y - bones.low > 0.15 * bones.height && bones.leg(*top).is_some())
        };
        let long = |pair: &[usize; 2]| bones.at[pair[0]].y - bones.end(pair[0]).y;
        let longest = pairs.iter().filter(is_leg).map(long).fold(0.0, f32::max);
        // On four legs those next to the hips are the hind ones, even where the front ones are longer.
        let hips = known(body, Role::Hips);
        let away = |pair: &[usize; 2]| hips.map_or(-long(pair), |hips| bones.at[pair[0]].distance(bones.at[hips]));
        let legs = pairs.iter().filter(is_leg).filter(|pair| long(pair) >= ALIKE * longest);
        if let Some(pair) = legs.min_by(|a, b| away(a).total_cmp(&away(b))) {
            for (side, top) in sides(&bones, *pair, None) {
                set(body, Role::UpperLeg(side), Some(top));
            }
        }
    }
    for side in SIDES {
        if let Some([knee, ankle, toes]) = known(body, Role::UpperLeg(side)).and_then(|thigh| bones.leg(thigh)) {
            // One that is known by its name says where the others are, so they are taken only together.
            if known(body, Role::LowerLeg(side)).is_none() || known(body, Role::Foot(side)).is_none() {
                set(body, Role::LowerLeg(side), knee);
                set(body, Role::Foot(side), ankle);
            }
            if known(body, Role::Foot(side)) == ankle {
                set(body, Role::Toes(side), toes);
            }
        }
    }
    let legs = SIDES.map(|side| known(body, Role::UpperLeg(side)));
    if let ([Some(left), Some(right)], None) = (legs, known(body, Role::Hips)) {
        let mut above = joints[left].parent.map(|parent| parent as usize);
        while let Some(joint) = above.filter(|joint| !is_below(joints, right, *joint)) {
            above = joints[joint].parent.map(|parent| parent as usize);
        }
        set(body, Role::Hips, above);
    }
    if !has_both(body, Role::UpperArm) {
        let legs: Vec<usize> = legs.into_iter().flatten().collect();
        let is_arm = |pair: &&[usize; 2]| {
            // Front legs may begin a little lower than the hind ones.
            let hips = legs.first().map_or(bones.low, |leg| bones.at[*leg].y - 0.1 * bones.height);
            pair.iter().all(|top| !legs.contains(top) && bones.at[*top].y > hips && bones.arm(*top, false).is_some())
        };
        let wide = |pair: &[usize; 2]| bones.limb(pair[0]).windows(2).map(|two| bones.at[two[0]].distance(bones.at[two[1]])).sum::<f32>();
        if let Some(pair) = pairs.iter().filter(is_arm).max_by(|a, b| wide(a).total_cmp(&wide(b))) {
            for (side, top) in sides(&bones, *pair, front_of(&bones, body)) {
                let Some([collar, upper, lower, hand]) = bones.arm(top, false) else { continue };
                set(body, Role::Clavicle(side), collar);
                set(body, Role::UpperArm(side), upper);
                set(body, Role::LowerArm(side), lower);
                set(body, Role::Hand(side), hand);
            }
        }
    }
    for side in SIDES {
        if let Some([_, _, lower, hand]) = known(body, Role::UpperArm(side)).and_then(|upper| bones.arm(upper, true)) {
            if known(body, Role::LowerArm(side)).is_none() {
                set(body, Role::LowerArm(side), lower);
            }
            if known(body, Role::LowerArm(side)) == lower {
                set(body, Role::Hand(side), hand);
            }
        }
    }
    let arms = SIDES.map(|side| known(body, Role::Clavicle(side)).or(known(body, Role::UpperArm(side))));
    if let (Some(hips), [Some(left), Some(right)]) = (known(body, Role::Hips), arms) {
        // The back is what both arms hang on, down to the hips.
        let carries = |joint: usize| is_below(joints, left, joint) && is_below(joints, right, joint) && joint != hips;
        if known(body, Role::Spine(0)).is_none() {
            let back = (hips + 1..joints.len()).filter(|joint| carries(*joint) && is_below(joints, *joint, hips));
            for (number, joint) in back.take(8).enumerate() {
                set(body, Role::Spine(number as u8), Some(joint));
            }
        }
        if known(body, Role::Head).is_none() {
            let necks: Vec<Role> = (0..4).map(Role::Neck).filter(|role| body.joints.contains_key(role)).collect();
            let chest = body.chain(Role::Spine).last().copied().unwrap_or(hips);
            let is_arm = |joint: usize| is_below(joints, joint, left) || is_below(joints, joint, right);
            let upward = |from: usize| {
                let limb = bones.limb(from);
                (bones.at[*limb.last()?].y - bones.at[chest].y > 0.05 * bones.height).then_some(limb)
            };
            if let [.., last] = necks[..] {
                // The head has the name of the neck, or hangs on it.
                let neck = body.joints[&last] as usize;
                match bones.on[neck].iter().copied().filter(|joint| bones.at[*joint].y > bones.at[neck].y).max_by(|a, b| bones.at[*a].y.total_cmp(&bones.at[*b].y)) {
                    Some(head) => set(body, Role::Head, Some(head)),
                    None if necks.len() > 1 => {
                        body.joints.remove(&last);
                        set(body, Role::Head, Some(neck));
                    }
                    None => {}
                }
            } else if let Some(limb) = bones.on[chest].iter().filter(|joint| !is_arm(**joint)).filter_map(|joint| upward(*joint)).max_by_key(Vec::len) {
                match limb[..] {
                    [head] => set(body, Role::Head, Some(head)),
                    [neck, head, ..] => {
                        set(body, Role::Neck(0), Some(neck));
                        set(body, Role::Head, Some(head));
                    }
                    [] => {}
                }
            }
        }
    }
    found.retain(|role| body.joints.contains_key(role));
    found
}

/// Where a figure looks, by its toes, or by what names say of left and right.
fn front_of(bones: &Bones, body: &Body) -> Option<Vec3> {
    let at = |role: Role| body.get(role).map(|joint| bones.at[joint]);
    front(at).or_else(|| {
        let toes: Vec3 = SIDES.iter().filter_map(|side| Some(at(Role::Toes(*side))? - at(Role::Foot(*side))?)).sum();
        toes.with_y(0.0).try_normalize()
    })
}

/// Where a figure looks, by which leg is the left one.
pub(crate) fn front(at: impl Fn(Role) -> Option<Vec3>) -> Option<Vec3> {
    let right = at(Role::UpperLeg(Side::Right))? - at(Role::UpperLeg(Side::Left))?;
    Vec3::Y.cross(right).with_y(0.0).try_normalize()
}

/// Which of two limbs is the left one: by their names, or else by where the figure looks. Files look along +Z if nobody knows.
fn sides(bones: &Bones, [a, b]: [usize; 2], front: Option<Vec3>) -> [(Side, usize); 2] {
    let left = [(Side::Left, a), (Side::Right, b)];
    let right = [(Side::Left, b), (Side::Right, a)];
    match (side_of(&bones.joints[a].name), side_of(&bones.joints[b].name)) {
        (Some(Side::Left), Some(Side::Right)) => return left,
        (Some(Side::Right), Some(Side::Left)) => return right,
        _ => {}
    }
    let toes = |top: usize| {
        let [_, ankle, toes] = bones.leg(top)?;
        (bones.at[toes?] - bones.at[ankle?]).with_y(0.0).try_normalize()
    };
    let front = front.or_else(|| (toes(a)? + toes(b)?).try_normalize()).unwrap_or(Vec3::Z);
    if (bones.at[b] - bones.at[a]).dot(front.cross(Vec3::Y)) > 0.0 { left } else { right }
}

/// Whether a body goes on four legs: its back lies more than it stands, and what would be its hands is on the ground, below
/// its shoulders. Somebody who lies on the back in the file has them all at one height.
pub(crate) fn has_four_legs(places: &[Vec3], body: &Body) -> bool {
    let middle = |role: fn(Side) -> Role| Some((places[body.get(role(Side::Left))?] + places[body.get(role(Side::Right))?]) * 0.5);
    let found = || {
        let (front, back, foot) = (middle(Role::UpperArm)?, middle(Role::UpperLeg)?, middle(Role::Foot)?);
        let end = middle(Role::Hand).or_else(|| middle(Role::LowerArm))?;
        let along = front - back;
        let high = front.y - foot.y;
        Some(along.with_y(0.0).length() > along.y.abs() && high > 0.1 * along.length() && end.y - foot.y < 0.35 * high)
    };
    found().unwrap_or(false)
}

/// Joints that hang on something else than the part of the body they belong to, each with the one it should hang on. Rigify
/// exports arms and legs beside the back instead of on it, and some robots have their feet beside their shins.
fn loose(joints: &[Joint], by_hand: &ByHand) -> Vec<(usize, usize)> {
    let rig = Rig { joints: joints.to_vec(), ..Rig::default() };
    let mut body = Body::by_name(&rig);
    let said = said(joints, by_hand);
    lay_over(&mut body, &said);
    let at: Vec<Vec3> = at_rest(joints).iter().map(|place| place.translation.into()).collect();
    let get = |role: Role| body.get(role);
    let mut found: Vec<(usize, usize)> = vec![];
    // As it is with all moves so far. Each of two moves can be right by itself, and both together would hang a limb on itself.
    let mut now = joints.to_vec();
    let mut hang = |joint: Option<usize>, on: usize| {
        let Some(joint) = joint.filter(|joint| *joint != on) else { return };
        // What is below it already is fine, and the other way round nothing can be done.
        if !is_below(&now, joint, on) && !is_below(&now, on, joint) {
            now[joint].parent = Some(on as u32);
            // Each joint is moved once, to where it ends up.
            found.retain(|(other, _)| *other != joint);
            found.push((joint, on));
        }
    };
    // Whether a foot or a hand is where the limb ends. By its name alone it may be a handle for one, which is anywhere.
    let is_the_end = |role: Role| {
        let (above, joint) = match role {
            Role::Foot(side) => (Role::UpperLeg(side), Role::LowerLeg(side)),
            Role::Hand(side) => (Role::UpperArm(side), Role::LowerArm(side)),
            _ => return true,
        };
        let (Some(above), Some(joint), Some(end)) = (get(above), get(joint), get(role)) else { return false };
        (0.4..2.5).contains(&(at[joint].distance(at[end]) / at[above].distance(at[joint]).max(1.0e-6)))
    };
    if let Some(hips) = get(Role::Hips) {
        let back = body.chain(Role::Spine);
        let chest = back.last().copied().unwrap_or(hips);
        hang(back.first().copied(), hips);
        hang(get(Role::Neck(0)).or(get(Role::Head)), chest);
        for side in SIDES {
            hang(get(Role::UpperLeg(side)), hips);
            match get(Role::Clavicle(side)) {
                Some(collar) => {
                    hang(Some(collar), chest);
                    hang(get(Role::UpperArm(side)), collar);
                }
                None => hang(get(Role::UpperArm(side)), chest),
            }
            for (joint, end) in [(Role::LowerLeg(side), Role::Foot(side)), (Role::LowerArm(side), Role::Hand(side))] {
                if let Some(joint) = get(joint).filter(|_| is_the_end(end)) {
                    hang(get(end), joint);
                }
            }
        }
    }
    // Whoever chose a bone has seen where it is, so that goes for every part of a limb and for bones of any length, also in a
    // model whose hips nobody knows.
    let is_said = |role: Role| said.get(&role).is_some_and(Option::is_some);
    for (above, below) in Body::pairs().filter(|(above, below)| is_said(*below) || is_said(*above) && is_the_end(*below)) {
        if let Some(above) = get(above) {
            hang(get(below), above);
        }
    }
    found
}

fn joints_of(model: &ImportedModel) -> Vec<Joint> {
    let joint = |node: &horizon_mesh3d::import::ImportedNode| Joint {
        name: node.name.clone(),
        parent: node.parent.map(|parent| parent as u32),
        rest: Placement::of(&node.transform),
    };
    model.nodes.iter().map(joint).collect()
}

/// Which bones of a body were known only by where they lie, as a sentence for whoever made the model. `None` if the names or
/// somebody by hand said all of it, or if it isn't a body.
pub fn known_by_place(model: &ImportedModel, by_hand: &ByHand) -> Option<String> {
    if model.skins.is_empty() {
        return None;
    }
    let rig = Rig { joints: joints_of(model), ..Rig::default() };
    let mapping = Mapping::of(&rig, by_hand);
    let by_place = mapping.by.iter().filter(|(_, by)| **by == MappedBy::Position).map(|(role, _)| *role);
    let (fingers, others): (Vec<Role>, Vec<Role>) = by_place.partition(|role| matches!(role, Role::Finger(..)));
    if fingers.len() + others.len() == 0 || !mapping.body.missing().is_empty() {
        return None;
    }
    let name = |role: Role| Some(format!("{} is {}", role.says(), rig.joints[mapping.body.get(role)?].name));
    let mut said: Vec<String> = others.into_iter().filter_map(name).collect();
    if !fingers.is_empty() {
        said.push(format!("and {} joints of fingers", fingers.len()));
    }
    Some(format!("The names of these bones don't say what they are, so they were found by where they lie: {}.", said.join(", ")))
}

/// The joint nearest to the mirrored place of another one. Of several that lie there it is the one as deep in the hierarchy,
/// since bones that only twist or end often lie on the joint before them.
pub(crate) fn mirrored(joints: &[Joint], joint: usize) -> Option<usize> {
    let bones = Bones::of(joints)?;
    let own = *bones.at.get(joint)?;
    let wanted = Vec3::new(2.0 * bones.middle - own.x, own.y, own.z);
    // On the middle there is nothing to mirror.
    if own.distance(wanted) < MIRRORED * bones.height {
        return None;
    }
    let deep = |joint: usize| std::iter::successors(joints[joint].parent, |at| joints[*at as usize].parent).count();
    let far = |other: &usize| bones.at[*other].distance(wanted);
    let near = (0..joints.len()).filter(|other| *other != joint && far(other) < MIRRORED * bones.height);
    let nearest = near.clone().map(|other| far(&other)).min_by(f32::total_cmp)?;
    let same = near.filter(|other| far(other) <= nearest + 0.002 * bones.height);
    same.min_by_key(|other| deep(*other).abs_diff(deep(joint)))
}

/// Hangs loose limbs of a model where they belong, so that they go along with the body. Nothing changes at rest, and its own
/// clips look as before. What somebody mapped by hand counts before the names. Gives back a sentence for whoever made it.
pub fn hang_together(model: &mut ImportedModel, by_hand: &ByHand) -> Option<String> {
    if model.skins.is_empty() && model.clips.is_empty() {
        return None;
    }
    let joints = joints_of(model);
    let moved = loose(&joints, by_hand);
    if moved.is_empty() {
        return None;
    }
    let mut places: Vec<Affine3A> = Vec::with_capacity(model.nodes.len());
    for node in &model.nodes {
        places.push(node.parent.map_or(Affine3A::IDENTITY, |parent| places[parent]) * node.transform);
    }
    if moved.iter().any(|(_, on)| places[*on].matrix3.determinant().abs() < 1.0e-12) {
        return None;
    }
    let clips = std::mem::take(&mut model.clips);
    let rig = Rig { joints, ..Rig::default() };
    let mut clips: Vec<Clip> = clips.into_iter().map(|clip| hung(&rig, clip, &moved)).collect();
    for (joint, on) in &moved {
        model.nodes[*joint].parent = Some(*on);
        model.nodes[*joint].transform = places[*on].inverse() * places[*joint];
    }
    // Parents come first again.
    let mut order: Vec<usize> = Vec::with_capacity(model.nodes.len());
    let mut new = vec![usize::MAX; model.nodes.len()];
    while order.len() < model.nodes.len() {
        let before = order.len();
        for (at, node) in model.nodes.iter().enumerate() {
            if new[at] == usize::MAX && node.parent.is_none_or(|parent| new[parent] != usize::MAX) {
                new[at] = order.len();
                order.push(at);
            }
        }
        assert!(order.len() > before, "a joint is only hung on one that isn't below it");
    }
    let old = std::mem::take(&mut model.nodes);
    model.nodes = order.iter().map(|at| old[*at].clone()).collect();
    for node in &mut model.nodes {
        node.parent = node.parent.map(|parent| new[parent]);
    }
    for (joint, _) in model.skins.iter_mut().flat_map(|skin| &mut skin.joints) {
        *joint = new[*joint];
    }
    for (joint, _) in clips.iter_mut().flat_map(|clip| &mut clip.tracks) {
        *joint = new.get(*joint as usize).map_or(*joint, |new| *new as u32);
    }
    model.clips = clips;
    let names: Vec<&str> = moved.iter().map(|(joint, _)| old[*joint].name.as_str()).collect();
    Some(format!("These bones hung beside the body and go along with it now: {}.", names.join(", ")))
}

/// A clip with new keys for the joints that hang on another one now.
fn hung(rig: &Rig, mut clip: Clip, moved: &[(usize, usize)]) -> Clip {
    let ends: Vec<usize> = moved.iter().flat_map(|(joint, on)| [*joint, *on]).collect();
    let above = rig.carriers_of(ends);
    if !clip.tracks.iter().any(|(joint, _)| above.get(*joint as usize) == Some(&true)) || !clip.seconds.is_finite() {
        return clip;
    }
    let frames = ((clip.seconds * RATE).ceil() as usize).clamp(1, 108_000);
    let times: Vec<f32> = (0..=frames).map(|frame| clip.seconds * frame as f32 / frames as f32).collect();
    let mut made: Vec<Vec<Placement>> = vec![Vec::with_capacity(times.len()); moved.len()];
    let mut pose = vec![];
    for time in &times {
        rig.sample_some(&clip, *time, &mut pose, |joint| above[joint]);
        let places = rig.joints_of(&pose);
        for ((joint, on), made) in moved.iter().zip(&mut made) {
            made.push(Placement::of(&(places[*on].inverse() * places[*joint])));
        }
    }
    clip.tracks.retain(|(joint, _)| !moved.iter().any(|(moved, _)| moved == &(*joint as usize)));
    for ((joint, _), made) in moved.iter().zip(made) {
        if !made.iter().all(|place| place.matrix().is_finite()) {
            continue;
        }
        let mut turns: Vec<_> = made.iter().map(|place| place.rotation).collect();
        crate::same_side(&mut turns);
        let size = made.iter().map(|place| place.translation.length()).fold(1.0e-6, f32::max);
        let keys = |values| Keys { between: Between::Linear, times: times.clone(), values };
        clip.tracks.push((*joint as u32, Track::Rotation(thin_turns(&times, &turns, 0.0009))));
        let ways: Vec<Vec3> = made.iter().map(|place| place.translation).collect();
        clip.tracks.push((*joint as u32, Track::Translation(thin_places(&times, &ways, size * 0.0005))));
        let sizes: Vec<Vec3> = made.iter().map(|place| place.scale).collect();
        if sizes.iter().any(|size| size.distance(sizes[0]) > 1.0e-3 * sizes[0].length()) {
            clip.tracks.push((*joint as u32, Track::Scale(keys(sizes))));
        }
    }
    clip
}
