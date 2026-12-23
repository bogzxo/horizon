// bloom.wgsl: a glow around whatever is bright (plan section 7.6), the way the 2D bloom makes it: thirteen taps for every
// halving (Jimenez 2014), a soft threshold in the first, and a tent on the way back up that adds every size in. All levels
// hold light times the exposure, so the threshold is a brightness on the screen. Put it after common.wgsl and state.wgsl.

/// How much of what is over the threshold a pixel can give at most, in whites. In the evening the shade of a lamp is five
/// hundred times as bright as white, and even a thousandth of that would lie over the whole room as a haze.
const MOST_GLOW: f32 = 16.0;
/// What each size counts against the one that is half as wide, so that a glow stays close to what glows.
/// `GLOW_IN_ALL` makes up for the sum.
const WIDER: f32 = 0.6;

@group(0) @binding(0) var<uniform> inputs: PostInputs;
@group(0) @binding(1) var<storage, read> adapted: Adapted;
@group(0) @binding(2) var source: texture_2d<f32>;                   // the level above, or the level below on the way up
@group(0) @binding(3) var linear: sampler;
@group(0) @binding(4) var same: texture_2d<f32>;                     // the same level from the way down
@group(0) @binding(5) var level: texture_storage_2d<rgba16float, write>;

fn group_of(a: vec3<f32>, b: vec3<f32>, c: vec3<f32>, d: vec3<f32>) -> vec3<f32> {
    let weights = 1.0 / (1.0 + vec4<f32>(luminance(a), luminance(b), luminance(c), luminance(d)));
    return (a * weights.x + b * weights.y + c * weights.z + d * weights.w) / dot(weights, vec4<f32>(1.0));
}

fn down(id: vec2<u32>, first: bool) {
    let size = textureDimensions(level);
    if any(id >= size) { return; }
    let uv = (vec2<f32>(id) + 0.5) / vec2<f32>(size);
    let texel = 1.0 / vec2<f32>(textureDimensions(source));
    // a b c     k l     of the 13 taps, two texels apart outside and one texel off the middle inside
    // d e g     m n
    // h i j
    let a = tap(uv, texel, -2.0, -2.0);
    let b = tap(uv, texel, 0.0, -2.0);
    let c = tap(uv, texel, 2.0, -2.0);
    let d = tap(uv, texel, -2.0, 0.0);
    let e = tap(uv, texel, 0.0, 0.0);
    let g = tap(uv, texel, 2.0, 0.0);
    let h = tap(uv, texel, -2.0, 2.0);
    let i = tap(uv, texel, 0.0, 2.0);
    let j = tap(uv, texel, 2.0, 2.0);
    let k = tap(uv, texel, -1.0, -1.0);
    let l = tap(uv, texel, 1.0, -1.0);
    let m = tap(uv, texel, -1.0, 1.0);
    let n = tap(uv, texel, 1.0, 1.0);
    var light: vec3<f32>;
    if first {
        // Bright taps weigh less, or one of them would be a square of light that flickers.
        let e1 = adapted.exposure;
        light = group_of(k * e1, l * e1, m * e1, n * e1) * 0.5
            + group_of(a * e1, b * e1, d * e1, e * e1) * 0.125 + group_of(b * e1, c * e1, e * e1, g * e1) * 0.125
            + group_of(d * e1, e * e1, h * e1, i * e1) * 0.125 + group_of(e * e1, g * e1, i * e1, j * e1) * 0.125;
        let brightness = max(light.r, max(light.g, light.b));
        let knee = inputs.threshold * 0.5;
        var soft = clamp(brightness - inputs.threshold + knee, 0.0, 2.0 * knee);
        soft = soft * soft / (4.0 * knee + 1.0e-4);
        let over = max(soft, brightness - inputs.threshold);
        light *= over / (1.0 + over / MOST_GLOW) / max(brightness, 1.0e-4);
    } else {
        light = (k + l + m + n) * 0.125 + (a + c + h + j) * 0.03125 + (b + d + g + i) * 0.0625 + e * 0.125;
    }
    textureStore(level, id, vec4<f32>(light, 1.0));
}
fn tap(uv: vec2<f32>, texel: vec2<f32>, x: f32, y: f32) -> vec3<f32> {
    return textureSampleLevel(source, linear, uv + texel * vec2<f32>(x, y), 0.0).rgb;
}

@compute @workgroup_size(8, 8)
fn cs_bloom_first(@builtin(global_invocation_id) id: vec3<u32>) { down(id.xy, true); }
@compute @workgroup_size(8, 8)
fn cs_bloom_down(@builtin(global_invocation_id) id: vec3<u32>) { down(id.xy, false); }

@compute @workgroup_size(8, 8)
fn cs_bloom_up(@builtin(global_invocation_id) id: vec3<u32>) {
    let size = textureDimensions(level);
    if any(id.xy >= size) { return; }
    let uv = (vec2<f32>(id.xy) + 0.5) / vec2<f32>(size);
    let texel = 1.0 / vec2<f32>(textureDimensions(source));
    // The tent of three by three taps a texel apart, 1 2 1 each way. Every tap lies between two texels each way, so they
    // reach four each way, and one tap can take each pair of those with the weights that it has in the sum.
    let at = uv * vec2<f32>(textureDimensions(source)) - 0.5;
    let f = fract(at);
    let first = (at - f - 0.5 + (2.0 - f) / (3.0 - 2.0 * f)) * texel;
    let second = (at - f + 1.5 + f / (1.0 + 2.0 * f)) * texel;
    let much = (3.0 - 2.0 * f) * 0.25;
    let rest = 1.0 - much;
    let tent = (tap(first, texel, 0.0, 0.0) * much.x + tap(vec2<f32>(second.x, first.y), texel, 0.0, 0.0) * rest.x) * much.y
        + (tap(vec2<f32>(first.x, second.y), texel, 0.0, 0.0) * much.x + tap(second, texel, 0.0, 0.0) * rest.x) * rest.y;
    textureStore(level, id.xy, vec4<f32>(textureLoad(same, id.xy, 0).rgb + tent * WIDER, 1.0));
}
