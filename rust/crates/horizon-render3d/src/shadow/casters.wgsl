// casters.wgsl: finds the instances that moved, came or went, and marks the pages their shadow lies or lay in.
// Goes after common.wgsl, views.wgsl and store.wgsl.
@group(1) @binding(0) var<storage, read> instances: array<GpuInstance>;
@group(1) @binding(1) var<storage, read> meshes: array<GpuMesh>;

fn mix_in(hash: u32, value: u32, by: u32) -> u32 {
    let h = (hash ^ value) * by;
    return h ^ (h >> 15u);
}
fn caster(index: u32) -> Caster {
    let nothing = Caster(vec3<f32>(0.0), 0u, vec3<f32>(0.0), 0u);
    if index >= shadows.instance_count { return nothing; }
    let flags = instances[index].flags & (INSTANCE_VISIBLE | INSTANCE_FORCE_MASKED | INSTANCE_NO_HOLES | INSTANCE_NO_SHADOW);
    let mesh = instances[index].mesh;
    if !casts_shadow(flags) { return nothing; }
    if mesh >= arrayLength(&meshes) || meshes[mesh].cluster_count == 0u { return nothing; }
    let world = instances[index].world;
    // A new plant asks for its pages here too, and its shadow is there when it is.
    let comes = select(0u, 0x80000000u, is_coming(index, meshes[mesh].flags));
    // The cluster base tells a mesh that arrived again from the one before.
    var key = vec2<u32>(mix_in(mesh, flags | comes, 0x9e3779b1u), mix_in(mesh, meshes[mesh].cluster_base, 0x85ebca77u));
    // The mask flag stays set while the threshold advances. Invalidate
    // even if the incoming mesh normally draws in the masked bin.
    let phase = caster_phase(instances[index].flags, instances[index].user);
    if phase != 0u { key.y = mix_in(key.y, phase, 0x85ebca77u); }
    for (var row = 0u; row < 3u; row++) {
        for (var column = 0u; column < 4u; column++) {
            let bits = bitcast<u32>(world[row][column]);
            key = vec2<u32>(mix_in(key.x, bits, 0x9e3779b1u), mix_in(key.y, bits, 0x85ebca77u));
        }
    }
    let pose = instances[index].pose;
    if pose != 0u {
        // The number of the pose, which is another one whenever a bone has moved.
        key = vec2<u32>(mix_in(key.x, instances[pose].entity, 0x9e3779b1u), mix_in(key.y, instances[pose].entity, 0x85ebca77u));
        return Caster(to_world(world, instances[pose].world[0].xyz), key.x | 1u, to_world_extent(world, instances[pose].world[1].xyz), key.y);
    }
    var extent = meshes[mesh].half_extent;
    if (instances[index].flags & INSTANCE_SWAYS) != 0u && (meshes[mesh].flags & CLUSTER_SWAYS) != 0u { extent += sway_room_of(meshes[mesh].flags); }
    return Caster(to_world(world, meshes[mesh].bounds_center), key.x | 1u, to_world_extent(world, extent), key.y);
}

