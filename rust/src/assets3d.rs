//! Models, block meshes and textures of a 3D scene: found by path, cooked in the background and cached.
//!
//! [`CookService`] turns models and blocks into cluster meshes and pictures into textures. Everything it makes
//! lies in a cache that all projects of the user share, under a name made from what went into it. So nothing old is
//! ever used by mistake, a copy of a project cooks nothing again, and the folder can be deleted at any time. What
//! lies in a project's own [`CACHE_DIRECTORY`] is used as well. [`TextureSet`] gives the textures their places in the
//! renderer's arrays.
//!
//! Cooking needs a disk and native libraries. In a browser everything comes from the files that a game was published with,
//! see `CookService::of_page`, and what isn't among them ends as [`CookFailure::NotPacked`].

use std::path::PathBuf;
use std::sync::Arc;

use glam::{Vec2, Vec3};
use serde::{Deserialize, Serialize};

use crate::blockout3d::BlockSpec;
use crate::blockout3d::csg::{BlockTree, CsgError};
use crate::blockout3d::pieces::PiecesError;
use crate::blockout3d::shape::ShapeError;
use crate::components3d::ClipEvent3D;
use crate::render3d::nanite::mesh3d::import::{ImportError, ImportedMaterial, ModelFormat};
use crate::render3d::nanite::mesh3d::RasterClass;
use crate::render3d::nanite::page::StreamedMesh;
use crate::render3d::nanite::{CollisionMesh, CookError, HMeshError, MeshAsset, SdfVolume};
use crate::rig3d::RigFile;
use crate::terrain::Part;

#[cfg(not(any(target_arch = "wasm32", target_os = "android", target_os = "ios")))]
mod blocks;
#[cfg(not(target_arch = "wasm32"))]
mod building;
#[cfg(not(any(target_arch = "wasm32", target_os = "android", target_os = "ios")))]
pub(crate) use blocks::pack_opaque_part;
#[cfg(not(target_arch = "wasm32"))]
mod bake;
pub mod builtin;
#[cfg(not(target_arch = "wasm32"))]
mod cache;
#[cfg(not(target_arch = "wasm32"))]
mod carve;
#[cfg(not(target_arch = "wasm32"))]
mod covers;
#[cfg(not(target_arch = "wasm32"))]
pub mod clips;
#[cfg(not(target_arch = "wasm32"))]
mod flatten;
#[cfg(not(target_arch = "wasm32"))]
pub(crate) mod ground;
mod key;
#[cfg_attr(target_arch = "wasm32", path = "assets3d/kitchen_web.rs")]
mod kitchen;
#[cfg(not(any(target_os = "android", target_os = "ios")))]
mod levels;
#[cfg(not(target_arch = "wasm32"))]
pub(crate) mod light;
mod mend;
pub(crate) mod packed;
#[cfg_attr(target_arch = "wasm32", expect(dead_code, reason = "nothing is cut in a browser"))]
pub(crate) mod pieces;
mod service;
#[cfg(not(target_arch = "wasm32"))]
mod shipped;
#[cfg(not(target_arch = "wasm32"))]
mod spent;
mod texture;
mod texture_set;
mod wear;
#[cfg(not(any(target_arch = "wasm32", target_os = "android", target_os = "ios")))]
pub mod thumbnails;

#[cfg(not(target_arch = "wasm32"))]
pub(crate) use key::{shipped_look, shipped_mask, shipped_tile};
#[cfg(not(target_arch = "wasm32"))]
pub use flatten::flatten;
#[cfg(not(target_arch = "wasm32"))]
pub use bake::{Bake, BakeState, bake_chunks, bake_rubble, bake_state};
#[cfg(not(target_arch = "wasm32"))]
pub use carve::{Cut, CutModel, CutsOf, cut_state, cuts_in};
pub use mend::Mender;
pub use packed::PACKED_INDEX;
pub use pieces::{PiecesOf, Whole};
#[cfg(not(target_arch = "wasm32"))]
pub(crate) use service::step_back;
pub use service::{AheadLeft, CookAhead, CookService, CookStats, CoverProgress, CoverRequest};
#[cfg(not(target_arch = "wasm32"))]
pub use shipped::ship;
pub(crate) use texture::{Lost, size_for};
pub use texture::{HAS_BC7, TextureFile, TextureKind, TextureSource};
pub use texture_set::TextureSet;
pub use wear::{WearKind, WearLook, WearPart, WearPlace, WearRecipe};

