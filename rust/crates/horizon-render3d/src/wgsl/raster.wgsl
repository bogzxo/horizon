// raster.wgsl: the bindings of the hardware raster, and its tier 2, vertex pulling (plan section 5.5). One
// instance is one visible cluster and always has 372 vertices.
struct RasterParams { bin: u32, second_pass: u32, phase: u32, pad: u32 }
@group(0) @binding(0) var<uniform> view: GpuView;
@group(0) @binding(1) var<uniform> raster: RasterParams;
@group(1) @binding(5) var<storage, read> raster_list: array<u32>;
@group(1) @binding(6) var<storage, read> counters: array<u32, 64>;

struct RasterOut {
    @builtin(position) @invariant clip: vec4<f32>,                   // the same bits as in ms_visibility
    @location(0) @interpolate(flat, first) cluster: u32,
    @location(1) @interpolate(flat, first) triangle: u32,
}

/// Set by `capture::both_sides`, which also turns off that the hardware drops backs.
const BOTH_SIDES = false;

struct Drawn { clip: vec4<f32>, visible: u32, triangle: u32, vertex: u32 }
/// The corner that a vertex of the draw stands for.
fn pull(vertex: u32, instance: u32) -> Drawn {
    let first = select(0u, counters[C_RASTER_P1 + raster.bin], raster.second_pass == 1u);
    let visible = raster_list[raster.bin * VISIBLE_CAP + first + instance];
    let item = visible_clusters[visible];
    let index = vertex / 3u;
    // Past the cluster's last triangle: three identical vertices outside the clip volume.
    if index >= triangle_count(item.cluster) { return Drawn(vec4<f32>(2.0, 2.0, 0.0, 1.0), NONE, 0u, 0u); }
    var corner = vertex % 3u;
    if (instances[item.instance].flags & INSTANCE_MIRRORED) != 0u { corner = (3u - corner) % 3u; }
    let data = cluster_data(item.cluster);
    let which = triangle(item.cluster, data, index).vertices[corner];
    let world = to_world(instances[item.instance].world, bent(item.cluster, data, which, item.instance, false)) - view.camera_pos;
    return Drawn(view.view_proj * vec4<f32>(world, 1.0), visible, index, which);
}

@vertex
fn vs_visibility(@builtin(vertex_index) vertex: u32, @builtin(instance_index) instance: u32) -> RasterOut {
    let drawn = pull(vertex, instance);
    return RasterOut(drawn.clip, drawn.visible + 1u, drawn.triangle);
}

@fragment
fn fs_visibility(in: RasterOut) -> @location(0) vec2<u32> { return vec2<u32>(in.cluster, in.triangle); }

// The masked bin. It draws the backs of two-sided materials, and tests the alpha of those that have a cutoff.
// Clusters of plain materials come out as in the opaque bin, so an instance can be put here at any time.
struct MaskedOut {
    @builtin(position) @invariant clip: vec4<f32>,
    @location(0) @interpolate(flat, first) cluster: u32,
    @location(1) @interpolate(flat, first) triangle: u32,
    @location(2) @interpolate(flat, first) material: u32,            // place in `instance_materials`
    @location(3) uv: vec2<f32>,
    @location(4) @interpolate(flat, first) left: f32,                // see `left_to_bricks`
}

@vertex
fn vs_masked(@builtin(vertex_index) vertex: u32, @builtin(instance_index) instance: u32) -> MaskedOut {
    let drawn = pull(vertex, instance);
    if drawn.visible == NONE { return MaskedOut(drawn.clip, 0u, 0u, 0u, vec2<f32>(0.0), 0.0); }
    let item = visible_clusters[drawn.visible];
    let data = cluster_data(item.cluster);
    let slot = triangle(item.cluster, data, drawn.triangle).material_slot;
    if is_strands(item.instance, slot) { return MaskedOut(vec4<f32>(2.0, 2.0, 0.0, 1.0), 0u, 0u, 0u, vec2<f32>(0.0), 0.0); }
    return MaskedOut(drawn.clip, drawn.visible + 1u, drawn.triangle, instances[item.instance].material_base + slot,
        uv_of(item.cluster, data, drawn.vertex), left_to_bricks(item.cluster, item.instance));
}

const CLASS_GLASS = 4u;
/// Glass is cut out here and in the shadows, and drawn by the modules in src/glass/.
/// `place` is one in `instance_materials`. The derivatives are those of `uv`.
fn is_cut_out(place: u32, front: bool, uv: vec2<f32>, dx: vec2<f32>, dy: vec2<f32>) -> bool {
    let material = min(instance_materials[min(place, arrayLength(&instance_materials) - 1u)], arrayLength(&materials) - 1u);
    if (materials[material].shader_class & 15u) == CLASS_GLASS { return true; }
    if !front && !BOTH_SIDES && (materials[material].flags & MATERIAL_TWO_SIDED) == 0u { return true; }
    let cutoff = materials[material].alpha_cutoff;
    if cutoff <= 0.0 { return false; }
    let scale = materials[material].uv_scale;
    let alpha = sample_map(COLOR_MAP, materials[material].base_color_map, uv * scale, dx * scale, dy * scale, vec4<f32>(1.0)).a;
    return alpha * materials[material].base_color.a < cutoff;
}

@fragment
fn fs_masked(in: MaskedOut, @builtin(front_facing) front: bool) -> @location(0) vec2<u32> {
    if is_cut_out(in.material, front, in.uv, dpdx(in.uv), dpdy(in.uv)) { discard; }
    if !keeps_pixel(in.left, vec2<i32>(in.clip.xy)) { discard; }
    return vec2<u32>(in.cluster, in.triangle);
}
