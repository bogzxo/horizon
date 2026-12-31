//! glTF 2.0, as text or as `.glb`. The `gltf` crate gives the types of the JSON part. Check counts and
//! offsets before decoding any accessor, including those read by the crate's shape-key iterator.

use std::cell::OnceCell;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use glam::{Affine3A, Mat2, Mat4, Quat, Vec2, Vec3, Vec4};
use gltf::json;
use json::Index;
use json::accessor::{ComponentType, Type};
use json::mesh::{Mode, Semantic};
use json::validation::Checked;

use super::files::{inside, percent_decoded};
use super::gltf_morph;
use super::gltf_motion::{self, Bones};
use super::images::Images;
use super::packed::{self, Unpacked};
use super::{
    ImageIndex, ImportError, ImportFiles, ImportedImage, ImportedMaterial, ImportedMesh, ImportedModel, ImportedNode,
    ModelOutline, Slots, name_or,
};
use crate::TriMesh;
use crate::morph::Target;
use crate::rig::{Influence, MAX_BONES};
use crate::weld::{fill_flat_normals, fill_normals};

/// Extensions a file may require. The others change what the mesh is, so without them it would be wrong.
const KNOWN_EXTENSIONS: [&str; 11] = [
    packed::NAMES[0],
    packed::NAMES[1],
    "KHR_materials_clearcoat",
    "KHR_materials_diffuse_transmission",
    "KHR_materials_emissive_strength",
    "KHR_materials_ior",
    "KHR_materials_transmission",
    "KHR_materials_unlit",
    "KHR_materials_volume",
    "KHR_mesh_quantization",
    "KHR_texture_transform",
];
/// Triangles a model may have, on top of one for each byte of its data. Real files stay far below that. It
/// is there for small files that draw the same large list a million times.
const FREE_TRIANGLES: u64 = 1 << 20;

pub(super) type Result<T, E = String> = std::result::Result<T, E>;

fn parse(bytes: &[u8]) -> Result<(json::Root, Option<&[u8]>)> {
    let (text, blob) = split(bytes)?;
    Ok((json::Root::from_slice(text).map_err(|e| format!("its JSON is wrong: {e}"))?, blob))
}

/// A name for each mesh. Exporters give several the same, and the later ones get a number.
fn part_names(root: &json::Root) -> Vec<String> {
    let mut taken = HashSet::new();
    // Where to go on counting, so that a million equal names don't take forever.
    let mut next: HashMap<String, usize> = HashMap::new();
    let named = |(index, mesh): (usize, &json::Mesh)| {
        // Asset paths have only one kind of slash.
        let name = name_or(mesh.name.as_deref(), "Mesh", index).replace('\\', "/");
        let number = next.entry(name.clone()).or_insert(1);
        let mut free = name.clone();
        while !taken.insert(free.clone()) {
            *number += 1;
            free = format!("{name} ({number})");
        }
        free
    };
    root.meshes.iter().enumerate().map(named).collect()
}

pub fn outline(name: &str, bytes: &[u8]) -> Result<ModelOutline, ImportError> {
    let damaged = |message: String| ImportError::Damaged { name: name.into(), message };
    let (root, _) = parse(bytes).map_err(damaged)?;
    Ok(ModelOutline { nodes: read_nodes(&root).map_err(damaged)?.0, parts: part_names(&root) })
}

/// The whole model, or one of its meshes and what that needs.
pub fn read(
    name: &str,
    bytes: &[u8],
    files: &dyn ImportFiles,
    part: Option<&str>,
) -> Result<ImportedModel, ImportError> {
    let mut package = Package::parse(name, bytes)?;
    let part = part.map(|part| package.place(part)).transpose()?;
    package.check_and_load(bytes, files)?;
    let used = package.used_materials(part);
    let mut model = ImportedModel { warnings: package.warnings.clone(), ..ImportedModel::default() };
    let mut images = Images::new(name, files);
    let mut maps = vec![];
    for index in 0..package.root.materials.len() {
        // A material nobody uses costs its textures and gives nothing. It keeps its place in the list.
        let (material, transform) = package.read_material(index, used.contains(&index), &mut images, &mut model)?;
        model.materials.push(material);
        maps.push(transform);
    }
    package.read_meshes(part, &maps, &mut model)?;
    Ok(model)
}

/// The nodes, the skins and the clips, without a mesh or a picture.
pub fn read_motion(name: &str, bytes: &[u8], files: &dyn ImportFiles) -> Result<ImportedModel, ImportError> {
    let package = Package::open(name, bytes, files)?;
    let mut model = ImportedModel { warnings: package.warnings.clone(), ..ImportedModel::default() };
    model.nodes = package.read_motion(&mut model)?;
    Ok(model)
}

/// A glTF whose text and buffers were read, so that its parts don't each read them again.
pub struct Package {
    name: String,
    root: json::Root,
    /// By mesh.
    parts: Vec<String>,
    buffers: Vec<Arc<[u8]>>,
    unpacked: Unpacked,
    /// What is worth telling about the file as a whole.
    warnings: Vec<String>,
}

/// One material of a [`Package`]. Its maps are places in `images`.
pub struct PackedMaterial {
    pub material: ImportedMaterial,
    pub images: Vec<ImportedImage>,
    pub warnings: Vec<String>,
    /// How its textures lie on the mesh.
    transform: UvTransform,
}

impl Package {
    pub fn open(name: &str, bytes: &[u8], files: &dyn ImportFiles) -> Result<Self, ImportError> {
        let mut package = Self::parse(name, bytes)?;
        package.check_and_load(bytes, files)?;
        Ok(package)
    }

    fn parse(name: &str, bytes: &[u8]) -> Result<Self, ImportError> {
        let (root, _) = parse(bytes).map_err(|message| ImportError::Damaged { name: name.into(), message })?;
        let parts = part_names(&root);
        Ok(Self { name: name.into(), root, parts, buffers: vec![], unpacked: vec![], warnings: vec![] })
    }

    fn check_and_load(&mut self, bytes: &[u8], files: &dyn ImportFiles) -> Result<(), ImportError> {
        let mut about = ImportedModel::default();
        check_extensions(&self.root, &mut about).map_err(|message| self.damaged(message))?;
        self.warnings = about.warnings;
        let (_, blob) = split(bytes).map_err(|message| self.damaged(message))?;
        self.buffers = read_buffers(&self.name, &self.root, blob, files)?;
        self.unpacked = packed::unpack(&self.root, &self.buffers).map_err(|message| self.damaged(message))?;
        Ok(())
    }

