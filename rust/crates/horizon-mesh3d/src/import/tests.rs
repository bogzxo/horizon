use std::cell::RefCell;
use std::collections::HashMap;
use std::io::Cursor;

use glam::{Vec2, Vec3};
use serde_json::{Value, json};

use super::*;
use crate::rig;

/// Files in memory. Also remembers what was asked for.
#[derive(Default)]
struct Files {
    files: HashMap<String, Vec<u8>>,
    asked: RefCell<Vec<String>>,
    folder: &'static str,
}
impl Files {
    fn with(files: &[(&str, &[u8])]) -> Self {
        Self {
            files: files.iter().map(|(name, bytes)| (name.to_string(), bytes.to_vec())).collect(),
            ..Default::default()
        }
    }
}
impl ImportFiles for Files {
    fn read(&self, path: &str) -> std::io::Result<Vec<u8>> {
        self.asked.borrow_mut().push(path.into());
        self.files.get(path).cloned().ok_or_else(|| std::io::ErrorKind::NotFound.into())
    }
    fn folder(&self) -> &str {
        self.folder
    }
}

fn glb(json: &Value, blob: &[u8]) -> Vec<u8> {
    let mut text = json.to_string().into_bytes();
    text.resize(text.len().next_multiple_of(4), b' ');
    let mut blob = blob.to_vec();
    blob.resize(blob.len().next_multiple_of(4), 0);
    let mut bytes = b"glTF".to_vec();
    for word in [2, (12 + 8 + text.len() + 8 + blob.len()) as u32, text.len() as u32, u32::from_le_bytes(*b"JSON")] {
        bytes.extend(word.to_le_bytes());
    }
    bytes.extend(text);
    bytes.extend((blob.len() as u32).to_le_bytes());
    bytes.extend(b"BIN\0");
    bytes.extend(blob);
    bytes
}

fn floats(values: &[f32]) -> Vec<u8> {
    values.iter().flat_map(|v| v.to_le_bytes()).collect()
}

fn png(width: u32, height: u32, pixel: [u8; 4]) -> Vec<u8> {
    let mut bytes = Cursor::new(vec![]);
    image::RgbaImage::from_pixel(width, height, image::Rgba(pixel))
        .write_to(&mut bytes, image::ImageFormat::Png)
        .unwrap();
    bytes.into_inner()
}

/// A square of two triangles: positions, UVs, then 16-bit indices.
fn square() -> (Value, Vec<u8>) {
    let mut blob = floats(&[0., 0., 0., 1., 0., 0., 1., 1., 0., 0., 1., 0.]);
    blob.extend(floats(&[0., 1., 1., 1., 1., 0., 0., 0.]));
    blob.extend([0u16, 1, 2, 0, 2, 3].iter().flat_map(|i| i.to_le_bytes()));
    let json = json!({
        "asset": {"version": "2.0"},
        "buffers": [{"byteLength": blob.len()}],
        "bufferViews": [
            {"buffer": 0, "byteOffset": 0, "byteLength": 48},
            {"buffer": 0, "byteOffset": 48, "byteLength": 32},
            {"buffer": 0, "byteOffset": 80, "byteLength": 12},
        ],
        "accessors": [
            {"bufferView": 0, "componentType": 5126, "count": 4, "type": "VEC3", "min": [0, 0, 0], "max": [1, 1, 0]},
            {"bufferView": 1, "componentType": 5126, "count": 4, "type": "VEC2"},
            {"bufferView": 2, "componentType": 5123, "count": 6, "type": "SCALAR"},
        ],
        "materials": [{"name": "Paint"}],
        "meshes": [{"name": "Square", "primitives": [{"attributes": {"POSITION": 0, "TEXCOORD_0": 1}, "indices": 2, "material": 0}]}],
        "nodes": [{"mesh": 0}],
        "scenes": [{"nodes": [0]}],
        "scene": 0,
    });
    (json, blob)
}

/// A small GLB kept in memory: a sparse lid displacement, a dense smile and an animated pair of weights.
fn face_shapes(interpolation: &str) -> (Value, Vec<u8>) {
    let (mut doc, mut bytes) = square();
    let mut view = |data: &[u8]| {
        bytes.resize(bytes.len().next_multiple_of(4), 0);
        let start = bytes.len();
        bytes.extend_from_slice(data);
        let views = doc["bufferViews"].as_array_mut().unwrap();
        let index = views.len();
        views.push(json!({"buffer": 0, "byteOffset": start, "byteLength": data.len()}));
        index
    };
    let sparse_indices = view(&[2]);
    let sparse_values = view(&floats(&[0.0, 0.0, 0.2]));
    let smile = view(&floats(&[0.0, 0.1, 0.0].repeat(4)));
    let times = view(&floats(&[0.0, 2.0]));
    let values: &[f32] = if interpolation == "CUBICSPLINE" {
        // The incoming tangents, values and outgoing tangents of each key.
        &[0.0, 0.0, -0.25, 0.5, 0.0, 0.0, 0.0, 0.0, 1.25, -0.5, 0.0, 0.0]
    } else {
        &[-0.25, 0.5, 1.25, -0.5]
    };
    let weights = view(&floats(values));
    doc["buffers"][0]["byteLength"] = json!(bytes.len());
    doc["accessors"].as_array_mut().unwrap().extend([
        json!({"componentType": 5126, "count": 4, "type": "VEC3",
            "sparse": {"count": 1, "indices": {"bufferView": sparse_indices, "componentType": 5121},
                "values": {"bufferView": sparse_values}}}),
        json!({"bufferView": smile, "componentType": 5126, "count": 4, "type": "VEC3"}),
        json!({"bufferView": times, "componentType": 5126, "count": 2, "type": "SCALAR", "min": [0], "max": [2]}),
        json!({"bufferView": weights, "componentType": 5126, "count": values.len(), "type": "SCALAR"}),
    ]);
    doc["meshes"][0]["extras"]["targetNames"] = json!(["Upper Lid", "Smile"]);
    doc["meshes"][0]["weights"] = json!([0.1, 0.0]);
    doc["meshes"][0]["primitives"][0]["targets"] = json!([{"POSITION": 3}, {"POSITION": 4}]);
    doc["nodes"][0]["weights"] = json!([0.3, 0.2]);
    doc["animations"] = json!([{
        "name": "Expression",
        "samplers": [{"input": 5, "output": 6, "interpolation": interpolation}],
        "channels": [{"sampler": 0, "target": {"node": 0, "path": "weights"}}],
    }]);
    (doc, bytes)
}

#[test]
fn glb_imports_sparse_named_shapes_and_animated_weights() {
    for interpolation in ["STEP", "LINEAR", "CUBICSPLINE"] {
        let (doc, binary) = face_shapes(interpolation);
        let model = load(&doc, &binary).unwrap();
        check(&model);
        let targets = &model.meshes[0].mesh.morphs;
        assert_eq!(targets.iter().map(|target| target.name.as_str()).collect::<Vec<_>>(), ["Upper Lid", "Smile"]);
        assert_eq!(targets[0].weight, 0.1);
        assert_eq!(targets[0].vertices.len(), 1);
        assert_eq!(targets[0].delta(2).unwrap().position, Vec3::Z * 0.2);
        assert_eq!(targets[0].delta(0), None);
        assert_eq!(targets[1].vertices.len(), 4);
        assert_eq!(model.morph_weights.get(&0).unwrap(), &[0.3, 0.2]);

        let [clip] = &model.clips[..] else { panic!("expected one animation"); };
        assert_eq!((clip.name.as_str(), clip.seconds), ("Expression", 2.0));
        let [(0, rig::Track::Morph { name: lid, keys: first }), (0, rig::Track::Morph { name: smile, keys: second })] =
            &clip.tracks[..] else { panic!("expected one scalar track per target"); };
        assert_eq!((lid.as_str(), smile.as_str()), ("Upper Lid", "Smile"));
        let middle = if interpolation == "STEP" { [-0.25, 0.5] } else { [0.5, 0.0] };
        assert_eq!([first.at_time(1.0).unwrap(), second.at_time(1.0).unwrap()], middle);
        assert_eq!(first.at_time(2.0), Some(1.25));

        let defaults = &model.morph_weights[&0];
        let rig = rig::Rig {
            joints: vec![rig::Joint { name: "Face".into(), parent: None, rest: rig::Placement::IDENTITY }],
            clips: model.clips.clone(),
            morphs: targets.iter().zip(defaults).map(|(target, &weight)| crate::morph::Binding {
                node: 0, name: target.name.clone(), source: target.name.clone(), weight, reach: 0.2, room: None,
            }).collect(),
            ..rig::Rig::default()
        };
        assert!(rig.is_sound());
        let mut weights = Vec::new();
        rig.sample_shapes(None, 0.0, &mut weights);
        assert_eq!(weights, [0.3, 0.2]);
        rig.sample_shapes(Some(clip), 1.0, &mut weights);
        assert_eq!(weights, middle);
        assert_eq!(rig.shape_key("Smile"), Ok(1));
        assert_eq!(rig.shape_key("Missing Brow").unwrap_err().to_string(), "this model has no shape key \"Missing Brow\"");

        let motion = import_motion("face.glb", &glb(&doc, &binary), &NoFiles).unwrap();
        assert!(motion.meshes.is_empty());
        assert_eq!(motion.clips, model.clips);
    }
}

