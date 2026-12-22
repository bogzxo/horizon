// reflect.wgsl: screen-space reflections (plan section 7.4). What a smooth surface mirrors comes from the last frame,
// where the screen shows it. Lighting fills the rest from the light probes, and from the sky outside of their volumes.
//
//   cs_near_first, cs_near_next   the pyramid of the nearest depths, which has the layout of the HZB
//   cs_reflect                    one ray a pixel, without noise. A rough surface takes a smaller level of the image
//
// Put it after common.wgsl and trace.wgsl.
@group(0) @binding(0) var<uniform> view: GpuView;
@group(0) @binding(1) var depth: texture_depth_2d;
@group(0) @binding(2) var near_depth: texture_2d<f32>;               // of the passes for it, the level before
@group(0) @binding(3) var near_next: texture_storage_2d<r32float, write>;
@group(0) @binding(4) var gb_normal: texture_2d<u32>;
@group(0) @binding(5) var gb_params: texture_2d<f32>;
@group(0) @binding(6) var motion: texture_2d<u32>;
@group(0) @binding(7) var last: texture_2d<f32>;
/// From half the size on.
@group(0) @binding(8) var last_smaller: texture_2d<f32>;
@group(0) @binding(9) var linear: sampler;
@group(0) @binding(10) var reflections: texture_storage_2d<rgba16float, write>;

/// Rougher surfaces show no picture of what is around them. The first one is where that begins to fade.
const ROUGH_FROM = 0.3;
const ROUGH_TO = 0.4;
const CLASS_UNLIT = 3u;

fn depth_or_far(at: vec2<u32>) -> f32 {
    if any(at >= textureDimensions(depth)) { return 0.0; }
    return textureLoad(depth, at, 0);
}
@compute @workgroup_size(8, 8)
fn cs_near_first(@builtin(global_invocation_id) id: vec3<u32>) {
    let p = id.xy * 2u;
    let near = max(max(depth_or_far(p), depth_or_far(p + vec2<u32>(1u, 0u))),
        max(depth_or_far(p + vec2<u32>(0u, 1u)), depth_or_far(p + vec2<u32>(1u, 1u))));
    textureStore(near_next, id.xy, vec4<f32>(near, 0.0, 0.0, 0.0));
}
@compute @workgroup_size(8, 8)
fn cs_near_next(@builtin(global_invocation_id) id: vec3<u32>) {
    let end = textureDimensions(near_depth) - 1u;
    let p = id.xy * 2u;
    let near = max(
        max(textureLoad(near_depth, min(p, end), 0).x, textureLoad(near_depth, min(p + vec2<u32>(1u, 0u), end), 0).x),
        max(textureLoad(near_depth, min(p + vec2<u32>(0u, 1u), end), 0).x, textureLoad(near_depth, min(p + vec2<u32>(1u, 1u), end), 0).x));
    textureStore(near_next, id.xy, vec4<f32>(near, 0.0, 0.0, 0.0));
}

fn normal_at(pixel: vec2<u32>) -> vec3<f32> {
    let folded = unpack2x16snorm(textureLoad(gb_normal, pixel, 0).x);
    var n = vec3<f32>(folded, 1.0 - abs(folded.x) - abs(folded.y));
    n -= vec3<f32>(select(vec2<f32>(-1.0), vec2<f32>(1.0), n.xy >= vec2<f32>(0.0)) * max(-n.z, 0.0), 0.0);
    return normalize(n);
}

fn mirrored_at(pixel: vec2<u32>) -> vec4<f32> {
    let z = textureLoad(depth, pixel, 0);
    if z <= 0.0 { return vec4<f32>(0.0); }
    let params = textureLoad(gb_params, pixel, 0);
    let roughness = params.x;
    if roughness >= ROUGH_TO || (u32(params.a * 255.0 + 0.5) & 15u) == CLASS_UNLIT { return vec4<f32>(0.0); }
    let ndc = (vec2<f32>(pixel) + 0.5) * view.viewport.zw * vec2<f32>(2.0, -2.0) + vec2<f32>(-1.0, 1.0);
    let at = view.inv_view_proj * vec4<f32>(ndc, z, 1.0);
    let p = at.xyz / at.w;
    let along = vec3<f32>(view.view_proj[0].z, view.view_proj[1].z, view.view_proj[2].z);
    let to_eye = normalize(select(-p, along, (view.flags & VIEW_ORTHO) != 0u));
    let n = normal_at(pixel);
    // As lighting leans it.
    let way = normalize(mix(reflect(-to_eye, n), n, roughness * roughness * 0.5));
    let found = trace(p + n * (0.002 + 0.002 * length(p)), way);
    if found.share <= 0.0 { return vec4<f32>(0.0); }
    let there = min(vec2<u32>(found.pixel), textureDimensions(depth) - 1u);
    // The back of something, of which the screen shows the front.
    if dot(normal_at(there), way) > 0.1 { return vec4<f32>(0.0); }
    let before = found.pixel * view.viewport.zw - unpack2x16float(textureLoad(motion, there, 0).x);
    if any(before <= vec2<f32>(0.0)) || any(before >= vec2<f32>(1.0)) { return vec4<f32>(0.0); }

    let level = log2(max(lobe_pixels(roughness, found.way, metres_of(textureLoad(depth, there, 0))), 1.0));
    var light = textureSampleLevel(last, linear, before, 0.0).rgb;
    if level > 0.0 { light = mix(light, textureSampleLevel(last_smaller, linear, before, max(level - 1.0, 0.0)).rgb, min(level, 1.0)); }
    let share = found.share * (1.0 - smoothstep(ROUGH_FROM, ROUGH_TO, roughness));
    return vec4<f32>(min(light, vec3<f32>(60000.0)) * share, share);
}
@compute @workgroup_size(8, 8)
fn cs_reflect(@builtin(global_invocation_id) id: vec3<u32>) {
    if any(id.xy >= textureDimensions(reflections)) { return; }
    textureStore(reflections, id.xy, mirrored_at(id.xy));
}
