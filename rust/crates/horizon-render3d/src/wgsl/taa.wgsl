// taa.wgsl: cs_taa mixes each frame into the ones before it (plan section 7.6). The view moves by a part of a pixel from
// frame to frame, so the mean of the last frames is a picture with many samples a pixel.
//
// The mixing is done on light that a simple curve has brought below 1, or the sun beside a leaf would never have a smooth
// edge (Karis 2014). The curve is near to what a display shows, because the eye judges an edge there: the mean of plain
// light is too bright. The history keeps light as it is. Its alpha holds `State`. Put it after common.wgsl and state.wgsl.
@group(0) @binding(0) var<uniform> view: GpuView;
@group(0) @binding(1) var<uniform> inputs: PostInputs;
@group(0) @binding(2) var<storage, read> adapted: Adapted;
@group(0) @binding(3) var color: texture_2d<f32>;
@group(0) @binding(4) var depth: texture_depth_2d;
@group(0) @binding(5) var motion: texture_2d<u32>;
@group(0) @binding(6) var history: texture_2d<f32>;
@group(0) @binding(7) var linear: sampler;
@group(0) @binding(8) var resolved: texture_storage_2d<rgba16float, write>;
/// How much of a pixel are particles, one texel without any.
@group(0) @binding(9) var fresh: texture_2d<f32>;
@group(0) @binding(10) var gb_params: texture_2d<f32>;

const BRIGHTEST = 60000.0;
/// Frames that count, for what stands still, and for what creeps by an eighth of a pixel. Every reading between two pixels
/// blurs the history. From a pixel a frame on, those that count are the ones in which something came `TRIAL_WALK_FRAMES`
/// pixels far, as light and shadow glide over what moves. That is `walk_frames` in trial.rs.
const STILL = 40.0;
const CREEPING = 5.0;
const TRIAL_WALK_FRAMES = 2.0;
/// Whether the history is read with a filter of 6 x 6 pixels, `sharp_past` there. It keeps fine lines over many frames, where the
/// one of 4 x 4 blurs them or makes them stand out more and more.
const TRIAL_SHARP_PAST = 0u;
/// How `has_left` gets at the pixels around, `left_tiles` there. 0: each pixel reads its own from the textures. 1: a group reads all of
/// them once. 2: only a group with a pixel that asks does. The picture stays the same.
const TRIAL_LEFT_TILES = 0u;
/// Pixels that the motions around may differ by until nothing of the history counts.
const APART = 2.0;
/// Deviations of the pixels around that the history may be away from their mean.
const SPREAD = 1.25;
/// How much of a jump the history may stay away from the pixels around, and for how many frames. The jitter repeats then.
const KNOWN = 1.5;
const KNOWN_FRAMES = 8u;
/// The share of the mean jump that a pixel has to stand out by to count as the same as before, and what is a large one.
const SAME = 0.5;
const LARGE = 0.01;
/// Of the mean jump: below it a pixel has nothing that `has_left` could forget. It is just above the seventh of the `JUMPS`, where
/// rounding holds the jump, or every pixel that jumped once would look around in each frame from then on. By how many mean jumps something that was there in
/// all eight places of the jitter has to differ from what is there now, for the pixel itself and for the one beside it. One
/// that seven of the eight show differs by seven.
const SMALL = 0.008;
const GONE_HERE = 2.0;
const GONE_BESIDE = 12.0;
/// Added to the root of the mean jump of the one beside it. The mean has fallen the furthest right before the jitter leaves a bar
/// thinner than half a pixel out again, and without this the bar counted as gone then and flickered.
const GONE_ROOT = 0.022;
/// What a change of the light may do without anything having gone.
const GONE_LEAST = 0.02;
/// Of two colours, one is at least half their distance from the mean. This leaves some room.
const GONE_SHARE = 0.45;
/// How much darker than all pixels around the history has to be for a bolt of lightning to have lit the sky there.
const BOLT_STEP = 0.01;
/// Of the cubic filter that reads the history. 0.5 is Catmull-Rom, and more makes up for what each reading blurs, which
/// only a short history bears.
const SHARP = 0.5;
const SHARP_MOVING = 0.75;
/// The share of the history that stays where a particle covers the whole pixel. They have no motion of their own, and a drop of
/// rain is there for one frame, which a long mean would swallow.
const TRIAL_PARTICLE_PAST = 0.25;

