//! The CPU half of `horizon-render3d/src/wgsl/common.wgsl` and `types.wgsl`, field for field, and
//! the records of a `.hmesh`. Frozen after wave 0: a change goes through the integrator, and the
//! test `gpu_layouts_match_wgsl` holds both sides together.
use bytemuck::{Pod, Zeroable};

#[repr(C)] #[derive(Clone, Copy, Debug, PartialEq, Pod, Zeroable)]
pub struct GpuView {
    pub view_proj: [[f32; 4]; 4], pub inv_view_proj: [[f32; 4]; 4], pub prev_view_proj: [[f32; 4]; 4],
    pub camera_pos: [f32; 3], pub near: f32,
    pub prev_camera_pos: [f32; 3], pub lod_scale: f32,
    pub planes: [[f32; 4]; 5],
    pub viewport: [f32; 4], pub jitter: [f32; 4],
    pub hzb_size: [u32; 2], pub hzb_mips: u32, pub flags: u32,
    pub frame: u32, pub instance_count: u32, pub page_capacity: u32, pub sw_max_px: f32,
    /// Beyond the distance 1 / x the allowed error grows with the distance. 0 for the same error everywhere. y is
    /// 0 where `instance_coarser` doesn't count, and otherwise 1 and the part of the error over which two levels of bricks
    /// are mixed. z and w say how strong the wind of `wind` and of `wind_before` can get, 0 for none.
    pub detail: [f32; 4],
    /// The wind of this frame and of the last one.
    pub wind: GpuWind, pub wind_before: GpuWind,
    /// x is what the light of everything that glows is multiplied by. The rest is 0.
    pub glow: [f32; 4],
    pub weather: GpuWeather,
    pub clouds: GpuClouds,
}
/// The clouds of this frame, as `clouds.rs` of `horizon-render3d` makes and `clouds.wgsl` reads them. All of it is 0 without any.
#[repr(C)] #[derive(Clone, Copy, Debug, Default, PartialEq, Pod, Zeroable)]
pub struct GpuClouds {
    /// How far the wind has brought them, in cells of their pattern.
    pub gone: [f32; 2],
    /// How much of the sky they cover and how dark they are, from 0 to 1.
    pub cover: f32, pub heavy: f32,
    /// What the sun has in a gap, for 1 on average, and what of that a cloud lets through.
    pub gain: f32, pub thin: f32,
    /// Metres above the ground, and cells in a metre.
    pub height: f32, pub per_metre: f32,
    /// Where the wind brings them from, along x and z.
    pub from_wind: [f32; 2],
    /// Metres up to which this view draws strands in place of hair cards, see [`INSTANCE_STRANDS_SHIFT`]. 0 for cards everywhere. It isn't
    /// about clouds, and stands here because a view has room for it.
    pub strands: f32, pub pad: f32,
}
/// Weather and per-view streaming controls.
#[repr(C)] #[derive(Clone, Copy, Debug, Default, PartialEq, Pod, Zeroable)]
pub struct GpuWeather {
    /// From 0 to 1: how hard it rains and snows, how wet what lies under the open sky is, and how full puddles are.
    pub rain: f32, pub snow: f32, pub wetness: f32, pub puddles: f32,
    /// Metres of snow, and seconds since the start.
    pub snow_depth: f32, pub seconds: f32,
    /// Masked leaf error multiplier for the camera, zero outside streamed views.
    pub leaf_error: f32,
    /// Renderer frame shared by all views of the geometry heap, independent of the film clock.
    pub page_stamp: u32,
    /// The middle of the map of what covers the ground along x and z, cells of its finer level in a metre, and the metres up to
    /// which that one is used, 0 without a map. See `cover.wgsl` of `horizon-render3d`.
    pub cover_at: [f32; 2], pub cover_scale: f32, pub cover_reach: f32,
    /// For what comes later.
    pub reserved: [f32; 4],
}
/// The wind at one moment, as `wind.rs` of `horizon-render3d` makes and `gusts.wgsl` reads it.
#[repr(C)] #[derive(Clone, Copy, Debug, PartialEq, Pod, Zeroable)]
pub struct GpuWind {
    /// How many 64ths of a cell of `gusts` a metre has, what makes the number of a usual gust 1, and metres a second on average.
    pub about: [f32; 4],
    /// By phase, and from 64 on for large plants, which are slower. Two numbers of 16 bits in each: how far a full gust leans a
    /// stem, and how a branch swings in a breeze. How it swings in a full gust, and how a leaf flutters in a breeze. How it does
    /// in a full gust. The last number is by turn, the way of the wind as a plant with that turn sees it.
    pub phases: [[i32; 4]; 128],
    /// Gusts over the land, 32 x 32 cells that repeat. From the lowest bit on: how strong it is, 11 bits. By how much it turns
    /// aside there, 11 bits. How strong it is for large plants, 10 bits.
    pub gusts: [[u32; 4]; 256],
}
#[repr(C)] #[derive(Clone, Copy, Debug, PartialEq, Pod, Zeroable)]
pub struct GpuInstance {
    /// Rows of the affine matrix, so `p' = (dot(row0, p1), dot(row1, p1), dot(row2, p1))`.
    pub world: [[f32; 4]; 3], pub prev_world: [[f32; 4]; 3],
    pub mesh: u32, pub material_base: u32, pub flags: u32, pub entity: u32,
    pub max_scale: f32,
    /// Where the bones of an instance that is posed are in the list of instances, 0 for none. The place itself holds a
    /// [`pose_header`], and the bones of the mesh follow in their order, each a [`pose_bone`]. None of them is an instance
    /// that is drawn, because their flags are 0.
    pub pose: u32,
    pub tint: u32, pub user: u32,
}
#[repr(C)] #[derive(Clone, Copy, Debug, PartialEq, Pod, Zeroable)]
pub struct GpuMesh {
    pub bounds_center: [f32; 3], pub bounds_radius: f32,
    pub half_extent: [f32; 3], pub grid_step: f32,
    pub grid_origin: [f32; 3], pub bvh_base: u32,
    pub cluster_base: u32, pub cluster_count: u32, pub material_slots: u32, pub flags: u32,
}
#[repr(C)] #[derive(Clone, Copy, Debug, PartialEq, Pod, Zeroable)]
pub struct GpuClusterHeader {
    pub lod_sphere: [f32; 4], pub parent_sphere: [f32; 4],
    pub cull_center: [f32; 3], pub self_error: f32,
    pub half_extent: [f32; 3], pub parent_error: f32,
    pub cull_radius: f32,
    /// `i8x4` snorm: axis xyz, cutoff w. A cutoff of 127 turns the test off.
    pub cone: [i8; 4],
    /// Global page ids. `child_page` is `NONE` for a leaf (LOD 0) cluster.
    pub page: u32, pub child_page: u32,
    /// In words, inside the page.
    pub data_offset: u32,
    /// Vertices, triangles, LOD level, and the zone of the body for a cluster with bones, see [`MIXED_ZONES`].
    pub counts: [u8; 4],
    pub group: u32,
    /// Bits 0..8 attribute words a vertex, bit 8 raster class (0 opaque, 1 masked or two-sided).
    pub layout_bits: u32,
}
#[repr(C)] #[derive(Clone, Copy, Debug, PartialEq, Pod, Zeroable)]
pub struct GpuBvhChild {
    pub center: [f32; 3], pub max_parent_error: f32,
    pub half_extent: [f32; 3],
    /// `NONE` empty; bit 31 clear: node index; bit 31 set: bits 0..26 first cluster, 26..31 count - 1.
    pub child: u32,
    pub lod_sphere: [f32; 4],
}
#[repr(C)] #[derive(Clone, Copy, Debug, PartialEq, Pod, Zeroable)]
pub struct GpuBvhNode { pub children: [GpuBvhChild; 8] }
#[repr(C)] #[derive(Clone, Copy, Debug, PartialEq, Pod, Zeroable)]
pub struct GpuWorkItem { pub instance: u32, pub index: u32 }
#[repr(C)] #[derive(Clone, Copy, Debug, PartialEq, Pod, Zeroable)]
pub struct GpuVisibleCluster { pub instance: u32, pub cluster: u32 }
#[repr(C)] #[derive(Clone, Copy, Debug, PartialEq, Pod, Zeroable)]
pub struct GpuCullParams { pub pass_index: u32, pub src_region: u32, pub src_count: u32, pub dst_count: u32 }
#[repr(C)] #[derive(Clone, Copy, Debug, PartialEq, Pod, Zeroable)]
pub struct GpuRasterParams { pub bin: u32, pub second_pass: u32, pub phase: u32, pub pad: u32 }
#[repr(C)] #[derive(Clone, Copy, Debug, PartialEq, Pod, Zeroable)]
pub struct GpuFrameArgs {
    pub clusters: [[u32; 4]; 2], pub occluded_instances: [u32; 4], pub software: [u32; 4], pub draws: [[u32; 4]; 4],
}
#[repr(C)] #[derive(Clone, Copy, Debug, PartialEq, Pod, Zeroable)]
pub struct GpuMaterial {
    pub base_color: [f32; 4],
    pub emissive: [f32; 3], pub alpha_cutoff: f32,
    pub metallic: f32, pub roughness: f32, pub normal_scale: f32, pub occlusion: f32,
    pub clearcoat: f32, pub clearcoat_roughness: f32, pub uv_scale: [f32; 2],
    /// Texture handles: bits 0..12 layer, bits 12..15 size class, bit 15 present.
    pub base_color_map: u32, pub normal_map: u32, pub orm_map: u32, pub emissive_map: u32,
    pub shader_class: u32, pub flags: u32, pub opacity: f32, pub ior: f32,
    pub grid_major: u32, pub grid_minor: u32, pub grid_major_m: f32, pub grid_minor_m: f32,
    pub reserved: [f32; 4],
}
#[repr(C)] #[derive(Clone, Copy, Debug, PartialEq, Pod, Zeroable)]
pub struct GpuLight {
    pub position: [f32; 3], pub range: f32,
    pub color: [f32; 3], pub kind: u32,
    pub direction: [f32; 3], pub cos_outer: f32,
    pub cos_inner: f32, pub source_radius: f32, pub shadow: u32, pub flags: u32,
}
#[repr(C)] #[derive(Clone, Copy, Debug, PartialEq, Pod, Zeroable)]
pub struct GpuFroxelView {
    pub view: [[f32; 4]; 4], pub tan_half: [f32; 2], pub z_near: f32, pub z_far: f32,
    pub dims: [u32; 3], pub light_count: u32,
}
#[repr(C)] #[derive(Clone, Copy, Debug, PartialEq, Pod, Zeroable)]
pub struct GpuShadowView {
    pub view_proj: [[f32; 4]; 4],
    pub origin: [f32; 3], pub texel_m: f32,
    pub page_table_base: u32, pub pages_x: u32, pub kind: u32, pub light: u32,
}
#[repr(C)] #[derive(Clone, Copy, Debug, PartialEq, Pod, Zeroable)]
pub struct GpuEnvironment {
    pub sun_direction: [f32; 3], pub sun_cos_radius: f32,
    pub sun_color: [f32; 3], pub sky_intensity: f32,
    pub ambient: [f32; 3], pub gi_intensity: f32,
    pub fog_color: [f32; 3], pub fog_density: f32,
    pub fog_height: f32, pub fog_falloff: f32, pub fog_anisotropy: f32, pub exposure_bias: f32,
    pub gi_mode: u32, pub tone_map: u32, pub flags: u32, pub probe_count: u32,
    /// How the stars are turned, a quaternion. Of zeros there are none.
    pub stars: [f32; 4],
}

