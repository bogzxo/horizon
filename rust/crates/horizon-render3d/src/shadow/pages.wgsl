// pages.wgsl: gives the wanted pages their places in the atlas and lists those to draw. Goes after common.wgsl,
// views.wgsl and store.wgsl.
//
// The order is what makes a full atlas harmless. Pages that stand in for finer ones come first, the coarsest at
// the front, and a slot in use goes only to a page that is more important than its own. So when there is no
// room, the finest pages are missing, their parents answer, and nothing changes places from frame to frame.

/// Smaller is more important. 0 to 8 for stand-ins, coarse to fine, then the pages pixels want, fine to coarse.
/// The pages with a light's whole view are few, and nothing stands in for them, so they come early. The fine ones of lamps
/// come last. There can be more of them than fit, and then lamps are asked for coarser ones, which the sun is not.
const SPARE_PRIORITY = 20u; const LAMP_PRIORITY = 21u;
fn priority_of(view: u32, above: bool) -> u32 {
    if view >= SUN_VIEWS { return select(LAMP_PRIORITY, 2u, above); }
    // Nobody reads the spare table yet.
    if view == SPARE { return SPARE_PRIORITY; }
    return select(10u + view, 9u - view, above);
}
/// The least important slots go first: free ones, then unused ones by age, then those in use.
fn bucket_of(slot: Slot) -> u32 {
    if slot.page == 0u { return 0u; }
    let age = shadows.frame - slot.used;
    // The jitter wants a page in one frame and not in the next. If that cost it its place, two pages would push each
    // other out for ever. The pages of other cameras were last wanted in the last frame, unless it is their turn again.
    let hold = (shadows.flags & ~FLAG_TRACE) >> HOLD_SHIFT;
    if age <= hold || (age == 1u && view_of(slot.page - 1u) == NOT_A_PAGE) { return BUCKETS - 1u - priority_in(slot); }
    if age > 64u { return 1u; }
    return 8u - (firstLeadingBit(age) + 1u);
}

// Pages that stand in for finer ones: the parents of everything wanted, up to the coarsest level.
var<workgroup> above: array<array<u32, 32>, 2>;

fn rows_of(view: u32, row: u32) -> u32 {              // of the wanted mask, columns of the window
    let at = row_bits(view, row, 0u, 31u);
    let wrap = page_views[view].wrap.x;
    let bits = atomicLoad(&masks[M_WANTED + at.x]);
    return (bits >> wrap) | (bits << ((32u - wrap) & 31u));
}

@compute @workgroup_size(32)
fn cs_above(@builtin(local_invocation_index) row: u32) {
    if (shadows.flags & FLAG_SUN) == 0u { return; }
    above[0][row] = rows_of(0u, row);
    workgroupBarrier();
    for (var level = 1u; level < LEVELS; level++) {
        let child = shadows.levels[level - 1u];
        let source = (level - 1u) & 1u;
        let found = parents(source, row, child.inside, i32(child.turned));
        stand_in(level, row, found);
        if level == shadows.spare_level { stand_in(SPARE, row, parents(source, row, shadows.levels[SPARE].inside, 1)); }
        above[1u - source][row] = found | rows_of(level, row);
        workgroupBarrier();
    }
}
/// The pages in a row of a level that stand in for what is in `above[source]`. `inside` is the first page there, counted
/// from twice that of this level. Where the two were drawn for different directions, a point may lie `reach` pages
/// further along.
fn parents(source: u32, row: u32, inside: vec2<i32>, reach: i32) -> u32 {
    var found = 0u;
    for (var below = 2 * i32(row) - inside.y - reach; below <= 2 * i32(row) - inside.y + 1 + reach; below++) {
        if below < 0 || below > 31 { continue; }
        var bits = above[source][below];
        if reach != 0 { bits |= (bits << 1u) | (bits >> 1u); }
        while bits != 0u {
            let column = (i32(firstTrailingBit(bits)) + inside.x) >> 1u;
            bits &= bits - 1u;
            if column >= 0 && column < 32 { found |= 1u << u32(column); }
        }
    }
    return found;
}
fn stand_in(view: u32, row: u32, found: u32) {
    if found == 0u { return; }
    let wrap = page_views[view].wrap.x;
    let at = row_bits(view, row, 0u, 31u).x;
    atomicOr(&masks[M_ABOVE + at], (found << wrap) | (found >> ((32u - wrap) & 31u)));
}

/// A light that is wanted anywhere has the page with the whole view for each of its views, because a filter
/// can reach from one into the next.
@compute @workgroup_size(64)
fn cs_whole(@builtin(global_invocation_id) id: vec3<u32>) {
    if id.x >= shadows.light_count { return; }
    let light = shadows.lights[id.x];
    var found = 0u;
    for (var i = 0u; i < light.count; i++) {
        let word = page_views[light.first + i].base / 32u;
        found |= atomicLoad(&masks[M_WANTED + word]) | atomicLoad(&masks[M_WANTED + word + 1u]) | atomicLoad(&masks[M_WANTED + word + 2u]);
    }
    if found == 0u { return; }
    for (var i = 0u; i < light.count; i++) { atomicOr(&masks[M_ABOVE + page_views[light.first + i].base / 32u + 2u], 1u << (WHOLE % 32u)); }
}

