//! `.glb`, `.gltf` and `.obj` import. The types are the contract the cook service (2C) and Hex (4D) build on.
//!
//! A model comes from anywhere, so nothing in it is believed. Every index and offset is checked before it
//! is used, memory is taken in proportion to the bytes that are really there, and a path that leads out of
//! the folder it may use is an error.

use glam::{Affine3A, Vec2, Vec3, Vec4};

use crate::rig::Clip;
use crate::{MaterialSlot, RasterClass, TriMesh};

mod files;
mod gltf_morph;
mod gltf_motion;
mod gltf_reader;
mod images;
mod obj_reader;
mod packed;

pub use files::FolderFiles;
pub use images::{pack_orm, read_image};

/// Reads the files a model names, such as a `.bin`, a texture or an `.mtl`, by the path written in it.
pub trait ImportFiles {
    /// `path` is clean: it has no `..`, and `/` between its parts.
    fn read(&self, path: &str) -> std::io::Result<Vec<u8>>;

    /// Where the model lies, seen from where [`read`](Self::read)'s paths start. The paths in a model start
    /// here, and may lead out of this folder but never further up than `read` reaches.
    fn folder(&self) -> &str {
        ""
    }
}

/// For models that hold everything themselves.
pub struct NoFiles;
impl ImportFiles for NoFiles {
    fn read(&self, path: &str) -> std::io::Result<Vec<u8>> {
        Err(std::io::Error::new(std::io::ErrorKind::NotFound, format!("file {path} not found")))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ModelFormat {
    /// Binary or text glTF, told apart by the first bytes.
    Gltf,
    Obj,
}

impl ModelFormat {
    /// By extension, whatever its case.
    pub fn of(path: &str) -> Option<Self> {
        let extension = path.rsplit_once('.')?.1;
        ["glb", "gltf"]
            .iter()
            .any(|e| extension.eq_ignore_ascii_case(e))
            .then_some(Self::Gltf)
            .or_else(|| extension.eq_ignore_ascii_case("obj").then_some(Self::Obj))
    }
}

#[derive(Clone, Debug, Default)]
pub struct ImportedModel {
    /// Parents come before their children.
    pub nodes: Vec<ImportedNode>,
    pub meshes: Vec<ImportedMesh>,
    pub materials: Vec<ImportedMaterial>,
    pub images: Vec<ImportedImage>,
    pub skins: Vec<ImportedSkin>,
    /// Their tracks name nodes by their places in `nodes`.
    pub clips: Vec<Clip>,
    /// Per-node defaults that override the mesh defaults. A node without an override has no entry.
    pub morph_weights: std::collections::HashMap<usize, Vec<f32>>,
    /// What was read but is worth telling the artist, such as non-manifold edges or a skin.
    pub warnings: Vec<String>,
}

#[derive(Clone, Debug)]
pub struct ImportedNode {
    pub name: String,
    pub parent: Option<usize>,
    /// Relative to the parent.
    pub transform: Affine3A,
    pub mesh: Option<usize>,
    /// For a mesh whose vertices go with other nodes. Then the place of this one doesn't count.
    pub skin: Option<usize>,
}

/// The nodes that vertices go with. [`TriMesh::influences`] of an [`ImportedMesh`] are places in this list.
#[derive(Clone, Debug, Default)]
pub struct ImportedSkin {
    /// Each a place in [`ImportedModel::nodes`], and the way from the mesh to that node.
    pub joints: Vec<(usize, Affine3A)>,
}

/// What a model is put together from, without its triangles and pictures.
#[derive(Clone, Debug, Default)]
pub struct ModelOutline {
    /// Parents come before their children. A node's `mesh` is a place in `parts`, and a part that several nodes
    /// use is one mesh for all of them.
    pub nodes: Vec<ImportedNode>,
    /// A name for each mesh, all different. [`import_part`] knows the mesh by it.
    pub parts: Vec<String>,
}

#[derive(Clone, Debug, Default)]
pub struct ImportedMesh {
    pub name: String,
    pub mesh: TriMesh,
    /// The material of each slot of `mesh`, an index into [`ImportedModel::materials`].
    pub slot_materials: Vec<Option<usize>>,
}

/// An index into [`ImportedModel::images`].
pub type ImageIndex = usize;

#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct ImportedMaterial {
    pub name: String,
    pub base_color: Vec4,
    pub metallic: f32,
    pub roughness: f32,
    pub emissive: Vec3,
    pub emissive_strength: f32,
    pub normal_strength: f32,
    pub occlusion: f32,
    pub clearcoat: f32,
    pub clearcoat_roughness: f32,
    pub opacity: f32,
    /// 1 for a body of glass or of a liquid, whose `base_color` is what is left of white light behind it. 0 for a thin
    /// pane.
    pub filled: f32,
    pub ior: f32,
    /// 0 for no alpha test.
    pub alpha_cutout: f32,
    pub two_sided: bool,
    /// How much of the light behind it comes through, as with a leaf. A reader that finds nothing about it in the file asks
    /// [`light_through`].
    pub translucency: f32,
    pub unlit: bool,
    pub uv_scale: Vec2,
    pub base_color_map: Option<ImageIndex>,
    pub normal_map: Option<ImageIndex>,
    /// Occlusion in red, roughness in green, metallic in blue.
    pub orm_map: Option<ImageIndex>,
    pub emissive_map: Option<ImageIndex>,
    /// Which part of the surface of a mesh has it. The cook fills it in, as one material can be on several meshes.
    pub share: f32,
}

impl Default for ImportedMaterial {
    /// glTF's defaults.
    fn default() -> Self {
        Self {
            name: String::new(),
            base_color: Vec4::ONE,
            metallic: 1.0,
            roughness: 1.0,
            emissive: Vec3::ZERO,
            emissive_strength: 1.0,
            normal_strength: 1.0,
            occlusion: 1.0,
            clearcoat: 0.0,
            clearcoat_roughness: 0.0,
            opacity: 1.0,
            filled: 0.0,
            ior: 1.5,
            alpha_cutout: 0.0,
            two_sided: false,
            translucency: 0.0,
            unlit: false,
            uv_scale: Vec2::ONE,
            base_color_map: None,
            normal_map: None,
            orm_map: None,
            emissive_map: None,
            share: 0.0,
        }
    }
}

/// 8-bit RGBA, rows from the top.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ImportedImage {
    pub name: String,
    pub width: u32,
    pub height: u32,
    pub pixels: Vec<u8>,
}