    fn damaged(&self, message: String) -> ImportError {
        ImportError::Damaged { name: self.name.clone(), message }
    }

    fn file(&self) -> File<'_> {
        File { root: &self.root, buffers: &self.buffers, unpacked: &self.unpacked, morph_accessors: OnceCell::new() }
    }

    /// The number of the mesh with this name.
    fn place(&self, part: &str) -> Result<usize, ImportError> {
        let place = self.parts.iter().position(|name| name == part);
        place.ok_or_else(|| self.damaged(format!("mesh {part} not found")))
    }

    fn used_materials(&self, part: Option<usize>) -> HashSet<usize> {
        used_materials(&self.root, |mesh| part.is_none_or(|part| part == mesh))
    }

    /// The numbers of the materials that a part needs, in rising order.
    pub fn materials_of(&self, part: &str) -> Result<Vec<usize>, ImportError> {
        let used = self.used_materials(Some(self.place(part)?));
        // A number that leads nowhere is an error when the mesh is read.
        Ok((0..self.root.materials.len()).filter(|index| used.contains(index)).collect())
    }

    /// Reads a material with its pictures, whichever parts use it.
    pub fn material(&self, index: usize, files: &dyn ImportFiles) -> Result<PackedMaterial, ImportError> {
        let mut model = ImportedModel::default();
        let mut images = Images::new(&self.name, files);
        let (material, transform) = self.read_material(index, true, &mut images, &mut model)?;
        Ok(PackedMaterial { material, images: model.images, warnings: model.warnings, transform })
    }

    /// The same as a part read on its own, but without pictures: the maps of a material are what they are in
    /// `materials`. Those have to be the ones that [`materials_of`](Self::materials_of) names, with their numbers.
    pub fn part(&self, part: &str, materials: &[(usize, &PackedMaterial)]) -> Result<ImportedModel, ImportError> {
        let place = self.place(part)?;
        let mut model = ImportedModel { warnings: self.warnings.clone(), ..ImportedModel::default() };
        let mut maps = vec![];
        for (index, material) in self.root.materials.iter().enumerate() {
            let (material, transform) = match materials.iter().find(|(number, _)| *number == index) {
                Some((_, packed)) => {
                    model.warnings.extend_from_slice(&packed.warnings);
                    (packed.material.clone(), packed.transform)
                }
                None => read_material(material, index, Textures::default()),
            };
            model.materials.push(material);
            maps.push(transform);
        }
        self.read_meshes(Some(place), &maps, &mut model)?;
        Ok(model)
    }

    /// `textured` says whether its pictures are read as well.
    fn read_material(
        &self,
        index: usize,
        textured: bool,
        images: &mut Images<'_>,
        model: &mut ImportedModel,
    ) -> Result<(ImportedMaterial, UvTransform), ImportError> {
        let material = &self.root.materials[index];
        let textures =
            if textured { read_textures(&self.file(), material, index, images, model)? } else { Textures::default() };
        let blended = material.alpha_mode == Checked::Valid(json::material::AlphaMode::Blend);
        // A file may say that no light comes through its leaves.
        let through = material.extensions.as_ref().and_then(|e| e.others.get("KHR_materials_diffuse_transmission"));
        let (mut material, transform) = read_material(material, index, textures);
        let map = material.base_color_map.and_then(|map| model.images.get(map));
        // Leaves and labels are often marked as glass that is clear in places. One opacity can't say where, and
        // without it the whole sheet would show.
        if blended && material.opacity == 1.0 && map.is_some_and(has_holes) {
            material.alpha_cutout = 0.5;
            model.warnings.push(format!("{} uses alpha blending. Imported as cutout with a threshold of half its opacity.", material.name));
        }
        if through.is_none() {
            material.translucency = super::light_through(&material, &model.images);
        }
        // Avatars are painted for light, and say that they need none only to programs that don't know their shading. Without
        // light they would be black by day. Only now, as their hair is no leaf that light comes through.
        material.unlit &= !self.root.extensions_used.iter().any(|name| name == "VRM" || name == "VRMC_vrm");
        Ok((material, transform))
    }

    /// Adds all meshes or one, and the nodes. The materials are there already, and `maps` says how their
    /// textures lie.
    fn read_meshes(
        &self,
        part: Option<usize>,
        maps: &[UvTransform],
        model: &mut ImportedModel,
    ) -> Result<(), ImportError> {
        let (file, root) = (self.file(), &self.root);
        let mut triangles = FREE_TRIANGLES + self.buffers.iter().map(|b| b.len() as u64).sum::<u64>();
        let wanted = |mesh: usize| part.is_none_or(|part| part == mesh);
        for (index, mesh) in root.meshes.iter().enumerate().filter(|(index, _)| wanted(*index)) {
            let title = name_or(mesh.name.as_deref(), "Mesh", index);
            let mesh = read_mesh(&file, mesh, title.clone(), model, maps, &mut triangles);
            model.meshes.push(mesh.map_err(|e| self.damaged(format!("{title}: {e}")))?);
        }
        model.nodes = match part {
            Some(_) => {
                if root.nodes.iter().any(|n| n.skin.is_some()) || !root.animations.is_empty() {
                    model.warnings.push("Only animations of the entire model are supported. This part isn't animated.".into());
                }
                model.meshes.iter_mut().for_each(|mesh| mesh.mesh.influences.clear());
                let name = model.meshes.first().map(|mesh| mesh.name.clone()).unwrap_or_default();
                vec![ImportedNode { name, parent: None, transform: Affine3A::IDENTITY, mesh: Some(0), skin: None }]
            }
            None => self.read_motion(model)?,
        };
        Ok(())
    }

    /// Adds the skins and the clips, and gives the nodes that they name.
    fn read_motion(&self, model: &mut ImportedModel) -> Result<Vec<ImportedNode>, ImportError> {
        let file = self.file();
        let (nodes, order) = read_nodes(&self.root).map_err(|message| self.damaged(message))?;
        let places = order.iter().enumerate().map(|(place, node)| (*node, place)).collect();
        for (place, &original) in order.iter().enumerate() {
            let node = &file.root.nodes[original];
            let (Some(weights), Some(mesh)) = (&node.weights, node.mesh.as_ref()) else { continue };
            let mesh = get(&file.root.meshes, mesh, "mesh").map_err(|message| self.damaged(message))?;
            let count = mesh.primitives.first().and_then(|part| part.targets.as_ref()).map_or(0, Vec::len);
            if count == 0 {
                continue;
            }
            match gltf_morph::weights(Some(weights), count) {
                Ok(weights) => _ = model.morph_weights.insert(place, weights),
                Err(message) => model.warnings.push(format!("{}: {message}. The weights of the mesh are used.", nodes[place].name)),
            }
        }
        model.skins = gltf_motion::read_skins(&file, &places).map_err(|message| self.damaged(message))?;
        let clips = gltf_motion::read_clips(&file, &places).map_err(|message| self.damaged(message))?;
        model.clips = clips.0;
        model.warnings.extend(clips.1);
        Ok(nodes)
    }
}

