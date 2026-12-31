//! Shape keys from glTF meshes and animation channels.

use std::collections::{BTreeMap, HashMap, HashSet};

use glam::Vec3;
use gltf::json;
use json::Index;
use json::accessor::{ComponentType, Type};

use super::gltf_reader::{File, Result, get, valid};
use crate::morph::{Delta, MAX_TARGETS, Target};
use crate::rig::{Between, Keys, Track};

/// The shape keys of a mesh without their deltas. A mesh is still imported when its keys can't be used, and then this says why
/// they are missing.
pub(super) fn targets(mesh: &json::Mesh) -> (Vec<Target>, Option<String>) {
    let read = names(mesh).and_then(|names| Ok((weights(mesh.weights.as_deref(), names.len())?, names)));
    match read {
        Ok((weights, names)) => {
            let target = |(name, weight)| Target { name, weight, vertices: Vec::new() };
            (names.into_iter().zip(weights).map(target).collect(), None)
        }
        Err(message) => (Vec::new(), Some(message)),
    }
}

/// Blender writes names in mesh extras. Name unnamed targets by their places in the file.
pub(super) fn names(mesh: &json::Mesh) -> Result<Vec<String>> {
    let count = mesh.primitives.first().and_then(|part| part.targets.as_ref()).map_or(0, Vec::len);
    if mesh.primitives.iter().any(|part| part.targets.as_ref().map_or(0, Vec::len) != count) {
        return Err("the mesh primitives have different numbers of shape keys".into());
    }
    if count > MAX_TARGETS {
        return Err(format!("the mesh has {count} shape keys, but the maximum is {MAX_TARGETS}"));
    }
    if count == 0 {
        return Ok(Vec::new());
    }

    #[derive(serde::Deserialize)]
    struct Extras {
        #[serde(rename = "targetNames", default)]
        names: Vec<String>,
    }
    let given = mesh.extras.as_ref().and_then(|json| serde_json::from_str::<Extras>(json.get()).ok());
    let mut taken = HashSet::new();
    let mut result = Vec::with_capacity(count);
    for index in 0..count {
        let given = given.as_ref().and_then(|extras| extras.names.get(index)).filter(|name| !name.trim().is_empty());
        let base = given.cloned().unwrap_or_else(|| format!("Target {}", index + 1));
        let mut name = base.clone();
        for suffix in 2.. {
            if taken.insert(name.clone()) {
                break;
            }
            name = format!("{base} ({suffix})");
        }
        result.push(name);
    }
    Ok(result)
}

/// A node can override the weights of the mesh it uses. Missing weights mean zero.
pub(super) fn weights(weights: Option<&[f32]>, count: usize) -> Result<Vec<f32>> {
    match weights {
        None => Ok(vec![0.0; count]),
        Some(weights) if weights.len() == count && weights.iter().all(|weight| weight.is_finite()) => Ok(weights.to_vec()),
        Some(_) => Err(format!("expected {count} finite shape weights")),
    }
}

/// Only positions the triangulated primitive actually uses reach the mesh.
pub(super) fn deltas(
    file: &File<'_>,
    named: &[Target],
    targets: &[json::mesh::MorphTarget],
    vertices: usize,
    used: &HashMap<u32, u32>,
) -> Result<Vec<Target>> {
    targets.iter().zip(named).map(|(target, named)| {
        let mut delta = BTreeMap::<u32, Delta>::new();
        type Stream = (Option<Index<json::Accessor>>, fn(&mut Delta) -> &mut Vec3);
        let streams: [Stream; 3] = [
            (target.positions, |delta| &mut delta.position),
            (target.normals, |delta| &mut delta.normal),
            (target.tangents, |delta| &mut delta.tangent),
        ];
        for (accessor, field) in streams {
            let Some(accessor) = accessor else { continue };
            let declared = get(&file.root.accessors, &accessor, "shape accessor")?;
            if valid(&declared.component_type, "component type")?.0 != ComponentType::F32 {
                return Err(format!("shape key {:?} requires floating point deltas", named.name));
            }
            if declared.count.0 != vertices as u64 {
                return Err(format!("shape key {:?} has {} deltas for {vertices} vertices", named.name, declared.count.0));
            }
            for (source, by) in file.morph_values::<[f32; 3]>(&accessor, Type::Vec3)?.enumerate() {
                if by != [0.0; 3] && let Some(&vertex) = used.get(&(source as u32)) {
                    *field(delta.entry(vertex).or_default()) = Vec3::from_array(by);
                }
            }
        }
        if delta.values().any(|delta| !delta.is_finite()) {
            return Err(format!("shape key {:?} has a non-finite delta", named.name));
        }
        Ok(Target { vertices: delta.into_iter().collect(), ..named.clone() })
    }).collect()
}

/// The animation output contains one value per target per row. A cubic key has three rows.
pub(super) fn tracks(
    file: &File<'_>, output: &Index<json::Accessor>, names: Vec<String>, times: &[f32], between: Between,
) -> Result<Vec<Track>> {
    let accessor = get(&file.root.accessors, output, "shape weight accessor")?;
    let component = valid(&accessor.component_type, "component type")?.0;
    let count = names.len();
    let each = if between == Between::Cubic { 3 } else { 1 };
    let rows = times.len().checked_mul(each).ok_or("too many shape keys in the animation")?;
    let expected = rows.checked_mul(count).ok_or("too many shape keys in the animation")?;
    if count == 0 || accessor.count.0 != expected as u64 || component != ComponentType::F32 {
        return Err(format!("the weight channel needs {count} floating point weights per row, with {rows} rows"));
    }
    let mut values = vec![Vec::with_capacity(rows); count];
    for (index, weight) in file.morph_values::<f32>(output, Type::Scalar)?.enumerate() {
        values[index % count].push(weight);
    }
    names.into_iter().zip(values).map(|(name, values)| {
        let keys = Keys { between, times: times.to_vec(), values };
        if !keys.is_whole() || keys.values.iter().any(|value| !value.is_finite()) {
            return Err(format!("shape key {name:?} has invalid or unordered animation keys"));
        }
        Ok(Track::Morph { name, keys })
    }).collect()
}
