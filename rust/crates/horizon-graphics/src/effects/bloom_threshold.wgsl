struct VsOut { @builtin(position) pos: vec4<f32>, @location(0) uv: vec2<f32> };
@vertex fn vs_main(@builtin(vertex_index) vid: u32) -> VsOut {
  var p = array<vec2<f32>, 3>(vec2<f32>(-1.0,-3.0), vec2<f32>(3.0,1.0), vec2<f32>(-1.0,1.0));
  var out: VsOut;
  out.pos = vec4<f32>(p[vid], 0.0, 1.0);
  out.uv = vec2<f32>(0.5 * (p[vid].x + 1.0), 0.5 * (1.0 - p[vid].y));
  return out;
}
// Bloom, the way down. Every level is half the size of the one before, made of thirteen taps of it
// laid out so nothing is missed and nothing shimmers (the Call of Duty one, Jimenez 2014). The first
// level keeps only what is brighter than the threshold (softly, no hard edge) and weighs every group
// of taps by how bright it is, so one blazing pixel doesn't make a square of light that flickers.
// Port of Horizon shaders/post/bloom_down.slang (the `first` 0 and 1 paths, the HDR pyramid paths
// are the 3D renderer's).
struct Params { texel: vec2<f32>, threshold: f32, first: i32 };
@group(0) @binding(0) var t_src: texture_2d<f32>;
@group(0) @binding(1) var s_src: sampler;
@group(0) @binding(2) var<uniform> params: Params;

fn luminance(c: vec3<f32>) -> f32 {
  return dot(c, vec3<f32>(0.2126, 0.7152, 0.0722));
}
fn karis(a: vec3<f32>, b: vec3<f32>, c: vec3<f32>, d: vec3<f32>) -> vec3<f32> {
  let wa = 1.0 / (1.0 + luminance(a));
  let wb = 1.0 / (1.0 + luminance(b));
  let wc = 1.0 / (1.0 + luminance(c));
  let wd = 1.0 / (1.0 + luminance(d));
  return (a * wa + b * wb + c * wc + d * wd) / (wa + wb + wc + wd);
}
fn tap(uv: vec2<f32>, offset: vec2<f32>) -> vec3<f32> {
  return textureSampleLevel(t_src, s_src, uv + params.texel * offset, 0.0).rgb;
}
@fragment fn fs_main(in: VsOut) -> @location(0) vec4<f32> {
  let uv = in.uv;
  let a = tap(uv, vec2<f32>(-2.0, -2.0));
  let b = tap(uv, vec2<f32>(0.0, -2.0));
  let c = tap(uv, vec2<f32>(2.0, -2.0));
  let d = tap(uv, vec2<f32>(-2.0, 0.0));
  let e = tap(uv, vec2<f32>(0.0, 0.0));
  let g = tap(uv, vec2<f32>(2.0, 0.0));
  let h = tap(uv, vec2<f32>(-2.0, 2.0));
  let i = tap(uv, vec2<f32>(0.0, 2.0));
  let j = tap(uv, vec2<f32>(2.0, 2.0));
  let k = tap(uv, vec2<f32>(-1.0, -1.0));
  let l = tap(uv, vec2<f32>(1.0, -1.0));
  let m = tap(uv, vec2<f32>(-1.0, 1.0));
  let n = tap(uv, vec2<f32>(1.0, 1.0));

  var color: vec3<f32>;
  if (params.first != 0) {
    color = karis(k, l, m, n) * 0.5
      + karis(a, b, d, e) * 0.125 + karis(b, c, e, g) * 0.125
      + karis(d, e, h, i) * 0.125 + karis(e, g, i, j) * 0.125;
    // Only what is over the threshold, with a soft knee
    let brightness = max(color.r, max(color.g, color.b));
    let knee = params.threshold * 0.5;
    var soft = clamp(brightness - params.threshold + knee, 0.0, 2.0 * knee);
    soft = soft * soft / (4.0 * knee + 1e-4);
    let kept = max(soft, brightness - params.threshold) / max(brightness, 1e-4);
    color = color * kept;
  } else {
    color = (k + l + m + n) * 0.125 + (a + c + h + j) * 0.03125 + (b + d + g + i) * 0.0625 + e * 0.125;
  }
  return vec4<f32>(color, 1.0);
}
