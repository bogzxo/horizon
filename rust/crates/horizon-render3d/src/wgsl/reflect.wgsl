// reflect.wgsl: screen-space reflections (plan section 7.4). What a smooth surface mirrors comes from the last frame,
// where the screen shows it, and what is off the screen from the boxes with a reflection probe. Lighting fills the rest from
// the light probes, and from the sky outside of their volumes.
//
//   cs_near_first, cs_near_next   the pyramid of the nearest depths, which has the layout of the HZB
//   cs_reflect_rough              one ray for four pixels of a surface that shows no sharp picture anyway
//   cs_reflect                    one ray a pixel for the smooth ones, without noise. A rough surface takes a smaller level
//                                 of the image
//
// Put it after common.wgsl, trace.wgsl and boxes.wgsl.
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
@group(0) @binding(11) var occlusion_map: texture_2d<f32>;
/// Of `cs_reflect_rough`: texel i belongs to pixel 2 i. Alpha is below 0 where no ray went out.
@group(0) @binding(12) var rough_ones: texture_2d<f32>;

/// Rougher surfaces show no picture of what is around them. The first one is where that begins to fade.
const ROUGH_FROM = 0.3;
const ROUGH_TO = 0.4;
/// From here on four pixels share a ray.
const SHARED_FROM = 0.2;
/// The same for the boxes. From there on the light probes say as much.
const BOXED_FROM = 0.6;
const BOXED_TO = 0.9;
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

/// What a ray over the screen finds, times how sure it is, which is in alpha.
fn on_screen(p: vec3<f32>, n: vec3<f32>, way: vec3<f32>, roughness: f32) -> vec4<f32> {
    if roughness >= ROUGH_TO || textureDimensions(last).x == 1u { return vec4<f32>(0.0); }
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

struct Mirror {
    p: vec3<f32>,
    n: vec3<f32>,
    to_eye: vec3<f32>,
    way: vec3<f32>,
}
fn mirror_at(pixel: vec2<u32>, z: f32, roughness: f32) -> Mirror {
    let place = (vec2<f32>(pixel) + 0.5) * view.viewport.zw;
    let at = view.inv_view_proj * vec4<f32>(place * vec2<f32>(2.0, -2.0) + vec2<f32>(-1.0, 1.0), z, 1.0);
    let p = at.xyz / at.w;
    let along = vec3<f32>(view.view_proj[0].z, view.view_proj[1].z, view.view_proj[2].z);
    let to_eye = normalize(select(-p, along, (view.flags & VIEW_ORTHO) != 0u));
    let n = normal_at(pixel);
    // As lighting leans it.
    return Mirror(p, n, to_eye, normalize(mix(reflect(-to_eye, n), n, roughness * roughness * 0.5)));
}

@compute @workgroup_size(8, 8)
fn cs_reflect_rough(@builtin(global_invocation_id) id: vec3<u32>) {
    if any(id.xy >= textureDimensions(reflections)) { return; }
    let pixel = id.xy * 2u;
    var light = vec4<f32>(0.0, 0.0, 0.0, -1.0);
    let z = textureLoad(depth, pixel, 0);
    let params = textureLoad(gb_params, pixel, 0);
    if z > 0.0 && params.x >= SHARED_FROM && params.x < ROUGH_TO && (u32(params.a * 255.0 + 0.5) & 15u) != CLASS_UNLIT {
        let mirror = mirror_at(pixel, z, params.x);
        light = on_screen(mirror.p, mirror.n, mirror.way, params.x);
    }
    textureStore(reflections, id.xy, light);
}
/// What the rays around a pixel have found, as far as they went out from the same surface. Alpha is below 0 if none did.
fn shared_at(pixel: vec2<u32>, z: f32, n: vec3<f32>) -> vec4<f32> {
    var sum = vec4<f32>(0.0);
    var weight = 0.0;
    for (var i = 0u; i < 4u; i++) {
        let odd = pixel & vec2<u32>(1u);
        let corner = vec2<u32>(i & 1u, i >> 1u);
        // Halfway between two of them, or on one.
        if any(corner > odd) { continue; }
        let texel = pixel / 2u + corner;
        if any(texel >= textureDimensions(rough_ones)) { continue; }
        let light = textureLoad(rough_ones, texel, 0);
        if light.a < 0.0 || abs(textureLoad(depth, texel * 2u, 0) - z) > 0.04 * z || dot(normal_at(texel * 2u), n) < 0.99 { continue; }
        sum += light;
        weight += 1.0;
    }
    return select(vec4<f32>(-1.0), sum / weight, weight > 0.0);
}

fn mirrored_at(pixel: vec2<u32>) -> vec4<f32> {
    let z = textureLoad(depth, pixel, 0);
    if z <= 0.0 { return vec4<f32>(0.0); }
    let params = textureLoad(gb_params, pixel, 0);
    let roughness = params.x;
    let boxed = reflection_boxes.count != 0u;
    if roughness >= select(ROUGH_TO, BOXED_TO, boxed) || (u32(params.a * 255.0 + 0.5) & 15u) == CLASS_UNLIT { return vec4<f32>(0.0); }
    let mirror = mirror_at(pixel, z, roughness);
    let n = mirror.n;
    var light = vec4<f32>(-1.0);
    if roughness >= SHARED_FROM && roughness < ROUGH_TO && textureDimensions(last).x > 1u { light = shared_at(pixel, z, n); }
    if light.a < 0.0 { light = on_screen(mirror.p, n, mirror.way, roughness); }
    if boxed && light.a < 1.0 {
        // A picture from the middle of the room knows nothing of the dark below a cupboard, so it is dimmed there, as lighting
        // dims the sky.
        let open = params.y * (1.0 - textureSampleLevel(occlusion_map, linear, (vec2<f32>(pixel) + 0.5) * view.viewport.zw, 0.0).a);
        let clear = clamp(pow(max(dot(n, mirror.to_eye), 0.0) + open, exp2(-16.0 * roughness - 1.0)) - 1.0 + open, 0.0, 1.0);
        let known = boxed_light(mirror.p, mirror.way, roughness, linear) * (1.0 - smoothstep(BOXED_FROM, BOXED_TO, roughness)) * (1.0 - light.a);
        light += vec4<f32>(known.rgb * clear, known.a);
    }
    return light;
}
@compute @workgroup_size(8, 8)
fn cs_reflect(@builtin(global_invocation_id) id: vec3<u32>) {
    if any(id.xy >= textureDimensions(reflections)) { return; }
    textureStore(reflections, id.xy, mirrored_at(id.xy));
}
