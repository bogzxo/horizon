// shown.wgsl: the colour of materials that no light falls on, as it should come out on the screen by day and at night. It is light
// like everything else in the image, so fog, glass and the antialiasing treat it as such: as much light as the exposure and the
// tone map make this colour of. Put it after common.wgsl, state.wgsl, TONE_MAP_WGSL and IS_SHOWN.
@group(0) @binding(0) var<uniform> inputs: PostInputs;
@group(0) @binding(1) var<storage, read> adapted: Adapted;
@group(0) @binding(2) var gb_color: texture_2d<f32>;

/// In whites. What is brighter would glow, so white comes out a little darker than it is with a curve that ends softly.
const MOST_SHOWN = 1.0;

@vertex
fn vs_shown(@builtin(vertex_index) index: u32) -> @builtin(position) vec4<f32> {
    return vec4<f32>(f32(index & 1u) * 4.0 - 1.0, f32(index >> 1u) * 4.0 - 1.0, 0.0, 1.0);
}

/// The light in whites that the curve makes `wanted` of, which is linear too. Each step takes most of what is missing, and all
/// curves rise slowly enough for that to get there.
fn before_curve(wanted: vec3<f32>, curve: u32) -> vec3<f32> {
    const TINY = vec3<f32>(1.0e-4);
    var light = min(wanted, vec3<f32>(MOST_SHOWN));
    for (var i = 0u; i < 8u; i++) {
        let seen = pow(tone_map_linear(light, curve), vec3<f32>(2.2));
        let missing = clamp((wanted + TINY) / (seen + TINY), vec3<f32>(0.125), vec3<f32>(8.0));
        light = min(light * pow(missing, vec3<f32>(0.7)), vec3<f32>(MOST_SHOWN));
    }
    return light;
}

@fragment
fn fs_shown(@builtin(position) at: vec4<f32>) -> @location(0) vec4<f32> {
    let pixel = vec2<u32>(at.xy);
    if !is_shown(pixel) { discard; }
    let root = textureLoad(gb_color, pixel, 0).rgb;
    return vec4<f32>(before_curve(root * root, inputs.curve) / max(adapted.exposure, 1.0e-9), 0.0);
}
