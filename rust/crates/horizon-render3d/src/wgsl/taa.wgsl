// taa.wgsl: cs_taa mixes each frame into the ones before it (plan section 7.6). The view moves by a part of a pixel from
// frame to frame, so the mean of the last frames is a picture with many samples a pixel.
//
// The mixing is done on light that a simple curve has brought below 1, or the sun beside a leaf would never have a smooth
// edge (Karis 2014). The history keeps light as it is. Its alpha holds how many frames are in it, and how much the pixel
// has changed of late: `frames * 32 + change`, which half floats hold exactly. Put it after common.wgsl and state.wgsl.
@group(0) @binding(0) var<uniform> view: GpuView;
@group(0) @binding(1) var<uniform> inputs: PostInputs;
@group(0) @binding(2) var<storage, read> adapted: Adapted;
@group(0) @binding(3) var color: texture_2d<f32>;
@group(0) @binding(4) var depth: texture_depth_2d;
@group(0) @binding(5) var motion: texture_2d<u32>;
@group(0) @binding(6) var history: texture_2d<f32>;
@group(0) @binding(7) var linear: sampler;
@group(0) @binding(8) var resolved: texture_storage_2d<rgba16float, write>;

const BRIGHTEST = 60000.0;
/// Frames that count, for what stands still, for what creeps by an eighth of a pixel, and for what moves by a pixel or
/// more. Every reading between two pixels blurs the history, and the faster an edge goes the less its shimmer shows.
const STILL = 32.0;
const CREEPING = 5.0;
const MOVING = 3.0;
/// Deviations of the pixels around that the history may be away from their mean.
const SPREAD = 1.25;
/// Of the cubic filter that reads the history. 0.5 is Catmull-Rom, and more makes up for what each reading blurs, which
/// only a short history bears.
const SHARP = 0.5;
const SHARP_MOVING = 0.75;

const ROW = 10u;
/// Luma and two chromas, and the depth, as half floats.
var<workgroup> near: array<vec2<u32>, 100>;
fn near_at(i: u32) -> vec4<f32> {
    let packed = near[i];
    return vec4<f32>(unpack2x16float(packed.x), unpack2x16float(packed.y));
}