/// The first 144 bytes of a `.hmesh`. Little-endian.
#[repr(C)] #[derive(Clone, Copy, Debug, PartialEq, Pod, Zeroable)]
pub struct HMeshHeader {
    pub magic: [u8; 8], pub version: u32,
    /// [`CLUSTER_SWAYS`] if a cluster has it, with the bits of the cluster that sways the farthest.
    pub flags: u32,
    pub grid_origin: [f32; 3], pub grid_step: f32,
    pub bounds_min: [f32; 3], pub cluster_count: u32,
    pub bounds_max: [f32; 3], pub bvh_node_count: u32,
    pub page_count: u32, pub material_slot_count: u32, pub source_triangles: u64,
    pub clusters_offset: u64, pub bvh_offset: u64, pub page_index_offset: u64, pub pages_offset: u64,
    pub collision_offset: u64, pub sdf_offset: u64, pub strings_offset: u64, pub file_bytes: u64,
}
#[repr(C)] #[derive(Clone, Copy, Debug, PartialEq, Pod, Zeroable)]
pub struct HMeshPage {
    pub offset: u64, pub bytes: u32, pub first_cluster: u32, pub cluster_count: u32,
    /// Range in the page-dependency list: pages that hold this page's parent clusters.
    pub first_parent: u32, pub parent_count: u32, pub lod_level: u32,
    /// BLAKE3 of the page's bytes.
    pub digest: [u8; 32],
}

