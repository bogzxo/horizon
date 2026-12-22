// The blur behind a pane of glass: a picture shrunk by half and then blurred sideways and up and
// down in rounds of five reads of a Gaussian, the same way every other blur of the engine is
// made. One uniform slot per pass, picked by a dynamic offset.

struct Blur {
    // One texel of the picture that is read, for the shrink.
    texel: vec2<f32>,
    // The distance between the reads of a blur pass, in uv units.
    step: vec2<f32>,
};

@group(0) @binding(0) var t_src: texture_2d<f32>;
@group(0) @binding(1) var s_src: sampler;
@group(0) @binding(2) var<uniform> blur: Blur;

struct VsOut {
    @builtin(position) pos: vec4<f32>,
    @location(0) uv: vec2<f32>,
};

@vertex
fn vs_main(@builtin(vertex_index) vid: u32) -> VsOut {
    var p = array<vec2<f32>, 3>(vec2<f32>(-1.0, -3.0), vec2<f32>(3.0, 1.0), vec2<f32>(-1.0, 1.0));
    var out: VsOut;
    out.pos = vec4<f32>(p[vid], 0.0, 1.0);
    out.uv = vec2<f32>(0.5 * (p[vid].x + 1.0), 0.5 * (1.0 - p[vid].y));
    return out;
}

// Every pixel of the small picture is four of the big one. Each read lands between four texels and
// takes their mean, so the four reads cover a four by four footprint and nothing is skipped.
@fragment
fn fs_down(in: VsOut) -> @location(0) vec4<f32> {
    let o = blur.texel * 0.5;
    var c = textureSampleLevel(t_src, s_src, in.uv + vec2<f32>(-o.x, -o.y), 0.0);
    c += textureSampleLevel(t_src, s_src, in.uv + vec2<f32>(o.x, -o.y), 0.0);
    c += textureSampleLevel(t_src, s_src, in.uv + vec2<f32>(-o.x, o.y), 0.0);
    c += textureSampleLevel(t_src, s_src, in.uv + vec2<f32>(o.x, o.y), 0.0);
    return c * 0.25;
}

// Nine Gaussian taps as five bilinear reads, along `step`.
@fragment
fn fs_blur(in: VsOut) -> @location(0) vec4<f32> {
    let o = blur.step;
    var c = textureSampleLevel(t_src, s_src, in.uv, 0.0) * 0.227027027;
    c += textureSampleLevel(t_src, s_src, in.uv + o * 1.384615385, 0.0) * 0.316216216;
    c += textureSampleLevel(t_src, s_src, in.uv - o * 1.384615385, 0.0) * 0.316216216;
    c += textureSampleLevel(t_src, s_src, in.uv + o * 3.230769231, 0.0) * 0.070270270;
    c += textureSampleLevel(t_src, s_src, in.uv - o * 3.230769231, 0.0) * 0.070270270;
    return c;
}
