// nanite_common.wgsl: prepended to every module below. Mirrors horizon-nanite/src/gpu.rs field for field.
struct GpuWind {                      // 6160 bytes, see gusts.wgsl
    about: vec4<f32>, phases: array<vec4<i32>, 128>, gusts: array<vec4<u32>, 256>,
}
struct GpuClouds {                    // 48 bytes, see clouds.wgsl
    gone: vec2<f32>, cover: f32, heavy: f32, gain: f32, thin: f32, height: f32, per_metre: f32,
    from_wind: vec2<f32>, strands: f32, pad: f32,   // strands: metres, see `is_strands` in wind.wgsl
}
struct GpuWeather {                   // 64 bytes, weather and streaming controls
    rain: f32, snow: f32, wetness: f32, puddles: f32,
    snow_depth: f32, seconds: f32, leaf_error: f32, page_stamp: u32,
    cover_at: vec2<f32>, cover_scale: f32, cover_reach: f32,    // see cover.wgsl
    reserved: vec4<f32>,
}
struct GpuView {                      // 12832 bytes, uniform
    view_proj: mat4x4<f32>,           // camera-relative world -> clip, jittered, infinite reverse-Z
    inv_view_proj: mat4x4<f32>,
    prev_view_proj: mat4x4<f32>,      // last frame's, relative to last frame's camera, with its jitter
    camera_pos: vec3<f32>, near: f32,
    prev_camera_pos: vec3<f32>,
    lod_scale: f32,                   // 0.5 * height * cot(fov_y / 2) / error_threshold_px
    planes: array<vec4<f32>, 5>,      // left, right, bottom, top, near; inward, camera-relative
    viewport: vec4<f32>,              // width, height, 1/width, 1/height
    jitter: vec4<f32>,                // this frame's xy, last frame's xy, in NDC
    hzb_size: vec2<u32>, hzb_mips: u32, flags: u32,
    frame: u32, instance_count: u32, page_capacity: u32, sw_max_px: f32,
    detail: vec4<f32>,                // 1 / distance from which the allowed error grows, 1 where INSTANCE_COARSER counts, strength of the wind now and before
    wind: GpuWind, wind_before: GpuWind,
    glow: vec4<f32>,                  // x: the share of the light of everything that glows, y: see `cubes_count`, z: count vegetation by level, w: fade phase
    weather: GpuWeather,
    clouds: GpuClouds,
}
struct GpuInstance {                  // 128 bytes
    world: mat3x4<f32>,               // three ROWS of the affine matrix; p' = vec4(p, 1) * world
    prev_world: mat3x4<f32>,
    mesh: u32, material_base: u32, flags: u32, entity: u32,
    max_scale: f32, pose: u32, tint: u32, user: u32,
}
struct GpuMesh {                      // 64 bytes
    bounds_center: vec3<f32>, bounds_radius: f32,
    half_extent: vec3<f32>, grid_step: f32,
    grid_origin: vec3<f32>, bvh_base: u32,
    cluster_base: u32, cluster_count: u32, material_slots: u32, flags: u32,
}
struct GpuClusterHeader {             // 96 bytes
    lod_sphere: vec4<f32>,            // of the group this cluster was simplified from
    parent_sphere: vec4<f32>,         // of the group this cluster was simplified into
    cull_center: vec3<f32>, self_error: f32,
    half_extent: vec3<f32>, parent_error: f32,
    cull_radius: f32, cone: u32, page: u32, child_page: u32,
    data_offset: u32, counts: u32, group: u32, layout_bits: u32,
}
struct GpuBvhChild {                  // 48 bytes
    center: vec3<f32>, max_parent_error: f32,
    half_extent: vec3<f32>, child: u32,
    lod_sphere: vec4<f32>,
}
struct GpuBvhNode { children: array<GpuBvhChild, 8> }          // 384 bytes
struct GpuWorkItem { instance: u32, index: u32 }               // 8 bytes: of a BVH node, or a cluster
struct GpuVisibleCluster { instance: u32, cluster: u32 }       // 8 bytes

