// expand.wgsl: from visible clusters to pairs of a cluster and a page it touches. Goes after common.wgsl,
// geometry.wgsl, views.wgsl and store.wgsl.
@group(2) @binding(2) var<storage, read> counters: array<u32, 64>;

/// Texels a cluster may reach past a page. The fragments there are thrown away, which costs less than cutting
/// the triangles. Clusters that reach further are cut.
const GUARD = 128.0;

/// Whether the cluster stands in for a finer one that isn't in memory yet.
fn is_rough(c: GpuClusterHeader, instance: u32, view: u32) -> bool {
    if c.child_page == NONE || page_slots[c.child_page] != NONE { return false; }
    let error = c.self_error * instances[instance].max_scale * page_views[view].lod_scale;
    if page_views[view].kind == 0u { return error > 1.0; }
    let away = length(to_world(instances[instance].world, c.lod_sphere.xyz) - page_views[view].origin);
    return error > max(away - c.lod_sphere.w * instances[instance].max_scale, page_views[view].near);
}
fn bin_of(foot: Footprint, scale: f32, place: vec2<u32>, masked: u32) -> u32 {
    let start = vec2<f32>(place * PAGE);
    let far = foot.beside || any(foot.lo * scale < start - GUARD) || any(foot.hi * scale > start + f32(PAGE) + GUARD);
    return masked + select(0u, 2u, far);
}

// FXC can't write to a place in a vector or an array that is only known at run time, in a loop.
fn one_in(bin: u32) -> vec4<u32> { return vec4<u32>(vec4<u32>(bin) == vec4<u32>(0u, 1u, 2u, 3u)); }
fn take_pairs(bin: u32, count: u32) -> u32 {
    if count == 0u { return 0u; }
    return atomicAdd(&state[S_PAIRS + bin], count);
}

@compute @workgroup_size(64)
fn cs_expand(@builtin(workgroup_id) group: vec3<u32>, @builtin(local_invocation_index) local: u32) {
    let at = number(group, local);
    if at >= min(counters[C_VISIBLE], VISIBLE_CAP) { return; }
    let item = visible_clusters[at];
    let view = item.instance >> VIEW_SHIFT;
    let instance = item.instance & ((1u << VIEW_SHIFT) - 1u);
    let c = headers[item.cluster];
    let world = instances[instance].world;
    // The finer shape that is missing may reach into a page this one doesn't touch, and that page has to wait too.
    let rough = is_rough(c, instance, view);
    let more = select(0.0, c.self_error * instances[instance].max_scale, rough);
    let foot = footprint(view, to_world(world, c.cull_center), to_world_extent(world, c.half_extent) + more);
    var found = all_of(view);
    if !foot.beside { found = touched(view, foot.lo, foot.hi); }
    if !found.any { return; }
    let local_light = page_views[view].kind != 0u;
    let whole = page_views[view].base + WHOLE;
    let has_whole = local_light && is_drawn(whole);
    let whole_scale = 1.0 / f32(page_views[view].side);
    let is_masked = ((c.layout_bits >> 8u) & 1u) != 0u || (instances[instance].flags & INSTANCE_FORCE_MASKED) != 0u;
    let masked = select(BIN_OPAQUE, BIN_MASKED, is_masked);
    var next = vec4<u32>(0u);
    // Counts, takes its places, and then fills them.
    for (var round = 0u; round < 2u; round++) {
        if has_whole {
            let bin = bin_of(foot, whole_scale, vec2<u32>(0u), masked);
            if round == 1u { put_pair(bin, next[bin], at, whole, rough); }
            next += one_in(bin);
        }
        for (var row = found.lo.y; row <= found.hi.y; row++) {
            for (var column = found.lo.x; column <= found.hi.x; column++) {
                let page = page_at(view, vec2<u32>(column, row));
                if !is_drawn(page) { continue; }
                let bin = bin_of(foot, 1.0, vec2<u32>(column, row), masked);
                if round == 1u { put_pair(bin, next[bin], at, page, rough); }
                next += one_in(bin);
            }
        }
        if round == 0u {
            next = vec4<u32>(take_pairs(0u, next.x), take_pairs(1u, next.y), take_pairs(2u, next.z), take_pairs(3u, next.w));
        }
    }
}
fn put_pair(bin: u32, at: u32, visible: u32, page: u32, rough: bool) {
    let slot = pages[page] - 1u;
    if at < pairs_cap(bin) { pairs[pairs_from(bin) + at] = visible | (slot << 19u); }
    if rough { atomicOr(&state[S_ROUGH + slot / 32u], 1u << (slot % 32u)); }
}
