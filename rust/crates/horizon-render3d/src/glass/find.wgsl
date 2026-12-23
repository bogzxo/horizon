// find.wgsl (glass): lists the tiles of 8 x 8 pixels where a layer shows, so that the passes after it run only there.
@group(0) @binding(1) var layer_visibility: texture_2d<u32>;
@group(0) @binding(2) var<storage, read_write> found_tiles: FoundTiles;
@group(0) @binding(3) var<storage, read> tiles_before: GlassTiles;

/// As `GlassTiles`, to write.
struct FoundTiles { groups: atomic<u32>, rows: u32, layers: u32, count: atomic<u32>, places: array<u32> }

var<workgroup> shows: atomic<u32>;

fn look(tile: vec2<u32>, local: vec2<u32>) {
    let pixel = tile * 8u + local;
    if all(pixel < textureDimensions(layer_visibility)) && textureLoad(layer_visibility, pixel, 0).x != 0u { atomicStore(&shows, 1u); }
}
fn list(tile: vec2<u32>) {
    if atomicLoad(&shows) == 0u { return; }
    let at = atomicAdd(&found_tiles.count, 1u);
    if at >= arrayLength(&found_tiles.places) { return; }
    found_tiles.places[at] = tile.x | (tile.y << 16u);
    if at % GLASS_ROWS == 0u { atomicAdd(&found_tiles.groups, 1u); }
}

@compute @workgroup_size(8, 8)
fn cs_glass_find(@builtin(workgroup_id) group: vec3<u32>, @builtin(local_invocation_id) local: vec3<u32>, @builtin(local_invocation_index) index: u32) {
    look(group.xy, local.xy);
    workgroupBarrier();
    if index == 0u { list(group.xy); }
}

/// For a further layer, which shows nowhere but behind the one before it.
@compute @workgroup_size(8, 8)
fn cs_glass_find_behind(@builtin(workgroup_id) group: vec3<u32>, @builtin(local_invocation_id) local: vec3<u32>, @builtin(local_invocation_index) index: u32) {
    let at = group.x * GLASS_ROWS + group.y;
    let there = at < tiles_before.count;
    var tile = vec2<u32>(0u);
    if there {
        tile = place_of_tile(tiles_before.places[at]);
        look(tile, local.xy);
    }
    workgroupBarrier();
    if index == 0u && there { list(tile); }
}
