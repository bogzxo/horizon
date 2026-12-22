struct VsOut {
    @builtin(position) pos: vec4<f32>,
    @location(0) uv: vec2<f32>,
};

@vertex
fn vs_main(@builtin(vertex_index) vid: u32) -> VsOut {
    var p = array<vec2<f32>, 3>(
        vec2<f32>(-1.0, -3.0),
        vec2<f32>(3.0, 1.0),
        vec2<f32>(-1.0, 1.0),
    );
    var out: VsOut;
    out.pos = vec4<f32>(p[vid], 0.0, 1.0);
    out.uv = vec2<f32>(0.5 * (p[vid].x + 1.0), 0.5 * (1.0 - p[vid].y));
    return out;
}

struct Params {
    spread: vec2<f32>,
    _pad0: f32,
    _pad1: f32,
};

@group(0) @binding(0) var t_source: texture_2d<f32>;
@group(0) @binding(1) var s_source: sampler;
@group(0) @binding(2) var<uniform> params: Params;

fn to_linear(colour: vec3<f32>) -> vec3<f32> {
    let c = max(colour, vec3<f32>(0.0));
    return select(
        c / 12.92,
        pow((c + 0.055) / 1.055, vec3<f32>(2.4)),
        c >= vec3<f32>(0.04045),
    );
}

@fragment
fn fs_main(in: VsOut) -> @location(0) vec4<f32> {
    let s = params.spread;
    let shown = 0.25 * (
        textureSampleLevel(t_source, s_source, in.uv + s * vec2<f32>(-1.0, -1.0), 0.0)
        + textureSampleLevel(t_source, s_source, in.uv + s * vec2<f32>(1.0, -1.0), 0.0)
        + textureSampleLevel(t_source, s_source, in.uv + s * vec2<f32>(-1.0, 1.0), 0.0)
        + textureSampleLevel(t_source, s_source, in.uv + s * vec2<f32>(1.0, 1.0), 0.0)
    );
    return vec4<f32>(to_linear(shown.rgb), clamp(shown.a, 0.0, 1.0));
}
