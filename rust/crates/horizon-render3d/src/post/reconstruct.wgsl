// Convert Horizon's packed velocity and reversed depth in a single pass.
// Motion maps the current sample to its previous, unjittered position.
@group(0) @binding(0) var depth: texture_depth_2d;
@group(0) @binding(1) var motion: texture_2d<u32>;
@group(0) @binding(2) var scene: texture_2d<f32>;
@group(0) @binding(3) var linear: sampler;

struct Vertex {
    @builtin(position) pos: vec4<f32>,
    @location(0) uv: vec2<f32>,
}

@vertex
fn screen(@builtin(vertex_index) i: u32) -> Vertex {
    let uv = vec2<f32>(f32(i & 1u), f32(i >> 1u)) * 2.0;
    return Vertex(vec4<f32>(uv * vec2<f32>(2.0, -2.0) + vec2<f32>(-1.0, 1.0), 0.0, 1.0), uv);
}

struct Inputs {
    @location(0) depth: f32,
    @location(1) velocity: vec2<f32>,
}

@fragment
fn convert(v: Vertex) -> Inputs {
    let p = vec2<u32>(v.pos.xy);
    let way = -unpack2x16float(textureLoad(motion, p, 0).x);
    return Inputs(textureLoad(depth, p, 0), way);
}

// Recorded only when a provider rejects a dispatch. Preserve this frame
// while Horizon switches the view back to native antialiasing.
@fragment
fn fallback(v: Vertex) -> @location(0) vec4<f32> {
    return textureSampleLevel(scene, linear, v.uv, 0.0);
}
