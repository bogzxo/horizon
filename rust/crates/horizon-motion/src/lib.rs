//! Clips from files that weren't made for the figure that is to move by them.
//!
//! [`read`] takes `.glb`, `.gltf`, `.fbx` and `.bvh` and gives one [`Motion`], whatever the format was. [`Body`] knows which
//! of its joints is a hand and which a foot, by the names that the usual programs give them. [`carry_over`] makes a clip for
//! another figure out of it, with other names, other proportions and another pose at rest.
//!
//! The files come from anywhere, so nothing in them is believed. What is broken ends in a [`MotionError`] that says where.

use glam::{Affine3A, Quat};
use horizon_mesh3d::import::{ImportError, ImportFiles, ImportedModel};
use horizon_mesh3d::rig::{Clip, Joint, Placement, Rig, Track};

mod body;
mod bvh;
mod carry;
#[cfg(not(target_arch = "wasm32"))]
mod fbx;
mod gltf;
mod mapping;
mod place;
mod thin;

pub use body::{Body, Finger, Role, Side};
pub use carry::{Came, Carry, Way, carry_over, moved_bones};
pub use mapping::{ByHand, Doubt, MappedBy, Mapping, MappingState, mirrored};
pub use place::{hang_together, known_by_place};

/// More than any figure has.
pub const MOST_JOINTS: usize = 4096;
/// Hours of clips, whatever their number.
const MOST_KEYS: usize = 30_000_000;
const MOST_CLIPS: usize = 2000;
/// Bytes of a file. The longest takes of motion capture are far below that.
const MOST_BYTES: usize = 1 << 30;

