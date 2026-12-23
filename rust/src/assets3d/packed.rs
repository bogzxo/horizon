//! What a finished game brings instead of its models: which cooked files stand for what its scenes ask for. With it a
//! player needs neither the models nor the time to cook them.

use std::collections::BTreeMap;
use std::path::Path;

use glam::Affine3A;
use serde::{Deserialize, Serialize};

use super::cache::Key;
use super::texture::{TextureFile, TextureKind, TextureSource};
use super::{AssetPath, CACHE_DIRECTORY, CookId, CookedMesh};
use crate::render3d::nanite::mesh3d::import::{ImportedMaterial, ImportedNode, ModelOutline};
use crate::render3d::nanite::{CookOptions, PlantSway};

/// Its place in the project of the finished game, beside the cooked files.
pub const PACKED_INDEX: &str = "packed.json";

/// Cooked files with their names, as a scene knows them.
#[derive(Default, Serialize, Deserialize)]
pub struct PackedIndex {
    /// Which cooker made the files. Another one can't read them.
    cooker: Option<CookId>,
    /// One for each way in which the wind moves it.
    meshes: BTreeMap<AssetPath, Vec<PackedMesh>>,
    textures: BTreeMap<String, PackedTexture>,
    outlines: BTreeMap<AssetPath, PackedOutline>,
}

#[derive(Clone, Serialize, Deserialize)]
pub(super) struct PackedMesh {
    pub plant: Option<PlantSway>,
    pub mesh: CookId,
    pub materials: Vec<Option<ImportedMaterial>>,
    pub textures: Vec<PackedTexture>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct PackedTexture {
    pub id: CookId,
    pub name: String,
    pub size: u32,
    pub kind: TextureKind,
}

#[derive(Serialize, Deserialize)]
struct PackedOutline {
    nodes: Vec<PackedNode>,
    parts: Vec<String>,
}

#[derive(Serialize, Deserialize)]
struct PackedNode {
    name: String,
    parent: Option<usize>,
    transform: [f32; 12],
    mesh: Option<usize>,
}

fn cooker() -> CookId {
    Key::new("packed 4").cooker(&CookOptions::default()).finish()
}

/// A name for what a material asks for.
fn texture_key(source: &TextureSource, kind: TextureKind) -> String {
    match source {
        TextureSource::File(path) => format!("{kind:?} {}", path.as_str()),
        TextureSource::Orm { occlusion, roughness, metallic } => {
            format!("{kind:?} {}|{}|{}", occlusion.as_str(), roughness.as_str(), metallic.as_str())
        }
    }
}

impl From<&TextureFile> for PackedTexture {
    fn from(texture: &TextureFile) -> Self {
        Self { id: texture.id, name: texture.name.to_string(), size: texture.size, kind: texture.kind }
    }
}

impl PackedIndex {
    pub fn new() -> Self {
        Self { cooker: Some(cooker()), ..Self::default() }
    }

    /// The one in a project's folder, if it has one that this cooker can use.
    pub(super) fn read(root: &Path) -> Self {
        let text = std::fs::read(root.join(CACHE_DIRECTORY).join(PACKED_INDEX)).unwrap_or_default();
        if text.is_empty() {
            return Self::default();
        }
        match serde_json::from_slice(&text) {
            Ok::<Self, _>(read) if read.cooker == Some(cooker()) => read,
            _ => {
                crate::core::log_warning!("The cooked models were made by another version of the engine. Publish the game again.");
                Self::default()
            }
        }
    }

    pub fn to_json(&self) -> Vec<u8> {
        serde_json::to_vec(self).unwrap_or_default()
    }

    pub fn add_mesh(&mut self, path: &AssetPath, plant: Option<PlantSway>, cooked: &CookedMesh) {
        let textures = cooked.textures.iter().map(PackedTexture::from).collect();
        let mesh = PackedMesh { plant, mesh: cooked.id, materials: cooked.materials.to_vec(), textures };
        self.meshes.entry(path.clone()).or_default().push(mesh);
    }

    pub fn add_texture(&mut self, source: &TextureSource, kind: TextureKind, texture: &TextureFile) {
        self.textures.insert(texture_key(source, kind), texture.into());
    }

    pub fn add_outline(&mut self, path: &AssetPath, outline: &ModelOutline) {
        let nodes = outline.nodes.iter().map(|node| PackedNode {
            name: node.name.clone(),
            parent: node.parent,
            transform: node.transform.to_cols_array(),
            mesh: node.mesh,
        });
        self.outlines.insert(path.clone(), PackedOutline { nodes: nodes.collect(), parts: outline.parts.clone() });
    }

    /// The mesh for this wind. A script may ask for one that no scene had when the game was packed. Then it is the
    /// same model for another wind, which is better than nothing.
    pub(super) fn mesh(&self, path: &AssetPath, plant: Option<PlantSway>) -> Option<&PackedMesh> {
        let all = self.meshes.get(path)?;
        let kind = |plant: Option<PlantSway>| plant.map(|plant| plant.kind);
        let same_kind = || all.iter().find(|mesh| kind(mesh.plant) == kind(plant));
        all.iter().find(|mesh| mesh.plant == plant).or_else(same_kind).or(all.first())
    }

    pub(super) fn texture(&self, source: &TextureSource, kind: TextureKind) -> Option<&PackedTexture> {
        // Most projects have none, and this shouldn't make a name for nothing.
        (!self.textures.is_empty()).then(|| self.textures.get(&texture_key(source, kind))).flatten()
    }

    pub(super) fn outline(&self, path: &AssetPath) -> Option<ModelOutline> {
        let found = self.outlines.get(path)?;
        let nodes = found.nodes.iter().map(|node| ImportedNode {
            name: node.name.clone(),
            parent: node.parent,
            transform: Affine3A::from_cols_array(&node.transform),
            mesh: node.mesh,
            // Only the mesh itself has to know.
            skin: None,
        });
        Some(ModelOutline { nodes: nodes.collect(), parts: found.parts.clone() })
    }
}
