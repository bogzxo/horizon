// near.wgsl (reflections): cs_near_first and cs_near_next, the pyramid of the nearest depths that trace.wgsl follows a ray in. It
// has the layout of the HZB, see hzb.wgsl, and is made like it, four levels at once. What lies off the screen is never
// written and stays 0, which is as far away as it gets.
@group(0) @binding(0) var depth: texture_depth_2d;
@group(0) @binding(1) var level_before: texture_2d<f32>;
@group(0) @binding(2) var level_0: texture_storage_2d<r32float, write>;
@group(0) @binding(3) var level_1: texture_storage_2d<r32float, write>;
@group(0) @binding(4) var level_2: texture_storage_2d<r32float, write>;
@group(0) @binding(5) var level_3: texture_storage_2d<r32float, write>;

const SIDE = 8u;
var<workgroup> nearest: array<f32, 64>;

fn depth_or_far(at: vec2<u32>) -> f32 {
    if any(at >= textureDimensions(depth)) { return 0.0; }
    return textureLoad(depth, at, 0);
}
/// An axis that has already shrunk to one texel has no second one.
fn before_or_far(at: vec2<u32>) -> f32 {
    if any(at >= textureDimensions(level_before)) { return 0.0; }
    return textureLoad(level_before, at, 0).x;
}

/// Whether an invocation goes on with a level that is `step` levels above the first of this dispatch.
fn stays(local: vec2<u32>, step: u32) -> bool { return all((local & vec2<u32>((1u << step) - 1u)) == vec2<u32>(0u)); }
/// The nearest of the four texels below, which are `half` places apart.
fn join(local: vec2<u32>, half: u32) -> f32 {
    let at = local.y * SIDE + local.x;
    let near = max(max(nearest[at], nearest[at + half]), max(nearest[at + half * SIDE], nearest[at + half * (SIDE + 1u)]));
    nearest[at] = near;
    return near;
}
fn go_up(id: vec2<u32>, local: vec2<u32>, near: f32) {
    if all(id < textureDimensions(level_0)) { textureStore(level_0, id, vec4<f32>(near, 0.0, 0.0, 0.0)); }
    nearest[local.y * SIDE + local.x] = near;
    workgroupBarrier();
    if stays(local, 1u) {
        let near = join(local, 1u);
        let at = id >> vec2<u32>(1u);
        if all(at < textureDimensions(level_1)) { textureStore(level_1, at, vec4<f32>(near, 0.0, 0.0, 0.0)); }
    }
    workgroupBarrier();
    if stays(local, 2u) {
        let near = join(local, 2u);
        let at = id >> vec2<u32>(2u);
        if all(at < textureDimensions(level_2)) { textureStore(level_2, at, vec4<f32>(near, 0.0, 0.0, 0.0)); }
    }
    workgroupBarrier();
    if stays(local, 3u) {
        let near = join(local, 4u);
        let at = id >> vec2<u32>(3u);
        if all(at < textureDimensions(level_3)) { textureStore(level_3, at, vec4<f32>(near, 0.0, 0.0, 0.0)); }
    }
}

@compute @workgroup_size(8, 8)
fn cs_near_first(@builtin(global_invocation_id) id: vec3<u32>, @builtin(local_invocation_id) local: vec3<u32>) {
    let p = id.xy * 2u;
    go_up(id.xy, local.xy, max(max(depth_or_far(p), depth_or_far(p + vec2<u32>(1u, 0u))),
        max(depth_or_far(p + vec2<u32>(0u, 1u)), depth_or_far(p + vec2<u32>(1u, 1u)))));
}
@compute @workgroup_size(8, 8)
fn cs_near_next(@builtin(global_invocation_id) id: vec3<u32>, @builtin(local_invocation_id) local: vec3<u32>) {
    let p = id.xy * 2u;
    go_up(id.xy, local.xy, max(max(before_or_far(p), before_or_far(p + vec2<u32>(1u, 0u))),
        max(before_or_far(p + vec2<u32>(0u, 1u)), before_or_far(p + vec2<u32>(1u, 1u)))));
}
