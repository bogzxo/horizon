// mask.wgsl: each cluster owns its mask. Only the dispatch words
// need atomic access, and only while building the optional packed list.
@group(0) @binding(0) var<uniform> view: GpuView;
struct MaskParams { bin: u32, second_pass: u32, phase: u32, epoch: u32 }
@group(0) @binding(1) var<uniform> raster: MaskParams;
@group(1) @binding(5) var<storage, read_write> raster_list: array<u32>;
@group(1) @binding(6) var<storage, read> counters: array<u32, 64>;
@group(2) @binding(0) var<storage, read_write> dispatch: array<atomic<u32>, 8>;

const TRIAL_GROVE_COMPACT = 0u;
const TRIAL_BRICK_LIMIT = 0u;
var<workgroup> half_mask: atomic<u32>;

var<workgroup> first_brick: u32;

// Reserve one row for each 128 triangle clusters and 2048 bricks.
// Words 3 and 4 remain the two counts copied to the list header.
// The separate brick draw uses its own indirect grid at words 5..7.
fn rows_for(first: u32, count: u32, row: u32) {
    let grid = select(0u, 5u, TRIAL_SPLAT_DRAW != 0u && row == 2048u);
    if first == 0u {
        atomicStore(&dispatch[grid], 128u);
        atomicStore(&dispatch[grid + 2u], 1u);
    }
    if (first + row - 1u) / row < (first + count + row - 1u) / row {
        atomicAdd(&dispatch[grid + 1u], 1u);
    }
}

// Same indirect grid as the software raster. One lane decides for four
// or eight raster lanes. Empty groups skip the cell and pixel loops.
@compute @workgroup_size(32)
fn cs_brick_mask(@builtin(workgroup_id) group: vec3<u32>, @builtin(local_invocation_index) local: u32) {
    let second = raster.second_pass == 1u;
    let latched = counters[C_RASTER_P1 + BIN_SOFTWARE];
    let entry = select(0u, latched, second) + group.y * 128u + group.x;
    let end = select(latched, counters[C_RASTER + BIN_SOFTWARE], second);
    let compact = TRIAL_GROVE_COMPACT != 0u && (view.flags & VIEW_BRICK_PACK) != 0u;
    if local == 0u { atomicStore(&half_mask, 0u); }
    workgroupBarrier();
    var visible = NONE;
    if entry < end {
        let at = raster_list[BIN_SOFTWARE * VISIBLE_CAP + entry];
        let item = visible_clusters[at];
        if has_bricks(item.cluster) {
            visible = at;
            let flags = instances[item.instance].flags;
            let ring = (instances[item.instance].user >> 12u) & 3u;
            let plant = ring != 0u && (flags & (INSTANCE_WHOLE | INSTANCE_PART)) == 0u;
            var possible = 0xffffffffu;
            if compact {
                let bricks = min(16u, triangle_count(item.cluster) / BRICK_TRIANGLES);
                let valid = select((1u << ((2u * bricks) & 31u)) - 1u, 0xffffffffu, bricks == 16u);
                possible = raster_list[BRICK_MASKS + at] & valid;
            }
            // Normal compact masks have paired bits. The winner-only
            // trial writes odd bits alone and skips the late depth test.
            let winners_only = TRIAL_BRICK_LIMIT != 0u && (possible & 0x55555555u) == 0u;
            if winners_only { possible |= possible >> 1u; }
            if compact && (winners_only || !second || (view.flags & VIEW_BRICK_DEPTH) == 0u) {
                if local == 0u { atomicStore(&half_mask, possible); }
            } else if (view.flags & VIEW_BRICK_EARLY) != 0u {
                // Sixteen lanes cover the cluster. Keep both halves when
                // any projected sample could be closer than current depth.
                if local < 16u && (possible & (3u << (local * 2u))) != 0u && (ring != 2u || !plant || !hidden_cells(item, local)) {
                    atomicOr(&half_mask, 3u << (local * 2u));
                }
            } else if (possible & (1u << local)) != 0u && (!plant || !hidden_cells(item, local)) {
                atomicOr(&half_mask, 1u << local);
            }
        }
    }
    workgroupBarrier();
    storageBarrier();
    if compact {
        let header = arrayLength(&raster_list) - VISIBLE_CAP - 4u;
        let keep = atomicLoad(&half_mask);
        let live = (keep | (keep >> 1u)) & 0x55555555u;
        if local == 0u && entry < end {
            if visible == NONE {
                let slot = atomicAdd(&dispatch[3], 1u);
                raster_list[header + 4u + slot] = raster_list[BIN_SOFTWARE * VISIBLE_CAP + entry];
                rows_for(slot, 1u, 128u);
            } else {
                raster_list[BRICK_MASKS + visible] = keep;
                if live != 0u {
                    let count = countOneBits(live);
                    first_brick = atomicAdd(&dispatch[4], count);
                    rows_for(first_brick, count, 2048u);
                }
            }
        }
        let base = workgroupUniformLoad(&first_brick);
        let bit = 1u << local;
        if (live & bit) != 0u {
            let slot = base + countOneBits(live & (bit - 1u));
            let halves = (keep >> local) & 3u;
            raster_list[header - 16u * VISIBLE_CAP + slot] = (visible << 6u) | (local << 1u) | halves;
        }
        return;
    }
    if local == 0u && visible != NONE {
        var keep = atomicLoad(&half_mask);
        if (view.flags & VIEW_BRICK_RETRY) != 0u { keep &= raster_list[BRICK_MASKS + visible]; }
        raster_list[BRICK_MASKS + visible] = keep;
    }
    if local == 0u && (view.flags & VIEW_BRICK_PACK) != 0u && entry < counters[C_RASTER + BIN_SOFTWARE] {
        // Triangles have no mask. Copy their ID too, without changing
        // the original bin or the visible slots referenced by pixels.
        if visible != NONE && raster_list[BRICK_MASKS + visible] == 0u { return; }
        let head = arrayLength(&raster_list) - VISIBLE_CAP;
        let slot = atomicAdd(&dispatch[3], 1u);
        raster_list[head + slot] = raster_list[BIN_SOFTWARE * VISIBLE_CAP + entry];
        if slot == 0u {
            atomicStore(&dispatch[0], 128u);
            atomicStore(&dispatch[2], 1u);
        }
        if (slot & 127u) == 0u { atomicMax(&dispatch[1], slot / 128u + 1u); }
    }
}
