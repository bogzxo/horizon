//! Writes models as `.glb` files, which every 3D program reads and [`import`](crate::import) gives back as they were.

use glam::{Vec2, Vec3};
use serde_json::{Map, Value, json};

use crate::TriMesh;
use crate::import::{ImportedImage, ImportedMaterial};

/// A mesh with what it needs to look right.
#[derive(Clone, Copy)]
pub struct Export<'a> {
    pub name: &'a str,
    pub mesh: &'a TriMesh,
    /// By slot of the mesh. Their maps are places in `images`.
    pub materials: &'a [ImportedMaterial],
    pub images: &'a [ImportedImage],
    /// Whatever else belongs to the file, for whoever knows it. Other programs pass over it.
    pub extras: Option<&'a Value>,
}

#[derive(Clone, Debug, PartialEq, thiserror::Error)]
pub enum ExportError {
    #[error("the mesh is damaged: {0}")]
    Mesh(#[from] crate::MeshError),
    #[error("the mesh has {slots} material slots, but {materials} materials")]
    Materials { slots: usize, materials: usize },
    #[error("can't write the texture {name}: {message}")]
    Image { name: String, message: String },
    #[error("the file would be larger than 4 GB")]
    TooLarge,
}

const FLOAT: u32 = 5126;
const BYTE: u32 = 5121;
const INDEX: u32 = 5125;
const VERTICES: u32 = 34962;
const INDICES: u32 = 34963;

#[derive(Default)]
struct File {
    bytes: Vec<u8>,
    views: Vec<Value>,
    accessors: Vec<Value>,
    used: Vec<&'static str>,
}

impl File {
    /// Where the bytes are from now on, as the number of a view.
    fn view(&mut self, bytes: &[u8], target: Option<u32>) -> usize {
        let mut view = json!({ "buffer": 0, "byteOffset": self.bytes.len(), "byteLength": bytes.len() });
        if let Some(target) = target {
            view["target"] = target.into();
        }
        self.bytes.extend_from_slice(bytes);
        // Whatever comes next begins at a multiple of four.
        self.bytes.resize(self.bytes.len().next_multiple_of(4), 0);
        self.views.push(view);
        self.views.len() - 1
    }

    fn accessor(&mut self, bytes: &[u8], target: Option<u32>, about: Value) -> usize {
        let mut accessor = about;
        accessor["bufferView"] = self.view(bytes, target).into();
        self.accessors.push(accessor);
        self.accessors.len() - 1
    }

    fn floats(&mut self, values: impl Iterator<Item = f32>, count: usize, kind: &str) -> usize {
        let bytes: Vec<u8> = values.flat_map(f32::to_le_bytes).collect();
        self.accessor(&bytes, Some(VERTICES), json!({ "componentType": FLOAT, "count": count, "type": kind }))
    }

