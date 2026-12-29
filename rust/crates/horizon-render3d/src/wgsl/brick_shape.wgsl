// brick_shape.wgsl: shared by the depth test and the cell rasterizer.
const TRIAL_SPLAT_DRAW = 0u;
const TRIAL_BRICK_MIP = 0u;
const TRIAL_BRICK_ROWS = 0u;
const BRICK_TRIANGLES = 6u;                       // X, Y and Z, each facing up its axis and then down
const CELL_GROWTH = 1.15;
@group(0) @binding(3) var brick_hzb: texture_2d<f32>;
@group(0) @binding(4) var plant_depth: texture_depth_2d;

// The pyramid already contains the minimum of every full 2 by 2 tile.
// Only the edge tiles can include pixels outside the rectangle. Check
// those against native depth when the pyramid alone cannot reject them.
fn behind_leaves(lo: vec2<u32>, hi: vec2<u32>, depth: f32) -> bool {
    let first = lo >> vec2<u32>(1u);
    let last = hi >> vec2<u32>(1u);
    if any(last - first >= vec2<u32>(8u)) { return false; }
    if TRIAL_BRICK_ROWS != 0u {
        // One to four pixels: the four corners already cover every sample.
        if all(hi - lo <= vec2<u32>(1u)) {
            let z = min(
                min(textureLoad(plant_depth, lo, 0), textureLoad(plant_depth, vec2<u32>(hi.x, lo.y), 0)),
                min(textureLoad(plant_depth, vec2<u32>(lo.x, hi.y), 0), textureLoad(plant_depth, hi, 0)));
            return depth < z;
        }
        // An uncovered sample in a full interior tile ends the test. A
        // failed test on a partial edge tile still needs the original walk.
        let inside = (lo + 1u) >> vec2<u32>(1u);
        let end = (hi + 1u) >> vec2<u32>(1u);
        if all(inside < end) {
            let middle = (inside + end) >> vec2<u32>(1u);
            if textureLoad(brick_hzb, middle, 0).x <= depth { return false; }
        }
    }
    // Choose the smallest mip covering the rectangle in at most 2x2
    // texels. A hole outside the rectangle can only send us to the
    // exact test. Preserve strict depth comparison, including ties.
    if TRIAL_BRICK_MIP != 0u {
        let span = max(hi.x - lo.x, hi.y - lo.y);
        let level = firstLeadingBit(max(span, 1u));
        if level > 0u && level < view.hzb_mips {
            let a = first >> vec2<u32>(level);
            let b = last >> vec2<u32>(level);
            let mip = i32(level);
            let far = min(
                min(textureLoad(brick_hzb, a, mip).x, textureLoad(brick_hzb, vec2<u32>(b.x, a.y), mip).x),
                min(textureLoad(brick_hzb, vec2<u32>(a.x, b.y), mip).x, textureLoad(brick_hzb, b, mip).x));
            if depth < far { return true; }
        }
    }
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
