//! Finds the soft parts of a body when its model is cooked, and gives each of them bones. Such a bone lies where the one lies
//! that its vertices go with, and takes some of their weight. As long as nobody moves it, the body looks as it did before.
//!
//! How much a vertex takes goes by its place, not by its mesh. So a jacket gives way as much as what is under it.

use std::collections::BTreeMap;
use std::f32::consts::{PI, TAU};

use glam::{Affine3A, IVec3, Vec3};
use horizon_motion::{Role, Side};

use super::chains::is_loose;
use crate::components3d::Anatomy;
use crate::render3d::nanite::mesh3d::TriMesh;
use crate::render3d::nanite::mesh3d::rig::{Bone, Influence, MAX_BONES, Rig, SoftBody, SoftPart, SoftRegion, turn_of};
use crate::rig3d::RigFile;

/// Goes up when the same model gets other soft parts or zones than before, so that it is cooked anew.
pub(crate) const SOFTENED: u32 = 2;
/// How much of the weight of a vertex goes to soft bones at most.
const MOST: f32 = 0.95;
/// How far behind a soft part the place is that it is seen from, in depths of it.
const INSIDE: f32 = 1.4;
/// Of the height: below this nobody has a waist, and above it nobody can tell what they have on.
const WAISTS: [f32; 2] = [0.03, 0.25];

/// Where the soft parts of a body are, and how much each place takes.
struct Field {
    part: SoftPart,
    is_left: Option<bool>,
    joint: usize,
    /// Another joint that shakes it as well.
    beside: Option<usize>,
    middle: Vec3,
    out: Vec3,
    /// How far it stands out of the body, or how much of a limb gives way with it.
    high: f32,
    full: f32,
    shape: Shape,
    /// Whose vertices may give way.
    owners: Vec<Role>,
}

enum Shape {
    /// On the surface: how far it goes along two ways across it, and how deep. It is seen from inside the body, so that a jacket
    /// takes as much as the skin right under it.
    Patch { across: [Vec3; 2], depth: f32 },
    /// Along a limb: from where to where, the middle and the half of its length as shares of it. One with a side is soft on that
    /// side only.
    Limb { ends: [Vec3; 2], along: [f32; 2], side: Option<Vec3> },
}

fn smooth(x: f32) -> f32 {
    let x = x.clamp(0.0, 1.0);
    x * x * (3.0 - 2.0 * x)
}

/// 1 in the middle and 0 from 1 on, without a corner at either.
fn bump(far: f32) -> f32 {
    let left = (1.0 - far * far).max(0.0);
    left * left
}

impl Field {
    fn at(&self, place: Vec3) -> f32 {
        match &self.shape {
            Shape::Patch { across, depth } => {
                let away = place - self.middle;
                let far = Vec3::new(away.dot(across[0]) / across[0].length_squared(), away.dot(across[1]) / across[1].length_squared(), 0.0);
                let (out, behind) = (away.dot(self.out), depth * INSIDE);
                bump(far.length() * behind / (behind + out).max(behind * 0.25)) * smooth((out + depth) / (0.7 * depth))
            }
            Shape::Limb { ends: [from, to], along: [middle, half], side } => {
                let way = *to - *from;
                let share = (place - *from).dot(way) / way.length_squared();
                let beside = place - (*from + way * share);
                let soft = side.map_or(1.0, |side| smooth(0.5 + beside.normalize_or_zero().dot(side) / 1.6));
                bump((share - middle) / half) * soft
            }
        }
    }

    fn reach(&self) -> f32 {
        match &self.shape {
            Shape::Patch { across, .. } => across[0].length().min(across[1].length()),
            Shape::Limb { ends, along, .. } => ends[0].distance(ends[1]) * along[1],
        }
    }

    /// Half of an ellipsoid on the body, over the part of the patch that gives way the most. Of a limb, the outer part of it.
    fn volume(&self) -> f32 {
        const ROUND: f32 = 0.6;
        match &self.shape {
            Shape::Patch { across, .. } => TAU / 3.0 * across[0].length() * across[1].length() * ROUND * ROUND * self.high,
            Shape::Limb { ends, along, .. } => PI * self.high * self.high * ends[0].distance(ends[1]) * along[1],
        }
    }
}

/// The vertices of a body with what they belong to.
struct Skin<'a> {
    mesh: &'a TriMesh,
    /// The bone of the body that the most of each vertex goes with.
    owners: Vec<Option<Role>>,
}

