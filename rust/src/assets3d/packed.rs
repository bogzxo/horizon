//! What a finished game brings instead of its models: which cooked files stand for what its scenes ask for. With it a
//! player needs neither the models nor the time to cook them.

use std::collections::BTreeMap;
#[cfg(not(target_arch = "wasm32"))]
use std::path::Path;
use std::sync::Arc;

use glam::{Affine3A, IVec2};
use serde::{Deserialize, Serialize};

use super::key::{Key, part_key};
use super::texture::{TextureFile, TextureKind, TextureSource};
#[cfg(not(target_arch = "wasm32"))]
use super::CACHE_DIRECTORY;
use super::{AssetPath, CookId, CookedMesh, MeshSource, PiecesOf};
use crate::blockout3d::BlockKey;
use crate::blockout3d::csg::BlockTree;
use crate::components3d::ClipEvent3D;
use crate::render3d::nanite::mesh3d::import::{ImportedMaterial, ImportedNode, ModelOutline};
use crate::render3d::nanite::{CookOptions, PlantSway};
use crate::rig3d::RigFile;
use crate::terrain::{Area, Part};

/// Its place in the project of the finished game, beside the cooked files.
pub const PACKED_INDEX: &str = "packed.json";

/// Cooked files with their names, as a scene knows them.
#[derive(Default, Serialize, Deserialize)]
pub struct PackedIndex {
    /// Which cooker made the files. Another one can't read them.
    cooker: Option<CookId>,
    /// One for each way in which the wind moves it.
    meshes: BTreeMap<AssetPath, Vec<PackedMesh>>,
    /// By their keys.
    blocks: Vec<(BlockKey, PackedMesh)>,
    cuts: Vec<(BlockTree, PackedMesh)>,
    /// What things break into.
    #[serde(default)]
    pieces: Vec<(PiecesOf, PackedMesh)>,
    #[serde(default)]
    generated: BTreeMap<CookId, PackedMesh>,
    #[serde(default)]
    generated_like: Vec<(std::sync::Arc<super::MadeMesh>, CookId)>,
    textures: BTreeMap<String, PackedTexture>,
    outlines: BTreeMap<AssetPath, PackedOutline>,
    light: Vec<PackedLight>,
    /// The pieces of terrains by [`part_key`], and which tiles of heights each folder has.
    #[serde(default)]
    ground: BTreeMap<CookId, PackedMesh>,
    #[serde(default)]
    ground_like: Vec<(GroundLike, CookId)>,
    #[serde(default)]
    terrains: BTreeMap<AssetPath, Vec<[i32; 2]>>,
}

/// A piece of a terrain without the last bits of its heights. Another processor may work out the bed of a river a little differently, and a
/// browser can't cook the piece that it doesn't find.
#[derive(Clone, Copy, Serialize, Deserialize)]
struct GroundLike {
    min: [i32; 2],
    max: [i32; 2],
    cell: f32,
    /// The mean of all heights, and three more in which each counts by how far it lies along x, along z, and along both.
    means: [f32; 4],
    /// Another number for other cells without ground, 0 for none.
    #[serde(default)]
    holes: u32,
}

impl GroundLike {
    /// Metres by which the means of the same piece may differ. A river that has moved by some centimetres makes more of a difference.
    const APART: f32 = 1.0e-4;

    fn of(part: &Part) -> Self {
        let (Area { min, max }, heights) = (part.area(), part.heights());
        // They have one corner more on each side.
        let wide = (part.area().size().x + 2) as usize;
        let far = |at: usize, all: usize| at as f64 / all.saturating_sub(1).max(1) as f64;
        let mut means = [0.0; 4];
        for (z, row) in heights.chunks(wide).enumerate() {
            for (x, height) in row.iter().enumerate() {
                let (along_x, along_z) = (far(x, wide), far(z, heights.len() / wide));
                let shares = [1.0, along_x, along_z, along_x * along_z];
                means.iter_mut().zip(shares).for_each(|(mean, share)| *mean += f64::from(*height) * share / heights.len() as f64);
            }
        }
        // FNV-1a.
        let mix = |sum: u32, number: usize| (sum ^ number as u32).wrapping_mul(0x0100_0193);
        let holes = part.holes().fold(None, |sum, (row, column)| Some(mix(mix(sum.unwrap_or(0x811c_9dc5), row), column))).unwrap_or(0);
        Self { holes, min: min.to_array(), max: max.to_array(), cell: part.cell(), means: means.map(|mean| mean as f32) }
    }

    fn is_like(&self, other: &Self) -> bool {
        (self.min, self.max, self.cell, self.holes) == (other.min, other.max, other.cell, other.holes)
            && self.means.iter().zip(other.means).all(|(mean, other)| (mean - other).abs() < Self::APART)
    }
}

/// The finished light of a volume of light probes.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct PackedLight {
    /// All that decides about the light, as the renderer writes it.
    #[serde(with = "bytes")]
    pub name: Vec<u8>,
    pub file: String,
    /// Bytes of the file.
    pub size: u64,
}