@compute @workgroup_size(64)
fn cs_casters(@builtin(workgroup_id) group: vec3<u32>, @builtin(local_invocation_index) local: u32) {
    let at = number(group, local);
    if at >= shadows.moved_count { return; }
    // The last range that starts at or before this number.
    var lo = 0u;
    var hi = shadows.range_count;
    while hi - lo > 1u {
        let middle = (lo + hi) / 2u;
        if shadows.ranges[middle / 2u][middle % 2u * 2u + 1u] <= at { lo = middle; } else { hi = middle; }
    }
    let index = shadows.ranges[lo / 2u][lo % 2u * 2u] + at - shadows.ranges[lo / 2u][lo % 2u * 2u + 1u];
    let now = caster(index);
    let before = casters[index];
    if now.key == before.key && now.key2 == before.key2 { return; }
    casters[index] = now;
    // What moves leaves the still part of its pages, and is drawn over them until it has rested for a while. What
    // comes or goes changes the still part, but a thing or two that come during play probably move.
    let was = select(BOX_STILL, BOX_MOVER, moves[index] != 0u);
    let comes = before.key == 0u;
    // A streamed tree changes its mask at the end of a fade. Treating
    // this as motion would bake its upright shadow into the rigid layer
    // until the next redraw, even after the mover comes to rest.
    var moving = now.key != 0u && (!comes || (shadows.flags & FLAG_NEW_MOVE) != 0u);
    if moving && (shadows.flags & FLAG_PLANTS) != 0u && (instances[index].user & 0x3000u) != 0u
            && (instances[index].flags & INSTANCE_SWAYS) != 0u && instances[index].pose == 0u {
        let world = instances[index].world;
        let prev = instances[index].prev_world;
        moving = any(world[0] != prev[0]) || any(world[1] != prev[1]) || any(world[2] != prev[2]);
    }
    let is = select(BOX_STILL, BOX_MOVER, moving);
    moves[index] = select(0u, shadows.frame + 1u, moving);
    atomicOr(&groups[index / GROUP].changed, 1u | ((select(was, 0u, comes) | select(is, 0u, now.key == 0u)) << 1u));
    let count = u32(now.key != 0u) + u32(before.key != 0u);
    // The counter goes on past the end, and then the boxes of groups take the place of these.
    var place = atomicAdd(&state[S_BOXES], count);
    if place + count > BOX_CAP { return; }
    var reason = TRACE_RIGID;
    if (shadows.flags & FLAG_TRACE) != 0u && index < shadows.instance_count {
        let instance = instances[index];
        if (instance.flags & INSTANCE_SWAYS) != 0u { reason = TRACE_PLANT; }
        if instance.pose != 0u { reason = TRACE_BONE; }
        if (instance.user & 0x80000000u) != 0u { reason = TRACE_DEBRIS; }
    }
    if before.key != 0u { boxes[place] = CasterBox(before.center, was, before.extent, reason); place++; }
    if now.key != 0u { boxes[place] = CasterBox(now.center, is, now.extent, reason); }
}

var<workgroup> box_count: u32;

/// One invocation for each box and view.
@compute @workgroup_size(64)
fn cs_touch(@builtin(workgroup_id) group: vec3<u32>, @builtin(local_invocation_index) local: u32) {
    if local == 0u { box_count = boxes_known(); }
    let count = workgroupUniformLoad(&box_count);
    let at = number(group, local);
    if at >= count * shadows.view_count { return; }
    let which = at % shadows.view_count;
    let view = shadows.views[which / 4u][which % 4u];
    let box = boxes[at / shadows.view_count];
    if out_of_range(view, box.center, box.extent) { return; }
    let foot = footprint(view, box.center, box.extent);
    let levels = select(LOCAL_LEVELS, 1u, page_views[view].kind == 0u);
    for (var level = 0u; level < levels; level++) {
        let aim = aim_at(view, level);
        var found = all_of(aim);
        let scale = 1.0 / f32(1u << level);
        if !foot.beside { found = touched(aim, foot.lo * scale, foot.hi * scale); }
        if !found.any { return; }
        for (var row = found.lo.y; row <= found.hi.y; row++) {
            let bits = row_bits(aim, row, found.lo.x, found.hi.x);
            if (box.kind & BOX_STILL) != 0u { atomicOr(&masks[M_TOUCHED + bits.x], bits.y); }
            if (box.kind & BOX_MOVER) != 0u { atomicOr(&masks[M_STIRRED + bits.x], bits.y); }
            if (shadows.flags & FLAG_TRACE) != 0u && (box.kind & (BOX_STILL | BOX_MOVER)) != 0u {
                atomicOr(&masks[TRACE_BASE + box.reason * MASK + bits.x], bits.y);
            }
            if (box.kind & BOX_SETTLED) != 0u { atomicOr(&masks[M_SETTLED + bits.x], bits.y); }
        }
    }
}