/// Where a project can have cooked files of its own, relative to its root.
pub const CACHE_DIRECTORY: &str = ".hex/cache/nanite";

/// The environment variable with the folder of the shared cache, in place of `Horizon/nanite` in the user's folder
/// for caches. Empty means that there is none, and cooked files go into the project. Set it while you change the
/// cooker, or every project gets what a half-finished cooker made until `BUILDER_VERSION` goes up.
pub const SHARED_CACHE: &str = "HORIZON_COOK_CACHE";

/// Proxy geometry uses the same atomic writes, validation and ageing as
/// models. A missing, broken or read-only cache never blocks a scene.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn cell_mesh(
    id: impl FnOnce() -> CookId,
    build: impl FnOnce() -> Option<crate::render3d::nanite::NaniteMesh>,
) -> Option<crate::render3d::nanite::NaniteMesh> {
    use crate::render3d::nanite::NaniteMesh;
    let Some((root, place)) = kitchen::shared_cache() else { return build() };
    let folder = root.join(place);
    let file = folder.join(format!("{}.hmesh", id()));
    if let Ok(bytes) = std::fs::read(&file)
        && let Some(bytes) = key::opened(bytes)
        && let Ok(mesh) = NaniteMesh::read(&bytes)
    {
        cache::mark_used(&file);
        return Some(mesh);
    }
    let mesh = build()?;
    let mut bytes = Vec::new();
    if mesh.write(&mut bytes).is_ok() && std::fs::create_dir_all(folder).is_ok() {
        let _ = cache::save(&file, &service::Live::default(), |out| {
            out.write_all(&cache::sealed(bytes)).map_err(|error| cache::file_failure(&file, error))
        });
    }
    Some(mesh)
}

/// A path as a document writes it: relative to the project, with `/` between its parts. Empty for none.
/// Cheap to clone.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(from = "String", into = "String")]
pub struct AssetPath(Arc<str>);

impl AssetPath {
    pub fn new(path: &str) -> Self {
        Self(path.replace('\\', "/").into())
    }
    pub fn as_str(&self) -> &str {
        &self.0
    }
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// One mesh of a model, by a name that [`CookService::outline`] gives, such as `models/room.gltf#Chair`.
    pub fn with_part(&self, name: &str) -> Self {
        Self::new(&format!("{}#{name}", self.file()))
    }

    /// The file, and the part of it if the path names one. Without a part a model is one mesh with all its nodes.
    pub fn split(&self) -> (&str, Option<&str>) {
        // A folder or a file may have a # in its name, so it only counts behind the ending of a model.
        let mut hashes = self.0.match_indices('#').map(|(at, _)| at);
        match hashes.find(|at| ModelFormat::of(&self.0[..*at]).is_some() || self.0[..*at].ends_with(PREFAB)) {
            Some(at) => (&self.0[..at], Some(&self.0[at + 1..])),
            None => (&self.0, None),
        }
    }

    pub fn file(&self) -> &str {
        self.split().0
    }

    /// Whether it names a prefab, whose meshes are one then, or the entity at a path in it, such as `prefabs/forest.prefab.hor#Oaks`.
    pub(crate) fn is_in_prefab(&self) -> bool {
        self.file().ends_with(PREFAB)
    }
}

impl Default for AssetPath {
    fn default() -> Self {
        Self("".into())
    }
}

impl From<String> for AssetPath {
    fn from(path: String) -> Self {
        Self::new(&path)
    }
}

impl From<AssetPath> for String {
    fn from(path: AssetPath) -> Self {
        path.as_str().into()
    }
}

