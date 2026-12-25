// dither.wgsl: how a display value becomes one of the 1024 steps of the layer. Goes after state.wgsl.

/// The error of rounding to 10 bits, spread by chance in a triangle two steps wide, which leaves neither bands nor a
/// noise that comes and goes. The triangle narrows at black and white, or cutting it off there would shift them.
fn dithered(shown: vec3<f32>, pixel: vec2<u32>) -> vec3<f32> {
    let steps = shown * 1023.0;
    let room = min(min(steps, 1023.0 - steps), vec3<f32>(1.0));
    let bits = random_bits(vec3<u32>(pixel, 0u));
    let chance = (vec3<f32>(bits >> vec3<u32>(16u)) - vec3<f32>(bits & vec3<u32>(0xffffu))) / 65536.0;
    // Rounded here, as the GPU's own rounding on the way into the image was measured to be 0.03 of a step off.
    return floor(steps + chance * room + 0.5) / 1023.0;
}
