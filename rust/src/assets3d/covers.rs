//! Which parts of a body a garment covers, for `covers` of its file.

use std::collections::HashMap;

use glam::Vec3;
use rayon::prelude::*;

use super::{AssetPath, CoverProgress};
use crate::components3d::GarmentCoverage;
use crate::render3d::nanite::cover::Cover;
use crate::render3d::nanite::mesh3d::TriMesh;
use crate::render3d::nanite::mesh3d::rig::{BodyZones, Rig};

/// How far apart a bone may be in the two models, as a part of the size of the body.
const APART: f32 = 0.02;

/// Where each bone is as its model was made. Some programs write the name of the figure before that of the bone.
fn places(rig: &Rig) -> HashMap<&str, Vec3> {
    let name = |joint: u32| rig.joints.get(joint as usize).map(|joint| joint.name.rsplit(':').next().unwrap_or_default());
    rig.bones.iter().filter_map(|bone| Some((name(bone.joint)?, Vec3::from(bone.bind.inverse().translation)))).collect()
}

/// Measures the body and each lower garment independently at rest.
pub(super) fn covered(
    body: &TriMesh, clothes: &TriMesh, under: &[(AssetPath, &TriMesh)], progress: &CoverProgress,
) -> Result<GarmentCoverage, &'static str> {
    if progress.is_cancelled() {
        return Ok(GarmentCoverage::default());
    }
    let Some(rig) = &body.rig else { return Err("both models need bones") };
    if rig.zones.is_empty() {
        return Err("the body has no known skeleton");
    }
    let there = places(rig);
    let size = body.bounds().map_or(0.0, |(low, high)| (high - low).max_element());
    let Some(own) = &clothes.rig else { return Err("both models need bones") };
    check_fit(own, &there, size)?;
    let cover = Cover::of(&[clothes]);
    let bounds = clothes.bounds();
    let zones = |mesh: &TriMesh| {
        cover.as_ref().filter(|_| overlaps(bounds, mesh.bounds()))
            .and_then(|cover| cover.zones_until(mesh, || progress.is_cancelled())).unwrap_or_default()
    };
    let skin = || {
        let found = zones(body);
        progress.advance(1);
        found
    };
    if under.is_empty() {
        return Ok(GarmentCoverage { skin: skin(), ..Default::default() });
    }
    let (skin, garments) = rayon::join(skin, || {
        under.par_iter().map(|(model, mesh)| {
            let comparable = mesh.rig.as_ref().is_some_and(|rig| !rig.zones.is_empty() && check_fit(rig, &there, size).is_ok());
            // A lower model made for another skeleton has no coverage we can use.
            let hidden = if comparable { zones(mesh) } else { BodyZones::NONE };
            progress.advance(1);
            (model.clone(), hidden)
        }).collect()
    });
    Ok(GarmentCoverage { skin, garments })
}

fn overlaps(a: Option<(Vec3, Vec3)>, b: Option<(Vec3, Vec3)>) -> bool {
    let (Some((a_low, a_high)), Some((b_low, b_high))) = (a, b) else { return false };
    a_low.cmple(b_high).all() && b_low.cmple(a_high).all()
}

fn check_fit(rig: &Rig, there: &HashMap<&str, Vec3>, size: f32) -> Result<(), &'static str> {
    let here = places(rig);
    let mut apart = here.iter().filter_map(|(name, place)| Some(there.get(name)?.distance(*place))).peekable();
    if apart.peek().is_none() {
        return Err("the models have no bone with the same name");
    }
    if apart.any(|apart| apart > size * APART) {
        return Err("the garment was made for another body or in another pose");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use glam::Affine3A;

    use super::*;
    use crate::render3d::nanite::mesh3d::primitives;
    use crate::render3d::nanite::mesh3d::rig::{BodyRegion, BodyZone, Bone, BoneZones, Influence, Joint, Placement};

    fn model(joint: &str, high: f32) -> TriMesh {
        let rig = Rig {
            joints: vec![Joint { name: joint.into(), parent: None, rest: Placement::IDENTITY }],
            bones: vec![Bone { joint: 0, bind: Affine3A::from_translation(Vec3::Y * -high), low: Vec3::ZERO, high: Vec3::ZERO }],
            zones: vec![BoneZones::default()],
            ..Rig::default()
        };
        let positions = vec![Vec3::ZERO, Vec3::new(1.0, 0.0, 0.0), Vec3::new(0.0, 2.0, 0.0)];
        TriMesh { positions, rig: Some(rig.into()), ..TriMesh::default() }
    }

    #[test]
    fn only_a_garment_for_this_body_and_pose_is_asked() {
        let body = model("hand", 1.0);
        let progress = CoverProgress::default();
        assert_eq!(covered(&body, &model("Ada:hand", 1.01), &[], &progress), Ok(GarmentCoverage::default()));
        for (garment, why) in [(model("hand", 1.1), "another body"), (model("paw", 1.0), "no bone"), (TriMesh::default(), "need bones")] {
            assert!(covered(&body, &garment, &[], &progress).unwrap_err().contains(why));
        }
    }

    #[test]
    fn a_protruding_lower_layer_keeps_its_own_coverage() {
        let mut skin = model("hip", 0.0);
        let zone = BodyZone::new(BodyRegion::Buttocks, true, 3);
        std::sync::Arc::make_mut(skin.rig.as_mut().unwrap()).zones[0].zones = vec![zone];
        skin.positions = vec![Vec3::new(-0.10, -0.10, 0.0), Vec3::new(0.10, -0.10, 0.0), Vec3::new(-0.10, 0.10, 0.0)];
        skin.indices = vec![[0, 1, 2]];
        skin.influences = vec![Influence::stiff(0); 3];
        let mut pants = primitives::cuboid(Vec3::splat(0.60));
        pants.rig = skin.rig.clone();
        let mut one_piece = skin.clone();
        one_piece.positions.iter_mut().for_each(|place| place.z = 0.40);
        one_piece.positions[0].z = 0.25;
        let model = AssetPath::new("clothes/one-piece.glb");
        let progress = CoverProgress::default();
        let found = covered(&skin, &pants, &[(model.clone(), &one_piece)], &progress).unwrap();
        assert!(found.skin.has(zone));
        assert_eq!(found.garments.get(&model), Some(&BodyZones::NONE));
        assert_eq!(progress.completed(), 2);
        progress.cancel();
        assert!(covered(&skin, &pants, &[], &progress).unwrap().skin.is_empty());
    }
}