/// What to cook.
#[derive(Clone, Debug, PartialEq)]
pub enum MeshSource {
    /// A `.glb`, `.gltf`, `.obj` or an already cooked `.hmesh`. A model becomes one mesh, with its nodes where they
    /// are. With [a part](AssetPath::with_part) it is that mesh alone, as it is before a node places it. A prefab, or an entity
    /// in it, is one mesh of all that are below.
    File(AssetPath),
    /// Cooked in the size that [`BlockSpec::canonical`] gives. The scale it gives belongs to the instance.
    Block(BlockSpec),
    /// A block and what is cut out of it or joined to it, cooked as one mesh in its real size. The slots have the
    /// names of the blocks' materials. [`block_tree`](crate::components3d::block_tree) finds it in a scene.
    Cut(BlockTree),
    /// The pieces that something breaks into, as one mesh with a bone for each. The slots are those of the whole, and
    /// [`INTERIOR`](crate::blockout3d::pieces::INTERIOR) after them.
    Pieces(Arc<PiecesOf>),
    /// A piece of a terrain that somebody has sculpted, where it lies in the terrain. Its slot is called
    /// [`TERRAIN_SLOT`].
    Terrain(Part),
    /// A mesh generated from scene geometry and settings.
    Made(Arc<MadeMesh>),
}

/// Input to the generated-mesh cooker. The cuts use the scene's axes and distances in meters.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum MadeMesh {
    Road {
        edges: Vec<horizon_paths::RoadEdge>,
        surface_length: f32,
    },
    Tube {
        frames: Vec<horizon_paths::Frame>,
        tube: horizon_paths::Tube,
    },
    Bent {
        model: AssetPath,
        frames: Vec<horizon_paths::Frame>,
        length: f32,
        triangle_budget: usize,
    },
    Building(horizon_build::FloorPlan),
    BlockDraft(horizon_build::PolygonMesh),
    #[cfg(not(target_arch = "wasm32"))]
    CutDraft(Box<CutsOf>),
    #[cfg(not(target_arch = "wasm32"))]
    RuinDraft(Box<(CutsOf, crate::components3d::Ruin3D)>),
    Polygon { file: AssetPath, parts: Vec<crate::blockout3d::csg::BlockPart> },
    Junction {
        shapes: Vec<horizon_paths::JunctionShape>,
        surface_length: f32,
    },
}