macro_rules! layout { ($($t:ty = $size:literal),* $(,)?) => { $(const _: () = assert!(size_of::<$t>() == $size);)* } }
layout! {
    GpuView = 12832, GpuWind = 6160, GpuWeather = 64, GpuClouds = 48, GpuInstance = 128, GpuMesh = 64, GpuClusterHeader = 96, GpuBvhChild = 48, GpuBvhNode = 384,
    GpuWorkItem = 8, GpuVisibleCluster = 8, GpuCullParams = 16, GpuRasterParams = 16, GpuFrameArgs = 128,
    GpuMaterial = 128, GpuLight = 64, GpuFroxelView = 96, GpuShadowView = 96, GpuEnvironment = 112,
    HMeshHeader = 144, HMeshPage = 64,
}

/// Bits of `GpuClusterHeader::layout_bits`: the last attribute word of a vertex says how it sways. From
/// [`SWAY_SHIFT`] on five bits hold how far a full weight can move it, as a power of two of steps on the grid.
/// From [`ROOM_SHIFT`] on five more say how many metres that is at most, as a power of two after 16 is taken away.
/// `GpuMesh::flags` has the same bits. [`sway_bits`](crate::sway_bits) makes them.
pub const CLUSTER_SWAYS: u32 = 1024;
pub const SWAY_SHIFT: u32 = 16;
pub const ROOM_SHIFT: u32 = 21;
/// From this bit on `GpuMesh::flags` says how many of [`MESH_COMING`] of its instances aren't drawn yet, though they ask for the
/// pages that they need where they stand. 0 for a mesh that is there.
pub const MESH_COMING_SHIFT: u32 = 26;
pub const MESH_COMING: u32 = 32;
/// Bit 11 of `GpuClusterHeader::layout_bits`: the third attribute word of a vertex is its colour.
pub const CLUSTER_COLORS: u32 = 1 << 11;
/// Bit 12 of `GpuClusterHeader::layout_bits`: the last two attribute words of a vertex are the four bones it goes with and
/// how much with each, see [`rig`](horizon_mesh3d::rig). From [`BONES_SHIFT`] on eight bits hold how many bones the mesh
/// has, less one. Then it doesn't sway. `HMeshHeader::flags` and `GpuMesh::flags` have the same bits.
pub const CLUSTER_BONES: u32 = 1 << 12;
pub const BONES_SHIFT: u32 = 16;
/// Bit 24 of `GpuClusterHeader::layout_bits` of a cluster with bones on the GPU: `group` is where its entry in the table of
/// [`rooms`](crate::rooms) lies, counted in entries from the start of the buffer. Files don't have it.
pub const CLUSTER_ROOMS: u32 = 1 << 24;
/// `GpuClusterHeader::counts[3]` of a cluster with bones that lies in no single zone of a body, so nothing hides it.
pub const MIXED_ZONES: u8 = 255;

/// No page, no cluster, no child.
pub const NONE: u32 = u32::MAX;

/// `GpuView::flags`.
pub const VIEW_ORTHO: u32 = 1;
pub const VIEW_HZB_VALID: u32 = 2;
pub const VIEW_NO_OCCLUSION: u32 = 4;
/// The distance makes instances with [`INSTANCE_LEAVES`] coarser too.
pub const VIEW_COARSER_LEAVES: u32 = 8;
/// What a light probe sees. The small plants around the camera, which come and go with it, are left out.
pub const VIEW_OF_PROBE: u32 = 16;
/// The sky reaches the ground and plants through the same stand of trees.
pub const VIEW_CANOPY_LIGHT: u32 = 32;
/// Terrain can run below the datum of the atmosphere.
pub const VIEW_STREAMED_AIR: u32 = 64;
/// The finer cloud and scattering samples of a cinematic view.
pub const VIEW_FINE_AIR: u32 = 128;
/// Sky and cloud lighting stay the same on both sides of a haze comparison.
pub const VIEW_LANDSCAPE_SKY: u32 = 256;
/// The previous winners predict the first pass, never the final visibility.
pub const VIEW_PLANT_HISTORY: u32 = 512;
/// The second software raster pass can read this frame's depth pyramid.
pub const VIEW_BRICK_DEPTH: u32 = 1024;
/// Optional staggered retest of repeatedly hidden, stationary grouped vegetation.
pub const VIEW_BRICK_RETRY: u32 = 2048;
/// Four bits for the streamed forest cut. Zero selects the ordinary view cut.
pub const VIEW_FOREST_SHIFT: u32 = 12;
/// Cull a plant at its bent position.
pub const VIEW_TIGHT_SWAY: u32 = 65536;
/// Use the hierarchy of stem and leaf weight intervals for camera culling.
pub const VIEW_PARENT_SWAY: u32 = 131072;
/// Defer only grouped foliage that lost the previous frame.
pub const VIEW_GROVE_FIRST: u32 = 262144;
/// Test all occupied cells in a brick against current depth as a unit.
pub const VIEW_BRICK_EARLY: u32 = 524288;
/// Compact the second software pass after testing the brick masks.
pub const VIEW_BRICK_PACK: u32 = 1048576;
/// Slow-camera retest interval for repeatedly hidden groves.
pub const VIEW_GROVE_TWO: u32 = 2097152;
pub const VIEW_GROVE_FOUR: u32 = 4194304;
/// Record the clusters skipped in the first pass for a private depth comparison.
pub const VIEW_GROVE_CHECK: u32 = 8388608;
/// From this bit on: how far the camera looks ahead, in steps of 0.25 m.
pub const VIEW_TRAVEL_SHIFT: u32 = 24;

