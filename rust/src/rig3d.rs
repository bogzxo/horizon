//! What somebody changed about the rig of a model by hand. It stands in a file beside the model, `giant.glb` has
//! `giant.rig.hor`:
//!
//! ```text
//! let rig = {
//!     skeleton_hash: "9c41e07ab2d3f658",
//!     bones: {
//!         left_lower_arm: "arm_joint_L_2",
//!     },
//!     ragdoll: {
//!         colliders: {
//!             head: { radius: 0.21 },
//!             left_lower_leg: { radius: 0.09, height: 0.52 },
//!         },
//!         limits: {
//!             head: { swing: 40deg },
//!             left_lower_leg: { min: -3deg, max: 140deg },
//!         },
//!     },
//! };
//! ```
//!
//! It only has what is different from what the engine finds by itself, so a model that needs nothing has no file. The keys are
//! the humanoid bones of [`Role::id`]. For a bone that is none of them, such as a tail, it is the name of the bone.
//!
//! `radius` and `height` are metres of the model as its own file has it, and the height is that of the whole capsule with both
//! caps. Without a height the caps go further out when the radius grows, and the middle of the capsule stays as long as it is.
//! A knee or an elbow bends from `min` to `max`. Everything else swings by `swing` to the front and to the back, and as much
//! more or less to the sides as it did before.
//!
//! [`RigEdit`] changes such a file step by step, with undo. The [`Anatomy`] of a model is made with it, so clips, IK and
//! ragdolls all go by it.

use std::collections::BTreeMap;

use horizon_hidl::{HidlDocument, Item, Unit, Value};
use horizon_motion::{ByHand, Role};
use serde::{Deserialize, Serialize};

use crate::components3d::Anatomy;
use crate::physics3d::Bend3D;
#[cfg(not(target_arch = "wasm32"))]
use crate::render3d::nanite::mesh3d::import::ImportFiles;
use crate::render3d::nanite::mesh3d::import::ImportedModel;
use crate::render3d::nanite::mesh3d::rig::Rig;

mod edit;

pub use edit::{RigEdit, RigEditError};

/// Goes up when models with a file are made differently from it, so that they are cooked anew.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) const RIGGED: u32 = 2;
/// What the declaration in the file is called.
const NAME: &str = "rig";
const MOST_BYTES: usize = 1 << 20;
/// Metres. Nobody has a capsule that is larger, and an endless one would stop the physics.
const LARGEST: f32 = 1000.0;
/// Degrees by which a joint can be let go at most.
const WIDEST: f32 = 170.0;

/// How a collider of a ragdoll differs from the one that fits the skin, in metres.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct ColliderEdit {
    pub radius: Option<f32>,
    /// With both caps.
    pub height: Option<f32>,
}

/// How far a joint of a ragdoll bends, in degrees.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct LimitEdit {
    /// For a knee or an elbow.
    pub min: Option<f32>,
    pub max: Option<f32>,
    /// For all others.
    pub swing: Option<f32>,
}

/// The file beside a model.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct RigFile {
    /// See [`skeleton_hash`]. Empty if nobody has written it down.
    pub skeleton_hash: String,
    /// The humanoid bones that somebody mapped, by the names of the bones in the model. One that is empty has none.
    pub bones: ByHand,
    /// By the humanoid bone or the name of the bone.
    pub colliders: BTreeMap<String, ColliderEdit>,
    pub limits: BTreeMap<String, LimitEdit>,
}

/// Where the file of a model lies, or would.
pub fn file_of(model: &str) -> String {
    let (folder, file) = model.rsplit_once('/').map_or(("", model), |(folder, file)| (folder, file));
    let stem = file.rsplit_once('.').map_or(file, |(stem, _)| stem);
    if folder.is_empty() { format!("{stem}.rig.hor") } else { format!("{folder}/{stem}.rig.hor") }
}

/// The same for two models with bones of the same names, whatever their size, their mesh and the order of the bones. Those of a
/// file without a skin are the ones that its clips move.
pub fn skeleton_hash(model: &ImportedModel) -> String {
    let skinned = || model.skins.iter().flat_map(|skin| skin.joints.iter().map(|(joint, _)| *joint));
    let moved = || model.clips.iter().flat_map(|clip| clip.tracks.iter().map(|(joint, _)| *joint as usize));
    let mut joints: Vec<usize> = if model.skins.is_empty() { moved().collect() } else { skinned().collect() };
    joints.sort_unstable();
    joints.dedup();
    let mut names: Vec<&str> = joints.iter().filter_map(|joint| Some(model.nodes.get(*joint)?.name.as_str())).collect();
    names.sort_unstable();
    let mut hash = blake3::Hasher::new();
    for name in names {
        hash.update(name.as_bytes());
        hash.update(&[0xff]);
    }
    hash.finalize().to_hex()[..16].to_string()
}

