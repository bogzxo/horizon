// mesh.wgsl: tier 1 of the visibility raster (plan section 5.5). A task workgroup takes 32 entries of the
// raster list, a mesh workgroup draws one cluster. Of 32, 64 and 128 mesh invocations, 32 was the fastest
// on an RTX 3060. The bindings are in raster.wgsl, and `enable wgpu_mesh_shader;` goes in front of everything.
// Two adjacent clusters can share the mesh dispatch if their triangles
// fit the original output. The 19-bit visible IDs leave room for the
// 16-bit pair bitmap in the first two payload words.
const TRIAL_LEAF_PAIRS = 0u;
const MASKED_VERTICES = 64u << TRIAL_LEAF_PAIRS;
var<workgroup> joins: atomic<u32>;

fn fits_pair(a: u32, b: u32) -> bool {
    let x = visible_clusters[a];
    let y = visible_clusters[b];
    return triangle_count(x.cluster) + triangle_count(y.cluster) <= 124u;
}

const TASK_CLUSTERS = 32u;            // max(count, cap) / 32 = 16,384 task groups at most, under the 65,535 limit
/// 32 numbers of visible clusters. Not an array: NVIDIA's DX12 driver (621.14) answers E_OUTOFMEMORY to an
/// array in a payload when the shader was compiled without optimisation, which is what debug builds do. Each
/// vector is written whole by one invocation, because parts of a vector may not be shared.
struct TaskPayload {
    v0: vec4<u32>, v1: vec4<u32>, v2: vec4<u32>, v3: vec4<u32>,
    v4: vec4<u32>, v5: vec4<u32>, v6: vec4<u32>, v7: vec4<u32>,
}
struct MeshVertex { @builtin(position) @invariant clip: vec4<f32> }   // the same bits as in vs_visibility
struct MeshTriangle {
    @builtin(triangle_indices) indices: vec3<u32>,
    @builtin(cull_primitive) cull: bool,
    @per_primitive @location(0) @interpolate(flat) ids: vec2<u32>,   // visible cluster + 1, triangle
}
struct MeshOutput {
    @builtin(vertices) vertices: array<MeshVertex, 64>,
    @builtin(primitives) triangles: array<MeshTriangle, 124>,
    @builtin(vertex_count) vertex_count: u32,
    @builtin(primitive_count) triangle_count: u32,
}
var<task_payload> payload: TaskPayload;
var<workgroup> mesh_output: MeshOutput;
var<workgroup> snapped: array<vec3<i32>, MASKED_VERTICES>;                        // 1/256 px, y down; z = 1 behind the near plane

@task @payload(payload) @workgroup_size(8)
fn ts_visibility(@builtin(workgroup_id) group: vec3<u32>, @builtin(local_invocation_id) id: vec3<u32>)
    -> @builtin(mesh_task_size) vec3<u32> {
    // Not `local_invocation_index`: naga 31 then declares SV_GroupIndex twice in HLSL.
    let latched = counters[C_RASTER_P1 + raster.bin];
    let first = select(0u, latched, raster.second_pass == 1u) + group.x * TASK_CLUSTERS;
    let end = select(latched, counters[C_RASTER + raster.bin], raster.second_pass == 1u);
    // Entries past the end are read too, and no mesh workgroup asks for them.
    let at = raster.bin * VISIBLE_CAP + first + id.x * 4u;
    var four = vec4<u32>(raster_list[at], raster_list[at + 1u], raster_list[at + 2u], raster_list[at + 3u]);
    let count = min(end - min(first, end), TASK_CLUSTERS);
    var groups = count;
    if TRIAL_LEAF_PAIRS != 0u && raster.bin == BIN_MASKED {
        if id.x == 0u { atomicStore(&joins, 0u); }
        workgroupBarrier();
        let start = id.x * 4u;
        let low = start + 1u < count && fits_pair(four.x, four.y);
        let high = start + 3u < count && fits_pair(four.z, four.w);
        atomicOr(&joins, (u32(low) | (u32(high) << 1u)) << (2u * id.x));
        workgroupBarrier();
        let joined = atomicLoad(&joins);
        groups -= countOneBits(joined);
        if id.x == 0u {
            four.x |= (joined & 255u) << 20u;
            four.y |= (joined >> 8u) << 20u;
        }
    }
    switch id.x {
        case 0u: { payload.v0 = four; } case 1u: { payload.v1 = four; }
        case 2u: { payload.v2 = four; } case 3u: { payload.v3 = four; }
        case 4u: { payload.v4 = four; } case 5u: { payload.v5 = four; }
        case 6u: { payload.v6 = four; } default: { payload.v7 = four; }
    }
    return vec3<u32>(groups, 1u, 1u);
}