/// In the number of a page that is asked for before anybody misses it.
pub const REQUEST_AHEAD: u32 = 1 << 31;

/// `GpuInstance::flags`.
///
/// The pair `(INSTANCE_VISIBLE, INSTANCE_NO_SHADOW)` encodes four draw/shadow states:
/// `(0, 0)` hidden, `(1, 0)` drawn and casts shadows, `(1, 1)` drawn without shadows,
/// and `(0, 1)` (`INSTANCE_SHADOW_ONLY`) casts shadows without being drawn in cameras,
/// reflections, or light probes. Hidden instances must always clear both bits.
pub const INSTANCE_VISIBLE: u32 = 1;
pub const INSTANCE_MIRRORED: u32 = 2;
pub const INSTANCE_NO_CONE: u32 = 4;
pub const INSTANCE_FORCE_MASKED: u32 = 8;
/// With [`INSTANCE_VISIBLE`]: drawn and throws no shadow. Without [`INSTANCE_VISIBLE`]: [`INSTANCE_SHADOW_ONLY`].
pub const INSTANCE_NO_SHADOW: u32 = 16;
/// Casts shadows without being drawn in cameras, reflections, or light probes. Must not be combined with [`INSTANCE_VISIBLE`].
pub const INSTANCE_SHADOW_ONLY: u32 = 16;
/// Whether an instance with `flags` casts shadows: `(VISIBLE != 0) != (NO_SHADOW != 0)`.
pub const fn instance_casts_shadow(flags: u32) -> bool {
    ((flags & INSTANCE_VISIBLE) != 0) != ((flags & INSTANCE_NO_SHADOW) != 0)
}
/// Its masked clusters have no holes and show both sides of every triangle, so the compute rasteriser may draw them.
pub const INSTANCE_NO_HOLES: u32 = 32;
/// It has a material of the class [`CLASS_GLASS`]. Clusters with glass have to be masked, by their mesh or by
/// [`INSTANCE_FORCE_MASKED`].
pub const INSTANCE_GLASS: u32 = 256;
/// A part of a plant, drawn only near by. `user` is the place of the instance with [`INSTANCE_WHOLE`], see
/// [`parts`](crate::parts).
pub const INSTANCE_PART: u32 = 64;
/// A plant that also has parts. `user` holds the bits of the error down to which it is drawn instead of them.
pub const INSTANCE_WHOLE: u32 = 128;
// An instance with both marks is one of many small plants. `user` holds the bits of the distance after which it isn't drawn.
/// It sways if its mesh has weights for that. The next twelve bits are its phase and its turn, see `wind.rs` of
/// `horizon-render3d`.
pub const INSTANCE_SWAYS: u32 = 512;
pub const INSTANCE_PHASE_SHIFT: u32 = 10;
/// Six bits of an instance with a pose, which never sways: the material slot of its hair cards and one more, or 0 without strands
/// that can take their place.
pub const INSTANCE_STRANDS_SHIFT: u32 = 10;
pub const INSTANCE_TURN_SHIFT: u32 = 16;
/// It has leaves, whose error doesn't grow with the distance.
pub const INSTANCE_LEAVES: u32 = 1 << 22;
/// It is a large plant, which a gust moves later and more slowly than a small one.
pub const INSTANCE_SLOW: u32 = 1 << 23;
/// From this bit on, [`instance_coarser`].
pub const INSTANCE_COARSER_SHIFT: u32 = 24;

/// `GpuInstance::user` flag for a fractured mesh with a separate pose for each chunk.
pub const INSTANCE_DEBRIS: u32 = 1 << 31;

/// How many times the error of other instances this one is allowed, 1 to 480, as bits of `GpuInstance::flags`:
/// eighths in the lower three and a power of two above. So the shaders and the CPU get the same number, to the last bit.
pub fn coarser_flags(times: f32) -> u32 {
    let times = if times >= 1.0 { times.min(480.0) } else { 1.0 };
    let mut power = times.log2().floor() as u32;
    let mut eighths = (times / (1u32 << power) as f32 * 8.0).round() as u32;
    if eighths == 16 {
        (power, eighths) = (power + 1, 8);
    }
    (power << 3 | (eighths - 8)) << INSTANCE_COARSER_SHIFT
}

/// What [`coarser_flags`] put into the flags.
pub fn instance_coarser(flags: u32) -> f32 {
    let bits = flags >> INSTANCE_COARSER_SHIFT;
    ((8 + (bits & 7)) << (bits >> 3)) as f32 / 8.0
}

