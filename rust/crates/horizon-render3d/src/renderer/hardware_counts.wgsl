// Re-raster one first-pass list in windows. Depth testing and face culling
// are disabled so even a triangle rejected by the final depth can report
// coverage. No values from this replay are used to draw the scene.
@group(0) @binding(2) var<storage, read_write> tally: array<atomic<u32>>;
@group(0) @binding(3) var last_depth: texture_depth_2d;
@group(0) @binding(4) var last_id: texture_2d<u32>;

const ROWS = 128u;
const START = ROWS + 65536u;
const AT_DEPTH = 0x80000000u;
const FRONT = 0x40000000u;

struct Probe {
    @builtin(position) @invariant clip: vec4<f32>,
    @location(0) uv: vec2<f32>,
    @location(1) @interpolate(flat) ids: vec4<u32>,
    @location(2) @interpolate(flat) left: f32,
}

@vertex
fn sample_vs(@builtin(vertex_index) vertex: u32, @builtin(instance_index) i: u32) -> Probe {
    let p = pull(vertex, i + raster.phase);
    if p.visible == NONE { return Probe(p.clip, vec2<f32>(0.0), vec4<u32>(0u), 0.0); }
    let item = visible_clusters[p.visible];
    let data = cluster_data(item.cluster);
    let slot = triangle(item.cluster, data, p.triangle).material_slot;
    return Probe(p.clip, uv_of(item.cluster, data, p.vertex),
        vec4<u32>(p.visible + 1u, p.triangle, instances[item.instance].material_base + slot, i),
        left_to_bricks(item.cluster, item.instance));
}

fn leaf_material(place: u32) -> bool {
    let mat = materials[instance_materials[place]];
    return (mat.shader_class & 15u) == 5u || mat.alpha_cutoff > 0.0;
}

// Resolve the winning material with the same cell and slot as shading.
fn nearer_leaf(id: vec2<u32>, pixel: vec2<u32>) -> bool {
    if id.x == 0u || id.x > VISIBLE_CAP { return false; }
    let item = visible_clusters[id.x - 1u];
    if id.y >= triangle_count(item.cluster) { return false; }
    if has_bricks(item.cluster) {
        let hit = hit_at(id, ndc_of(pixel));
        return leaf_material(instances[item.instance].material_base + hit.material_slot);
    }
    let data = cluster_data(item.cluster);
    let slot = triangle(item.cluster, data, id.y).material_slot;
    return leaf_material(instances[item.instance].material_base + slot);
}

@fragment
fn sample_fs(p: Probe, @builtin(front_facing) front: bool) -> @location(0) f32 {
    let px = vec2<i32>(p.clip.xy);
    let at = START + (p.ids.w * 124u + p.ids.y) * 4u;
    let z = textureLoad(last_depth, px, 0);
    let winner = textureLoad(last_id, px, 0).xy;
    let won = all(winner == p.ids.xy);
    let cut = is_cut_out(p.ids.z, front, p.uv, dpdx(p.uv), dpdy(p.uv));
    atomicAdd(&tally[at], 1u);
    if front { atomicOr(&tally[at], FRONT); }
    if won || p.clip.z >= z { atomicOr(&tally[at], AT_DEPTH); }
    if cut { atomicAdd(&tally[at + 1u], 1u); }
    if won { atomicAdd(&tally[at + 2u], 1u); }
    if !won && !cut && p.clip.z < z && keeps_pixel(p.left, px) && nearer_leaf(winner, vec2<u32>(px)) {
        atomicAdd(&tally[at + 3u], 1u);
    }
    return 0.0;
}

fn relative_position(item: GpuVisibleCluster, data: u32, vertex: u32) -> vec3<f32> {
    let local = bent(item.cluster, data, vertex, item.instance, false);
    return to_world(instances[item.instance].world, local) - view.camera_pos;
}