/// The model as it was before there were shape keys, and a warning that says why they are missing.
#[track_caller]
fn stands_without_shapes(doc: &Value, binary: &[u8], says: [&str; 2]) {
    let model = load(doc, binary).unwrap();
    check(&model);
    let mesh = &model.meshes[0].mesh;
    assert_eq!((mesh.positions.len(), mesh.morphs.len()), (4, 0));
    let warned = model.warnings.iter().any(|warning| says.iter().all(|part| warning.contains(part)));
    assert!(warned, "{:?}", model.warnings);
}

#[test]
fn a_mesh_with_invalid_shape_deltas_is_imported_without_them() {
    let (mut doc, binary) = face_shapes("LINEAR");
    doc["accessors"][3]["count"] = json!(3);
    stands_without_shapes(&doc, &binary, ["Upper Lid", "deltas"]);
    // Packed deltas, as KHR_mesh_quantization allows.
    let (mut doc, binary) = face_shapes("LINEAR");
    doc["accessors"][4]["componentType"] = json!(5122);
    stands_without_shapes(&doc, &binary, ["Smile", "floating point"]);
}

#[test]
fn a_clip_with_unusable_shape_weights_keeps_the_rest_of_the_model() {
    let (mut doc, binary) = face_shapes("LINEAR");
    doc["accessors"][6]["count"] = json!(3);
    let model = load(&doc, &binary).unwrap();
    assert_eq!(model.meshes[0].mesh.morphs.len(), 2);
    assert!(model.clips[0].tracks.is_empty());
    assert!(model.warnings.iter().any(|warning| warning.contains("Expression") && warning.contains("not animated")), "{:?}", model.warnings);
}

#[test]
fn a_mesh_with_too_many_shape_keys_is_imported_without_them() {
    let (mut doc, binary) = face_shapes("LINEAR");
    let limit = crate::morph::MAX_TARGETS;
    doc["meshes"][0]["primitives"][0]["targets"] = json!(vec![json!({"POSITION": 3}); limit + 1]);
    stands_without_shapes(&doc, &binary, [&limit.to_string(), &(limit + 1).to_string()]);
}

fn load(json: &Value, blob: &[u8]) -> Result<ImportedModel, ImportError> {
    import("a.glb", &glb(json, blob), &NoFiles)
}

/// The square with one value of its JSON changed.
fn changed(path: &str, value: Value) -> Result<ImportedModel, ImportError> {
    let (mut json, blob) = square();
    let (parent, name) = path.rsplit_once('/').unwrap();
    let parent = json.pointer_mut(parent).unwrap();
    match parent.as_array_mut() {
        Some(list) => list[name.parse::<usize>().unwrap()] = value,
        None => parent[name] = value,
    }
    load(&json, &blob)
}

fn check(model: &ImportedModel) {
    for mesh in &model.meshes {
        mesh.mesh.validate().unwrap();
        assert_eq!(mesh.slot_materials.len(), mesh.mesh.slots.len());
        assert!(mesh.slot_materials.iter().flatten().all(|m| *m < model.materials.len()));
        assert!(mesh.mesh.normals.iter().all(|n| (n.length() - 1.0).abs() < 1e-3));
        assert!(mesh.mesh.uvs.iter().all(|uv| uv.is_finite()));
    }
    for (index, node) in model.nodes.iter().enumerate() {
        assert!(node.parent.is_none_or(|p| p < index) && node.mesh.is_none_or(|m| m < model.meshes.len()));
        assert!(node.transform.is_finite());
    }
    for material in &model.materials {
        let maps = [material.base_color_map, material.normal_map, material.orm_map, material.emissive_map];
        assert!(maps.iter().flatten().all(|i| *i < model.images.len()));
    }
    assert!(model.images.iter().all(|i| i.pixels.len() == i.width as usize * i.height as usize * 4));
}

#[test]
fn gltf_nodes_keep_their_hierarchy() {
    let (mut json, blob) = square();
    // Children stand before their parents in the file, and one tree is not in the scene.
    json["nodes"] = json!([
        {"name": "Hand", "mesh": 0, "scale": [2, 2, 2]},
        {"name": "Arm", "children": [0], "rotation": [0, 0, 0.70710677, 0.70710677]},
        {"name": "Body", "children": [3, 1], "translation": [10, 0, 0]},
        {"name": "Head", "mesh": 0, "matrix": [1,0,0,0, 0,1,0,0, 0,0,1,0, 0,5,0,1]},
        {"name": "Elsewhere", "children": [5]},
        {},
    ]);
    json["scenes"] = json!([{"nodes": [4]}, {"nodes": [2]}]);
    json["scene"] = json!(1);
    let model = load(&json, &blob).unwrap();
    check(&model);
    let found: Vec<_> =
        model.nodes.iter().map(|n| (n.name.as_str(), n.parent.map(|p| model.nodes[p].name.as_str()), n.mesh)).collect();
    assert_eq!(
        found,
        [
            ("Body", None, None),
            ("Head", Some("Body"), Some(0)),
            ("Arm", Some("Body"), None),
            ("Hand", Some("Arm"), Some(0))
        ]
    );
    let world = |name: &str| {
        let mut at = model.nodes.iter().position(|n| n.name == name);
        let mut whole = Affine3A::IDENTITY;
        while let Some(node) = at.map(|at| &model.nodes[at]) {
            whole = node.transform * whole;
            at = node.parent;
        }
        whole
    };
    assert!((world("Hand").transform_point3(Vec3::X) - Vec3::new(10., 2., 0.)).length() < 1e-5);
    assert!((world("Head").transform_point3(Vec3::ZERO) - Vec3::new(10., 5., 0.)).length() < 1e-5);

    // Without a scene every tree counts.
    json.as_object_mut().unwrap().remove("scene");
    json.as_object_mut().unwrap().remove("scenes");
    let all = load(&json, &blob).unwrap();
    assert_eq!(all.nodes.len(), 6);
    assert!(all.nodes.iter().any(|n| n.name == "Node 5"));
}

#[test]
fn node_trees_that_are_none_are_errors() {
    for nodes in [
        json!([{"children": [0]}]),
        json!([{"children": [1]}, {"children": [2]}, {"children": [1]}]),
        json!([{}, {"children": [2]}, {"children": [1]}]),
        json!([{"children": [2]}, {"children": [2]}, {}]),
        json!([{"children": [7]}]),
        json!([{"mesh": 9}]),
        json!([{"translation": [1e39, 0, 0]}]),
    ] {
        assert!(matches!(changed("/nodes", nodes.clone()), Err(ImportError::Damaged { .. })), "{nodes}");
    }
    // Deep trees take no stack.
    let deep: Vec<_> = (0..50_000).map(|i| if i < 49_999 { json!({"children": [i + 1]}) } else { json!({}) }).collect();
    assert_eq!(changed("/nodes", deep.into()).unwrap().nodes.len(), 50_000);
}

