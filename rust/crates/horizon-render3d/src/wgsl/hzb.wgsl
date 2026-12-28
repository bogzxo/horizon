// hzb.wgsl: cs_hzb_first, cs_hzb_still and cs_hzb_next (plan section 5.4). Each texel keeps the farthest depth below it.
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
const TRIAL_HZB_FOOTPRINT = 0u;
fn farthest_of_four(p: vec2<u32>) -> f32 {
    if TRIAL_HZB_FOOTPRINT != 0u {
        let size = textureDimensions(scene_depth);
        if any(p >= size) { return NEAREST; }
        if all(p + 1u < size) {
            let top = min(textureLoad(scene_depth, p, 0), textureLoad(scene_depth, p + vec2<u32>(1u, 0u), 0));
            let bottom = min(textureLoad(scene_depth, p + vec2<u32>(0u, 1u), 0), textureLoad(scene_depth, p + 1u, 0));
            return min(top, bottom);
        }
    }
    return min(min(depth_at(p), depth_at(p + vec2<u32>(1u, 0u))),
               min(depth_at(p + vec2<u32>(0u, 1u)), depth_at(p + vec2<u32>(1u, 1u))));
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
    go_up(id.xy, local.xy, farthest_of_four(id.xy * 2u));
}
// While the camera stands still, the picture still moves by a part of a pixel in every frame, for TAA. What shows
// through a gap in one of those pictures is hidden in the next, and its clusters would come and go. So the base level
// for the culling also keeps the farthest depth that a texel had at any of the places the picture moves through. Depth
// that is farther hides less, so this never drops anything that can be seen.
struct StillStep { step: u32, pad0: u32, pad1: u32, pad2: u32, }
const STILL_BEFORE = 0u;     // before the first pass: only what is remembered
const STILL_BETWEEN = 1u;    // between the passes: that and the depth of the first pass
const STILL_BEGIN = 2u;      // the rest go behind the second pass and remember its depth
const STILL_GO_ON = 3u;
const STILL_TURN = 4u;
/// Nearer than any depth, so it never lowers a min().
const NOTHING_YET = 2.0;
/// For each texel of the base level the farthest depth of the round that is running and of the whole round before it.
@group(0) @binding(6) var<storage, read_write> remembered: array<vec2<f32>>;
@group(0) @binding(7) var<uniform> still: StillStep;

@compute @workgroup_size(8, 8)
fn cs_hzb_still(@builtin(global_invocation_id) id: vec3<u32>, @builtin(local_invocation_id) local: vec3<u32>) {
    var far = NEAREST;
    if all(id.xy < textureDimensions(mip_0)) { far = keep(id.xy); }
    go_up(id.xy, local.xy, far);
}
/// Remembers what this step says, and gives what goes into the base level.
fn keep(id: vec2<u32>) -> f32 {
    let at = id.y * textureDimensions(mip_0).x + id.x;
    let was = remembered[at];
    if TRIAL_HZB_FOOTPRINT != 0u && still.step == STILL_BEFORE { return min(was.x, was.y); }
    var far = farthest_of_four(id * 2u);
    switch still.step {
        case STILL_BEFORE: { far = min(was.x, was.y); }
        case STILL_BETWEEN: { far = min(far, min(was.x, was.y)); }
        case STILL_BEGIN: { remembered[at] = vec2<f32>(far, NOTHING_YET); }
        case STILL_GO_ON: { remembered[at] = vec2<f32>(min(was.x, far), was.y); }
        default: { remembered[at] = vec2<f32>(far, was.x); }
    }
    return far;
}

@compute @workgroup_size(8, 8)
fn cs_hzb_next(@builtin(global_invocation_id) id: vec3<u32>, @builtin(local_invocation_id) local: vec3<u32>) {
    let p = id.xy * 2u;
    let far = min(min(mip_at(p), mip_at(p + vec2<u32>(1u, 0u))),
                  min(mip_at(p + vec2<u32>(0u, 1u)), mip_at(p + vec2<u32>(1u, 1u))));
    go_up(id.xy, local.xy, far);
}