fn handed_over(index: u32) -> u32 {
    var four: vec4<u32>;
    switch index >> 2u {
        case 0u: { four = payload.v0; } case 1u: { four = payload.v1; }
        case 2u: { four = payload.v2; } case 3u: { four = payload.v3; }
        case 4u: { four = payload.v4; } case 5u: { four = payload.v5; }
        case 6u: { four = payload.v6; } default: { four = payload.v7; }
    }
    return four[index & 3u] & (VISIBLE_CAP - 1u);
}

// Return the first list index and whether it has a partner. Each
// successful join consumes two entries but only one mesh workgroup.
fn masked_span(group: u32) -> vec2<u32> {
    if TRIAL_LEAF_PAIRS == 0u { return vec2<u32>(group, 0u); }
    var mask = (payload.v0.x >> 20u) | ((payload.v0.y >> 20u) << 8u);
    var base = 0u;
    var index = group;
    let first8 = 16u - countOneBits(mask & 255u);
    if index >= first8 { index -= first8; base += 16u; mask >>= 8u; }
    let first4 = 8u - countOneBits(mask & 15u);
    if index >= first4 { index -= first4; base += 8u; mask >>= 4u; }
    let first2 = 4u - countOneBits(mask & 3u);
    if index >= first2 { index -= first2; base += 4u; mask >>= 2u; }
    let first1 = 2u - countOneBits(mask & 1u);
    if index >= first1 { index -= first1; base += 2u; mask >>= 1u; }
    return vec2<u32>(base + index, mask & 1u);
}

fn edge(a: vec2<i32>, b: vec2<i32>, p: vec2<i32>) -> i32 { return (b.x - a.x) * (p.y - a.y) - (b.y - a.y) * (p.x - a.x); }
/// Whether the hardware would draw nothing of a triangle, so that dropping it changes no pixel. The hardware
/// snaps the corners on its own and can land one step of 1/256 px beside ours, so the box is one step larger
/// each way, and a face must look away by more than such steps can turn it.
/// Triangles over 64 px, or behind the near plane, are left to the hardware.
fn invisible(v: vec3<u32>) -> bool {
    let a = snapped[v.x]; let b = snapped[v.y]; let c = snapped[v.z];
    if (a.z | b.z | c.z) != 0 { return false; }
    let lo = min(a.xy, min(b.xy, c.xy)); let hi = max(a.xy, max(b.xy, c.xy));
    let size = hi - lo;
    if any(size > vec2<i32>(16384)) { return false; }
    if any(((lo + 126) >> vec2<u32>(8u)) > ((hi - 127) >> vec2<u32>(8u))) { return true; }   // no pixel centre
    if raster.bin == BIN_MASKED { return false; }                    // may be two-sided
    return edge(a.xy, c.xy, b.xy) < -4 * (size.x + size.y + 2);      // y points down, so two corners trade places
}

/// The clip position of a vertex. Leaves its place on the screen for `invisible`.
fn put_vertex(item: GpuVisibleCluster, data: u32, index: u32, output_index: u32) -> vec4<f32> {
    let world = to_world(instances[item.instance].world, bent(item.cluster, data, index, item.instance, false)) - view.camera_pos;
    let clip = view.view_proj * vec4<f32>(world, 1.0);
    let px = (clip.xy / clip.w * vec2<f32>(0.5, -0.5) + 0.5) * view.viewport.xy;
    let near = clip.w < view.near || any(abs(px) > vec2<f32>(4000000.0));
    snapped[output_index] = select(vec3<i32>(vec2<i32>(round(px * 256.0)), 0), vec3<i32>(0, 0, 1), near);
    return clip;
}

@mesh(mesh_output) @payload(payload) @workgroup_size(32)
fn ms_visibility(@builtin(workgroup_id) group: vec3<u32>, @builtin(local_invocation_id) id: vec3<u32>) {
    let local = id.x;
    let visible = handed_over(group.x);
    let item = visible_clusters[visible];
    let data = cluster_data(item.cluster);
    let vertices = vertex_count(item.cluster);
    let triangles = triangle_count(item.cluster);
    if local == 0u { mesh_output.vertex_count = vertices; mesh_output.triangle_count = triangles; }
    for (var index = local; index < vertices; index += 32u) {
        mesh_output.vertices[index].clip = put_vertex(item, data, index, index);
    }
    workgroupBarrier();
    let mirrored = (instances[item.instance].flags & INSTANCE_MIRRORED) != 0u;
    for (var index = local; index < triangles; index += 32u) {
        var v = triangle(item.cluster, data, index).vertices;
        if mirrored { v = v.xzy; }
        mesh_output.triangles[index].indices = v;
        mesh_output.triangles[index].cull = invisible(v);
        mesh_output.triangles[index].ids = vec2<u32>(visible + 1u, index);
    }
}