/// Hair that moves. A strand thinner than a pixel is in some of eight frames only, so more frames count than elsewhere, the history may
/// be further from the pixels around, and a share of those is mixed into the new sample.
const HAIR_FRAMES = 14.0;
const HAIR_SPREAD = 2.2;
const HAIR_AROUND = 0.65;
/// `SHARP` for hair that moves by this many pixels in a frame or more. The usual one makes the noise at its edge stand out as dots.
const HAIR_SOFT = 0.2;
const HAIR_SOFT_SPEED = 4.0;
/// The share of the history that hair keeps in front of something that moves another way. Between its strands both are seen, so there
/// is no edge that the history could be on the wrong side of.
const HAIR_LOOSE = 0.85;
/// Hair that moves with fewer frames of history than this takes more of the 5 x 5 pixels around.
const HAIR_SETTLED = 6.0;

const ROW = 10u;
/// Luma and two chromas, and the depth. Half floats would take everything far brighter than white for the brightest.
var<workgroup> near: array<vec4<f32>, 100>;
/// As the texture holds it.
var<workgroup> near_motion: array<u32, 100>;
const TRIAL_TAA_CHANNELS = 0u;
var<workgroup> channels: array<vec3<f32>, 100>;
var<workgroup> velocity: array<vec2<f32>, 100>;

/// How far the history of hair at rest may be from the pixels around, on the curve of the image from 0 to 1. The end of a lock has
/// strands in a few of its pixels only, and in many frames none of them is near. The history is right then, and the frame isn't.
const HAIR_KNOWN = 0.4;
/// How fast that ends with the motion of the hair: at one pixel in this many frames nothing is left of it.
const HAIR_LEAVES = 3.0;

/// Whether a pixel is hair, how many pixels that moves in a frame, and its depth. Nothing writes the class of the sky, so hair that went by
/// is still in there.
fn strand_at(at: vec2<i32>) -> vec3<f32> {
    if (u32(textureLoad(gb_params, at, 0).a * 255.0 + 0.5) & 15u) != CLASS_HAIR { return vec3<f32>(0.0); }
    let deep = textureLoad(depth, at, 0);
    if deep <= 0.0 { return vec3<f32>(0.0); }
    return vec3<f32>(1.0, length(unpack2x16float(textureLoad(motion, at, 0).r) * view.viewport.xy), deep);
}

/// The way to one of the sixteen pixels around the 3 x 3 in the middle.
fn ring(i: i32) -> vec2<i32> {
    let along = i % 4 - 2;
    return array(vec2<i32>(along, -2), vec2<i32>(2, along), vec2<i32>(-along, 2), vec2<i32>(-2, -along))[i / 4];
}

/// 1 between strands of hair and 0 where none is within two pixels, how fast the fastest of them moves, and where the nearest is.
struct Around { strands: f32, speed: f32, nearest: f32, at: vec2<i32> }
fn hair_around(pixel: vec2<i32>, size: vec2<i32>) -> Around {
    let from_left = pixel + 2 - vec2<i32>(inputs.hair.xy);
    if inputs.hair.z == 0u || any(from_left < vec2<i32>(0)) || any(from_left > vec2<i32>(inputs.hair.zw) + 3) { return Around(0.0, 0.0, 0.0, pixel); }
    var strands = 0.0;
    var speed = 0.0;
    var nearest = 0.0;
    var place = pixel;
    for (var i = 0; i < 9; i++) {
        let at = clamp(pixel + vec2<i32>(i % 3, i / 3) - 1, vec2<i32>(0), size - 1);
        let its = strand_at(at);
        strands += its.x;
        speed = max(speed, its.y);
        if its.z > nearest {
            nearest = its.z;
            place = at;
        }
    }
    if strands >= 1.5 { return Around(1.0, speed, nearest, place); }
    for (var i = 0; i < 16; i++) {
        let at = clamp(pixel + ring(i), vec2<i32>(0), size - 1);
        let its = strand_at(at);
        strands += its.x;
        speed = max(speed, its.y);
        if its.z > nearest {
            nearest = its.z;
            place = at;
        }
    }
    return Around(min(strands / 1.5, 1.0), speed, nearest, place);
}

