// wind.wgsl: plants that sway. A vertex moves by whole steps of its mesh's own grid, before it is decoded, and all of
// it is whole numbers. So every rasteriser on every card gets the same bits, and no seam opens between two of them.
//
// A plant asks for the gust at its foot, see gusts.wgsl, so all of it goes the same way, and leans, swings and flutters by the
// phases it has of its own.
// Bit 14 marks the sampled canopy and bits 12 and 13 name the last
// vegetation ring. Ordinary plant parts use their word for a different purpose.
fn canopy_surface(instance: u32) -> bool {
    return (instances[instance].user & 0x7000u) == 0x7000u &&
        (instances[instance].flags & (INSTANCE_WHOLE | INSTANCE_PART)) == 0u;
}

/// Whether the vertices of a cluster move in this frame, or did in the last one.
fn sways(cluster: u32, instance: u32) -> bool {
    return !PLAIN_ONLY && max(view.detail.z, view.detail.w) > 0.0 && (canopy_surface(instance) ||
        ((instances[instance].flags & INSTANCE_SWAYS) != 0u && (headers[cluster].layout_bits & CLUSTER_SWAYS) != 0u));
}

/// What the wind does to a plant with a phase, 2047 for the most: its stem, its branches and its leaves.
fn wind_at(phase: u32, gust: i32, slow: bool, before: bool) -> vec3<i32> {
    let number = (phase & 63u) + select(0u, 64u, slow);
    var words = vec3<i32>(0);
    if before { words = view.wind_before.phases[number].xyz; } else { words = view.wind.phases[number].xyz; }
    let low = (words << vec3<u32>(16u)) >> vec3<u32>(16u);
    let high = words >> vec3<u32>(16u);
    // In a breeze it sways a little and slowly, and the stronger the gust the more it has of the quick swaying of a storm.
    return vec3<i32>(low.x * gust, high.x * (2047 - gust) + low.y * gust, high.y * (2047 - gust) + low.z * gust) >> vec3<u32>(11u);
}
/// The gust at the foot of a plant.
fn gust_of(instance: u32, before: bool) -> vec2<i32> {
    if canopy_surface(instance) { return vec2<i32>(0); }
    let foot = vec2<f32>(instances[instance].world[0].w, instances[instance].world[2].w);
    return gust_at(foot, (instances[instance].flags & INSTANCE_SLOW) != 0u, before);
}

/// Steps on the grid by which a vertex is off its place. `word` is its wind word: how much the stem, the branch and the
/// leaf carry it along, and the phases of its branch and its leaf. `sway` is the power of two that a full weight and the
/// strongest wind move it by.
fn sway_steps(word: u32, instance: u32, sway: u32, gust: vec2<i32>, before: bool) -> vec3<i32> {
    let flags = instances[instance].flags;
    let slow = (flags & INSTANCE_SLOW) != 0u;
    let phase = flags >> INSTANCE_PHASE_SHIFT;
    var stem = i32(word & 127u);
    let branch = i32((word >> 7u) & 127u);
    var leaf = i32((word >> 14u) & 63u) * 2;
    if slow && (instances[instance].user & 0x3000u) != 0u && (flags & (INSTANCE_WHOLE | INSTANCE_PART)) == 0u {
        // Transfer the lost flutter to coherent bending. Even at full
        // strength the stem and leaf weights still sum to at most 253.
        // A zero stem weight keeps the roots pinned.
        stem += (stem * 2) / 3;
        leaf = (leaf * gust.x + 3070) / 6141;
    }
    let on_branch = phase + (word >> 20u);
    let on_leaf = phase + (word >> 26u);
    let swings = wind_at(on_branch, gust.x, slow, before).y;
    let flutters = wind_at(on_leaf, gust.x, slow, before).z;
    // A quarter turn later on, so that nothing goes to and fro on one line.
    let across_branch = wind_at(on_branch + 16u, gust.x, slow, before).y;
    let up_leaf = wind_at(on_leaf + 16u, gust.x, slow, before).z;
    let along = stem * wind_at(phase, gust.x, slow, before).x + branch * swings + leaf * flutters;
    let across = (branch * across_branch + leaf * up_leaf) / 2;
    let up = (branch * across_branch + leaf * up_leaf) / 2;
    let way = way_at(flags >> INSTANCE_TURN_SHIFT, gust.y, before);
    let moved = vec3<i32>(along * way.x - across * way.y, up * 1023, along * way.y + across * way.x);
    // 127 * 2047 * 1023 is nearly 2^28.
    let less = 28u - min(sway, 27u);
    return (moved + vec3<i32>(1 << (less - 1u))) >> vec3<u32>(less);
}

