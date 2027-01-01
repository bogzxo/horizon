// Only used for an external depth-aware frame warp. The rotational path
// projects the original layer directly in the canvas vertex shader.
@group(0) @binding(0) var scene: texture_2d<f32>;
@group(0) @binding(1) var depth: texture_depth_2d;
@vertex
fn screen(@builtin(vertex_index) i: u32) -> @builtin(position) vec4f {
    return vec4f(f32(i & 1u) * 4.0 - 1.0, f32(i >> 1u) * 4.0 - 1.0, 0.0, 1.0);
}

struct Prepared {
    @location(0) scene: vec4f,
    @location(1) depth: f32,
}
@fragment
fn prepare(@builtin(position) at: vec4f) -> Prepared {
    let outSize = vec2f(textureDimensions(scene));
    let depthSize = textureDimensions(depth);
    let point = min(vec2u(at.xy * vec2f(depthSize) / outSize), depthSize - vec2u(1u));
    return Prepared(textureLoad(scene, vec2u(at.xy), 0), textureLoad(depth, point, 0));
}