/// The JSON text and the binary chunk of a `.glb`.
fn split(bytes: &[u8]) -> Result<(&[u8], Option<&[u8]>)> {
    if !bytes.starts_with(b"glTF") {
        return Ok((bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(bytes), None));
    }
    let word = |at: usize| {
        let word = bytes.get(at..at.checked_add(4)?)?;
        Some(u32::from_le_bytes(word.try_into().ok()?) as usize)
    };
    let short = || "unexpected end of file".to_string();
    match word(4).ok_or_else(short)? {
        2 => {}
        version => return Err(format!("glTF version {version} isn't supported")),
    }
    let length = word(8).ok_or_else(short)?;
    if length > bytes.len() {
        return Err(short());
    }
    let (mut text, mut blob) = (None, None);
    let mut at = 12usize;
    while at < length {
        let (size, kind) = (word(at).ok_or_else(short)?, word(at + 4).ok_or_else(short)?);
        let end = (at + 8).checked_add(size).filter(|end| *end <= length).ok_or_else(short)?;
        let chunk = &bytes[at + 8..end];
        match &(kind as u32).to_le_bytes() {
            b"JSON" => text = text.or(Some(chunk)),
            b"BIN\0" => blob = blob.or(Some(chunk)),
            // The standard says to skip chunks of other kinds.
            _ => {}
        }
        at = end;
    }
    Ok((text.ok_or("the file has no JSON chunk")?, blob))
}

fn check_extensions(root: &json::Root, model: &mut ImportedModel) -> Result<()> {
    // Looks that can't be shown change nothing about the shape.
    let looks = |name: &str| name.starts_with("KHR_materials_") || name == "KHR_lights_punctual";
    for name in &root.extensions_required {
        if !KNOWN_EXTENSIONS.contains(&name.as_str()) && !looks(name) {
            return Err(format!("requires the unsupported glTF extension {name}"));
        }
    }
    let missing: Vec<_> =
        root.extensions_used.iter().filter(|n| !KNOWN_EXTENSIONS.contains(&n.as_str())).map(String::as_str).collect();
    if !missing.is_empty() {
        model.warnings.push(format!("Extensions that are not imported: {}.", missing.join(", ")));
    }
    Ok(())
}

fn read_buffers(
    name: &str,
    root: &json::Root,
    mut blob: Option<&[u8]>,
    files: &dyn ImportFiles,
) -> Result<Vec<Arc<[u8]>>, ImportError> {
    let damaged = |message: String| ImportError::Damaged { name: name.into(), message };
    // Many buffers can name one file. It is read and kept once.
    let mut known: HashMap<String, Arc<[u8]>> = HashMap::new();
    let mut buffers = Vec::with_capacity(root.buffers.len());
    for (index, buffer) in root.buffers.iter().enumerate() {
        if buffer.uri.is_none() && packed::is_stand_in(buffer) {
            buffers.push([].into());
            continue;
        }
        let bytes: Arc<[u8]> = match &buffer.uri {
            None => blob.take().ok_or_else(|| damaged(format!("buffer {index} has no data")))?.into(),
            Some(uri) => match data_uri(uri) {
                Some(data) => data.map_err(damaged)?.into(),
                None => {
                    let path = percent_decoded(uri).and_then(|p| inside(files.folder(), &p)).map_err(damaged)?;
                    match known.get(&path) {
                        Some(bytes) => bytes.clone(),
                        None => {
                            let read = files.read(&path);
                            let failed = |source| ImportError::File { name: name.into(), file: path.clone(), source };
                            let bytes: Arc<[u8]> = read.map_err(failed)?.into();
                            known.insert(path, bytes.clone());
                            bytes
                        }
                    }
                }
            },
        };
        if (bytes.len() as u64) < buffer.byte_length.0 {
            return Err(damaged(format!("buffer {index} has {} bytes, expected {}", bytes.len(), buffer.byte_length.0)));
        }
        buffers.push(bytes);
    }
    Ok(buffers)
}

/// The bytes of a `data:` URI, or `None` for any other.
fn data_uri(uri: &str) -> Option<Result<Vec<u8>>> {
    uri.get(..5).filter(|scheme| scheme.eq_ignore_ascii_case("data:"))?;
    let Some((_, text)) = uri.split_once(";base64,") else {
        return Some(Err("a data URI isn't valid Base64".into()));
    };
    // The crate looks for the scheme in lower case.
    let uri = format!("data:;base64,{text}");
    let data = gltf::buffer::Data::from_source(gltf::buffer::Source::Uri(&uri), None);
    Some(data.map(|data| data.0).map_err(|e| format!("a data URI is damaged: {e}")))
}

/// The document with the bytes it talks about.
pub(super) struct File<'a> {
    pub(super) root: &'a json::Root,
    buffers: &'a [Arc<[u8]>],
    unpacked: &'a [Option<Arc<[u8]>>],
    morph_accessors: OnceCell<MorphAccessors<'a>>,
}

struct MorphAccessors<'a> {
    document: gltf::Document,
    buffers: Vec<&'a [u8]>,
}

pub(super) fn get<'a, T>(list: &'a [T], index: &Index<T>, kind: &str) -> Result<&'a T> {
    list.get(index.value()).ok_or_else(|| format!("{kind} {} not found", index.value()))
}

pub(super) fn valid<T: Copy>(value: &Checked<T>, what: &str) -> Result<T> {
    match value {
        Checked::Valid(value) => Ok(*value),
        Checked::Invalid => Err(format!("an accessor has an invalid {what}")),
    }
}

/// Numbers in rows, somewhere in a buffer. Made only after the last row was found to lie inside it.
#[derive(Clone, Copy)]
struct Rows<'a> {
    bytes: &'a [u8],
    stride: usize,
    component: ComponentType,
}

