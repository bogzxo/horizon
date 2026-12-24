// kept.wgsl: what a view keeps of its surfaces for the next frame, for passes in which only a part of the pixels works in a
// frame and the others go on with what the same place had before (gi/turns.wgsl, light/bits_turns.wgsl). Goes after
// common.wgsl, and the module declares `view: GpuView`.

/// How far from a surface a place may be to lie on it, in parts of its distance, and in metres.
const OFF = 0.004;
const OFF_NEAR = 0.002;

fn into_square(d: vec3<f32>) -> vec2<f32> {
    let p = d.xy / (abs(d.x) + abs(d.y) + abs(d.z));
    let folded = (1.0 - abs(p.yx)) * select(vec2<f32>(-1.0), vec2<f32>(1.0), p >= vec2<f32>(0.0));
    return select(p, folded, d.z < 0.0);
}
fn out_of_square(square: vec2<f32>) -> vec3<f32> {
    var n = vec3<f32>(square, 1.0 - abs(square.x) - abs(square.y));
    n -= vec3<f32>(select(vec2<f32>(-1.0), vec2<f32>(1.0), n.xy >= vec2<f32>(0.0)) * max(-n.z, 0.0), 0.0);
    return normalize(n);
}

/// A surface as the next frame has to know it: 16 bits of distance along the view, 12 of the normal, 4 of how old what is kept
/// for it is. No surface has the word 0.
fn packed(distance: f32, n: vec3<f32>, age: u32) -> u32 {
    let square = vec2<u32>(clamp((into_square(n) * 0.5 + 0.5) * 63.0 + 0.5, vec2<f32>(0.0), vec2<f32>(63.0)));
    return (pack2x16float(vec2<f32>(min(distance, 60000.0), 0.0)) & 0xffffu) | (square.x << 16u) | (square.y << 22u) | (age << 28u);
}
fn packed_normal(word: u32) -> vec3<f32> {
    return out_of_square(vec2<f32>(vec2<u32>(word >> 16u, word >> 22u) & vec2<u32>(63u)) / 63.0 * 2.0 - 1.0);
}

/// Whether a surface of the last frame is the one that a point `p` with this normal lies on now. What stands still must be
/// there at the distance that the last camera saw the point at. The next pixel of a floor seen at a slant is much farther away
/// and still on it, so what counts is how far it is off the surface.
fn was_here(word: u32, p_now: vec3<f32>, n: vec3<f32>) -> bool {
    let p = p_now + (view.camera_pos - view.prev_camera_pos);
    let expected = (view.prev_view_proj * vec4<f32>(p, 1.0)).w;
    let found = unpack2x16float(word).x;
    if expected <= 0.0 || abs((found / expected - 1.0) * dot(p, n)) > OFF * expected + OFF_NEAR { return false; }
    return abs(found / expected - 1.0) <= 0.25 && dot(packed_normal(word), n) >= 0.9;
}

/// Whether a pixel is one of the 2, 4 or 8 that have their turn in this frame. The order changes from one block of 2 x 2 to the
/// next, or a camera that moves at the pace of the turns would carry a place past every one of them.
fn turn_comes(pixel: vec2<u32>, parts: u32, frame: u32) -> bool {
    if parts == 2u { return ((pixel.x + pixel.y + frame) & 1u) == 0u; }
    let block = pixel >> vec2<u32>(1u);
    if parts == 8u && (((frame >> 2u) + block.x + block.y) & 1u) != 0u { return false; }
    let turn = (frame + block.x * 3u + block.y * 2u + ((block.x * block.y) & 1u)) & 3u;
    return ((pixel.x & 1u) | ((pixel.y & 1u) << 1u)) == turn;
}
/// A frame number for `turn_comes` that goes a step on every eight frames. The jitter of TAA has eight places, and with turns
/// that repeat as often a pixel would work at the same one or two of them for ever.
fn past_the_jitter(frame: u32) -> u32 { return frame + (frame >> 3u); }

/// How far the depth of a pixel may be off the line through two pixels beside it, in parts of it, and how far their normals may
/// differ, before there is an edge.
const EDGE_STEP = 0.001;
const EDGE_TURN = 0.7;
/// Whether the depths on two sides of one say that something ends there. The depth is linear across a plane on the screen.
fn has_step(before: f32, middle: f32, behind: f32) -> bool { return abs(before + behind - 2.0 * middle) > EDGE_STEP * middle; }