impl Skin<'_> {
    fn of<'a>(&'a self, roles: &'a [Role]) -> impl Iterator<Item = Vec3> + 'a {
        let all = self.mesh.positions.iter().zip(&self.owners);
        all.filter(|(_, owner)| owner.is_some_and(|owner| roles.contains(&owner))).map(|(place, _)| *place)
    }

    /// How far these vertices go along a way, among those that `wanted` takes.
    fn far(&self, roles: &[Role], way: Vec3, wanted: impl Fn(Vec3) -> bool) -> Option<f32> {
        self.of(roles).filter(|place| wanted(*place)).map(|place| place.dot(way)).max_by(f32::total_cmp)
    }
}

/// The nearest bone of the body above each joint, itself included. What hangs loose belongs to nothing.
fn owners(rig: &Rig, anatomy: &Anatomy) -> Vec<Option<Role>> {
    let known: BTreeMap<usize, Role> = anatomy.mapping.body.joints.iter().map(|(role, joint)| (*joint as usize, *role)).collect();
    let mut owners: Vec<Option<Role>> = Vec::with_capacity(rig.joints.len());
    for (at, joint) in rig.joints.iter().enumerate() {
        let above = joint.parent.and_then(|parent| owners[parent as usize]);
        // Everything on a head that isn't the head is a jaw, an eye or a hat.
        let inherits = above.filter(|role| !is_loose(&joint.name) && *role != Role::Head);
        owners.push(known.get(&at).copied().or(inherits));
    }
    owners
}

/// Gives the soft parts of a body their bones. Does nothing to a mesh that isn't one.
pub(crate) fn soften(mesh: &mut TriMesh, file: &RigFile) {
    let Some(rig) = mesh.rig.clone().filter(|rig| !rig.bones.is_empty() && rig.soft.regions.is_empty()) else { return };
    if mesh.influences.len() != mesh.positions.len() {
        return;
    }
    let anatomy = Anatomy::with(&rig, file);
    let rest = rig.joints_of(&rig.rest());
    let Some((tall, waist, fields)) = fields(mesh, &rig, &anatomy, &rest) else { return };
    let (mut bones, mut influences) = (rig.bones.clone(), mesh.influences.clone());
    let owners = owners(&rig, &anatomy);
    let mut regions = vec![];
    for field in fields {
        let own = give(mesh, &rig, &owners, &field, &mut bones, &mut influences);
        let Some(own) = own.filter(|own| !own.is_empty()) else { continue };
        let inverse = rest[field.joint].inverse();
        regions.push(SoftRegion {
            part: field.part,
            is_left: field.is_left,
            joint: field.joint as u32,
            middle: inverse.transform_point3(field.middle),
            beside: field.beside.map(|joint| (joint as u32, rest[joint].inverse().transform_point3(field.middle))),
            out: turn_of(&rest[field.joint]).inverse() * field.out,
            down: turn_of(&rest[field.joint]).inverse() * Vec3::NEG_Y,
            reach: field.reach(),
            volume: field.volume(),
            full: field.full,
            bones: own,
        });
    }
    if regions.is_empty() {
        return;
    }
    // Both sides weigh the same, or an open jacket would make one of them swing slower.
    let volume = |of: &SoftRegion| {
        let same = || regions.iter().filter(|region| region.part == of.part).map(|region| region.volume);
        same().sum::<f32>() / same().count() as f32
    };
    let volumes: Vec<f32> = regions.iter().map(volume).collect();
    regions.iter_mut().zip(volumes).for_each(|(region, volume)| region.volume = volume);
    let mut soft = (*rig).clone();
    (soft.bones, soft.soft) = (bones, SoftBody { tall, waist, regions });
    if soft.is_sound() {
        (mesh.rig, mesh.influences) = (Some(soft.into()), influences);
    }
}

