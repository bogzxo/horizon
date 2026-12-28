// state.wgsl: what the passes after lighting share. Put it after common.wgsl.
struct PostInputs {                   // 112 bytes, uniform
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
}
/// The start of the buffer that cs_exposure_adapt leaves for the next frame.
struct Adapted {
    exposure: f32,                    // times light gives the scene for the tone map
    mean: f32,                        // log2 of the luminance the eye is used to
    measured: f32,                    // log2 of the luminance of the last image
    known: u32,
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
// Under trees the eye can see a piece of sunlit ground many stops above
// the shade. Bend only the highlights before the display curve loses all
// their colour. Use one scale for RGB so a bright leaf keeps its hue.
fn daylight_highlights(light: vec3<f32>, mode: u32, ev100: f32, mean: f32) -> vec3<f32> {
    if mode != 2u { return light; }
    let high = max(light.r, max(light.g, light.b));
    let excess = max(high - 0.45, 0.0);
    let shoulder = excess / (1.0 + 0.68 * excess);
    let shade = 1.0 - smoothstep(0.5, 3.0, mean - (ev100 - 3.0));
    return light * (1.0 - shade * ((excess - shoulder) / max(high, 0.45)));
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