#[derive(Debug, thiserror::Error)]
pub enum ImportError {
    #[error("{name}: unsupported file format")]
    UnknownFormat { name: String },
    #[error("{name}: {message}")]
    Damaged { name: String, message: String },
    #[error("{name}: can't read {file}: {source}")]
    File { name: String, file: String, source: std::io::Error },
    /// No importer gives this any more.
    #[error("{name}: no importer for this format yet")]
    NotBuilt { name: String },
}

/// The nodes of a model and the names of its meshes. It reads no other file, and an `.obj` has no parts.
pub fn outline(name: &str, bytes: &[u8]) -> Result<ModelOutline, ImportError> {
    match ModelFormat::of(name) {
        Some(ModelFormat::Gltf) => gltf_reader::outline(name, bytes),
        Some(ModelFormat::Obj) => Ok(ModelOutline::default()),
        None => Err(ImportError::UnknownFormat { name: name.into() }),
    }
}

/// Reads one mesh of a model, as it is before its nodes place it, with the materials and pictures it needs and
/// no others. `part` is a name that [`outline`] gives. The model has one node, which has that mesh and moves nothing.
pub fn import_part(
    name: &str,
    bytes: &[u8],
    files: &dyn ImportFiles,
    part: &str,
) -> Result<ImportedModel, ImportError> {
    match ModelFormat::of(name) {
        Some(ModelFormat::Gltf) => gltf_reader::read(name, bytes, files, Some(part)).map(with_few_warnings),
        Some(ModelFormat::Obj) => {
            Err(ImportError::Damaged { name: name.into(), message: "an .obj file is a single mesh and has no parts".into() })
        }
        None => Err(ImportError::UnknownFormat { name: name.into() }),
    }
}