fn movement(i: u32) -> vec2<f32> {
    if TRIAL_TAA_CHANNELS != 0u { return velocity[i]; }
    return unpack2x16float(near_motion[i]);
}

fn sample_channels(i: u32) -> vec3<f32> {
    if TRIAL_TAA_CHANNELS != 0u { return channels[i]; }
    return to_channels(near[i].xyz);
}
const WIDE = 12u;
/// Of the group and the two pixels around it, what they show now and `gone`. Only with `TRIAL_LEFT_TILES`.
var<workgroup> near_gone: array<vec4<f32>, 144>;
/// Whether a pixel of the group asks for them.
var<workgroup> asked: atomic<u32>;

/// Luma and two chromas, of light below 1.
fn into_curve(c: vec3<f32>, exposure: f32) -> vec3<f32> {
    let light = c * exposure;
    return from_channels(sqrt(light / (1.0 + light)));
}
/// Red, green and blue on the curve as brightness and two differences of color, and back.
fn from_channels(v: vec3<f32>) -> vec3<f32> {
    return vec3<f32>(dot(v, vec3<f32>(0.25, 0.5, 0.25)), 0.5 * (v.r - v.b), dot(v, vec3<f32>(-0.25, 0.5, -0.25)));
}
fn to_channels(t: vec3<f32>) -> vec3<f32> { return vec3<f32>(t.x + t.y - t.z, t.x + t.z, t.x - t.y - t.z); }
fn out_of_curve(t: vec3<f32>, exposure: f32) -> vec3<f32> {
    let most = exposure * BRIGHTEST;
    let v = clamp(to_channels(t), vec3<f32>(0.0), vec3<f32>(sqrt(most / (1.0 + most))));
    let light = v * v;
    return min(light / (exposure * (1.0 - light)), vec3<f32>(BRIGHTEST));
}

/// How many frames are in the history of a pixel, the root of how far it has jumped of late in the mean, and for how many
/// frames it hasn't stood out from the pixels around it.
struct State { frames: f32, jump: f32, ago: u32 }
/// Values of the jump that fit into the alpha. With `STILL` frames and 9 values of `ago` 83 would, before the bits of a half float
/// say infinite.
///
/// Rounded to the nearest of them the jump falls no further from 7 on, as an eighth less is less than half a step there. The more
/// there are the less that is, and with 32 each pixel that had jumped once took it for a wire from then on. Rounding by chance
/// would let it fall, but the history may stay away from the pixels around by the jump, so it would swing along and lamps
/// smaller than a pixel flicker.
const JUMPS = 80u;
/// As the bits of a half float, past the smallest ones that a card may take for zero.
fn pack_state(s: State) -> f32 {
    let jump = u32(clamp(s.jump, 0.0, 1.0) * f32(JUMPS - 1u) + 0.5);
    return unpack2x16float(1024u + (u32(s.frames + 0.5) * JUMPS + jump) * (KNOWN_FRAMES + 1u) + s.ago).x;
}
fn unpack_state(alpha: f32) -> State {
    let bits = (pack2x16float(vec2<f32>(alpha, 0.0)) & 0xffffu) - 1024u;
    let both = bits / (KNOWN_FRAMES + 1u);
    return State(f32(both / JUMPS), f32(both % JUMPS) / f32(JUMPS - 1u), bits % (KNOWN_FRAMES + 1u));
}

/// Leaves only the digits that a half float has. A card may cut the others off, and then each frame of a long mean would
/// lose half a digit and the picture grow darker, so none are left for it. `chance` is 0 to 8191.
fn into_half(c: vec3<f32>, chance: u32) -> vec3<f32> {
    return bitcast<vec3<f32>>((bitcast<vec3<u32>>(c) + chance) & vec3<u32>(0xffffe000u));
}

