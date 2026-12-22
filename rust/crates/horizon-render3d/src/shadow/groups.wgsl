// groups.wgsl: instances in groups of 64, by their numbers, with a box around the shadows' casters of each. Things that
// were placed together mostly have numbers close to each other. Goes after common.wgsl, views.wgsl and store.wgsl.
var<workgroup> lows: array<vec3<f32>, 64>;
var<workgroup> highs: array<vec3<f32>, 64>;

/// One workgroup for each group. Boxes are made again where an instance changed, so they get smaller as well.
@compute @workgroup_size(64)
fn cs_groups(@builtin(workgroup_id) id: vec3<u32>, @builtin(local_invocation_index) local: u32) {
    let which = id.y * ROW + id.x;
    let index = which * GROUP + local;
    var lo = vec3<f32>(1e30);
    var hi = vec3<f32>(-1e30);
    if index < arrayLength(&casters) && casters[index].key != 0u {
        lo = casters[index].center - casters[index].extent;
        hi = casters[index].center + casters[index].extent;
    }
    lows[local] = lo;
    highs[local] = hi;
    workgroupBarrier();
    if local != 0u || which >= arrayLength(&groups) { return; }
    if atomicExchange(&groups[which].changed, 0u) == 0u { return; }
    for (var i = 1u; i < GROUP; i++) {
        lo = min(lo, lows[i]);
        hi = max(hi, highs[i]);
    }
    let full = lo.x <= hi.x;
    // When more has moved than the list of boxes holds, the groups stand in for their instances: where they were and
    // where they are. There is room for all of them.
    if atomicLoad(&state[S_BOXES]) > BOX_CAP {
        var least = lo;
        var most = hi;
        if groups[which].full != 0u {
            least = min(least, groups[which].lo);
            most = max(most, groups[which].hi);
        }
        if least.x <= most.x {
            let place = atomicAdd(&state[S_JOINED], 1u);
            if place < BOX_CAP { boxes[place] = CasterBox((least + most) * 0.5, 0u, (most - least) * 0.5, 0u); }
        }
    }
    groups[which].lo = lo;
    groups[which].hi = hi;
    groups[which].full = u32(full);
}

var<workgroup> busy: u32;

/// Every group in every aim with a page to draw. Those that touch such a page have their instances looked at.
@compute @workgroup_size(64)
fn cs_shadow_groups(@builtin(workgroup_id) id: vec3<u32>, @builtin(local_invocation_index) local: u32) {
    if local == 0u { busy = atomicLoad(&state[S_BUSY]); }
    let aims = workgroupUniformLoad(&busy);
    let at = number(id, local);
    if at >= aims * shadows.group_count { return; }
    let which = at % shadows.group_count;
    if groups[which].full == 0u { return; }
    let aim = orders[O_BUSY + at / shadows.group_count];
    let view = view_of_aim(aim);
    let lo = groups[which].lo;
    let hi = groups[which].hi;
    let foot = footprint(aim, (lo + hi) * 0.5, (hi - lo) * 0.5);
    if !foot.beside && page_views[view].kind != 0u && foot.nearest * page_views[view].range < page_views[view].near { return; }
    var found = all_of(aim);
    if !foot.beside { found = touched(aim, foot.lo, foot.hi); }
    if !found.any { return; }
    var meets = 0u;
    for (var row = found.lo.y; row <= found.hi.y; row++) {
        let bits = row_bits(aim, row, found.lo.x, found.hi.x);
        meets |= draw_mask[bits.x / 4u][bits.x % 4u] & bits.y;
    }
    if meets == 0u { return; }
    let place = atomicAdd(&state[S_GROUPS], 1u);
    if place < GROUP_CAP { orders[O_GROUPS + place] = (aim << GROUP_SHIFT) | which; }
}