struct Known { overflow: u32, budget: u32, asked: u32 }
var<workgroup> asked_for: Known;

fn has(mask: u32, page: u32) -> bool { return ((atomicLoad(&masks[mask + page / 32u]) >> (page % 32u)) & 1u) != 0u; }
/// Whether the place in the table stands for another piece of ground than in the last frame.
fn moved_on(view: u32, page: u32) -> bool {
    if ((shadows.stale[view / 128u][view / 32u % 4u] >> (view % 32u)) & 1u) != 0u { return true; }
    if view >= SUN_VIEWS { return false; }
    let before = vec2<i32>(place_of(view, page).xy) + shadows.levels[view].moved;
    return any(before < vec2<i32>(0)) || any(before > vec2<i32>(31));
}

/// Frames after which cs_mark has looked at all pixels it looks at.
const MARK_TURNS = 4u;

/// The level of the sun or of a lamp. Pages of one kind cost about the same.
fn kind_of_page(view: u32, page: u32) -> u32 {
    if view == SPARE { return min(shadows.spare_level, LEVELS - 1u); }
    if view < LEVELS { return view; }
    return LEVELS + local_level_of(page - page_views[view].base);
}

/// What has become of each slot since the last frame.
@compute @workgroup_size(64)
fn cs_slots(@builtin(global_invocation_id) id: vec3<u32>, @builtin(local_invocation_index) local: u32) {
    if local == 0u { asked_for = Known(atomicLoad(&state[S_OVERFLOW]), 0u, 0u); }
    let known = workgroupUniformLoad(&asked_for);
    if id.x >= shadows.slots { return; }
    var slot = slots[id.x];
    if slot.page != 0u {
        let page = slot.page - 1u;
        var is = slot.state & 255u;
        // Only mappings withdrawn by cs_sizes need to be tried again.
        var fresh = (is & SLOT_DRAWN) != 0u && known.overflow != 0u && pages[page] == 0u;
        if (is & SLOT_DRAWN) != 0u {
            if fresh {
                trace_page(TRACE_RETRY, page);
                atomicAnd(&state[S_RETRY + id.x], ~LOST_PAIR);
            }
            else { atomicStore(&state[S_RETRY + id.x], 0u); }
        }
        var wrong = false;
        if ((atomicLoad(&state[S_ROUGH + id.x / 32u]) >> (id.x % 32u)) & 1u) != 0u { is |= SLOT_ROUGH; }
        if ((atomicLoad(&state[S_MIXED + id.x / 32u]) >> (id.x % 32u)) & 1u) != 0u { is |= SLOT_MIXED; }
        is &= ~SLOT_DRAWN;
        let view = view_of(page);
        if view != NOT_A_PAGE {
            if (shadows.flags & FLAG_FINER) != 0u { trace_page(TRACE_LEVEL, page); }
            if has(M_TOUCHED, page) || (shadows.flags & FLAG_FINER) != 0u { is |= SLOT_STALE | SLOT_FRESH; }
            if has(M_STIRRED, page) { is |= SLOT_STALE | SLOT_STIRRED; }
            if has(M_SETTLED, page) { is &= ~SLOT_KEPT; }
            if moved_on(view, page) {
                trace_page(select(TRACE_LEVEL, TRACE_LIGHT, view >= SUN_VIEWS), page);
                fresh = true;
                atomicStore(&state[S_RETRY + id.x], 0u);
            }
            if view < SUN_VIEWS && !fresh && pages[page] != 0u {
                let shift = bitcast<f32>(page_views[view].light);
                if shift != 0.0 {
                    let at = DEPTH_SHIFT + id.x;
                    let offset = bitcast<f32>(pages[at]) + shift;
                    pages[at] = bitcast<u32>(offset);
                    // Hidden-caster bounds and mover underlays use raw depth.
                    // Leave the old atlas visible while a far-travelled page
                    // is refreshed before reaching the end of its depth range.
                    is &= ~SLOT_KEPT;
                    if abs(offset) >= 0.25 {
                        trace_page(TRACE_LEVEL, page);
                        is |= SLOT_STALE | SLOT_FRESH;
                    }
                    if (shadows.flags & FLAG_HIDES) != 0u { pages[hides_at(id.x)] = 0u; }
                }
            }
            let work = atomicLoad(&state[S_WORK + id.x * 2u]);
            if work != 0u {
                atomicAdd(&state[S_KIND_WORK + kind_of_page(view, page)], work - 1u);
                atomicAdd(&state[S_KIND_PAGES + kind_of_page(view, page)], 1u);
            }
            let stands_in = has(M_ABOVE, page);
            let asked = stands_in || has(M_WANTED, page);
            // The pixels take turns, so what one of them wanted stays wanted until it is its turn again.
            let since = (shadows.frame - (slot.priority >> 20u)) & 0xfffu;
            let is_wanted = asked || (since < MARK_TURNS && shadows.frame - slot.used <= 1u && !moved_on(view, page));
            // An old shadow may stay on show until it is this page's turn, but not for as long as nobody wants it.
            wrong |= !is_wanted && (is & SLOT_STALE) != 0u;
            // The finer geometry has been asked for. A few of these pages look again in each frame. The jitter may want a page
            // only in some of its frames, so a turn that comes in another one waits for the page to be wanted.
            if (is & SLOT_ROUGH) != 0u && (shadows.frame + id.x) % 16u == 0u { is |= SLOT_TURN; }
            if is_wanted {
                slot.used = shadows.frame;
                atomicAdd(&state[S_USED], 1u);
                if asked { slot.priority = (slot.priority & 0xfff00u) | priority_of(view, stands_in) | (shadows.frame << 20u); }
                if (is & SLOT_ROUGH) != 0u {
                    if (is & SLOT_TURN) != 0u {
                        trace_page(TRACE_ROUGH, page);
                        is |= SLOT_STALE | SLOT_FRESH;
                    }
                    atomicOr(&state[S_UNREST], 1u);
                }
            }
            atomicOr(&masks[M_RESIDENT + page / 32u], 1u << (page % 32u));
        }
        if fresh { is |= SLOT_FRESH; }
        if wrong || fresh {
            is |= SLOT_STALE;
            pages[page] = 0u;
        }
        if (is & SLOT_FRESH) != 0u {
            is &= ~SLOT_KEPT;
            // All of it is drawn again, so its plants may ask for a place once more.
            atomicAnd(&state[S_UPRIGHT + id.x / 32u], ~(1u << (id.x % 32u)));
        }
        if (is & SLOT_STALE) != 0u && (shadows.flags & FLAG_HIDES) != 0u { pages[hides_at(id.x)] = 0u; }
        slot.state = (slot.state & 0xffff0000u) | is;
    }
    let bucket = bucket_of(slot);
    slot.state = (slot.state & 0xffff00ffu) | (bucket << 8u);
    slots[id.x] = slot;
    atomicAdd(&state[S_SLOT_COUNT + bucket], 1u);
}