/// A glTF that is open. Hundreds of parts can stand on one file, and [`import_part`] reads all of that file for each of
/// them. This reads it once, and each material with its pictures when somebody asks for it.
pub struct OpenModel(gltf_reader::Package);

pub use gltf_reader::PackedMaterial;

impl OpenModel {
    /// Reads the text and the buffers, and no pictures. An `.obj` has no parts, so it can't be opened.
    pub fn open(name: &str, bytes: &[u8], files: &dyn ImportFiles) -> Result<Self, ImportError> {
        match ModelFormat::of(name) {
            Some(ModelFormat::Gltf) => gltf_reader::Package::open(name, bytes, files).map(Self),
            Some(ModelFormat::Obj) => {
                Err(ImportError::Damaged { name: name.into(), message: "an .obj file is a single mesh and has no parts".into() })
            }
            None => Err(ImportError::UnknownFormat { name: name.into() }),
        }
    }

    /// The numbers of the materials that a part needs, in rising order. `part` is a name that [`outline`] gives.
    pub fn materials_of(&self, part: &str) -> Result<Vec<usize>, ImportError> {
        self.0.materials_of(part)
    }

    /// Reads one material and decodes its pictures.
    pub fn material(&self, number: usize, files: &dyn ImportFiles) -> Result<PackedMaterial, ImportError> {
        self.0.material(number, files)
    }

    /// The same as [`import_part`], but without pictures: the maps of the materials are what `materials` says.
    /// Give it those that [`materials_of`](Self::materials_of) names, with their numbers.
    pub fn part(&self, part: &str, materials: &[(usize, &PackedMaterial)]) -> Result<ImportedModel, ImportError> {
        self.0.part(part, materials).map(with_few_warnings)
    }
}

/// More than anybody reads.
const MAX_WARNINGS: usize = 100;

/// Reads a model. `name` is its path or file name: it picks the format and stands in front of messages.
///
/// Only paths that stay in the folder of `files` reach it. That is the model's own folder, or its project if
/// [`ImportFiles::folder`] says where in it the model lies.
pub fn import(name: &str, bytes: &[u8], files: &dyn ImportFiles) -> Result<ImportedModel, ImportError> {
    match ModelFormat::of(name) {
        Some(ModelFormat::Gltf) => gltf_reader::read(name, bytes, files, None),
        Some(ModelFormat::Obj) => obj_reader::read(name, bytes, files),
        None => Err(ImportError::UnknownFormat { name: name.into() }),
    }
    .map(with_few_warnings)
}

/// The nodes of a model with its skins and clips, and none of its meshes, materials and pictures. A node says which mesh it
/// has, but that isn't there. An `.obj` has nothing that moves.
pub fn import_motion(name: &str, bytes: &[u8], files: &dyn ImportFiles) -> Result<ImportedModel, ImportError> {
    match ModelFormat::of(name) {
        Some(ModelFormat::Gltf) => gltf_reader::read_motion(name, bytes, files).map(with_few_warnings),
        Some(ModelFormat::Obj) => Ok(ImportedModel::default()),
        None => Err(ImportError::UnknownFormat { name: name.into() }),
    }
}

fn with_few_warnings(mut model: ImportedModel) -> ImportedModel {
    // A broken exporter makes the same mistake in every face.
    let more = model.warnings.len().saturating_sub(MAX_WARNINGS);
    if more > 0 {
        model.warnings.truncate(MAX_WARNINGS);
        model.warnings.push(format!("{more} more warnings."));
    }
    model
}

/// Collects the slots of one mesh. A slot stands for one material of the file.
#[derive(Default)]
struct Slots {
    materials: Vec<Option<usize>>,
}

impl Slots {
    /// The slot of a material. A mesh has at most 256, because each triangle keeps its slot in a byte.
    fn of(&mut self, material: Option<usize>) -> Result<u8, String> {
        let at = self.materials.iter().position(|m| *m == material).unwrap_or_else(|| {
            self.materials.push(material);
            self.materials.len() - 1
        });
        u8::try_from(at).map_err(|_| "a mesh uses more than 256 materials".into())
    }