impl<'a> Rows<'a> {
    fn new(
        file: &File<'a>,
        view: &Index<json::buffer::View>,
        offset: u64,
        count: usize,
        width: usize,
        component: ComponentType,
    ) -> Result<Self> {
        let bytes = file.view(view)?;
        let view = get(&file.root.buffer_views, view, "buffer view")?;
        let size = width * component.size();
        let stride = view.byte_stride.map_or(size, |s| s.0);
        // A row can't start before the one above it ends, or a few bytes would make any number of rows.
        if stride < size || stride > 252.max(size) {
            return Err(format!("a buffer view has a stride of {stride} for elements of {size} bytes"));
        }
        let from = usize::try_from(offset).ok().and_then(|at| bytes.get(at..));
        let needed = count.checked_sub(1).map_or(Some(0), |last| last.checked_mul(stride)?.checked_add(size));
        match (from, needed) {
            (Some(bytes), Some(needed)) if needed <= bytes.len() => Ok(Self { bytes, stride, component }),
            _ => Err("an accessor exceeds its buffer view".into()),
        }
    }

    fn at(&self, row: usize, column: usize) -> &'a [u8] {
        let at = row * self.stride + column * self.component.size();
        &self.bytes[at..at + self.component.size()]
    }
    /// Whole numbers only.
    fn integer(&self, row: usize, column: usize) -> u32 {
        let bytes = self.at(row, column);
        bytes.iter().rev().fold(0, |value, byte| value << 8 | u32::from(*byte))
    }
    fn float(&self, row: usize, column: usize, normalized: bool) -> f32 {
        let bytes = self.at(row, column);
        let (value, most) = match (self.component, bytes) {
            (ComponentType::F32, &[a, b, c, d]) => return f32::from_le_bytes([a, b, c, d]),
            (ComponentType::I8, &[a]) => (f32::from(a as i8), 127.0),
            (ComponentType::I16, &[a, b]) => (f32::from(i16::from_le_bytes([a, b])), 32_767.0),
            (ComponentType::U8, _) => (self.integer(row, column) as f32, 255.0),
            (ComponentType::U16, _) => (self.integer(row, column) as f32, 65_535.0),
            _ => (self.integer(row, column) as f32, u32::MAX as f32),
        };
        if normalized { (value / most).max(-1.0) } else { value }
    }
}

/// An accessor whose every element can be read without a check.
pub(super) struct Elements<'a> {
    pub(super) count: usize,
    width: usize,
    normalized: bool,
    /// `None` stands for zeros.
    rows: Option<Rows<'a>>,
    /// Elements that replace others: their places in rising order, and their values.
    sparse: Option<(usize, Rows<'a>, Rows<'a>)>,
}

impl<'a> File<'a> {
    /// The glTF crate decodes shape accessors after the same range checks used for the rest of a mesh.
    pub(super) fn morph_values<T: gltf::accessor::Item + 'static>(
        &self, index: &Index<json::Accessor>, kind: Type,
    ) -> Result<impl Iterator<Item = T> + '_> {
        let declared = get(&self.root.accessors, index, "shape accessor")?;
        let checked = self.elements(index, &[kind])?;
        if checked.count == 0 || declared.sparse.as_ref().is_some_and(|sparse| sparse.count.0 == 0) {
            return Err("a shape accessor has no elements".into());
        }
        let data = self.morph_accessors.get_or_init(|| {
            let mut root = json::Root {
                accessors: self.root.accessors.clone(),
                buffers: self.root.buffers.clone(),
                buffer_views: self.root.buffer_views.clone(),
                ..json::Root::default()
            };
            let mut buffers: Vec<&[u8]> = self.buffers.iter().map(AsRef::as_ref).collect();
            for (view, decoded) in root.buffer_views.iter_mut().zip(self.unpacked) {
                let Some(decoded) = decoded else { continue };
                view.buffer = Index::new(buffers.len() as u32);
                view.byte_offset = None;
                root.buffers.push(json::Buffer {
                    byte_length: json::validation::USize64(decoded.len() as u64),
                    name: None,
                    uri: None,
                    extensions: None,
                    extras: Default::default(),
                });
                buffers.push(decoded);
            }
            MorphAccessors { document: gltf::Document::from_json_without_validation(root), buffers }
        });
        let accessor = data.document.accessors().nth(index.value()).ok_or("a shape accessor is missing")?;
        let values = gltf::accessor::Iter::new(accessor, |buffer| data.buffers.get(buffer.index()).copied());
        if values.is_none() && (declared.buffer_view.is_some() || declared.sparse.is_some()) {
            return Err("the shape accessor is unreadable".into());
        }
        // An omitted base with no sparse replacements is an all-zero accessor.
        let zeros = if values.is_none() { checked.count } else { 0 };
        Ok(values.into_iter().flatten().chain(std::iter::repeat_with(T::zero).take(zeros)))
    }

    fn view(&self, view: &Index<json::buffer::View>) -> Result<&'a [u8]> {
        if let Some(Some(bytes)) = self.unpacked.get(view.value()) {
            return Ok(bytes);
        }
        let view = get(&self.root.buffer_views, view, "buffer view")?;
        let buffer = self.buffers.get(view.buffer.value()).ok_or("a buffer view refers to a missing buffer")?;
        let start = view.byte_offset.unwrap_or_default().0;
        let range = start
            .checked_add(view.byte_length.0)
            .and_then(|end| Some(usize::try_from(start).ok()?..usize::try_from(end).ok()?));
        range
            .and_then(|range| buffer.get(range))
            .ok_or_else(|| "a buffer view exceeds its buffer".into())
    }

    pub(super) fn elements(&self, accessor: &Index<json::Accessor>, types: &[Type]) -> Result<Elements<'a>> {
        let accessor = get(&self.root.accessors, accessor, "accessor")?;
        let kind = valid(&accessor.type_, "type")?;
        if !types.contains(&kind) {
            return Err(format!("an accessor has the type {kind:?}, expected {types:?}"));
        }
        let component = valid(&accessor.component_type, "component type")?.0;
        let width = kind.multiplicity();
        let count = usize::try_from(accessor.count.0).map_err(|_| "an accessor has too many elements")?;
        let offset = accessor.byte_offset.unwrap_or_default().0;
        let rows = accessor
            .buffer_view
            .as_ref()
            .map(|view| Rows::new(self, view, offset, count, width, component))
            .transpose()?;
        // Zeros take no room in the file, but there is one for each vertex or key, and those do.
        if rows.is_none() && count > self.buffers.iter().map(|buffer| buffer.len()).sum() {
            return Err("an accessor without a buffer view has more elements than the file has bytes".into());
        }
        let sparse = match &accessor.sparse {
            None => None,
            Some(sparse) => {
                let replaced =
                    usize::try_from(sparse.count.0).map_err(|_| "a sparse accessor has too many elements")?;
                let places = valid(&sparse.indices.component_type, "index type")?.0;
                if !matches!(places, ComponentType::U8 | ComponentType::U16 | ComponentType::U32) {
                    return Err("the indices of a sparse accessor must be integers".into());
                }
                let places =
                    Rows::new(self, &sparse.indices.buffer_view, sparse.indices.byte_offset.0, replaced, 1, places)?;
                let values = Rows::new(
                    self,
                    &sparse.values.buffer_view,
                    sparse.values.byte_offset.0,
                    replaced,
                    width,
                    component,
                )?;
                let rising = (1..replaced).all(|i| places.integer(i - 1, 0) < places.integer(i, 0));
                if !rising || replaced.checked_sub(1).is_some_and(|last| places.integer(last, 0) as usize >= count) {
                    return Err("the indices of a sparse accessor are out of range or unordered".into());
                }
                Some((replaced, places, values))
            }
        };
        Ok(Elements { count, width, normalized: accessor.normalized, rows, sparse })
    }
}

