//! Cooked cluster meshes: the DAG builder, the `.hmesh` file, the layouts shared with the GPU, and a
//! CPU reference for the cut.
//!
//! The public types of this file, [`gpu`] and [`payload`] are frozen after wave 0. The other modules
//! are filled by their own slots.
//!
//! # Local and global numbers
//!
//! Inside a [`NaniteMesh`] every number is the mesh's own. When a mesh is registered with the renderer
//! only `GpuClusterHeader::page` and `child_page` are rebased. BVH node and cluster numbers stay local,
//! because the shaders add `GpuMesh::bvh_base` and `cluster_base` themselves.
#![deny(unsafe_code)]

use std::io;
use std::sync::Arc;

use glam::Vec3;
pub use horizon_mesh3d as mesh3d;
use horizon_mesh3d::rig::Rig;
use horizon_mesh3d::{MeshError, RasterClass, TriMesh};

pub mod brick;
pub mod bvh;
pub mod cluster;
pub mod cook;
pub mod cover;
pub mod dag;
pub mod fixtures;
pub mod format;
pub mod gpu;
pub mod group;
mod jobs;
mod leaves;
mod near;
pub mod outline;
pub mod page;
pub mod parts;
pub mod payload;
pub mod reference;
pub mod rooms;
mod same;
pub mod sdf;
pub mod shared_file;
pub mod simplify;
mod stack;
mod wind;

pub use jobs::{Jobs, SerialJobs};
#[cfg(not(target_arch = "wasm32"))]
pub use near::{Found, Near};

use gpu::{BVH_LEAF, GpuBvhNode, GpuClusterHeader, GpuMesh, HMeshHeader, HMeshPage, NONE, PAGE_BYTES, PAGE_WORDS};

/// Part of the cache key of a cooked mesh. Raise it whenever the same input cooks to other bytes.
pub const BUILDER_VERSION: u32 = 7;
pub const HMESH_MAGIC: [u8; 8] = *b"HZMESH01";
pub const HMESH_VERSION: u32 = 3;
/// `parent_error` of a root cluster. Finite, so that it can be multiplied without making a NaN.
pub const ROOT_ERROR: f32 = 1.0e30;
/// The finest grid a mesh may have, 2⁻¹⁴ m.
pub const MIN_GRID_STEP: f32 = 1.0 / 16_384.0;
/// The BVH never gets deeper, so the renderer can record a fixed number of levels.
pub const MAX_BVH_LEVELS: u32 = 10;

/// Extra brick levels and packing choices for a mesh. Zeroes keep the ordinary cut.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct BrickOptions {
    /// Bit zero adds the geometric mean of the two finest sizes, bit one the next pair, and so on.
    pub gaps: u8,
    /// One more level below the ordinary finest size, in millimetres. Zero leaves it out.
    pub fine_mm: u16,
    /// Try other ways of grouping whole octants into bricks without changing the cells.
    pub offsets: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct CookOptions {
    /// How far, in metres, the collision mesh may be from the source.
    pub collision_error: f32,
    /// Voxels along the longest side of the distance field, 16 to 64. 0 leaves it out.
    pub sdf_resolution: u8,
    pub min_grid_step: f32,
    /// The wind moves it. Its Y axis has to point up from the ground.
    pub plant: Option<PlantSway>,
    /// Clusters take about a fifth less room, and a shader has a little more to do for each vertex. Nothing is lost.
    pub packed: bool,
    /// The cells of a brick can be of different materials, such as bark and needles. Without it each brick has one.
    pub mixed_bricks: bool,
    pub bricks: BrickOptions,
    /// Leaves that are pictures on cards are cut out along their outline, see [`outline`]. More triangles, but the holes cost nothing.
    pub cut_leaves: bool,
    /// Bricks go on getting coarser when all of them fit a cluster, down to one or two. For meadows, where every clump of grass is a
    /// mesh and few pixels high.
    pub last_bricks: bool,
    /// The last cluster of a mesh goes on getting coarser, down to about a dozen triangles. For stones, debris and all else
    /// that is small and stands around in numbers.
    pub last_triangles: bool,
    /// No level loses a part of the mesh that hangs together by itself, unless it is tiny, and none of them gets much thinner. For the
    /// pieces of something that breaks: where one of them is missing there is a hole.
    pub whole_shells: bool,
    /// Leaves out all levels but the finest, which take by far the longest. For something that is another one in the next frame, such
    /// as ground under a brush.
    pub finest_only: bool,
    /// Each vertex says how much of the sky it sees past its own crown, for the plants of a landscape. Whoever makes the mesh does it,
    /// before it is cooked.
    pub plant_sky: bool,
}

