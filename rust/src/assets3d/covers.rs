//! Which parts of a body a garment covers, for `covers` of its file.

use std::collections::HashMap;

use glam::Vec3;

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

/// Both as they were made. Only a garment that was made for this body, in the same pose, says what it covers.
pub(super) fn covered(body: &TriMesh, clothes: &TriMesh) -> Result<BodyZones, &'static str> {
    let (Some(rig), Some(own)) = (&body.rig, &clothes.rig) else { return Err("both models need bones") };
    if rig.zones.is_empty() {
        return Err("the body has no known skeleton");
    }
    let (there, here) = (places(rig), places(own));
    let size = body.bounds().map_or(0.0, |(low, high)| (high - low).max_element());
    let mut apart = here.iter().filter_map(|(name, place)| Some(there.get(name)?.distance(*place))).peekable();
    if apart.peek().is_none() {
        return Err("the models have no bone with the same name");
    }
    if apart.any(|apart| apart > size * APART) {
        return Err("the garment was made for another body or in another pose");
    }
    Ok(Cover::of(&[clothes]).map_or(BodyZones::NONE, |cover| cover.zones(body)))
}

#[cfg(test)]
mod tests {
    use glam::Affine3A;

    use super::*;
    use crate::render3d::nanite::mesh3d::rig::{Bone, BoneZones, Joint, Placement};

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
        assert_eq!(covered(&body, &model("Ada:hand", 1.01)), Ok(BodyZones::NONE));
        for (garment, why) in [(model("hand", 1.1), "another body"), (model("paw", 1.0), "no bone"), (TriMesh::default(), "need bones")] {
            assert!(covered(&body, &garment).unwrap_err().contains(why));
        }
    }
}