impl Elements<'_> {
    /// Where element `at` is.
    fn row(&self, at: usize) -> Option<(&Rows<'_>, usize)> {
        if let Some((count, places, values)) = &self.sparse {
            let (mut low, mut high) = (0, *count);
            while low < high {
                let middle = (low + high) / 2;
                match (places.integer(middle, 0) as usize).cmp(&at) {
                    std::cmp::Ordering::Less => low = middle + 1,
                    std::cmp::Ordering::Equal => return Some((values, middle)),
                    std::cmp::Ordering::Greater => high = middle,
                }
            }
        }
        self.rows.as_ref().map(|rows| (rows, at))
    }
    /// Missing columns are 1, which is what the alpha of a colour has to be.
    pub(super) fn floats<const N: usize>(&self, at: usize) -> [f32; N] {
        let row = self.row(at);
        std::array::from_fn(|column| match row {
            _ if column >= self.width => 1.0,
            Some((rows, row)) => rows.float(row, column, self.normalized),
            None => 0.0,
        })
    }
    fn integer(&self, at: usize) -> u32 {
        self.row(at).map_or(0, |(rows, row)| rows.integer(row, 0))
    }
    /// Whole numbers in every column, and 0 in those that are missing.
    pub(super) fn integers<const N: usize>(&self, at: usize) -> [u32; N] {
        let row = self.row(at);
        std::array::from_fn(|column| match row {
            Some((rows, row)) if column < self.width => rows.integer(row, column),
            _ => 0,
        })
    }
    pub(super) fn is_float(&self) -> bool {
        self.rows.or(self.sparse.map(|s| s.2)).is_some_and(|r| r.component == ComponentType::F32)
    }

}

/// How a material's textures lie on the mesh.
#[derive(Clone, Copy, Debug, PartialEq)]
struct UvTransform {
    set: u32,
    offset: Vec2,
    rotation: f32,
    scale: Vec2,
}

impl UvTransform {
    const PLAIN: Self = Self { set: 0, offset: Vec2::ZERO, rotation: 0.0, scale: Vec2::ONE };

    fn of(set: u32, extension: Option<&json::extensions::texture::TextureTransform>) -> Self {
        let Some(e) = extension else { return Self { set, ..Self::PLAIN } };
        let whole = Self {
            set: e.tex_coord.unwrap_or(set),
            offset: e.offset.0.into(),
            rotation: e.rotation.0,
            scale: e.scale.0.into(),
        };
        let finite = whole.offset.is_finite() && whole.rotation.is_finite() && whole.scale.is_finite();
        if finite { whole } else { Self { set: whole.set, ..Self::PLAIN } }
    }

    /// `KHR_texture_transform`: scale, then rotate, then move.
    fn apply(&self, uv: Vec2) -> Vec2 {
        self.offset
            + Mat2::from_cols_array(&[
                self.rotation.cos(),
                -self.rotation.sin(),
                self.rotation.sin(),
                self.rotation.cos(),
            ]) * (uv * self.scale)
    }
}

/// Base colour, normal, ORM and emissive, and how they lie.
#[derive(Default)]
struct Textures {
    maps: [Option<ImageIndex>; 4],
    transform: Option<UvTransform>,
}

/// The materials of the meshes that are `wanted`.
fn used_materials(root: &json::Root, wanted: impl Fn(usize) -> bool) -> HashSet<usize> {
    let meshes = root.meshes.iter().enumerate().filter(|(index, _)| wanted(*index));
    meshes.flat_map(|(_, m)| &m.primitives).filter_map(|p| p.material.as_ref()).map(Index::value).collect()
}

fn read_textures(
    file: &File<'_>,
    material: &json::Material,
    index: usize,
    images: &mut Images<'_>,
    model: &mut ImportedModel,
) -> Result<Textures, ImportError> {
    let pbr = &material.pbr_metallic_roughness;
    // The extension's own type is only on the two plain kinds of reference. On the others it is in a map.
    let plain = |info: &json::texture::Info| {
        let transform = info.extensions.as_ref().and_then(|e| e.texture_transform.as_ref());
        (info.index, UvTransform::of(info.tex_coord, transform))
    };
    let other = |index, set, others: Option<&serde_json::Map<String, serde_json::Value>>| {
        let transform =
            others.and_then(|o| o.get("KHR_texture_transform")).and_then(|v| serde_json::from_value(v.clone()).ok());
        (index, UvTransform::of(set, transform.as_ref()))
    };
    let references = [
        pbr.base_color_texture.as_ref().map(plain),
        material.normal_texture.as_ref().map(|t| other(t.index, t.tex_coord, t.extensions.as_ref().map(|e| &e.others))),
        pbr.metallic_roughness_texture.as_ref().map(plain),
        material
            .occlusion_texture
            .as_ref()
            .map(|t| other(t.index, t.tex_coord, t.extensions.as_ref().map(|e| &e.others))),
        material.emissive_texture.as_ref().map(plain),
    ];
    let transform = references.iter().flatten().map(|(_, transform)| *transform).next();
    if references.iter().flatten().any(|(_, other)| Some(*other) != transform) {
        let name = name_or(material.name.as_deref(), "Material", index);
        model
            .warnings
            .push(format!("The textures of {name} use different UV sets. All use the set of the first texture."));
    }
    let mut found = [None; 5];
    for (found, reference) in found.iter_mut().zip(&references) {
        if let Some((texture, _)) = reference {
            *found = read_texture(file, texture, images, model)?;
        }
    }
    let [base, normal, metallic_roughness, occlusion, emissive] = found;
    let orm = images.combine(
        [occlusion.map(|i| (i, 0)), metallic_roughness.map(|i| (i, 1)), metallic_roughness.map(|i| (i, 2))],
        model,
    )?;
    Ok(Textures { maps: [base, normal, orm, emissive], transform })
}

