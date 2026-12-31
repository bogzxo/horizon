//! One triangle mesh out of all nodes of a model, and the bones it moves with.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use glam::{Affine3A, Mat3A, Vec3};

use crate::render3d::nanite::mesh3d::TriMesh;
use crate::render3d::nanite::mesh3d::import::{ImportedMesh, ImportedModel, ImportedNode};
use crate::render3d::nanite::mesh3d::morph::{Binding, Delta, MAX_TARGETS, Target};
use crate::render3d::nanite::mesh3d::rig::{Bone, Influence, Joint, MAX_BONES, Placement, Rig, Track};

/// A few nodes can repeat a mesh often enough to fill the memory. 50 million triangles take about 6 GB to cook.
pub(super) const MOST_TRIANGLES: usize = 50_000_000;

/// The bones of a model, collected node by node.
struct Bones<'a> {
    model: &'a ImportedModel,
    /// Of the nodes at rest, in the space of the model.
    places: &'a [Affine3A],
    all: Vec<Bone>,
}

impl Bones<'_> {
    /// Where a mesh lies at rest, and the bone for each number its influences have. A vertex of a skin lies at its place
    /// seen from the bone that most of the mesh goes with, and the others are bound to that.
    fn of(&mut self, at: usize, node: &ImportedNode, mesh: &ImportedMesh) -> (Affine3A, Vec<u8>) {
        let influences = &mesh.mesh.influences;
        let skin = node.skin.and_then(|skin| self.model.skins.get(skin));
        let mut used = vec![0u64; MAX_BONES];
        for (bone, weight) in influences.iter().flat_map(|i| i.bones.into_iter().zip(i.weights)) {
            used[usize::from(bone)] += u64::from(weight);
        }
        let joints = skin.map(|skin| &skin.joints[..]).unwrap_or_default();
        let most = (0..joints.len().min(MAX_BONES)).max_by_key(|joint| (used[*joint], std::cmp::Reverse(*joint)));
        let Some((most, bind)) = most.filter(|most| used[*most] > 0).map(|most| joints[most]) else {
            let place = self.places[at];
            return (place, vec![self.add(at, place.inverse())]);
        };
        let place = self.places[most] * bind;
        let back = place.inverse();
        let mut numbers = vec![0; joints.len().min(MAX_BONES)];
        for (number, (joint, bind)) in numbers.iter_mut().zip(joints).enumerate().filter(|(n, _)| used[*n] > 0).map(|n| n.1) {
            *number = self.add(*joint, *bind * back);
        }
        (place, numbers)
    }

    /// Past the last number there is, the model has too many bones and doesn't move, see [`flatten`].
    fn add(&mut self, joint: usize, bind: Affine3A) -> u8 {
        let same = |bone: &Bone| bone.joint as usize == joint && bone.bind.abs_diff_eq(bind, 0.0);
        let at = self.all.iter().position(same).unwrap_or_else(|| {
            self.all.push(Bone { joint: joint as u32, bind, low: Vec3::ONE, high: Vec3::ZERO });
            self.all.len() - 1
        });
        at.min(MAX_BONES - 1) as u8
    }
}

fn rig_of(model: &ImportedModel, bones: Vec<Bone>, morphs: Vec<Binding>) -> Rig {
    let joints = model.nodes.iter().map(|node| Joint {
        name: node.name.clone(),
        parent: node.parent.map(|parent| parent as u32),
        rest: Placement::of(&node.transform),
    }).collect();
    Rig { joints, bones, clips: model.clips.clone(), morphs, ..Default::default() }
}

/// The nodes whose shape keys still fit into [`MAX_TARGETS`], in their order. A head with the lids, the teeth and the lashes as nodes
/// of their own easily has more, and the model is drawn all the same.
fn shaped(model: &ImportedModel) -> HashSet<usize> {
    let mut room = MAX_TARGETS;
    let count = |node: &ImportedNode| node.mesh.and_then(|mesh| model.meshes.get(mesh)).map_or(0, |mesh| mesh.mesh.morphs.len());
    let nodes = model.nodes.iter().map(count).enumerate().filter(|(_, count)| *count != 0);
    nodes.filter(|(_, count)| room.checked_sub(*count).map(|left| room = left).is_some()).map(|(at, _)| at).collect()
}

