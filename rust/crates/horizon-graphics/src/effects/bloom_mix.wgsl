struct VsOut { @builtin(position) pos: vec4<f32>, @location(0) uv: vec2<f32> };
@vertex fn vs_main(@builtin(vertex_index) vid: u32) -> VsOut {
  var p = array<vec2<f32>, 3>(vec2<f32>(-1.0,-3.0), vec2<f32>(3.0,1.0), vec2<f32>(-1.0,1.0));
  var out: VsOut;
  out.pos = vec4<f32>(p[vid], 0.0, 1.0);
  out.uv = vec2<f32>(0.5 * (p[vid].x + 1.0), 0.5 * (1.0 - p[vid].y));
  return out;
}
struct Params { intensity: f32, _p0: f32, _p1: f32, _p2: f32 };
@group(0) @binding(0) var t_scene: texture_2d<f32>;
@group(0) @binding(1) var t_bloom: texture_2d<f32>;
@group(0) @binding(2) var s_src: sampler;
@group(0) @binding(3) var<uniform> params: Params;
@fragment fn fs_main(in: VsOut) -> @location(0) vec4<f32> {
  let scene = textureSample(t_scene, s_src, in.uv);
  let bloom = textureSample(t_bloom, s_src, in.uv);
  return vec4<f32>(scene.rgb + bloom.rgb * max(params.intensity, 0.0), scene.a);
}