pub const PAGE_WORDS: u32 = 32_768;
pub const PAGE_BYTES: usize = PAGE_WORDS as usize * 4;
pub const MAX_VERTICES: u32 = 64;
pub const MAX_TRIANGLES: u32 = 124;
pub const QUEUE_CAP: u32 = 262_144;
/// Each pass has its own queue. A wide canopy may submit many more
/// candidates than actually survive per-cluster wind and depth tests.
pub const CLUSTER_CAP: u32 = 2_097_152;
pub const VISIBLE_CAP: u32 = 524_288;
/// How much larger than its cell the shader draws a full one, see `brick.wgsl`.
/// Squares on a lattice that is turned leave gaps, and this much larger they leave few.
pub const CELL_GROWTH: f32 = 1.15;
/// Word offset of the per-cluster masks after the raster lists and history bits.
pub const BRICK_MASKS: u32 = VISIBLE_CAP * 3 + VISIBLE_CAP / 8;
/// Word offset of the optional previous-frame brick records.
pub const BRICK_RECORDS: u32 = BRICK_MASKS + VISIBLE_CAP;
pub const REQUEST_CAP: u32 = 1_024;

/// Slots of the `counters` buffer, which is 64 words.
pub const COUNTER_WORDS: u32 = 64;
pub const C_NODES_P1: u32 = 0;
pub const C_NODES_P2: u32 = 16;
pub const C_OCCLUDED_INSTANCES: u32 = 32;
pub const C_CLUSTERS: u32 = 33;
pub const C_VISIBLE: u32 = 35;
pub const C_RASTER: u32 = 36;
pub const C_RASTER_P1: u32 = 39;
pub const C_OVERFLOW: u32 = 42;
pub const C_REQUESTS: u32 = 43;
pub const C_TRIANGLES: u32 = 44;
/// Those of them that stand for cubes.
pub const C_CUBES: u32 = 45;
pub const C_GROVE_SKIPPED: u32 = 46;
/// Skips latched before the second cluster pass appends its own.
pub const C_GROVE_PRIOR: u32 = 63;
/// The length of the camera's request list before shadows append to it.
pub const C_CAMERA_REQUESTS: u32 = 47;
/// Visible vegetation clusters by streaming level. Words 48 through 58 belong to culling diagnostics.
pub const C_VEGETATION: u32 = 60;
pub const BIN_OPAQUE: u32 = 0;
pub const BIN_MASKED: u32 = 1;
pub const BIN_SOFTWARE: u32 = 2;

/// Bit 8 of `GpuClusterHeader::layout_bits`: the cluster is alpha-tested or two-sided.
pub const CLUSTER_MASKED: u32 = 1 << 8;
/// Bit 9 of `GpuClusterHeader::layout_bits`: the triangles stand for bricks, see [`brick`](crate::brick).
pub const CLUSTER_BRICKS: u32 = 1 << 9;
/// Bit 13 of `GpuClusterHeader::layout_bits`: the level below this one is made of bricks too, so the two can be mixed.
pub const CLUSTER_FADES: u32 = 1 << 13;
/// Bit 15 of `GpuClusterHeader::layout_bits`: the finest bricks of a mesh, and the triangles that take over from them.
pub const CLUSTER_NEAR_FADES: u32 = 1 << 15;
/// Bit 14 of `GpuClusterHeader::layout_bits`: all triangles have one material slot, which the cluster names once. Only
/// packed clusters have it, see [`PLACE_SHIFT`].
pub const CLUSTER_ONE_SLOT: u32 = 1 << 14;
/// From this bit of `GpuClusterHeader::layout_bits` on: how many bits the place of a vertex takes in a cluster that is packed,
/// 1 to 63, or 0 for one that isn't. See [`packed_layout`](crate::payload::packed_layout).
pub const PLACE_SHIFT: u32 = 26;
/// Bit 31 of `GpuBvhChild::child`: the child is a group of clusters and not a node.
pub const BVH_LEAF: u32 = 1 << 31;

/// The lower four bits of `GpuMaterial::shader_class`: the list of tiles, and with it the shader that fills the G-buffer. From
/// [`KERNEL_DETAIL`] on that shader says nothing about how the surface answers light, see [`GpuMaterial::response`].
pub const CLASS_STANDARD: u32 = 0;
pub const CLASS_PROTOTYPE: u32 = 1;
pub const CLASS_CLEARCOAT: u32 = 2;
pub const CLASS_UNLIT: u32 = 3;
pub const CLASS_GLASS: u32 = 4;
/// Leaves and other thin things that light comes through. The first number of [`GpuMaterial::reserved`] says how much.
pub const CLASS_FOLIAGE: u32 = 5;
/// Several other materials with a mask, see `ground.wgsl` in horizon-render3d.
pub const CLASS_GROUND: u32 = 6;
/// Strands of hair. Only the pass that draws them writes it, no material has it.
pub const CLASS_HAIR: u32 = 7;
pub const CLASSES: u32 = 16;
/// The bits of the class that a pixel of ground, plants or hair has in the G-buffer. Those of [`CLASS_FABRIC`] and the two after it
/// need all four bits, and none of them ends in the bits of [`CLASS_GROUND`].
pub const PIXEL_CLASS: u32 = 7;
/// Beside [`CLASS_GROUND`] in the G-buffer where a meadow covers the ground, see `MEADOW` in `ground.wgsl`. What such a pixel says of
/// its metal is how much of the ground the grass hides.
pub const PIXEL_MEADOW: u32 = 8;

/// Responses that no list of tiles has, as the G-buffer names them: how a surface answers light. `lighting.wgsl` lights them in a
/// draw of their own. Threads with fuzz, skin, and metal with a grain.
pub const CLASS_FABRIC: u32 = 9;
pub const CLASS_SKIN: u32 = 10;
pub const CLASS_BRUSHED: u32 = 11;
/// From this bit of `GpuMaterial::shader_class` on, in 4 bits, the response of a material whose list is a kernel.
pub const RESPONSE_SHIFT: u32 = 4;

