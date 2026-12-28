// brick.wgsl: draws clusters of bricks, whose data geometry.wgsl describes. Goes after software.wgsl.
const BRICK_TRIANGLES = 6u;                       // X, Y and Z, each facing up its axis and then down
/// Cells are about as large as a pixel. Where a finer level isn't in memory yet they are larger, up to twice this.
const MOST_CELL_PX = 8.0;
/// Squares on a lattice that is turned leave gaps. This much larger they leave few, and the outline grows little.
const CELL_GROWTH = 1.15;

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

@group(0) @binding(3) var brick_hzb: texture_2d<f32>;

@group(0) @binding(4) var plant_depth: texture_depth_2d;
const BRICK_MASKS = VISIBLE_CAP * 3u + VISIBLE_CAP / 8u;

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

// Test the occupied part of two layers. Even a completely displaced
// partial cell stays within half a step of its original centre.
fn hidden_half(item: GpuVisibleCluster, half_index: u32) -> bool {
    let brick = half_index >> 1u;
    if (brick + 1u) * BRICK_TRIANGLES > triangle_count(item.cluster) { return true; }
    let data = cluster_data(item.cluster);
    let lattice = lattice_of(item.cluster, data);
    let words = lattice + 4u + brick * BRICK_WORDS;
    let bits = geometry_heap[words + (half_index & 1u)];
    if bits == 0u { return true; }
    let rows = (bits | (bits >> 16u)) & 65535u;
    let pairs = rows | (rows >> 8u);
    let columns = (pairs | (pairs >> 4u)) & 15u;
    let low = vec3<f32>(vec3<u32>(firstTrailingBit(columns), firstTrailingBit(rows) >> 2u, firstTrailingBit(bits) >> 4u));
    let high = vec3<f32>(vec3<u32>(firstLeadingBit(columns), firstLeadingBit(rows) >> 2u, firstLeadingBit(bits) >> 4u));
    let extent = (high - low + 1.0) * 0.5;
    let packed = geometry_heap[words + 2u];
    let place = vec3<f32>(vec3<u32>(packed, packed >> 11u, packed >> 22u) & vec3<u32>(2047u, 2047u, 1023u)) * 4.0;
    var start = heap_vec4(lattice);
    if sways(item.cluster, item.instance) {
        let word = wind_word(item.cluster, data, brick << 2u);
        let steps = sway_steps(word, item.instance, (headers[item.cluster].layout_bits >> SWAY_SHIFT) & 31u, gust_of(item.instance, false), false);
        start = vec4<f32>(start.xyz + vec3<f32>(steps) * heap_vec4(data).w, start.w);
    }
    let origin = place + vec3<f32>(0.0, 0.0, f32(half_index & 1u) * 2.0);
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
    let reach = ((span + rounding * (2.0 + abs(ndc))) * scale + radius) / near + 0.03125;
    let limit = view.viewport.xy - 1.0;
    let lo = vec2<u32>(clamp(ceil(at - reach - 0.5), vec2<f32>(0.0), limit));
    let hi = vec2<u32>(clamp(floor(at + reach - 0.5), vec2<f32>(0.0), limit));
    return behind_leaves(lo, hi, (center.z + bound.z) * 1.00001 / near);
}

const RETRIES = BRICK_MASKS + VISIBLE_CAP;
var<workgroup> half_mask: atomic<u32>;
var<workgroup> wait_for_turn: u32;

// Only a second-pass loser can extend the run. First-pass admission,
// a missing frame or any change of level breaks it. The first lane to
// claim a slot this frame owns the record. Collisions draw immediately.
fn retry_later(item: GpuVisibleCluster) -> bool {
    let model = instances[item.instance];
    if (model.user & 8192u) == 0u || model.pose != 0u || (model.user >> 16u) != 0u
        || any(model.world[0] != model.prev_world[0]) || any(model.world[1] != model.prev_world[1])
        || any(model.world[2] != model.prev_world[2]) { return false; }
    let bit = winner_bit(item.instance, item.cluster);
    let word = atomicLoad(&raster_list[3u * VISIBLE_CAP + (bit >> 5u)]);
    if (word & (1u << (bit & 31u))) != 0u { return false; }
    let slot = RETRIES + (bit & (VISIBLE_CAP - 1u)) * 4u;
    let now = view.frame << 2u;
    let old = atomicExchange(&raster_list[slot], now);
    if (old & ~3u) == now { return false; }
    let position = bitcast<u32>(model.world[0].w) ^ (bitcast<u32>(model.world[2].w) * 0x9e3779b9u)
        ^ (bitcast<u32>(model.world[1].w) * 0x85ebca6bu) ^ model.entity ^ model.tint;
    let same = atomicLoad(&raster_list[slot + 1u]) == item.instance
        && atomicLoad(&raster_list[slot + 2u]) == item.cluster
        && atomicLoad(&raster_list[slot + 3u]) == position;
    let run = select(1u, min((old & 3u) + 1u, 3u), same && (old & ~3u) + 4u == now);
    atomicStore(&raster_list[slot + 1u], item.instance);
    atomicStore(&raster_list[slot + 2u], item.cluster);
    atomicStore(&raster_list[slot + 3u], position);
    atomicStore(&raster_list[slot], now | run);
    return run == 3u && ((view.frame + bit) & 3u) != 0u;
}

