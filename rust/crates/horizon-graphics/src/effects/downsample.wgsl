struct VsOut { @builtin(position) pos: vec4<f32>, @location(0) uv: vec2<f32> };
@vertex fn vs_main(@builtin(vertex_index) vid: u32) -> VsOut {
  var p = array<vec2<f32>, 3>(vec2<f32>(-1.0,-3.0), vec2<f32>(3.0,1.0), vec2<f32>(-1.0,1.0));
  var out: VsOut;
  out.pos = vec4<f32>(p[vid], 0.0, 1.0);
  out.uv = vec2<f32>(0.5 * (p[vid].x + 1.0), 0.5 * (1.0 - p[vid].y));
  return out;
}
// A picture at a quarter of its size, every pixel the average of the four by four it stands for.
// Four reads, each landing where four pixels meet so the GPU averages those. A plain read would
// take one pixel out of sixteen and leave the rest out, which shimmers on anything that moves.
// Port of Horizon shaders/post/downsample.slang.
struct Params { texel: vec2<f32>, _pad: vec2<f32> };
@group(0) @binding(0) var t_src: texture_2d<f32>;
@group(0) @binding(1) var s_src: sampler;
@group(0) @binding(2) var<uniform> params: Params;
@fragment fn fs_main(in: VsOut) -> @location(0) vec4<f32> {
  let uv = in.uv;
  let t = params.texel;
  return 0.25 * (
    textureSampleLevel(t_src, s_src, uv + vec2<f32>(-t.x, -t.y), 0.0) +
    textureSampleLevel(t_src, s_src, uv + vec2<f32>( t.x, -t.y), 0.0) +
    textureSampleLevel(t_src, s_src, uv + vec2<f32>(-t.x,  t.y), 0.0) +
    textureSampleLevel(t_src, s_src, uv + vec2<f32>( t.x,  t.y), 0.0));
}