/// Lists of tiles by what the shader reads, whatever the response is: a detail map or a weave, a layer on top, relief, and
/// combinations of them. A material with a response from [`CLASS_FABRIC`] on and nothing else is in the first.
pub const KERNEL_DETAIL: u32 = 9;
pub const KERNEL_LAYER: u32 = 10;
pub const KERNEL_DETAIL_LAYER: u32 = 11;
pub const KERNEL_RELIEF: u32 = 12;
pub const KERNEL_RELIEF_DETAIL: u32 = 13;
pub const KERNEL_ALL: u32 = 14;
pub const KERNELS: [u32; 6] = [KERNEL_DETAIL, KERNEL_LAYER, KERNEL_DETAIL_LAYER, KERNEL_RELIEF, KERNEL_RELIEF_DETAIL, KERNEL_ALL];

/// The kernel that reads all of this. Relief with a layer takes the one that can do everything, so that no scene needs more than six.
pub const fn kernel_of(relief: bool, detail: bool, layer: bool) -> u32 {
    match (relief, detail, layer) {
        (false, _, false) => KERNEL_DETAIL,
        (false, false, true) => KERNEL_LAYER,
        (false, true, true) => KERNEL_DETAIL_LAYER,
        (true, false, false) => KERNEL_RELIEF,
        (true, true, false) => KERNEL_RELIEF_DETAIL,
        (true, _, true) => KERNEL_ALL,
    }
}
/// The kernel that reads a layer beside what `kernel` reads.
pub const fn with_layer(kernel: u32) -> u32 {
    match kernel {
        KERNEL_LAYER => KERNEL_LAYER,
        KERNEL_DETAIL | KERNEL_DETAIL_LAYER => KERNEL_DETAIL_LAYER,
        _ => KERNEL_ALL,
    }
}

/// What a material with a kernel has beside its [`GpuMaterial`]. It is one more entry of the same list, whose place
/// [`GpuMaterial::with_more`] keeps, so most materials stay as small as they are. The words where a list of materials is
/// searched by class or for holes are 0, which is a standard material without any.
#[repr(C)] #[derive(Clone, Copy, Debug, PartialEq, Pod, Zeroable)]
pub struct GpuMaterialMore {
    /// Another entry, or less than 0.
    pub layer: f32, pub layer_amount: f32, pub layer_sharpness: f32,
    /// One of the `LAYER_` numbers.
    pub layer_from: f32,
    /// Meters: how deep the darkest spot of the height map lies, and up to which height a layer from below climbs or how round an edge
    /// is that a layer takes.
    pub relief_depth: f32, pub layer_reach: f32,
    /// How much a sheer layer covers where it is seen straight on, 1 for one that isn't sheer.
    pub coverage: f32, pub zero: f32,
    pub detail_normal: f32, pub detail_roughness: f32,
    /// Repeats of the detail maps and threads of the weave for a step of 1 in texture coordinates, or for a meter from three sides.
    pub detail_tiles: [f32; 2],
    pub threads: [f32; 2],
    /// From 0 to 1, and how white it is against the color of the fabric.
    pub fuzz: f32, pub fuzz_tint: f32,
    pub height_map: u32, pub detail_normal_map: u32, pub detail_roughness_map: u32, pub layer_mask: u32,
    pub zero_class: u32, pub zero_flags: u32,
    /// How deep light goes into skin, in meters, and how much oil lies on it, from 0 to 1.
    pub skin_depth: f32, pub oil: f32,
    /// One of the `WEAVE_` numbers.
    pub weave: u32,
    /// What grows on the object, a number that `growth.wgsl` knows, or 0. It needs a kernel with a layer.
    pub growth: u32,
    /// Of a grain or of threads: radians from the direction of u, and how much longer the highlight gets across it, from 0 to 1.
    pub angle: f32, pub stretch: f32,
    /// How much light comes through thin skin.
    pub through: f32,
    /// How much lighter and darker the yarn of a weave gets, from 0 to 1.
    pub uneven: f32,
    /// The entry of a [`GpuWear`], or less than 0.
    pub wear: f32,
    pub reserved: f32,
}

/// Scratches, rust and other wear of a material, one more entry of the same list. Its maps are three textures that all effects are put
/// together into, see `assets3d/wear.rs` of the engine, and lie where those of a material do.
#[repr(C)] #[derive(Clone, Copy, Debug, PartialEq, Pod, Zeroable)]
pub struct GpuWear {
    /// From 0 for new to 1.
    pub amount: f32,
    /// Meters: how round an edge may be that wears, and how far up from its foot an object is worn.
    pub edge: f32, pub low: f32,
    /// How rough the light gets by scratches that are smaller than a pixel, as the variance of their normals.
    pub roughen: f32,
    /// Repeats for a step of 1 in texture coordinates, or for a meter from three sides, and how much of a repeat the finest scratch takes.
    pub tiles: [f32; 2], pub finest: f32, pub zero: f32,
    pub spare: [f32; 8],
    pub look_map: u32, pub order_map: u32, pub shape_map: u32,
    /// Painted wear of one object. No mesh has the coordinates for it yet.
    pub paint_map: u32,
    pub zero_class: u32, pub zero_flags: u32,
    pub reserved: [f32; 10],
}

impl From<GpuWear> for GpuMaterial {
    fn from(wear: GpuWear) -> Self {
        bytemuck::cast(wear)
    }
}
impl From<GpuMaterial> for GpuWear {
    fn from(entry: GpuMaterial) -> Self {
        bytemuck::cast(entry)
    }
}

pub const LAYER_ABOVE: u32 = 0;
pub const LAYER_BELOW: u32 = 1;
pub const LAYER_EDGES: u32 = 2;
pub const LAYER_MASK: u32 = 3;