    fn finish(self, mesh: TriMesh, name: String, materials: &[ImportedMaterial]) -> ImportedMesh {
        let slot = |material: &Option<usize>| match material.and_then(|m| materials.get(m)) {
            Some(material) => MaterialSlot { name: material.name.clone(), raster: raster_class(material) },
            None => MaterialSlot::opaque("Default"),
        };
        let slots = self.materials.iter().map(slot).collect();
        ImportedMesh { name, mesh: TriMesh { slots, ..mesh }, slot_materials: self.materials }
    }
}

/// How much light comes through leaves whose file doesn't say it.
const LEAF: f32 = 0.6;

/// How much light comes through a material whose file doesn't say it. What has holes and two sides is a leaf, unless it is metal like
/// the wire of a fence. Its picture has to have the holes, as some programs write that they cut out for every wall. Needles are often
/// triangles without holes, and there only the name is left to go by. Hair has holes and two sides as well, and light through it would
/// make it grey, so a name that says hair is none, unless it says a plant too, like maidenhair fern. It can be set as
/// `Material3D::translucency` where this guesses wrong.
fn light_through(material: &ImportedMaterial, images: &[ImportedImage]) -> f32 {
    if !material.two_sided || material.unlit || material.opacity < 1.0 {
        return 0.0;
    }
    // A glTF that says nothing about metal means all of it, so a name that says leaf counts for more. One like flower may be a pot,
    // so it only does with holes.
    let name = material.name.to_lowercase();
    let named = |parts: &[&str]| parts.iter().any(|part| name.contains(part));
    let holes = || {
        let picture = material.base_color_map.and_then(|map| images.get(map));
        material.alpha_cutout > 0.0 && picture.is_some_and(gltf_reader::has_holes)
    };
    let hair = || named(&["hair", "lash", "beard", "fur"]) || name.replace("brown", "").contains("brow");
    // Branch cards can have the same cutout and two sides as their leaves.
    // Match whole words so boxwood and other plant names keep their leaves.
    let wood = || name.split(|c: char| !c.is_alphabetic()).any(|word| matches!(word, "wood" | "bark" | "trunk"));
    let leaf = named(&["leaf", "leaves", "foliage", "needle", "twig", "fern"])
        || holes() && !wood() && (named(&["hedge", "flower", "ivy", "plant", "grass", "bush"]) || !hair() && !is_metal(material, images));
    if leaf { LEAF } else { 0.0 }
}

/// Whether most of what is seen of a material is metal.
fn is_metal(material: &ImportedMaterial, images: &[ImportedImage]) -> bool {
    let picture = |map: Option<ImageIndex>| images.get(map?).filter(|image| !image.pixels.is_empty());
    // Sixty-four places each way are plenty for a mean.
    let at = |image: &ImportedImage, x: u32, y: u32, channel: usize| {
        let place = |at: u32, side: u32| (u64::from(at) * u64::from(side) / 64) as usize;
        let pixel = place(y, image.height) * image.width as usize + place(x, image.width);
        image.pixels.get(pixel * 4 + channel).map_or(0.0, |value| f32::from(*value) / 255.0)
    };
    let Some(surface) = picture(material.orm_map) else { return material.metallic >= 0.5 };
    let color = picture(material.base_color_map);
    let (mut metal, mut seen) = (0.0, 0.0);
    for (x, y) in (0..64).flat_map(|y| (0..64).map(move |x| (x, y))) {
        // What lies in a hole says nothing.
        if color.is_none_or(|color| at(color, x, y, 3) * material.base_color.w >= material.alpha_cutout) {
            metal += at(surface, x, y, 2);
            seen += 1.0;
        }
    }
    material.metallic * metal >= 0.5 * f32::max(seen, 1.0)
}

fn raster_class(material: &ImportedMaterial) -> RasterClass {
    if material.two_sided || material.alpha_cutout > 0.0 { RasterClass::Masked } else { RasterClass::Opaque }
}

/// The name written in the file, or one made from its place.
fn name_or(name: Option<&str>, kind: &str, index: usize) -> String {
    match name.map(str::trim) {
        Some(name) if !name.is_empty() => name.into(),
        _ => format!("{kind} {index}"),
    }
}

#[cfg(test)]
mod tests;