/// Luma and two chromas, of light below 1.
fn into_curve(c: vec3<f32>, exposure: f32) -> vec3<f32> {
    let y = dot(c, vec3<f32>(0.25, 0.5, 0.25));
    return vec3<f32>(y, 0.5 * (c.r - c.b), dot(c, vec3<f32>(-0.25, 0.5, -0.25))) * (exposure / (1.0 + exposure * y));
}
fn out_of_curve(t: vec3<f32>, exposure: f32) -> vec3<f32> {
    let most = exposure * BRIGHTEST;
    let y = clamp(t.x, 0.0, most / (1.0 + most));
    let c = vec3<f32>(y + t.y - t.z, y + t.z, y - t.y - t.z);
    return clamp(c / (exposure * (1.0 - y)), vec3<f32>(0.0), vec3<f32>(BRIGHTEST));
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
fn tap(x: f32, y: f32, weight: f32) -> vec4<f32> {
    return vec4<f32>(textureSampleLevel(history, linear, vec2<f32>(x, y), 0.0).rgb, 1.0) * weight;
}

@compute @workgroup_size(8, 8)
fn cs_taa(
    @builtin(workgroup_id) group: vec3<u32>,
    @builtin(local_invocation_id) local: vec3<u32>,
    @builtin(local_invocation_index) index: u32,
) {
    let size = vec2<i32>(textureDimensions(color));
    let corner = vec2<i32>(group.xy * 8u) - 1;
    let exposure = select(1.0, adapted.exposure, adapted.exposure > 0.0);
    for (var i = index; i < 100u; i += 64u) {
        let at = clamp(corner + vec2<i32>(vec2<u32>(i % ROW, i / ROW)), vec2<i32>(0), size - 1);
        let c = into_curve(textureLoad(color, at, 0).rgb, exposure);
        near[i] = vec2<u32>(pack2x16float(c.xy), pack2x16float(vec2<f32>(c.z, textureLoad(depth, at, 0))));
    }
    workgroupBarrier();
    let pixel = vec2<i32>(group.xy * 8u + local.xy);
    if any(pixel >= size) { return; }
    let middle = (local.y + 1u) * ROW + local.x + 1u;

    var mean = vec3<f32>(0.0);
    var squares = vec3<f32>(0.0);
    var nearest = near_at(middle).w;
    var from_there = vec2<i32>(0);
    for (var y = 0u; y < 3u; y++) {
        for (var x = 0u; x < 3u; x++) {
            let c = near_at((local.y + y) * ROW + local.x + x);
            mean += c.xyz / 9.0;
            squares += c.xyz * c.xyz / 9.0;
            if c.w > nearest {
                nearest = c.w;
                from_there = vec2<i32>(vec2<u32>(x, y)) - 1;
            }
        }
    }
    // An edge moves with what is in front, also where the pixel itself shows what is behind.
    let source = clamp(pixel + from_there, vec2<i32>(0), size - 1);
    let moved = unpack2x16float(textureLoad(motion, source, 0).x);
    let speed = length(moved * view.viewport.xy);
    let before = (vec2<f32>(pixel) + 0.5) * view.viewport.zw - moved;
    if inputs.keep_history == 0u || any(before < vec2<f32>(0.0)) || any(before >= vec2<f32>(1.0)) {
        textureStore(resolved, pixel, vec4<f32>(textureLoad(color, pixel, 0).rgb, 32.0));
        return;
    }

    // The frame's samples lie off the middle of the pixels by the jitter. In a long mean that evens out, and in a short one
    // the samples around are put together to one at the middle.
    var now = near_at(middle).xyz;
    let short = clamp(speed * 8.0, 0.0, 1.0);
    if short > 0.0 {
        let sample = 1.0 + view.jitter.xy * view.viewport.xy * vec2<f32>(0.5, -0.5);
        let x_off = vec3<f32>(0.0, 1.0, 2.0) - sample.x;
        let y_off = vec3<f32>(0.0, 1.0, 2.0) - sample.y;
        var across = exp(-6.0 * x_off * x_off);
        var along = exp(-6.0 * y_off * y_off);
        across /= across.x + across.y + across.z;
        along /= along.x + along.y + along.z;
        var filtered = vec3<f32>(0.0);
        for (var y = 0u; y < 3u; y++) {
            let i = (local.y + y) * ROW + local.x;
            filtered += (near_at(i).xyz * across.x + near_at(i + 1u).xyz * across.y + near_at(i + 2u).xyz * across.z) * along[y];
        }
        now = mix(now, filtered, short);
    }
    let still = speed < 1.0 / 512.0;
    let was = vec2<i32>(before * view.viewport.xy);
    let stored = textureLoad(history, select(was, pixel, still), 0);
    var light = stored.rgb;
    if !still { light = sharp_history(before, mix(SHARP, SHARP_MOVING, clamp(speed, 0.0, 1.0))); }
    let old = into_curve(light, exposure);
    let frames = floor(stored.a / 32.0);
    let change = (stored.a - frames * 32.0) / 31.0;

    // A wire thinner than a pixel is missing from whole frames, with everything around it. What the pixel itself has gone
    // through of late tells that from something that has left, as long as it hardly moves.
    let known = 2.0 * change * change * clamp(1.0 - speed, 0.0, 1.0);
    let half = SPREAD * sqrt(max(squares - mean * mean, vec3<f32>(0.0))) + known + 1.0e-5;
    let off = old - mean;
    let over = abs(off) / half;
    let farthest = max(max(over.x, over.y), max(over.z, 1.0));
    let kept = mean + off / farthest;
    // The less of the history is left, the fewer frames it stands for.
    let most = mix(mix(STILL, CREEPING, short), MOVING, clamp(speed, 0.0, 1.0));
    let count = min(mix(1.0, frames, 1.0 / farthest), most - 1.0);
    let mixed = out_of_curve(mix(kept, now, 1.0 / (count + 1.0)), exposure);

    // Only what stands out from the pixels around it can be such a wire. Where something has moved away, or its shadow has,
    // the pixel has changed along with all of those, and what was there must not count as known.
    let jump = min(abs(now - old), abs(now - mean));
    let changed = mix(change * change, max(jump.x, max(jump.y, jump.z)), 1.0 / min(count + 1.0, 8.0));
    // Half floats would swallow the small steps of a long mean, so the last digit is rounded up or down by chance.
    let chance = random(vec3<u32>(vec2<u32>(pixel), view.frame)) - 0.5;
    let state = floor(count + 1.5) * 32.0 + floor(sqrt(clamp(changed, 0.0, 1.0)) * 31.0 + 0.5);
    textureStore(resolved, pixel, vec4<f32>(min(mixed * (1.0 + chance / 1024.0), vec3<f32>(BRIGHTEST)), state));
}