/// What a plant bends like.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, serde::Serialize, serde::Deserialize)]
pub enum PlantKind {
    /// Blades that bend from the ground up.
    Grass,
    /// Branches from the ground on.
    Bush,
    /// A trunk that hardly moves, with branches.
    Tree,
}

/// How the wind moves a plant, and how far. Each is a cook of its own, so the distance goes in steps.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, serde::Serialize, serde::Deserialize)]
pub struct PlantSway {
    pub kind: PlantKind,
    /// In twentieths of what is usual for its kind.
    twentieths: u8,
}

impl PlantSway {
    /// The farthest a plant can sway, in times of what is usual for its kind.
    pub const MOST: f32 = 4.0;

    /// `sway` is 1 for what is usual for this kind. `None` if that leaves it standing still.
    pub fn new(kind: PlantKind, sway: f32) -> Option<Self> {
        // What is no number becomes 0.
        let twentieths = (sway.clamp(0.0, Self::MOST) * 20.0).round() as u8;
        (twentieths > 0).then_some(Self { kind, twentieths })
    }

    pub fn sway(self) -> f32 {
        f32::from(self.twentieths) / 20.0
    }

    /// Different for each kind and distance, and never 0.
    pub fn number(self) -> u32 {
        (self.kind as u32 + 1) << 8 | u32::from(self.twentieths)
    }
}

impl From<PlantKind> for PlantSway {
    fn from(kind: PlantKind) -> Self {
        Self { kind, twentieths: 20 }
    }
}

impl Default for CookOptions {
    fn default() -> Self {
        Self { collision_error: 0.02, sdf_resolution: 32, min_grid_step: MIN_GRID_STEP, plant: None, packed: false, mixed_bricks: false, bricks: BrickOptions::default(), cut_leaves: false, last_bricks: false, last_triangles: false, whole_shells: false, finest_only: false, plant_sky: false }
    }
}

#[derive(Clone, Debug, PartialEq, thiserror::Error)]
pub enum CookError {
    #[error("the mesh has no triangles left after quantization")]
    Empty,
    #[error(transparent)]
    Mesh(#[from] MeshError),
    #[error("the mesh requires {what}, which exceeds the limit of the format")]
    TooLarge { what: String },
    #[error("cooking was canceled")]
    Cancelled,
    #[error("cooking isn't available in the browser. Load a cooked mesh")]
    NotBuilt,
}

#[derive(Debug, thiserror::Error)]
pub enum HMeshError {
    #[error("not an .hmesh file")]
    Magic,
    #[error("the file has version {found}, but this build requires version {HMESH_VERSION}")]
    Version { found: u32 },
    #[error("the file ends inside of its {section}")]
    Truncated { section: &'static str },
    #[error("damaged {section}: {message}")]
    Damaged { section: &'static str, message: String },
    #[error("page {page} doesn't match its hash")]
    PageHash { page: u32 },
    #[error(transparent)]
    Io(#[from] io::Error),
    #[error(".hmesh files can't be read yet")]
    NotBuilt,
}

/// Welded triangles at a fixed error, for physics. All copies share the lists, which are large for a whole scene.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct CollisionMesh {
    pub positions: Arc<[[f32; 3]]>,
    pub indices: Arc<[[u32; 3]]>,
    /// By triangle: its material slot. Empty for a mesh that has only one.
    pub slots: Arc<[u8]>,
    /// By position: the colour of a vertex there. Empty for a mesh without colours.
    pub colors: Arc<[[u8; 4]]>,
}

/// Distances to the surface on a regular grid, for the GI cascades. Empty when it was left out.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SdfVolume {
    /// Voxels along each axis.
    pub size: [u32; 3],
    /// The centre of voxel (0, 0, 0).
    pub origin: [f32; 3],
    /// Metres from one voxel to the next.
    pub voxel: f32,
    /// Metres that a stored value of 127 stands for. Negative values are inside.
    pub range: f32,
    /// X runs fastest, then Y.
    pub distances: Vec<i8>,
}

/// A slot of the source mesh, as the cooked mesh remembers it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct CookedSlot {
    pub name: String,
    pub raster: RasterClass,
    /// Metres that a texture covers with one repeat, where it is stretched most. A twentieth of the surface may be
    /// stretched more. 0 without UVs.
    pub texture_metres: f32,
}

/// A whole cooked mesh in memory. Pages go from the coarsest LOD to the finest, and page 0 holds the roots.
#[derive(Clone, Debug, PartialEq)]
pub struct NaniteMesh {
    /// Counts and bounds are always right. The section offsets are 0 until the mesh is written.
    pub header: HMeshHeader,
    pub clusters: Vec<GpuClusterHeader>,
    pub bvh: Vec<GpuBvhNode>,
    pub pages: Vec<HMeshPage>,
    /// The ranges `HMeshPage::first_parent` and `parent_count` point into it.
    pub page_parents: Vec<u32>,
    /// `PAGE_WORDS` words a page.
    pub page_data: Vec<u32>,
    pub collision: CollisionMesh,
    pub sdf: SdfVolume,
    pub slots: Vec<CookedSlot>,
    /// File name of the source, for messages.
    pub source: String,
    /// There if the vertices have bones.
    pub rig: Option<Arc<Rig>>,
}

/// Turns a triangle mesh into clusters. The same input gives the same bytes, whatever `jobs` does.
pub fn cook(mesh: &TriMesh, options: &CookOptions, jobs: &dyn Jobs) -> Result<NaniteMesh, CookError> {
    cook::cook(mesh, options, jobs)
}

impl NaniteMesh {
    pub fn write(&self, out: &mut impl io::Write) -> io::Result<()> {
        format::write(self, out)
    }

