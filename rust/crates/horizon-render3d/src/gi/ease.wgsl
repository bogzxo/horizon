// ease.wgsl: takes what the views see of the probes a step closer to the light that was found. The blending mixes the two.
@group(0) @binding(0) var found: texture_2d<f32>;

@vertex
fn vs_ease(@builtin(vertex_index) index: u32) -> @builtin(position) vec4<f32> {
    return vec4<f32>(f32(index & 1u) * 4.0 - 1.0, f32(index >> 1u) * 4.0 - 1.0, 0.0, 1.0);
}
@fragment
fn fs_ease(@builtin(position) at: vec4<f32>) -> @location(0) vec4<f32> { return textureLoad(found, vec2<u32>(at.xy), 0); }
