//! `.glb`, `.gltf` and `.obj` import. Slot 1A fills [`import`]; the types are the contract the cook
//! service (2C) and Hex (4D) build on.

use glam::{Affine3A, Vec2, Vec3, Vec4};
// Named here for slot 1A, which reads glTF and its extensions with them.
use gltf as _;
use serde_json as _;

use crate::TriMesh;

/// Reads the files a model names, such as a `.bin`, a texture or an `.mtl`, by the path written in it.
pub trait ImportFiles {
    fn read(&self, path: &str) -> std::io::Result<Vec<u8>>;
}

/// For models that hold everything themselves.
pub struct NoFiles;
impl ImportFiles for NoFiles {
    fn read(&self, path: &str) -> std::io::Result<Vec<u8>> {
        Err(std::io::Error::new(std::io::ErrorKind::NotFound, format!("no file {path}")))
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

#[derive(Clone, Debug, PartialEq)]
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
    pub ior: f32,
    /// 0 for no alpha test.
    pub alpha_cutout: f32,
    pub two_sided: bool,
    pub unlit: bool,
    pub uv_scale: Vec2,
    pub base_color_map: Option<ImageIndex>,
    pub normal_map: Option<ImageIndex>,
    /// Occlusion in red, roughness in green, metallic in blue.
    pub orm_map: Option<ImageIndex>,
    pub emissive_map: Option<ImageIndex>,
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
            ior: 1.5,
            alpha_cutout: 0.0,
            two_sided: false,
            unlit: false,
            uv_scale: Vec2::ONE,
            base_color_map: None,
            normal_map: None,
            orm_map: None,
            emissive_map: None,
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
    #[error("{name}: cannot import this kind of file")]
    UnknownFormat { name: String },
    #[error("{name}: {message}")]
    Damaged { name: String, message: String },
    #[error("{name}: cannot read {file}: {source}")]
    File { name: String, file: String, source: std::io::Error },
    #[error("{name}: the importer is not built yet")]
    NotBuilt { name: String },
}

/// Reads a model. `name` is its path or file name: it picks the format and stands in front of messages.
pub fn import(name: &str, _bytes: &[u8], _files: &dyn ImportFiles) -> Result<ImportedModel, ImportError> {
    match ModelFormat::of(name) {
        Some(_) => Err(ImportError::NotBuilt { name: name.into() }),
        None => Err(ImportError::UnknownFormat { name: name.into() }),
    }
}