impl MadeMesh {
    fn title(&self) -> &'static str {
        match self {
            Self::Road { .. } => "road surface",
            Self::Tube { .. } => "tube",
            Self::Bent { .. } => "bent path model",
            Self::Junction { .. } => "road junction",
            Self::Building(_) => "floor plan",
            Self::BlockDraft(_) => "edited block preview",
            #[cfg(not(target_arch = "wasm32"))]
            Self::CutDraft(_) => "cut region preview",
            #[cfg(not(target_arch = "wasm32"))]
            Self::RuinDraft(_) => "ruin preview",
            Self::Polygon { .. } => "edited block",
        }
    }

    fn is_like(&self, other: &Self) -> bool {
        const METRE: f32 = 0.001;
        let scalar = |a: f32, b: f32| (a - b).abs() <= METRE;
        let point = |a: Vec3, b: Vec3| a.distance_squared(b) <= METRE * METRE;
        let frames = |a: &[horizon_paths::Frame], b: &[horizon_paths::Frame]| {
            a.len() == b.len() && a.iter().zip(b).all(|(a, b)| {
                a.mode == b.mode && point(a.center, b.center) && point(a.right, b.right)
                    && point(a.tangent, b.tangent) && scalar(a.distance, b.distance)
            })
        };
        match (self, other) {
            (Self::Road { edges: a, surface_length: la }, Self::Road { edges: b, surface_length: lb }) => {
                scalar(*la, *lb) && a.len() == b.len() && a.iter().zip(b).all(|(a, b)| {
                    point(a.left, b.left) && point(a.right, b.right) && point(a.normal, b.normal)
                        && scalar(a.distance, b.distance)
                })
            }
            (Self::Tube { frames: a, tube: ta }, Self::Tube { frames: b, tube: tb }) => {
                ta.sides == tb.sides && ta.caps == tb.caps && scalar(ta.radius, tb.radius) && frames(a, b)
            }
            (Self::Bent { model: ma, frames: a, length: la, .. }, Self::Bent { model: mb, frames: b, length: lb, .. }) => {
                ma == mb && scalar(*la, *lb) && frames(a, b)
            }
            (Self::Junction { shapes: a, surface_length: la }, Self::Junction { shapes: b, surface_length: lb }) => {
                scalar(*la, *lb) && a.len() == b.len() && a.iter().zip(b).all(|(a, b)| {
                    a.contours.len() == b.contours.len() && a.contours.iter().zip(&b.contours).all(|(a, b)| {
                        a.len() == b.len() && a.iter().zip(b).all(|(&a, &b)| point(a, b))
                    }) && a.openings.len() == b.openings.len()
                        && a.openings.iter().zip(&b.openings).all(|(a, b)| point(a[0], b[0]) && point(a[1], b[1]))
                })
            }
            (Self::Building(a), Self::Building(b)) => {
                let near = |a: Vec2, b: Vec2| a.distance_squared(b) <= METRE * METRE;
                a.floors == b.floors && scalar(a.height, b.height) && scalar(a.thickness, b.thickness)
                    && a.roof.style == b.roof.style && scalar(a.roof.pitch, b.roof.pitch)
                    && scalar(a.roof.overhang, b.roof.overhang) && scalar(a.roof.thickness, b.roof.thickness)
                    && a.outline.len() == b.outline.len()
                    && a.outline.iter().zip(&b.outline).all(|(&a, &b)| near(a, b))
                    && a.inner_walls.len() == b.inner_walls.len()
                    && a.inner_walls.iter().zip(&b.inner_walls).all(|(a, b)| near(a[0], b[0]) && near(a[1], b[1]))
                    && a.openings.len() == b.openings.len()
                    && a.openings.iter().zip(&b.openings).all(|(a, b)| a.wall == b.wall && a.floor == b.floor
                        && scalar(a.along, b.along) && scalar(a.sill, b.sill) && near(a.size, b.size))
                    && a.stairwells.len() == b.stairwells.len()
                    && a.stairwells.iter().zip(&b.stairwells).all(|(a, b)| a.floor == b.floor
                        && a.corners.iter().zip(b.corners).all(|(&a, b)| near(a, b)))
            }
            (Self::Polygon { file: a, parts: pa }, Self::Polygon { file: b, parts: pb }) => a == b
                && pa.len() == pb.len() && pa.iter().zip(pb).all(|(a, b)| {
                    a.operation == b.operation && a.transform.abs_diff_eq(b.transform, 1e-4)
                        && a.block.is_like(&b.block)
                }),
            _ => self == other,
        }
    }

    fn exact_collision(&self) -> bool {
        matches!(self, Self::Road { .. } | Self::Tube { .. } | Self::Junction { .. } | Self::Building(_))
    }

    pub(crate) fn key(&self) -> CookId {
        key::Key::new("generated mesh 1").part(format!("{self:?}").as_bytes()).finish()
    }
}

/// The ending of prefabs.
const PREFAB: &str = ".prefab.hor";

/// The name of the one slot that a piece of a terrain has.
pub const TERRAIN_SLOT: &str = "Terrain";

/// The SHA-256 of whatever went into a cooked file. The same number stands for the same content.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct CookId(pub [u8; 32]);

impl std::fmt::Display for CookId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.0.iter().try_for_each(|byte| write!(f, "{byte:02x}"))
    }
}

impl From<CookId> for String {
    fn from(id: CookId) -> Self {
        id.to_string()
    }
}

impl TryFrom<String> for CookId {
    type Error = String;

    fn try_from(text: String) -> Result<Self, String> {
        let digit = |c: u8| (c as char).to_digit(16).map(|d| d as u8);
        let bytes: Option<Vec<u8>> =
            text.as_bytes().chunks(2).map(|c| Some(digit(c[0])? << 4 | digit(*c.get(1)?)?)).collect();
        bytes.and_then(|b| b.try_into().ok()).map(Self).ok_or_else(|| format!("{text} isn't a SHA-256 hash"))
    }
}

/// Whether a shape that takes another's place will soon give way to the next, as each step of a drag does.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Keep {
    /// One step of many. Its mesh lies in memory only, so that a drag doesn't fill the disk.
    Passing,
    /// Where the drag ended. Its mesh goes into the cache.
    Final,
}