/// The pages of one word that are wanted and not there: those that stand in, and the others.
fn missing(word: u32) -> vec2<u32> {
    let stands_in = atomicLoad(&masks[M_ABOVE + word]);
    let direct = atomicLoad(&masks[M_WANTED + word]) & ~stands_in;
    return vec2<u32>(stands_in, direct) & vec2<u32>(~atomicLoad(&masks[M_RESIDENT + word]));
}

@compute @workgroup_size(64)
fn cs_ask(@builtin(global_invocation_id) id: vec3<u32>) {
    let pages_here = missing(id.x);
    if all(pages_here == vec2<u32>(0u)) { return; }
    let view = view_of(id.x * 32u);
    if pages_here.x != 0u { atomicAdd(&state[S_ASK_COUNT + priority_of(view, true)], countOneBits(pages_here.x)); }
    if pages_here.y != 0u { atomicAdd(&state[S_ASK_COUNT + priority_of(view, false)], countOneBits(pages_here.y)); }
}

/// Sorts both lists by counting: where the entries of each priority and each bucket start.
@compute @workgroup_size(1)
fn cs_plan() {
    var sum = 0u;
    for (var i = 0u; i < PRIORITIES; i++) {
        atomicStore(&state[S_ASK_NEXT + i], sum);
        sum += atomicLoad(&state[S_ASK_COUNT + i]);
    }
    atomicStore(&state[S_REQUESTS], sum);
    // With those that are there for something. The first eight buckets are free or have not been wanted for a while.
    var claimed = sum;
    sum = 0u;
    for (var i = 0u; i < BUCKETS; i++) {
        atomicStore(&state[S_SLOT_NEXT + i], sum);
        let count = atomicLoad(&state[S_SLOT_COUNT + i]);
        if i >= 8u { claimed += count; }
        sum += count;
    }
    // With more wanted than fits, all lamps go down in resolution together, a little in each frame, and up again more
    // slowly. Between the two marks nothing changes, so a still picture comes to rest.
    let wanted = f32(atomicLoad(&state[S_USED]) + atomicLoad(&state[S_REQUESTS])) / f32(shadows.slots);
    let coarser = bitcast<f32>(atomicLoad(&state[S_COARSER]));
    var by = 0.0;
    if wanted > 0.92 { by = clamp(0.25 * log2(wanted / 0.85), 0.02, 0.25); }
    if wanted < 0.65 && claimed < shadows.slots / 5u * 4u { by = -0.01; }
    // One frame may want far less than fits, and the last few together more, because the jitter wants other pages in each. Then
    // some pages would never get a place, or take turns for ever.
    if claimed > shadows.slots { by = max(by, 0.01); }
    let coarser_now = clamp(coarser + by, 0.0, f32(LOCAL_LEVELS - 1u));
    if coarser_now != coarser { atomicOr(&state[S_UNREST], 1u); }
    atomicStore(&state[S_COARSER], bitcast<u32>(coarser_now));
    // When a list was full, fewer pages at a time are drawn until all fit.
    let budget = atomicLoad(&state[S_BUDGET]);
    let fit = atomicLoad(&state[S_FIT]);
    if atomicLoad(&state[S_OVERFLOW]) != 0u {
        atomicStore(&state[S_BUDGET], max(1u, min(fit, budget - 1u)));
    } else if budget == 0u || budget >= shadows.slots || fit == 0u {
        atomicStore(&state[S_BUDGET], shadows.slots);
    } else {
        // Grow only when the last successful batch left room.
        atomicStore(&state[S_BUDGET], clamp(fit, budget, min(budget * 2u, shadows.slots)));
    }
    atomicStore(&state[S_LOST_VIEWS], 0u);
    atomicStore(&state[S_OVERFLOW], 0u);
    for (var i = 0u; i < MOST_SLOTS / 32u; i++) {
        atomicStore(&state[S_ROUGH + i], 0u);
        atomicStore(&state[S_MIXED + i], 0u);
    }
    atomicStore(&state[S_UNDER_SHORT], u32(atomicLoad(&state[S_UNDER_TAKEN]) > atomicLoad(&state[S_UNDER_FREE])));
    atomicStore(&state[S_UNDER_FREE], 0u);
    atomicStore(&state[S_UNDER_TAKEN], 0u);
}

