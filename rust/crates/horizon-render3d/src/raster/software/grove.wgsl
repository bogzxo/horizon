// Private reverse-Z buffer. The displayed visibility buffer, the winner
// history and all three raster bins stay untouched. A second identical
// dispatch identifies the winning lattice cell, including ties.
@group(2) @binding(0) var<storage, read_write> check: array<atomic<u32>>;
@group(2) @binding(1) var grove_ids: texture_2d<u32>;
const CHECK_PIXELS = 32768u;
const AUDIT_BASE = 4u + 2u * CHECK_PIXELS;
const CHECK_START = AUDIT_BASE + 6u;
const COUNT_BRICK_TESTS = true;
var<private> written_pixels: u32;

fn pass_counts(slot: u32) -> u32 {
    let first = counters[C_RASTER_P1] + counters[C_RASTER_P1 + 1u] + counters[C_RASTER_P1 + 2u];
    return AUDIT_BASE + 3u * u32(slot >= first);
}

fn plot(pixel: vec2<u32>, depth: u32, payload: u32) {
    if raster.second_pass == 0u { written_pixels++; return; }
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
    // Replay only the submitted brick slots with their original masks.
    // Count the calls to atomicMax, including those that lost depth.
    if raster.second_pass == 0u {
        if slot >= min(counters[C_VISIBLE], VISIBLE_CAP) { return; }
        let draw = visible_clusters[slot];
        if !has_bricks(draw.cluster) { return; }
        let base = pass_counts(slot);
        if (view.flags & VIEW_BRICK_RETRY) != 0u || (base != AUDIT_BASE && (view.flags & VIEW_BRICK_DEPTH) != 0u) {
            if (listed_cluster(BRICK_MASKS + slot) & (1u << (local >> 2u))) == 0u { return; }
        }
        draw_bricks(slot, draw, local);
        if tested_pixels > 0u { atomicAdd(&check[base], tested_pixels); }
        if written_pixels > 0u { atomicAdd(&check[base + 1u], written_pixels); }
        return;
    }
    if slot >= min(counters[C_GROVE_SKIPPED], CLUSTER_CAP) { return; }
    let at = BRICK_RECORDS + 8u * VISIBLE_CAP + 2u * slot;
    let item = GpuVisibleCluster(listed_cluster(at), listed_cluster(at + 1u));
    if item.cluster == NONE { return; }
    if local == 0u && raster.phase == 0u { atomicAdd(&check[1], 1u); }
    if TRIAL_GROVE_COMPACT != 0u && (view.flags & VIEW_BRICK_PACK) != 0u {
        let masks = arrayLength(&raster_list) - 17u * VISIBLE_CAP - 4u - CLUSTER_CAP;
        if (listed_cluster(masks + slot) & (1u << (local >> 2u))) == 0u { return; }
    }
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
    let drawn = textureLoad(plant_depth, id.xy, 0);
    if raster.second_pass == 0u {
        let id_word = textureLoad(grove_ids, id.xy, 0).x;
        if id_word > 0u && id_word <= min(counters[C_VISIBLE], VISIBLE_CAP)
            && has_bricks(visible_clusters[id_word - 1u].cluster) {
            atomicAdd(&check[pass_counts(id_word - 1u) + 2u], 1u);
        }
    }
    let lost = bitcast<f32>(atomicLoad(&check[at]));
    if lost > drawn {
        let n = atomicAdd(&check[2], 1u);
        if n < CHECK_PIXELS {
            // The visibility buffer is before water and sky. Anything
            // other than a plant is conservatively an exposed gap.
            let winner = textureLoad(grove_ids, id.xy, 0).x;
            // 0 is genuinely open, 3 is a solid receiver (for example rock).
            var kind = select(0u, 3u, drawn > 0.0);
            if winner > 0u && winner <= VISIBLE_CAP && drawn > 0.0 {
                let model = instances[visible_clusters[winner - 1u].instance];
                if (model.user & 0x3000u) != 0u && (model.user & 0x8800u) == 0u {
                    let ndc = (vec2<f32>(id.xy) + 0.5) * view.viewport.zw * vec2<f32>(2.0, -2.0) + vec2<f32>(-1.0, 1.0);
                    let ray = view.inv_view_proj * vec4<f32>(ndc, 1.0, 1.0);
                    let gap = length(ray.xyz / ray.w) * (1.0 / drawn - 1.0 / lost);
                    kind = select(2u, 1u, gap > 20.0);
                }
            }
            atomicStore(&check[4u + 2u * n], index | (kind << 30u));
            atomicStore(&check[5u + 2u * n], atomicLoad(&check[at + 1u]));
        }
    }
}