    pub fn read(bytes: &[u8]) -> Result<Self, HMeshError> {
        format::read(bytes)
    }

    /// The reference cut the GPU's answer is tested against: the clusters to draw, in rising order.
    /// `camera` and `near` are in the mesh's own space, so an instance's transform and scale have to be
    /// taken out of them first. `resident` answers for a page of this mesh.
    pub fn cut(&self, camera: Vec3, near: f32, lod_scale: f32, resident: &dyn Fn(u32) -> bool) -> Vec<u32> {
        reference::cut(self, camera, near, lod_scale, 0.0, resident)
    }

    /// The same where the allowed error grows with the distance beyond 1 / `falloff`, also in the mesh's own space.
    pub fn cut_with(
        &self,
        camera: Vec3,
        near: f32,
        lod_scale: f32,
        falloff: f32,
        resident: &dyn Fn(u32) -> bool,
    ) -> Vec<u32> {
        reference::cut(self, camera, near, lod_scale, falloff, resident)
    }

    /// The same for a view without perspective, such as the sun's. There the distance doesn't matter: a group is
    /// refined when its error times `lod_scale` is more than 1.
    pub fn cut_ortho(&self, lod_scale: f32, resident: &dyn Fn(u32) -> bool) -> Vec<u32> {
        reference::cut_where(self, &|_, error| error * lod_scale > 1.0, resident)
    }

    /// The cut for any question about the group a cluster was simplified into or came from, and its error, whose answer never
    /// turns from no to yes on the way to something finer.
    pub fn cut_by(&self, refined: &dyn Fn(u32, rooms::List, f32) -> bool, resident: &dyn Fn(u32) -> bool) -> Vec<u32> {
        reference::cut_by(self, refined, resident)
    }

    /// The words of one page.
    pub fn page_words(&self, page: u32) -> &[u32] {
        let at = page as usize * PAGE_WORDS as usize;
        &self.page_data[at..at + PAGE_WORDS as usize]
    }

    /// A cluster's own words, from its prefix on. They run past its end to the end of the page.
    pub fn cluster_words(&self, cluster: u32) -> &[u32] {
        let header = &self.clusters[cluster as usize];
        &self.page_words(header.page)[header.data_offset as usize..]
    }
}

/// Levels of the hierarchy that starts at node 0, which is how many node passes the mesh needs. A
/// damaged hierarchy never makes it run on: it stops at [`MAX_BVH_LEVELS`].
pub fn bvh_levels(nodes: &[GpuBvhNode]) -> u32 {
    let mut level = if nodes.is_empty() { vec![] } else { vec![0u32] };
    let mut levels = 0;
    while !level.is_empty() && levels < MAX_BVH_LEVELS {
        levels += 1;
        level = level
            .iter()
            .filter_map(|node| nodes.get(*node as usize))
            .flat_map(|node| node.children.iter())
            .filter(|child| child.child != NONE && child.child & BVH_LEAF == 0)
            .map(|child| child.child)
            .collect();
        level.sort_unstable();
        level.dedup();
    }
    levels
}

/// The record of a registered mesh, whose clusters and nodes start at these places in the global buffers.
pub fn gpu_mesh(header: &HMeshHeader, cluster_base: u32, bvh_base: u32) -> GpuMesh {
    let lo = Vec3::from(header.bounds_min);
    let hi = Vec3::from(header.bounds_max);
    let half = (hi - lo) * 0.5;
    GpuMesh {
        bounds_center: ((lo + hi) * 0.5).into(),
        bounds_radius: half.length(),
        half_extent: half.into(),
        grid_step: header.grid_step,
        grid_origin: header.grid_origin,
        bvh_base,
        cluster_base,
        cluster_count: header.cluster_count,
        material_slots: header.material_slot_count,
        flags: header.flags & (gpu::CLUSTER_SWAYS | gpu::CLUSTER_BONES | 31 << gpu::SWAY_SHIFT | 31 << gpu::ROOM_SHIFT),
    }
}

/// The bits of `layout_bits` for a cluster that sways. A vertex with full weights moves by 2 to the power of `steps` steps
/// on the grid in the strongest wind, and `grid_step` is the size of one.
pub fn sway_bits(steps: u32, grid_step: f32) -> u32 {
    let room = (grid_step.log2() + steps.min(31) as f32).ceil() as i32 + 16;
    gpu::CLUSTER_SWAYS | steps.min(31) << gpu::SWAY_SHIFT | (room.clamp(0, 31) as u32) << gpu::ROOM_SHIFT
}

/// Where bytes go that come later, such as those from the network.
pub trait Landing: Send {
    /// What has to be filled, all of it.
    fn block(&mut self) -> &mut [u8];
    /// The block is filled, or can't be. Dropping it without this counts as a failure too. Returns whether it was what had
    /// to come, so that the same damaged bytes don't come from a cache again.
    fn landed(self: Box<Self>, read: io::Result<()>) -> bool;
}

/// Where a mesh's pages come from: memory, a file, a range of a pack, or HTTP ranges on the web.
/// Called on a worker, never on the render thread, unless it [is remote](Self::is_remote).
pub trait PageSource: Send + Sync {
    /// Fills `into`, which is [`PAGE_BYTES`] long. The caller checks the hash.
    fn read_page(&self, page: u32, into: &mut [u8]) -> io::Result<()>;

