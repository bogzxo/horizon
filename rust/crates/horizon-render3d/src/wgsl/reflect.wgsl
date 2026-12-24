// reflect.wgsl: screen-space reflections (plan section 7.4). What a smooth surface mirrors comes from the last frame,
// where the screen shows it, and what is off the screen from the boxes with a reflection probe. Lighting fills the rest from
// the light probes, and from the sky outside of their volumes.
//
//   cs_near_first, cs_near_next   the pyramid of the nearest depths, which has the layout of the HZB
//   cs_reflect                    one ray a pixel, without noise. A rough surface takes a smaller level of the image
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
/// The nearest depth of the last frame in every two by two pixels, 0 where there is none.
@group(0) @binding(12) var last_near: texture_2d<f32>;
/// Lux from the light probes, and in alpha the share of the sky. One texel where nobody has filled it.
@group(0) @binding(13) var indirect_map: texture_2d<f32>;

/// Rougher surfaces show no picture of what is around them. The first one is where that begins to fade.
const ROUGH_FROM = 0.3;
const ROUGH_TO = 0.4;
/// The same for the boxes. From there on the light probes say as much.
const BOXED_FROM = 0.6;
const BOXED_TO = 0.9;
const CLASS_UNLIT = 3u;
const LUMA = vec3<f32>(0.2126, 0.7152, 0.0722);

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

/// Whether something else stood in front of a place in the last frame, so that its picture shows that instead. `before` is
/// where the place was on the screen then. Things that stand still are far more common than ones that go away from the eye, so
/// how far it was is worked out from the camera alone.
fn was_covered(there: vec2<u32>, before: vec2<f32>) -> bool {
    let ndc = (vec2<f32>(there) + 0.5) * view.viewport.zw * vec2<f32>(2.0, -2.0) + vec2<f32>(-1.0, 1.0);
    let at = view.inv_view_proj * vec4<f32>(ndc, max(textureLoad(depth, there, 0), 1.0e-9), 1.0);
    let then = view.prev_view_proj * vec4<f32>(at.xyz / at.w + view.camera_pos - view.prev_camera_pos, 1.0);
    let distance = metres_of(then.z / then.w);
    let texel = min(vec2<u32>(before * view.viewport.xy) / 2u, textureDimensions(last_near) - 1u);
    let nearest = textureLoad(last_near, texel, 0).x;
    return nearest > 0.0 && distance - metres_of(nearest) > THICK + THICK_FAR * distance;
}

/// How far a place has gone over the screen since the last frame, in shares of its size.
fn moved_at(there: vec2<u32>) -> vec2<f32> { return unpack2x16float(textureLoad(motion, there, 0).x); }

/// The nearest place that the last frame shows of what is `there` now, where that was behind the thing which mirrors it. It
/// lies on the side from which that thing came, as far as it has moved, and a little further, as `last_near` is coarse.
/// Negative if it isn't the same surface or was hidden as well.
fn beside_cover(found: vec2<f32>, there: vec2<u32>, own: vec2<f32>) -> vec2<f32> {
    let across = (own - moved_at(there)) * view.viewport.xy;
    let far = length(across);
    if far < 0.5 { return vec2<f32>(-1.0); }
    let next = found - across * (1.0 + 3.0 / far);
    if any(next < vec2<f32>(0.0)) || any(next >= view.viewport.xy) { return vec2<f32>(-1.0); }
    let place = vec2<u32>(next);
    let distance = metres_of(textureLoad(depth, there, 0));
    if abs(metres_of(textureLoad(depth, place, 0)) - distance) > THICK + 0.1 * distance { return vec2<f32>(-1.0); }
    let before = next * view.viewport.zw - moved_at(place);
    if any(before <= vec2<f32>(0.0)) || any(before >= vec2<f32>(1.0)) || was_covered(place, before) { return vec2<f32>(-1.0); }
    return before;
}