pub const WEAVE_NONE: u32 = 0;
pub const WEAVE_PLAIN: u32 = 1;
pub const WEAVE_TWILL: u32 = 2;
pub const WEAVE_SATIN: u32 = 3;
pub const WEAVE_KNIT: u32 = 4;
pub const WEAVE_RIB: u32 = 5;
pub const WEAVE_NET: u32 = 6;

impl Default for GpuMaterialMore {
    /// Nothing that shows.
    fn default() -> Self {
        Self { layer: -1.0, wear: -1.0, coverage: 1.0, detail_tiles: [1.0; 2], threads: [1.0; 2], ..Self::zeroed() }
    }
}

impl From<GpuMaterialMore> for GpuMaterial {
    fn from(more: GpuMaterialMore) -> Self {
        bytemuck::cast(more)
    }
}
impl From<GpuMaterial> for GpuMaterialMore {
    fn from(entry: GpuMaterial) -> Self {
        bytemuck::cast(entry)
    }
}

/// `GpuMaterial::flags`.
pub const MATERIAL_SLOPE_ACCENT: u32 = 1;
pub const MATERIAL_TRIPLANAR: u32 = 2;
pub const MATERIAL_TWO_SIDED: u32 = 4;
/// The colours of the vertices are the mask of a ground.
pub const MATERIAL_VERTEX_MASK: u32 = 8;
/// The grid of a prototype block moves and turns with it.
pub const MATERIAL_OWN_GRID: u32 = 16;
/// With [`CLASS_UNLIT`]: its colour is what the screen shows, at any exposure. Without it the colour is light in cd/m².
pub const MATERIAL_SHOWN: u32 = 32;
/// A material of a figure whose hair has a color of its own, see [`GpuMaterial::dyed`].
pub const MATERIAL_DYED: u32 = 64;
/// From this bit on, in 6 bits, how dry a fresh crack still is, see [`GpuMaterial::keeping_dry`].
pub const MATERIAL_DRY_SHIFT: u32 = 18;
/// From this bit on, how much water a material soaks up, see [`GpuMaterial::soaking`].
pub const MATERIAL_SOAKS_SHIFT: u32 = 24;

impl GpuMaterial {
    /// Which shader fills the G-buffer: one of the `CLASS_` numbers up to [`CLASS_GROUND`], or of [`KERNELS`].
    pub const fn list(&self) -> u32 {
        self.shader_class & (CLASSES - 1)
    }

    pub const fn has_kernel(&self) -> bool {
        self.list() >= KERNEL_DETAIL
    }

    /// How it answers light, as the G-buffer has it: one of the `CLASS_` numbers.
    pub const fn response(&self) -> u32 {
        if self.has_kernel() { self.shader_class >> RESPONSE_SHIFT & (CLASSES - 1) } else { self.list() }
    }

    /// Gives a standard material or one with a clear coat a kernel and a response. `more` is the place of its [`GpuMaterialMore`].
    pub fn with_more(mut self, kernel: u32, response: u32, more: u32) -> Self {
        self.shader_class = kernel | response << RESPONSE_SHIFT;
        // A float has whole numbers up to 16 million.
        self.reserved[1] = more as f32;
        self
    }

    /// The place that [`with_more`](Self::with_more) was given.
    pub fn more(&self) -> Option<u32> {
        self.has_kernel().then_some(self.reserved[1] as u32)
    }

    /// What it looks like without its kernel: the surface alone, which one of the shaders that are always there fills.
    pub const fn plain(mut self) -> Self {
        if self.has_kernel() {
            self.shader_class = if self.response() == CLASS_CLEARCOAT { CLASS_CLEARCOAT } else { CLASS_STANDARD };
        }
        self
    }

    /// Gives the hair in the texture of this material another color, as it is in even light. With `is_painted` the hair is painted on
    /// skin, and what isn't hair keeps its color. The model has its own color from the texture of its hair cards.
    pub fn dyed(mut self, color: [f32; 3], is_painted: bool) -> Self {
        self.flags |= MATERIAL_DYED;
        // Nothing but prototypes has a grid.
        let root = color.map(|part| (part.clamp(0.0, 1.0).sqrt() * 255.0 + 0.5) as u32);
        self.grid_major = root[0] | root[1] << 8 | root[2] << 16 | u32::from(is_painted) << 24;
        self
    }

    /// Says how much water it soaks up, from 0 for metal and glass to 1 for sand. The more, the darker it gets when it is wet. One
    /// that doesn't say it is taken by its roughness.
    pub fn soaking(mut self, share: f32) -> Self {
        let told = 1 + (share.clamp(0.0, 1.0) * 254.0 + 0.5) as u32;
        self.flags = self.flags & ((1 << MATERIAL_SOAKS_SHIFT) - 1) | told << MATERIAL_SOAKS_SHIFT;
        self
    }

    /// Says how much of it no rain has reached yet, from 0 for nothing to 1 for the inside of something that has just broken.
    pub fn keeping_dry(mut self, share: f32) -> Self {
        let told = (share.clamp(0.0, 1.0) * 63.0 + 0.5) as u32;
        self.flags = self.flags & !(63 << MATERIAL_DRY_SHIFT) | told << MATERIAL_DRY_SHIFT;
        self
    }
}

/// `GpuLight::kind`.
pub const LIGHT_OMNI: u32 = 0;
pub const LIGHT_SPOT: u32 = 1;
/// `GpuLight::shadow` of a light that casts shadows. It is 0 for all others.
pub const LIGHT_CASTS_SHADOWS: u32 = 1;

/// `GpuEnvironment::flags`, bits 0 and 1: what fills the sky.
pub const SKY_NONE: u32 = 0;
pub const SKY_ATMOSPHERE: u32 = 1;
/// The sky is one colour: `flags >> SKY_COLOR_SHIFT` holds it as linear 8-bit red, green and blue, red
/// lowest, to be multiplied by `sky_intensity`.
pub const SKY_COLOR: u32 = 2;
pub const SKY_COLOR_SHIFT: u32 = 8;
/// `GpuEnvironment::flags`, bit 2: the sun casts shadows.
pub const SUN_SHADOWS: u32 = 4;
/// The sun is the moon. Nothing but its disc is another then.
pub const SUN_IS_MOON: u32 = 8;

