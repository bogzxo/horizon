// lights.wgsl: what cull.wgsl culls for when it is the shadow pages, in place of cull/camera.wgsl. Goes after
// common.wgsl and views.wgsl, in front of cull.wgsl.
//
// One run culls for every view with a page to draw. A work item carries the number of its view in the upper bits
// of `instance`. `enter` takes it off and looks through that view, and `leave` puts it back. The run counts as
// the second occlusion pass, whose answers are final, and what hides a thing is that it touches no page.
var<private> view: GpuView;
var<private> looking_through: u32;

fn look_through(which: u32) {
    looking_through = which;
    let m = page_views[which].view_proj;
    let rows = transpose(m);
    let local = page_views[which].kind != 0u;
    let near = page_views[which].near;
    let side = f32(page_views[which].side * PAGE);
    view.view_proj = m;
    view.camera_pos = page_views[which].origin;
    view.near = near;
    view.lod_scale = page_views[which].lod_scale;
    // Everything the sun meets on its way counts, so it has no near plane.
    view.planes = array<vec4<f32>, 5>(rows[3] + rows[0], rows[3] - rows[0], rows[3] + rows[1], rows[3] - rows[1],
        select(vec4<f32>(0.0, 0.0, 0.0, 1.0), vec4<f32>(rows[3].xyz, -near), local));
    view.viewport = vec4<f32>(side, side, 1.0 / side, 1.0 / side);
    view.flags = select(VIEW_ORTHO, 0u, local);
    view.frame = shadows.frame;
    view.page_capacity = shadows.page_capacity;
}
fn enter(item: GpuWorkItem) -> GpuWorkItem {
    look_through(item.instance >> VIEW_SHIFT);
    return GpuWorkItem(item.instance & ((1u << VIEW_SHIFT) - 1u), item.index);
}
fn leave(item: GpuWorkItem) -> GpuWorkItem {
    return GpuWorkItem(item.instance | (looking_through << VIEW_SHIFT), item.index);
}

/// Whether a box lies in none of the pages that are drawn.
fn occluded(box: ScreenBox) -> bool {
    if box.crosses_near { return false; }
    let which = looking_through;
    if page_views[which].kind != 0u {
        if box.nearest * page_views[which].range < page_views[which].near { return true; }
        if is_drawn(page_views[which].base + WHOLE) { return false; }
    }
    let found = touched(which, box.lo, box.hi);
    if !found.any { return true; }
    for (var row = found.lo.y; row <= found.hi.y; row++) {
        let bits = row_bits(which, row, found.lo.x, found.hi.x);
        if (draw_mask[bits.x / 4u][bits.x % 4u] & bits.y) != 0u { return false; }
    }
    return true;
}
