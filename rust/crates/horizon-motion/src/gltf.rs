//! glTF. The reader is that of models, and this only finds out how the figure stands.

use std::collections::HashMap;

use glam::{Affine3A, Quat};
use horizon_mesh3d::import::{ImportFiles, ImportedModel, import_motion};
use horizon_mesh3d::rig::{Joint, Placement, Rig, turn_of};

use crate::{ByHand, Motion, MotionError, at_rest};

/// Radians by which a joint at rest may differ from the skin before the skin is believed.
const DIFFERS: f32 = 0.05;

pub fn read(name: &str, bytes: &[u8], files: &dyn ImportFiles, by_hand: &ByHand) -> Result<Motion, MotionError> {
    Ok(of_model(import_motion(name, bytes, files)?, by_hand))
}

/// The skeleton of a model that was read already.
pub fn of_model(mut model: ImportedModel, by_hand: &ByHand) -> Motion {
    crate::hang_together(&mut model, by_hand);
    let joint = |node: &horizon_mesh3d::import::ImportedNode| Joint {
        name: node.name.clone(),
        parent: node.parent.map(|parent| parent as u32),
        rest: Placement::of(&node.transform),
    };
    let joints: Vec<Joint> = model.nodes.iter().map(joint).collect();
    let rest = at_rest(&joints);
    let stance = by_skin(&model, &joints, &rest).unwrap_or(rest);
    let has_mesh = model.nodes.iter().any(|node| node.mesh.is_some());
    let rig = Rig { joints, bones: vec![], clips: model.clips, beside: Default::default() };
    Motion { rig, stance, has_mesh, warnings: model.warnings }
}

/// Where the joints were when the skin was put on them, if they rest elsewhere. The space of a skin is that of its mesh, which
/// may be turned or in other units, so the topmost joint says how it lies in the model.
fn by_skin(model: &ImportedModel, joints: &[Joint], rest: &[Affine3A]) -> Option<Vec<Affine3A>> {
    let skin = model.skins.iter().max_by_key(|skin| skin.joints.len())?;
    let there = |place: &Affine3A| place.matrix3.determinant().abs() > 1.0e-12;
    let bound: HashMap<usize, Affine3A> =
        skin.joints.iter().filter(|(_, bind)| there(bind)).map(|(joint, bind)| (*joint, bind.inverse())).collect();
    let top = bound.keys().copied().min()?;
    if !there(&rest[top]) {
        return None;
    }
    let lies = rest[top] * bound[&top].inverse();
    let mut stance: Vec<Affine3A> = Vec::with_capacity(joints.len());
    for (at, joint) in joints.iter().enumerate() {
        let above = joint.parent.map_or(Affine3A::IDENTITY, |parent| stance[parent as usize]);
        stance.push(bound.get(&at).map_or(above * joint.rest.matrix(), |bound| lies * *bound));
    }
    let apart = |at: usize| turn_of(&stance[at]).angle_between(turn_of(&rest[at]));
    let differs = bound.keys().any(|at| apart(*at) > DIFFERS);
    (differs && stance.iter().all(|place| place.is_finite() && turn_of(place) != Quat::from_xyzw(0.0, 0.0, 0.0, 0.0)))
        .then_some(stance)
}