/// What three samples in a row weigh at a place `t` off the one in the middle, at most half a step. Halfway between a
/// straight line and a parabola through them, so a slope stays where it is. `missing` turns it into a quadratic spline,
/// which smooths the steps of an edge that no other frame has seen.
fn weights(t: f32, missing: f32) -> vec3<f32> {
    let line = vec3<f32>(max(-t, 0.0), 1.0 - abs(t), max(t, 0.0));
    let parabola = vec3<f32>(0.5 * t * (t - 1.0), 1.0 - t * t, 0.5 * t * (t + 1.0));
    let spline = vec3<f32>(0.5 * (0.5 - t) * (0.5 - t), 0.75 - t * t, 0.5 * (0.5 + t) * (0.5 + t));
    return mix(0.5 * (line + parabola), spline, missing);
}

/// A cubic filter from five taps, which stays sharp where bilinear taps would blur a little more in every frame.
fn sharp_history(uv: vec2<f32>, sharp: f32) -> vec3<f32> {
    let at = uv * view.viewport.xy;
    let middle = floor(at - 0.5) + 0.5;
    let f = at - middle;
    let f2 = f * f;
    let f3 = f2 * f;
    let w0 = sharp * (2.0 * f2 - f - f3);
    let w1 = 1.0 + (sharp - 3.0) * f2 + (2.0 - sharp) * f3;
    let w2 = sharp * f + (3.0 - 2.0 * sharp) * f2 + (sharp - 2.0) * f3;
    let w3 = sharp * (f3 - f2);
    let w12 = w1 + w2;
    let p0 = (middle - 1.0) * view.viewport.zw;
    let p12 = (middle + w2 / w12) * view.viewport.zw;
    let p3 = (middle + 2.0) * view.viewport.zw;
    let up = tap(p12.x, p0.y, w12.x * w0.y);
    let left = tap(p0.x, p12.y, w0.x * w12.y);
    let on = tap(p12.x, p12.y, w12.x * w12.y);
    let right = tap(p3.x, p12.y, w3.x * w12.y);
    let down = tap(p12.x, p3.y, w12.x * w3.y);
    let sum = up + left + on + right + down;
    return max(sum.rgb / sum.a, vec3<f32>(0.0));
}

/// A wave of the filter of Lanczos: 1 at 0, and 0 at every other whole number.
fn wave(x: f32) -> f32 {
    let turn = max(abs(x), 1.0e-4) * 3.14159265;
    return sin(turn) / turn;
}
fn lanczos(x: vec2<f32>) -> vec2<f32> {
    return vec2<f32>(wave(x.x) * wave(x.x / 3.0), wave(x.y) * wave(x.y / 3.0));
}
/// The filter of Lanczos over 6 x 6 pixels, whose corners weigh next to nothing and are left out. The two in the middle of each
/// row and column are read as one.
fn sharper_history(uv: vec2<f32>) -> vec3<f32> {
    let at = uv * view.viewport.xy;
    let middle = floor(at - 0.5) + 0.5;
    let f = at - middle;
    let w0 = lanczos(f + 2.0);
    let w1 = lanczos(f + 1.0);
    let w2 = lanczos(f);
    let w3 = lanczos(f - 1.0);
    let w4 = lanczos(f - 2.0);
    let w5 = lanczos(f - 3.0);
    let w23 = w2 + w3;
    let p0 = (middle - 2.0) * view.viewport.zw;
    let p1 = (middle - 1.0) * view.viewport.zw;
    let p23 = (middle + w3 / w23) * view.viewport.zw;
    let p4 = (middle + 2.0) * view.viewport.zw;
    let p5 = (middle + 3.0) * view.viewport.zw;
    var sum = tap(p23.x, p0.y, w23.x * w0.y) + tap(p23.x, p5.y, w23.x * w5.y);
    sum += tap(p1.x, p1.y, w1.x * w1.y) + tap(p23.x, p1.y, w23.x * w1.y) + tap(p4.x, p1.y, w4.x * w1.y);
    sum += tap(p0.x, p23.y, w0.x * w23.y) + tap(p1.x, p23.y, w1.x * w23.y) + tap(p23.x, p23.y, w23.x * w23.y);
    sum += tap(p4.x, p23.y, w4.x * w23.y) + tap(p5.x, p23.y, w5.x * w23.y);
    sum += tap(p1.x, p4.y, w1.x * w4.y) + tap(p23.x, p4.y, w23.x * w4.y) + tap(p4.x, p4.y, w4.x * w4.y);
    return max(sum.rgb / sum.a, vec3<f32>(0.0));
}
fn tap(x: f32, y: f32, weight: f32) -> vec4<f32> {
    return vec4<f32>(textureSampleLevel(history, linear, vec2<f32>(x, y), 0.0).rgb, 1.0) * weight;
}