struct MeshFragment { @per_primitive @location(0) @interpolate(flat) ids: vec2<u32> }
@fragment
fn fs_visibility_mesh(in: MeshFragment) -> @location(0) vec2<u32> { return in.ids; }

// The masked bin, as in raster.wgsl.
struct MaskedVertex { @builtin(position) @invariant clip: vec4<f32>, @location(0) uv: vec2<f32> }
struct MaskedTriangle {
    @builtin(triangle_indices) indices: vec3<u32>,
    @builtin(cull_primitive) cull: bool,
    @per_primitive @location(1) @interpolate(flat) ids: vec4<u32>,   // and the place in `instance_materials`, and `left_to_bricks`
}
struct MaskedOutput {
    @builtin(vertices) vertices: array<MaskedVertex, MASKED_VERTICES>,
    @builtin(primitives) triangles: array<MaskedTriangle, 124>,
    @builtin(vertex_count) vertex_count: u32,
    @builtin(primitive_count) triangle_count: u32,
}
var<workgroup> masked_output: MaskedOutput;

@mesh(masked_output) @payload(payload) @workgroup_size(32)
fn ms_masked(@builtin(workgroup_id) group: vec3<u32>, @builtin(local_invocation_id) id: vec3<u32>) {
    let local = id.x;
    let span = masked_span(group.x);
    let visible = handed_over(span.x);
    let item = visible_clusters[visible];
    let data = cluster_data(item.cluster);
    let verts_a = vertex_count(item.cluster);
    let tris_a = triangle_count(item.cluster);
    let next = handed_over(span.x + span.y);
    let other = visible_clusters[next];
    let data_b = cluster_data(other.cluster);
    let vertices = verts_a + span.y * vertex_count(other.cluster);
    let triangles = tris_a + span.y * triangle_count(other.cluster);
    if local == 0u { masked_output.vertex_count = vertices; masked_output.triangle_count = triangles; }
    for (var index = local; index < vertices; index += 32u) {
        if TRIAL_LEAF_PAIRS == 0u || index < verts_a {
            masked_output.vertices[index].clip = put_vertex(item, data, index, index);
            masked_output.vertices[index].uv = uv_of(item.cluster, data, index);
        } else {
            masked_output.vertices[index].clip = put_vertex(other, data_b, index - verts_a, index);
            masked_output.vertices[index].uv = uv_of(other.cluster, data_b, index - verts_a);
        }
    }
    workgroupBarrier();
    for (var index = local; index < triangles; index += 32u) {
        let second = TRIAL_LEAF_PAIRS != 0u && index >= tris_a;
        let vertex_base = select(0u, verts_a, second);
        let source = select(item.cluster, other.cluster, second);
        let instance = select(item.instance, other.instance, second);
        let face = select(index, index - tris_a, second);
        let t = triangle(source, select(data, data_b, second), face);
        var v = t.vertices + vertex_base;
        if (instances[instance].flags & INSTANCE_MIRRORED) != 0u { v = v.xzy; }
        let materials_from = instances[instance].material_base;
        let left = bitcast<u32>(left_to_bricks(source, instance));
        masked_output.triangles[index].indices = v;
        masked_output.triangles[index].cull = invisible(v);
        masked_output.triangles[index].ids = vec4<u32>(select(visible, next, second) + 1u, face, materials_from + t.material_slot, left);
    }
}

struct MaskedFragment { @builtin(position) at: vec4<f32>, @location(0) uv: vec2<f32>, @per_primitive @location(1) @interpolate(flat) ids: vec4<u32> }
@fragment
fn fs_masked_mesh(in: MaskedFragment, @builtin(front_facing) front: bool) -> @location(0) vec2<u32> {
    if is_cut_out(in.ids.z, front, in.uv, dpdx(in.uv), dpdy(in.uv)) { discard; }
    if !keeps_pixel(bitcast<f32>(in.ids.w), vec2<i32>(in.at.xy)) { discard; }
    return in.ids.xy;
}
