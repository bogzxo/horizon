// brick.wgsl: draws clusters of bricks, whose data geometry.wgsl describes. Goes after software.wgsl.
/// Cells are about as large as a pixel. Where a finer level isn't in memory yet they are larger, up to twice this.
const MOST_CELL_PX = 8.0;
const TRIAL_BRICK_COVER = 1u;

// The same local leaf must make the same choice after the camera moves,
// the wind turns or a streaming cell is reloaded. Neither a visible slot
// nor a frame number is a stable seed.
fn leaf_sample(origin: u32, cell: u32, seed: u32) -> f32 {
    var h = origin ^ (cell * 0x9e3779b9u) ^ seed;
    h = (h ^ (h >> 16u)) * 0x7feb352du;
    h = (h ^ (h >> 15u)) * 0x846ca68bu;
    return f32(h >> 8u) * (1.0 / 16777216.0);
}

/// The pixels of a level, from those the next coarser one has taken to those it has itself taken from the finer one.
fn own_pixels(cluster: u32, instance: u32) -> vec2<f32> {
    if fade() <= 0.0 { return vec2<f32>(0.0, 1.0); }
    let finer = headers[cluster].child_page;
    let alone = !gives_way(headers[cluster].layout_bits) || finer == NONE || page_slots[finer] == NONE;
    let each = too_much(headers[cluster].lod_sphere, instance);
    let errors = errors_of(headers[cluster]);
    return vec2<f32>(taken_over(each, errors.x), select(taken_over(each, errors.y), 1.0, alone));
}

fn takes(own: vec2<f32>, pixel: vec2<i32>) -> bool {
    let turn = turn_of(pixel);
    return turn >= own.x && turn < own.y;
}

// When the view nearly follows a lattice axis, small leaf fragments in
// successive layers can land in precisely the same columns. Spread their
// centres inside the unoccupied part of each cell. Use local coordinates
// only, so the pattern persists through wind, streaming and camera motion.
fn crown_offset(place: u32, cell: u32) -> vec3<f32> {
    var h = (place ^ (cell * 0x9e3779b9u)) * 0x85ebca6bu;
    h = (h ^ (h >> 16u)) * 0xc2b2ae35u;
    h ^= h >> 13u;
    let parts = vec3<u32>(h, h >> 10u, h >> 20u) & vec3<u32>(1023u);
    return vec3<f32>(parts) / 1023.0 - 0.5;
}

// Only the diagnostic plot reads this value. An entry owns up to
// sixteen bricks, each with 64 positions.
var<private> cell_id: u32;
var<private> tested_pixels: u32;

// Use the identical clipping, leaf disc, timber and fade tests in both paths.
fn splat_pixel(pixel: vec2<i32>, at: vec2<f32>, reach: vec2<f32>, timber: bool, partial: bool,
               all_pixels: bool, own: vec2<f32>, depth: u32, payload: u32) {
    if COUNT_BRICK_TESTS { tested_pixels++; }
    if timber && reach.x > 1.0 {
        let d = (vec2<f32>(pixel) + 0.5 - at) / reach;
        if dot(d, d) > 1.24 { return; }
    }
    if partial && reach.x > 0.75 {
        let delta = vec2<f32>(pixel) + 0.5 - at;
        if dot(delta, delta) > reach.x * reach.x { return; }
    }
    if all_pixels || takes(own, pixel) { plot(vec2<u32>(pixel), depth, payload); }
}

