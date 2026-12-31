// Sparse shape rows follow the triangles. The pose head names the weight records behind its bones.
const SHAPE_WORDS = 10u;

fn uses_shapes(cluster: u32, instance: u32, before: bool) -> bool {
    if PLAIN_ONLY || !shape_layout(headers[cluster].layout_bits) { return false; }
    let pose = instances[instance].pose;
    return pose != 0u && shape_activity(instances[pose].tint, before);
}

fn shape_delta(cluster: u32, data: u32, vertex: u32, instance: u32, part: u32, before: bool) -> vec3<f32> {
    let head = instances[instances[instance].pose];
    let triangles = triangle_count(cluster);
    let one = (headers[cluster].layout_bits & CLUSTER_ONE_SLOT) != 0u;
    let directory = triangles_at(cluster, data) + select(triangles, (triangles * 18u + 31u) >> 5u, one);
    let row = geometry_heap[directory + vertex];
    let column = 1u << ((part - 1u) / 3u);
    if ((row >> 24u) & column) == 0u { return vec3<f32>(0.0); }
    let first = directory + vertex_count(cluster) + (row & 65535u) * SHAPE_WORDS;
    let end = first + ((row >> 16u) & 255u) * SHAPE_WORDS;
    var total = vec3<f32>(0.0);
    for (var at = first; at < end; at += SHAPE_WORDS) {
        let key = geometry_heap[at];
        // A streamed replacement can arrive with more keys than its old pose has.
        if key >= head.mesh { break; }
        let record = head.pose + key / 12u;
        let lane = key % 12u;
        let r = lane >> 2u;
        let c = lane & 3u;
        var weight = instances[record].world[r][c];
        if before { weight = instances[record].prev_world[r][c]; }
        if weight == 0.0 { continue; }
        let xyz = vec3<u32>(geometry_heap[at + part], geometry_heap[at + part + 1u], geometry_heap[at + part + 2u]);
        var delta = bitcast<vec3<f32>>(xyz);
        if part == 1u { delta = vec3<f32>(bitcast<vec3<i32>>(xyz)) * bitcast<f32>(geometry_heap[data + 3u]); }
        // The record's flags are zero, as for bone_sum. Keep the multiply separate from the sum in all stages.
        let weighted = bitcast<vec3<f32>>(bitcast<vec3<u32>>(delta * weight) ^ vec3<u32>(instances[record].flags));
        total += weighted;
    }
    return total;
}

fn shaped_position(cluster: u32, data: u32, vertex: u32, instance: u32, before: bool) -> vec3<f32> {
    let base = position(cluster, data, vertex);
    if !uses_shapes(cluster, instance, before) { return base; }
    return base + shape_delta(cluster, data, vertex, instance, 1u, before);
}

fn shaped_normal(cluster: u32, data: u32, vertex: u32, instance: u32) -> vec3<f32> {
    let base = normal_of(cluster, data, vertex);
    if !uses_shapes(cluster, instance, false) { return base; }
    let change = shape_delta(cluster, data, vertex, instance, 4u, false);
    if all(change == vec3<f32>(0.0)) { return base; }
    let moved = base + change;
    let size = length(moved);
    if size < 1e-12 || !(size < 1e30) { return base; }
    return moved / size;
}

/// The imported tangent delta in posed mesh space. The base tangent is supplied by the UV gradient.
fn shaped_tangent_delta(cluster: u32, data: u32, vertex: u32, instance: u32) -> vec3<f32> {
    let delta = shape_delta(cluster, data, vertex, instance, 7u, false);
    if !is_posed(cluster, instance) || all(delta == vec3<f32>(0.0)) { return delta; }
    let by = influence_of(cluster, data, vertex, instances[instance].pose);
    return skin_vector(by, vec4<f32>(delta, 0.0), false);
}