fn read_texture(
    file: &File<'_>,
    texture: &Index<json::Texture>,
    images: &mut Images<'_>,
    model: &mut ImportedModel,
) -> Result<Option<ImageIndex>, ImportError> {
    let damaged = |message| ImportError::Damaged { name: images.model().into(), message };
    let texture = get(&file.root.textures, texture, "texture").map_err(damaged)?;
    // Textures in a format of an extension have no source, or one that is not there.
    let Some(image) = file.root.images.get(texture.source.value()) else {
        model.warnings.push("A texture has no PNG or JPEG image.".into());
        return Ok(None);
    };
    let at = texture.source.value();
    match (&image.uri, &image.buffer_view) {
        (Some(uri), _) => match data_uri(uri) {
            Some(bytes) => {
                let bytes = bytes.map_err(damaged)?;
                images.embedded(at, &name_or(image.name.as_deref(), "Image", at), &bytes, model)
            }
            None => {
                let path = percent_decoded(uri).map_err(damaged)?;
                images.file(&path, model)
            }
        },
        (None, Some(view)) => {
            let bytes =
                file.view(view).map_err(damaged)?;
            images.embedded(at, &name_or(image.name.as_deref(), "Image", at), bytes, model)
        }
        (None, None) => Err(damaged(format!("image {at} has no data"))),
    }
}

/// Whether a picture is clear in some places and solid in others. One that is half clear everywhere is glass.
pub(super) fn has_holes(image: &ImportedImage) -> bool {
    let any = |fits: fn(u8) -> bool| image.pixels.as_chunks::<4>().0.iter().any(|pixel| fits(pixel[3]));
    any(|alpha| alpha < 128) && any(|alpha| alpha > 250)
}

/// A number from the file, which can be anything JSON can write.
fn number(value: f32, lowest: f32, highest: f32, otherwise: f32) -> f32 {
    if value.is_finite() { value.clamp(lowest, highest) } else { otherwise }
}

fn read_material(material: &json::Material, index: usize, textures: Textures) -> (ImportedMaterial, UvTransform) {
    use json::material::AlphaMode;
    let pbr = &material.pbr_metallic_roughness;
    let extensions = material.extensions.as_ref();
    let share = |value: f32, otherwise| number(value, 0.0, 1.0, otherwise);
    let mode = match material.alpha_mode {
        Checked::Valid(mode) => mode,
        Checked::Invalid => AlphaMode::Opaque,
    };
    let mut base_color = Vec4::from(pbr.base_color_factor.0.map(|v| share(v, 1.0)));
    let transmission =
        extensions.and_then(|e| e.transmission.as_ref()).map_or(0.0, |t| share(t.transmission_factor.0, 0.0));
    let opacity = match mode {
        AlphaMode::Blend => base_color.w,
        _ => 1.0,
    };
    if mode == AlphaMode::Opaque {
        base_color.w = 1.0;
    }
    let clearcoat = extensions.and_then(|e| e.others.get("KHR_materials_clearcoat"));
    let clearcoat = |field: &str| {
        clearcoat.and_then(|c| c.get(field)).and_then(serde_json::Value::as_f64).map_or(0.0, |v| share(v as f32, 0.0))
    };

    // A body of glass or of a liquid colours what goes through it, the more the thicker it is.
    let volume = extensions.and_then(|e| e.others.get("KHR_materials_volume")).filter(|_| transmission > 0.0);
    let volume_number = |field: &str| volume?.get(field)?.as_f64().map(|v| v as f32).filter(|v| *v > 0.0);
    let thickness = volume_number("thicknessFactor");
    if let (Some(thickness), Some(distance)) = (thickness, volume_number("attenuationDistance")) {
        let color = volume.and_then(|v| v.get("attenuationColor")).and_then(serde_json::Value::as_array);
        for (channel, color) in base_color.as_mut().iter_mut().zip(color.into_iter().flatten().take(3)) {
            *channel *= share(color.as_f64().unwrap_or(1.0) as f32, 1.0).powf((thickness / distance).min(1e6));
        }
    }

    // A plain scale stays a number the artist can change. Anything more goes into the mesh's own UVs.
    let transform = textures.transform.unwrap_or(UvTransform::PLAIN);
    let only_scale = transform.offset == Vec2::ZERO && transform.rotation == 0.0;
    let (uv_scale, baked) = if only_scale {
        (transform.scale, UvTransform { set: transform.set, ..UvTransform::PLAIN })
    } else {
        (Vec2::ONE, transform)
    };
    let [base_color_map, normal_map, orm_map, emissive_map] = textures.maps;
    let material = ImportedMaterial {
        name: name_or(material.name.as_deref(), "Material", index),
        base_color,
        metallic: share(pbr.metallic_factor.0, 1.0),
        roughness: share(pbr.roughness_factor.0, 1.0),
        emissive: Vec3::from(material.emissive_factor.0.map(|v| share(v, 0.0))),
        emissive_strength: extensions
            .and_then(|e| e.emissive_strength.as_ref())
            .map_or(1.0, |e| number(e.emissive_strength.0, 0.0, f32::MAX, 1.0)),
        normal_strength: material.normal_texture.as_ref().map_or(1.0, |t| number(t.scale, -100.0, 100.0, 1.0)),
        occlusion: material.occlusion_texture.as_ref().map_or(1.0, |t| share(t.strength.0, 1.0)),
        clearcoat: clearcoat("clearcoatFactor"),
        clearcoat_roughness: clearcoat("clearcoatRoughnessFactor"),
        opacity: opacity * (1.0 - transmission),
        filled: if thickness.is_some() { 1.0 } else { 0.0 },
        ior: extensions.and_then(|e| e.ior.as_ref()).map_or(1.5, |i| number(i.ior.0, 1.0, 5.0, 1.5)),
        alpha_cutout: if mode == AlphaMode::Mask {
            share(material.alpha_cutoff.unwrap_or_default().0, 0.5)
        } else {
            0.0
        },
        two_sided: material.double_sided,
        translucency: extensions
            .and_then(|e| e.others.get("KHR_materials_diffuse_transmission")?.get("diffuseTransmissionFactor")?.as_f64())
            .map_or(0.0, |v| share(v as f32, 0.0)),
        unlit: extensions.is_some_and(|e| e.unlit.is_some()),
        uv_scale,
        base_color_map,
        normal_map,
        orm_map,
        emissive_map,
        share: 0.0,
    };
    (material, baked)
}