    fn uses(&mut self, extension: &'static str) {
        if !self.used.contains(&extension) {
            self.used.push(extension);
        }
    }
}

/// What the vertices and triangles of a mesh are in the file, one part for each of its materials.
fn primitives(file: &mut File, mesh: &TriMesh) -> Vec<Value> {
    let count = mesh.positions.len();
    let (low, high) = mesh.bounds().unwrap_or_default();
    let mut attributes = Map::new();
    let positions = file.floats(mesh.positions.iter().flat_map(|p| p.to_array()), count, "VEC3");
    file.accessors[positions]["min"] = json!(low.to_array());
    file.accessors[positions]["max"] = json!(high.to_array());
    attributes.insert("POSITION".into(), positions.into());
    let normals = file.floats(mesh.normals.iter().flat_map(|n| n.normalize_or(Vec3::Y).to_array()), count, "VEC3");
    attributes.insert("NORMAL".into(), normals.into());
    attributes.insert("TEXCOORD_0".into(), file.floats(mesh.uvs.iter().flat_map(|uv| uv.to_array()), count, "VEC2").into());
    if let Some(colors) = &mesh.colors {
        let about = json!({ "componentType": BYTE, "normalized": true, "count": count, "type": "VEC4" });
        attributes.insert("COLOR_0".into(), file.accessor(colors.as_flattened(), Some(VERTICES), about).into());
    }
    let rig = mesh.rig.as_ref().filter(|_| !mesh.influences.is_empty());
    if rig.is_some() {
        let bones: Vec<u8> = mesh.influences.iter().flat_map(|influence| influence.bones).collect();
        let weights: Vec<u8> = mesh.influences.iter().flat_map(|influence| influence.weights).collect();
        let about = |normalized: bool| json!({ "componentType": BYTE, "normalized": normalized, "count": count, "type": "VEC4" });
        attributes.insert("JOINTS_0".into(), file.accessor(&bones, Some(VERTICES), about(false)).into());
        attributes.insert("WEIGHTS_0".into(), file.accessor(&weights, Some(VERTICES), about(true)).into());
    }

    let mut primitives = Vec::new();
    for slot in 0..mesh.slots.len() {
        let corners = mesh.indices.iter().zip(&mesh.triangle_slots).filter(|(_, own)| usize::from(**own) == slot);
        let bytes: Vec<u8> = corners.flat_map(|(corners, _)| corners).flat_map(|corner| corner.to_le_bytes()).collect();
        if bytes.is_empty() {
            continue;
        }
        let about = json!({ "componentType": INDEX, "count": bytes.len() / 4, "type": "SCALAR" });
        let indices = file.accessor(&bytes, Some(INDICES), about);
        primitives.push(json!({ "attributes": attributes, "indices": indices, "material": slot }));
    }
    primitives
}

/// The bytes of a `.glb` file with one mesh. If it has a rig, each of its bones is a node, with the names of the joints.
pub fn glb(export: &Export<'_>) -> Result<Vec<u8>, ExportError> {
    glb_with(export, &[])
}

/// The same with more meshes, each in a node of its own that has its name. They have the slots of the first one, and don't move.
pub fn glb_with(export: &Export<'_>, others: &[(&str, &TriMesh)]) -> Result<Vec<u8>, ExportError> {
    let Export { name, mesh, materials, images, extras } = *export;
    mesh.validate()?;
    if materials.len() != mesh.slots.len() {
        return Err(ExportError::Materials { slots: mesh.slots.len(), materials: materials.len() });
    }
    for (_, beside) in others {
        beside.validate()?;
        if beside.slots.len() != mesh.slots.len() {
            return Err(ExportError::Materials { slots: beside.slots.len(), materials: materials.len() });
        }
    }
    let mut file = File::default();
    let mut meshes = vec![json!({ "name": name, "primitives": primitives(&mut file, mesh) })];
    for (name, beside) in others {
        meshes.push(json!({ "name": name, "primitives": primitives(&mut file, beside) }));
    }

    let mut written = Vec::with_capacity(images.len());
    for image in images {
        let view = file.view(&png(image)?, None);
        written.push(json!({ "name": image.name, "mimeType": "image/png", "bufferView": view }));
    }
    let materials: Vec<Value> = materials.iter().map(|one| material(one, images.len(), &mut file)).collect();

    let mut nodes: Vec<Value> = Vec::new();
    let mut root = json!({ "name": name, "mesh": 0 });
    let rig = mesh.rig.as_ref().filter(|_| !mesh.influences.is_empty());
    let mut skins = Vec::new();
    let mut top = Vec::new();
    if let Some(rig) = rig {
        for joint in &rig.joints {
            let place = &joint.rest;
            nodes.push(json!({
                "name": joint.name,
                "translation": place.translation.to_array(),
                "rotation": place.rotation.to_array(),
                "scale": place.scale.to_array(),
            }));
        }
        for (number, joint) in rig.joints.iter().enumerate() {
            match joint.parent {
                Some(parent) => match nodes[parent as usize].get_mut("children").and_then(Value::as_array_mut) {
                    Some(children) => children.push(number.into()),
                    None => nodes[parent as usize]["children"] = json!([number]),
                },
                None => top.push(number),
            }
        }
        let binds = rig.bones.iter().flat_map(|bone| {
            let mut columns = glam::Mat4::from(bone.bind).to_cols_array();
            // The file wants the last row exact.
            [columns[3], columns[7], columns[11], columns[15]] = [0.0, 0.0, 0.0, 1.0];
            columns
        });
        let bytes: Vec<u8> = binds.flat_map(f32::to_le_bytes).collect();
        let about = json!({ "componentType": FLOAT, "count": rig.bones.len(), "type": "MAT4" });
        let binds = file.accessor(&bytes, None, about);
        let joints: Vec<u32> = rig.bones.iter().map(|bone| bone.joint).collect();
        skins.push(json!({ "joints": joints, "inverseBindMatrices": binds }));
        root["skin"] = 0.into();
    }
    top.push(nodes.len());
    nodes.push(root);
    for (number, (name, _)) in (1..).zip(others) {
        top.push(nodes.len());
        nodes.push(json!({ "name": name, "mesh": number }));
    }

    if u32::try_from(file.bytes.len()).is_err() {
        return Err(ExportError::TooLarge);
    }
    let mut asset = json!({ "version": "2.0", "generator": "Horizon" });
    if let Some(extras) = extras {
        asset["extras"] = extras.clone();
    }
    let mut document = json!({
        "asset": asset,
        "scene": 0,
        "scenes": [{ "nodes": top }],
        "nodes": nodes,
        "meshes": meshes,
        "materials": materials,
        "accessors": file.accessors,
        "bufferViews": file.views,
        "buffers": [{ "byteLength": file.bytes.len() }],
    });
    // Empty lists aren't allowed.
    if !skins.is_empty() {
        document["skins"] = skins.into();
    }
    if !written.is_empty() {
        document["textures"] = (0..written.len()).map(|image| json!({ "source": image, "sampler": 0 })).collect();
        document["samplers"] = json!([{ "magFilter": 9729, "minFilter": 9987, "wrapS": 10497, "wrapT": 10497 }]);
        document["images"] = written.into();
    }
    if !file.used.is_empty() {
        document["extensionsUsed"] = json!(file.used);
    }
    packed(document.to_string().into_bytes(), file.bytes)
}

fn packed(mut text: Vec<u8>, bytes: Vec<u8>) -> Result<Vec<u8>, ExportError> {
    text.resize(text.len().next_multiple_of(4), b' ');
    let length = |bytes: usize| u32::try_from(bytes).map_err(|_| ExportError::TooLarge);
    let whole = length(12 + 8 + text.len() + 8 + bytes.len())?;
    let mut out = Vec::with_capacity(whole as usize);
    out.extend(b"glTF");
    out.extend(2u32.to_le_bytes());
    out.extend(whole.to_le_bytes());
    for (kind, chunk) in [(b"JSON", text), (b"BIN\0", bytes)] {
        out.extend(length(chunk.len())?.to_le_bytes());
        out.extend(kind);
        out.extend(chunk);
    }
    Ok(out)
}

/// What [`Export::extras`] was, if the bytes are those of a `.glb` file that has some.
pub fn extras_of(bytes: &[u8]) -> Option<Value> {
    let length = u32::from_le_bytes(bytes.get(12..16)?.try_into().ok()?) as usize;
    let text = bytes.get(20..20usize.checked_add(length)?)?;
    if !bytes.starts_with(b"glTF") || bytes.get(16..20)? != b"JSON" {
        return None;
    }
    let mut document: Value = serde_json::from_slice(text).ok()?;
    Some(document.get_mut("asset")?.get_mut("extras")?.take())
}

fn png(image: &ImportedImage) -> Result<Vec<u8>, ExportError> {
    use image::{ExtendedColorType, ImageEncoder, codecs::png};
    let mut bytes = Vec::new();
    let encoder = png::PngEncoder::new_with_quality(&mut bytes, png::CompressionType::Fast, png::FilterType::Adaptive);
    encoder
        .write_image(&image.pixels, image.width, image.height, ExtendedColorType::Rgba8)
        .map_err(|why| ExportError::Image { name: image.name.clone(), message: why.to_string() })?;
    Ok(bytes)
}

fn material(from: &ImportedMaterial, images: usize, file: &mut File) -> Value {
    let mut texture = |map: Option<usize>| {
        let mut info = json!({ "index": map.filter(|map| *map < images)? });
        if from.uv_scale != Vec2::ONE {
            file.uses("KHR_texture_transform");
            info["extensions"] = json!({ "KHR_texture_transform": { "scale": from.uv_scale.to_array() } });
        }
        Some(info)
    };
    let maps = [from.base_color_map, from.orm_map, from.normal_map, from.emissive_map].map(&mut texture);
    let [color_map, orm_map, normal_map, emissive_map] = maps;
    let mut color = from.base_color.to_array();
    let blends = from.opacity < 1.0 && from.filled == 0.0 && (color[3] - from.opacity).abs() < 1e-3;
    let mut surface = json!({ "metallicFactor": from.metallic, "roughnessFactor": from.roughness });
    if !blends && from.alpha_cutout <= 0.0 {
        color[3] = 1.0;
    }
    surface["baseColorFactor"] = json!(color);
    let mut out = json!({ "name": from.name, "doubleSided": from.two_sided });
    if let Some(map) = color_map {
        surface["baseColorTexture"] = map;
    }
    if let Some(map) = orm_map {
        surface["metallicRoughnessTexture"] = map.clone();
        out["occlusionTexture"] = map;
        out["occlusionTexture"]["strength"] = json!(from.occlusion);
    }
    if let Some(map) = normal_map {
        out["normalTexture"] = map;
        out["normalTexture"]["scale"] = json!(from.normal_strength);
    }
    if let Some(map) = emissive_map {
        out["emissiveTexture"] = map;
    }
    out["pbrMetallicRoughness"] = surface;
    out["emissiveFactor"] = json!(from.emissive.to_array());
    if blends {
        out["alphaMode"] = "BLEND".into();
    } else if from.alpha_cutout > 0.0 {
        out["alphaMode"] = "MASK".into();
        out["alphaCutoff"] = json!(from.alpha_cutout);
    }
    let mut extensions = Map::new();
    let mut extend = |name: &'static str, value: Value| {
        file.uses(name);
        extensions.insert(name.into(), value);
    };
    if from.emissive_strength != 1.0 {
        extend("KHR_materials_emissive_strength", json!({ "emissiveStrength": from.emissive_strength }));
    }
    if from.opacity < 1.0 && !blends {
        extend("KHR_materials_transmission", json!({ "transmissionFactor": 1.0 - from.opacity }));
        if from.filled > 0.0 {
            extend("KHR_materials_volume", json!({ "thicknessFactor": 1.0 }));
        }
    }
    if from.ior != 1.5 {
        extend("KHR_materials_ior", json!({ "ior": from.ior }));
    }
    if from.clearcoat > 0.0 {
        let coat = json!({ "clearcoatFactor": from.clearcoat, "clearcoatRoughnessFactor": from.clearcoat_roughness });
        extend("KHR_materials_clearcoat", coat);
    }
    // Without it a reader has to guess from the name.
    if from.translucency > 0.0 || from.two_sided {
        extend("KHR_materials_diffuse_transmission", json!({ "diffuseTransmissionFactor": from.translucency }));
    }
    if from.unlit {
        extend("KHR_materials_unlit", json!({}));
    }
    if !extensions.is_empty() {
        out["extensions"] = extensions.into();
    }
    out
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use glam::{Affine3A, Quat, Vec4};

