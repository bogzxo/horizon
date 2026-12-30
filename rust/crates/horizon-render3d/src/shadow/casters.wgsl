// casters.wgsl: finds the instances that moved, came or went, and marks the pages their shadow lies or lay in.
// Goes after common.wgsl, views.wgsl and store.wgsl.
@group(1) @binding(0) var<storage, read> instances: array<GpuInstance>;
@group(1) @binding(1) var<storage, read> meshes: array<GpuMesh>;
@group(1) @binding(2) var<storage, read> bvh_nodes: array<GpuBvhNode>;
/// Of the flags of a mesh: right below its nodes stand up to eight boxes that hold it closer than the one around all of it, see parts.rs.
const MESH_PARTS = 16384u;
/// `caster_parts` in trial.rs.
const TRIAL_CASTER_PARTS = 1u;
/// With more boxes than this in a frame each thing has only the one around all of it.
const PARTS_UNTIL = BOX_CAP / 8u;
/// Texels that a coarser level of a mesh may lie beside its finest, with one to spare.
const PART_MARGIN = 3.0;

/// The part of a texel of a page that something may move before the page is drawn again, `caster_shadow_rest` in trial.rs. With 0 every
/// change draws it again.
///
/// Someone who breathes and a glass that trembles on a table move by hundredths of a millimetre in a frame, and no shadow shows that. How
/// much one shows depends on the page. So a caster keeps for steps of double size, from this many metres on, how much of each it has
/// moved since pages of about that size were last drawn. A page asks for the step that fits its texels.
const TRIAL_CASTER_REST = 0.25;
const REST_FINEST = 5.0e-5;
const REST_STEPS = 16u;
const ALL_STEPS = 0xffffu;
/// From this step on, 0.4 millimetres, something still counts as one that moves.
const REST_MOVES = 3u;

fn mix_in(hash: u32, value: u32, by: u32) -> u32 {
    let h = (hash ^ value) * by;
    return h ^ (h >> 15u);
}
fn caster(index: u32) -> Caster {
    let nothing = Caster(vec3<f32>(0.0), 0u, vec3<f32>(0.0), 0u, mat3x4<f32>(), vec4<u32>(0u), 0u);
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
    let pose = instances[index].pose;
    if pose != 0u {
        return Caster(to_world(world, instances[pose].world[0].xyz), key.x | 1u, to_world_extent(world, instances[pose].world[1].xyz), key.y, world, vec4<u32>(0u), instances[pose].entity);
    }
    var extent = meshes[mesh].half_extent;
    if (instances[index].flags & INSTANCE_SWAYS) != 0u && (meshes[mesh].flags & CLUSTER_SWAYS) != 0u { extent += sway_room_of(meshes[mesh].flags); }
    return Caster(to_world(world, meshes[mesh].bounds_center), key.x | 1u, to_world_extent(world, extent), key.y, world, vec4<u32>(0u), 0u);
}
/// How far the farthest corner of an instance's box has gone between two places it stood at, in metres.
fn corner_went(index: u32, now: mat3x4<f32>, before: mat3x4<f32>) -> f32 {
    let mesh = instances[index].mesh;
    let pose = instances[index].pose;
    var center = meshes[mesh].bounds_center;
    var extent = meshes[mesh].half_extent;
    if pose != 0u {
        center = instances[pose].world[0].xyz;
        extent = instances[pose].world[1].xyz;
    }
    let by = now - before;
    return length(abs(to_world(by, center)) + to_world_extent(by, extent));
}
/// How many boxes stand for an instance, 0 when only the one around all of it does.
fn parts_of(index: u32) -> u32 {
    if TRIAL_CASTER_PARTS == 0u || index >= shadows.instance_count || instances[index].pose != 0u { return 0u; }
    let mesh = instances[index].mesh;
    if mesh >= arrayLength(&meshes) || (meshes[mesh].flags & MESH_PARTS) == 0u || atomicLoad(&state[S_BOXES]) > PARTS_UNTIL { return 0u; }
    return min(bvh_nodes[meshes[mesh].bvh_base - 1u].children[0].child, 8u);
}
/// Lists the boxes of an instance where it is or was, and returns the place behind them.
fn put_boxes(first: u32, thing: Caster, index: u32, parts: u32, kind: u32, reason: u32) -> u32 {
    if parts == 0u {
        boxes[first] = CasterBox(thing.center, kind, thing.extent, reason);
        return first + 1u;
    }
    let node = meshes[instances[index].mesh].bvh_base - 1u;
    for (var part = 0u; part < parts; part++) {
        let center = to_world(thing.world, bvh_nodes[node].children[part].center);
        let extent = to_world_extent(thing.world, bvh_nodes[node].children[part].half_extent);
        boxes[first + part] = CasterBox(center, kind | BOX_PART, extent, reason);
    }
    return first + parts;
}
fn is_same_place(a: mat3x4<f32>, b: mat3x4<f32>) -> bool {
    return all(bitcast<vec4<u32>>(a[0]) == bitcast<vec4<u32>>(b[0])) && all(bitcast<vec4<u32>>(a[1]) == bitcast<vec4<u32>>(b[1]))
        && all(bitcast<vec4<u32>>(a[2]) == bitcast<vec4<u32>>(b[2]));
}
/// Adds a move to what each step still owes, and says which of them are full. Those begin again. A step counts the whole way, to and
/// fro, so a shadow is never farther off than its step, only sometimes drawn sooner than it had to be.
fn full_steps(owed: ptr<function, vec4<u32>>, went: f32) -> u32 {
    var full = 0u;
    for (var step = 0u; step < REST_STEPS; step++) {
        let shift = (step & 3u) * 8u;
        let old = ((*owed)[step >> 2u] >> shift) & 255u;
        let sum = f32(old) + ceil(255.0 * went / (REST_FINEST * f32(1u << step)));
        var next = 0u;
        // Nothing rests with an absurd number.
        if sum <= 255.0 { next = u32(sum); } else { full |= 1u << step; }
        (*owed)[step >> 2u] = ((*owed)[step >> 2u] & ~(255u << shift)) | (next << shift);
    }
    return full;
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
    var now = caster(index);
    let before = casters[index];
    var steps = ALL_STEPS;
    var trembles = false;
    if now.key == before.key && now.key2 == before.key2 {
        // The number of a pose is another one whenever a bone has moved, and then the pose says how far.
        let is_posed = now.number != before.number;
        let stands = is_same_place(now.world, before.world);
        if now.key == 0u || (stands && !is_posed) { return; }
        if TRIAL_CASTER_REST > 0.0 {
            var went = 0.0;
            if !stands { went = corner_went(index, now.world, before.world); }
            if !is_posed && went <= REST_FINEST { return; }
            if is_posed {
                // The way is known from the number this pose had before, and not if a frame between them was never seen here.
                let head = instances[instances[index].pose];
                went += select(1.0e30, head.max_scale, head.material_base == before.number);
            }
            // SPIR-V takes a pointer to a variable here, and none to a part of one.
            var owed = before.owed;
            steps = full_steps(&owed, went);
            now.owed = owed;
            if moves[index] == 0u {
                // What only trembles stays among what is still, and a page that shows it draws all of that again. What really begins to move
                // has to leave the still part of each of its pages, or its old shadow would stay there beside the one that moves.
                trembles = (steps >> REST_MOVES) == 0u;
                if !trembles { steps = ALL_STEPS; now.owed = vec4<u32>(0u); }
            }
        }
    }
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
    if trembles { moving = false; }
    let is = select(BOX_STILL, BOX_MOVER, moving);
    moves[index] = select(0u, shadows.frame + 1u, moving);
    atomicOr(&groups[index / GROUP].changed, 1u | ((select(was, 0u, comes) | select(is, 0u, now.key == 0u)) << 1u));
    // Another mesh may have been here before, or none is any more. Then the boxes don't fit.
    let same = now.key != 0u && (before.key == 0u || (now.key == before.key && now.key2 == before.key2));
    var parts = 0u;
    if same { parts = parts_of(index); }
    let count = (u32(now.key != 0u) + u32(before.key != 0u)) * max(parts, 1u);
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
    if before.key != 0u { place = put_boxes(place, before, index, parts, was | (steps << BOX_STEPS), reason); }
    if now.key != 0u { place = put_boxes(place, now, index, parts, is | (steps << BOX_STEPS), reason); }
}