fn read_mesh(
    file: &File<'_>,
    mesh: &json::Mesh,
    name: String,
    model: &mut ImportedModel,
    transforms: &[UvTransform],
    triangles: &mut u64,
) -> Result<ImportedMesh> {
    let (morphs, mut unshaped) = gltf_morph::targets(mesh);
    let mut whole = TriMesh { morphs, ..TriMesh::default() };
    let mut slots = Slots::default();
    let (mut tangents, mut other_modes) = (false, false);
    for primitive in &mesh.primitives {
        let has = |semantic| primitive.attributes.contains_key(&Checked::Valid(semantic));
        tangents |= has(Semantic::Tangents);
        let mode = valid(&primitive.mode, "mode")?;
        if !matches!(mode, Mode::Triangles | Mode::TriangleStrip | Mode::TriangleFan) {
            other_modes = true;
            continue;
        }
        let material = primitive
            .material
            .as_ref()
            .map(|m| get(&file.root.materials, m, "material").map(|_| m.value()))
            .transpose()?;
        let slot = slots.of(material)?;
        let transform = material.map_or(UvTransform::PLAIN, |m| transforms[m]);
        let part = read_primitive(file, primitive, mode, transform, triangles, &whole.morphs, &mut unshaped)?;
        if unshaped.is_some() {
            whole.morphs.clear();
        }
        append(&mut whole, part, slot)?;
    }
    if let Some(message) = unshaped {
        model.warnings.push(format!("{name} is imported without its shape keys: {message}."));
    }
    if whole.influences.iter().any(|influence| influence.weights == [0; 4]) {
        if whole.influences.iter().any(|influence| *influence == TOO_FAR) {
            model.warnings.push(format!("{name} uses more than {MAX_BONES} joints. It isn't animated."));
            whole.influences.clear();
        } else {
            // A part without bones beside one with them.
            let stiff = |influence: &mut Influence| if influence.weights == [0; 4] { *influence = Influence::stiff(0) };
            whole.influences.iter_mut().for_each(stiff);
        }
    }
    for (found, what) in [
        (
            tangents,
            "has its own tangents. They are recalculated from the UVs. Normal maps can differ slightly at mirrored UVs",
        ),
        (other_modes, "has points or lines, which aren't supported"),
    ] {
        if found {
            model.warnings.push(format!("{name} {what}."));
        }
    }
    Ok(slots.finish(whole, name, &model.materials))
}

/// Stands for a vertex that names a joint past the last one it can.
const TOO_FAR: Influence = Influence { bones: [255; 4], weights: [0; 4] };

/// The corners of triangle `at`, as places in the list of indices.
fn corners(mode: Mode, at: usize) -> [usize; 3] {
    match mode {
        // Every second triangle of a strip runs the other way round.
        Mode::TriangleStrip if at % 2 == 1 => [at + 1, at, at + 2],
        Mode::TriangleStrip => [at, at + 1, at + 2],
        Mode::TriangleFan => [at + 1, at + 2, 0],
        _ => [at * 3, at * 3 + 1, at * 3 + 2],
    }
}

fn read_primitive(
    file: &File<'_>,
    primitive: &json::mesh::Primitive,
    mode: Mode,
    transform: UvTransform,
    budget: &mut u64,
    targets: &[Target],
    unshaped: &mut Option<String>,
) -> Result<TriMesh> {
    let attribute = |semantic: Semantic, types: &[Type]| {
        let accessor = primitive.attributes.get(&Checked::Valid(semantic));
        accessor.map(|accessor| file.elements(accessor, types)).transpose()
    };
    let Some(positions) = attribute(Semantic::Positions, &[Type::Vec3])? else { return Ok(TriMesh::default()) };
    let normals = attribute(Semantic::Normals, &[Type::Vec3])?;
    let uvs = attribute(Semantic::TexCoords(transform.set), &[Type::Vec2])?;
    let colors = attribute(Semantic::Colors(0), &[Type::Vec3, Type::Vec4])?;
    for other in [&normals, &uvs, &colors].into_iter().flatten() {
        if other.count != positions.count {
            return Err(format!("number of attribute elements differs: {} and {}", positions.count, other.count));
        }
    }
    let bones = Bones::new(file, primitive, positions.count)?;
    let indices = primitive.indices.as_ref().map(|indices| file.elements(indices, &[Type::Scalar])).transpose()?;
    if indices.as_ref().is_some_and(Elements::is_float) {
        return Err("indices must be integers".into());
    }
    let listed = indices.as_ref().map_or(positions.count, |i| i.count);
    let count = if mode == Mode::Triangles { listed / 3 } else { listed.saturating_sub(2) };
    // Nothing was allocated so far. The sum of all primitives has to be explained by the size of the file.
    *budget = budget.checked_sub(count as u64).ok_or("the number of triangles exceeds the available data")?;

    // Primitives often share one long list of vertices, so only those that are used are read.
    let mut mesh = TriMesh { colors: colors.is_some().then(Vec::new), ..Default::default() };
    let mut places: HashMap<u32, u32> = HashMap::new();
    for triangle in 0..count {
        let mut face = [0; 3];
        for (corner, at) in face.iter_mut().zip(corners(mode, triangle)) {
            let vertex = indices.as_ref().map_or(at as u32, |i| i.integer(at));
            if vertex as usize >= positions.count {
                return Err(format!("an index refers to vertex {vertex} of {}", positions.count));
            }
            *corner = *places.entry(vertex).or_insert_with(|| {
                let vertex = vertex as usize;
                mesh.positions.push(positions.floats::<3>(vertex).into());
                mesh.normals.push(
                    normals.as_ref().map_or(Vec3::ZERO, |n| Vec3::from(n.floats::<3>(vertex)).normalize_or_zero()),
                );
                mesh.uvs
                    .push(uvs.as_ref().map_or(Vec2::ZERO, |u| finite(transform.apply(u.floats::<2>(vertex).into()))));
                if let (Some(into), Some(colors)) = (&mut mesh.colors, &colors) {
                    into.push(colors.floats::<4>(vertex).map(|v| (number(v, 0.0, 1.0, 1.0) * 255.0).round() as u8));
                }
                if let Some(bones) = &bones {
                    mesh.influences.push(bones.at(vertex).unwrap_or(TOO_FAR));
                }
                mesh.positions.len() as u32 - 1
            });
        }
        // Strips are sewn together with triangles that have no area.
        if face[0] != face[1] && face[1] != face[2] && face[2] != face[0] {
            mesh.indices.push(face);
        }
    }
    if mesh.positions.iter().any(|p| !p.is_finite()) {
        return Err("a position isn't finite".into());
    }
    if let Some(morphs) = primitive.targets.as_ref().filter(|_| !targets.is_empty()) {
        match gltf_morph::deltas(file, targets, morphs, positions.count, &places) {
            Ok(morphs) => mesh.morphs = morphs,
            Err(message) => *unshaped = Some(message),
        }
    }
    match normals {
        // glTF asks for flat faces when a mesh has no normals. A few damaged ones are only repaired.
        None => fill_flat_normals(&mut mesh),
        Some(_) => fill_normals(&mut mesh),
    }
    Ok(mesh)
}