#[test]
fn obj_polygons_triangulate() {
    let text = "\
mtllib a.mtl
v 0 0 0
v 2 0 0
v 2 1 0
v 1 1 0
v 1 3 0
v 0 3 0
vt 0 0
vt 1 0.25
o L
usemtl red
f 1/1 2/2 3/2 4/1 5 6
o Quad and \\
triangle
f -6 -5 -4
usemtl blue
f 1 2 3 \\
  4
usemtl red
f 4 5 6
o Empty
";
    let files = Files::with(&[("a.mtl", b"newmtl red\nKd 1 0 0\nnewmtl blue\nKd 0 0 1\nPm 1\nd 0.5\n")]);
    let model = import("a.obj", text.as_bytes(), &files).unwrap();
    check(&model);
    assert_eq!(model.warnings, Vec::<String>::new());
    assert_eq!(model.meshes.len(), 2);
    let area = |mesh: &TriMesh| -> Vec3 {
        mesh.indices
            .iter()
            .map(|t| t.map(|v| mesh.positions[v as usize]))
            .map(|[a, b, c]| (b - a).cross(c - a) / 2.0)
            .sum()
    };
    let l = &model.meshes[0];
    assert_eq!((l.name.as_str(), l.mesh.indices.len()), ("L", 4));
    assert!((area(&l.mesh) - Vec3::Z * 4.0).length() < 1e-5);
    let corner = l.mesh.positions.iter().position(|p| *p == Vec3::new(2., 0., 0.)).unwrap();
    assert_eq!(l.mesh.uvs[corner], Vec2::new(1.0, 0.75));

    let both = &model.meshes[1];
    assert_eq!((both.name.as_str(), both.mesh.indices.len()), ("Quad and  triangle", 4));
    assert_eq!(both.mesh.triangle_slots, [0, 1, 1, 0]);
    assert_eq!(both.slot_materials, [Some(0), Some(1)]);
    assert!(both.mesh.normals.iter().all(|n| (*n - Vec3::Z).length() < 1e-5));
    assert_eq!(model.materials[0].base_color, Vec4::new(1., 0., 0., 1.));
    assert_eq!((model.materials[1].metallic, model.materials[1].opacity), (1.0, 0.5));
}

#[test]
fn obj_faces_that_cross_themselves_are_named() {
    let text = "v 0 0 0\nv 1 1 0\nv 1 0 0\nv 0 1 0\nf 1 2 3\nf 1 2 3 4\n";
    let model = import("a.obj", text.as_bytes(), &NoFiles).unwrap();
    check(&model);
    assert!(model.warnings.len() == 1 && model.warnings[0].contains("line 6"), "{:?}", model.warnings);
}

#[test]
fn obj_corners_without_a_uv_colour_or_normal_mix_nothing_up() {
    let text = "v 0 0 0 1 0 0\nv 1 0 0\nv 0 1 0 0 0 1\nv 0 0 1\nvt 0.5 0.5\nvn 0 0 1\nf 1//1 2/1 3\nf 1 3 4\n";
    let model = import("a.obj", text.as_bytes(), &NoFiles).unwrap();
    check(&model);
    let mesh = &model.meshes[0].mesh;
    let colors = mesh.colors.as_ref().unwrap();
    for (at, position) in mesh.positions.iter().enumerate() {
        let color = match position.to_array() {
            [0., 0., 0.] => [255, 0, 0, 255],
            [0., 1., 0.] => [0, 0, 255, 255],
            _ => [255; 4],
        };
        assert_eq!(colors[at], color);
        assert_eq!(mesh.uvs[at], if *position == Vec3::X { Vec2::new(0.5, 0.5) } else { Vec2::new(0., 1.) });
    }
}

#[test]
fn damaged_obj_files_name_the_line() {
    for (text, line) in [
        ("v 0 0", 1),
        ("v 0 0 x", 1),
        ("v nan 0 0", 1),
        ("v 0 0 1e99", 1),
        ("vt", 1),
        ("v 0 0 0\nf 1 1", 2),
        ("v 0 0 0\nf 1 1 2", 2),
        ("v 0 0 0\nf 1 1 0", 2),
        ("v 0 0 0\n\n# x\nf 1 1 -2", 4),
        ("v 0 0 0\nf 1/1 1 1", 2),
        ("v 0 0 0\nf 1/-1 1 1", 2),
        ("v 0 0 0\nf 1//-9223372036854775808 1 1", 2),
        ("v 0 0 0\nf 99999999999999999999 1 1", 2),
        ("v 0 0 0\nf 1/1/1/1 1 1", 2),
        ("usemtl", 1),
    ] {
        let error = import("a.obj", text.as_bytes(), &NoFiles).unwrap_err().to_string();
        assert!(error.contains(&format!("line {line}:")), "{text:?}: {error}");
    }
    // `tobj` alone panics on the colours, and refuses the whole library for the others.
    let mtl = b"Kd 1 1 1\nnewmtl a\nKd 1 2\nKd\nKe x\nNs\nd z\nmap_Kd\nnewmtl b\nKd 0.5\nillum x\n";
    let model = import("a.obj", b"mtllib a.mtl\nv 0 0 0\n", &Files::with(&[("a.mtl", mtl)])).unwrap();
    assert_eq!(model.materials.len(), 2);
    assert_eq!(model.materials[1].base_color, Vec4::new(0.5, 0.5, 0.5, 1.0));
    assert_eq!(model.warnings.len(), 6, "{:?}", model.warnings);
}

#[test]
fn mtl_textures_come_along() {
    let mtl = b"newmtl m\nmap_Kd -s 1 1 1 tex\\a b.png\nmap_d tex/a b.png\nnorm n.png\nmap_Pr r.png\nmap_Ke gone.png\nnewmtl unused\nmap_Kd big.png\n";
    let files = Files::with(&[
        ("my lib.mtl", mtl),
        ("tex/a b.png", &png(2, 2, [1, 2, 3, 4])),
        ("n.png", &png(1, 1, [128, 128, 255, 255])),
        ("r.png", &png(1, 1, [77, 0, 0, 255])),
    ]);
    let model = import(
        "a.obj",
        b"mtllib my lib.mtl\nv 0 0 0\nv 1 0 0\nv 0 1 0\nusemtl m\nf 1 2 3\nusemtl what\nf 1 2 3\n",
        &files,
    )
    .unwrap();
    check(&model);
    let material = &model.materials[0];
    assert_eq!(&model.images[material.base_color_map.unwrap()].pixels[..4], [1, 2, 3, 4]);
    assert_eq!(model.images[material.orm_map.unwrap()].pixels, [255, 77, 255, 255]);
    assert_eq!((material.roughness, material.metallic, material.alpha_cutout), (1.0, 0.0, 0.5));
    assert!(material.normal_map.is_some() && material.emissive_map.is_none());
    assert_eq!(model.warnings.len(), 2, "{:?}", model.warnings);
    assert!(!files.asked.borrow().contains(&"big.png".into()));
}

#[test]
fn paths_out_of_the_folder_are_errors_and_never_read() {
    let files = Files::default();
    for path in ["../a", "%2e%2e/a", "/etc/passwd", "C:/a", "file:///a", "http://x/a", "a/../../b", "..\\a"] {
        let (mut json, _) = square();
        json["buffers"] = json!([{"byteLength": 92, "uri": path}]);
        assert!(
            matches!(import("a.gltf", json.to_string().as_bytes(), &files), Err(ImportError::Damaged { .. })),
            "{path}"
        );
        let (mut json, blob) = square();
        json["images"] = json!([{"uri": path}]);
        json["textures"] = json!([{"source": 0}]);
        json["materials"] = json!([{"pbrMetallicRoughness": {"baseColorTexture": {"index": 0}}}]);
        assert!(matches!(import("a.glb", &glb(&json, &blob), &files), Err(ImportError::Damaged { .. })), "{path}");
        if !path.contains('%') {
            assert!(import("a.obj", format!("mtllib {path}").as_bytes(), &files).is_err(), "{path}");
        }
    }
    assert!(files.asked.borrow().is_empty());
}

#[test]
fn a_model_may_use_its_project_and_nothing_above_it() {
    let picture = png(1, 1, [9, 9, 9, 255]);
    let (json, blob) = square();
    let gltf = |uri: &str| {
        let mut json = json.clone();
        json["buffers"][0]["uri"] = json!("../data/a%20b.bin");
        json["images"] = json!([{"uri": uri}]);
        json["textures"] = json!([{"source": 0}]);
        json["materials"] = json!([{"pbrMetallicRoughness": {"baseColorTexture": {"index": 0}}}]);
        json.to_string().into_bytes()
    };
    let mtl = b"newmtl m\nmap_Kd ../textures/a.png\nmap_d ..\\textures\\a.png\n";
    let obj = |library: &str| format!("mtllib {library}\nusemtl m\nv 0 0 0\nv 1 0 0\nv 0 1 0\nf 1 2 3\n").into_bytes();
    let files = |folder| Files {
        folder,
        ..Files::with(&[
            ("art/data/a b.bin", &blob),
            ("art/textures/a.png", &picture),
            ("m.mtl", mtl),
            ("art/models/m.mtl", mtl),
        ])
    };
    let project = files("art/models");
    for (name, bytes) in [("art/models/a.gltf", gltf("../textures/a.png")), ("art/models/a.obj", obj("m.mtl"))] {
        let model = import(name, &bytes, &project).unwrap();
        check(&model);
        assert_eq!((model.images.len(), model.warnings.len()), (1, 0), "{name}: {:?}", model.warnings);
        // The same model with its own folder as the limit.
        assert!(matches!(import(name, &bytes, &files("")), Err(ImportError::Damaged { .. })), "{name}");
    }
    let library = import("art/models/a.obj", &obj("../../art/models/m.mtl"), &project).unwrap();
    assert_eq!(library.materials[0].alpha_cutout, 0.5);
    let project = files("art/models");
    for path in ["../../../a", "../../../../a", "..\\..\\..\\a", "/a", "C:/a"] {
        assert!(matches!(import("a.gltf", &gltf(path), &project), Err(ImportError::Damaged { .. })), "{path}");
        assert!(matches!(import("a.obj", &obj(path), &project), Err(ImportError::Damaged { .. })), "{path}");
    }
    assert!(project.asked.borrow().iter().all(|path| path == "art/data/a b.bin"), "{:?}", project.asked);
}

