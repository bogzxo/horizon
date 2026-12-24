// draw.wgsl (glass): one layer of glass into a visibility buffer of its own, by vertex pulling. Goes after common.wgsl,
// types.wgsl and geometry.wgsl. The layer is what is nearest behind the layer before it and in front of everything opaque.
@group(0) @binding(0) var<uniform> view: GpuView;
@group(0) @binding(1) var opaque_depth: texture_depth_2d;
/// The depth of the layer before this one. The first layer has a single texel here.
@group(0) @binding(2) var layer_before: texture_depth_2d;
@group(2) @binding(0) var<storage, read> materials: array<GpuMaterial>;
@group(2) @binding(1) var<storage, read> instance_materials: array<u32>;
@group(2) @binding(2) var<storage, read> glass_list: array<u32>;
const CLASS_GLASS = 4u;
const MATERIAL_TWO_SIDED = 4u;
/// The light probes also want the backs, and only what is as large as this. See panes.rs.
const BOTH_SIDES = false;
const LEAST = 0.0;                     // metres, the radius of a cluster

struct GlassOut {
    @builtin(position) @invariant clip: vec4<f32>,
    @location(0) @interpolate(flat, first) visible: vec2<u32>,
    @location(1) @interpolate(flat, first) two_sided: u32,
}

@vertex
fn vs_glass(@builtin(vertex_index) vertex: u32, @builtin(instance_index) instance: u32) -> GlassOut {
    let visible = glass_list[instance];
    let item = visible_clusters[visible];
    let index = vertex / 3u;
    // Outside the clip volume, for what isn't there and for triangles of other materials.
    let nowhere = GlassOut(vec4<f32>(2.0, 2.0, 0.0, 1.0), vec2<u32>(0u), 0u);
    if index >= triangle_count(item.cluster) { return nowhere; }
    if headers[item.cluster].cull_radius * instances[item.instance].max_scale < LEAST { return nowhere; }
    let data = cluster_data(item.cluster);
    let t = triangle(item.cluster, data, index);
    let material = instance_materials[instances[item.instance].material_base + t.material_slot];
    if (materials[material].shader_class & 15u) != CLASS_GLASS { return nowhere; }
    var corner = vertex % 3u;
    if (instances[item.instance].flags & INSTANCE_MIRRORED) != 0u { corner = (3u - corner) % 3u; }
    let world = to_world(instances[item.instance].world, placed(item.cluster, data, t.vertices[corner], item.instance)) - view.camera_pos;
    return GlassOut(view.view_proj * vec4<f32>(world, 1.0), vec2<u32>(visible + 1u, index), materials[material].flags & MATERIAL_TWO_SIDED);
}

@fragment
fn fs_glass(in: GlassOut, @builtin(front_facing) front: bool) -> @location(0) vec2<u32> {
    // The back of a pane belongs to its front, which is shaded as glass with two sides.
    if !front && in.two_sided == 0u && !BOTH_SIDES { discard; }
    let pixel = vec2<u32>(in.clip.xy);
    if in.clip.z <= textureLoad(opaque_depth, pixel, 0) { discard; }
    // A little further, so that a layer isn't found again by a depth that is rounded otherwise.
    if any(textureDimensions(layer_before) != vec2<u32>(1u)) && in.clip.z >= textureLoad(layer_before, pixel, 0) * (1.0 - 1e-6) { discard; }
    return in.visible;
}