fn list_pages(word: u32, bits: u32, priority: u32) {
    if bits == 0u { return; }
    var at = atomicAdd(&state[S_ASK_NEXT + priority], countOneBits(bits));
    var rest = bits;
    while rest != 0u && at < MOST_SLOTS {
        orders[O_ASKED + at] = (priority << 20u) | (word * 32u + firstTrailingBit(rest));
        rest &= rest - 1u;
        at++;
    }
}
@compute @workgroup_size(64)
fn cs_list_pages(@builtin(global_invocation_id) id: vec3<u32>) {
    let pages_here = missing(id.x);
    if all(pages_here == vec2<u32>(0u)) { return; }
    let view = view_of(id.x * 32u);
    list_pages(id.x, pages_here.x, priority_of(view, true));
    list_pages(id.x, pages_here.y, priority_of(view, false));
}
@compute @workgroup_size(64)
fn cs_list_slots(@builtin(global_invocation_id) id: vec3<u32>) {
    if id.x >= shadows.slots { return; }
    orders[O_SLOTS + atomicAdd(&state[S_SLOT_NEXT + bucket_in(slots[id.x].state)], 1u)] = id.x;
}

/// The most important page gets the least important slot, and so on, until the slots are worth more.
@compute @workgroup_size(64)
fn cs_assign(@builtin(global_invocation_id) id: vec3<u32>, @builtin(local_invocation_index) local: u32) {
    if local == 0u { asked_for = Known(0u, 0u, atomicLoad(&state[S_REQUESTS])); }
    let count = workgroupUniformLoad(&asked_for).asked;
    if id.x >= min(count, shadows.slots) { return; }
    let page = orders[O_ASKED + id.x];
    let at = orders[O_SLOTS + id.x];
    let slot = slots[at];
    if bucket_in(slot.state) >= 8u && priority_in(slot) <= (page >> 20u) { return; }
    if slot.page != 0u {
        pages[slot.page - 1u] = 0u;
        trace_page(TRACE_EVICTED, slot.page - 1u);
    }
    trace_page(TRACE_ASSIGNED, page & 0xfffffu);
    if (shadows.flags & FLAG_HIDES) != 0u { pages[hides_at(at)] = 0u; }
    slots[at] = Slot((page & 0xfffffu) + 1u, shadows.frame, (page >> 20u) | (shadows.frame << 20u), SLOT_STALE | SLOT_FRESH);
    atomicStore(&state[S_RETRY + at], 0u);
    atomicAnd(&state[S_UPRIGHT + at / 32u], ~(1u << (at % 32u)));
    atomicAnd(&state[S_PLANTED + at / 32u], ~(1u << (at % 32u)));
    atomicStore(&state[S_WORK + at * 2u], 0u);
    atomicStore(&state[S_WORK + at * 2u + 1u], 0u);
}

/// `under_waits` in trial.rs.
const TRIAL_UNDER_WAITS = 1u;
/// Frames for which a page that no mover touches keeps its place under them, when there is room for all.
const UNDER_HOLD = 30u;