/// The height, the waist and the soft parts of a body. `None` for whatever is none.
fn fields(mesh: &TriMesh, rig: &Rig, anatomy: &Anatomy, rest: &[Affine3A]) -> Option<(f32, f32, Vec<Field>)> {
    let joint = |role: Role| anatomy.joint(role);
    let place = |role: Role| joint(role).map(|joint| Vec3::from(rest[joint].translation));
    let of_joint = owners(rig, anatomy);
    let owner = |influence: &Influence| {
        let mut sums: Vec<(Option<Role>, u32)> = vec![];
        for (bone, weight) in influence.bones.iter().zip(influence.weights) {
            let role = rig.bones.get(usize::from(*bone)).and_then(|bone| of_joint[bone.joint as usize]);
            match sums.iter_mut().find(|(known, _)| *known == role) {
                Some((_, sum)) => *sum += u32::from(weight),
                None => sums.push((role, weight.into())),
            }
        }
        sums.into_iter().max_by_key(|(_, sum)| *sum).and_then(|(role, _)| role)
    };
    let skin = Skin { mesh, owners: mesh.influences.iter().map(owner).collect() };
    let hips = place(Role::Hips)?;
    let spine: Vec<Role> = (0..16).map(Role::Spine).take_while(|role| joint(*role).is_some()).collect();
    let trunk: Vec<Role> = [Role::Hips].into_iter().chain(spine.iter().copied()).collect();
    let front = anatomy.front;
    let left = anatomy.left();
    let (low, high) = mesh.positions.iter().fold((f32::MAX, f32::MIN), |(low, high), place| (low.min(place.y), high.max(place.y)));
    let tall = high - low;
    if !(tall.is_finite() && tall > 1.0e-4) || spine.is_empty() {
        return None;
    }
    if anatomy.four_legs {
        return Some((tall, 0.0, animal(&skin, (hips, &trunk, &spine), joint, place, tall)));
    }
    let shoulders = [place(Role::UpperArm(Side::Left))?, place(Role::UpperArm(Side::Right))?];
    let shoulder = (shoulders[0].y + shoulders[1].y) * 0.5;
    let middle = hips.dot(left);
    let mut all = vec![];
    // A joint for something at that height: the last one of the back that isn't above it.
    let back_at = |height: f32| {
        let below = trunk.iter().rev().filter_map(|role| Some((joint(*role)?, place(*role)?.y)));
        below.into_iter().find(|(_, y)| *y <= height).map(|(joint, _)| joint)
    };
    let band = |height: f32, thick: f32| move |at: Vec3| (at.y - height).abs() < thick * tall;
    let on_side = |by: f32| move |at: Vec3| (at.dot(left) - middle - by).abs() < 0.02 * tall;

    // The waist, for how heavy somebody is.
    let belly = hips.y + (shoulder - hips.y) * 0.3;
    let far = |way: Vec3| skin.far(&trunk, way, band(belly, 0.02));
    let waist = match (far(front), far(-front), far(left), far(-left)) {
        (Some(a), Some(b), Some(c), Some(d)) => (a + b + c + d) * 0.25,
        _ => 0.0,
    };
    let waist = if (WAISTS[0]..WAISTS[1]).contains(&(waist / tall)) { waist } else { 0.0 };
    let weighs = smooth((waist / tall - 0.066) / 0.04);

    // The chest: as high as it goes out the most, and as full as it goes out there further than below it and above it.
    for (side, is_left) in [(1.0, true), (-1.0, false)] {
        let aside = side * 0.048 * tall;
        let out_at = |height: f32| {
            let near = |at: Vec3| band(height, 0.012)(at) && on_side(aside)(at);
            skin.far(&trunk, front, near)
        };
        let heights = (0..12).map(|step| shoulder - tall * (0.05 + 0.009 * step as f32));
        let highest = heights.filter_map(|height| Some((height, out_at(height)?))).max_by(|a, b| a.1.total_cmp(&b.1));
        let Some((height, out)) = highest else { continue };
        let Some(joint) = back_at(height) else { continue };
        let below = out_at(height - 0.07 * tall).unwrap_or(out);
        let above = out_at(height + 0.05 * tall).unwrap_or(out);
        let high = (out - below.max((below + above) * 0.5)).max(0.0);
        let full = smooth((high / tall - 0.009) / 0.013);
        // A large belly hides how far it goes out.
        let full = full.max(weighs * 0.6);
        let at = left * (middle + aside) + front * out + Vec3::Y * height;
        all.push(Field {
            part: SoftPart::Chest,
            is_left: Some(is_left),
            joint,
            beside: None,
            middle: at,
            out: front,
            high,
            full,
            shape: Shape::Patch { across: [left * 0.052 * tall, Vec3::Y * 0.055 * tall], depth: 0.075 * tall },
            owners: spine.iter().copied().chain([Role::Clavicle(Side::Left), Role::Clavicle(Side::Right)]).collect(),
        });
    }
    if let (Some(out), Some(joint)) = (skin.far(&trunk, front, |at| band(belly, 0.02)(at) && on_side(0.0)(at)), back_at(belly)) {
        all.push(Field {
            part: SoftPart::Belly,
            is_left: None,
            joint,
            beside: None,
            middle: left * middle + front * out + Vec3::Y * belly,
            out: front,
            high: (0.01 + 0.04 * weighs) * tall,
            full: weighs,
            shape: Shape::Patch { across: [left * 0.085 * tall, Vec3::Y * 0.07 * tall], depth: 0.09 * tall },
            owners: trunk.clone(),
        });
    }
    for (side, is_left) in [(Side::Left, true), (Side::Right, false)] {
        let (Some(thigh), Some(knee)) = (place(Role::UpperLeg(side)), place(Role::LowerLeg(side))) else { continue };
        let legs: Vec<Role> = trunk.iter().copied().chain([Role::UpperLeg(side)]).collect();
        let (aside, height) = (thigh.dot(left) - middle, thigh.y - 0.01 * tall);
        let near = |at: Vec3| band(height, 0.02)(at) && on_side(aside)(at);
        let leg = joint(Role::UpperLeg(side));
        if let (Some(back), Some(joint)) = (skin.far(&legs, -front, near), joint(Role::Hips)) {
            all.push(Field {
                part: SoftPart::Buttocks,
                is_left: Some(is_left),
                joint,
                beside: leg,
                middle: left * (middle + aside) - front * back + Vec3::Y * height,
                out: -front,
                high: 0.035 * tall,
                full: weighs,
                shape: Shape::Patch { across: [left * 0.052 * tall, Vec3::Y * 0.055 * tall], depth: 0.075 * tall },
                owners: legs,
            });
        }
        let mut limb = |part: SoftPart, role: Role, ends: [Vec3; 2], along: [f32; 2], side: Option<Vec3>, thick: f32| {
            let Some(joint) = joint(role) else { return };
            let way = ends[1] - ends[0];
            if way.length() < 0.02 * tall {
                return;
            }
            let side = side.map(|side| side.reject_from(way).normalize_or(Vec3::NEG_Y));
            all.push(Field {
                part,
                is_left: Some(is_left),
                joint,
                beside: None,
                middle: ends[0] + way * along[0] + side.unwrap_or(Vec3::ZERO) * thick,
                out: side.unwrap_or(front.reject_from(way).normalize_or(front)),
                high: thick,
                full: weighs,
                shape: Shape::Limb { ends, along, side },
                owners: vec![role],
            });
        };
        limb(SoftPart::Thigh, Role::UpperLeg(side), [thigh, knee], [0.45, 0.4], None, 0.045 * tall);
        if let Some(foot) = place(Role::Foot(side)) {
            limb(SoftPart::Calf, Role::LowerLeg(side), [knee, foot], [0.32, 0.3], Some(-front), 0.03 * tall);
        }
        if let (Some(arm), Some(elbow)) = (place(Role::UpperArm(side)), place(Role::LowerArm(side))) {
            // The back side of an arm that hangs down is the lower and the back one of an arm that is held out.
            limb(SoftPart::UpperArm, Role::UpperArm(side), [arm, elbow], [0.55, 0.4], Some(-front + Vec3::NEG_Y), 0.024 * tall);
        }
    }
    if let (Some(head), Some(joint)) = (place(Role::Head), joint(Role::Head)) {
        let top = skin.far(&[Role::Head], Vec3::Y, |_| true).unwrap_or(head.y);
        let height = head.y + (top - head.y) * 0.3;
        for (side, is_left) in [(1.0, true), (-1.0, false)] {
            let out = (front + left * side * 0.8).normalize();
            let near = |at: Vec3| band(height, 0.01)(at) && ((at.dot(left) - middle) * side - 0.022 * tall).abs() < 0.008 * tall;
            // Helmets and heads of toys are larger than this.
            let Some(ahead) = skin.far(&[Role::Head], front, near).filter(|_| (0.06..0.2).contains(&((top - head.y) / tall))) else { continue };
            all.push(Field {
                part: SoftPart::Cheek,
                is_left: Some(is_left),
                joint,
                beside: None,
                middle: left * (middle + side * 0.022 * tall) + front * ahead + Vec3::Y * height,
                out,
                high: 0.008 * tall,
                full: weighs,
                shape: Shape::Patch { across: [out.cross(Vec3::Y) * 0.016 * tall, Vec3::Y * 0.016 * tall], depth: 0.03 * tall },
                owners: vec![Role::Head],
            });
        }
    }
    Some((tall, waist, all))
}