    use super::*;
    use crate::import::{NoFiles, import};
    use crate::rig::{Bone, Influence, Joint, Placement, Rig};
    use crate::{MaterialSlot, primitives};

    fn painted() -> (TriMesh, Vec<ImportedMaterial>, Vec<ImportedImage>) {
        let mut mesh = primitives::sphere(0.5, 8);
        mesh.colors = Some((0..mesh.positions.len()).map(|at| [at as u8, 10, 20, 255]).collect());
        mesh.slots = vec![MaterialSlot::opaque("stone"), MaterialSlot::opaque("glass")];
        let half = mesh.indices.len() / 2;
        mesh.triangle_slots = (0..mesh.indices.len()).map(|at| u8::from(at >= half)).collect();
        let stone = ImportedMaterial {
            name: "stone".into(),
            base_color: Vec4::new(0.5, 0.25, 0.75, 1.0),
            metallic: 0.25,
            roughness: 0.5,
            normal_strength: 0.5,
            clearcoat: 0.5,
            clearcoat_roughness: 0.25,
            uv_scale: Vec2::splat(4.0),
            base_color_map: Some(0),
            normal_map: Some(1),
            ..Default::default()
        };
        let glass = ImportedMaterial { name: "glass".into(), metallic: 0.0, opacity: 0.25, filled: 1.0, ior: 1.25, two_sided: true, ..Default::default() };
        let image = |name: &str, color: u8| ImportedImage { name: name.into(), width: 2, height: 1, pixels: vec![color, 1, 2, 255, 9, color, 7, 255] };
        (mesh, vec![stone, glass], vec![image("color", 40), image("bumps", 90)])
    }