/// Whether a page of this fineness shows the way that something has gone since such pages were last drawn.
fn is_shown(steps: u32, view: u32, aim: u32, box: CasterBox) -> bool {
    if TRIAL_CASTER_REST <= 0.0 || steps == ALL_STEPS { return true; }
    let m = page_views[view].view_proj;
    let wide = max(length(vec3<f32>(m[0].x, m[1].x, m[2].x)), length(vec3<f32>(m[0].y, m[1].y, m[2].y)));
    var away = 1.0;
    if page_views[view].kind != 0u {
        let along = vec3<f32>(m[0].w, m[1].w, m[2].w);
        away = dot(along, box.center - page_views[view].origin) - dot(abs(along), box.extent);
        if away <= 0.0 { return true; }
    }
    let texel = away / (0.5 * wide * f32(side_of(aim) * PAGE));
    let step = clamp(floor(log2(TRIAL_CASTER_REST * texel / REST_FINEST)), 0.0, f32(REST_STEPS - 1u));
    return ((steps >> u32(step)) & 1u) != 0u;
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
    // A page that wasn't drawn for the last small moves may have the shadow a part of a texel beside this box.
    let beside = select(1.0, 0.0, TRIAL_CASTER_REST <= 0.0 || (box.kind >> BOX_STEPS) == ALL_STEPS)
        + select(0.0, PART_MARGIN, (box.kind & BOX_PART) != 0u);
    for (var level = 0u; level < levels; level++) {
        let aim = aim_at(view, level);
        if (box.kind & BOX_SETTLED) == 0u && !is_shown(box.kind >> BOX_STEPS, view, aim, box) { continue; }
        var found = all_of(aim);
        let scale = 1.0 / f32(1u << level);
        if !foot.beside { found = touched(aim, foot.lo * scale - beside, foot.hi * scale + beside); }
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