#[test]
fn single_pictures_are_read_and_packed() {
    let grey = |size, value| read_image("a.png", &png(size, size, [value, 1, 2, 3])).unwrap();
    assert_eq!(grey(2, 7).pixels[..4], [7, 1, 2, 3]);
    let packed = pack_orm("orm", [None, Some(grey(1, 50)), Some(grey(2, 60))]).unwrap().unwrap();
    assert_eq!((packed.width, packed.name.as_str(), &packed.pixels[..4]), (2, "orm", &[255, 50, 60, 255][..]));
    assert_eq!(pack_orm("orm", [None, None, None]).unwrap(), None);
    let error = read_image("a.png", b"nothing").unwrap_err().to_string();
    assert!(error.contains("isn't a PNG or JPEG"), "{error}");
}

#[test]
fn wrong_offsets_and_huge_counts_are_errors() {
    let huge = json!(u64::MAX);
    for (path, value) in [
        ("/accessors/0/count", json!(5)),
        ("/accessors/0/count", huge.clone()),
        ("/accessors/0/byteOffset", json!(1)),
        ("/accessors/0/byteOffset", huge.clone()),
        ("/accessors/0/componentType", json!(1)),
        ("/accessors/0/type", json!("VEC2")),
        ("/accessors/0/type", json!("X")),
        ("/accessors/0/bufferView", json!(99)),
        ("/accessors/2/count", huge.clone()),
        ("/accessors/2/componentType", json!(5126)),
        ("/accessors/2/byteOffset", json!(2)),
        ("/bufferViews/0/buffer", json!(1)),
        ("/bufferViews/0/byteLength", json!(47)),
        ("/bufferViews/0/byteLength", huge.clone()),
        ("/bufferViews/2/byteOffset", huge.clone()),
        ("/bufferViews/0/byteStride", json!(1)),
        ("/bufferViews/0/byteStride", json!(16)),
        ("/buffers/0/byteLength", json!(1000)),
        ("/buffers/0/byteLength", huge),
        ("/meshes/0/primitives/0/indices", json!(3)),
        ("/meshes/0/primitives/0/attributes/POSITION", json!(9)),
        ("/meshes/0/primitives/0/material", json!(1)),
        ("/meshes/0/primitives/0/mode", json!(9)),
        ("/scene", json!(3)),
        ("/scenes/0/nodes", json!([4])),
    ] {
        assert!(changed(path, value.clone()).is_err(), "{path} = {value}");
    }
    // An index past the last vertex.
    let (json, mut blob) = square();
    blob[80] = 4;
    assert!(load(&json, &blob).is_err());
    // A position that is no number.
    let (json, mut blob) = square();
    blob[..4].copy_from_slice(&f32::NAN.to_le_bytes());
    assert!(load(&json, &blob).is_err());
}

#[test]
fn a_small_file_cannot_ask_for_much() {
    // No data at all stands behind an accessor without a view, which means zeros.
    let (mut json, blob) = square();
    json["accessors"][0] = json!({"componentType": 5126, "count": 4_000_000_000u64, "type": "VEC3"});
    json["accessors"][1] = json!({"componentType": 5126, "count": 4_000_000_000u64, "type": "VEC2"});
    json["meshes"][0]["primitives"][0].as_object_mut().unwrap().remove("indices");
    assert!(load(&json, &blob).unwrap_err().to_string().contains("more elements than the file has bytes"));
}

#[test]
fn a_list_drawn_again_and_again_is_refused() {
    let (mut json, mut blob) = square();
    blob.extend(vec![0u8; 600_000]);
    json["buffers"][0]["byteLength"] = json!(blob.len());
    json["bufferViews"][2]["byteLength"] = json!(600_000);
    json["accessors"][2]["count"] = json!(300_000);
    let primitive = json["meshes"][0]["primitives"][0].clone();
    json["meshes"][0]["primitives"] = vec![primitive; 1000].into();
    assert!(load(&json, &blob).is_err());
}

#[test]
fn a_picture_that_lies_about_its_size_is_left_out() {
    let mut lie = png(1, 1, [0; 4]);
    lie[16..24].copy_from_slice(&[0, 0, 0x40, 0, 0, 0, 0x40, 0]);
    let (json, blob) = textured(&lie);
    let model = load(&json, &blob).unwrap();
    assert!(model.images.is_empty() && !model.warnings.is_empty());
}

/// The square with one picture inside its buffer.
fn textured(picture: &[u8]) -> (Value, Vec<u8>) {
    let (mut json, mut blob) = square();
    let at = blob.len();
    blob.extend(picture);
    json["buffers"][0]["byteLength"] = json!(blob.len());
    json["bufferViews"]
        .as_array_mut()
        .unwrap()
        .push(json!({"buffer": 0, "byteOffset": at, "byteLength": picture.len()}));
    json["images"] = json!([{"bufferView": 3, "mimeType": "image/png"}]);
    json["textures"] = json!([{"source": 0}, {}]);
    json["materials"] = json!([{"pbrMetallicRoughness": {"baseColorTexture": {"index": 0}}}]);
    (json, blob)
}

#[test]
fn accessors_of_every_kind_are_read() {
    // A byte and a short of padding between rows, normalised colours, and one element replaced.
    let mut blob = vec![];
    for (x, y) in [(0i16, 0i16), (32767, 0), (32767, 32767), (0, 32767)] {
        [x, y, 0, 99].iter().for_each(|v| blob.extend(v.to_le_bytes()));
    }
    [[255u8, 0, 0, 7], [0, 255, 0, 7], [0, 0, 255, 7], [51, 51, 51, 7]].iter().for_each(|c| blob.extend(c));
    blob.extend([2, 0, 0, 0]);
    [32767i16, 32767, 32767, 0].iter().for_each(|v| blob.extend(v.to_le_bytes()));
    blob.extend([0, 1, 2, 3]);
    let json = json!({
        "asset": {"version": "2.0"},
        "extensionsRequired": ["KHR_mesh_quantization"], "extensionsUsed": ["KHR_mesh_quantization"],
        "buffers": [{"byteLength": blob.len()}],
        "bufferViews": [
            {"buffer": 0, "byteLength": 32, "byteStride": 8},
            {"buffer": 0, "byteOffset": 32, "byteLength": 16, "byteStride": 4},
            {"buffer": 0, "byteOffset": 48, "byteLength": 4},
            {"buffer": 0, "byteOffset": 52, "byteLength": 8},
            {"buffer": 0, "byteOffset": 60, "byteLength": 4},
        ],
        "accessors": [
            {"bufferView": 0, "componentType": 5122, "normalized": true, "count": 4, "type": "VEC3",
             "sparse": {"count": 1, "indices": {"bufferView": 2, "componentType": 5121}, "values": {"bufferView": 3}}},
            {"bufferView": 1, "componentType": 5121, "normalized": true, "count": 4, "type": "VEC3"},
            {"bufferView": 4, "componentType": 5121, "count": 4, "type": "SCALAR"},
        ],
        "meshes": [{"primitives": [
            {"attributes": {"POSITION": 0, "COLOR_0": 1}, "indices": 2, "mode": 5},
            {"attributes": {"POSITION": 0}, "indices": 2, "mode": 6},
            {"attributes": {"POSITION": 0}, "indices": 2, "mode": 1},
        ]}],
    });
    let model = load(&json, &blob).unwrap();
    check(&model);
    let mesh = &model.meshes[0].mesh;
    let points = |t: usize| mesh.indices[t].map(|v| mesh.positions[v as usize].to_array().map(|v| v as i32));
    assert_eq!(points(0), [[0, 0, 0], [1, 0, 0], [1, 1, 1]]);
    assert_eq!(points(1), [[1, 1, 1], [1, 0, 0], [0, 1, 0]]);
    assert_eq!(points(2), [[1, 0, 0], [1, 1, 1], [0, 0, 0]]);
    assert_eq!(points(3), [[1, 1, 1], [0, 1, 0], [0, 0, 0]]);
    let colors = mesh.colors.as_ref().unwrap();
    assert_eq!(mesh.indices[0].map(|v| colors[v as usize]), [[255, 0, 0, 255], [0, 255, 0, 255], [0, 0, 255, 255]]);
    assert_eq!(mesh.indices[3].map(|v| colors[v as usize]), [[255; 4]; 3]);
    assert!(model.warnings.iter().any(|w| w.contains("points or lines")));

    for (path, value) in [
        ("/accessors/0/sparse/count", json!(2)),
        ("/accessors/0/sparse/count", json!(u64::MAX)),
        ("/accessors/0/sparse/indices/byteOffset", json!(9)),
        ("/accessors/0/sparse/indices/componentType", json!(5126)),
        ("/accessors/0/count", json!(2)),
    ] {
        let mut json = json.clone();
        *json.pointer_mut(path).unwrap_or(&mut Value::Null) = value;
        if path.ends_with("byteOffset") {
            json["accessors"][0]["sparse"]["indices"]["byteOffset"] = json!(9);
        }
        assert!(load(&json, &blob).is_err(), "{path}");
    }
    // Nothing in the file says that it isn't so many, and they would take 200 GB.
    let mut json = json.clone();
    for accessor in [0, 1] {
        json["accessors"][accessor] = json!({"componentType": 5126, "count": 1u64 << 34, "type": "VEC3"});
    }
    let error = load(&json, &blob).unwrap_err().to_string();
    assert!(error.contains("more elements than the file has bytes"), "{error}");
}