/// Lists the places under the movers that are free: those whose page is gone, has changed, or has had no mover for a while.
@compute @workgroup_size(64)
fn cs_under(@builtin(global_invocation_id) id: vec3<u32>, @builtin(local_invocation_index) local: u32) {
    if local == 0u { asked_for = Known(0u, 0u, atomicLoad(&state[S_UNDER_SHORT])); }
    let short = workgroupUniformLoad(&asked_for).asked != 0u;
    if id.x >= shadows.under_columns * shadows.under_rows { return; }
    let place = slots[UNDER_SLOTS + id.x];
    if place.priority != 0u {
        let owner = place.priority - 1u;
        if under_in(slots[owner]) == id.x + 1u {
            let idle = shadows.frame - place.used;
            // A page that waits for its turn to get its movers is no idle one. If it lost its place, all that is still in it would
            // have to be drawn again with them, which takes far longer, and then the next pages would wait long enough to lose theirs.
            let waiting = TRIAL_UNDER_WAITS != 0u && (slots[owner].state & SLOT_STALE) != 0u && slots[owner].used == shadows.frame;
            if (slots[owner].state & SLOT_KEPT) != 0u && (waiting || idle <= select(UNDER_HOLD, 1u, short)) { return; }
            slots[owner].priority &= NOT_UNDER;
            slots[owner].state &= ~SLOT_KEPT;
        }
        slots[UNDER_SLOTS + id.x].priority = 0u;
    }
    orders[O_FREE + atomicAdd(&state[S_UNDER_FREE], 1u)] = id.x;
}