/// The belly of an animal, and the skin under its neck.
fn animal(
    skin: &Skin<'_>,
    (hips, trunk, spine): (Vec3, &[Role], &[Role]),
    joint: impl Fn(Role) -> Option<usize>,
    place: impl Fn(Role) -> Option<Vec3>,
    tall: f32,
) -> Vec<Field> {
    let mut all = vec![];
    let Some(chest) = spine.last().and_then(|role| place(*role)) else { return all };
    let along = (chest - hips).with_y(0.0);
    let (long, along) = (along.length(), along.normalize_or(Vec3::NEG_Z));
    if long < 0.05 * tall {
        return all;
    }
    let mut patch = |part: SoftPart, on: &[Role], at: Vec3, reach: [f32; 2]| {
        let near = |place: Vec3| (place - at).dot(along).abs() < 0.03 * tall && (place - at).dot(along.cross(Vec3::Y)).abs() < 0.03 * tall;
        let below = skin.far(on, Vec3::NEG_Y, near);
        let nearest = on.iter().filter_map(|role| Some((joint(*role)?, place(*role)?.distance_squared(at)))).min_by(|a, b| a.1.total_cmp(&b.1));
        let (Some(below), Some((joint, _))) = (below, nearest) else { return };
        let middle = at.with_y(-below);
        all.push(Field {
            part,
            is_left: None,
            joint,
            beside: None,
            middle,
            out: Vec3::NEG_Y,
            high: 0.04 * tall,
            full: 0.5,
            shape: Shape::Patch { across: [along * reach[0], along.cross(Vec3::Y) * reach[1]], depth: (at.y - middle.y).max(0.02 * tall) },
            owners: on.to_vec(),
        });
    };
    patch(SoftPart::Belly, trunk, hips.lerp(chest, 0.55), [long * 0.45, 0.16 * tall]);
    let necks: Vec<Role> = (0..8).map(Role::Neck).filter(|role| joint(*role).is_some()).collect();
    if let (Some(neck), Some(head)) = (necks.first().and_then(|role| place(*role)), place(Role::Head)) {
        patch(SoftPart::Neck, &necks, neck.lerp(head, 0.5), [neck.distance(head) * 0.45, 0.08 * tall]);
    }
    all
}