#[test]
fn materials_and_textures_are_read() {
    let (mut json, blob) = textured(&png(3, 2, [10, 20, 30, 40]));
    json["materials"] = json!([
        {
            "pbrMetallicRoughness": {
                "baseColorFactor": [0.5, 2, 0.25, 0.5], "metallicFactor": 0.1, "roughnessFactor": 0.2,
                "baseColorTexture": {"index": 0, "extensions": {"KHR_texture_transform": {"scale": [4, 2]}}},
                "metallicRoughnessTexture": {"index": 0, "extensions": {"KHR_texture_transform": {"scale": [4, 2]}}},
            },
            "occlusionTexture": {"index": 0, "strength": 0.5, "extensions": {"KHR_texture_transform": {"scale": [4, 2]}}},
            "alphaMode": "MASK", "doubleSided": true, "emissiveFactor": [1, 0, 0],
            "extensions": {
                "KHR_materials_clearcoat": {"clearcoatFactor": 0.75, "clearcoatRoughnessFactor": 0.25},
                "KHR_materials_emissive_strength": {"emissiveStrength": 8},
                "KHR_materials_ior": {"ior": 1.3},
            },
        },
        {"name": "Glass", "alphaMode": "BLEND", "pbrMetallicRoughness": {"baseColorFactor": [1, 1, 1, 0.5]},
         "extensions": {"KHR_materials_transmission": {"transmissionFactor": 0.5}, "KHR_materials_unlit": {}}},
        {"pbrMetallicRoughness": {"baseColorTexture": {"index": 0, "extensions": {
            "KHR_texture_transform": {"offset": [0.5, 0], "rotation": 1.5707964, "scale": [2, 2]}}}}},
        {"pbrMetallicRoughness": {"baseColorTexture": {"index": 1}}},
        {"name": "Wine", "pbrMetallicRoughness": {"baseColorFactor": [1, 0.5, 1, 1]},
         "extensions": {"KHR_materials_transmission": {"transmissionFactor": 1}, "KHR_materials_volume": {
            "thicknessFactor": 0.02, "attenuationDistance": 0.01, "attenuationColor": [0.5, 1, 0]}}},
    ]);
    let primitive = json["meshes"][0]["primitives"][0].clone();
    let primitives: Vec<_> = [2, 0, 1, 0, 3, 4]
        .iter()
        .map(|m| {
            let mut primitive = primitive.clone();
            primitive["material"] = json!(m);
            primitive
        })
        .collect();
    json["meshes"][0]["primitives"] = primitives.into();
    let model = load(&json, &blob).unwrap();
    check(&model);
    let paint = &model.materials[0];
    assert_eq!(paint.base_color, Vec4::new(0.5, 1.0, 0.25, 0.5));
    assert_eq!((paint.metallic, paint.roughness, paint.occlusion), (0.1, 0.2, 0.5));
    assert_eq!((paint.clearcoat, paint.clearcoat_roughness, paint.ior), (0.75, 0.25, 1.3));
    assert_eq!((paint.emissive, paint.emissive_strength), (Vec3::X, 8.0));
    assert_eq!((paint.alpha_cutout, paint.opacity, paint.two_sided), (0.5, 1.0, true));
    assert_eq!(paint.uv_scale, Vec2::new(4., 2.));
    // One picture holds all three, so nothing has to be put together.
    assert_eq!((paint.base_color_map, paint.orm_map, model.images.len()), (Some(0), Some(0), 1));
    assert_eq!(
        (model.images[0].width, model.images[0].height, &model.images[0].pixels[..4]),
        (3, 2, &[10, 20, 30, 40][..])
    );
    let glass = &model.materials[1];
    assert_eq!((glass.opacity, glass.filled, glass.unlit, glass.name.as_str()), (0.25, 0.0, true, "Glass"));
    // Twice as thick as the way on which half of the red is lost.
    let wine = &model.materials[4];
    assert_eq!((wine.opacity, wine.filled, wine.base_color), (0.0, 1.0, Vec4::new(0.25, 0.5, 0.0, 1.0)));

    let mesh = &model.meshes[0];
    assert_eq!(mesh.slot_materials, [Some(2), Some(0), Some(1), Some(3), Some(4)]);
    assert_eq!(mesh.mesh.triangle_slots, [0, 0, 1, 1, 2, 2, 1, 1, 3, 3, 4, 4]);
    assert_eq!(
        mesh.mesh.slots.iter().map(|s| s.raster).collect::<Vec<_>>()[..2],
        [RasterClass::Opaque, RasterClass::Masked]
    );
    // The formula of KHR_texture_transform for (1, 1): scaled to (2, 2), a quarter turn to (2, -2), moved.
    let corner = mesh.mesh.indices[0][1] as usize;
    assert_eq!(mesh.mesh.positions[corner], Vec3::X);
    assert!((mesh.mesh.uvs[corner] - Vec2::new(2.5, -2.0)).length() < 1e-5);
}

/// An avatar says that it needs no light to programs that don't know how it is shaded, and by day it would be black.
#[test]
fn light_falls_on_avatars() {
    let (mut json, blob) = textured(&png(3, 2, [10, 20, 30, 40]));
    json["materials"] = json!([{"extensions": {"KHR_materials_unlit": {}}}]);
    for (used, unlit) in [("KHR_materials_unlit", true), ("VRM", false), ("VRMC_vrm", false)] {
        json["extensionsUsed"] = json!(["KHR_materials_unlit", used]);
        let model = import("avatar.glb", &glb(&json, &blob), &NoFiles).unwrap();
        assert_eq!(model.materials[0].unlit, unlit, "{used}");
    }
}

