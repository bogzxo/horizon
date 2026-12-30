// groups.wgsl: instances in groups of 64, by their numbers, with a box around the shadows' casters of each. Things that
// were placed together mostly have numbers close to each other. Goes after common.wgsl, views.wgsl and store.wgsl.
var<workgroup> lows: array<vec3<f32>, 64>;
var<workgroup> highs: array<vec3<f32>, 64>;
/// 1 when a mover of the group came to rest, 2 when there is one left.
var<workgroup> movers: atomic<u32>;

/// Frames without a move after which a mover belongs to the still part of its pages again.
const REST = 45u;
/// So many may do so in one frame. The list of boxes has to have room for all of them.
const MOST_SETTLE = 1024u;

/// Nothing is drawn because of it. Pages that other movers touch later get their still part anew.
fn settles(index: u32) -> bool {
    if shadows.frame + 1u - moves[index] <= REST || atomicLoad(&state[S_BOXES]) > BOX_CAP - 2u * MOST_SETTLE { return false; }
    if atomicAdd(&state[S_SETTLED], 1u) >= MOST_SETTLE { return false; }
    let place = atomicAdd(&state[S_BOXES], 1u);
    boxes[place] = CasterBox(casters[index].center, BOX_SETTLED, casters[index].extent, 0u);
    moves[index] = 0u;
    return true;
}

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
    if index < arrayLength(&moves) && moves[index] != 0u { atomicOr(&movers, select(2u, 1u, settles(index))); }
    workgroupBarrier();
    if local != 0u || which >= arrayLength(&groups) { return; }
    let changed = atomicExchange(&groups[which].changed, 0u);
    let moving = atomicLoad(&movers);
    if changed == 0u && (moving & 1u) == 0u { return; }
    for (var i = 1u; i < GROUP; i++) {
        lo = min(lo, lows[i]);
        hi = max(hi, highs[i]);
    }
    let full = lo.x <= hi.x;
    // When more has moved than the list of boxes holds, the groups stand in for their instances: where they were and
    // where they are. There is room for all of them.
    if changed != 0u && atomicLoad(&state[S_BOXES]) > BOX_CAP {
        var least = lo;
        var most = hi;
        if groups[which].full != 0u {
            least = min(least, groups[which].lo);
            most = max(most, groups[which].hi);
        }
        if least.x <= most.x {
            let place = atomicAdd(&state[S_JOINED], 1u);
            if place < BOX_CAP { boxes[place] = CasterBox((least + most) * 0.5, (changed >> 1u) | (0xffffu << BOX_STEPS), (most - least) * 0.5, TRACE_GROUP); }
        }
    }
    groups[which].lo = lo;
    groups[which].hi = hi;
    groups[which].full = select(0u, GROUP_FULL | (moving & GROUP_MOVES), full);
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
    // Without a mover only pages that want what is still.
    let mask = select(DRAWN_STILL, DRAWN_ANY, (groups[which].full & GROUP_MOVES) != 0u);
    let aim = orders[O_BUSY + at / shadows.group_count];
    let view = view_of_aim(aim);
    let lo = groups[which].lo;
    let hi = groups[which].hi;
    if out_of_range(view, (lo + hi) * 0.5, (hi - lo) * 0.5) { return; }
    let foot = footprint(aim, (lo + hi) * 0.5, (hi - lo) * 0.5);
    var found = all_of(aim);
    if !foot.beside { found = touched(aim, foot.lo, foot.hi); }
    if !found.any { return; }
    if aim < SUN_VIEWS && (shadows.flags & FLAG_STRIPS) != 0u {
        if !meets_strip(aim, mask, found) { return; }
    } else {
        var meets = 0u;
        for (var row = found.lo.y; row <= found.hi.y; row++) {
            let bits = row_bits(aim, row, found.lo.x, found.hi.x);
            meets |= draw_mask[mask + bits.x / 4u][bits.x % 4u] & bits.y;
        }
        if meets == 0u { return; }
    }
    let place = atomicAdd(&state[S_GROUPS], 1u);
    if place < GROUP_CAP { orders[O_GROUPS + place] = (aim << GROUP_SHIFT) | which; }
    else { atomicOr(&state[S_LOST_VIEWS], 1u << min(aim, SUN_VIEWS)); }
}
