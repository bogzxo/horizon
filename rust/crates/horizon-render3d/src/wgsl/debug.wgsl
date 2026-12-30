// debug.wgsl: what an editor draws over the finished picture (plan section 13.4). Both fragment shaders read the
// visibility buffer, so nothing is drawn a second time.
@group(0) @binding(0) var<uniform> view: GpuView;
@group(0) @binding(1) var visibility: texture_2d<u32>;
@group(0) @binding(2) var scene_depth: texture_depth_2d;

const MARKED = 1u;                    // in GpuInstance::user

@vertex
fn vs_over(@builtin(vertex_index) i: u32) -> @builtin(position) vec4<f32> {
    return vec4<f32>(vec2<f32>(vec2<u32>(i & 1u, i >> 1u)) * 4.0 - 1.0, 0.0, 1.0);
}

fn instance_at(at: vec2<i32>) -> u32 {
    let size = vec2<i32>(view.viewport.xy);
    if any(at < vec2<i32>(0)) || any(at >= size) { return 0u; }
    let seen = textureLoad(visibility, at, 0).x;
    if seen == 0u { return 0u; }
    return visible_clusters[seen - 1u].instance + 1u;
}

fn is_marked(instance: u32) -> bool {
    if instance == 0u { return false; }
    return (instances[instance - 1u].user & MARKED) != 0u;
}

/// How much of the line is on this pixel. The line lies outside of what is marked, so it hides nothing of it, and
/// its colour is the blend constant.
@fragment
fn fs_outline(@builtin(position) position: vec4<f32>) -> @location(0) vec4<f32> {
    let at = vec2<i32>(position.xy);
    let foreground = instance_at(at);
    if is_marked(foreground) { discard; }
    let front = textureLoad(scene_depth, at, 0);
    var nearest = 9.0;
    for (var y = -2; y <= 2; y++) {
        for (var x = -2; x <= 2; x++) {
            let delta = vec2<i32>(x, y);
            let away = length(vec2<f32>(delta));
            let across = at + delta;
            if away < nearest && is_marked(instance_at(across)) {
                let selected = textureLoad(scene_depth, across, 0);
                let limit = selected + max(1e-9, selected * 2e-5);
                var continued = front;
                // Reverse-Z depth is affine across a plane in screen space. Compare where the
                // foreground plane would be at the edge, so a floor meeting the edge doesn't cover it.
                let behind = at - delta;
                if front > limit && foreground != 0u && instance_at(behind) == foreground {
                    continued = front + (front - textureLoad(scene_depth, behind, 0));
                }
                if continued <= limit { nearest = away; }
            }
        }
    }
    let line = clamp(3.0 - nearest, 0.0, 1.0);
    if line == 0.0 { discard; }
    return vec4<f32>(line);
}

/// Pixels from `p` to the line through `a` and `b`.
fn to_edge(p: vec2<f32>, a: vec2<f32>, b: vec2<f32>) -> f32 {
    let along = b - a;
    return abs(along.x * (p.y - a.y) - along.y * (p.x - a.x)) / max(length(along), 1e-4);
}

fn on_screen(clip: vec4<f32>) -> vec2<f32> {
    return (clip.xy / clip.w * vec2<f32>(0.5, -0.5) + 0.5) * view.viewport.xy;
}

/// The edges of the triangles that were drawn, over a plain shade.
@fragment
fn fs_wire(@builtin(position) at: vec4<f32>) -> @location(0) vec4<f32> {
    let seen = textureLoad(visibility, vec2<u32>(at.xy), 0).xy;
    if seen.x == 0u { return vec4<f32>(0.11, 0.12, 0.14, 1.0); }
    let item = visible_clusters[seen.x - 1u];
    let data = cluster_data(item.cluster);
    let t = triangle(item.cluster, data, seen.y);
    let i = instances[item.instance];
    let a = to_world(i.world, bent(item.cluster, data, t.vertices.x, item.instance, false)) - view.camera_pos;
    let b = to_world(i.world, bent(item.cluster, data, t.vertices.y, item.instance, false)) - view.camera_pos;
    let c = to_world(i.world, bent(item.cluster, data, t.vertices.z, item.instance, false)) - view.camera_pos;
    let normal = normalize(cross(b - a, c - a));
    let shade = vec3<f32>(0.24, 0.26, 0.30) * (0.7 + 0.3 * abs(dot(normal, normalize(vec3<f32>(0.4, 0.8, 0.45)))));
    let clip = array<vec4<f32>, 3>(
        view.view_proj * vec4<f32>(a, 1.0), view.view_proj * vec4<f32>(b, 1.0), view.view_proj * vec4<f32>(c, 1.0),
    );
    // One that reaches behind the eye has no place on the screen for all of its corners.
    if min(clip[0].w, min(clip[1].w, clip[2].w)) <= 0.0 { return vec4<f32>(shade, 1.0); }
    let p = on_screen(clip[0]);
    let q = on_screen(clip[1]);
    let r = on_screen(clip[2]);
    let edge = min(to_edge(at.xy, p, q), min(to_edge(at.xy, q, r), to_edge(at.xy, r, p)));
    // Triangles of a few pixels would be nothing but edges.
    let area = abs((q.x - p.x) * (r.y - p.y) - (q.y - p.y) * (r.x - p.x)) * 0.5;
    let line = clamp(1.4 - edge, 0.0, 1.0) * mix(0.35, 0.9, clamp(area / 60.0, 0.0, 1.0));
    return vec4<f32>(mix(shade, vec3<f32>(0.62, 0.82, 1.0), line), 1.0);
}

/// How much coarser than the mesh itself each cluster is. The colors are those of `DebugView::legend`.
@fragment
fn fs_lod(@builtin(position) at: vec4<f32>) -> @location(0) vec4<f32> {
    let seen = textureLoad(visibility, vec2<u32>(at.xy), 0).xy;
    if seen.x == 0u { return vec4<f32>(0.11, 0.12, 0.14, 1.0); }
    let item = visible_clusters[seen.x - 1u];
    let data = cluster_data(item.cluster);
    let t = triangle(item.cluster, data, seen.y);
    let world = instances[item.instance].world;
    let a = to_world(world, position(item.cluster, data, t.vertices.x));
    let b = to_world(world, position(item.cluster, data, t.vertices.y));
    let c = to_world(world, position(item.cluster, data, t.vertices.z));
    let across = cross(b - a, c - a);
    let up = abs(dot(across, normalize(vec3<f32>(0.4, 0.8, 0.45)))) / max(length(across), 1.0e-20);
    var colors = array<vec3<f32>, 8>(
        vec3<f32>(0.99, 0.91, 0.14), vec3<f32>(0.63, 0.85, 0.22), vec3<f32>(0.29, 0.76, 0.43), vec3<f32>(0.12, 0.63, 0.53),
        vec3<f32>(0.15, 0.50, 0.56), vec3<f32>(0.21, 0.36, 0.55), vec3<f32>(0.27, 0.20, 0.49), vec3<f32>(0.40, 0.06, 0.45));
    let level = min((headers[item.cluster].counts >> 16u) & 255u, 7u);
    return vec4<f32>(colors[level] * (0.7 + 0.3 * up), 1.0);
}
