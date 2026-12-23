// camera.wgsl: what cull.wgsl culls for when it is the camera of a view. Goes between common.wgsl and cull.wgsl.
@group(0) @binding(0) var<uniform> view: GpuView;
@group(0) @binding(1) var hzb: texture_2d<f32>;

/// There is one view, so work items name it nowhere.
fn enter(item: GpuWorkItem) -> GpuWorkItem { return item; }
fn leave(item: GpuWorkItem) -> GpuWorkItem { return item; }

/// Reverse-Z: the HZB keeps the FARTHEST (smallest) depth of each footprint.
fn occluded(box: ScreenBox) -> bool {
    if box.crosses_near || (view.flags & VIEW_NO_OCCLUSION) != 0u { return false; }
    // Outside the image nothing is known.
    if any(box.hi < vec2<f32>(0.0)) || any(box.lo > view.viewport.xy) { return false; }
    let last = view.viewport.xy - 1.0;
    // In whole numbers once more: a box that is no number has to end up on the screen as well.
    let end = vec2<u32>(view.viewport.xy) - 1u;
    let lo = min(vec2<u32>(clamp(floor(box.lo) - 1.0, vec2<f32>(0.0), last)), end);
    let hi = min(vec2<u32>(clamp(floor(box.hi) + 1.0, vec2<f32>(0.0), last)), end);
    let span = max(max(hi.x - lo.x, hi.y - lo.y), 1u);
    let mip = min(firstLeadingBit(span), view.hzb_mips - 1u);
    let a = lo >> vec2<u32>(mip + 1u);
    let b = hi >> vec2<u32>(mip + 1u);
    if any(b - a > vec2<u32>(1u)) { return false; }
    let level = i32(mip);
    let far = min(
        min(textureLoad(hzb, a, level).x, textureLoad(hzb, vec2<u32>(b.x, a.y), level).x),
        min(textureLoad(hzb, vec2<u32>(a.x, b.y), level).x, textureLoad(hzb, b, level).x));
    // The factor pays for the rounding of interpolated depth, so nothing is hidden by itself.
    return box.nearest * (1.0 + 4.0 * ROUNDING) < far;
}