/// Nobody has to call a leaf one. What the file says comes first, then what it looks like, and the name only where there are no holes.
#[test]
fn light_comes_through_leaves_whatever_their_name_is() {
    let png = |pixels: &[u8]| {
        let mut picture = vec![];
        let encoder = image::codecs::png::PngEncoder::new(&mut picture);
        image::ImageEncoder::write_image(encoder, pixels, 2, 1, image::ExtendedColorType::Rgba8).unwrap();
        picture
    };
    let through = |pixels: &[u8], material: serde_json::Value| {
        let (mut json, blob) = textured(&png(pixels));
        json["materials"] = json!([material]);
        load(&json, &blob).unwrap().materials[0].translucency
    };
    let sheet = |name: &str, mode: &str, two_sided: bool, metal: f32| {
        json!({ "name": name, "alphaMode": mode, "doubleSided": two_sided, "pbrMetallicRoughness":
            {"metallicFactor": metal, "baseColorTexture": {"index": 0}} })
    };
    let holes = [0, 90, 0, 255, 0, 90, 0, 0];
    let solid = [0, 90, 0, 255, 0, 90, 0, 255];
    assert_eq!(through(&holes, sheet("dandelion_01", "MASK", true, 0.0)), 0.6);
    assert_eq!(through(&holes, sheet("celandine_01", "BLEND", true, 0.0)), 0.6);
    assert_eq!(through(&holes, sheet("Fence", "MASK", true, 1.0)), 0.0, "wire is metal");
    assert_eq!(through(&holes, sheet("Label", "MASK", false, 0.0)), 0.0, "one side is a sticker");
    assert_eq!(through(&solid, sheet("Fir needles", "OPAQUE", true, 0.0)), 0.6);
    assert_eq!(through(&solid, sheet("Bark", "OPAQUE", true, 0.0)), 0.0);
    for name in ["wood", "Hedge_Bark", "trunk.001"] {
        assert_eq!(through(&holes, sheet(name, "MASK", true, 0.0)), 0.0);
    }
    assert_eq!(through(&holes, sheet("boxwood", "MASK", true, 0.0)), 0.6);
    assert_eq!(through(&holes, sheet("Oak leaves", "MASK", true, 1.0)), 0.6, "a file that says nothing about metal means all of it");
    assert_eq!(through(&solid, sheet("Wall", "MASK", true, 0.0)), 0.0, "some programs write that every material is cut out");
    assert_eq!(through(&holes, sheet("Ivy", "MASK", true, 1.0)), 0.6);
    assert_eq!(through(&solid, sheet("Flower pot", "MASK", true, 0.0)), 0.0);
    // Metal in a picture counts where something is seen. Here only the hole has it.
    let mut fence = sheet("dandelion_01", "MASK", true, 1.0);
    fence["pbrMetallicRoughness"]["metallicRoughnessTexture"] = json!({"index": 0});
    assert_eq!(through(&[0, 90, 0, 255, 0, 90, 255, 0], fence.clone()), 0.6);
    assert_eq!(through(&[0, 90, 255, 255, 0, 90, 0, 0], fence), 0.0);
    // The file has the last word, also when it says none.
    for (name, says) in [("Leaves", 0.25), ("Leaves", 0.0), ("Hair", 0.25)] {
        let mut sheet = sheet(name, "MASK", true, 0.0);
        sheet["extensions"] = json!({"KHR_materials_diffuse_transmission": {"diffuseTransmissionFactor": says}});
        assert_eq!(through(&holes, sheet), says, "{name}");
    }
    // Hair is made of the same sheets with holes, and light through it makes it grey.
    for name in ["Hair_01", "f004_hairDouble", "Eyelashes", "EYEBROWS", "Brown brows", "beard_long", "Fur"] {
        for mode in ["MASK", "BLEND"] {
            assert_eq!(through(&holes, sheet(name, mode, true, 0.0)), 0.0, "{name} {mode}");
        }
    }
    for name in ["Maidenhair fern", "Hairgrass", "Leaves furry", "brown_weeds"] {
        assert_eq!(through(&holes, sheet(name, "MASK", true, 0.0)), 0.6, "{name} is a plant");
    }
}

#[test]
fn a_blended_sheet_with_holes_is_cut_out() {
    let leaves = |pixels: &[u8], factor: f32| {
        let mut picture = vec![];
        let encoder = image::codecs::png::PngEncoder::new(&mut picture);
        image::ImageEncoder::write_image(encoder, pixels, 2, 1, image::ExtendedColorType::Rgba8).unwrap();
        let (mut json, blob) = textured(&picture);
        json["materials"] = json!([{ "name": "Leaves", "alphaMode": "BLEND", "pbrMetallicRoughness":
            {"baseColorFactor": [1, 1, 1, factor], "baseColorTexture": {"index": 0}} }]);
        load(&json, &blob).unwrap()
    };
    let model = leaves(&[0, 90, 0, 255, 0, 90, 0, 0], 1.0);
    assert_eq!((model.materials[0].alpha_cutout, model.materials[0].opacity), (0.5, 1.0));
    assert_eq!(model.meshes[0].mesh.slots[0].raster, RasterClass::Masked);
    assert!(model.warnings[0].starts_with("Leaves uses alpha blending"), "{:?}", model.warnings);
    // A solid one stays solid, and what is clear as a whole stays glass.
    let solid = leaves(&[0, 90, 0, 255, 0, 90, 0, 255], 1.0);
    let half = leaves(&[0, 90, 0, 100, 0, 90, 0, 100], 1.0);
    let glass = leaves(&[0, 90, 0, 255, 0, 90, 0, 0], 0.5);
    for (model, opacity) in [(solid, 1.0), (half, 1.0), (glass, 0.5)] {
        assert_eq!((model.materials[0].alpha_cutout, model.materials[0].opacity), (0.0, opacity));
        assert_eq!(model.meshes[0].mesh.slots[0].raster, RasterClass::Opaque);
    }
}

#[test]
fn text_gltf_reads_its_files_once() {
    let (mut json, blob) = square();
    json["buffers"] = json!([{"byteLength": 92, "uri": "my%20data.bin"}, {"byteLength": 92, "uri": "./my data.bin"}]);
    let files = Files::with(&[("my data.bin", &blob)]);
    let mut text = b"\xef\xbb\xbf".to_vec();
    text.extend(json.to_string().into_bytes());
    let model = import("A.GLTF", &text, &files).unwrap();
    check(&model);
    assert_eq!((model.meshes[0].mesh.indices.len(), files.asked.borrow().len()), (2, 1));
    assert!(matches!(import("a.gltf", &text, &NoFiles), Err(ImportError::File { .. })));
    // Three bytes, 0, 0 and 0, are too few, and a letter that isn't base64 is damaged.
    for uri in ["data:application/octet-stream;base64,AAAA", "data:;base64,A*", "data:,x", "DATA:;base64,AAAA"] {
        json["buffers"] = json!([{"byteLength": 92, "uri": uri}]);
        assert!(
            matches!(import("a.gltf", json.to_string().as_bytes(), &files), Err(ImportError::Damaged { .. })),
            "{uri}"
        );
    }
}

#[test]
fn unknown_extensions_are_refused_only_when_required() {
    assert!(changed("/extensionsUsed", json!(["KHR_draco_mesh_compression"])).unwrap().warnings.len() == 1);
    let error = changed("/extensionsRequired", json!(["KHR_draco_mesh_compression"])).unwrap_err().to_string();
    assert!(error.contains("KHR_draco_mesh_compression"));
}

#[test]
fn broken_files_give_errors_not_panics() {
    let (json, blob) = textured(&png(4, 4, [1, 2, 3, 255]));
    let binary = glb(&json, &blob);
    let mut json = json;
    json["buffers"][0]["uri"] = json!("a.bin");
    let text = json.to_string().into_bytes();
    let mtl = b"newmtl a\nKd 1 0.5 0.25\nKe 0 0 1\nNs 10\nd 0.5\nmap_Kd a.png\n";
    let obj = b"mtllib a.mtl\nv 0 0 0 1 1 1\nv 1 0 0 1 1 1\nv 1 1 0 1 1 1\nv 0.2 0.1 0 1 0 1\nvt 0 0\nvn 0 0 1\nusemtl a\nf 1/1/1 2/1/1 3/1/1 4/1/1\nf -1 -2 -3\n";
    let picture = png(4, 4, [1, 2, 3, 255]);
    let files = |bin: &[u8], mtl: &[u8]| Files::with(&[("a.bin", bin), ("a.mtl", mtl), ("a.png", &picture)]);
    let whole = files(&blob, mtl);
    for (name, bytes) in [("a.glb", &binary[..]), ("a.gltf", &text), ("a.obj", obj)] {
        check(&import(name, bytes, &whole).unwrap());
    }
    let ends = |length: usize, count: usize| (0..count).map(move |i| i * length / count);

    // 200 inputs that stop too early. Without its end a glTF file is never whole.
    let mut inputs = 0;
    for end in ends(binary.len(), 60) {
        assert!(import("a.glb", &binary[..end], &whole).is_err(), "glb {end}");
        inputs += 1;
    }
    for end in ends(text.len(), 50) {
        assert!(import("a.gltf", &text[..end], &whole).is_err(), "gltf {end}");
        inputs += 1;
    }
    for end in ends(blob.len(), 30) {
        assert!(import("a.gltf", &text, &files(&blob[..end], mtl)).is_err(), "bin {end}");
        inputs += 1;
    }
    // Half an OBJ or MTL can be a whole smaller one. Then what comes out has to be right.
    for end in ends(obj.len(), 40) {
        if let Ok(model) = import("a.obj", &obj[..end], &whole) {
            check(&model);
        }
        inputs += 1;
    }
    for end in ends(mtl.len(), 20) {
        check(&import("a.obj", obj, &files(&blob, &mtl[..end])).unwrap());
        inputs += 1;
    }
    assert_eq!(inputs, 200);

    // Bytes that are wrong instead of missing.
    let mut random = 0x9e37_79b9_7f4a_7c15u64;
    let mut next = |below: usize| {
        random ^= random << 13;
        random ^= random >> 7;
        random ^= random << 17;
        (random % below as u64) as usize
    };
    for (name, bytes) in [("a.glb", &binary[..]), ("a.gltf", &text), ("a.obj", obj)] {
        for _ in 0..1500 {
            let mut bytes = bytes.to_vec();
            for _ in 0..=next(3) {
                let at = next(bytes.len());
                bytes[at] = if next(2) == 0 { next(256) as u8 } else { b"0987654321-/ \n"[next(14)] };
            }
            if let Ok(model) = import(name, &bytes, &whole) {
                check(&model);
            }
        }
    }
    for _ in 0..500 {
        let mut bytes = mtl.to_vec();
        let at = next(bytes.len());
        bytes[at] = b"0987654321-/ \n."[next(15)];
        if let Ok(model) = import("a.obj", obj, &files(&blob, &bytes)) {
            check(&model);
        }
    }
}

