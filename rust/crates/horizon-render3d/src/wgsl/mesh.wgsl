// mesh.wgsl: tier 1 of the visibility raster (plan section 5.5). A task workgroup takes 32 entries of the
// raster list, a mesh workgroup draws one cluster. Of 32, 64 and 128 mesh invocations, 32 was the fastest
// on an RTX 3060. The bindings are in raster.wgsl, and `enable wgpu_mesh_shader;` goes in front of everything.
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
var<workgroup> snapped: array<vec3<i32>, 64>;                        // 1/256 px, y down; z = 1 behind the near plane

@task @payload(payload) @workgroup_size(8)
fn ts_visibility(@builtin(workgroup_id) group: vec3<u32>, @builtin(local_invocation_id) id: vec3<u32>)
    -> @builtin(mesh_task_size) vec3<u32> {
    // Not `local_invocation_index`: naga 31 then declares SV_GroupIndex twice in HLSL.
    let latched = counters[C_RASTER_P1 + raster.bin];
    let first = select(0u, latched, raster.second_pass == 1u) + group.x * TASK_CLUSTERS;
    let end = select(latched, counters[C_RASTER + raster.bin], raster.second_pass == 1u);
    // Entries past the end are read too, and no mesh workgroup asks for them.
    let at = raster.bin * VISIBLE_CAP + first + id.x * 4u;
    let four = vec4<u32>(raster_list[at], raster_list[at + 1u], raster_list[at + 2u], raster_list[at + 3u]);
    switch id.x {
        case 0u: { payload.v0 = four; } case 1u: { payload.v1 = four; }
        case 2u: { payload.v2 = four; } case 3u: { payload.v3 = four; }
        case 4u: { payload.v4 = four; } case 5u: { payload.v5 = four; }
        case 6u: { payload.v6 = four; } default: { payload.v7 = four; }
    }
    return vec3<u32>(min(end - min(first, end), TASK_CLUSTERS), 1u, 1u);
}

