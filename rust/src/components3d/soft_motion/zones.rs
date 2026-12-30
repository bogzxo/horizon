//! Tells which zones of a body the bones of a model go through, when it is cooked. Clothes say what they cover by zones.
//!
//! It goes by the joints and not by the mesh, so every body with a skeleton that is known has the same zones.

use glam::Vec3;
use horizon_motion::{Role, Side};

use super::chains::is_loose;
use crate::components3d::Anatomy;
use crate::render3d::nanite::mesh3d::TriMesh;
use crate::render3d::nanite::mesh3d::rig::{BandLayout, BodyRegion, BodyZone, BoneZones, Rig};
use crate::rig3d::RigFile;

const BAND_WIDTH: f32 = 0.04;

/// Of the way from the hips to the shoulders, in eighths from below.
const TRUNK: [(BodyRegion, u8); 8] = [
    (BodyRegion::Hips, 3),
    (BodyRegion::Belly, 0),
    (BodyRegion::Belly, 0),
    (BodyRegion::Belly, 1),
    (BodyRegion::Chest, 0),
    (BodyRegion::Chest, 0),
    (BodyRegion::Chest, 1),
    (BodyRegion::Chest, 1),
];

/// Does nothing to a mesh that isn't somebody on two legs.
pub(super) fn mark(mesh: &mut TriMesh, file: &RigFile) {
    let Some(rig) = mesh.rig.clone().filter(|rig| !rig.bones.is_empty() && rig.zones.is_empty()) else { return };
    let Some(zones) = zones(&rig, &Anatomy::with(&rig, file)) else { return };
    let mut marked = (*rig).clone();
    marked.zones = zones;
    if marked.is_sound() {
        mesh.rig = Some(marked.into());
    }
}