#[derive(Debug, thiserror::Error)]
pub enum MotionError {
    #[error("{name}: unsupported clip format. Supported: .glb, .gltf, .fbx and .bvh")]
    UnknownFormat { name: String },
    #[error("{name}: {message}")]
    Damaged { name: String, message: String },
    #[error("{name}: contains no clips")]
    NoClips { name: String },
    #[error(transparent)]
    Import(#[from] ImportError),
    /// The figure isn't built like a person, or the names of its bones say nothing.
    #[error("missing bones: {}", missing.iter().map(|role| role.says()).collect::<Vec<_>>().join(", "))]
    Unknown { missing: Vec<Role> },
    /// All its parts are known, but it isn't built like a person.
    #[error("clips for two-legged characters don't fit four-legged ones. Use the clips of the model")]
    FourLegs,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MotionFormat {
    Gltf,
    Fbx,
    Bvh,
}

impl MotionFormat {
    /// By extension, whatever its case.
    pub fn of(path: &str) -> Option<Self> {
        match path.rsplit_once('.')?.1.to_ascii_lowercase().as_str() {
            "glb" | "gltf" => Some(Self::Gltf),
            "fbx" => Some(Self::Fbx),
            "bvh" => Some(Self::Bvh),
            _ => None,
        }
    }
}

/// A skeleton and how it moves, without a mesh.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Motion {
    /// It has no bones.
    pub rig: Rig,
    /// Where each joint is while the figure stands with its arms to the sides, in the space of the model. The joints of the
    /// rig are at rest there in most files, but some rest in the first frame of their clip.
    pub stance: Vec<Affine3A>,
    /// Whether there is something to see in the file as well. One without is there for its clips only.
    pub has_mesh: bool,
    pub warnings: Vec<String>,
}

impl Motion {
    /// The skeleton of a model that was read already, for one that clips are carried over to.
    pub fn of_model(model: ImportedModel, by_hand: &ByHand) -> Self {
        gltf::of_model(model, by_hand)
    }
}

/// Reads the clips of a file. `name` is its path or file name: it picks the format and stands in front of messages. Bones that
/// somebody mapped by hand are hung where they belong if the file has them beside the body.
pub fn read(name: &str, bytes: &[u8], files: &dyn ImportFiles, by_hand: &ByHand) -> Result<Motion, MotionError> {
    let format = MotionFormat::of(name).ok_or_else(|| MotionError::UnknownFormat { name: name.into() })?;
    let damaged = |message: String| MotionError::Damaged { name: name.into(), message };
    if bytes.len() > MOST_BYTES {
        return Err(damaged("exceeds 1 GB".into()));
    }
    let mut motion = match format {
        MotionFormat::Gltf => gltf::read(name, bytes, files, by_hand)?,
        MotionFormat::Bvh => bvh::read(bytes).map_err(damaged)?,
        #[cfg(not(target_arch = "wasm32"))]
        MotionFormat::Fbx => fbx::read(bytes).map_err(damaged)?,
        #[cfg(target_arch = "wasm32")]
        MotionFormat::Fbx => return Err(damaged(".fbx files aren't supported in the browser".into())),
    };
    let rig = &motion.rig;
    if rig.joints.len() > MOST_JOINTS {
        return Err(damaged(format!("{} joints exceed the maximum of {MOST_JOINTS}", rig.joints.len())));
    }
    let finite = |joint: &Joint| joint.rest.matrix().is_finite();
    if !rig.is_sound() || !rig.joints.iter().all(finite) || motion.stance.len() != rig.joints.len() {
        return Err(damaged("joints and keys don't match".into()));
    }
    name_clips(name, &mut motion.rig.clips);
    Ok(motion)
}

/// Many programs give every clip the same name, and then that of the file says more.
fn name_clips(file: &str, clips: &mut Vec<Clip>) {
    let file = file.rsplit(['/', '\\']).next().unwrap_or(file);
    let stem = file.rsplit_once('.').map_or(file, |(stem, _)| stem).trim();
    let stem = if stem.is_empty() { "Clip" } else { stem };
    let mut taken = std::collections::HashSet::new();
    for clip in clips {
        // Blender writes "Armature|Walk", and with several layers "Armature|Walk|Base".
        let mut parts = clip.name.split('|').map(str::trim).filter(|part| !part.is_empty());
        let named = match (parts.next(), parts.next()) {
            (Some(_), Some(second)) => second,
            (first, _) => first.unwrap_or(""),
        };
        let lower = named.to_ascii_lowercase();
        let says_nothing = ["", "mixamo.com", "take 001", "take001", "scene", "animation", "clip", "layer0", "baselayer"]
            .contains(&lower.as_str());
        let wanted = if says_nothing { stem } else { named }.to_string();
        let mut free = wanted.clone();
        let mut number = 1;
        while !taken.insert(free.clone()) {
            number += 1;
            free = format!("{wanted} ({number})");
        }
        clip.name = free;
    }
}

/// The places of joints in the space of the model, when each is at rest.
fn at_rest(joints: &[Joint]) -> Vec<Affine3A> {
    let mut places: Vec<Affine3A> = Vec::with_capacity(joints.len());
    for joint in joints {
        let above = joint.parent.map_or(Affine3A::IDENTITY, |parent| places[parent as usize]);
        places.push(above * joint.rest.matrix());
    }
    places
}

/// Counts keys while a file is read, so that a small one can't ask for all of the memory.
struct Room(usize);

impl Room {
    fn new() -> Self {
        Self(MOST_KEYS)
    }
    fn take(&mut self, keys: usize) -> Result<(), String> {
        self.0 = self.0.checked_sub(keys).ok_or("more than 30 million keys")?;
        Ok(())
    }
}

/// Turns next to each other on the same side, so that the way between them is the short one.
fn same_side(turns: &mut [Quat]) {
    for at in 1..turns.len() {
        if turns[at - 1].dot(turns[at]) < 0.0 {
            turns[at] = -turns[at];
        }
    }
}

/// How long a clip is that has these tracks.
fn seconds_of(tracks: &[(u32, Track)]) -> f32 {
    let last = |track: &Track| match track {
        Track::Translation(keys) | Track::Scale(keys) => keys.times.last().copied(),
        Track::Rotation(keys) => keys.times.last().copied(),
        Track::Morph { keys, .. } => keys.times.last().copied(),
    };
    tracks.iter().filter_map(|(_, track)| last(track)).fold(0.0, f32::max)
}

/// A joint that is only moved.
fn placed(translation: glam::Vec3) -> Placement {
    Placement { translation, ..Placement::IDENTITY }
}

#[cfg(test)]
mod tests;