const NONE = 0xffffffffu;
const VIEW_ORTHO = 1u; const VIEW_HZB_VALID = 2u; const VIEW_NO_OCCLUSION = 4u; const VIEW_COARSER_LEAVES = 8u; const VIEW_OF_PROBE = 16u;
const VIEW_CANOPY_LIGHT = 32u;
const VIEW_STREAMED_AIR = 64u; const VIEW_FINE_AIR = 128u;
const VIEW_LANDSCAPE_SKY = 256u;
const VIEW_PLANT_HISTORY = 512u; const VIEW_BRICK_DEPTH = 1024u; const VIEW_BRICK_RETRY = 2048u;
const VIEW_FOREST_SHIFT = 12u;
const VIEW_TIGHT_SWAY = 65536u;
const VIEW_PARENT_SWAY = 131072u;
const VIEW_GROVE_FIRST = 262144u;
const VIEW_BRICK_EARLY = 524288u;
const VIEW_BRICK_PACK = 1048576u;
const VIEW_GROVE_TWO = 2097152u;
const VIEW_GROVE_FOUR = 4194304u;
const VIEW_GROVE_CHECK = 8388608u;
// Hagemeier and Leuschner (2019), sections 3.1 and 3.2, https://doi.org/10.3390/f10100925
// For a Poisson count of leaves with mean transmission 0.053, 4.55 layers
// leave 1.345% of the sky. Sun flecks still come from the actual shadow pages.
const LEAF_TRANSMISSION = 0.053;
const CLOSED_LAYERS = 4.55;
const INSTANCE_VISIBLE = 1u; const INSTANCE_MIRRORED = 2u;
const INSTANCE_NO_CONE = 4u; const INSTANCE_FORCE_MASKED = 8u;
const INSTANCE_NO_SHADOW = 16u; const INSTANCE_SHADOW_ONLY = 16u; const INSTANCE_NO_HOLES = 32u; const INSTANCE_COARSER_SHIFT = 24u;
fn casts_shadow(flags: u32) -> bool { return ((flags & INSTANCE_VISIBLE) != 0u) != ((flags & INSTANCE_NO_SHADOW) != 0u); }
const INSTANCE_PART = 64u; const INSTANCE_WHOLE = 128u; const INSTANCE_GLASS = 256u;
const INSTANCE_LEAVES = 4194304u; const INSTANCE_SWAYS = 512u; const INSTANCE_SLOW = 8388608u;
const INSTANCE_PHASE_SHIFT = 10u; const INSTANCE_TURN_SHIFT = 16u; const INSTANCE_STRANDS_SHIFT = 10u;
/// The class of hair in the G-buffer, see hair.wgsl. The others are in shade.wgsl.
const CLASS_HAIR = 7u;
/// Responses in the G-buffer that aren't lists of tiles of their own, see kernels.wgsl.
const CLASS_FABRIC = 9u; const CLASS_SKIN = 10u; const CLASS_BRUSHED = 11u;
const CLUSTER_SWAYS = 1024u; const SWAY_SHIFT = 16u; const ROOM_SHIFT = 21u;            // of layout_bits and of the flags of a mesh
const CLUSTER_MASKED = 256u; const CLUSTER_BRICKS = 512u; const CLUSTER_FADES = 8192u; const CLUSTER_NEAR_FADES = 32768u;      // of layout_bits
const CLUSTER_BONES = 4096u;          // of layout_bits and of the flags of a mesh
const CLUSTER_ROOMS = 16777216u;      // of layout_bits with CLUSTER_BONES, see `room_entry` in cull.wgsl
const CLUSTER_SHAPES = 1u << 25u;     // for wind this bit belongs to the room exponent
const SHAPES_NOW = 1u;
const SHAPES_BEFORE = 2u;
const SHAPES_AT_REST = 4u;
fn shape_layout(bits: u32) -> bool {
    return (bits & (CLUSTER_SHAPES | CLUSTER_SWAYS)) == CLUSTER_SHAPES;
}
fn shape_activity(tint: u32, before: bool) -> bool {
    return (tint & select(SHAPES_NOW, SHAPES_BEFORE, before)) != 0u;
}
const MESH_COMING_SHIFT = 26u;        // of the flags of a mesh, see `is_coming`
const CLUSTER_ONE_SLOT = 16384u; const PLACE_SHIFT = 26u;                                  // of layout_bits
const PAGE_WORDS = 32768u;            // 128 KiB
const MAX_TRIANGLES = 124u;
const QUEUE_CAP = 262144u; const CLUSTER_CAP = 2097152u;
const VISIBLE_CAP = 524288u; const REQUEST_CAP = 1024u;

