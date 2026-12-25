// ease.wgsl: takes what the views see of the probes a step closer to the light that was found. The blending mixes the two.
@group(0) @binding(0) var found: texture_2d<f32>;

@vertex
fn vs_ease(@builtin(vertex_index) index: u32) -> @builtin(position) vec4<f32> {
    return vec4<f32>(f32(index & 1u) * 4.0 - 1.0, f32(index >> 1u) * 4.0 - 1.0, 0.0, 1.0);
}

/// What each layer is multiplied by, and how many there are.
struct Parts { factors: array<vec4<f32>, 4>, layers: u32, pad0: u32, pad1: u32, pad2: u32 }
@group(0) @binding(1) var parts: texture_2d_array<f32>;
@group(0) @binding(2) var<uniform> now: Parts;
/// The light of the probes in this frame, from all its parts.
@fragment
fn fs_add(@builtin(position) at: vec4<f32>) -> @location(0) vec4<f32> {
    var sum = vec3<f32>(0.0);
    for (var layer = 0u; layer < now.layers; layer++) {
        sum += textureLoad(parts, vec2<u32>(at.xy), layer, 0).rgb * now.factors[layer].rgb;
    }
    // The share of the sky is about ways and not about light, so it is the same in all of them.
    return vec4<f32>(min(sum, vec3<f32>(60000.0)), textureLoad(parts, vec2<u32>(at.xy), 0u, 0).a);
}

@fragment
fn fs_ease(@builtin(position) at: vec4<f32>) -> @location(0) vec4<f32> { return textureLoad(found, vec2<u32>(at.xy), 0); }