fn position_xyw(item: GpuVisibleCluster, data: u32, vertex: u32) -> vec3<f32> {
    let at = relative_position(item, data, vertex);
    return (view.view_proj * vec4<f32>(at, 1.0)).xyw;
}

// Label by the real material. Terrain carries bit 11. Grass tufts have
// a separate pass and contribute no triangles to this list.
@compute @workgroup_size(128)
fn summarise(@builtin(workgroup_id) group: vec3<u32>, @builtin(local_invocation_index) lane_id: u32) {
    let item = visible_clusters[atomicLoad(&tally[ROWS + group.x])];
    if lane_id >= triangle_count(item.cluster) { return; }
    let model = instances[item.instance];
    let data = cluster_data(item.cluster);
    let tri = triangle(item.cluster, data, lane_id);
    let mat = materials[instance_materials[model.material_base + tri.material_slot]];
    let masked = raster.bin == BIN_MASKED;
    let at = START + (group.x * 124u + lane_id) * 4u;
    let bits = atomicLoad(&tally[at]);
    let covered = bits & 0x3fffffffu;
    var back = (bits & FRONT) == 0u;
    if covered == 0u {
        let a = position_xyw(item, data, tri.vertices.x);
        let b = position_xyw(item, data, tri.vertices.y);
        let c = position_xyw(item, data, tri.vertices.z);
        let area = dot(a, cross(b, c));
        back = select((area < 0.0), (area > 0.0), (model.flags & INSTANCE_MIRRORED) != 0u);
    }
    let reject = back && (!masked || (mat.flags & MATERIAL_TWO_SIDED) == 0u);
    let hidden = covered > 0u && (bits & AT_DEPTH) == 0u;
    let leaf = (mat.shader_class & 15u) == 5u || mat.alpha_cutoff > 0.0;
    let woody = (model.user & 0x3000u) != 0u && (model.user & 0x8000u) == 0u;
    var kind = select(3u, 1u, woody);
    if leaf {
        // One range for every triangle, even when it covers no pixel.
        let center = (relative_position(item, data, tri.vertices.x) +
                      relative_position(item, data, tri.vertices.y) +
                      relative_position(item, data, tri.vertices.z)) / 3.0;
        kind = select(4u, 0u, dot(center, center) <= 900.0);
    }
    if (model.user & 2048u) != 0u { kind = 2u; }
    let row = kind * 16u;
    let fragments = select(covered, 0u, back && !masked);
    let alpha = masked && !reject && mat.alpha_cutoff > 0.0 && (mat.shader_class & 15u) != CLASS_GLASS;
    atomicAdd(&tally[row], 1u);
    if back { atomicAdd(&tally[row+1u], 1u); }
    if reject { atomicAdd(&tally[row+2u], 1u); }
    if covered == 0u { atomicAdd(&tally[row+3u], 1u); }
    if hidden { atomicAdd(&tally[row+4u], 1u); }
    if covered > 0u && covered < 16u { atomicAdd(&tally[row+5u], 1u); }
    if reject || hidden || covered == 0u { atomicAdd(&tally[row+6u], 1u); }
    if fragments > 0u { atomicAdd(&tally[row+7u], fragments); }
    if alpha { atomicAdd(&tally[row+8u], atomicLoad(&tally[at+1u])); }
    let wins_here = atomicLoad(&tally[at+2u]);
    if wins_here > 0u { atomicAdd(&tally[row+9u], wins_here); }
    if !reject && !hidden && covered > 0u && covered < 16u { atomicAdd(&tally[row+10u], 1u); }
    if (model.user >> 16u) == 0x5354u { atomicAdd(&tally[row+11u+((model.user >> 8u) & 1u)], 1u); }
    if reject && masked { atomicAdd(&tally[row+13u], covered); }
    if masked { atomicAdd(&tally[row+14u], 1u); }
    if leaf && !reject { atomicAdd(&tally[row+15u], atomicLoad(&tally[at+3u])); }
}