/// Bytes as Base64, because a list of numbers would be three times as long.
mod bytes {
    use base64::Engine;
    use base64::engine::general_purpose::STANDARD_NO_PAD;
    use serde::{Deserialize, Deserializer, Serializer, de::Error};

    pub fn serialize<S: Serializer>(bytes: &[u8], to: S) -> Result<S::Ok, S::Error> {
        to.serialize_str(&STANDARD_NO_PAD.encode(bytes))
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(from: D) -> Result<Vec<u8>, D::Error> {
        STANDARD_NO_PAD.decode(String::deserialize(from)?).map_err(D::Error::custom)
    }
}

#[derive(Clone, Serialize, Deserialize)]
pub(super) struct PackedMesh {
    pub plant: Option<PlantSway>,
    /// [`CookOptions::plant_sky`].
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub sky: bool,
    pub mesh: CookId,
    pub materials: Vec<Option<ImportedMaterial>>,
    pub textures: Vec<PackedTexture>,
    /// The text of the file beside the model with what somebody changed about its rig.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rig: Option<String>,
    /// The named moments of its clips.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub events: Vec<ClipEvent3D>,
}

impl PackedMesh {
    pub fn rig_file(&self) -> Option<Arc<RigFile>> {
        // It was written by this engine, so there is nothing to say about it.
        self.rig.as_ref().and_then(|text| RigFile::read(text).ok()).map(Arc::new)
    }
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
    Key::new("packed 9").cooker(&CookOptions::default()).finish()
}

/// A name for what a material asks for.
fn texture_key(source: &TextureSource, kind: TextureKind) -> String {
    match source {
        TextureSource::File(path) => format!("{kind:?} {}", path.as_str()),
        TextureSource::Slopes(path) => format!("{kind:?} of {}", path.as_str()),
        TextureSource::Orm { occlusion, roughness, metallic, normal } => {
            format!("{kind:?} {}|{}|{} on {}", occlusion.as_str(), roughness.as_str(), metallic.as_str(), normal.as_str())
        }
        TextureSource::Heights { orm, height, normal } => {
            format!("{kind:?} {}|{} on {}", orm.as_str(), height.as_str(), normal.as_str())
        }
        TextureSource::Wear { recipe, part } => {
            let words: String = recipe.words().map(|word| format!("{word:x}.")).collect();
            let masks: String = recipe.masks().map(|mask| format!("|{}", mask.as_str())).collect();
            format!("wear {part:?} {words}{masks}")
        }
        // The files are the same, whatever they hold.
        TextureSource::Variants(source) => texture_key(source, kind),
    }
}

impl From<&TextureFile> for PackedTexture {
    fn from(texture: &TextureFile) -> Self {
        Self { id: texture.id, name: texture.name.to_string(), size: texture.size, kind: texture.kind }
    }
}

// Browsers read an index and never write one.
#[cfg_attr(target_arch = "wasm32", allow(dead_code))]
impl PackedIndex {
    pub fn new() -> Self {
        Self { cooker: Some(cooker()), ..Self::default() }
    }

    /// The one in a project's folder, if it has one that this cooker can use.
    #[cfg(not(target_arch = "wasm32"))]
    pub(super) fn read(root: &Path) -> Self {
        let text = super::shipped::read(&root.join(CACHE_DIRECTORY).join(PACKED_INDEX)).unwrap_or_default();
        if text.is_empty() { Self::default() } else { Self::parse(&text) }
    }

    /// Empty if another cooker made the files.
    pub(crate) fn parse(text: &[u8]) -> Self {
        match serde_json::from_slice(text) {
            Ok::<Self, _>(read) if read.cooker == Some(cooker()) => read,
            _ => {
                crate::core::log_warning!("The cooked models were created by a different version of the engine. Publish the game again.");
                Self::default()
            }
        }
    }

    pub fn to_json(&self) -> Vec<u8> {
        serde_json::to_vec(self).unwrap_or_default()
    }

    /// `options` are those of the request.
    pub fn add_mesh(&mut self, source: &MeshSource, options: &CookOptions, cooked: &CookedMesh) {
        let textures = cooked.textures.iter().map(PackedTexture::from).collect();
        let rig = cooked.rig_file.as_ref().and_then(|file| file.write().ok());
        let events = cooked.events.to_vec();
        let mesh = PackedMesh { plant: options.plant, sky: options.plant_sky, mesh: cooked.id, materials: cooked.materials.to_vec(), textures, rig, events };
        match source {
            MeshSource::File(path) => self.meshes.entry(path.clone()).or_default().push(mesh),
            MeshSource::Block(spec) => {
                let key = spec.canonical().0;
                if let Err(at) = self.blocks.binary_search_by(|(other, _)| other.cmp(&key)) {
                    self.blocks.insert(at, (key, mesh));
                }
            }
            MeshSource::Cut(tree) => self.cuts.push((tree.clone(), mesh)),
            MeshSource::Pieces(pieces) => self.pieces.push((pieces.as_ref().clone(), mesh)),
            MeshSource::Made(recipe) => {
                let key = recipe.key();
                if self.generated.insert(key, mesh).is_none() {
                    self.generated_like.push((recipe.clone(), key));
                }
            }
            MeshSource::Terrain(part) => {
                let key = part_key(part);
                if self.ground.insert(key, mesh).is_none() {
                    self.ground_like.push((GroundLike::of(part), key));
                }
            }
        }
    }

