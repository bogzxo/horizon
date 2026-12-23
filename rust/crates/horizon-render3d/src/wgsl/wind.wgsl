// wind.wgsl: plants that sway. A vertex moves by whole steps of its mesh's own grid, before it is decoded, and all of
// it is whole numbers. So every rasteriser on every card gets the same bits, and no seam opens between two of them.
/// Whether the vertices of a cluster move in this frame, or did in the last one.
fn sways(cluster: u32, instance: u32) -> bool {
    return max(view.detail.z, view.detail.w) > 0.0 && (instances[instance].flags & INSTANCE_SWAYS) != 0u
        && (headers[cluster].layout_bits & CLUSTER_SWAYS) != 0u;
}

fn wind_at(phase: u32, before: bool) -> vec4<i32> {
    if before { return view.wind_before[phase & 63u]; }
    return view.wind[phase & 63u];
}

/// Steps on the grid by which a vertex is off its place. `word` is its wind word: how much the stem, the branch and the
/// leaf carry it along, and the phases of its branch and its leaf. `sway` is the power of two that a full weight and the
/// strongest wind move it by.
fn sway_steps(word: u32, flags: u32, sway: u32, before: bool) -> vec3<i32> {
    let phase = flags >> INSTANCE_PHASE_SHIFT;
    let stem = i32(word & 127u);
    let branch = i32((word >> 7u) & 127u);
    let leaf = i32((word >> 14u) & 63u) * 2;
    let on_branch = phase + (word >> 20u);
    let on_leaf = phase + (word >> 26u);
    let swings = wind_at(on_branch, before).y;
    let flutters = wind_at(on_leaf, before).z;
    // A quarter turn later on, so that nothing goes to and fro on one line.
    let across_branch = wind_at(on_branch + 16u, before).y;
    let up_leaf = wind_at(on_leaf + 16u, before).z;
    let along = stem * wind_at(phase, before).x + branch * swings + leaf * flutters;
    let across = (branch * across_branch + leaf * up_leaf) / 2;
    let up = (branch * across_branch + leaf * up_leaf) / 2;
    // The way of the wind as the instance sees it: cosine and sine, 1023 for 1.
    let turned = wind_at(flags >> INSTANCE_TURN_SHIFT, before).w;
    let way = vec2<i32>((turned << 16u) >> 16u, turned >> 16u);
    let moved = vec3<i32>(along * way.x - across * way.y, up * 1023, along * way.y + across * way.x);
    // 127 * 2047 * 1023 is nearly 2^28.
    let less = 28u - min(sway, 27u);
    return (moved + vec3<i32>(1 << (less - 1u))) >> vec3<u32>(less);
}

/// Where the wind or its bones have a vertex in this frame, or had it in the last one, in the space of its mesh.
fn bent(cluster: u32, data: u32, vertex: u32, instance: u32, before: bool) -> vec3<f32> {
    if is_posed(cluster, instance) { return posed(cluster, data, vertex, instance, before); }
    let place = grid_place(data, vertex);
    if !sways(cluster, instance) { return on_grid(data, vec3<f32>(place)); }
    let bits = headers[cluster].layout_bits;
    // The last word a vertex has.
    let word = geometry_heap[data + PREFIX_WORDS + vertex_count(cluster) * 2u + (vertex + 1u) * attribute_words(cluster) - 1u];
    return on_grid(data, vec3<f32>(vec3<i32>(place) + sway_steps(word, instances[instance].flags, (bits >> SWAY_SHIFT) & 31u, before)));
}

/// The same wind for what has no mesh, like blades of grass: how far it is carried off, along the axes of the world.
/// `stem` and `leaf` are how far the strongest wind leans it over and makes it flutter, in the unit the answer has.
fn carried(phase: u32, stem: f32, leaf: f32, before: bool) -> vec3<f32> {
    let now = wind_at(phase, before);
    let later = wind_at(phase + 16u, before);
    let along = (stem * f32(now.x) + leaf * f32(now.z)) / 2047.0;
    let across = leaf * f32(later.z) / 4094.0;
    let turned = wind_at(0u, before).w;
    let way = vec2<f32>(f32((turned << 16u) >> 16u), f32(turned >> 16u)) / 1023.0;
    return vec3<f32>(along * way.x - across * way.y, across, along * way.y + across * way.x);
}
/// The phase of the gusts at a place, which `phase` of wind.rs gives the plants, without what tells neighbours apart.
fn gust_phase(place: vec2<f32>) -> u32 { return u32(fract((place.x * 0.8 + place.y * 0.6) / 40.0) * 64.0) & 63u; }