/// How far a pixel is now from its history, or 0 if it has jumped so much of late that the jitter can be the reason.
fn gone(now: vec3<f32>, its: vec4<f32>, exposure: f32) -> f32 {
    let change = distance(now, into_curve(its.rgb, exposure));
    let jump = unpack_state(its.a).jump + GONE_ROOT;
    return select(0.0, change, change > GONE_BESIDE * jump * jump);
}

/// How far something has to be from its history for this pixel to have lost it.
fn gone_least(local: vec2<u32>, mean: vec3<f32>, usual: f32) -> f32 {
    var most = 0.0;
    for (var i = 0u; i < 9u; i++) {
        most = max(most, distance(near[(local.y + i / 3u) * ROW + local.x + i % 3u].xyz, mean));
    }
    return max(GONE_LEAST, max(GONE_HERE * usual, most / GONE_SHARE));
}

/// Whether something has left this pixel that stood still at its edge. Its edge has made the pixel jump like a wire does, but
/// beside an edge there is a pixel that the thing has covered in every frame, so its history is steady. If that one shows
/// something else now, and nothing around differs by as much any more, the thing isn't hidden by the jitter but gone.
///
/// An edge that has swayed a little before it left, like that of a figure that breathes, has made the pixel beside it jump too.
/// The one two pixels away is asked as well then, which such an edge doesn't reach. It has to show what is around this pixel now. A bar
/// thinner than a pixel is seen in pieces, and where the next piece begins two pixels away something has come and nothing has gone.
fn has_left(pixel: vec2<i32>, size: vec2<i32>, local: vec2<u32>, mean: vec3<f32>, usual: f32, exposure: f32) -> bool {
    let least = gone_least(local, mean, usual);
    for (var i = 0u; i < 18u; i++) {
        let place = vec2<u32>(i % 3u, (i % 9u) / 3u);
        let beside = (vec2<i32>(place) - 1) * select(1, 2, i >= 9u);
        let at = clamp(pixel + beside, vec2<i32>(0), size - 1);
        let its = textureLoad(history, at, 0);
        var now = near[(local.y + place.y) * ROW + local.x + place.x].xyz;
        if i >= 9u { now = into_curve(textureLoad(color, at, 0).rgb, exposure); }
        let change = distance(now, into_curve(its.rgb, exposure));
        if change < least || (i >= 9u && change < distance(now, mean) / GONE_SHARE) { continue; }
        let jump = unpack_state(its.a).jump + GONE_ROOT;
        if change > GONE_BESIDE * jump * jump { return true; }
    }
    return false;
}

/// The same from `near_gone`.
fn has_left_near(local: vec2<u32>, mean: vec3<f32>, usual: f32) -> bool {
    let least = gone_least(local, mean, usual);
    for (var i = 0u; i < 18u; i++) {
        let by = select(1u, 2u, i >= 9u);
        let place = local.yx + 2u - by + vec2<u32>((i % 9u) / 3u, i % 3u) * by;
        let its = near_gone[place.x * WIDE + place.y];
        // Those beside the pixel are in `least` already.
        if its.w >= max(least, distance(its.xyz, mean) / GONE_SHARE) { return true; }
    }
    return false;
}