#[test]
fn other_files_are_refused() {
    assert!(matches!(import("a.fbx", b"", &NoFiles), Err(ImportError::UnknownFormat { .. })));
    for bytes in [&b""[..], b"glTF", b"glTF\x02\0\0\0\xff\xff\xff\xff", b"glTF\x01\0\0\0\x0c\0\0\0", b"[]", b"{}"] {
        assert!(import("a.glb", bytes, &NoFiles).is_err());
    }
}

/// A chair twice under a table that stands somewhere, and two meshes with one name.
fn furnished() -> (Value, Vec<u8>) {
    let (mut json, blob) = square();
    let primitive =
        |material: u32| json!([{"attributes": {"POSITION": 0, "TEXCOORD_0": 1}, "indices": 2, "material": material}]);
    json["materials"] = json!([
        {"name": "Wood", "pbrMetallicRoughness": {"baseColorTexture": {"index": 0}}},
        {"name": "Cloth", "pbrMetallicRoughness": {"baseColorTexture": {"index": 1}}},
    ]);
    json["images"] = json!([{"uri": "wood.png"}, {"uri": "cloth.png"}]);
    json["textures"] = json!([{"source": 0}, {"source": 1}]);
    json["meshes"] = json!([
        {"name": "Seat", "primitives": primitive(0)},
        {"name": "Seat", "primitives": primitive(1)},
        {"primitives": primitive(0)},
    ]);
    json["nodes"] = json!([
        {"name": "Table", "mesh": 2, "translation": [5, 0, 0], "children": [1, 2]},
        {"name": "Left", "mesh": 1, "translation": [-1, 0, 0]},
        {"name": "Right", "mesh": 1, "scale": [2, 2, 2]},
    ]);
    (json, blob)
}

#[test]
fn an_outline_keeps_the_nodes_and_names_each_mesh() {
    let (json, blob) = furnished();
    let outline = outline("a.glb", &glb(&json, &blob)).unwrap();
    assert_eq!(outline.parts, ["Seat", "Seat (2)", "Mesh 2"]);
    let nodes: Vec<_> = outline.nodes.iter().map(|n| (n.name.as_str(), n.parent, n.mesh)).collect();
    assert_eq!(nodes, [("Table", None, Some(2)), ("Left", Some(0), Some(1)), ("Right", Some(0), Some(1))]);
    assert_eq!(outline.nodes[1].transform.translation, Vec3::NEG_X.into());
    assert_eq!(super::outline("a.obj", b"v 0 0 0").unwrap().parts.len(), 0);
    assert!(super::outline("a.glb", b"glTF").is_err());
}

#[test]
fn a_part_is_one_mesh_with_only_what_it_needs() {
    let (json, blob) = furnished();
    let files = Files::with(&[("wood.png", &png(2, 2, [9, 0, 0, 255])), ("cloth.png", &png(2, 2, [0, 9, 0, 255]))]);
    let bytes = glb(&json, &blob);
    let part = import_part("a.glb", &bytes, &files, "Seat (2)").unwrap();
    check(&part);
    assert_eq!(*files.asked.borrow(), ["cloth.png"], "the pictures of other meshes are not read");
    assert_eq!((part.meshes.len(), part.images.len(), part.nodes.len()), (1, 1, 1));
    assert_eq!((part.nodes[0].mesh, part.nodes[0].transform), (Some(0), glam::Affine3A::IDENTITY));
    assert_eq!(part.materials[part.meshes[0].slot_materials[0].unwrap()].name, "Cloth");
    // The same triangles as in the whole model, where its nodes haven't moved them.
    let whole = import("a.glb", &bytes, &files).unwrap();
    assert_eq!(whole.meshes[1].mesh.positions, part.meshes[0].mesh.positions);
    assert!(import_part("a.glb", &bytes, &files, "Seat (3)").is_err());
    assert!(import_part("a.obj", b"v 0 0 0", &files, "Seat").is_err());
}

#[test]
fn the_parts_of_an_open_model_are_the_same_and_read_it_once() {
    let (json, blob) = furnished();
    let files = Files::with(&[("wood.png", &png(2, 2, [9, 0, 0, 255])), ("cloth.png", &png(2, 2, [0, 9, 0, 255]))]);
    let bytes = glb(&json, &blob);
    let names = super::outline("a.glb", &bytes).unwrap().parts;
    let open = OpenModel::open("a.glb", &bytes, &files).unwrap();
    assert!(files.asked.borrow().is_empty(), "no picture is read before somebody needs it");
    let count = json["materials"].as_array().unwrap().len();
    let materials: Vec<_> = (0..count).map(|number| open.material(number, &files).unwrap()).collect();
    let asked = files.asked.borrow().len();
    for name in &names {
        let used = open.materials_of(name).unwrap();
        let packed: Vec<_> = used.iter().map(|number| (*number, &materials[*number])).collect();
        let part = open.part(name, &packed).unwrap();
        assert_eq!(files.asked.borrow().len(), asked, "a part reads nothing more");
        let alone = import_part(
            "a.glb",
            &bytes,
            &Files::with(&[("wood.png", &png(2, 2, [9, 0, 0, 255])), ("cloth.png", &png(2, 2, [0, 9, 0, 255]))]),
            name,
        )
        .unwrap();
        assert_eq!((&part.warnings, part.nodes.len(), part.meshes.len()), (&alone.warnings, 1, 1));
        let [a, b] = [&part, &alone].map(|model| &model.meshes[0]);
        assert_eq!(
            (&a.name, &a.slot_materials, format!("{:?}", a.mesh)),
            (&b.name, &b.slot_materials, format!("{:?}", b.mesh))
        );
        for number in used {
            let picture = |material: &ImportedMaterial, images: &[ImportedImage]| {
                [material.base_color_map, material.normal_map, material.orm_map, material.emissive_map]
                    .map(|map| map.map(|map| images[map].clone()))
            };
            let packed = &materials[number];
            assert_eq!(
                picture(&part.materials[number], &packed.images),
                picture(&alone.materials[number], &alone.images)
            );
            assert_eq!(part.materials[number].name, alone.materials[number].name);
        }
    }
    assert!(open.materials_of("Lamp").is_err() && open.part("Lamp", &[]).is_err());
    assert!(OpenModel::open("a.obj", b"v 0 0 0", &files).is_err());
}

