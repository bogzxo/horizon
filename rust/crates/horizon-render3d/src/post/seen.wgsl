// seen.wgsl: the tone map of a picture with a look or a lens. vs_seen and fs_seen take the place of those in tone_map.wgsl only
// then, so a picture without either is drawn as it always was. Put it after common.wgsl, state.wgsl, TONE_MAP_WGSL,
// look_steps.wgsl and dither.wgsl.
struct Seen {                         // 32 bytes, uniform
    vignette: f32,
    aberration: f32,                  // shares of the way from the middle to a corner, for red and for blue
    dirt: f32,
    graded: u32,                      // whether there is a table
    /// Half of the picture each way, for a distance of 1 in the corners.
    corner: vec2<f32>,
    pad: vec2<f32>,
}
@group(0) @binding(0) var<uniform> inputs: PostInputs;
@group(0) @binding(1) var<storage, read> adapted: Adapted;
@group(0) @binding(2) var color: texture_2d<f32>;
@group(0) @binding(3) var bloom: texture_2d<f32>;
@group(0) @binding(4) var linear: sampler;
@group(0) @binding(5) var<uniform> seen: Seen;
@group(0) @binding(6) var table: texture_3d<f32>;
@group(0) @binding(7) var dirty: texture_2d<f32>;

/// Of the light at the end of the corner, by the fourth power of the cosine. A wide lens has 0.35 there.
const CORNER: f32 = 0.7;
/// How much more than the glow itself the thickest dirt shows of it.
const DIRT_CATCHES: f32 = 6.0;

@vertex
fn vs_seen(@builtin(vertex_index) index: u32) -> @builtin(position) vec4<f32> {
    return vec4<f32>(f32(index & 1u) * 4.0 - 1.0, f32(index >> 1u) * 4.0 - 1.0, 0.0, 1.0);
}

@fragment
fn fs_seen(@builtin(position) at: vec4<f32>) -> @location(0) vec4<f32> {
    let pixel = vec2<u32>(at.xy);
    let uv = at.xy / vec2<f32>(textureDimensions(color));
    let away = (uv * 2.0 - 1.0) * seen.corner;
    let far = dot(away, away);
    var light = textureLoad(color, pixel, 0).rgb;
    if seen.aberration > 0.0 {
        // Red is drawn a little larger than green and blue a little smaller, by the square of the way out. The middle, where one
        // looks, stays sharp.
        let shift = (uv - 0.5) * far * seen.aberration;
        light.r = textureSampleLevel(color, linear, uv - shift, 0.0).r;
        light.b = textureSampleLevel(color, linear, uv + shift, 0.0).b;
    }
    light *= adapted.exposure;
    if inputs.bloom_intensity > 0.0 {
        if inputs.glow_taken > 0.0 { light -= over_threshold(light, inputs.threshold) * inputs.glow_taken; }
        var glow = textureSampleLevel(bloom, linear, uv, 0.0).rgb * inputs.bloom_intensity;
        // Dirt has no light of its own. It sends on what the glow brings there.
        if seen.dirt > 0.0 { glow *= 1.0 + textureSampleLevel(dirty, linear, uv, 0.0).r * seen.dirt * DIRT_CATCHES; }
        light += glow;
    }
    let falls = 1.0 / (1.0 + CORNER * far);
    light *= mix(1.0, falls * falls, seen.vignette);
    light = daylight_response(light, inputs.automatic, inputs.curve, adapted.ground_gain);
    var shown: vec3<f32>;
    if seen.graded != 0u {
        let steps = vec3<f32>(textureDimensions(table));
        let place = look_place(max(light, vec3<f32>(0.0))) * (steps - 1.0);
        shown = textureSampleLevel(table, linear, (place + 0.5) / steps, 0.0).rgb;
    } else {
        shown = tone_map_linear(max(inputs.white * light, vec3<f32>(0.0)), inputs.curve);
    }
    return vec4<f32>(dithered(shown, pixel), 1.0);
}
