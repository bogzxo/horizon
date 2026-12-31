//! Skins and clips of a glTF: which nodes its vertices go with, and how those move.

use std::collections::HashMap;

use glam::{Affine3A, Mat4, Quat, Vec3};
use gltf::json;
use json::Index;
use json::accessor::Type;
use json::animation::{Interpolation, Property};
use json::mesh::Semantic;
use json::validation::Checked;

use super::gltf_morph;
use super::gltf_reader::{Elements, File, Result, get, valid};
use super::{ImportedSkin, name_or};
use crate::rig::{Between, Clip, Influence, Keys, Track};

/// The bones of one primitive's vertices, as places in the list of joints of whatever skin draws it.
pub(super) struct Bones<'a> {
    /// Joints and weights, four a vertex each.
    sets: Vec<(Elements<'a>, Elements<'a>)>,
}

impl<'a> Bones<'a> {
    /// `None` for a primitive that goes with no bones.
    pub fn new(file: &File<'a>, primitive: &json::mesh::Primitive, vertices: usize) -> Result<Option<Self>> {
        let of = |semantic| primitive.attributes.get(&Checked::Valid(semantic));
        let mut sets = vec![];
        for set in 0.. {
            let (Some(joints), Some(weights)) = (of(Semantic::Joints(set)), of(Semantic::Weights(set))) else { break };
            let (joints, weights) = (file.elements(joints, &[Type::Vec4])?, file.elements(weights, &[Type::Vec4])?);
            if joints.count != vertices || weights.count != vertices {
                return Err("number of vertices and bone weights differ".into());
            }
            if joints.is_float() {
                return Err("joint indices must be integers".into());
            }
            sets.push((joints, weights));
        }
        Ok((!sets.is_empty()).then_some(Self { sets }))
    }

    /// `None` if the vertex names a joint that is too far down the list.
    pub fn at(&self, vertex: usize) -> Option<Influence> {
        let mut all = vec![];
        for (joints, weights) in &self.sets {
            for (joint, weight) in joints.integers::<4>(vertex).into_iter().zip(weights.floats::<4>(vertex)) {
                if weight > 0.0 {
                    all.push((u8::try_from(joint).ok()?, weight));
                }
            }
        }
        // One without weights goes with the first joint, as if the file had said so.
        Some(Influence::of(all).unwrap_or(Influence::stiff(0)))
    }
}

/// `places` has the place of each node of the file in the list of imported ones.
pub(super) fn read_skins(file: &File<'_>, places: &HashMap<usize, usize>) -> Result<Vec<ImportedSkin>> {
    let read = |skin: &json::Skin| {
        let binds = skin.inverse_bind_matrices.as_ref().map(|m| file.elements(m, &[Type::Mat4])).transpose()?;
        if binds.as_ref().is_some_and(|binds| binds.count < skin.joints.len()) {
            return Err("a skin has fewer matrices than joints".into());
        }
        let joints = skin.joints.iter().enumerate().map(|(at, joint)| {
            let Some(place) = places.get(&joint.value()) else { return Ok(None) };
            let bind = binds.as_ref().map_or(Mat4::IDENTITY, |b| Mat4::from_cols_array(&b.floats::<16>(at)));
            if !bind.is_finite() {
                return Err("a skin contains a matrix that isn't finite".to_string());
            }
            Ok(Some((*place, Affine3A::from_mat4(bind))))
        });
        // A skin on nodes outside of the scene has nothing to follow, so its mesh moves as one piece.
        Ok(ImportedSkin { joints: joints.collect::<Result<Option<_>>>()?.unwrap_or_default() })
    };
    file.root.skins.iter().map(read).collect()
}

/// The clips, and what is worth telling about them.
pub(super) fn read_clips(file: &File<'_>, places: &HashMap<usize, usize>) -> Result<(Vec<Clip>, Vec<String>)> {
    let (mut clips, mut warnings): (Vec<Clip>, Vec<String>) = (vec![], vec![]);
    for (number, animation) in file.root.animations.iter().enumerate() {
        let wanted = name_or(animation.name.as_deref(), "Clip", number);
        let mut name = wanted.clone();
        for more in 2.. {
            if clips.iter().all(|clip| clip.name != name) {
                break;
            }
            name = format!("{wanted} ({more})");
        }
        let mut clip = Clip { name, seconds: 0.0, tracks: vec![] };
        let mut broken = false;
        for channel in &animation.channels {
            let sampler = get(&animation.samplers, &channel.sampler, "sampler")?;
            let path = valid(&channel.target.path, "path")?;
            // Nodes outside of the scene show nothing.
            let Some(joint) = places.get(&channel.target.node.value()) else { continue };
            let between = match valid(&sampler.interpolation, "interpolation")? {
                Interpolation::Step => Between::Step,
                Interpolation::Linear => Between::Linear,
                Interpolation::CubicSpline => Between::Cubic,
            };
            let input = file.elements(&sampler.input, &[Type::Scalar])?;
            let times: Vec<f32> = (0..input.count).map(|at| input.floats::<1>(at)[0]).collect();
            let last = times.last().copied().unwrap_or(0.0);
            if path == Property::MorphTargetWeights {
                let read = || {
                    let node = get(&file.root.nodes, &channel.target.node, "shape key node")?;
                    let mesh = node.mesh.as_ref().ok_or("the node has no mesh")?;
                    let names = gltf_morph::names(get(&file.root.meshes, mesh, "shape key mesh")?)?;
                    gltf_morph::tracks(file, &sampler.output, names, &times, between)
                };
                match read() {
                    Ok(tracks) => {
                        clip.seconds = clip.seconds.max(last);
                        clip.tracks.extend(tracks.into_iter().map(|track| (*joint as u32, track)));
                    }
                    // The rest of the clip still plays.
                    Err(message) => warnings.push(format!("Clip {}: the shape keys are not animated: {message}.", clip.name)),
                }
                continue;
            }
            let track = match path {
                Property::Rotation => {
                    let values = values(file, &sampler.output, Type::Vec4, Quat::from_array)?;
                    let keys = Keys { between, times, values };
                    (keys.is_whole() && keys.values.iter().all(|v| v.is_finite())).then_some(Track::Rotation(keys))
                }
                _ => {
                    let values = values(file, &sampler.output, Type::Vec3, Vec3::from_array)?;
                    let keys = Keys { between, times, values };
                    let whole = keys.is_whole() && keys.values.iter().all(|v| v.is_finite());
                    let track = if path == Property::Scale { Track::Scale(keys) } else { Track::Translation(keys) };
                    whole.then_some(track)
                }
            };
            match track {
                Some(track) => {
                    clip.seconds = clip.seconds.max(last);
                    clip.tracks.push((*joint as u32, track));
                }
                None => broken = true,
            }
        }
        if broken {
            warnings.push(format!(
                "Clip {}: invalid or unordered keys were removed.",
                clip.name
            ));
        }
        clips.push(clip);
    }
    Ok((clips, warnings))
}

fn values<const N: usize, T>(
    file: &File<'_>,
    accessor: &Index<json::Accessor>,
    kind: Type,
    make: impl Fn([f32; N]) -> T,
) -> Result<Vec<T>> {
    let values = file.elements(accessor, &[kind])?;
    Ok((0..values.count).map(|at| make(values.floats::<N>(at))).collect())
}
