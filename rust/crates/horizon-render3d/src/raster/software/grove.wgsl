// Private reverse-Z buffer. The displayed visibility buffer, the winner
// history and all three raster bins stay untouched. A second identical
// dispatch identifies the winning lattice cell, including ties.
@group(2) @binding(0) var<storage, read_write> check: array<atomic<u32>>;
const CHECK_PIXELS = 32768u;
const CHECK_START = 4u + 2u * CHECK_PIXELS;

fn plot(pixel: vec2<u32>, depth: u32, payload: u32) {
    let at = CHECK_START + 2u * (pixel.y * u32(view.viewport.x) + pixel.x);
    if raster.phase == 0u {
        atomicMax(&check[at], depth);
    } else if depth == atomicLoad(&check[at]) {
        atomicMax(&check[at + 1u], cell_id);
    }
}

@compute @workgroup_size(128)
fn cs_grove_check(@builtin(workgroup_id) group: vec3<u32>, @builtin(local_invocation_index) local: u32) {
    let slot = group.y * 128u + group.x;
    if slot >= counters[C_GROVE_SKIPPED] { return; }
    let at = BRICK_RECORDS + 8u * VISIBLE_CAP + 2u * slot;
    let item = GpuVisibleCluster(listed_cluster(at), listed_cluster(at + 1u));
    if item.cluster == NONE { return; }
    if local == 0u && raster.phase == 0u { atomicAdd(&check[1], 1u); }
    let whole = (view.flags & VIEW_BRICK_EARLY) != 0u;
    if (view.flags & (VIEW_BRICK_EARLY | VIEW_BRICK_DEPTH)) != 0u
        && hidden_cells(item, local >> select(2u, 3u, whole)) { return; }
    draw_bricks(slot, item, local);
}

// Merge uses a strict greater test. A tie with the displayed surface
// therefore does not win a pixel. Store the exact count even on overflow.
@compute @workgroup_size(8,8)
fn cs_grove_difference(@builtin(global_invocation_id) id: vec3<u32>) {
    if any(id.xy >= textureDimensions(plant_depth)) { return; }
    if all(id.xy == vec2<u32>(0u)) {
        atomicStore(&check[0], counters[C_GROVE_SKIPPED]);
        atomicStore(&check[3], counters[C_OVERFLOW]);
    }
    let index = id.y * u32(view.viewport.x) + id.x;
    let at = CHECK_START + 2u * index;
    if atomicLoad(&check[at]) > bitcast<u32>(textureLoad(plant_depth, id.xy, 0)) {
        let n = atomicAdd(&check[2], 1u);
        if n < CHECK_PIXELS {
            atomicStore(&check[4u + 2u * n], index);
            atomicStore(&check[5u + 2u * n], atomicLoad(&check[at + 1u]));
        }
    }
}