/// Whether a slot has to be drawn for this camera.
fn waits(slot: Slot) -> bool {
    if slot.page == 0u || (slot.state & SLOT_STALE) == 0u || slot.used != shadows.frame { return false; }
    let view = view_of(slot.page - 1u);
    // In the spare table a page is drawn once. What moved there since then waits until somebody can see it.
    return view != NOT_A_PAGE && (view != SPARE || pages[slot.page - 1u] == 0u);
}
/// Whether only movers have to be drawn, over what is kept or can be copied.
fn only_movers(slot: Slot) -> bool {
    if (slot.state & SLOT_FRESH) != 0u || ((slot.state & SLOT_STIRRED) == 0u && !has(M_STIRRED, slot.page - 1u)) { return false; }
    return (slot.state & SLOT_KEPT) != 0u || (slot.state & SLOT_MIXED) == 0u;
}
/// What drawing it costs, from the last time it was drawn.
fn work_of(slot: Slot, at: u32) -> u32 {
    let movers = WORK_PAGE + atomicLoad(&state[S_WORK + at * 2u + 1u]);
    if only_movers(slot) { return movers; }
    let known = atomicLoad(&state[S_WORK + at * 2u]);
    if known != 0u { return movers + known - 1u; }
    let kind = kind_of_page(view_of(slot.page - 1u), slot.page - 1u);
    let count = atomicLoad(&state[S_KIND_PAGES + kind]);
    if count == 0u { return movers + WORK_GUESS; }
    return movers + atomicLoad(&state[S_KIND_WORK + kind]) / count;
}
/// The most work a limit can ask for. With more than that there is none, and the sum over all slots still fits.
const MOST_WORK = 524288u;
/// How much of `cost_of` fits into a frame.
fn recovering() -> bool { return atomicLoad(&state[S_BUDGET]) < shadows.slots; }
fn frame_costs() -> u32 {
    if paired_budget() { return pair_budget(); }
    if recovering() { return max(1u, page_budget()); }
    return select(shadows.work_limit, page_budget(), shadows.work_limit > MOST_WORK);
}
/// What a page takes of a frame. A cheap page counts as an even part of the frame, so this one number keeps the limit on
/// pages as well. With a sum for each limit, which atomics hand out in orders of their own, a page has to be early in both.
/// Of a thousand that wait hardly any is.
fn cost_of(slot: Slot, at: u32) -> u32 {
    if paired_budget() {
        let limit = pair_budget();
        let pages_left = clamp(page_budget(), 1u, MOST_SLOTS);
        // Round down so exactly pages_left inexpensive pages can fit.
        // When this slot is new, work_of uses its level's mean.
        let share = max(1u, limit / pages_left);
        return clamp(work_of(slot, at), share, limit);
    }
    if recovering() || shadows.work_limit > MOST_WORK { return 1u; }
    let budget = clamp(page_budget(), 1u, MOST_SLOTS);
    return clamp(work_of(slot, at), (shadows.work_limit + budget - 1u) / budget, MOST_WORK);
}
/// The last one is for the spare table.
const SPARE_RANK = RANKS - 1u;
/// Of the lamp that comes first, behind what stands in for pages of the sun.
const NEXT_RANK = 9u;
/// Of pages that stand in for finer ones and only lack their movers.
const BEHIND_RANK = 23u;
/// `long_waits` in trial.rs.
const TRIAL_LONG_WAITS = 1u;
/// So many places are in front of all ranks, for pages that have waited long.
const LONG_RANKS = 3u;
/// The place of a page that began at `rank` and comes one nearer with each frame. At the front all would be equal, and those with the
/// first slots would get their turn again before the others had one. So whoever has waited longer goes on from there, and a page with
/// nothing to show is as far as one with an old shadow is after 48 frames.
fn come_nearer(rank: u32, waited: u32, shows: bool) -> u32 {
    if waited < rank { return LONG_RANKS + rank - waited; }
    if TRIAL_LONG_WAITS == 0u { return LONG_RANKS; }
    if waited > 96u { return 0u; }
    if waited > 48u || !shows { return 1u; }
    return select(3u, 2u, waited > 24u);
}
/// Whether a page is for a lamp that has moved and whose turn has not come (`later` in local.rs). It doesn't move up while it
/// waits, or the turns would mix and each of them take longer.
fn comes_later(page: u32) -> bool {
    let view = view_of(page) - SUN_VIEWS;
    return view < LOCAL_VIEWS && ((shadows.later[view / 128u][view / 32u % 4u] >> (view % 32u)) & 1u) != 0u;
}
/// Its place in the order of drawing, smaller is sooner. A page whose old shadow is still on show can wait unless it only
/// needs its movers, but in each frame it does it comes one step nearer, so everything has its turn.
fn rank_of(slot: Slot, at: u32) -> u32 {
    let single = atomicLoad(&state[S_ISOLATE]);
    if single != 0u { return u32(single != at + 1u); }
    if view_of(slot.page - 1u) == SPARE { return SPARE_RANK; }
    let shows = pages[slot.page - 1u] != 0u;
    // What stands in for finer pages is read where a lamp gives little light. With only its movers to draw it comes after what gives more.
    if shows && only_movers(slot) && priority_in(slot) < 10u { return come_nearer(BEHIND_RANK, slot.state >> 16u, true); }
    let soon = !shows || only_movers(slot);
    let comes_first = soon && view_of(slot.page - 1u) - shadows.next_view < shadows.next_count;
    let rank = min(priority_in(slot) + select(6u, 0u, soon), select(SPARE_RANK - 1u - LONG_RANKS, NEXT_RANK, comes_first));
    return come_nearer(rank, slot.state >> 16u, shows);
}
// Eviction is over. Borrow the top bit of the bucket until cs_slots rebuilds it.
// Read the page table here, after eviction and before cs_collect publishes any
// new entry. Two pages waiting for each other must never count as coverage.
const MUST_DRAW = 32768u;
fn needs_sun_page(page: u32) -> bool {
    let view = view_of(page);
    if view >= LEVELS || pages[page] != 0u { return false; }
    // No page can bypass a physical list limit, even at the coarsest level.
    if recovering() { return false; }
    // A receiver can use any resident ancestor, even when the intervening
    // pages are still waiting. Work in unwrapped coordinates at each level.
    // A changed sun direction can spread a page across a seam. The same
    // one-page margin as cs_above keeps the footprint at most 3 by 3:
    // expanding three consecutive indices by one each way then halving
    // leaves at most three. All of them must be present at the same level.
    var lo = vec2<i32>(place_of(view, page).xy);
    var hi = lo;
    for (var level = view + 1u; level < LEVELS; level++) {
        let child = shadows.levels[level - 1u];
        let reach = vec2<i32>(i32(child.turned));
        lo = (lo + child.inside - reach) >> vec2<u32>(1u);
        hi = (hi + child.inside + reach) >> vec2<u32>(1u);
        if any(lo < vec2<i32>(0)) || any(hi >= vec2<i32>(32)) { continue; }
        var covered = true;
        for (var y = lo.y; y <= hi.y; y++) {
            for (var x = lo.x; x <= hi.x; x++) {
                if pages[page_at(level, vec2<u32>(u32(x), u32(y)))] == 0u { covered = false; }
            }
        }
        if covered { return false; }
    }
    return true;
}
@compute @workgroup_size(64)
fn cs_rank(@builtin(global_invocation_id) id: vec3<u32>) {
    if id.x >= shadows.slots { return; }
    let slot = slots[id.x];
    if !waits(slot) || comes_later(slot.page - 1u) { return; }
    // A pair budget includes the coarse pages too. The parent ranks
    // precede their children so that a costly refresh can wait.
    if (shadows.fixed_budget == 1u || shadows.fixed_budget == 2u) && !paired_budget() && needs_sun_page(slot.page - 1u) {
        slots[id.x].state = slot.state | MUST_DRAW;
    }
    let rank = rank_of(slot, id.x);
    atomicAdd(&state[S_RANK_COUNT + rank], 1u);
    atomicAdd(&state[S_RANK_WORK + rank], cost_of(slot, id.x));
}

