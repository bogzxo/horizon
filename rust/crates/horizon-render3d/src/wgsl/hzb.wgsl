// hzb.wgsl: cs_hzb_first, cs_hzb_still and cs_hzb_next (plan section 5.4). Each texel keeps the farthest depth below it.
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
fn farthest_of_four(p: vec2<u32>) -> f32 {
    return min(min(depth_or_neutral(p), depth_or_neutral(p + vec2<u32>(1u, 0u))),
               min(depth_or_neutral(p + vec2<u32>(0u, 1u)), depth_or_neutral(p + vec2<u32>(1u, 1u))));
}
@compute @workgroup_size(8, 8)
fn cs_hzb_first(@builtin(global_invocation_id) id: vec3<u32>) {
    textureStore(next_mip, id.xy, vec4<f32>(farthest_of_four(id.xy * 2u), 0.0, 0.0, 0.0));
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
@group(0) @binding(3) var<storage, read_write> remembered: array<vec2<f32>>;
@group(0) @binding(4) var<uniform> still: StillStep;

@compute @workgroup_size(8, 8)
fn cs_hzb_still(@builtin(global_invocation_id) id: vec3<u32>) {
    let size = textureDimensions(next_mip);
    if any(id.xy >= size) { return; }
    let at = id.y * size.x + id.x;
    let was = remembered[at];
    var far = farthest_of_four(id.xy * 2u);
    switch still.step {
        case STILL_BEFORE: { far = min(was.x, was.y); }
        case STILL_BETWEEN: { far = min(far, min(was.x, was.y)); }
        case STILL_BEGIN: { remembered[at] = vec2<f32>(far, NOTHING_YET); }
        case STILL_GO_ON: { remembered[at] = vec2<f32>(min(was.x, far), was.y); }
        default: { remembered[at] = vec2<f32>(far, was.x); }
    }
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
