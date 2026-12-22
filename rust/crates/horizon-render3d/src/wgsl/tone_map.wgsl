// tone_map.wgsl: light to the values of a display (plan section 7.6). fs_tone_map exposes the resolved image, adds the
// bloom, balances the white, and maps it with `tone_map_linear` of horizon-graphics, which 2D shares. Put it after
// common.wgsl, state.wgsl and TONE_MAP_WGSL.
@group(0) @binding(0) var<uniform> inputs: PostInputs;
@group(0) @binding(1) var<storage, read> adapted: Adapted;
@group(0) @binding(2) var color: texture_2d<f32>;
@group(0) @binding(3) var bloom: texture_2d<f32>;
@group(0) @binding(4) var linear: sampler;

@vertex
fn vs_tone_map(@builtin(vertex_index) index: u32) -> @builtin(position) vec4<f32> {
    return vec4<f32>(f32(index & 1u) * 4.0 - 1.0, f32(index >> 1u) * 4.0 - 1.0, 0.0, 1.0);
}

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

@fragment
fn fs_tone_map(@builtin(position) at: vec4<f32>) -> @location(0) vec4<f32> {
    let pixel = vec2<u32>(at.xy);
    var light = textureLoad(color, pixel, 0).rgb * adapted.exposure;
    if inputs.bloom_intensity > 0.0 {
        let uv = at.xy / vec2<f32>(textureDimensions(color));
        light += textureSampleLevel(bloom, linear, uv, 0.0).rgb * inputs.bloom_intensity;
    }
    let shown = tone_map_linear(max(inputs.white * light, vec3<f32>(0.0)), inputs.curve);
    return vec4<f32>(dithered(shown, pixel), 1.0);
}