/// By bone.
fn zones(rig: &Rig, anatomy: &Anatomy) -> Option<Vec<BoneZones>> {
    if anatomy.four_legs {
        return None;
    }
    let rest = rig.joints_of(&rig.rest());
    let place = |role: Role| anatomy.joint(role).map(|joint| Vec3::from(rest[joint].translation));
    let hips = place(Role::Hips)?;
    let shoulders = [Side::Left, Side::Right].map(|side| place(Role::UpperArm(side)));
    let trunk = Vec3::Y * ((shoulders[0]?.y + shoulders[1]?.y) * 0.5 - hips.y);
    if trunk.y <= 0.0 {
        return None;
    }
    let whole = |region: BodyRegion, side: Side| {
        BoneZones { zones: vec![BodyZone::new(region, side == Side::Left, 0)], ..Default::default() }
    };
    let limb = |region: BodyRegion, side: Side, [from, to]: [Role; 2]| {
        let (from, to) = (place(from)?, place(to)?);
        let band = |band| BodyZone::new(region, side == Side::Left, band);
        let way = to - from;
        let layout = if matches!(region, BodyRegion::Forearms | BodyRegion::Calves) {
            BandLayout::Cuff { fraction: (BAND_WIDTH / way.length()).min(0.24) }
        } else {
            BandLayout::Even
        };
        Some(BoneZones { from, way, zones: (0..region.bands()).map(band).collect(), layout })
    };
    let of = |role: Role| match role {
        // In front of the joint and behind it.
        Role::Hips => {
            let zones = [BodyRegion::Hips, BodyRegion::Buttocks].into_iter()
                .flat_map(|region| (0..region.bands()).map(move |band| BodyZone::new(region, true, band))).collect();
            Some(BoneZones {
                from: hips + anatomy.front * trunk.y * 0.5,
                way: -anatomy.front * trunk.y,
                zones,
                layout: BandLayout::Hip { step: Vec3::Y * BAND_WIDTH },
            })
        }
        Role::Spine(_) | Role::Clavicle(_) => {
            let zones = TRUNK.map(|(region, band)| BodyZone::new(region, true, band)).to_vec();
            Some(BoneZones { from: hips, way: trunk, zones, ..Default::default() })
        }
        Role::Neck(_) => Some(whole(BodyRegion::Neck, Side::Left)),
        Role::Head => Some(whole(BodyRegion::Head, Side::Left)),
        Role::UpperArm(side) => limb(BodyRegion::UpperArms, side, [role, Role::LowerArm(side)]),
        Role::LowerArm(side) => limb(BodyRegion::Forearms, side, [role, Role::Hand(side)]),
        Role::Hand(side) | Role::Finger(side, ..) => Some(whole(BodyRegion::Hands, side)),
        Role::UpperLeg(side) => limb(BodyRegion::Thighs, side, [role, Role::LowerLeg(side)]),
        Role::LowerLeg(side) => limb(BodyRegion::Calves, side, [role, Role::Foot(side)]),
        Role::Foot(side) | Role::Toes(side) => Some(whole(BodyRegion::Feet, side)),
    };
    let known: std::collections::BTreeMap<usize, Role> =
        anatomy.mapping.body.joints.iter().map(|(role, joint)| (*joint as usize, *role)).collect();
    // What a joint is part of, or the nearest one of the body above it. Hair and skirts are no part of a body.
    let mut roles: Vec<Option<Role>> = Vec::with_capacity(rig.joints.len());
    for (at, joint) in rig.joints.iter().enumerate() {
        let above = joint.parent.and_then(|parent| roles[parent as usize]).filter(|_| !is_loose(&joint.name));
        roles.push(known.get(&at).copied().or(above));
    }
    let bones = rig.bones.iter().map(|bone| {
        let mut own = roles[bone.joint as usize].and_then(of).unwrap_or_default();
        // The mesh of a model can be in other units than its joints, or turned.
        let into_mesh = (rest[bone.joint as usize] * bone.bind).inverse();
        (own.from, own.way) = (into_mesh.transform_point3(own.from), into_mesh.transform_vector3(own.way));
        if let BandLayout::Hip { step } = &mut own.layout {
            *step = into_mesh.transform_vector3(*step);
        }
        own
    });
    Some(bones.collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::components3d::somebody_for_tests;
    use crate::render3d::nanite::mesh3d::rig::{BodyZones, Influence};

    #[test]
    fn a_body_has_its_zones_where_its_joints_are() {
        let mut mesh = TriMesh { rig: Some(somebody_for_tests()), ..Default::default() };
        mark(&mut mesh, &RigFile::default());
        let rig = mesh.rig.unwrap();
        assert_eq!(rig.zones.len(), rig.bones.len());
        let anatomy = Anatomy::of(&rig);
        let rest = rig.joints_of(&rig.rest());
        let zone = |role: Role, off: Vec3| {
            let joint = anatomy.joint(role).unwrap();
            let bone = rig.bones.iter().position(|bone| bone.joint as usize == joint).unwrap();
            rig.zone_of(Influence::stiff(bone as u8), Vec3::from(rest[joint].translation) + off).unwrap()
        };
        let tall = Vec3::from(rest[anatomy.joint(Role::Head).unwrap()].translation).y;
        assert_eq!(zone(Role::Head, Vec3::ZERO).region(), BodyRegion::Head);
        assert_eq!(zone(Role::Hips, anatomy.front * 0.05 * tall).region(), BodyRegion::Hips);
        assert_eq!(zone(Role::Hips, anatomy.front * -0.05 * tall).region(), BodyRegion::Buttocks);
        for side in [Side::Left, Side::Right] {
            let is_left = side == Side::Left;
            for (role, region) in [
                (Role::UpperArm(side), BodyRegion::UpperArms),
                (Role::LowerArm(side), BodyRegion::Forearms),
                (Role::UpperLeg(side), BodyRegion::Thighs),
                (Role::LowerLeg(side), BodyRegion::Calves),
                (Role::Foot(side), BodyRegion::Feet),
            ] {
                assert_eq!(zone(role, Vec3::ZERO), BodyZone::new(region, is_left, 0), "{role:?}");
            }
            // The last two bands are measured from the ankle.
            let shin = [Role::LowerLeg(side), Role::Foot(side)].map(|role| Vec3::from(rest[anatomy.joint(role).unwrap()].translation));
            let down = (shin[1] - shin[0]).normalize();
            for band in [2, 3] {
                let offset = shin[1] - shin[0] - down * (f32::from(3 - band) + 0.5) * BAND_WIDTH;
                assert_eq!(zone(Role::LowerLeg(side), offset), BodyZone::new(BodyRegion::Calves, is_left, band));
            }
        }
        let used = rig.zones.iter().flat_map(|bone| &bone.zones).fold(BodyZones::NONE, |all, zone| all.with(*zone));
        assert!(BodyZones::named("torso").unwrap().are_in(used));
    }
}
