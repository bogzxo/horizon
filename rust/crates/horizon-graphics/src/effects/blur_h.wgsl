struct VsOut { @builtin(position) pos: vec4<f32>, @location(0) uv: vec2<f32> };
@vertex fn vs_main(@builtin(vertex_index) vid: u32) -> VsOut {
  var p = array<vec2<f32>, 3>(vec2<f32>(-1.0,-3.0), vec2<f32>(3.0,1.0), vec2<f32>(-1.0,1.0));
  var out: VsOut;
  out.pos = vec4<f32>(p[vid], 0.0, 1.0);
  out.uv = vec2<f32>(0.5 * (p[vid].x + 1.0), 0.5 * (1.0 - p[vid].y));
  return out;
}
struct Params { texel: vec2<f32>, radius: f32, _pad: f32 };
@group(0) @binding(0) var t_src: texture_2d<f32>;
@group(0) @binding(1) var s_src: sampler;
@group(0) @binding(2) var<uniform> params: Params;
@fragment fn fs_main(in: VsOut) -> @location(0) vec4<f32> {
  let o = params.texel;
  var c = textureSample(t_src, s_src, in.uv) * 0.227027;
  c += textureSample(t_src, s_src, in.uv + o * 1.384615) * 0.316216;
  c += textureSample(t_src, s_src, in.uv - o * 1.384615) * 0.316216;
  c += textureSample(t_src, s_src, in.uv + o * 3.230769) * 0.070270;
  c += textureSample(t_src, s_src, in.uv - o * 3.230769) * 0.070270;
  return c;
}
