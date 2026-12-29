// state.wgsl: what the passes after lighting share. Put it after common.wgsl.
struct PostInputs {                   // 128 bytes, uniform
    seconds: f32,                     // since the last frame
    bias: f32,                        // stops
    automatic: u32,                   // 0 manual, 1 automatic, 2 automatic in daylight
    cut: u32,                         // the image has nothing to do with the last one
    keep_history: u32,
    stride: u32,                      // of the pixels that are counted
    threshold: f32,
    bloom_intensity: f32,
    curve: u32,                       // for tone_map_linear
    ev100: f32,                       // manual value or lower limit in daylight
    memory: u32,                      // whether TAA knows the jumps of each pixel for eight frames
    ignored: f32,                     // the share of the picture at each end that says nothing about how bright it is
    white: mat3x3<f32>,               // the white balance, for light
    to_brighter: f32,                 // how fast the eye gets used to more light, of the way that is left, as a rate a second
    to_darker: f32,
    glow_taken: f32,                  // the share of what glows that is missing where it came from, so that no light is added
    bolt: u32,                        // whether lightning is seen in the sky
    hair: vec4<u32>,                  // the pixels with strands of hair: left, top, width and height, or zeros
}
/// The start of the buffer that cs_exposure_adapt leaves for the next frame.
struct Adapted {
    exposure: f32,                    // times light gives the scene for the tone map
    mean: f32,                        // log2 of the luminance the eye is used to
    measured: f32,                    // log2 of the luminance of the last image
    ground_gain: f32,                 // zero until the meter has its first reading
}
fn luminance(c: vec3<f32>) -> f32 { return dot(c, vec3<f32>(0.2126, 0.7152, 0.0722)); }
/// How much of what is over the threshold a pixel can give at most, in whites. In the evening the shade of a lamp is five
/// hundred times as bright as white, and even a thousandth of that would lie over the whole room as a haze.
const MOST_GLOW: f32 = 16.0;
/// The part of a light that glows, with a soft threshold. The light is one times the exposure.
fn over_threshold(light: vec3<f32>, threshold: f32) -> vec3<f32> {
    let brightness = max(light.r, max(light.g, light.b));
    let knee = threshold * 0.5;
    var soft = clamp(brightness - threshold + knee, 0.0, 2.0 * knee);
    soft = soft * soft / (4.0 * knee + 1.0e-4);
    let over = max(soft, brightness - threshold);
    return light * (over / (1.0 + over / MOST_GLOW) / max(brightness, 1.0e-4));
}
// The ACES fit loses the darkest gaps and turns a bright green leaf
// yellow as the channels roll over separately. Shape both ends in scene
// light with a single scale for RGB. Keep zero black and allow the sun
// and reflections much brighter than the metered sky to reach white.
const TRIAL_SHADE_ROLL = 1.0;
fn daylight_response(source: vec3<f32>, mode: u32, curve: u32, eye: Adapted) -> vec3<f32> {
    if mode != 2u || curve != 2u { return source; }
    // Preserve the original sky exposure and chromaticity. This shoulder
    // rises monotonically even at the full extra stop in the shadows.
    let grey = mix(luminance(source), max(source.r, max(source.g, source.b)), 0.4);
    let fraction = saturate((grey - 0.045) / (0.30 - 0.045));
    let extra = max(eye.ground_gain, 1.0) - 1.0;
    let light = source * ((1.0 + extra) / (1.0 + extra * fraction));
    let peak = max(light.r, max(light.g, light.b));
    let level = mix(dot(light, vec3<f32>(0.2126, 0.7152, 0.0722)), peak, 0.4);
    let low = level / 0.007;
    let toe = 1.0 + 0.85 / (1.0 + low * low);
    let excess = max(level - 0.22, 0.0);
    let shoulder = excess / (1.0 + 1.2 * excess) + 0.06 * excess * excess / (8.0 + excess);
    var scale = 1.0 - (excess - shoulder) / max(level, 0.22);
    if TRIAL_SHADE_ROLL != 0.0 && eye.mean < 6.0 && level > 0.18 {
        // The daylight meter can open enough for a small sunlit patch to
        // lose all chroma. Roll off from diffuse grey in scene light before
        // the display curve clips channels separately. Both responses have
        // unit slope at grey. Open skies keep the usual shoulder.
        let shade = 1.0 - smoothstep(4.25, 6.0, eye.mean);
        let soft = 0.18 + 0.105 * log(1.0 + (level - 0.18) / 0.105);
        scale = mix(scale, soft / level, shade);
    }
    return light * (toe * scale);
}

/// pcg3d (Jarzynski and Olano 2020).
fn random_bits(seed: vec3<u32>) -> vec3<u32> {
    var v = seed * 1664525u + 1013904223u;
    v.x += v.y * v.z; v.y += v.z * v.x; v.z += v.x * v.y;
    v ^= v >> vec3<u32>(16u);
    v.x += v.y * v.z; v.y += v.z * v.x; v.z += v.x * v.y;
    return v;
}
fn random(seed: vec3<u32>) -> f32 { return f32(random_bits(seed).x >> 8u) / 16777216.0; }
