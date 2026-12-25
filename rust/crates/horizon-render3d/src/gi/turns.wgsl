// turns.wgsl: the indirect light of every pixel, for which only a part of the pixels asks the probes in a frame. The others go on
// with what the same place had in the frame before. Goes after lookup.wgsl and kept.wgsl.
//
// The light of probes changes slowly and is the same for a place from wherever it is seen, so light that is some frames old is
// right. Where nothing moves, each pixel has light of its own, found at its own place. A place that wasn't seen a frame ago, or
// whose light is too old, asks at once. So nothing is ever guessed from neighbours.
//
// Under a camera that stands still a pixel goes on with what is in its own place already, and nothing is written for it.
@group(0) @binding(8) var motion: texture_2d<u32>;
@group(0) @binding(9) var light_before: texture_2d<f32>;
@group(0) @binding(10) var surface_before: texture_2d<u32>;
/// Of this frame, and before a pixel has written its own under a camera that stands still, of the frame before.
@group(0) @binding(11) var surface_now: texture_storage_2d<r32uint, read_write>;

/// One of how many pixels asks in a frame, 2 or 4. `share_part` in trial.rs.
const TRIAL_SHARE_PART = 4u;
/// Frames after which light is too old, at most 15. `share_age` in trial.rs.
const TRIAL_SHARE_AGE = 8u;
/// Whether pixels beside the edge of something always ask, and turns go past the places of the jitter. With 2 they go on with light
/// that is one frame old, so they ask in every second frame. `share_edges` in trial.rs. A pixel there has one surface with one place of the jitter and another one with the next, and with the light of one of them for
/// eight frames there were dark dots along edges.
const TRIAL_SHARE_EDGES = 1u;

/// Of the 16 x 16 pixels of a group, those that have to ask for themselves, one after the other. So the work is shared evenly.
var<workgroup> left: atomic<u32>;
var<workgroup> left_over: array<u32, 256>;

/// `asked` is the frame in which the light was found, of which 4 bits are kept.
fn store(pixel: vec2<u32>, s: Surface, light: vec4<f32>, asked: u32) {
    textureStore(indirect, pixel, light);
    // Without a surface the distance is 0, which no place has.
    var word = 0u;
    if s.seen { word = packed(view.near / s.z, s.n, asked & 15u); }
    textureStore(surface_now, pixel, vec4<u32>(word, 0u, 0u, 0u));
}

fn ask(pixel: vec2<u32>) {
    let s = surface_at(pixel);
    var light = vec4<f32>(0.0);
    if s.seen { light = light_of(pixel, s); }
    store(pixel, s, light, view.frame);
}

/// Whether the light of the probes changes at a place from the last frame to this one, and not bit by bit.
fn light_jumps(p: vec3<f32>) -> bool {
    for (var i = 0u; i < min(probe_volumes.jumps, 8u); i++) {
        let around = probe_volumes.jump_boxes[i];
        if all(p >= around.low) && all(p <= around.high) { return true; }
    }
    return false;
}

/// Whether the pixel could go on with older light.
fn go_on(pixel: vec2<u32>) -> bool {
    let s = surface_at(pixel);
    let still = probe_volumes.goes_on == 2.0;
    if !s.seen {
        if !still || textureLoad(surface_now, pixel).x != 0u { store(pixel, s, vec4<f32>(0.0), 0u); }
        return true;
    }
    if probe_volumes.goes_on == 0.0 || light_jumps(s.p) { return false; }
    let came = (vec2<f32>(pixel) + 0.5) * view.viewport.zw - unpack2x16float(textureLoad(motion, pixel, 0).x);
    if any(came < vec2<f32>(0.0)) || any(came >= vec2<f32>(1.0)) { return false; }
    let was = vec2<u32>(came * view.viewport.xy);
    var word: u32;
    if still {
        // Something moves here, and its former place may have been written by now.
        if any(was != pixel) { return false; }
        word = textureLoad(surface_now, pixel).x;
    } else {
        word = textureLoad(surface_before, was, 0).x;
    }
    let asked = word >> 28u;
    let age = (view.frame - asked) & 15u;
    if age >= TRIAL_SHARE_AGE || !was_here(word, s.p, s.n) { return false; }
    if TRIAL_SHARE_EDGES != 0u && age >= TRIAL_SHARE_EDGES && at_edge(pixel, s) { return false; }
    if !still { store(pixel, s, textureLoad(light_before, was, 0), asked); }
    return true;
}

/// Whether another surface begins beside a pixel.
fn at_edge(pixel: vec2<u32>, s: Surface) -> bool {
    let at = vec2<i32>(pixel);
    let last = vec2<i32>(view.viewport.xy) - 1;
    let sides = array<vec2<i32>, 4>(max(at - vec2<i32>(1, 0), vec2<i32>(0)), min(at + vec2<i32>(1, 0), last), max(at - vec2<i32>(0, 1), vec2<i32>(0)),
        min(at + vec2<i32>(0, 1), last));
    if any(at == vec2<i32>(0)) || any(at == last) { return false; }
    if has_step(textureLoad(depth, sides[0], 0), s.z, textureLoad(depth, sides[1], 0))
        || has_step(textureLoad(depth, sides[2], 0), s.z, textureLoad(depth, sides[3], 0)) { return true; }
    let a = out_of_square(unpack2x16snorm(textureLoad(gb_normal, sides[0], 0).x));
    let b = out_of_square(unpack2x16snorm(textureLoad(gb_normal, sides[1], 0).x));
    let c = out_of_square(unpack2x16snorm(textureLoad(gb_normal, sides[2], 0).x));
    let d = out_of_square(unpack2x16snorm(textureLoad(gb_normal, sides[3], 0).x));
    return min(min(dot(a, s.n), dot(b, s.n)), min(dot(c, s.n), dot(d, s.n))) < EDGE_TURN;
}

/// Whether a pixel asks in this frame.
fn has_turn(pixel: vec2<u32>) -> bool {
    return turn_comes(pixel, TRIAL_SHARE_PART, select(view.frame, past_the_jitter(view.frame), TRIAL_SHARE_EDGES != 0u));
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
