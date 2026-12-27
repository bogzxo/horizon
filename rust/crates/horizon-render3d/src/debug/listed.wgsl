// listed.wgsl: draws the clusters of a list as they are, whatever is in front of them. One instance is one cluster, as in raster.wgsl.
@group(0) @binding(0) var<uniform> view: GpuView;
@group(0) @binding(1) var<storage, read> reasons: array<u32>;   // why each was left out, as cull.wgsl numbers it

struct Listed {
    @builtin(position) clip: vec4<f32>,
    @location(0) place: vec3<f32>,                               // relative to the camera
    @location(1) @interpolate(flat, first) mark: u32,            // the reason, or whether backs are drawn
}

const BRICK_CORNERS = 36u;
/// The corners of a cube from -1 to 1, whose triangles face outward.
fn cube_corner(vertex: u32, mirrored: bool) -> vec3<f32> {
    let axis = vertex / 12u;
    let front = (vertex / 6u) % 2u == 1u;
    // 0, 1, 2 and 2, 1, 3, two bits each.
    let corner = (0xda4u >> ((vertex % 6u) * 2u)) & 3u;
    let way = vec2<f32>(vec2<u32>(corner & 1u, corner >> 1u)) * 2.0 - 1.0;
    let turned = select(way, way.yx, front == mirrored);
    var out: vec3<f32>;
    out[axis] = select(-1.0, 1.0, front);
    out[(axis + 1u) % 3u] = turned.x;
    out[(axis + 2u) % 3u] = turned.y;
    return out;
}

/// The corner that a vertex of the draw stands for, relative to the camera, and 0 past the last one. Bricks are far plants, which
/// only the compute rasteriser can draw: here the box around them stands for them.
fn corner_of(item: GpuVisibleCluster, vertex: u32) -> vec4<f32> {
    let world = instances[item.instance].world;
    let mirrored = (instances[item.instance].flags & INSTANCE_MIRRORED) != 0u;
    if has_bricks(item.cluster) {
        if vertex >= BRICK_CORNERS { return vec4<f32>(0.0); }
        let local = headers[item.cluster].cull_center + headers[item.cluster].half_extent * cube_corner(vertex, mirrored);
        return vec4<f32>(to_world(world, local) - view.camera_pos, 1.0);
    }
    if vertex / 3u >= triangle_count(item.cluster) { return vec4<f32>(0.0); }
    let corner = select(vertex % 3u, (3u - vertex % 3u) % 3u, mirrored);
    let data = cluster_data(item.cluster);
    let which = triangle(item.cluster, data, vertex / 3u).vertices[corner];
    return vec4<f32>(to_world(world, bent(item.cluster, data, which, item.instance, false)) - view.camera_pos, 1.0);
}

/// Without the jitter of TAA, which the finished image doesn't have any more.
fn on_the_screen(corner: vec4<f32>) -> vec4<f32> {
    if corner.w == 0.0 { return vec4<f32>(2.0, 2.0, 0.0, 1.0); }
    let clip = view.view_proj * corner;
    return vec4<f32>(clip.xy - view.jitter.xy * clip.w, clip.zw);
}

@vertex
fn vs_drawn(@builtin(vertex_index) vertex: u32, @builtin(instance_index) instance: u32) -> Listed {
    let item = visible_clusters[instance];
    let corner = corner_of(item, vertex);
    let masked = (headers[item.cluster].layout_bits & CLUSTER_MASKED) != 0u || (instances[item.instance].flags & INSTANCE_FORCE_MASKED) != 0u;
    return Listed(on_the_screen(corner), corner.xyz, u32(masked));
}
/// One for each triangle on a pixel, in a target that adds them up. Backs count where the hardware draws them.
@fragment
fn fs_drawn(in: Listed, @builtin(front_facing) front: bool) -> @location(0) vec4<f32> {
    if !front && in.mark == 0u { discard; }
    return vec4<f32>(1.0 / 255.0);
}

@vertex
fn vs_left_out(@builtin(vertex_index) vertex: u32, @builtin(instance_index) instance: u32) -> Listed {
    let item = visible_clusters[instance];
    let why = reasons[instance];
    if why == 4u {
        // Too small for any pixel, so a square four pixels wide shows where it is.
        if vertex >= 6u { return Listed(vec4<f32>(2.0, 2.0, 0.0, 1.0), vec3<f32>(0.0), why); }
        let place = to_world(instances[item.instance].world, headers[item.cluster].cull_center) - view.camera_pos;
        let corner = (0xda4u >> (vertex * 2u)) & 3u;
        let clip = on_the_screen(vec4<f32>(place, 1.0));
        let aside = (vec2<f32>(vec2<u32>(corner & 1u, corner >> 1u)) * 2.0 - 1.0) * 4.0 * view.viewport.zw * clip.w;
        return Listed(vec4<f32>(clip.xy + aside, clip.zw), place, why);
    }
    let corner = corner_of(item, vertex);
    return Listed(on_the_screen(corner), corner.xyz, why);
}
/// The color of the reason with a little light on it, and the reason itself.
@fragment
fn fs_left_out_color(in: Listed) -> @location(0) vec4<f32> {
    var colors = array<vec3<f32>, 4>(
        vec3<f32>(0.90, 0.62, 0.00), vec3<f32>(0.34, 0.71, 0.91), vec3<f32>(0.80, 0.47, 0.65), vec3<f32>(0.94, 0.89, 0.26));
    let across = cross(dpdx(in.place), dpdy(in.place));
    let up = abs(dot(across, normalize(vec3<f32>(0.4, 0.8, 0.45)))) / max(length(across), 1.0e-20);
    let light = select(0.6 + 0.4 * up, 1.0, in.mark == 4u);
    return vec4<f32>(colors[clamp(in.mark, 1u, 4u) - 1u] * light, f32(in.mark) / 4.0);
}