/// What a vertex that takes `weight` for a soft bone has afterwards. `None` if it has no place for another bone.
fn taken(influence: &Influence, from: u8, soft: u8, weight: u8) -> Option<Influence> {
    let mut now = *influence;
    let place = (0..4).find(|place| now.bones[*place] == from && now.weights[*place] > weight)?;
    let empty = (0..4).find(|place| now.weights[*place] == 0)?;
    now.weights[place] -= weight;
    (now.bones[empty], now.weights[empty]) = (soft, weight);
    Some(now)
}

/// Gives a soft part its bones, and its vertices their weights for them. `None` if the model has too many bones for it.
fn give(
    mesh: &TriMesh,
    rig: &Rig,
    owners: &[Option<Role>],
    field: &Field,
    bones: &mut Vec<Bone>,
    influences: &mut [Influence],
) -> Option<Vec<u8>> {
    // Only what the model came with. Soft bones of other parts are no place to hang on.
    let is_ours = |bone: u8| {
        let bone = rig.bones.get(usize::from(bone));
        bone.and_then(|bone| owners[bone.joint as usize]).is_some_and(|owner| field.owners.contains(&owner))
    };
    // How much of its weight each vertex would give, how much that is of all it has, and which of its bones has the most.
    let wanted = |place: Vec3, influence: &Influence| {
        let own = influence.bones.iter().zip(influence.weights).filter(|(bone, weight)| *weight > 0 && is_ours(**bone));
        let (sum, most) = own.fold((0.0, (0u8, 0u8)), |(sum, most), (bone, weight)| {
            (sum + f32::from(weight), if weight > most.1 { (*bone, weight) } else { most })
        });
        let share = if sum > 0.0 { field.at(place) * MOST } else { 0.0 };
        (share, sum, most)
    };
    // A vertex without a place for one more bone can't give way, and those round it do so the less, the nearer they are.
    let stiff = mesh.positions.iter().zip(influences.iter()).filter(|(place, influence)| {
        let (share, sum, _) = wanted(**place, influence);
        share * sum >= 1.0 && influence.weights.iter().all(|weight| *weight > 0)
    });
    let near = Near::of(stiff.map(|(place, _)| *place), field.reach());
    let mut numbers: BTreeMap<u8, u8> = BTreeMap::new();
    for (place, influence) in mesh.positions.iter().zip(influences) {
        let (share, sum, (from, most)) = wanted(*place, influence);
        let share = share.min(near.as_ref().map_or(1.0, |near| near.at(*place)) * MOST);
        // The bone it is taken from keeps some, so that its box stays the same, by which a ragdoll goes.
        let weight = (share * sum).round().min(f32::from(most) - 1.0) as u8;
        if weight == 0 || influence.weights.iter().all(|weight| *weight > 0) {
            continue;
        }
        let soft = match numbers.get(&from) {
            Some(soft) => *soft,
            None => {
                let soft = u8::try_from(bones.len()).ok().filter(|_| bones.len() < MAX_BONES)?;
                bones.push(Bone { low: Vec3::ONE, high: Vec3::ZERO, ..rig.bones[usize::from(from)] });
                numbers.insert(from, soft);
                soft
            }
        };
        if let Some(now) = taken(influence, from, soft, weight) {
            *influence = now;
        }
    }
    Some(numbers.into_values().collect())
}

