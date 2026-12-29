// mask.wgsl: each cluster owns its mask. Only the four dispatch words
// need atomic access, and only while building the optional packed list.
@group(0) @binding(0) var<uniform> view: GpuView;
@group(1) @binding(5) var<storage, read_write> raster_list: array<u32>;
@group(1) @binding(6) var<storage, read> counters: array<u32, 64>;
@group(2) @binding(0) var<storage, read_write> dispatch: array<atomic<u32>, 4>;

var<workgroup> half_mask: atomic<u32>;

// Same indirect grid as the software raster. One lane decides for four
// or eight raster lanes. Empty groups skip the cell and pixel loops.
@compute @workgroup_size(32)
fn cs_brick_mask(@builtin(workgroup_id) group: vec3<u32>, @builtin(local_invocation_index) local: u32) {
    let entry = counters[C_RASTER_P1 + BIN_SOFTWARE] + group.y * 128u + group.x;
    if local == 0u { atomicStore(&half_mask, 0u); }
    workgroupBarrier();
    var visible = NONE;
    if entry < counters[C_RASTER + BIN_SOFTWARE] {
        let at = raster_list[BIN_SOFTWARE * VISIBLE_CAP + entry];
        let item = visible_clusters[at];
        if has_bricks(item.cluster) {
            visible = at;
            let flags = instances[item.instance].flags;
            let ring = (instances[item.instance].user >> 12u) & 3u;
            let plant = ring != 0u && (flags & (INSTANCE_WHOLE | INSTANCE_PART)) == 0u;
            if (view.flags & VIEW_BRICK_EARLY) != 0u {
                // Sixteen lanes cover the cluster. Keep both halves when
                // any projected sample could be closer than current depth.
                if local < 16u && (ring != 2u || !plant || !hidden_cells(item, local)) {
                    atomicOr(&half_mask, 3u << (local * 2u));
                }
            } else if !plant || !hidden_cells(item, local) {
                atomicOr(&half_mask, 1u << local);
            }
        }
    }
    workgroupBarrier();
    storageBarrier();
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