    #[test]
    fn what_is_written_is_read_as_it_was() {
        let (mesh, materials, images) = painted();
        let extras = json!({ "from": "a test" });
        let bytes = glb(&Export { name: "ball", mesh: &mesh, materials: &materials, images: &images, extras: Some(&extras) }).unwrap();
        assert_eq!(extras_of(&bytes), Some(extras));
        let model = import("ball.glb", &bytes, &NoFiles).unwrap();
        assert_eq!(model.warnings, Vec::<String>::new());
        assert_eq!(model.materials, materials);
        assert_eq!(model.images.iter().map(|image| &image.pixels).collect::<Vec<_>>(), images.iter().map(|image| &image.pixels).collect::<Vec<_>>());
        let read = &model.meshes[0].mesh;
        assert_eq!(read.indices.len(), mesh.indices.len());
        let corners = |mesh: &TriMesh| -> Vec<(Vec3, Vec2, [u8; 4])> {
            let of = |corner: &u32| (mesh.positions[*corner as usize], mesh.uvs[*corner as usize], mesh.colors.as_ref().unwrap()[*corner as usize]);
            mesh.indices.iter().flatten().map(of).collect()
        };
        assert_eq!(corners(read), corners(&mesh));
    }

    #[test]
    fn bones_come_back_with_their_names() {
        let (mut mesh, materials, _) = painted();
        let joint = |name: &str, parent, x: f32| Joint {
            name: name.into(),
            parent,
            rest: Placement { translation: Vec3::X * x, rotation: Quat::from_rotation_y(0.5), scale: Vec3::ONE },
        };
        let bone = |joint| Bone { joint, bind: Affine3A::from_translation(Vec3::Y * joint as f32), low: Vec3::ONE, high: Vec3::ZERO };
        mesh.rig = Some(Arc::new(Rig { joints: vec![joint("a", None, 1.0), joint("b", Some(0), 2.0)], bones: vec![bone(0), bone(1)], ..Default::default() }));
        mesh.influences = (0..mesh.positions.len()).map(|at| Influence::stiff((at % 2) as u8)).collect();
        let bytes = glb(&Export { name: "ball", mesh: &mesh, materials: &materials, images: &[], extras: None }).unwrap();
        let model = import("ball.glb", &bytes, &NoFiles).unwrap();
        assert_eq!(extras_of(&bytes), None);
        let names: Vec<_> = model.skins[0].joints.iter().map(|(node, _)| model.nodes[*node].name.as_str()).collect();
        assert_eq!(names, ["a", "b"]);
        assert!(model.skins[0].joints[1].1.abs_diff_eq(Affine3A::from_translation(Vec3::Y), 1e-6));
        assert_eq!(model.meshes[0].mesh.influences.iter().filter(|one| one.bones[0] == 1).count() > 4, true);
    }

