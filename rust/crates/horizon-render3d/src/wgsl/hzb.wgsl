// hzb.wgsl: cs_hzb_first and cs_hzb_next (plan section 5.4). Each texel keeps the farthest depth below it.
//
// The base level is half the screen, rounded up to a power of two on each axis. So pixel p is in texel
// p >> (mip + 1) at every level, and no level has an odd row whose texels would need extra care.
//
// A dispatch makes four levels. Its workgroups keep what they wrote and work the next level out from that, so nothing
// waits for a texture between them.
@group(0) @binding(0) var scene_depth: texture_depth_2d;
@group(0) @binding(1) var previous_mip: texture_2d<f32>;
@group(0) @binding(2) var mip_0: texture_storage_2d<r32float, write>;
@group(0) @binding(3) var mip_1: texture_storage_2d<r32float, write>;
@group(0) @binding(4) var mip_2: texture_storage_2d<r32float, write>;
@group(0) @binding(5) var mip_3: texture_storage_2d<r32float, write>;

const NEAREST = 1.0;                             // it never lowers a min(), so it stands for what isn't there
const SIDE = 8u;
var<workgroup> farthest: array<f32, 64>;

fn depth_at(at: vec2<u32>) -> f32 {
    if any(at >= textureDimensions(scene_depth)) { return NEAREST; }
    return textureLoad(scene_depth, at, 0);
}
/// An axis that has already shrunk to one texel has no second one.
fn mip_at(at: vec2<u32>) -> f32 {
    if any(at >= textureDimensions(previous_mip)) { return NEAREST; }
    return textureLoad(previous_mip, at, 0).x;
}

/// Whether an invocation goes on with a level that is `step` levels above the first of this dispatch.
fn stays(local: vec2<u32>, step: u32) -> bool { return all((local & vec2<u32>((1u << step) - 1u)) == vec2<u32>(0u)); }
/// The farthest of the four texels below, which are `half` places apart.
fn join(local: vec2<u32>, half: u32) -> f32 {
    let at = local.y * SIDE + local.x;
    let far = min(min(farthest[at], farthest[at + half]), min(farthest[at + half * SIDE], farthest[at + half * (SIDE + 1u)]));
    farthest[at] = far;
    return far;
}

fn go_up(id: vec2<u32>, local: vec2<u32>, far: f32) {
    if all(id < textureDimensions(mip_0)) { textureStore(mip_0, id, vec4<f32>(far)); }
    farthest[local.y * SIDE + local.x] = far;
    workgroupBarrier();
    if stays(local, 1u) {
        let far = join(local, 1u);
        if all(id >> vec2<u32>(1u) < textureDimensions(mip_1)) { textureStore(mip_1, id >> vec2<u32>(1u), vec4<f32>(far)); }
    }
    workgroupBarrier();
    if stays(local, 2u) {
        let far = join(local, 2u);
        if all(id >> vec2<u32>(2u) < textureDimensions(mip_2)) { textureStore(mip_2, id >> vec2<u32>(2u), vec4<f32>(far)); }
    }
    workgroupBarrier();
    if stays(local, 3u) {
        let far = join(local, 4u);
        if all(id >> vec2<u32>(3u) < textureDimensions(mip_3)) { textureStore(mip_3, id >> vec2<u32>(3u), vec4<f32>(far)); }
    }
}

@compute @workgroup_size(8, 8)
fn cs_hzb_first(@builtin(global_invocation_id) id: vec3<u32>, @builtin(local_invocation_id) local: vec3<u32>) {
    let p = id.xy * 2u;
    let far = min(min(depth_at(p), depth_at(p + vec2<u32>(1u, 0u))),
                  min(depth_at(p + vec2<u32>(0u, 1u)), depth_at(p + vec2<u32>(1u, 1u))));
    go_up(id.xy, local.xy, far);
}
@compute @workgroup_size(8, 8)
fn cs_hzb_next(@builtin(global_invocation_id) id: vec3<u32>, @builtin(local_invocation_id) local: vec3<u32>) {
    let p = id.xy * 2u;
    let far = min(min(mip_at(p), mip_at(p + vec2<u32>(1u, 0u))),
                  min(mip_at(p + vec2<u32>(0u, 1u)), mip_at(p + vec2<u32>(1u, 1u))));
    go_up(id.xy, local.xy, far);
}