/// `GpuEnvironment::gi_mode`.
pub const GI_OFF: u32 = 0;
pub const GI_SKY: u32 = 1;
pub const GI_PROBES: u32 = 2;

/// `GpuEnvironment::tone_map`.
pub const TONE_NONE: u32 = 0;
pub const TONE_ACES: u32 = 1;
pub const TONE_AGX: u32 = 2;
pub const TONE_REINHARD: u32 = 3;

/// The leaf form of [`GpuBvhChild::child`]: `count` clusters from `first`, both of the mesh's own.
pub const fn bvh_leaf(first: u32, count: u32) -> u32 {
    assert!(first < 1 << 26 && count >= 1 && count <= 32);
    BVH_LEAF | ((count - 1) << 26) | first
}

impl Default for GpuEnvironment {
    /// No sky, no sun, no fog and no indirect light.
    fn default() -> Self {
        Self::zeroed()
    }
}

impl Default for GpuMaterial {
    /// White, rough and not metallic, with no maps.
    fn default() -> Self {
        Self {
            base_color: [1.0; 4],
            roughness: 0.8,
            normal_scale: 1.0,
            occlusion: 1.0,
            uv_scale: [1.0; 2],
            opacity: 1.0,
            ior: 1.5,
            grid_major_m: 1.0,
            grid_minor_m: 0.25,
            ..Self::zeroed()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_kernel_and_a_response_are_told_apart() {
        let plain = GpuMaterial { shader_class: CLASS_CLEARCOAT, ..Default::default() };
        assert_eq!((plain.list(), plain.response(), plain.more(), plain.plain()), (CLASS_CLEARCOAT, CLASS_CLEARCOAT, None, plain));
        for kernel in KERNELS {
            for response in [CLASS_STANDARD, CLASS_CLEARCOAT, CLASS_FABRIC, CLASS_SKIN, CLASS_BRUSHED] {
                let one = plain.with_more(kernel, response, 70_001);
                assert_eq!((one.list(), one.response(), one.more()), (kernel, response, Some(70_001)));
                let bare = one.plain();
                assert!(!bare.has_kernel() && bare.response() == if response == CLASS_CLEARCOAT { response } else { CLASS_STANDARD });
            }
        }
        // Whoever asks a pixel for ground, leaves or hair by three bits must not find a thread or skin.
        for response in [CLASS_FABRIC, CLASS_SKIN, CLASS_BRUSHED] {
            assert!(![CLASS_GROUND, CLASS_FOLIAGE, CLASS_HAIR].contains(&(response & PIXEL_CLASS)));
        }
    }

    #[test]
    fn six_kernels_read_every_combination() {
        let bits = |kernel: u32| match kernel {
            KERNEL_DETAIL => 0b010,
            KERNEL_LAYER => 0b001,
            KERNEL_DETAIL_LAYER => 0b011,
            KERNEL_RELIEF => 0b100,
            KERNEL_RELIEF_DETAIL => 0b110,
            KERNEL_ALL => 0b111,
            _ => unreachable!("{kernel} is no kernel"),
        };
        for wanted in 0..8u32 {
            let kernel = kernel_of(wanted & 4 != 0, wanted & 2 != 0, wanted & 1 != 0);
            assert_eq!(bits(kernel) & wanted, wanted);
        }
    }

    #[test]
    fn more_of_a_material_looks_like_a_material_without_holes() {
        let more = GpuMaterialMore { layer: 3.0, relief_depth: 0.04, weave: WEAVE_TWILL, growth: 5, reserved: 1.0, ..Default::default() };
        let entry = GpuMaterial::from(more);
        assert_eq!((entry.shader_class, entry.flags, entry.alpha_cutoff), (CLASS_STANDARD, 0, 0.0));
        assert_eq!(GpuMaterialMore::from(entry), more);
        // The four handles lie where those of a material do, so one that comes in another size is found in both.
        let more = GpuMaterialMore { height_map: 1, detail_normal_map: 2, detail_roughness_map: 3, layer_mask: 4, ..Default::default() };
        let entry = GpuMaterial::from(more);
        assert_eq!([entry.base_color_map, entry.normal_map, entry.orm_map, entry.emissive_map], [1, 2, 3, 4]);
        let wear = GpuWear { amount: 1.0, look_map: 1, order_map: 2, shape_map: 3, paint_map: 4, ..GpuWear::zeroed() };
        let entry = GpuMaterial::from(wear);
        assert_eq!([entry.base_color_map, entry.normal_map, entry.orm_map, entry.emissive_map], [1, 2, 3, 4]);
        assert_eq!((entry.shader_class, entry.flags, entry.alpha_cutoff), (CLASS_STANDARD, 0, 0.0));
    }

    #[test]
    fn an_instance_keeps_how_much_coarser_it_may_be() {
        for times in [1.0, 1.125, 1.5, 2.0, 3.0, 8.0, 256.0, 480.0] {
            assert_eq!(instance_coarser(coarser_flags(times)), times);
            assert_eq!(coarser_flags(times) & ((1 << INSTANCE_COARSER_SHIFT) - 1), 0);
        }
        assert_eq!(instance_coarser(INSTANCE_VISIBLE), 1.0);
        for step in 0..1000 {
            let times = 1.0 + step as f32 * 0.4;
            assert!((instance_coarser(coarser_flags(times)) / times - 1.0).abs() <= 0.0626, "{times}");
        }
        for odd in [f32::NAN, -1.0, 0.0] {
            assert_eq!(coarser_flags(odd), 0);
        }
        assert_eq!(instance_coarser(coarser_flags(f32::INFINITY)), 480.0);
    }
}