// A collision or a recycled instance merely draws another cluster early.
// The last eighth of a list's worth of words follows the three raster bins.
fn winner_bit(instance: u32, cluster: u32) -> u32 {
    let h = (instance * 0x9e3779b9u) ^ (cluster * 0x85ebca6bu);
    return (h ^ (h >> 16u)) & (VISIBLE_CAP * 4u - 1u);
}
// After the three raster bins and their winner bits comes a mask of
// two halves per brick. The optional table remembers one winner bit
// per brick and a tag for the cluster that used this slot last frame.
const BRICK_MASKS = VISIBLE_CAP * 3u + VISIBLE_CAP / 8u;
const BRICK_RECORDS = BRICK_MASKS + VISIBLE_CAP;
fn brick_key(item: GpuVisibleCluster, model: GpuInstance) -> vec2<u32> {
    let h = winner_bit(item.instance, item.cluster);
    var tag = (item.instance * 0xc2b2ae35u) + (item.cluster * 0x27d4eb2fu) + model.entity;
    tag ^= bitcast<u32>(model.world[0].w) ^ (bitcast<u32>(model.world[2].w) * 0x9e3779b9u)
        ^ (bitcast<u32>(model.world[1].w) * 0x85ebca6bu) ^ model.tint;
    tag = (tag ^ (tag >> 16u)) * 0x85ebca6bu;
    return vec2<u32>(BRICK_RECORDS + h, (tag & 0xffff0000u) | 65536u);
}
/// In the number of a page that is asked for before anybody misses it.
const REQUEST_AHEAD = 0x80000000u;
/// Quarters of a metre in the highest byte of `GpuView::flags`, see `travel` in cull.wgsl.
const VIEW_TRAVEL_SHIFT = 24u;

// Slots of the `counters` buffer (64 words, 256 bytes).
const C_NODES_P1 = 0u; const C_NODES_P2 = 16u;                 // + BVH level
const C_OCCLUDED_INSTANCES = 32u; const C_CLUSTERS = 33u;      // + pass
const C_VISIBLE = 35u; const C_RASTER = 36u;                   // + bin (opaque, masked, software)
const C_RASTER_P1 = 39u;                                       // + bin, latched after pass 1
const C_OVERFLOW = 42u; const C_REQUESTS = 43u; const C_TRIANGLES = 44u; const C_CUBES = 45u;
const C_GROVE_SKIPPED = 46u;
const C_GROVE_PRIOR = 63u;
const C_CAMERA_REQUESTS = 47u;
const C_VEGETATION = 60u;                                    // + streamed vegetation level
const BIN_OPAQUE = 0u; const BIN_MASKED = 1u; const BIN_SOFTWARE = 2u;

/// One of four words. With `four[index]` the compiler for DX12 copies them to memory first, for each pixel and place.
fn lane(four: vec4<u32>, index: u32) -> u32 {
    let odd = (index & 1u) != 0u;
    return select(select(four.x, four.y, odd), select(four.z, four.w, odd), (index & 2u) != 0u);
}
fn to_world(m: mat3x4<f32>, p: vec3<f32>) -> vec3<f32> { return vec4<f32>(p, 1.0) * m; }
/// Whether an instance of a new plant isn't drawn yet, from the flags of its mesh. Neighbours in the list come at different times.
fn is_coming(instance: u32, flags: u32) -> bool { return ((instance * 0x9e3779b1u) >> 27u) < (flags >> MESH_COMING_SHIFT); }
fn to_world_extent(m: mat3x4<f32>, e: vec3<f32>) -> vec3<f32> {
    return vec3<f32>(dot(abs(m[0].xyz), e), dot(abs(m[1].xyz), e), dot(abs(m[2].xyz), e));
}
