// find.wgsl (water): lists the tiles of 8 x 8 pixels where water is nearer than what is behind it. Goes after the glass's tiles.wgsl.
@group(0) @binding(0) var water_depth: texture_depth_2d;
@group(0) @binding(1) var depth: texture_depth_2d;
@group(0) @binding(2) var<storage, read_write> found_tiles: FoundTiles;

/// As `GlassTiles`, to write.
struct FoundTiles { groups: atomic<u32>, rows: u32, layers: u32, count: atomic<u32>, places: array<u32> }
/// The first words of `Waters`: where the eye may be below the surface every pixel is part of it.
struct WatersHead { count: u32, below: u32, over: f32, pad: u32 }
@group(0) @binding(27) var<uniform> waters: WatersHead;
var<workgroup> shows: atomic<u32>;

@compute @workgroup_size(8, 8)
fn cs_water_find(@builtin(workgroup_id) tile: vec3<u32>, @builtin(global_invocation_id) id: vec3<u32>, @builtin(local_invocation_index) index: u32) {
    if all(id.xy < textureDimensions(depth)) && (waters.below != 0u || textureLoad(water_depth, id.xy, 0) > textureLoad(depth, id.xy, 0)) { atomicStore(&shows, 1u); }
    workgroupBarrier();
    if index != 0u || atomicLoad(&shows) == 0u { return; }
    let at = atomicAdd(&found_tiles.count, 1u);
    if at >= arrayLength(&found_tiles.places) { return; }
    found_tiles.places[at] = tile.x | (tile.y << 16u);
    if at % GLASS_ROWS == 0u { atomicAdd(&found_tiles.groups, 1u); }
}