/// 8 invocations a brick, each with 8 of its cells.
fn draw_bricks(visible: u32, item: GpuVisibleCluster, local: u32) {
    let brick = local >> 3u;
    if (brick + 1u) * BRICK_TRIANGLES > triangle_count(item.cluster) { return; }
    let data = cluster_data(item.cluster);
    let lattice = lattice_of(item.cluster, data);
    let words = lattice + 4u + brick * BRICK_WORDS;
    let layer = local & 7u;
    let cells = (geometry_heap[words + (layer >> 2u)] >> ((layer & 3u) * 8u)) & 255u;
    if cells == 0u { return; }
    var start = heap_vec4(lattice);
    // The wind moves a brick as a whole, so its cells stay on a grid. All four vertices of a brick have the same wind word.
    if sways(item.cluster, item.instance) {
        let word = wind_word(item.cluster, data, brick << 2u);
        let steps = sway_steps(word, item.instance, (headers[item.cluster].layout_bits >> SWAY_SHIFT) & 31u, gust_of(item.instance, false), false);
        start = vec4<f32>(start.xyz + vec3<f32>(steps) * heap_vec4(data).w, start.w);
    }
    let packed = geometry_heap[words + 2u];
    let place = vec3<f32>(vec3<u32>(packed, packed >> 11u, packed >> 22u) & vec3<u32>(2047u, 2047u, 1023u)) * 4.0;

    // The camera's way to the brick, in the mesh's own space.
    let world = instances[item.instance].world;
    let middle = to_world(world, start.xyz + (place + 2.0) * start.w) - view.camera_pos;
    let along = -vec3<f32>(view.view_proj[0].z, view.view_proj[1].z, view.view_proj[2].z);
    let sight = select(middle, along, (view.flags & VIEW_ORTHO) != 0u);
    let seen = world[0].xyz * sight.x + world[1].xyz * sight.y + world[2].xyz * sight.z;
    // The card that faces the camera most.
    let size = abs(seen);
    var axis = select(1u, 0u, size.x >= size.y);
    axis = select(2u, axis, max(size.x, size.y) >= size.z);
    let payload = ((visible + 1u) << 7u) | (brick * BRICK_TRIANGLES + axis * 2u + u32(seen[axis] > 0.0));

    let up = vec3<f32>(view.view_proj[0].y, view.view_proj[1].y, view.view_proj[2].y);
    let half_cell = 0.25 * CELL_GROWTH * start.w * instances[item.instance].max_scale * length(up) * view.viewport.y;
    // Of these cells the first two of each row are in one octant of the brick and the others in the next.
    let sides = geometry_heap[words + 4u] >> (((layer & 1u) << 3u) | ((layer >> 2u) << 4u));
    let reaches = half_cell * (vec2<f32>(vec2<u32>(sides, sides >> 4u) & vec2<u32>(15u)) + 1.0) / 16.0;
    let last = vec2<i32>(view.viewport.xy) - 1;
    var own = own_pixels(item.cluster, item.instance);
    let transition = cell_transition(item.instance);
    if transition > 0.0 { own.x = max(own.x, transition); }
    if transition < 0.0 { own.y = min(own.y, -transition); }
    if own.x >= own.y { return; }
    // `turn_of` is never below 0 and never 1.
    let all_pixels = own.x <= 0.0 && own.y >= 1.0;
    // The middle of the first cell on the screen, and the steps to the next one along each axis of the lattice. The cells of a
    // brick lie on a grid, and the projection keeps that until the division.
    let first = view.view_proj * vec4<f32>(to_world(world, start.xyz + (place + vec3<f32>(vec3<u32>(0u, (layer & 1u) << 1u, layer >> 1u)) + 0.5) * start.w)
        - view.camera_pos, 1.0);
    let step_x = (view.view_proj * vec4<f32>(world[0].x, world[1].x, world[2].x, 0.0)) * start.w;
    let step_y = (view.view_proj * vec4<f32>(world[0].y, world[1].y, world[2].y, 0.0)) * start.w;
    let step_z = (view.view_proj * vec4<f32>(world[0].z, world[1].z, world[2].z, 0.0)) * start.w;
    let plant = (instances[item.instance].user >> 12u) & 3u;
    let crown = (plant == 1u || plant == 2u) && (instances[item.instance].flags & (INSTANCE_WHOLE | INSTANCE_PART)) == 0u;
    // Away from the optical axis the centres spread horizontally or
    // vertically as their depth changes. Project the three lattice steps
    // through the perspective divide once per row. Grow only the axis
    // where adjacent full cells would otherwise leave a gap. Partial
    // cells keep the same share of that footprint.
    var stretch = vec2<f32>(1.0);
    if crown && first.w > 0.0 && (view.flags & VIEW_ORTHO) == 0u {
        let ndc = first.xy / first.w;
        let dx = abs(step_x.xy - ndc * step_x.w);
        let dy = abs(step_y.xy - ndc * step_y.w);
        let dz = abs(step_z.xy - ndc * step_z.w);
        let span = max(dx, max(dy, dz)) * (0.25 * view.viewport.xy);
        stretch = max(stretch, span * (1.025 / max(half_cell, 1.0e-6)));
    }
    // Bark and leaves may share a cluster. The four representative
    // samples belong to this brick, unlike the cluster's masked flag.
    var timber = false;
    if crown && TRIAL_BRICK_COVER != 0u {
        let slots = geometry_heap[words + 3u] >> 16u;
        let base = instances[item.instance].material_base;
        let slot = base + (slots & 15u);
        if slot < 2048u && slots == (slots & 15u) * 0x1111u {
            let material = cutouts[slot];
            timber = (material.shader_class & 15u) == 0u && material.cutoff <= 0.0;
        }
    }
    let measured = TRIAL_BRICK_COVER != 0u && crown && !timber;
    let seed = bitcast<u32>(world[0].w) ^ (bitcast<u32>(world[2].w) * 0x85ebca6bu);
    // Eight adjacent cells share a lower bound on clip.w. When every
    // occupied octant is a subpixel leaf without displacement, reject
    // samples by their projected area before computing a screen position.
    let min_w = first.w + min(3.0 * step_x.w, 0.0) + min(step_y.w, 0.0);
    let tiny = TRIAL_BRICK_ROWS != 0u && measured && all(reaches < vec2<f32>(half_cell)) && half_cell < 0.549 * min_w;
    var remaining = cells;
    while remaining != 0u {
        let bit = firstTrailingBit(remaining);
        remaining &= remaining - 1u;
        cell_id = (visible << 10u) | (local << 3u) | bit;
        let radius = select(reaches.x, reaches.y, (bit & 2u) != 0u);
        if tiny {
            if COUNT_BRICK_TESTS { tested_pixels++; }
            let point = first + step_x * f32(bit & 3u) + step_y * f32(bit >> 2u);
            let radius_px = (1.0 / CELL_GROWTH) * (radius / point.w);
            if leaf_sample(packed, layer * 8u + bit, seed) >= 4.0 * radius_px * radius_px { continue; }
            if point.z <= 0.0 || point.z >= point.w { continue; }
            let center_px = (point.xy / point.w * vec2<f32>(0.5, -0.5) + 0.5) * view.viewport.xy;
            if all(center_px >= vec2<f32>(0.0)) && all(center_px < view.viewport.xy) {
                let pixel = vec2<u32>(center_px);
                if all_pixels || takes(own, vec2<i32>(pixel)) { plot(pixel, bitcast<u32>(point.z / point.w), payload); }
            }
            continue;
        }
        var clip = first + step_x * f32(bit & 3u) + step_y * f32(bit >> 2u);
        if crown && radius < half_cell && half_cell > 0.55 * clip.w {
            let amount = smoothstep(0.55, 1.15, half_cell / max(clip.w, 1.0e-6));
            let offset = crown_offset(packed, layer * 8u + bit) * ((1.0 - radius / half_cell) * amount);
            clip += step_x * offset.x + step_y * offset.y + step_z * offset.z;
        }
        if clip.w <= 0.0 || clip.z >= clip.w || clip.z <= 0.0 { continue; }
        let at = (clip.xy / clip.w * vec2<f32>(0.5, -0.5) + 0.5) * view.viewport.xy;
        // Full octants can contain solid branches. Keep them joined.
        // Foliage instead uses its own stored width without lattice growth.
        let partial = measured && radius < half_cell;
        let width = select(stretch, vec2<f32>(1.0 / CELL_GROWTH), partial);
        // Full, overlapping sections keep a trunk continuous across
        // rows. Never sample just a fraction of a solid cross section.
        let extent = select(radius, half_cell, timber);
        let reach = min(width * (extent / clip.w), vec2<f32>(MOST_CELL_PX));
        // Far off the screen the numbers would not fit an i32. Asked this way round, what is no number stays out too.
        if !(all(at >= vec2<f32>(-MOST_CELL_PX)) && all(at <= view.viewport.xy + MOST_CELL_PX)) { continue; }
        if partial && reach.x < 0.5 {
            if COUNT_BRICK_TESTS { tested_pixels++; }
            if leaf_sample(packed, layer * 8u + bit, seed) < 4.0 * reach.x * reach.y
                && all(at >= vec2<f32>(0.0)) && all(at < view.viewport.xy) {
                let pixel = vec2<u32>(at);
                if all_pixels || takes(own, vec2<i32>(pixel)) { plot(pixel, bitcast<u32>(clip.z / clip.w), payload); }
            }
            continue;
        }
        let lo = max(vec2<i32>(ceil(at - reach - 0.5)), vec2<i32>(0));
        let hi = min(vec2<i32>(ceil(at + reach - 0.5)) - 1, last);
        let depth = bitcast<u32>(clip.z / clip.w);
        // Classify the actual clipped integer rectangle. A radius test
        // alone could lose a border pixel when a centre falls on a tie.
        if TRIAL_SPLAT_DRAW != 0u && TRIAL_GROVE_COMPACT != 0u && (view.flags & VIEW_BRICK_PACK) != 0u && all(hi - lo <= vec2<i32>(1)) {
            if any(hi < lo) { continue; }
            splat_pixel(lo, at, reach, timber, partial, all_pixels, own, depth, payload);
            if hi.x != lo.x { splat_pixel(vec2<i32>(hi.x, lo.y), at, reach, timber, partial, all_pixels, own, depth, payload); }
            if hi.y != lo.y {
                splat_pixel(vec2<i32>(lo.x, hi.y), at, reach, timber, partial, all_pixels, own, depth, payload);
                if hi.x != lo.x { splat_pixel(hi, at, reach, timber, partial, all_pixels, own, depth, payload); }
            }
            continue;
        }
        for (var y = lo.y; y <= hi.y; y++) {
            for (var x = lo.x; x <= hi.x; x++) {
                splat_pixel(vec2<i32>(x, y), at, reach, timber, partial, all_pixels, own, depth, payload);
            }
        }
    }
}