/// One of DRAW_, and the place under the movers + 1.
fn way_to_draw(slot: Slot, page: u32) -> vec2<u32> {
    let stirred = (slot.state & SLOT_STIRRED) != 0u || has(M_STIRRED, page);
    if !stirred || (shadows.flags & FLAG_MOVERS) == 0u { return vec2<u32>(DRAW_WHOLE, 0u); }
    let fresh = (slot.state & SLOT_FRESH) != 0u;
    if !fresh && (slot.state & SLOT_KEPT) != 0u { return vec2<u32>(DRAW_OVER, under_in(slot)); }
    let place = atomicAdd(&state[S_UNDER_TAKEN], 1u);
    if place >= atomicLoad(&state[S_UNDER_FREE]) { return vec2<u32>(DRAW_WHOLE, 0u); }
    return vec2<u32>(select(DRAW_FILL, DRAW_BUILD, fresh || (slot.state & SLOT_MIXED) != 0u), orders[O_FREE + place] + 1u);
}

/// What the pages before the first of each rank cost.
var<workgroup> sooner: array<u32, 32>;

/// Lists the wanted slots that have to be drawn, as many as the two limits allow and never none, and shows them to those who read the
/// table.
@compute @workgroup_size(64)
fn cs_collect(@builtin(global_invocation_id) id: vec3<u32>, @builtin(local_invocation_index) local: u32) {
    if local == 0u {
        var sum = 0u;
        for (var i = 0u; i < RANKS; i++) {
            sooner[i] = sum;
            sum += atomicLoad(&state[S_RANK_WORK + i]);
        }
        var most = frame_costs();
        // An even part of what is left in each of the frames, unless the lists have just been full. While things move, as much
        // comes as is drawn, and the last frame would have to draw all of it. So no part is more than twice the first.
        if shadows.finish_in != 0u && !recovering() {
            var part = sum / shadows.finish_in + 1u;
            // Every group stores the same number, and none reads it in the frame that stores it.
            if shadows.finish_in >= HURRY_BEGINS { atomicStore(&state[S_HURRY], part); } else { part = min(part, 2u * atomicLoad(&state[S_HURRY])); }
            most = max(most, min(part, HURRY_WORK));
        }
        asked_for = Known(0u, most, 0u);
    }
    let budget = workgroupUniformLoad(&asked_for).budget;
    if id.x >= shadows.slots { return; }
    let slot = slots[id.x];
    if !waits(slot) { return; }
    let page = slot.page - 1u;
    let view = view_of(page);
    if comes_later(page) {
        if pages[page] == 0u { atomicOr(&state[S_LATE + (view - SUN_VIEWS) / 32u], 1u << ((view - SUN_VIEWS) % 32u)); }
        return;
    }
    let rank = rank_of(slot, id.x);
    // A figure with its old shadow on itself flickers, which is far worse to see than an edge that gets sharp a little later. So
    // what moves may take half as much again.
    let strict = shadows.fixed_budget == 3u;
    let most = budget + select(0u, budget / 2u, !recovering() && shadows.fixed_budget != 1u && !strict && pages[page] != 0u && only_movers(slot));
    // Counting the end of the prefix keeps the last expensive page
    // for the next frame. The first always fits, even on a retry.
    let cost = cost_of(slot, id.x);
    let start = sooner[rank] + atomicAdd(&state[S_RANK_WORK_NEXT + rank], cost);
    var late = select(start >= most, start + cost > budget, paired_budget());
    // The spare table is filled evenly, whatever else there is to do.
    if rank == SPARE_RANK && !recovering() {
        let excess = atomicAdd(&state[S_RANK_NEXT + rank], 1u) * shadows.spare_left >= atomicLoad(&state[S_RANK_COUNT + rank]) + shadows.spare_left - 1u;
        // The spare table must be complete when it rotates into view.
        late = excess || (strict && late);
    }
    if late && (slot.state & MUST_DRAW) == 0u {
        if (slot.state >> 16u) < 255u { slots[id.x].state = slot.state + 65536u; }
        if view >= SUN_VIEWS && pages[page] == 0u { atomicOr(&state[S_LATE + (view - SUN_VIEWS) / 32u], 1u << ((view - SUN_VIEWS) % 32u)); }
        return;
    }
    // Only an isolated failure can change caster detail. Successful pages
    // stay cached at the chosen detail until their usual invalidation.
    if view < SUN_VIEWS && (budget == 1u || (paired_budget() && page_budget() == 1u)) {
        atomicStore(&masks[M_RETRY + view], atomicLoad(&state[S_RETRY + id.x]) & ~LOST_PAIR);
    }
    // Never mix a new mover with static geometry drawn in an older range.
    var redraw = slot;
    if view < SUN_VIEWS && pages[DEPTH_SHIFT + id.x] != 0u { redraw.state |= SLOT_FRESH; }
    let how = way_to_draw(redraw, page);
    orders[O_DRAWN + atomicAdd(&state[S_DRAWN], 1u)] = id.x | (how.x << 12u);
    if how.x == DRAW_WHOLE || how.x == DRAW_BUILD { atomicStore(&state[S_WORK + id.x * 2u], 1u); }
    atomicStore(&state[S_WORK + id.x * 2u + 1u], 0u);
    slots[id.x].priority = (slot.priority & NOT_UNDER) | (how.y << 8u);
    var is = SLOT_DRAWN;
    // When a list is full its old shadow stays. Without it a lamp would shine through everything for a frame.
    if pages[page] != 0u { is |= REPLACES; }
    if view < SUN_VIEWS && pages[page] != 0u {
        if pages[DEPTH_SHIFT + id.x] != 0u { atomicStore(&state[S_REBASE], 1u); }
    } else {
        pages[DEPTH_SHIFT + id.x] = 0u;
    }
    if how.x != DRAW_WHOLE {
        is |= SLOT_KEPT;
        slots[UNDER_SLOTS + how.y - 1u] = Slot(page + 1u, shadows.frame, id.x + 1u, 0u);
        // What is still stays as rough as it was.
        if how.x != DRAW_BUILD { is |= slot.state & SLOT_ROUGH; }
    }
    slots[id.x].state = is;
    pages[page] = id.x + 1u;
    let bit = 1u << (page % 32u);
    atomicOr(&masks[M_DRAWN + page / 32u], bit);
    if how.x == DRAW_WHOLE || how.x == DRAW_BUILD { atomicOr(&masks[M_STILL + page / 32u], bit); }
    if how.x == DRAW_BUILD { atomicOr(&masks[M_UNDER + page / 32u], bit); }
    let aim = aim_of(view, page);
    // The draw table wraps around. Collect the two axes in window coordinates so a strip
    // spanning the wrap stays contiguous. Keep movers out of the static mask.
    if aim < SUN_VIEWS && (shadows.flags & FLAG_STRIPS) != 0u {
        let xy = place_of(view, page).xy;
        let at = M_STRIPS + aim * 4u;
        atomicOr(&masks[at], 1u << xy.x);
        atomicOr(&masks[at + 1u], 1u << xy.y);
        if how.x == DRAW_WHOLE || how.x == DRAW_BUILD {
            atomicOr(&masks[at + 2u], 1u << xy.x);
            atomicOr(&masks[at + 3u], 1u << xy.y);
        }
    }
    atomicOr(&state[S_AIM_BITS + aim / 32u], 1u << (aim % 32u));
}

