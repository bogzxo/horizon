// camera.wgsl: what cull.wgsl culls for when it is the camera of a view. Goes between common.wgsl and cull.wgsl.
@group(0) @binding(0) var<uniform> view: GpuView;
@group(0) @binding(1) var hzb: texture_2d<f32>;

/// There is one view, so work items name it nowhere.
fn enter(item: GpuWorkItem) -> GpuWorkItem { return item; }
fn lost_aim() -> u32 { return 0u; }
fn wants_instance(flags: u32) -> bool { return (flags & INSTANCE_VISIBLE) != 0u; }
fn cut_origin() -> vec3<f32> { return view.camera_pos; }
fn fixed_cut() -> bool { return (view.flags & VIEW_ORTHO) != 0u; }

// The stem phase and direction are identical for every vertex. Bend
// the centre by the midpoint of the weighted displacement interval.
// Branch and leaf phases vary independently, even in the same cluster.
fn cluster_room(instance: u32, c: GpuClusterHeader, before: bool) -> Room {
    if instances[instance].pose != 0u { return posed_room(instance, c, before); }
    let code = c.counts >> 24u;
    let flags = instances[instance].flags;
    if (view.flags & VIEW_TIGHT_SWAY) == 0u || code == 0u || (flags & INSTANCE_SWAYS) == 0u ||
        (c.layout_bits & CLUSTER_SWAYS) == 0u || instances[instance].pose != 0u ||
        (instances[instance].user & 0x7000u) == 0x7000u || max(view.detail.z, view.detail.w) == 0.0 {
        if before { return Room(c.cull_center, c.half_extent); }
        return room_of(instance, c.cull_center, c.half_extent, c.layout_bits);
    }
    return moving_room(instance, c, before, code);
}

fn instance_room(instance: u32, mesh: GpuMesh, before: bool) -> Room {
    return parent_room(instance, mesh, 0u, 0u, mesh.bounds_center, mesh.half_extent, before);
}

// Index zero holds the entire instance. After it come the eight children
// per node, in the reverse order immediately below the mesh's bvh_base.
fn parent_room(instance: u32, mesh: GpuMesh, index: u32, number: u32, center: vec3<f32>, extent: vec3<f32>, before: bool) -> Room {
    if (view.flags & VIEW_PARENT_SWAY) == 0u || (mesh.flags & 32768u) == 0u ||
        (instances[instance].flags & INSTANCE_SWAYS) == 0u || instances[instance].pose != 0u ||
        (instances[instance].user & 0x7000u) == 0x7000u || max(view.detail.z, view.detail.w) == 0.0 {
        return room_of(instance, center, extent, mesh.flags);
    }
    let bounds = bvh_nodes[mesh.bvh_base - 1u - index].children[number];
    var c: GpuClusterHeader;
    c.cull_center = bounds.center;
    c.half_extent = bounds.half_extent;
    c.group = bounds.child;
    c.layout_bits = mesh.flags;
    c.counts = u32(bounds.max_parent_error) << 24u;
    return moving_room(instance, c, before, u32(bounds.lod_sphere.x));
}

fn moving_room(instance: u32, c: GpuClusterHeader, before: bool, lowest: u32) -> Room {
    let code = c.counts >> 24u;
    let flags = instances[instance].flags;
    let slow = (flags & INSTANCE_SLOW) != 0u;
    let foot = vec2<f32>(instances[instance].world[0].w, instances[instance].world[2].w);
    let gust = gust_at(foot, slow, before);
    let bend = wind_at(flags >> INSTANCE_PHASE_SHIFT, gust.x, slow, before).x;
    let way = vec2<f32>(way_at(flags >> INSTANCE_TURN_SHIFT, gust.y, before));
    var pair = vec2<i32>(i32(c.group & 127u), i32((c.group >> 7u) & 127u));
    let branch = i32((c.group >> 14u) & 127u);
    var leaf = i32((c.group >> 21u) & 63u) * 2;
    if slow && (instances[instance].user & 0x3000u) != 0u && (flags & (INSTANCE_WHOLE | INSTANCE_PART)) == 0u {
        pair += (pair * 2) / 3;
        leaf = (leaf * gust.x + 3070) / 6141;
    }
    // CALM is 0.22. Round up including arithmetic right shifts of
    // negative values. The last half step is sway_steps' grid rounding.
    let swing = (451 * (2047 - gust.x) + 2047 * gust.x + 2047) >> 11u;
    let unit = exp2(f32((c.layout_bits >> ROOM_SHIFT) & 31u) - 16.0) / 128.0;
    let high = unit * f32(code);
    let offsets = vec2<f32>(pair * bend) * vec2<f32>(unit * f32(lowest - 1u), high) / 268435456.0;
    let lean = 0.5 * (offsets.x + offsets.y);
    let flap = high * f32((branch + leaf) * swing) / 268435456.0;
    let along = 0.5 * (offsets.y - offsets.x) + flap;
    let reach = abs(way) * along + abs(way.yx) * (0.5 * flap);
    let power = min((c.layout_bits >> SWAY_SHIFT) & 31u, 27u);
    let rounding = high * (0.00001 + 0.5 * exp2(-f32(power)));
    let shift = vec3<f32>(way.x, 0.0, way.y) * lean;
    let margin = vec3<f32>(reach.x, 511.5 * flap, reach.y) + rounding;
    return Room(c.cull_center + shift, c.half_extent + margin);
}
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
    let depth = box.nearest * (1.0 + 4.0 * ROUNDING);
    if depth < far { return true; }
    if (view.flags & VIEW_PLANT_HISTORY) == 0u || mip == 0u { return false; }
    // A gap beside the box can keep a whole stand alive. Test only the
    // intersecting subtiles, covering the entire rectangle at most 5 by 5.
    let fine = max(mip, 2u) - 2u;
    let start = lo >> vec2<u32>(fine + 1u);
    let end_tile = hi >> vec2<u32>(fine + 1u);
    for (var i = 0u; i < 5u; i++) {
        let y = start.y + i;
        if y > end_tile.y { break; }
        for (var k = 0u; k < 5u; k++) {
            let x = start.x + k;
            if x > end_tile.x { break; }
            if depth >= textureLoad(hzb, vec2<u32>(x, y), i32(fine)).x { return false; }
        }
    }
    return true;
}
