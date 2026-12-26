// state.wgsl: what the passes after lighting share. Put it after common.wgsl.
struct PostInputs {                   // 96 bytes, uniform
    seconds: f32,                     // since the last frame
    bias: f32,                        // stops
    automatic: u32,
    cut: u32,                         // the image has nothing to do with the last one
    keep_history: u32,
    stride: u32,                      // of the pixels that are counted
    threshold: f32,
    bloom_intensity: f32,
    curve: u32,                       // for tone_map_linear
    ev100: f32,                       // where the exposure isn't automatic
    memory: u32,                      // whether TAA knows the jumps of each pixel for eight frames
    bolt: u32,                        // whether lightning is seen in the sky
    white: mat3x3<f32>,               // the white balance, for light
}
/// The start of the buffer that cs_exposure_adapt leaves for the next frame.
struct Adapted {
    exposure: f32,                    // times light gives the scene for the tone map
    mean: f32,                        // log2 of the luminance the eye is used to
    measured: f32,                    // log2 of the luminance of the last image
    known: u32,
}
fn luminance(c: vec3<f32>) -> f32 { return dot(c, vec3<f32>(0.2126, 0.7152, 0.0722)); }
/// pcg3d (Jarzynski and Olano 2020).
fn random_bits(seed: vec3<u32>) -> vec3<u32> {
    var v = seed * 1664525u + 1013904223u;
    v.x += v.y * v.z; v.y += v.z * v.x; v.z += v.x * v.y;
    v ^= v >> vec3<u32>(16u);
    v.x += v.y * v.z; v.y += v.z * v.x; v.z += v.x * v.y;
    return v;
}
fn random(seed: vec3<u32>) -> f32 { return f32(random_bits(seed).x >> 8u) / 16777216.0; }
