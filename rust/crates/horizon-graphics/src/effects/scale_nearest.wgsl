struct NearestUniforms {
    scale_scene: vec4<f32>,
};

@group(0) @binding(0) var source_tex: texture_2d<f32>;
@group(0) @binding(1) var source_samp: sampler;
@group(0) @binding(2) var<uniform> uniforms: NearestUniforms;

struct VsOut {
    @builtin(position) pos: vec4<f32>,
    @location(0) uv: vec2<f32>,
};

@vertex
fn vs_main(@builtin(vertex_index) vid: u32) -> VsOut {
    var p = array<vec2<f32>, 3>(
        vec2<f32>(-1.0, -3.0),
        vec2<f32>(3.0, 1.0),
        vec2<f32>(-1.0, 1.0)
    );
    let xy = p[vid];
    var out: VsOut;
    out.pos = vec4<f32>(xy, 0.0, 1.0);
    out.uv = vec2<f32>(xy.x * 0.5 + 0.5, 1.0 - (xy.y * 0.5 + 0.5));
    return out;
}

@fragment
fn fs_main(in: VsOut) -> @location(0) vec4<f32> {
    let max_coord = max(vec2<i32>(uniforms.scale_scene.zw) - vec2<i32>(1, 1), vec2<i32>(0, 0));
    let texel = clamp(vec2<i32>(floor(in.pos.xy * uniforms.scale_scene.xy)), vec2<i32>(0, 0), max_coord);
    return textureLoad(source_tex, texel, 0);
}