    #[test]
    fn more_meshes_have_nodes_of_their_own() {
        let (mesh, materials, images) = painted();
        let mut beside = mesh.clone();
        beside.positions.iter_mut().for_each(|p| *p += Vec3::X * 3.0);
        beside.indices.truncate(4);
        beside.triangle_slots.truncate(4);
        let export = Export { name: "wall", mesh: &mesh, materials: &materials, images: &images, extras: None };
        let model = import("wall.glb", &glb_with(&export, &[("rubble", &beside)]).unwrap(), &NoFiles).unwrap();
        assert_eq!(model.warnings, Vec::<String>::new());
        let seen: Vec<_> = model.nodes.iter().map(|node| (node.name.as_str(), model.meshes[node.mesh.unwrap()].mesh.indices.len())).collect();
        assert_eq!(seen, [("wall", mesh.indices.len()), ("rubble", 4)]);
        beside.slots.pop();
        beside.triangle_slots.fill(0);
        assert!(matches!(glb_with(&export, &[("rubble", &beside)]), Err(ExportError::Materials { .. })));
    }

    #[test]
    fn a_damaged_mesh_is_refused() {
        let (mesh, materials, _) = painted();
        let short = Export { name: "ball", mesh: &mesh, materials: &materials[..1], images: &[], extras: None };
        assert_eq!(glb(&short), Err(ExportError::Materials { slots: 2, materials: 1 }));
        assert_eq!(extras_of(b"glTF"), None);
    }
}