    /// The page couldn't be read, or its hash was wrong. Gets it from somewhere else if there is a way, which can take as
    /// long as cooking the mesh. Returns whether `into` has the right one now.
    fn mend_page(&self, _page: u32, _into: &mut [u8]) -> bool {
        false
    }

    /// Whether nobody can wait for a page, because there are no threads and it comes over the network. Then
    /// [`fetch_page`](Self::fetch_page) takes the place of the other two, and is called on the render thread.
    fn is_remote(&self) -> bool {
        false
    }

    /// Begins to read a page and returns at once. The hash is checked where it lands.
    fn fetch_page(&self, _page: u32, into: Box<dyn Landing>) {
        into.landed(Err(io::ErrorKind::Unsupported.into()));
    }
}

/// A mesh the renderer can take: its tables, which stay in memory, and a way to its pages.
pub trait MeshAsset: PageSource {
    fn header(&self) -> &HMeshHeader;
    fn clusters(&self) -> &[GpuClusterHeader];
    fn bvh(&self) -> &[GpuBvhNode];
    fn pages(&self) -> &[HMeshPage];
    fn page_parents(&self) -> &[u32];
    /// The bones and clips of a mesh whose vertices have some.
    fn rig(&self) -> Option<&Arc<Rig>> {
        None
    }
    /// The coarsest level, if all of it lies in one page. It is in memory, so this never waits.
    fn coarsest(&self) -> Option<Coarsest<'_>>;
}

/// The coarsest level of a mesh, cut out of the page it lies in. It is small next to a page, and the picture can't do
/// without it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Coarsest<'a> {
    /// Words of the page in front of it.
    pub start: u32,
    pub words: &'a [u32],
}

impl PageSource for NaniteMesh {
    fn read_page(&self, page: u32, into: &mut [u8]) -> io::Result<()> {
        if page as usize >= self.pages.len() || into.len() != PAGE_BYTES {
            return Err(io::Error::new(io::ErrorKind::InvalidInput, format!("page {page} of {PAGE_BYTES} bytes not found")));
        }
        for (bytes, word) in into.as_chunks_mut::<4>().0.iter_mut().zip(self.page_words(page)) {
            *bytes = word.to_le_bytes();
        }
        Ok(())
    }
}

impl MeshAsset for NaniteMesh {
    fn header(&self) -> &HMeshHeader {
        &self.header
    }
    fn clusters(&self) -> &[GpuClusterHeader] {
        &self.clusters
    }
    fn bvh(&self) -> &[GpuBvhNode] {
        &self.bvh
    }
    fn pages(&self) -> &[HMeshPage] {
        &self.pages
    }
    fn page_parents(&self) -> &[u32] {
        &self.page_parents
    }
    fn rig(&self) -> Option<&Arc<Rig>> {
        self.rig.as_ref()
    }
    fn coarsest(&self) -> Option<Coarsest<'_>> {
        let (page, span) = page::coarsest_span(&self.clusters)?;
        Some(Coarsest { start: span.start as u32, words: self.page_words(page).get(span)? })
    }
}