/// Reads the file at `path`, which may be missing.
///
/// # Errors
/// What is wrong with it.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn read_beside(path: &str, files: &dyn ImportFiles) -> Result<RigFile, String> {
    match files.read(path) {
        Ok(bytes) => RigFile::read(std::str::from_utf8(&bytes).map_err(|_| "not a text file".to_string())?),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(RigFile::default()),
        Err(error) => Err(format!("it can't be read: {error}")),
    }
}

impl RigFile {
    /// # Errors
    /// A sentence that says what is wrong and where, for whoever wrote the file.
    pub fn read(text: &str) -> Result<Self, String> {
        if text.len() > MOST_BYTES {
            return Err("exceeds 1 MB".into());
        }
        let declared = horizon_hidl::read_declarations(NAME, text).map_err(|e| format!("line {}: {}", e.line, e.message))?;
        let all = match &declared[..] {
            [(name, Value::Object(all))] if name == NAME => all,
            _ => return Err(format!("expected let {NAME} = {{ … }};")),
        };
        only(all, &["skeleton_hash", "bones", "ragdoll"], NAME)?;
        let mut file = Self::default();
        if let Some(hash) = find(all, "skeleton_hash") {
            file.skeleton_hash = text_of(hash, "skeleton_hash")?;
        }
        for (key, value) in part(all, "bones", NAME)? {
            let role = Role::of_id(key).ok_or_else(|| format!("bones: unknown humanoid bone {key}"))?;
            let name = text_of(value, key)?;
            if let Some((other, _)) = file.bones.iter().find(|(_, other)| !name.is_empty() && **other == name) {
                return Err(format!("bones: {name} is assigned to both {} and {key}", other.id()));
            }
            file.bones.insert(role, name);
        }
        let ragdoll = part(all, "ragdoll", NAME)?;
        only(ragdoll, &["colliders", "limits"], "ragdoll")?;
        for (key, value) in part(ragdoll, "colliders", "ragdoll")? {
            let what = format!("colliders: {key}");
            let fields = fields(value, &what)?;
            only(fields, &["radius", "height"], &what)?;
            let metres = |name: &str| match find(fields, name) {
                None => Ok(None),
                Some(Value::Number(size)) if *size > 0.0 && *size as f32 <= LARGEST => Ok(Some(*size as f32)),
                Some(_) => Err(format!("{what}: {name} must be a number of meters greater than 0, for example {name}: 0.21")),
            };
            file.colliders.insert(key.clone(), ColliderEdit { radius: metres("radius")?, height: metres("height")? });
        }
        for (key, value) in part(ragdoll, "limits", "ragdoll")? {
            let what = format!("limits: {key}");
            let fields = fields(value, &what)?;
            only(fields, &["min", "max", "swing"], &what)?;
            let angle = |name: &str, least: f32| match find(fields, name) {
                None => Ok(None),
                Some(Value::Measure(angle, Unit::Degrees)) if (least..=WIDEST).contains(&(*angle as f32)) => Ok(Some(*angle as f32)),
                Some(Value::Measure(_, Unit::Degrees)) => Err(format!("{what}: {name} must be from {least}deg to {WIDEST}deg")),
                Some(_) => Err(format!("{what}: {name} must be an angle with a unit, for example {name}: 40deg")),
            };
            let limit = LimitEdit { min: angle("min", -WIDEST)?, max: angle("max", -WIDEST)?, swing: angle("swing", 1.0)? };
            if limit.min.zip(limit.max).is_some_and(|(min, max)| min >= max) {
                return Err(format!("{what}: min must be less than max"));
            }
            if limit.swing.is_some() && (limit.min.is_some() || limit.max.is_some()) {
                return Err(format!("{what}: a joint has either min and max, or swing"));
            }
            file.limits.insert(key.clone(), limit);
        }
        Ok(file)
    }

    /// The text of the file. Whatever nobody changed isn't in it.
    pub fn write(&self) -> Result<String, String> {
        // 0.21 and not 0.20999999344348907.
        let digits = |number: f32| number.to_string().parse().unwrap_or(f64::from(number));
        let text = |text: &str| Value::String(text.into());
        let mut all = vec![];
        if !self.skeleton_hash.is_empty() {
            all.push(("skeleton_hash".to_string(), text(&self.skeleton_hash)));
        }
        if !self.bones.is_empty() {
            all.push(("bones".into(), Value::Object(self.bones.iter().map(|(role, name)| (role.id(), text(name))).collect())));
        }
        let some = |fields: Vec<(&str, Option<Value>)>| {
            Value::Object(fields.into_iter().filter_map(|(name, value)| Some((name.to_string(), value?))).collect())
        };
        let metres = |size: Option<f32>| size.map(|size| Value::Number(digits(size)));
        let degrees = |angle: Option<f32>| angle.map(|angle| Value::Measure(digits(angle), Unit::Degrees));
        let colliders = self.colliders.iter().map(|(key, edit)| {
            (key.clone(), some(vec![("radius", metres(edit.radius)), ("height", metres(edit.height))]))
        });
        let limits = self.limits.iter().map(|(key, edit)| {
            (key.clone(), some(vec![("min", degrees(edit.min)), ("max", degrees(edit.max)), ("swing", degrees(edit.swing))]))
        });
        let ragdoll = [("colliders", colliders.collect::<Vec<_>>()), ("limits", limits.collect())];
        let ragdoll = ragdoll.into_iter().filter(|(_, edits)| !edits.is_empty());
        let ragdoll: Vec<_> = ragdoll.map(|(name, edits)| (name.to_string(), Value::Object(edits))).collect();
        if !ragdoll.is_empty() {
            all.push(("ragdoll".into(), Value::Object(ragdoll)));
        }
        HidlDocument::new().declare(NAME, Item::Value(Value::Object(all)), None).write().map_err(|error| error.message)
    }

