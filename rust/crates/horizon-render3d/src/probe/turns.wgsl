// turns.wgsl (reflections): cs_reflect_turns, in which only a part of the pixels follows a ray in a frame. The others go on with what the
// same place mirrored before. Goes after reflect.wgsl and kept.wgsl.
//
// A ray is always followed where a place moves, where it comes out from behind something, beside an edge, and by everything smooth
// enough to show a picture of what is around it. What is left is dull and stands still, and the light in it is some frames old. While
// anything moves in the world it is one frame old at most, because nobody knows whether the ray would find that thing.
@group(1) @binding(0) var<uniform> turns: ReflectTurns;
/// `reflections` of the frame before.
@group(1) @binding(1) var light_before: texture_2d<f32>;
/// `packed` of kept.wgsl, with the frame in which the ray of a pixel was followed.
@group(1) @binding(2) var surface_before: texture_2d<u32>;
@group(1) @binding(3) var surface_now: texture_storage_2d<r32uint, write>;
/// `goes_on` is 1 for a frame that follows the one before it, and `oldest` is after how many frames light is still good.
struct ReflectTurns { goes_on: u32, oldest: u32, pad0: u32, pad1: u32 }

/// One of how many pixels follows its ray in a frame, 2 or 4. `reflect_turns` in trial.rs.
const TRIAL_REFLECT_TURNS = 0u;
/// How far a mirrored thing may have moved over a surface since the ray was followed, as a part of how wide the surface blurs it.
const BLURRED = 0.25;

/// The pixels of a group that follow a ray, one after the other, so that the work is shared evenly.
var<workgroup> left: atomic<u32>;
var<workgroup> left_over: array<u32, 256>;

struct Surface { p: vec3<f32>, n: vec3<f32>, z: f32 }
fn surface_at(pixel: vec2<u32>) -> Surface {
    let z = textureLoad(depth, pixel, 0);
    if z <= 0.0 { return Surface(vec3<f32>(0.0), vec3<f32>(0.0), 0.0); }
    let ndc = (vec2<f32>(pixel) + 0.5) * view.viewport.zw * vec2<f32>(2.0, -2.0) + vec2<f32>(-1.0, 1.0);
    let at = view.inv_view_proj * vec4<f32>(ndc, z, 1.0);
    return Surface(at.xyz / at.w, normal_at(pixel), z);
}
/// Without a surface the word is 0, which none has.
fn store(pixel: vec2<u32>, s: Surface, light: vec4<f32>, asked: u32) {
    textureStore(reflections, pixel, light);
    var word = 0u;
    if s.z > 0.0 { word = packed((view.view_proj * vec4<f32>(s.p, 1.0)).w, s.n, asked & 15u); }
    textureStore(surface_now, pixel, vec4<u32>(word, 0u, 0u, 0u));
}
fn at_edge(pixel: vec2<u32>, z: f32) -> bool {
    let at = vec2<i32>(pixel);
    if any(at == vec2<i32>(0)) || any(at == vec2<i32>(view.viewport.xy) - 1) { return false; }
    return has_step(textureLoad(depth, at - vec2<i32>(1, 0), 0), z, textureLoad(depth, at + vec2<i32>(1, 0), 0))
        || has_step(textureLoad(depth, at - vec2<i32>(0, 1), 0), z, textureLoad(depth, at + vec2<i32>(0, 1), 0));
}

/// Whether a pixel could go on with older light. The sky has nothing to ask for either.
fn go_on(pixel: vec2<u32>, waits: bool) -> bool {
    let s = surface_at(pixel);
    if s.z <= 0.0 {
        store(pixel, s, vec4<f32>(0.0), 0u);
        return true;
    }
    let params = textureLoad(gb_params, pixel, 0);
    // Nothing to follow, so nothing older is needed either.
    if mirrors_nothing(params) {
        store(pixel, s, vec4<f32>(0.0), view.frame);
        return true;
    }
    if !waits || turns.goes_on == 0u { return false; }
    if params.x < HALF_FROM || (u32(params.a * 255.0 + 0.5) & 15u) == CLASS_FOLIAGE || at_edge(pixel, s.z) { return false; }
    let came = (vec2<f32>(pixel) + 0.5) * view.viewport.zw - moved_at(pixel);
    if any(came < vec2<f32>(0.0)) || any(came >= vec2<f32>(1.0)) { return false; }
    let was = vec2<u32>(came * view.viewport.xy);
    let word = textureLoad(surface_before, was, 0).x;
    let asked = word >> 28u;
    let age = (view.frame - asked) & 15u;
    if word == 0u || age > turns.oldest || !was_here(word, s.p, s.n) { return false; }
    // A place that has moved in the world by itself. was_here only knows how far away the surface is.
    let then = view.prev_view_proj * vec4<f32>(s.p + view.camera_pos - view.prev_camera_pos, 1.0);
    let now = view.view_proj * vec4<f32>(s.p, 1.0);
    let alone = ((now.xy / now.w - view.jitter.xy) - (then.xy / then.w - view.jitter.zw)) * vec2<f32>(0.5, -0.5);
    if any(abs(moved_at(pixel) - alone) * view.viewport.xy > 0.1 + 0.002 * abs(alone) * view.viewport.xy) { return false; }
    // Where the eye only turns, a surface mirrors the same as before. When it goes somewhere, what is mirrored moves over the surface.
    let gone = distance(view.camera_pos, view.prev_camera_pos) * f32(age);
    if gone > BLURRED * params.x * params.x * length(s.p) { return false; }
    store(pixel, s, textureLoad(light_before, was, 0), asked);
    return true;
}

@compute @workgroup_size(8, 8)       // 16 x 16 pixels, 2 x 2 for each invocation
fn cs_reflect_turns(@builtin(workgroup_id) group: vec3<u32>, @builtin(local_invocation_id) local: vec3<u32>, @builtin(local_invocation_index) index: u32) {
    let corner = group.xy * 16u;
    if index == 0u { atomicStore(&left, 0u); }
    workgroupBarrier();
    for (var i = 0u; i < 4u; i++) {
        let place = local.xy * 2u + vec2<u32>(i & 1u, i >> 1u);
        let pixel = corner + place;
        if any(vec2<f32>(pixel) >= view.viewport.xy) { continue; }
        let waits = !turn_comes(pixel, TRIAL_REFLECT_TURNS, past_the_jitter(view.frame));
        if !go_on(pixel, waits) { left_over[atomicAdd(&left, 1u)] = place.x | (place.y << 4u); }
    }
    workgroupBarrier();
    let count = atomicLoad(&left);
    for (var at = index; at < count; at += 64u) {
        let pixel = corner + vec2<u32>(left_over[at] & 15u, left_over[at] >> 4u);
        store(pixel, surface_at(pixel), mirrored_at(pixel), view.frame);
    }
}