/// Why some shape keys of the model aren't in the mesh that [`flatten`] makes of it.
pub fn unshaped(model: &ImportedModel, mesh: &TriMesh) -> Option<String> {
    let shaped = shaped(model);
    let has_keys = |node: &ImportedNode| node.mesh.and_then(|mesh| model.meshes.get(mesh)).is_some_and(|mesh| !mesh.mesh.morphs.is_empty());
    let left = model.nodes.iter().enumerate().filter(|(at, node)| has_keys(node) && !shaped.contains(at));
    let left: Vec<_> = left.map(|(_, node)| node.name.as_str()).collect();
    if !left.is_empty() {
        return Some(format!("A model can have {MAX_TARGETS} shape keys. Those of {} are left out.", left.join(", ")));
    }
    (!shaped.is_empty() && mesh.morphs.is_empty() && !mesh.is_empty())
        .then(|| format!("The model requires more than {MAX_BONES} bones. Its shape keys are left out."))
}

/// The mesh, and the material of each of its slots. Nodes that use one material share its slot. A model with clips or skins
/// comes in its rest pose with the bones that move it, unless it has more than [`MAX_BONES`].
pub fn flatten(model: &ImportedModel) -> Result<(TriMesh, Vec<Option<usize>>), String> {
    let mut places: Vec<Affine3A> = Vec::with_capacity(model.nodes.len());
    for node in &model.nodes {
        let parent = node.parent.and_then(|parent| places.get(parent)).copied().unwrap_or(Affine3A::IDENTITY);
        places.push(parent * node.transform);
    }
    let placed = || {
        let nodes = model.nodes.iter().enumerate();
        nodes.filter_map(|(at, node)| Some((at, node, model.meshes.get(node.mesh?)?)))
    };
    let total = |count: fn(&TriMesh) -> usize| {
        placed().try_fold(0usize, |sum, (_, _, mesh)| sum.checked_add(count(&mesh.mesh))).unwrap_or(usize::MAX)
    };
    let (vertices, triangles) = (total(|m| m.positions.len()), total(|m| m.indices.len()));
    if triangles.max(vertices / 3) > MOST_TRIANGLES {
        return Err(format!("the nodes have {triangles} triangles in total. The maximum is {MOST_TRIANGLES}"));
    }

    let mut all = TriMesh {
        positions: Vec::with_capacity(vertices),
        normals: Vec::with_capacity(vertices),
        uvs: Vec::with_capacity(vertices),
        colors: placed().any(|(_, _, mesh)| mesh.mesh.colors.is_some()).then(|| Vec::with_capacity(vertices)),
        indices: Vec::with_capacity(triangles),
        triangle_slots: Vec::with_capacity(triangles),
        slots: vec![],
        ..TriMesh::default()
    };
    let mut shapes = ShapeNames::default();
    let shaped = shaped(model);
    for (_, _, mesh) in placed().filter(|(at, ..)| shaped.contains(at)) {
        for target in &mesh.mesh.morphs {
            *shapes.repeated.entry(target.name.as_str()).or_default() += 1;
        }
    }
    // A clip that only changes shapes needs no bones. Models without shapes keep what they had.
    let moves_nodes = model.clips.iter().any(|clip| {
        shaped.is_empty() || clip.tracks.iter().any(|(_, track)| !matches!(track, Track::Morph { .. }))
    });
    let moves = moves_nodes || model.nodes.iter().any(|node| node.skin.is_some());
    let mut bones = moves.then(|| Bones { model, places: &places, all: vec![] });
    let mut materials: Vec<Option<usize>> = vec![];
    let mut slot_of: HashMap<Option<usize>, u8> = HashMap::new();
    for (at, node, imported) in placed() {
        let mesh = &imported.mesh;
        // What is scaled to nothing at rest can't be turned back into itself, so it stays away in every pose.
        let (place, numbers) = match &mut bones {
            Some(bones) if node.skin.is_some() || places[at].matrix3.determinant() != 0.0 => bones.of(at, node, imported),
            _ => (places[at], vec![]),
        };
        if !place.is_finite() {
            return Err(format!("the position of node {} isn't finite", node.name));
        }
        let determinant = place.matrix3.determinant();
        if determinant == 0.0 {
            // Scaled to nothing, which is how some programs hide things.
            continue;
        }
        let normals = Mat3A::inverse(&place.matrix3).transpose();
        let mut slots = Vec::with_capacity(mesh.slots.len());
        for (at, slot) in mesh.slots.iter().enumerate() {
            let material = imported.slot_materials.get(at).copied().flatten();
            let known = slot_of.get(&material).copied();
            slots.push(match known {
                Some(known) => known,
                None => {
                    let new = u8::try_from(materials.len()).map_err(|_| "more than 256 materials")?;
                    slot_of.insert(material, new);
                    materials.push(material);
                    all.slots.push(slot.clone());
                    new
                }
            });
        }
        let first = all.positions.len() as u32;
        all.positions.extend(mesh.positions.iter().map(|p| place.transform_point3(*p)));
        all.normals.extend(mesh.normals.iter().map(|n| (normals * *n).try_normalize().unwrap_or(Vec3::Y)));
        all.uvs.extend(&mesh.uvs);
        if shaped.contains(&at) {
            let defaults = model.morph_weights.get(&at).map(Vec::as_slice);
            shapes.place(&mut all.morphs, mesh, at as u32, &node.name, defaults, first, place, normals);
        }
        if bones.is_some() {
            let known = |bone: u8| numbers.get(usize::from(bone)).copied().unwrap_or(0);
            match numbers.len() {
                // Something stiff, or a skin of one joint.
                1 => all.influences.resize(all.positions.len(), Influence::stiff(numbers[0])),
                _ => all.influences.extend(mesh.influences.iter().map(|i| Influence { bones: i.bones.map(known), ..*i })),
            }
        }
        if let Some(colors) = &mut all.colors {
            match &mesh.colors {
                Some(own) => colors.extend(own),
                None => colors.resize(all.positions.len(), [255; 4]),
            }
        }
        // A mirror turns triangles inside out.
        let mirrored = determinant < 0.0;
        all.indices.extend(mesh.indices.iter().map(|corners| {
            let [a, b, c] = corners.map(|corner| corner + first);
            if mirrored { [a, c, b] } else { [a, b, c] }
        }));
        for slot in &mesh.triangle_slots {
            let slot = slots.get(usize::from(*slot)).ok_or("a triangle uses a material slot that doesn't exist")?;
            all.triangle_slots.push(*slot);
        }
    }
    if !all.positions.iter().all(|p| p.is_finite()) {
        return Err("the scale of the nodes is out of range".into());
    }
    let bones = bones.map_or_else(Vec::new, |bones| bones.all);
    match bones.len() {
        count if count <= MAX_BONES && (count != 0 || !shapes.bindings.is_empty()) && !all.indices.is_empty() => {
            let rig = rig_of(model, bones, shapes.bindings);
            if !rig.is_sound() {
                return Err("bones or clips contain values that aren't finite".into());
            }
            all.rig = Some(Arc::new(rig));
        }
        _ => {
            all.influences.clear();
            all.morphs.clear();
        }
    }
    Ok((all, materials))
}