/// What a ray over the screen finds, times how sure it is, which is in alpha. `own` is how far the mirror has moved.
fn on_screen(p: vec3<f32>, n: vec3<f32>, way: vec3<f32>, roughness: f32, own: vec2<f32>) -> vec4<f32> {
    if roughness >= ROUGH_TO || textureDimensions(last).x == 1u { return vec4<f32>(0.0); }
    let found = trace(p + n * (0.002 + 0.002 * length(p)), way);
    if found.share <= 0.0 { return vec4<f32>(0.0); }
    let there = min(vec2<u32>(found.pixel), textureDimensions(depth) - 1u);
    // The back of something, of which the screen shows the front.
    if dot(normal_at(there), way) > 0.1 { return vec4<f32>(0.0); }
    var before = found.pixel * view.viewport.zw - moved_at(there);
    if any(before <= vec2<f32>(0.0)) || any(before >= vec2<f32>(1.0)) { return vec4<f32>(0.0); }

    if was_covered(there, before) {
        before = beside_cover(found.pixel, there, own);
        // Lighting fills in what a box or the light probes know.
        if before.x < 0.0 { return vec4<f32>(0.0); }
    }
    let level = log2(max(lobe_pixels(roughness, found.way, metres_of(textureLoad(depth, there, 0))), 1.0));
    var light = textureSampleLevel(last, linear, before, 0.0).rgb;
    if level > 0.0 { light = mix(light, textureSampleLevel(last_smaller, linear, before, max(level - 1.0, 0.0)).rgb, min(level, 1.0)); }
    let share = found.share * (1.0 - smoothstep(ROUGH_FROM, ROUGH_TO, roughness));
    return vec4<f32>(min(light, vec3<f32>(60000.0)) * share, share);
}

/// The most that a rough surface may send back of what is around it, as brightness, by the light that arrives at its place. A
/// box doesn't know what stands between the surface and the wall it looks up, so a wall in a dark corner mirrored the bright
/// windows of the room. But no light comes back that didn't arrive: the lobe takes the brightness from each way with a weight,
/// and arriving light counts it with the cosine, so the lobe can't get more than the largest part of the two. A smooth surface
/// may see one small bright thing, and for it this is so much that it says nothing.
fn most_here(pixel: vec2<u32>, cosine: f32, roughness: f32) -> f32 {
    if textureDimensions(indirect_map).x <= 1u { return 1.0e9; }
    let found = textureLoad(indirect_map, pixel, 0);
    // The box leaves the sky out, and so does this.
    let lux = dot(found.rgb, LUMA) * (1.0 - found.a);
    let a = max(roughness * roughness, 1.0e-3);
    return lux / (4.0 * 3.14159265 * a * a * max(cosine, 0.1));
}

fn mirrored_at(pixel: vec2<u32>) -> vec4<f32> {
    let z = textureLoad(depth, pixel, 0);
    if z <= 0.0 { return vec4<f32>(0.0); }
    let params = textureLoad(gb_params, pixel, 0);
    let roughness = params.x;
    let boxed = reflection_boxes.count != 0u;
    if roughness >= select(ROUGH_TO, BOXED_TO, boxed) || (u32(params.a * 255.0 + 0.5) & 15u) == CLASS_UNLIT { return vec4<f32>(0.0); }
    let place = (vec2<f32>(pixel) + 0.5) * view.viewport.zw;
    let at = view.inv_view_proj * vec4<f32>(place * vec2<f32>(2.0, -2.0) + vec2<f32>(-1.0, 1.0), z, 1.0);
    let p = at.xyz / at.w;
    let along = vec3<f32>(view.view_proj[0].z, view.view_proj[1].z, view.view_proj[2].z);
    let to_eye = normalize(select(-p, along, (view.flags & VIEW_ORTHO) != 0u));
    let n = normal_at(pixel);
    // As lighting leans it.
    let way = normalize(mix(reflect(-to_eye, n), n, roughness * roughness * 0.5));
    var light = on_screen(p, n, way, roughness, moved_at(pixel));
    if boxed && light.a < 1.0 {
        // A picture from the middle of the room knows nothing of the dark below a cupboard, so it is dimmed there, as lighting
        // dims the sky.
        let open = params.y * (1.0 - textureSampleLevel(occlusion_map, linear, place, 0.0).a);
        let clear = clamp(pow(max(dot(n, to_eye), 0.0) + open, exp2(-16.0 * roughness - 1.0)) - 1.0 + open, 0.0, 1.0);
        let found = boxed_light(p, way, roughness, linear);
        let bright = min(most_here(pixel, dot(n, way), roughness) / max(dot(found.rgb, LUMA), 1.0e-6), 1.0);
        let known = found * (1.0 - smoothstep(BOXED_FROM, BOXED_TO, roughness)) * (1.0 - light.a);
        light += vec4<f32>(known.rgb * clear * bright, known.a);
    }
    return light;
}
@compute @workgroup_size(8, 8)
fn cs_reflect(@builtin(global_invocation_id) id: vec3<u32>) {
    if any(id.xy >= textureDimensions(reflections)) { return; }
    textureStore(reflections, id.xy, mirrored_at(id.xy));
}