fn finite(uv: Vec2) -> Vec2 {
    if uv.is_finite() { uv } else { Vec2::ZERO }
}

/// Puts a part with one material behind the others.
fn append(whole: &mut TriMesh, part: TriMesh, slot: u8) -> Result<()> {
    let first = u32::try_from(whole.positions.len())
        .ok()
        .filter(|first| first.checked_add(part.positions.len() as u32).is_some());
    let first = first.ok_or("too many vertices")?;
    if part.colors.is_some() || whole.colors.is_some() {
        let mut colors = whole.colors.take().unwrap_or_else(|| vec![[255; 4]; whole.positions.len()]);
        colors.extend(part.colors.unwrap_or_else(|| vec![[255; 4]; part.positions.len()]));
        whole.colors = Some(colors);
    }
    if !part.influences.is_empty() || !whole.influences.is_empty() {
        whole.influences.resize(whole.positions.len(), Influence::default());
        whole.influences.extend(part.influences);
        whole.influences.resize(whole.positions.len() + part.positions.len(), Influence::default());
    }
    for (whole, own) in whole.morphs.iter_mut().zip(part.morphs) {
        whole.vertices.extend(own.vertices.into_iter().map(|(index, delta)| (index + first, delta)));
    }
    whole.triangle_slots.resize(whole.triangle_slots.len() + part.indices.len(), slot);
    whole.indices.extend(part.indices.iter().map(|face| face.map(|v| v + first)));
    whole.positions.extend(part.positions);
    whole.normals.extend(part.normals);
    whole.uvs.extend(part.uvs);
    Ok(())
}

/// The nodes of the scene, or of the whole file if it has no scene, with parents before their children, and the number
/// that each has in the file.
fn read_nodes(root: &json::Root) -> Result<(Vec<ImportedNode>, Vec<usize>)> {
    let mut parents: Vec<Option<usize>> = vec![None; root.nodes.len()];
    for (index, node) in root.nodes.iter().enumerate() {
        for child in node.children.iter().flatten() {
            match parents.get_mut(child.value()) {
                Some(parent @ None) => *parent = Some(index),
                Some(Some(_)) => return Err(format!("node {} has more than one parent", child.value())),
                None => return Err(format!("node {index} has a missing child {}", child.value())),
            }
        }
    }
    let tops: Vec<usize> = (0..root.nodes.len()).filter(|n| parents[*n].is_none()).collect();
    // With one parent each, a walk from the tops visits a node once, and never one that is part of a ring.
    let below = |tops: &[usize]| {
        let mut order: Vec<(usize, Option<usize>)> = tops.iter().map(|top| (*top, None)).collect();
        let mut at = 0;
        while let Some((node, _)) = order.get(at).copied() {
            order.extend(root.nodes[node].children.iter().flatten().map(|child| (child.value(), Some(at))));
            at += 1;
        }
        order
    };
    let mut order = below(&tops);
    if order.len() != root.nodes.len() {
        return Err("the node hierarchy is circular".into());
    }
    let scene = match &root.scene {
        Some(scene) => Some(get(&root.scenes, scene, "scene")?),
        None => root.scenes.first(),
    };
    if let Some(scene) = scene {
        let mut chosen: Vec<usize> = scene.nodes.iter().map(Index::value).collect();
        if let Some(wrong) = chosen.iter().find(|n| parents.get(**n).is_none_or(Option::is_some)) {
            return Err(format!("the scene refers to node {wrong}, which is missing or has a parent"));
        }
        let mut seen = vec![false; root.nodes.len()];
        chosen.retain(|node| !std::mem::replace(&mut seen[*node], true));
        order = below(&chosen);
    }
    let numbers = order.iter().map(|(index, _)| *index).collect();
    let nodes = order
        .into_iter()
        .map(|(index, parent)| {
            let node = &root.nodes[index];
            let mesh =
                node.mesh.as_ref().map(|mesh| get(&root.meshes, mesh, "mesh").map(|_| mesh.value())).transpose()?;
            let transform =
                local_transform(node).ok_or_else(|| format!("the transform of node {index} isn't finite"))?;
            let skin =
                node.skin.as_ref().map(|skin| get(&root.skins, skin, "skin").map(|_| skin.value())).transpose()?;
            Ok(ImportedNode { name: name_or(node.name.as_deref(), "Node", index), parent, transform, mesh, skin })
        })
        .collect::<Result<_>>()?;
    Ok((nodes, numbers))
}

fn local_transform(node: &json::Node) -> Option<Affine3A> {
    let transform = match &node.matrix {
        Some(matrix) => Affine3A::from_mat4(Mat4::from_cols_array(matrix)),
        None => {
            let rotation = node.rotation.unwrap_or_default().0;
            // A quaternion of zeros turns nothing.
            let rotation = Vec4::from(rotation).try_normalize().map_or(Quat::IDENTITY, Quat::from_vec4);
            Affine3A::from_scale_rotation_translation(
                node.scale.map_or(Vec3::ONE, Vec3::from),
                rotation,
                node.translation.map_or(Vec3::ZERO, Vec3::from),
            )
        }
    };
    let given =
        [node.scale, node.translation].into_iter().flatten().flatten().chain(node.rotation.iter().flat_map(|r| r.0));
    (transform.is_finite() && given.into_iter().all(f32::is_finite)).then_some(transform)
}
