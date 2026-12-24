// turns.wgsl: the indirect light of every pixel, for which only a part of the pixels asks the probes in a frame. The others go on
// with what the same place had in the frame before. Goes after lookup.wgsl.
//
// The light of probes changes slowly and is the same for a place from wherever it is seen, so light that is some frames old is
// right. Where nothing moves, each pixel has light of its own, found at its own place. A place that wasn't seen a frame ago, or
// whose light is too old, asks at once. So nothing is ever guessed from neighbours.
@group(0) @binding(8) var motion: texture_2d<u32>;
@group(0) @binding(9) var light_before: texture_2d<f32>;
@group(0) @binding(10) var surface_before: texture_2d<u32>;
@group(0) @binding(11) var light_now: texture_storage_2d<rgba16float, write>;
@group(0) @binding(12) var surface_now: texture_storage_2d<r32uint, write>;

/// One of how many pixels asks in a frame, 2 or 4. `share_part` in trial.rs.
const TRIAL_SHARE_PART = 4u;
/// Frames after which light is too old, at most 15. `share_age` in trial.rs.
const TRIAL_SHARE_AGE = 8u;
/// How far from a surface a place may be to lie on it, in parts of its distance, and in metres.
const OFF = 0.004;
const OFF_NEAR = 0.002;

/// Of the 16 x 16 pixels of a group, those that have to ask for themselves, one after the other. So the work is shared evenly.
var<workgroup> left: atomic<u32>;
var<workgroup> left_over: array<u32, 256>;

/// A surface as the next frame has to know it: 16 bits of distance along the view, 12 of the normal, 4 of how old its light is.
fn packed(distance: f32, n: vec3<f32>, age: u32) -> u32 {
    let square = vec2<u32>(clamp((to_square(n) * 0.5 + 0.5) * 63.0 + 0.5, vec2<f32>(0.0), vec2<f32>(63.0)));
    return (pack2x16float(vec2<f32>(min(distance, 60000.0), 0.0)) & 0xffffu) | (square.x << 16u) | (square.y << 22u) | (age << 28u);
}
fn packed_normal(word: u32) -> vec3<f32> {
    let square = vec2<f32>(vec2<u32>(word >> 16u, word >> 22u) & vec2<u32>(63u)) / 63.0 * 2.0 - 1.0;
    var n = vec3<f32>(square, 1.0 - abs(square.x) - abs(square.y));
    n -= vec3<f32>(select(vec2<f32>(-1.0), vec2<f32>(1.0), n.xy >= vec2<f32>(0.0)) * max(-n.z, 0.0), 0.0);
    return normalize(n);
}

fn store(pixel: vec2<u32>, s: Surface, light: vec4<f32>, age: u32) {
    textureStore(indirect, pixel, light);
    textureStore(light_now, pixel, light);
    // Without a surface the distance is 0, which no place has.
    var word = 0u;
    if s.seen { word = packed(view.near / s.z, s.n, age); }
    textureStore(surface_now, pixel, vec4<u32>(word, 0u, 0u, 0u));
}

fn ask(pixel: vec2<u32>) {
    let s = surface_at(pixel);
    var light = vec4<f32>(0.0);
    if s.seen { light = light_of(pixel, s); }
    store(pixel, s, light, 0u);
}

/// Whether the pixel could go on with older light.
fn go_on(pixel: vec2<u32>) -> bool {
    let s = surface_at(pixel);
    if !s.seen { store(pixel, s, vec4<f32>(0.0), 0u); return true; }
    if probe_volumes.goes_on == 0.0 { return false; }
    let came = (vec2<f32>(pixel) + 0.5) * view.viewport.zw - unpack2x16float(textureLoad(motion, pixel, 0).x);
    if any(came < vec2<f32>(0.0)) || any(came >= vec2<f32>(1.0)) { return false; }
    let was = vec2<u32>(came * view.viewport.xy);
    let word = textureLoad(surface_before, was, 0).x;
    let age = (word >> 28u) + 1u;
    if age >= TRIAL_SHARE_AGE { return false; }
    // The place as the camera of the last frame saw it. What stands still must be there at that distance. The next pixel of a
    // floor seen at a slant is much farther away and still on it, so what counts is how far it is off the surface.
    let p = s.p + (view.camera_pos - view.prev_camera_pos);
    let expected = (view.prev_view_proj * vec4<f32>(p, 1.0)).w;
    let found = unpack2x16float(word).x;
    if expected <= 0.0 || abs((found / expected - 1.0) * dot(p, s.n)) > OFF * expected + OFF_NEAR { return false; }
    if abs(found / expected - 1.0) > 0.25 || dot(packed_normal(word), s.n) < 0.9 { return false; }
    store(pixel, s, textureLoad(light_before, was, 0), age);
    return true;
}

/// Whether a pixel asks in this frame. The order changes from one block of 2 x 2 to the next, or a camera that moves at the pace
/// of the turns would carry a place past every one of them.
fn has_turn(pixel: vec2<u32>) -> bool {
    if TRIAL_SHARE_PART == 2u { return ((pixel.x + pixel.y + view.frame) & 1u) == 0u; }
    let block = pixel >> vec2<u32>(1u);
    let turn = (view.frame + block.x * 3u + block.y * 2u + ((block.x * block.y) & 1u)) & 3u;
    return ((pixel.x & 1u) | ((pixel.y & 1u) << 1u)) == turn;
}

@compute @workgroup_size(8, 8)       // 16 x 16 pixels, 2 x 2 for each invocation
fn cs_light_turns(@builtin(workgroup_id) group: vec3<u32>, @builtin(local_invocation_id) local: vec3<u32>, @builtin(local_invocation_index) index: u32) {
    let corner = group.xy * 16u;
    for (var i = 0u; i < 4u; i++) {
        let place = local.xy * 2u + vec2<u32>(i & 1u, i >> 1u);
        let pixel = corner + place;
        if any(vec2<f32>(pixel) >= view.viewport.xy) { continue; }
        if has_turn(pixel) || !go_on(pixel) { left_over[atomicAdd(&left, 1u)] = place.x | (place.y << 4u); }
    }
    workgroupBarrier();
    let count = atomicLoad(&left);
    for (var at = index; at < count; at += 64u) {
        let place = left_over[at];
        ask(corner + vec2<u32>(place & 15u, place >> 4u));
    }
}
