// mask.wgsl: each cluster owns its mask. Only the four dispatch words
// need atomic access, and only while building the optional packed list.
@group(0) @binding(0) var<uniform> view: GpuView;
@group(1) @binding(5) var<storage, read_write> raster_list: array<u32>;
@group(1) @binding(6) var<storage, read> counters: array<u32, 64>;
@group(2) @binding(0) var<storage, read_write> dispatch: array<atomic<u32>, 4>;

// The pyramid already contains the minimum of every full 2 by 2 tile.
// Only the edge tiles can include pixels outside the rectangle. Check
// those against native depth when the pyramid alone cannot reject them.
fn behind_leaves(lo: vec2<u32>, hi: vec2<u32>, depth: f32) -> bool {
    let first = lo >> vec2<u32>(1u);
    let last = hi >> vec2<u32>(1u);
    if any(last - first >= vec2<u32>(8u)) { return false; }
    for (var i = 0u; i < 8u; i++) {
        let y = first.y + i;
        if y > last.y { break; }
        for (var k = 0u; k < 8u; k++) {
            let x = first.x + k;
            if x > last.x { break; }
            let tile = vec2<u32>(x, y);
            if textureLoad(brick_hzb, tile, 0).x > depth { continue; }
            let low = max(lo, tile * 2u);
            let high = min(hi, tile * 2u + 1u);
            if all(high > low) { return false; }
            if textureLoad(plant_depth, low, 0) <= depth || textureLoad(plant_depth, high, 0) <= depth {
                return false;
            }
        }
    }
    return true;
}

// Test two layers or the full brick. Even a completely displaced
// partial cell stays within half a step of its original centre.
fn hidden_cells(item: GpuVisibleCluster, half_index: u32) -> bool {
    let whole = (view.flags & VIEW_BRICK_EARLY) != 0u;
    let brick = select(half_index >> 1u, half_index, whole);
    if (brick + 1u) * BRICK_TRIANGLES > triangle_count(item.cluster) { return true; }
    let data = cluster_data(item.cluster);
    let lattice = lattice_of(item.cluster, data);
    let words = lattice + 4u + brick * BRICK_WORDS;
    let lower = geometry_heap[words + select(half_index & 1u, 0u, whole)];
    var upper = 0u;
    if whole { upper = geometry_heap[words + 1u]; }
    let bits = lower | upper;
    if bits == 0u { return true; }
    let rows = (bits | (bits >> 16u)) & 65535u;
    let pairs = rows | (rows >> 8u);
    let columns = (pairs | (pairs >> 4u)) & 15u;
    let start_z = select(firstTrailingBit(lower) >> 4u, 2u + (firstTrailingBit(upper) >> 4u), lower == 0u);
    let end_z = select(firstLeadingBit(lower) >> 4u, 2u + (firstLeadingBit(upper) >> 4u), upper != 0u);
    let low = vec3<f32>(vec3<u32>(firstTrailingBit(columns), firstTrailingBit(rows) >> 2u, start_z));
    let high = vec3<f32>(vec3<u32>(firstLeadingBit(columns), firstLeadingBit(rows) >> 2u, end_z));
    let extent = (high - low + 1.0) * 0.5;
    let packed = geometry_heap[words + 2u];
    let place = vec3<f32>(vec3<u32>(packed, packed >> 11u, packed >> 22u) & vec3<u32>(2047u, 2047u, 1023u)) * 4.0;
    var start = heap_vec4(lattice);
    if sways(item.cluster, item.instance) {
        let word = wind_word(item.cluster, data, brick << 2u);
        let steps = sway_steps(word, item.instance, (headers[item.cluster].layout_bits >> SWAY_SHIFT) & 31u, gust_of(item.instance, false), false);
        start = vec4<f32>(start.xyz + vec3<f32>(steps) * heap_vec4(data).w, start.w);
    }
    let origin = place + vec3<f32>(0.0, 0.0, f32(select(half_index & 1u, 0u, whole)) * 2.0);
    let world = instances[item.instance].world;
    let p = start.xyz + (origin + low + extent) * start.w;
    let center = view.view_proj * vec4<f32>(to_world(world, p) - view.camera_pos, 1.0);
    let dx = (view.view_proj * vec4<f32>(world[0].x, world[1].x, world[2].x, 0.0)) * start.w;
    let dy = (view.view_proj * vec4<f32>(world[0].y, world[1].y, world[2].y, 0.0)) * start.w;
    let dz = (view.view_proj * vec4<f32>(world[0].z, world[1].z, world[2].z, 0.0)) * start.w;
    let bound = extent.x * abs(dx) + extent.y * abs(dy) + extent.z * abs(dz);
    let rounding = 1.0e-6 * (length(view.camera_pos) + abs(center.w) + 1.0);
    let near = center.w - bound.w - rounding;
    if near <= view.near { return false; }
    let ndc = center.xy / center.w;
    let scale = 0.5 * view.viewport.xy;
    let at = (ndc * vec2<f32>(1.0, -1.0) + 1.0) * scale;
    let sx = abs(dx.xy - ndc * dx.w);
    let sy = abs(dy.xy - ndc * dy.w);
    let sz = abs(dz.xy - ndc * dz.w);
    let span = extent.x * sx + extent.y * sy + extent.z * sz;
    // The raster widens oblique splats at the start of each row. Bound
    // that derivative even if the first cell in a row is empty.
    let up = vec3<f32>(view.view_proj[0].y, view.view_proj[1].y, view.view_proj[2].y);
    let half_cell = 0.5 * CELL_GROWTH * start.w * instances[item.instance].max_scale * length(up) * scale.y;
    let closest = center.w - 4.0 * (abs(dx.w) + abs(dy.w) + abs(dz.w));
    if closest <= view.near { return false; }
    let change = 4.0 * (sx + sy + sz) / closest;
    let derivative = max(sx, max(sy, sz)) + change * max(abs(dx.w), max(abs(dy.w), abs(dz.w)));
    let radius = max(vec2<f32>(half_cell), derivative * (0.5125 * scale));
    // A stochastic leaf smaller than a pixel can write the sample
    // containing its centre even when its square misses that sample.
    let padding = max(radius / near, vec2<f32>(0.5));
    let reach = (span + rounding * (2.0 + abs(ndc))) * scale / near + padding + 0.03125;
    let limit = view.viewport.xy - 1.0;
    let lo = vec2<u32>(clamp(ceil(at - reach - 0.5), vec2<f32>(0.0), limit));
    let hi = vec2<u32>(clamp(floor(at + reach - 0.5), vec2<f32>(0.0), limit));
    return behind_leaves(lo, hi, (center.z + bound.z) * 1.00001 / near);
}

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
