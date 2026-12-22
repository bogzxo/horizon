//! One triangle mesh out of all nodes of a model.

use std::collections::HashMap;

use glam::{Affine3A, Mat3A, Vec3};

use crate::render3d::nanite::mesh3d::TriMesh;
use crate::render3d::nanite::mesh3d::import::ImportedModel;

/// A few nodes can repeat a mesh often enough to fill the memory. 50 million triangles take about 6 GB to cook.
const MOST_TRIANGLES: usize = 50_000_000;

/// The mesh, and the material of each of its slots. Nodes that use one material share its slot.
pub fn flatten(model: &ImportedModel) -> Result<(TriMesh, Vec<Option<usize>>), String> {
    let mut places: Vec<Affine3A> = Vec::with_capacity(model.nodes.len());
    for node in &model.nodes {
        let parent = node.parent.and_then(|parent| places.get(parent)).copied().unwrap_or(Affine3A::IDENTITY);
        places.push(parent * node.transform);
    }
    let placed = || {
        let nodes = model.nodes.iter().zip(&places);
        nodes.filter_map(|(node, place)| Some((node, place, model.meshes.get(node.mesh?)?)))
    };
    let total = |count: fn(&TriMesh) -> usize| {
        placed().try_fold(0usize, |sum, (_, _, mesh)| sum.checked_add(count(&mesh.mesh))).unwrap_or(usize::MAX)
    };
    let (vertices, triangles) = (total(|m| m.positions.len()), total(|m| m.indices.len()));
    if triangles.max(vertices / 3) > MOST_TRIANGLES {
        return Err(format!("its nodes have {triangles} triangles together, and {MOST_TRIANGLES} is the most"));
    }

    let mut all = TriMesh {
        positions: Vec::with_capacity(vertices),
        normals: Vec::with_capacity(vertices),
        uvs: Vec::with_capacity(vertices),
        colors: placed().any(|(_, _, mesh)| mesh.mesh.colors.is_some()).then(|| Vec::with_capacity(vertices)),
        indices: Vec::with_capacity(triangles),
        triangle_slots: Vec::with_capacity(triangles),
        slots: vec![],
    };
    let mut materials: Vec<Option<usize>> = vec![];
    let mut slot_of: HashMap<Option<usize>, u8> = HashMap::new();
    for (node, place, imported) in placed() {
        let mesh = &imported.mesh;
        if !place.is_finite() {
            return Err(format!("the place of the node {} is not a number", node.name));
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
                    let new = u8::try_from(materials.len()).map_err(|_| "it uses more than 256 materials")?;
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
            let slot = slots.get(usize::from(*slot)).ok_or("a triangle has a slot that is not there")?;
            all.triangle_slots.push(*slot);
        }
    }
    if !all.positions.iter().all(|p| p.is_finite()) {
        return Err("its nodes are scaled out of all bounds".into());
    }
    Ok((all, materials))
}