@compute @workgroup_size(8, 8)
fn cs_taa(
    @builtin(workgroup_id) group: vec3<u32>,
    @builtin(local_invocation_id) local: vec3<u32>,
    @builtin(local_invocation_index) index: u32,
) {
    let size = vec2<i32>(textureDimensions(color));
    let corner = vec2<i32>(group.xy * 8u) - 1;
    // This memory isn't cleared before.
    if TRIAL_LEFT_TILES == 2u && index == 0u { atomicStore(&asked, 0u); }
    let exposure = select(1.0, adapted.exposure, adapted.exposure > 0.0);
    for (var i = index; i < 100u; i += 64u) {
        let at = clamp(corner + vec2<i32>(vec2<u32>(i % ROW, i / ROW)), vec2<i32>(0), size - 1);
        near[i] = vec4<f32>(into_curve(textureLoad(color, at, 0).rgb, exposure), textureLoad(depth, at, 0));
        let bits = textureLoad(motion, at, 0).x;
        if TRIAL_TAA_CHANNELS != 0u {
            channels[i] = to_channels(near[i].xyz);
            velocity[i] = unpack2x16float(bits);
        } else {
            near_motion[i] = bits;
        }
    }
    workgroupBarrier();
    let pixel = vec2<i32>(group.xy * 8u + local.xy);
    // Nobody may leave before the last barrier.
    let inside = all(pixel < size);
    let middle = (local.y + 1u) * ROW + local.x + 1u;

    if inputs.keep_history == 0u {
        if inside { textureStore(resolved, pixel, vec4<f32>(textureLoad(color, pixel, 0).rgb, pack_state(State(1.0, 0.0, 0u)))); }
        return;
    }

    var mean = vec3<f32>(0.0);
    var squares = vec3<f32>(0.0);
    var nearest = near[middle].w;
    var moved = movement(middle);
    var least = moved;
    var largest = moved;
    for (var y = 0u; y < 3u; y++) {
        for (var x = 0u; x < 3u; x++) {
            let i = (local.y + y) * ROW + local.x + x;
            let c = near[i];
            mean += c.xyz / 9.0;
            squares += c.xyz * c.xyz / 9.0;
            let its = movement(i);
            least = min(least, its);
            largest = max(largest, its);
            // An edge moves with what is in front, also where the pixel itself shows what is behind.
            if c.w > nearest {
                nearest = c.w;
                moved = its;
            }
        }
    }
    // At its edge thin hair has a strand within one pixel in some of the frames only. In the others the pixel would take the motion of
    // what is behind and read its history from there.
    var strands = Around(0.0, 0.0, 0.0, pixel);
    if inside { strands = hair_around(pixel, size); }
    let hair = strands.strands;
    if strands.nearest > nearest {
        moved = unpack2x16float(textureLoad(motion, strands.at, 0).r);
        least = min(least, moved);
        largest = max(largest, moved);
    }
    let speed = length(moved * view.viewport.xy);
    let before = (vec2<f32>(pixel) + 0.5) * view.viewport.zw - moved;

    let still = speed < 1.0 / 512.0;
    let was = vec2<i32>(before * view.viewport.xy);
    let stored = textureLoad(history, select(was, pixel, still), 0);
    var light = stored.rgb;
    if !still {
        if TRIAL_SHARP_PAST != 0u {
            light = sharper_history(before);
        } else {
            let sharp = mix(SHARP, SHARP_MOVING, clamp(speed, 0.0, 1.0));
            light = sharp_history(before, mix(sharp, HAIR_SOFT, hair * clamp(speed / HAIR_SOFT_SPEED, 0.0, 1.0)));
        }
    }
    let old = into_curve(light, exposure);
    var state = unpack_state(stored.a);
    // It comes from off the screen.
    if any(before < vec2<f32>(0.0)) || any(before >= vec2<f32>(1.0)) { state = State(0.0, 0.0, 0u); }
    let asks = inside && inputs.memory != 0u && still && state.jump * state.jump > SMALL;
    if TRIAL_LEFT_TILES != 0u {
        if TRIAL_LEFT_TILES == 2u {
            if asks { atomicStore(&asked, 1u); }
            workgroupBarrier();
        }
        if inputs.memory != 0u && (TRIAL_LEFT_TILES != 2u || atomicLoad(&asked) != 0u) {
            for (var i = index; i < 144u; i += 64u) {
                let place = vec2<u32>(i % WIDE, i / WIDE);
                let at = clamp(corner - 1 + vec2<i32>(place), vec2<i32>(0), size - 1);
                var now: vec3<f32>;
                if all(place >= vec2<u32>(1u)) && all(place <= vec2<u32>(ROW)) {
                    now = near[(place.y - 1u) * ROW + place.x - 1u].xyz;
                } else {
                    now = into_curve(textureLoad(color, at, 0).rgb, exposure);
                }
                near_gone[i] = vec4<f32>(now, gone(now, textureLoad(history, at, 0), exposure));
            }
        }
        workgroupBarrier();
    }
    if !inside { return; }
    // A bolt comes out of the dark within one frame. The pixels around differ so much beside it that the dark sky of the history
    // would pass as one of them and stay as a black line along the bolt. Only this frame counts there. That is steady enough, as
    // the bolt is drawn without the jitter. Beside a raindrop the history is the sky that is still there, so it stays.
    if inputs.bolt != 0u && nearest <= 0.0 {
        var darkest = near[middle].x;
        for (var i = 0u; i < 9u; i++) { darkest = min(darkest, near[(local.y + i / 3u) * ROW + local.x + i % 3u].x); }
        if old.x < darkest - BOLT_STEP {
            textureStore(resolved, pixel, vec4<f32>(textureLoad(color, pixel, 0).rgb, pack_state(State(1.0, 0.0, 0u))));
            return;
        }
    }
    let calm = clamp(1.0 - speed, 0.0, 1.0);
    // What stays behind moving hair is calm itself, and its history is the hair that was there.
    let resting = hair * calm * clamp(1.0 - HAIR_LEAVES * strands.speed, 0.0, 1.0);
    // Three by three pixels of thin strands often miss a highlight that is there. The history was then cut off in one block and stayed
    // in the next, and hair that turned showed squares. So the limits of moving hair come from 5 x 5 pixels.
    let gliding = select(hair * clamp(speed * 8.0, 0.0, 1.0), 0.0, still);
    var wide = mean;
    if gliding > 0.0 {
        var sum = mean * 9.0;
        var sum_squares = squares * 9.0;
        for (var i = 0; i < 16; i++) {
            let c = into_curve(textureLoad(color, clamp(pixel + ring(i), vec2<i32>(0), size - 1), 0).rgb, exposure);
            sum += c;
            sum_squares += c * c;
        }
        wide = sum / 25.0;
        mean = mix(mean, wide, gliding);
        squares = mix(squares, sum_squares / 25.0, gliding);
    }
    // A strand comes back within 32 frames, not within the eight of the jitter, so hair at rest isn't taken for something that has left.
    if asks && resting < 0.5 {
        var left: bool;
        if TRIAL_LEFT_TILES != 0u {
            left = has_left_near(local.xy, mean, state.jump * state.jump);
        } else {
            left = has_left(pixel, size, local.xy, mean, state.jump * state.jump, exposure);
        }
        if left { state = State(0.0, 0.0, 0u); }
    }

    // A wire thinner than a pixel is missing from whole frames, with everything around it. What the pixel itself has gone
    // through of late tells that from something that has left, as long as it hardly moves. The jitter brings the wire back
    // within eight frames. What hasn't come back by then is forgotten, or it would stand there as a ghost.
    // The largest jump of the last eight frames would keep more of a wire that seldom hits the pixel, but it changes in steps,
    // and the history swung with it.
    let known = KNOWN * state.jump * state.jump * calm;
    let half = mix(SPREAD, HAIR_SPREAD, hair) * sqrt(max(squares - mean * mean, vec3<f32>(0.0))) + known + HAIR_KNOWN * resting + 1.0e-5;
    let off = old - mean;
    let over = abs(off) / half;
    let farthest = max(max(over.x, over.y), max(over.z, 1.0));
    let kept = mean + off / farthest;
    // The less of the history is left, the fewer frames it stands for. Where something goes past something else, the
    // history beside its edge shows what was behind it a frame ago, somewhere else.
    let apart = length((largest - least) * view.viewport.xy) / APART;
    let moving = 1.0 + TRIAL_WALK_FRAMES / max(speed, 1.0);
    let creeping = max(CREEPING, 1.0 + TRIAL_WALK_FRAMES);
    var most = mix(mix(mix(STILL, creeping, clamp(speed * 8.0, 0.0, 1.0)), moving, clamp(speed, 0.0, 1.0)), 1.0, clamp(apart, 0.0, 1.0));
    most = mix(most, max(most, HAIR_FRAMES), hair * (1.0 - (1.0 - HAIR_LOOSE) * clamp(apart, 0.0, 1.0)));
    let covered = textureLoad(fresh, min(vec2<u32>(pixel), textureDimensions(fresh) - 1u), 0).r;
    let count = min(state.frames / farthest, most - 1.0) * mix(1.0, TRIAL_PARTICLE_PAST, covered);

    // The frame's samples lie off the middle of the pixels by the jitter. In a long mean that evens out, and in a short one
    // the samples around are put together to one at the middle. A bolt is drawn without the jitter, so its samples are in the
    // middle already, and the weights below zero would make the pixels beside it black.
    var now = near[middle].xyz;
    let unmoved = inputs.bolt != 0u && nearest <= 0.0;
    let steady = select(clamp(0.25 * count - 1.0, 0.0, 1.0), 1.0, unmoved);
    if steady < 1.0 {
        let t = view.jitter.xy * view.viewport.xy * vec2<f32>(0.5, -0.5);
        let missing = clamp(1.0 - count, 0.0, 1.0);
        let across = weights(t.x, missing);
        let along = weights(t.y, missing);
        var filtered = vec3<f32>(0.0);
        var low = vec3<f32>(1.0);
        var high = vec3<f32>(0.0);
        for (var y = 0u; y < 3u; y++) {
            let i = (local.y + y) * ROW + local.x;
            let three = array(sample_channels(i), sample_channels(i + 1u), sample_channels(i + 2u));
            filtered += (three[0] * across.x + three[1] * across.y + three[2] * across.z) * along[y];
            low = min(low, min(three[0], min(three[1], three[2])));
            high = max(high, max(three[0], max(three[1], three[2])));
        }
        // The parabola goes past the brightest of them beside a glint. This near to 1 the curve makes a lamp of that, first of its
        // red. So no channel may get brighter or darker than in all nine.
        now = mix(from_channels(clamp(filtered, low, high)), now, steady);
    }
    if gliding > 0.0 {
        var around = vec3<f32>(0.0);
        for (var i = 0u; i < 9u; i++) {
            let share = select(1.0, 2.0, i % 3u == 1u) * select(1.0, 2.0, i / 3u == 1u) / 16.0;
            around += near[(local.y + i / 3u) * ROW + local.x + i % 3u].xyz * share;
        }
        let settled = clamp(count / HAIR_SETTLED, 0.0, 1.0);
        now = mix(now, mix(wide, around, settled), mix(1.0, HAIR_AROUND, settled) * gliding);
    }
    let mixed = out_of_curve(mix(kept, now, 1.0 / (count + 1.0)), exposure);

    // Only what stands out from the pixels around it can be such a wire. Where something has moved away, or its shadow has,
    // the pixel has changed along with all of those, and what was there must not count as known. Neither must what goes by:
    // its edge stands out too, and in the next frame it is gone from here.
    let jump = min(abs(now - old), abs(now - mean)) * calm;
    // The history of hair has limits of its own. Its jumps would count as those of a wire in the pixels that it leaves, and it
    // would stay on the sky there for eight frames.
    let far = select(max(jump.x, max(jump.y, jump.z)), 0.0, hair > 0.0);
    let usual = state.jump * state.jump;
    // Something large may have gone for good while part of it is still in the history, too close to the pixels around to be cut
    // off, and a long mean would take seconds to lose it. A wire or a lamp comes back with the jitter, and then the pixel stands
    // out by at least the mean of its jumps. If it hasn't for all eight frames, the history goes.
    let out = abs(near[middle].xyz - mean) * calm;
    let quiet = resting < 0.5 && inputs.memory != 0u && usual > LARGE && max(out.x, max(out.y, out.z)) < SAME * usual;
    state = State(floor(count + 1.5), sqrt(mix(usual, far, 1.0 / min(count + 1.0, 8.0))), select(0u, state.ago + 1u, quiet));
    if state.ago >= KNOWN_FRAMES { state = State(1.0, 0.0, 0u); }
    // Half floats would swallow the small steps of a long mean, so the last digit is rounded up or down by chance.
    let chance = random_bits(vec3<u32>(vec2<u32>(pixel), view.frame)).x >> 19u;
    textureStore(resolved, pixel, vec4<f32>(into_half(min(mixed, vec3<f32>(BRIGHTEST)), chance), pack_state(state)));
}