fn handed_over(index: u32) -> u32 {
    var four: vec4<u32>;
    switch index >> 2u {
        case 0u: { four = payload.v0; } case 1u: { four = payload.v1; }
        case 2u: { four = payload.v2; } case 3u: { four = payload.v3; }
        case 4u: { four = payload.v4; } case 5u: { four = payload.v5; }
        case 6u: { four = payload.v6; } default: { four = payload.v7; }
    }
    return four[index & 3u];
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
fn put_vertex(item: GpuVisibleCluster, data: u32, index: u32) -> vec4<f32> {
    let world = to_world(instances[item.instance].world, bent(item.cluster, data, index, item.instance, false)) - view.camera_pos;
    let clip = view.view_proj * vec4<f32>(world, 1.0);
    let px = (clip.xy / clip.w * vec2<f32>(0.5, -0.5) + 0.5) * view.viewport.xy;
    let near = clip.w < view.near || any(abs(px) > vec2<f32>(4000000.0));
    snapped[index] = select(vec3<i32>(vec2<i32>(round(px * 256.0)), 0), vec3<i32>(0, 0, 1), near);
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
        mesh_output.vertices[index].clip = put_vertex(item, data, index);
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
    @builtin(vertices) vertices: array<MaskedVertex, 64>,
    @builtin(primitives) triangles: array<MaskedTriangle, 124>,
    @builtin(vertex_count) vertex_count: u32,
    @builtin(primitive_count) triangle_count: u32,
}
var<workgroup> masked_output: MaskedOutput;

// The first masked draw predicts occlusion in screen space. A triangle
// skipped there is retested against this frame's pyramid before discard.
// There are at most 124 triangles per visible cluster, four per lane.
const TRIAL_LEAF_RETRY = 0u;
@group(0) @binding(2) var leaf_depth: texture_2d<f32>;
@group(0) @binding(3) var<storage, read_write> leaf_later: array<u32>;
var<workgroup> leaf_z: array<f32, 64>;
var<workgroup> leaf_bits: array<u32, 32>;

fn leaf_hidden(v: vec3<u32>) -> bool {
    let a = snapped[v.x]; let b = snapped[v.y]; let c = snapped[v.z];
    if (a.z | b.z | c.z) != 0 { return false; }
    // Include the same extra subpixel as invisible. Never narrow an
    // empty or partially clipped box into an unrelated edge texel.
    let low = (min(a.xy, min(b.xy, c.xy)) + 126) >> vec2<u32>(8u);
    let high = (max(a.xy, max(b.xy, c.xy)) - 127) >> vec2<u32>(8u);
    if any(low < vec2<i32>(0)) || any(high >= vec2<i32>(view.viewport.xy)) || any(low > high) { return false; }
    let size = vec2<u32>(high - low);
    let mip = firstLeadingBit(max(max(size.x, size.y), 1u));
    if mip >= view.hzb_mips { return false; }
    let p = low >> vec2<u32>(mip + 1u);
    let q = high >> vec2<u32>(mip + 1u);
    let level = i32(mip);
    let far = min(
        min(textureLoad(leaf_depth, p, level).x, textureLoad(leaf_depth, vec2<i32>(q.x, p.y), level).x),
        min(textureLoad(leaf_depth, vec2<i32>(p.x, q.y), level).x, textureLoad(leaf_depth, q, level).x));
    let near = max(leaf_z[v.x], max(leaf_z[v.y], leaf_z[v.z]));
    return near * 1.000004 < far;
}

@mesh(masked_output) @payload(payload) @workgroup_size(32)
fn ms_masked(@builtin(workgroup_id) group: vec3<u32>, @builtin(local_invocation_id) id: vec3<u32>) {
    let local = id.x;
    let visible = handed_over(group.x);
    let item = visible_clusters[visible];
    let data = cluster_data(item.cluster);
    let check = TRIAL_LEAF_RETRY != 0u && raster.phase != 0u;
    let recover = check && raster.phase == 2u;
    var prior = vec4<u32>(0u);
    if recover {
        let word = visible * 4u;
        prior = vec4<u32>(leaf_later[word], leaf_later[word+1u], leaf_later[word+2u], leaf_later[word+3u]);
    }
    let draw = !recover || any(prior != vec4<u32>(0u));
    let vertices = select(0u, vertex_count(item.cluster), draw);
    let triangles = select(0u, triangle_count(item.cluster), draw);
    if local == 0u { masked_output.vertex_count = vertices; masked_output.triangle_count = triangles; }
    for (var index = local; index < vertices; index += 32u) {
        let clip = put_vertex(item, data, index);
        masked_output.vertices[index].clip = clip;
        if check { leaf_z[index] = clip.z / clip.w; }
        masked_output.vertices[index].uv = uv_of(item.cluster, data, index);
    }
    workgroupBarrier();
    let mirrored = (instances[item.instance].flags & INSTANCE_MIRRORED) != 0u;
    let materials_from = instances[item.instance].material_base;
    let left = bitcast<u32>(left_to_bricks(item.cluster, item.instance));
    var later = 0u;
    let shift = (local & 7u) << 2u;
    for (var index = local; index < triangles; index += 32u) {
        let t = triangle(item.cluster, data, index);
        var v = t.vertices;
        if mirrored { v = v.xzy; }
        masked_output.triangles[index].indices = v;
        let bit = 1u << (shift + (index >> 5u));
        var culled = invisible(v);
        if check && !culled {
            culled = recover && (prior[local >> 3u] & bit) == 0u;
            if !culled && leaf_hidden(v) {
                later |= bit;
                culled = true;
            }
        }
        masked_output.triangles[index].cull = culled;
        masked_output.triangles[index].ids = vec4<u32>(visible + 1u, index, materials_from + t.material_slot, left);
    }
    if TRIAL_LEAF_RETRY != 0u && raster.phase == 1u {
        leaf_bits[local] = later;
        workgroupBarrier();
        if local < 4u {
            let i = local * 8u;
            leaf_later[visible * 4u + local] = leaf_bits[i] | leaf_bits[i+1u] | leaf_bits[i+2u] | leaf_bits[i+3u]
                | leaf_bits[i+4u] | leaf_bits[i+5u] | leaf_bits[i+6u] | leaf_bits[i+7u];
        }
    }
}

struct MaskedFragment { @builtin(position) at: vec4<f32>, @location(0) uv: vec2<f32>, @per_primitive @location(1) @interpolate(flat) ids: vec4<u32> }
@fragment
fn fs_masked_mesh(in: MaskedFragment, @builtin(front_facing) front: bool) -> @location(0) vec2<u32> {
    if is_cut_out(in.ids.z, front, in.uv, dpdx(in.uv), dpdy(in.uv)) { discard; }
    if !keeps_pixel(bitcast<f32>(in.ids.w), vec2<i32>(in.at.xy)) { discard; }
    return in.ids.xy;
}