/// Public names stay short unless several different model nodes have a target with the same name.
#[derive(Default)]
struct ShapeNames<'a> {
    repeated: HashMap<&'a str, usize>,
    used: HashSet<String>,
    bindings: Vec<Binding>,
}

impl ShapeNames<'_> {
    #[allow(clippy::too_many_arguments)]
    fn place(
        &mut self, into: &mut Vec<Target>, mesh: &TriMesh, node: u32, part: &str, defaults: Option<&[f32]>,
        first: u32, place: Affine3A, normals: Mat3A,
    ) {
        for (index, target) in mesh.morphs.iter().enumerate() {
            let short = &target.name;
            let base = if self.repeated.get(short.as_str()).copied().unwrap_or(0) > 1 {
                format!("{part}.{short}")
            } else {
                short.clone()
            };
            let mut name = base.clone();
            for suffix in 2.. {
                if self.used.insert(name.clone()) {
                    break;
                }
                name = format!("{base} ({suffix})");
            }
            let weight = defaults.and_then(|known| known.get(index)).copied().unwrap_or(target.weight);
            let vertices: Vec<_> = target.vertices.iter().map(|&(vertex, delta)| {
                let normal = mesh.normals[vertex as usize];
                // The base normal is normalised after placement. Put the delta in the same units.
                let length = (normals * normal).length().max(f32::MIN_POSITIVE);
                let moved = Delta {
                    position: place.transform_vector3(delta.position),
                    normal: (normals * delta.normal) / length,
                    tangent: place.transform_vector3(delta.tangent),
                };
                (first + vertex, moved)
            }).collect();
            let reach = vertices.iter().map(|(_, delta)| delta.position.length()).fold(0.0, f32::max);
            self.bindings.push(Binding { node, source: short.clone(), name: name.clone(), weight, reach, room: None });
            into.push(Target { name, weight, vertices });
        }
    }
}