    /// Which tiles of heights come along for a folder.
    pub fn add_terrain(&mut self, folder: &AssetPath, tiles: impl IntoIterator<Item = IVec2>) {
        self.terrains.insert(folder.clone(), tiles.into_iter().map(|tile| tile.to_array()).collect());
    }

    pub(super) fn tiles(&self, folder: &AssetPath) -> impl Iterator<Item = IVec2> + use<> {
        self.terrains.get(folder).cloned().unwrap_or_default().into_iter().map(IVec2::from_array)
    }

    pub fn add_texture(&mut self, source: &TextureSource, kind: TextureKind, texture: &TextureFile) {
        self.textures.insert(texture_key(source, kind), texture.into());
    }

    /// Two scenes may have the same room, and its light may have been finished since it was added.
    pub fn add_light(&mut self, light: PackedLight) {
        self.light.retain(|other| other.file != light.file);
        self.light.push(light);
    }

    pub(crate) fn light(&self) -> &[PackedLight] {
        &self.light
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
    pub(super) fn mesh(&self, source: &MeshSource, options: &CookOptions) -> Option<&PackedMesh> {
        let all = match source {
            MeshSource::File(path) => self.meshes.get(path)?,
            MeshSource::Block(spec) => {
                let key = spec.canonical().0;
                let at = self.blocks.binary_search_by(|(other, _)| other.cmp(&key)).ok()?;
                return Some(&self.blocks[at].1);
            }
            MeshSource::Cut(tree) => {
                return self.cuts.iter().find(|(other, _)| other.is_like(tree)).map(|(_, mesh)| mesh);
            }
            MeshSource::Pieces(pieces) => {
                return self.pieces.iter().find(|(other, _)| other.is_like(pieces)).map(|(_, mesh)| mesh);
            }
            MeshSource::Made(recipe) => return self.generated.get(&recipe.key()).or_else(|| {
                self.generated_like.iter().find(|(packed, _)| packed.is_like(recipe))
                    .and_then(|(_, key)| self.generated.get(key))
            }),
            MeshSource::Terrain(part) => {
                return self.ground.get(&part_key(part)).or_else(|| {
                    let like = GroundLike::of(part);
                    let (_, key) = self.ground_like.iter().find(|(other, _)| other.is_like(&like))?;
                    self.ground.get(key)
                });
            }
        };
        let kind = |plant: Option<PlantSway>| plant.map(|plant| plant.kind);
        let CookOptions { plant, plant_sky, .. } = *options;
        let fits = |mesh: &&PackedMesh| (mesh.plant == plant, kind(mesh.plant) == kind(plant), mesh.sky == plant_sky);
        // The first of those that fit best.
        all.iter().rev().max_by_key(fits)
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

/// Says so if a model came with another wind than the one that is asked for.
pub(super) fn tell_of_wind(source: &MeshSource, packed: &PackedMesh, plant: Option<PlantSway>) {
    if let MeshSource::File(path) = source
        && packed.plant != plant
    {
        let wanted = plant.map_or("wind: none".into(), |plant| {
            format!("wind: {} sway: {}", format!("{:?}", plant.kind).to_lowercase(), plant.sway())
        });
        let path = path.as_str();
        crate::core::log_warning!("{path} uses its packaged animation settings: no scene uses it with `{wanted}`.");
    }
}

#[cfg(test)]
mod generated_tests {
    use super::*;
    use glam::Vec3;
    use horizon_paths::{FrameMode, Frames, Tube};

    #[test]
    fn packed_sections_tolerate_roundoff_but_not_edits() {
        let recipe = super::super::MadeMesh::Tube {
            frames: Frames::new(&[Vec3::ZERO, Vec3::X], FrameMode::Transport).unwrap().stations().to_vec(),
            tube: Tube { radius: 0.035, sides: 12, caps: [true; 2] },
        };
        let id = CookId([42; 32]);
        let key = recipe.key();
        let mut index = PackedIndex::new();
        index.generated.insert(key, PackedMesh { plant: None, sky: false, mesh: id, materials: vec![], textures: vec![], rig: None, events: vec![] });
        index.generated_like.push((Arc::new(recipe.clone()), key));
        let index = PackedIndex::parse(&index.to_json());
        let mut moved = recipe;
        if let super::super::MadeMesh::Tube { frames, .. } = &mut moved {
            frames[1].center.x = f32::from_bits(frames[1].center.x.to_bits() + 1);
        }
        let options = CookOptions::default();
        assert_eq!(index.mesh(&MeshSource::Made(Arc::new(moved.clone())), &options).map(|found| found.mesh), Some(id));
        if let super::super::MadeMesh::Tube { frames, .. } = &mut moved {
            frames[1].center.x += 0.05;
        }
        assert!(index.mesh(&MeshSource::Made(Arc::new(moved)), &options).is_none());
    }
}