/// The square with its left side on a hip and its right side on an arm, which turns by a quarter within a second.
fn waving_square() -> (Value, Vec<u8>) {
    let (mut json, mut blob) = square();
    let mut add = |bytes: Vec<u8>, component: u32, count: usize, kind: &str| {
        blob.resize(blob.len().next_multiple_of(4), 0);
        let view = json!({"buffer": 0, "byteOffset": blob.len(), "byteLength": bytes.len()});
        blob.extend(bytes);
        let views = json["bufferViews"].as_array_mut().unwrap();
        views.push(view);
        let accessor = json!({"bufferView": views.len() - 1, "componentType": component, "count": count, "type": kind});
        let accessors = json["accessors"].as_array_mut().unwrap();
        accessors.push(accessor);
        accessors.len() - 1
    };
    let joints = add([[0, 0, 0, 0], [1, 0, 0, 0], [1, 0, 0, 0], [0, 0, 0, 0u8]].concat(), 5121, 4, "VEC4");
    let weights = add(floats(&[1.0, 0.0, 0.0, 0.0].repeat(4)), 5126, 4, "VEC4");
    let back = |x: f32| [1., 0., 0., 0., 0., 1., 0., 0., 0., 0., 1., 0., x, -1., 0., 1.];
    let binds = add(floats(&[back(0.0), back(-1.0)].concat()), 5126, 2, "MAT4");
    let times = add(floats(&[0.0, 1.0]), 5126, 2, "SCALAR");
    let half = std::f32::consts::FRAC_1_SQRT_2;
    let turns = add(floats(&[0., 0., 0., 1., 0., 0., half, half]), 5126, 2, "VEC4");
    json["buffers"][0]["byteLength"] = blob.len().into();
    json["meshes"][0]["primitives"][0]["attributes"]["JOINTS_0"] = joints.into();
    json["meshes"][0]["primitives"][0]["attributes"]["WEIGHTS_0"] = weights.into();
    json["skins"] = json!([{"joints": [2, 1], "inverseBindMatrices": binds}]);
    // The arm comes before its parent in the file.
    json["nodes"] = json!([
        {"mesh": 0, "skin": 0, "translation": [50, 0, 0]},
        {"name": "arm", "translation": [1, 0, 0]},
        {"name": "hip", "translation": [0, 1, 0], "children": [1]},
    ]);
    json["scenes"][0]["nodes"] = json!([0, 2]);
    json["animations"] = json!([{
        "name": "Wave",
        "samplers": [{"input": times, "output": turns}],
        "channels": [{"sampler": 0, "target": {"node": 1, "path": "rotation"}}],
    }]);
    (json, blob)
}

#[test]
fn skins_and_clips_are_read() {
    let (json, blob) = waving_square();
    let model = load(&json, &blob).unwrap();
    check(&model);
    assert!(model.warnings.is_empty(), "{:?}", model.warnings);
    let skin = &model.skins[model.nodes.iter().find_map(|node| node.skin).unwrap()];
    let names: Vec<_> = skin.joints.iter().map(|(node, _)| model.nodes[*node].name.as_str()).collect();
    assert_eq!(names, ["hip", "arm"]);
    assert_eq!(skin.joints[1].1.translation, glam::Vec3A::new(-1.0, -1.0, 0.0));
    let mesh = &model.meshes[0].mesh;
    for (point, influence) in mesh.positions.iter().zip(&mesh.influences) {
        assert_eq!(*influence, rig::Influence::stiff(point.x as u8), "{point}");
    }
    let clip = &model.clips[0];
    assert_eq!((clip.name.as_str(), clip.seconds, clip.tracks.len()), ("Wave", 1.0, 1));
    assert_eq!(model.nodes[clip.tracks[0].0 as usize].name, "arm");
}

#[test]
fn broken_skins_and_clips_give_errors_or_stand_still() {
    let far = json!(1_000_000);
    for (path, value) in [
        ("/skins/0/joints/1", far.clone()),
        ("/skins/0/inverseBindMatrices", far.clone()),
        ("/skins/0/inverseBindMatrices", json!(0)),
        ("/animations/0/channels/0/target/node", far.clone()),
        ("/animations/0/channels/0/sampler", far.clone()),
        ("/animations/0/samplers/0/input", far.clone()),
        ("/animations/0/samplers/0/output", json!(1)),
        ("/animations/0/samplers/0/input", json!(0)),
        ("/nodes/0/skin", far.clone()),
        ("/meshes/0/primitives/0/attributes/JOINTS_0", json!(0)),
        ("/meshes/0/primitives/0/attributes/WEIGHTS_0", json!(1)),
        ("/accessors/3/count", json!(3)),
    ] {
        let (mut json, blob) = waving_square();
        *json.pointer_mut(path).unwrap() = value;
        if let Ok(model) = load(&json, &blob) {
            check(&model);
            for (_, track) in model.clips.iter().flat_map(|clip| &clip.tracks) {
                let whole = match track {
                    rig::Track::Rotation(keys) => keys.is_whole(),
                    rig::Track::Translation(keys) | rig::Track::Scale(keys) => keys.is_whole(),
                    rig::Track::Morph { keys, .. } => keys.is_whole(),
                };
                assert!(whole, "{path}");
            }
        }
    }
    // Numbers that are none, or joints there are none of.
    let (json, blob) = waving_square();
    for at in (92..blob.len() - 4).step_by(4) {
        let mut blob = blob.clone();
        blob[at..at + 4].copy_from_slice(&f32::NAN.to_le_bytes());
        if let Ok(model) = load(&json, &blob) {
            check(&model);
            assert!(model.skins.iter().flat_map(|skin| &skin.joints).all(|(_, bind)| bind.is_finite()), "{at}");
        }
    }
}

/// The square with every view packed by meshoptimizer. The second buffer only says how much room they take unpacked.
fn packed_square() -> (Value, Vec<u8>) {
    let (mut json, _) = square();
    let places = [[0.0f32, 0., 0.], [1., 0., 0.], [1., 1., 0.], [0., 1., 0.]];
    let packed = [
        (meshopt::encode_vertex_buffer(&places).unwrap(), 12, 4, "ATTRIBUTES"),
        (meshopt::encode_vertex_buffer(&[[0.0f32, 1.], [1., 1.], [1., 0.], [0., 0.]]).unwrap(), 8, 4, "ATTRIBUTES"),
        (meshopt::encode_index_buffer(&[0, 1, 2, 0, 2, 3], 4).unwrap(), 2, 6, "TRIANGLES"),
    ];
    let mut blob = vec![];
    for (number, (bytes, stride, count, mode)) in packed.iter().enumerate() {
        let view = &mut json["bufferViews"][number];
        view["buffer"] = json!(1);
        let said = json!({
            "buffer": 0, "byteOffset": blob.len(), "byteLength": bytes.len(), "byteStride": stride, "count": count, "mode": mode
        });
        view["extensions"] = json!({ "EXT_meshopt_compression": said });
        blob.extend(bytes);
    }
    let stand_in = json!({"byteLength": 92, "extensions": {"EXT_meshopt_compression": {"fallback": true}}});
    json["buffers"] = json!([{"byteLength": blob.len()}, stand_in]);
    json["extensionsUsed"] = json!(["EXT_meshopt_compression"]);
    json["extensionsRequired"] = json!(["EXT_meshopt_compression"]);
    (json, blob)
}

#[test]
fn packed_views_are_unpacked() {
    let (plain, bytes) = square();
    let (plain, (json, blob)) = (load(&plain, &bytes).unwrap(), packed_square());
    let model = load(&json, &blob).unwrap();
    check(&model);
    // Triangles may begin with another of their corners.
    let corners = |model: &ImportedModel| {
        let mesh = &model.meshes[0].mesh;
        let corner = |i: &u32| mesh.positions[*i as usize].to_array().map(|v| v as i32);
        let mut all: Vec<_> = mesh.indices.iter().flatten().map(corner).collect();
        all.sort();
        all
    };
    assert_eq!(corners(&model), corners(&plain));
}

#[test]
fn packed_views_that_lie_are_errors() {
    let refused = |name: &str, value: Value| {
        let (mut json, blob) = packed_square();
        json["bufferViews"][0]["extensions"]["EXT_meshopt_compression"][name] = value;
        load(&json, &blob).unwrap_err().to_string()
    };
    for (name, value, says) in [
        ("byteOffset", json!(u64::MAX), "exceeds its buffer"),
        ("byteLength", json!(100_000), "exceeds its buffer"),
        ("buffer", json!(9), "exceeds its buffer"),
        ("count", json!(u64::MAX), "is too large"),
        ("count", json!(4_000_000), "more data than its size"),
        ("count", json!(5), "decompressed size"),
        ("byteStride", json!(0), "decompressed size"),
        ("mode", json!("WAVES"), "described wrongly"),
        ("filter", json!("OCTAHEDRAL"), "doesn't match its stride"),
        ("byteLength", json!(3), "damaged"),
    ] {
        let message = refused(name, value.clone());
        assert!(message.contains(says), "{name} {value}: {message}");
    }
}

#[test]
fn damaged_packed_views_never_panic() {
    let (json, blob) = packed_square();
    for at in 0..blob.len() {
        for value in [0, 0x5a, 0xff] {
            let mut blob = blob.clone();
            blob[at] = value;
            if let Ok(model) = load(&json, &blob) {
                check(&model);
            }
        }
        let _ = load(&json, &blob[..at]);
    }
}
