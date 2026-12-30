// lights.wgsl: what cull.wgsl culls for when it is the shadow pages, in place of cull/camera.wgsl. Goes after
// common.wgsl and views.wgsl, in front of cull.wgsl.
//
// One run culls for every aim with a page to draw. A work item carries the number of its aim in the upper bits
// of `instance`. `enter` takes it off and looks through that view, and `leave` puts it back. The run counts as
// the second occlusion pass, whose answers are final, and what hides a thing is that it touches no page.
var<private> view: GpuView;
var<private> looking_through: u32;
var<private> from_eye: bool;
fn cut_origin() -> vec3<f32> { return select(view.camera_pos, shadows.eye_scale.xyz, from_eye); }
fn fixed_cut() -> bool { return !from_eye && (view.flags & VIEW_ORTHO) != 0u; }
fn wants_instance(flags: u32) -> bool { return casts_shadow(flags); }
// The instance pass has no hierarchy binding. It keeps the mesh bound.
fn instance_room(instance: u32, mesh: GpuMesh, before: bool) -> Room {
    return room_of(instance, mesh.bounds_center, mesh.half_extent, mesh.flags);
}
fn use_field(instance: u32, bits: u32) -> bool {
    return TRIAL_SUN_SWAY_BOUNDS != 0u && looking_through < SUN_VIEWS &&
        (instances[instance].flags & INSTANCE_SWAYS) != 0u && (bits & CLUSTER_SWAYS) != 0u &&
        instances[instance].pose == 0u && (instances[instance].user & 0x7000u) != 0x7000u;
}
fn parent_room(instance: u32, mesh: GpuMesh, index: u32, number: u32, center: vec3<f32>, extent: vec3<f32>, before: bool) -> Room {
    if (mesh.flags & 32768u) != 0u && use_field(instance, mesh.flags) {
        // As in cull/camera.wgsl, the bounds precede the regular nodes.
        let span = bvh_nodes[mesh.bvh_base - 1u - index].children[number];
        let reach = projected_reach(looking_through, instances[instance], field_reach(mesh.flags, span.child, u32(span.max_parent_error)));
        return Room(span.center, span.half_extent + select(0.0, reach, wind_in_page(looking_through)));
    }
    return room_of(instance, center, extent, mesh.flags);
}
fn cluster_room(instance: u32, c: GpuClusterHeader, before: bool) -> Room {
    if instances[instance].pose != 0u { return posed_room(instance, c, before); }
    if use_field(instance, c.layout_bits) {
        let reach = projected_reach(looking_through, instances[instance], field_reach(c.layout_bits, c.group, c.counts >> 24u));
        return Room(c.cull_center, c.half_extent + select(0.0, reach, wind_in_page(looking_through)));
    }
    return room_of(instance, c.cull_center, c.half_extent, c.layout_bits);
}
/// MOVER when the thing is one. Then every page that is drawn wants it, and otherwise only those that want what is still.
var<private> mover: u32;

fn look_through(aim: u32, instance: u32) {
    looking_through = aim;
    let which = view_of_aim(aim);
    let m = page_views[which].view_proj;
    let rows = transpose(m);
    let local = page_views[which].kind != 0u;
    let near = page_views[which].near;
    let side = f32(side_of(aim) * PAGE);
    view.view_proj = m;
    view.camera_pos = page_views[which].origin;
    view.near = near;
    view.lod_scale = lod_scale_of(aim, instances[instance].flags, instances[instance].user);
    // Only the error metric changes. Projection and page coverage still
    // use the sun matrix and its origin, including on orthographic views.
    from_eye = eye_cut(aim, instances[instance]);
    view.detail.x = select(0.0, shadows.eye_limits.y, from_eye);
    if from_eye {
        view.near = shadows.eye_limits.x;
        view.lod_scale = shadows.eye_scale.w;
    }
    // Everything the sun meets on its way counts, so it has no near plane.
    view.planes = array<vec4<f32>, 5>(rows[3] + rows[0], rows[3] - rows[0], rows[3] + rows[1], rows[3] - rows[1],
        select(vec4<f32>(0.0, 0.0, 0.0, 1.0), vec4<f32>(rows[3].xyz, -near), local));
    view.viewport = vec4<f32>(side, side, 1.0 / side, 1.0 / side);
    view.detail.z = select(0.0, SWAY_REACH, (shadows.flags & FLAG_PLANTS) != 0u);
    view.flags = select(VIEW_ORTHO, 0u, local);
    if !local && (shadows.flags & FLAG_STRIPS) != 0u { view.flags |= VIEW_SUN_STRIPS; }
    // Cameras put their stamps into the same table. With numbers that lag behind theirs, a page that a camera has asked for
    // before could not be asked for here, and pages that only shadows use would look as if nobody did.
    view.frame = shadows.stamp;
    view.weather.page_stamp = shadows.stamp;
    view.page_capacity = shadows.page_capacity;
}
fn enter(item: GpuWorkItem) -> GpuWorkItem {
    let instance = item.instance & ((1u << VIEW_SHIFT) - 1u);
    look_through(aim_in(item.instance), instance);
    mover = item.instance & MOVER;
    return GpuWorkItem(instance, item.index);
}
// Lost nodes and clusters can affect any page of their aim, and no other sun level.
fn lost_aim() -> u32 { return 1u << (8u + min(looking_through, SUN_VIEWS)); }
fn leave(item: GpuWorkItem) -> GpuWorkItem {
    return GpuWorkItem(item.instance | (looking_through << VIEW_SHIFT) | mover, item.index);
}

/// Whether a box lies in none of the pages that are drawn.
fn occluded(box: ScreenBox) -> bool {
    if box.crosses_near { return false; }
    let which = looking_through;
    let through = view_of_aim(which);
    if page_views[through].kind != 0u && box.nearest * page_views[through].range < page_views[through].near { return true; }
    let found = touched(which, box.lo, box.hi);
    if !found.any { return true; }
    let mask = select(DRAWN_STILL, DRAWN_ANY, mover != 0u);
    if (view.flags & VIEW_SUN_STRIPS) != 0u { return !meets_strip(which, mask, found); }
    for (var row = found.lo.y; row <= found.hi.y; row++) {
        let bits = row_bits(which, row, found.lo.x, found.hi.x);
        if (draw_mask[mask + bits.x / 4u][bits.x % 4u] & bits.y) != 0u { return false; }
    }
    return true;
}