// Same indirect grid as the software raster. One lane decides for four
// raster lanes. Empty halves never enter the cell or pixel loops.
@compute @workgroup_size(32)
fn cs_brick_mask(@builtin(workgroup_id) group: vec3<u32>, @builtin(local_invocation_index) local: u32) {
    let entry = counters[C_RASTER_P1 + BIN_SOFTWARE] + group.y * 128u + group.x;
    var visible = NONE;
    var item = GpuVisibleCluster(0u, 0u);
    var plant = false;
    if entry < counters[C_RASTER + BIN_SOFTWARE] {
        let at = atomicLoad(&raster_list[BIN_SOFTWARE * VISIBLE_CAP + entry]);
        item = visible_clusters[at];
        if has_bricks(item.cluster) {
            visible = at;
            let flags = instances[item.instance].flags;
            let ring = (instances[item.instance].user >> 12u) & 3u;
            plant = ring != 0u && (flags & (INSTANCE_WHOLE | INSTANCE_PART)) == 0u;
        }
    }
    if local == 0u {
        atomicStore(&half_mask, 0u);
        wait_for_turn = 0u;
        if plant && (view.flags & VIEW_BRICK_RETRY) != 0u && retry_later(item) {
            wait_for_turn = 1u;
            atomicAdd(&raster_list[RETRIES + 4u * VISIBLE_CAP], triangle_count(item.cluster) / BRICK_TRIANGLES);
        }
    }
    workgroupBarrier();
    if visible != NONE && wait_for_turn == 0u && (!plant || !hidden_half(item, local)) {
        atomicOr(&half_mask, 1u << local);
    }
    workgroupBarrier();
    if local == 0u && visible != NONE {
        atomicStore(&raster_list[BRICK_MASKS + visible], atomicLoad(&half_mask));
    }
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
    var remaining = cells;
    while remaining != 0u {
        let bit = firstTrailingBit(remaining);
        remaining &= remaining - 1u;
        var clip = first + step_x * f32(bit & 3u) + step_y * f32(bit >> 2u);
        let radius = select(reaches.x, reaches.y, (bit & 2u) != 0u);
        if crown && radius < half_cell && half_cell > 0.55 * clip.w {
            let amount = smoothstep(0.55, 1.15, half_cell / max(clip.w, 1.0e-6));
            let offset = crown_offset(packed, layer * 8u + bit) * ((1.0 - radius / half_cell) * amount);
            clip += step_x * offset.x + step_y * offset.y + step_z * offset.z;
        }
        if clip.w <= 0.0 || clip.z >= clip.w || clip.z <= 0.0 { continue; }
        let at = (clip.xy / clip.w * vec2<f32>(0.5, -0.5) + 0.5) * view.viewport.xy;
        let reach = min(stretch * (radius / clip.w), vec2<f32>(MOST_CELL_PX));
        // Far off the screen the numbers would not fit an i32. Asked this way round, what is no number stays out too.
        if !(all(at >= vec2<f32>(-MOST_CELL_PX)) && all(at <= view.viewport.xy + MOST_CELL_PX)) { continue; }
        let lo = max(vec2<i32>(ceil(at - reach - 0.5)), vec2<i32>(0));
        let hi = min(vec2<i32>(ceil(at + reach - 0.5)) - 1, last);
        let depth = bitcast<u32>(clip.z / clip.w);
        for (var y = lo.y; y <= hi.y; y++) {
            for (var x = lo.x; x <= hi.x; x++) {
                if all_pixels || takes(own, vec2<i32>(x, y)) { plot(vec2<u32>(vec2<i32>(x, y)), depth, payload); }
            }
        }
    }
}
