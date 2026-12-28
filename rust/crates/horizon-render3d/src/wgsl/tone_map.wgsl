// tone_map.wgsl: light to the values of a display (plan section 7.6). fs_tone_map exposes the resolved image, adds the
// bloom, balances the white, and maps it with `tone_map_linear` of horizon-graphics, which 2D shares. Put it after
// common.wgsl, state.wgsl, TONE_MAP_WGSL and dither.wgsl. With a look or a lens seen.wgsl takes its place.
@group(0) @binding(0) var<uniform> inputs: PostInputs;
@group(0) @binding(1) var<storage, read> adapted: Adapted;
@group(0) @binding(2) var color: texture_2d<f32>;
@group(0) @binding(3) var bloom: texture_2d<f32>;
@group(0) @binding(4) var linear: sampler;

@vertex
fn vs_tone_map(@builtin(vertex_index) index: u32) -> @builtin(position) vec4<f32> {
    return vec4<f32>(f32(index & 1u) * 4.0 - 1.0, f32(index >> 1u) * 4.0 - 1.0, 0.0, 1.0);
}

@fragment
fn fs_tone_map(@builtin(position) at: vec4<f32>) -> @location(0) vec4<f32> {
    let pixel = vec2<u32>(at.xy);
    var light = textureLoad(color, pixel, 0).rgb * adapted.exposure;
    if inputs.bloom_intensity > 0.0 {
        if inputs.glow_taken > 0.0 { light -= over_threshold(light, inputs.threshold) * inputs.glow_taken; }
        let uv = at.xy / vec2<f32>(textureDimensions(color));
        light += textureSampleLevel(bloom, linear, uv, 0.0).rgb * inputs.bloom_intensity;
    }
    light = daylight_response(light, inputs.automatic, inputs.curve, adapted.ground_gain);
    let shown = tone_map_linear(max(inputs.white * light, vec3<f32>(0.0)), inputs.curve);
    return vec4<f32>(dithered(shown, pixel), 1.0);
}
