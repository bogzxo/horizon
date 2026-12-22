// hzb.wgsl: cs_hzb_first and cs_hzb_next (plan section 5.4). Each texel keeps the farthest depth below it.
//
// The base level is half the screen, rounded up to a power of two on each axis. So pixel p is in texel
// p >> (mip + 1) at every level, and no level has an odd row whose texels would need extra care.
@group(0) @binding(0) var scene_depth: texture_depth_2d;
@group(0) @binding(1) var previous_mip: texture_2d<f32>;
@group(0) @binding(2) var next_mip: texture_storage_2d<r32float, write>;

fn depth_or_neutral(at: vec2<u32>) -> f32 {      // 1.0 is nearest: it never lowers a min()
    if any(at >= textureDimensions(scene_depth)) { return 1.0; }
    return textureLoad(scene_depth, at, 0);
}
@compute @workgroup_size(8, 8)
fn cs_hzb_first(@builtin(global_invocation_id) id: vec3<u32>) {
    let p = id.xy * 2u;
    let far = min(min(depth_or_neutral(p), depth_or_neutral(p + vec2<u32>(1u, 0u))),
                  min(depth_or_neutral(p + vec2<u32>(0u, 1u)), depth_or_neutral(p + vec2<u32>(1u, 1u))));
    textureStore(next_mip, id.xy, vec4<f32>(far, 0.0, 0.0, 0.0));
}
/// An axis that has already shrunk to one texel is read twice.
@compute @workgroup_size(8, 8)
fn cs_hzb_next(@builtin(global_invocation_id) id: vec3<u32>) {
    let last = textureDimensions(previous_mip) - 1u;
    let p = id.xy * 2u;
    let far = min(
        min(textureLoad(previous_mip, min(p, last), 0).x, textureLoad(previous_mip, min(p + vec2<u32>(1u, 0u), last), 0).x),
        min(textureLoad(previous_mip, min(p + vec2<u32>(0u, 1u), last), 0).x, textureLoad(previous_mip, min(p + vec2<u32>(1u, 1u), last), 0).x));
    textureStore(next_mip, id.xy, vec4<f32>(far, 0.0, 0.0, 0.0));
}