/// A mesh that is ready to draw and to collide with.
#[derive(Clone)]
pub struct CookedMesh {
    /// Names the geometry. A recook that changes only materials or textures keeps it.
    pub id: CookId,
    /// The `.hmesh` behind `mesh`, for a build to pack. Empty for [`Keep::Passing`], unless the cache had it.
    pub file: PathBuf,
    pub mesh: Arc<dyn MeshAsset>,
    pub collision: Arc<CollisionMesh>,
    pub sdf: Arc<SdfVolume>,
    /// Names of the material slots, in the order of an instance's materials.
    pub slots: Arc<[String]>,
    /// By slot: metres that a texture covers with one repeat, see [`CookedSlot::texture_metres`].
    pub texture_metres: Arc<[f32]>,
    /// By slot: whether its triangles end where the holes of its own material begin.
    pub outlined: Arc<[bool]>,
    /// By slot: the material the model came with. Its maps are places in `textures`. Blocks, `.hmesh` files and
    /// slots without a material have none.
    pub materials: Arc<[Option<ImportedMaterial>]>,
    pub textures: Arc<[TextureFile]>,
    /// What the artist should know about the model.
    pub warnings: Arc<[String]>,
    /// What somebody changed about its rig by hand, if there is such a file beside it.
    pub rig_file: Option<Arc<RigFile>>,
    /// The moments of its clips that have a name.
    pub events: Arc<[ClipEvent3D]>,
    pub(crate) fragments: Option<crate::components3d::CookedFragments>,
}

impl CookedMesh {
    fn new(
        id: CookId,
        file: PathBuf,
        mesh: StreamedMesh,
        materials: Vec<Option<ImportedMaterial>>,
        textures: Vec<TextureFile>,
        warnings: Vec<String>,
    ) -> Self {
        Self {
            id,
            file,
            collision: Arc::new(mesh.collision().clone()),
            sdf: Arc::new(mesh.sdf().clone()),
            slots: mesh.slots().iter().map(|slot| slot.name.clone()).collect(),
            texture_metres: mesh.slots().iter().map(|slot| slot.texture_metres).collect(),
            outlined: mesh.slots().iter().map(|slot| slot.raster == RasterClass::Outlined).collect(),
            mesh: Arc::new(mesh),
            materials: materials.into(),
            textures: textures.into(),
            warnings: warnings.into(),
            rig_file: None,
            events: [].into(),
            fragments: None,
        }
    }
}

#[derive(Clone, Debug, thiserror::Error)]
pub enum CookFailure {
    #[error("{0}")]
    Import(Arc<ImportError>),
    #[error(transparent)]
    Cook(#[from] CookError),
    #[error("{path}: {source}")]
    File { path: PathBuf, source: Arc<std::io::Error> },
    #[error("{path}: {source}")]
    HMesh { path: PathBuf, source: Arc<HMeshError> },
    #[error("can't build the block: {0}")]
    Block(#[from] ShapeError),
    #[error(transparent)]
    Cut(#[from] CsgError),
    #[error(transparent)]
    Pieces(#[from] PiecesError),
    /// The file has no chunks that can be used, or none could be written.
    #[error("{file}: {message}")]
    Bake { file: String, message: String },
    #[error("no free layer for the texture {texture}. All {layers} layers for {size} px are in use")]
    NoRoom { texture: String, size: u32, layers: u32 },
    #[error("cooking was canceled")]
    Cancelled,
    /// A bug in the cooker. The log has the panic.
    #[error("cooking stopped unexpectedly")]
    Stopped,
    #[error("cooking meshes and textures isn't supported on this platform")]
    NotBuilt,
    #[error("can't generate {what}: {reason}")]
    Made { what: &'static str, reason: String },
    /// In a browser, where nothing can be cooked.
    #[error("{what} wasn't published with the game. For the browser it must be used in a scene or prefab")]
    NotPacked { what: String },
}

/// How a request is going, for a mesh or for a [`TextureFile`].
#[derive(Clone)]
pub enum CookState<T = CookedMesh> {
    Waiting,
    /// From 0 to 1.
    Cooking {
        progress: f32,
    },
    Ready(T),
    Failed(CookFailure),
}

/// Names one request of a [`CookService`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct CookTicket(pub u64);

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests;