/// How far it is to the nearest of some places, on a grid. As a share: 0 there, 1 from half a reach on.
struct Near {
    low: Vec3,
    cell: f32,
    size: IVec3,
    far: Vec<f32>,
}

impl Near {
    fn of(places: impl Iterator<Item = Vec3>, reach: f32) -> Option<Self> {
        let places: Vec<Vec3> = places.collect();
        let cell = reach / 12.0;
        if places.is_empty() || cell <= 0.0 {
            return None;
        }
        let (low, high) = places.iter().fold((Vec3::MAX, Vec3::MIN), |(low, high), place| (low.min(*place), high.max(*place)));
        let (low, high) = (low - reach * 0.5, high + reach * 0.5);
        // A limb is some reaches long, so this many are plenty. A larger one is coarser.
        let cell = cell.max((high - low).max_element() / 96.0);
        let size = ((high - low) / cell).ceil().as_ivec3() + 2;
        let mut near = Self { low, cell, size, far: vec![f32::MAX; (size.x * size.y * size.z) as usize] };
        for place in places {
            let at = ((place - low) / cell).round().as_ivec3();
            let at = near.index(at.clamp(IVec3::ZERO, size - 1));
            near.far[at] = 0.0;
        }
        // Along each axis there and back, and across, until nothing gets nearer.
        let steps: Vec<(IVec3, f32)> = (0..27)
            .map(|step| IVec3::new(step % 3 - 1, step / 3 % 3 - 1, step / 9 - 1))
            .filter(|step| step.z < 0 || (step.z == 0 && (step.y < 0 || (step.y == 0 && step.x < 0))))
            .map(|step| (step, step.as_vec3().length() * cell))
            .collect();
        for back in [false, true, false, true] {
            let count = near.far.len() as i32;
            for number in 0..count {
                let number = if back { count - 1 - number } else { number };
                let at = IVec3::new(number % size.x, number / size.x % size.y, number / (size.x * size.y));
                for (step, long) in &steps {
                    let other = if back { at - *step } else { at + *step };
                    if other.cmpge(IVec3::ZERO).all() && other.cmplt(size).all() {
                        let far = near.far[near.index(other)] + long;
                        near.far[number as usize] = near.far[number as usize].min(far);
                    }
                }
            }
        }
        near.far.iter_mut().for_each(|far| *far = (*far / (reach * 0.5)).min(1.0));
        Some(near)
    }

    fn index(&self, at: IVec3) -> usize {
        (at.x + self.size.x * (at.y + self.size.y * at.z)) as usize
    }

    fn at(&self, place: Vec3) -> f32 {
        let at = (place - self.low) / self.cell;
        if at.cmplt(Vec3::ZERO).any() || at.cmpge((self.size - 1).as_vec3()).any() {
            return 1.0;
        }
        let (first, share) = (at.floor().as_ivec3(), at - at.floor());
        let mut sum = 0.0;
        for corner in 0..8 {
            let step = IVec3::new(corner & 1, corner >> 1 & 1, corner >> 2);
            let weight = Vec3::select(step.cmpeq(IVec3::ONE), share, 1.0 - share);
            sum += self.far[self.index(first + step)] * weight.element_product();
        }
        sum
    }
}