/// Shows the next views of a lamp that has moved from the first frame on in which nothing is missing in them.
@compute @workgroup_size(64)
fn cs_follow(@builtin(global_invocation_id) id: vec3<u32>) {
    if id.x >= shadows.light_count { return; }
    let light = shadows.lights[id.x];
    if light.candela >= 0.0 { return; }
    let word = S_SHOWN + (light.first - SUN_VIEWS) / 32u;
    let bit = 1u << ((light.first - SUN_VIEWS) % 32u);
    // They are new in this frame.
    if ((shadows.stale[light.first / 128u][light.first / 32u % 4u] >> (light.first % 32u)) & 1u) != 0u { atomicAnd(&state[word], ~bit); }
    var late = 0u;
    for (var i = 0u; i < light.count; i++) {
        let view = light.first - SUN_VIEWS + i;
        late |= (atomicLoad(&state[S_LATE + view / 32u]) >> (view % 32u)) & 1u;
    }
    if late == 0u { atomicOr(&state[word], bit); }
    if (atomicLoad(&state[word]) & bit) != 0u { pages[LIGHT_BASE + page_views[light.first].light] = light.first; }
}

/// Writes for each page of a local light's view the finest page that is there, itself or one with coarser texels. So
/// whoever reads a shadow needs one look into the table instead of one for each level.
@compute @workgroup_size(64)
fn cs_answers(@builtin(global_invocation_id) id: vec3<u32>) {
    // Two workgroups a view, of which the second has only 21 pages.
    let view = id.x / 128u;
    let at = id.x % 128u;
    if at > WHOLE { return; }
    let base = LOCAL_PAGES + view * LOCAL_STRIDE;
    let first = local_level_of(at);
    let side = LOCAL_SIDE >> first;
    var place = vec2<u32>((at - level_start(first)) % side, (at - level_start(first)) / side);
    var answer = 0u;
    for (var level = first; level < LOCAL_LEVELS; level++) {
        let slot = pages[base + level_start(level) + place.y * (LOCAL_SIDE >> level) + place.x];
        if slot != 0u {
            answer = slot | (level << 16u);
            break;
        }
        place >>= vec2<u32>(1u);
    }
    pages[ANSWERS + view * LOCAL_STRIDE + at] = answer;
}