    /// Whether it says nothing, so that nobody needs the file.
    pub fn is_empty(&self) -> bool {
        self.bones.is_empty() && self.colliders.is_empty() && self.limits.is_empty()
    }

    /// What it says that the model has nothing for, as sentences for whoever made it.
    pub fn check(&self, rig: &Rig, anatomy: &Anatomy) -> Vec<String> {
        let mut said = vec![];
        for (role, name) in self.bones.iter().filter(|(_, name)| !name.is_empty()) {
            if !rig.joints.iter().any(|joint| joint.name == *name) {
                said.push(format!("bones: {} is assigned to {name}, which doesn't exist in the model.", role.id()));
            }
        }
        let shapes = crate::components3d::ragdoll_shapes(rig, anatomy);
        let colliders = self.colliders.keys().map(|key| ("colliders", key));
        for (what, key) in colliders.chain(self.limits.keys().map(|key| ("limits", key))) {
            let Some(joint) = joint_of(key, rig, anatomy) else {
                said.push(format!("{what}: the model has no bone {key}."));
                continue;
            };
            let Some(shape) = shapes.iter().find(|shape| shape.joint == joint) else {
                said.push(format!("{what}: {key} has no collider. It moves with its parent bone."));
                continue;
            };
            let Some(limit) = self.limits.get(key).filter(|_| what == "limits") else { continue };
            match (shape.limit, limit.swing.is_some()) {
                (None, _) => said.push(format!("limits: {key} is the root of the ragdoll and has no joint.")),
                (Some(Bend3D::Hinge { .. }), true) => {
                    said.push(format!("limits: {key} is a hinge. Use min and max, not swing."));
                }
                (Some(Bend3D::Ball { .. }), false) => {
                    said.push(format!("limits: {key} is a ball joint. Use swing, not min and max."));
                }
                _ => {}
            }
        }
        said
    }
}

/// The joint that a key of the file means. A humanoid bone counts before a bone that only has that name.
pub(crate) fn joint_of(key: &str, rig: &Rig, anatomy: &Anatomy) -> Option<u32> {
    let known = Role::of_id(key).and_then(|role| anatomy.joint(role));
    let named = || rig.joints.iter().position(|joint| joint.name == key);
    known.or_else(named).map(|joint| joint as u32)
}

/// How the file calls a joint. `None` if it can't tell it from another one.
fn key_of(joint: u32, rig: &Rig, anatomy: &Anatomy) -> Option<String> {
    let role = anatomy.mapping.role_of(joint as usize);
    let key = role.map_or_else(|| rig.joints[joint as usize].name.clone(), |role| role.id());
    (joint_of(&key, rig, anatomy) == Some(joint)).then_some(key)
}

pub(crate) fn fields<'a>(value: &'a Value, what: &str) -> Result<&'a [(String, Value)], String> {
    match value {
        Value::Object(fields) => Ok(fields),
        _ => Err(format!("{what} must be in braces")),
    }
}

pub(crate) fn find<'a>(fields: &'a [(String, Value)], name: &str) -> Option<&'a Value> {
    fields.iter().find(|(key, _)| key == name).map(|(_, value)| value)
}

/// The fields of an object in another one. Without it there are none.
fn part<'a>(all: &'a [(String, Value)], name: &str, what: &str) -> Result<&'a [(String, Value)], String> {
    find(all, name).map_or(Ok(&[]), |value| fields(value, &format!("{what}: {name}")))
}

pub(crate) fn text_of(value: &Value, what: &str) -> Result<String, String> {
    match value {
        Value::String(text) => Ok(text.clone()),
        _ => Err(format!("{what} must be text in quotes")),
    }
}

pub(crate) fn only(fields: &[(String, Value)], known: &[&str], what: &str) -> Result<(), String> {
    match fields.iter().find(|(key, _)| !known.contains(&key.as_str())) {
        Some((key, _)) => Err(format!("{what}: unknown field {key}. Available: {}", known.join(", "))),
        None => Ok(()),
    }
}

#[cfg(test)]
mod tests;