/// Where the wind or its bones have a vertex in this frame, or had it in the last one, in the space of its mesh.
fn bent(cluster: u32, data: u32, vertex: u32, instance: u32, before: bool) -> vec3<f32> {
    if is_posed(cluster, instance) { return posed(cluster, data, vertex, instance, before); }
    let place = grid_place(cluster, data, vertex);
    if !sways(cluster, instance) { return on_grid(data, vec3<f32>(place)); }
    return swayed(cluster, data, vertex, place, instance, gust_of(instance, before), before);
}
/// `bent` for one of several vertices of the same plant, whose gust is known.
fn bent_by(cluster: u32, data: u32, vertex: u32, instance: u32, gust: vec2<i32>, before: bool) -> vec3<f32> {
    if is_posed(cluster, instance) { return posed(cluster, data, vertex, instance, before); }
    let place = grid_place(cluster, data, vertex);
    if !sways(cluster, instance) { return on_grid(data, vec3<f32>(place)); }
    return swayed(cluster, data, vertex, place, instance, gust, before);
}
fn swayed(cluster: u32, data: u32, vertex: u32, place: vec3<u32>, instance: u32, gust: vec2<i32>, before: bool) -> vec3<f32> {
    if canopy_surface(instance) {
        // A tile has many roots. Sample the same large-tree wind field at
        // the world vertex so adjacent tiles agree, including the previous
        // frame used by the motion pass. No extra per-leaf data is needed.
        let p = on_grid(data, vec3<f32>(place));
        let air = gust_at(p.xz, true, before);
        let crown = vec2<i32>(floor(p.xz / 6.0));
        let phase = (u32(crown.x) * 23u + u32(crown.y) * 37u) & 63u;
        let bend = wind_at(phase, air.x, true, before);
        let way = vec2<f32>(way_at(0u, air.y, before)) / 1023.0;
        // Wind bends a crown down as well as along the travelling front.
        // Keep the independent branch motion smaller than the shared lean.
        let lean = 2.1 * f32(bend.x) / 2047.0;
        let along = lean + 0.34 * f32(bend.y) / 2047.0;
        let across = f32(wind_at(phase + 16u, air.x, true, before).y) * (0.22 / 2047.0);
        let drop = lean * lean / 28.0;
        return p + vec3<f32>(along * way.x - across * way.y, across - drop, along * way.y + across * way.x);
    }
    let sway = (headers[cluster].layout_bits >> SWAY_SHIFT) & 31u;
    return on_grid(data, vec3<f32>(vec3<i32>(place) + sway_steps(wind_word(cluster, data, vertex), instance, sway, gust, before)));
}
/// The wind word of a vertex, which is the last word it has.
fn wind_word(cluster: u32, data: u32, vertex: u32) -> u32 {
    return geometry_heap[attributes_at(cluster, data) + (vertex + 1u) * attribute_words(cluster) - 1u];
}

/// The same wind for what has no mesh, like blades of grass: how far it is carried off, along the axes of the world.
/// `stem` and `leaf` are how far the strongest wind leans it over and makes it flutter, in the unit the answer has.
fn carried(place: vec2<f32>, phase: u32, stem: f32, leaf: f32, before: bool) -> vec3<f32> {
    let gust = gust_at(place, false, before);
    let now = wind_at(phase, gust.x, false, before);
    let along = (stem * f32(now.x) + leaf * f32(now.z)) / 2047.0;
    let across = leaf * f32(wind_at(phase + 16u, gust.x, false, before).z) / 4094.0;
    let way = vec2<f32>(way_at(0u, gust.y, before)) / 1023.0;
    return vec3<f32>(along * way.x - across * way.y, across, along * way.y + across * way.x);
}
