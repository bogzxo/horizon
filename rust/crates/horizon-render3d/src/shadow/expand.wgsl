// expand.wgsl: from visible clusters to pairs of a cluster and a page it touches. Goes after common.wgsl,
// geometry.wgsl, views.wgsl and store.wgsl.

/// Texels a cluster may reach past a page. The fragments there are thrown away, which costs less than cutting
/// the triangles. Clusters that reach further are cut.
const GUARD = 128.0;
/// More than all rounding in the comparison of an error with its limit.
const ROUGHLY = 1.001;

/// How far the bones stretch a figure at most, as cull.wgsl has it.
fn stretch_of(instance: u32) -> f32 {
    let pose = instances[instance].pose;
    if pose == 0u { return 1.0; }
    return instances[pose].world[1].w;
}
/// Whether the cluster stands in for a finer one that isn't in memory yet. Only the culling decides which geometry is
/// asked for, and its stamp says that it did so in this frame. Without the stamp a rounding here that differs from the one
/// there would leave a page waiting for geometry that nobody asks for. The error only sorts out what others asked for.
fn is_rough(c: GpuClusterHeader, instance: u32, aim: u32) -> bool {
    let view = view_of_aim(aim);
    if c.child_page == NONE || page_slots[c.child_page] != NONE { return false; }
    if page_slots[shadows.page_capacity + c.child_page] != shadows.stamp { return false; }
    var sphere = c.lod_sphere;
    let pose = instances[instance].pose;
    // As cull.wgsl has it.
    if pose != 0u { sphere = instances[pose].world[0]; }
    if eye_cut(aim, instances[instance]) {
        let scale = instances[instance].max_scale;
        let away = distance(to_world(instances[instance].world, sphere.xyz), shadows.eye_scale.xyz);
        let nearest = max(away - sphere.w * scale, shadows.eye_limits.x);
        return c.self_error * scale * shadows.eye_scale.w * ROUGHLY > nearest * max(nearest * shadows.eye_limits.y, 1.0);
    }
    let scale = lod_scale_of(aim, instances[instance].flags, instances[instance].user);
    let error = c.self_error * stretch_of(instance) * instances[instance].max_scale * scale * ROUGHLY;
    if page_views[view].kind == 0u { return error > 1.0; }
    let away = length(to_world(instances[instance].world, sphere.xyz) - page_views[view].origin);
    return error > max(away - sphere.w * instances[instance].max_scale, page_views[view].near);
}
/// Whether a box lies wholly behind what the next coarser level shows there, so that nobody who can see the light can see it.
/// That level is up to two of its texels off, and its cells hold their farthest texel, so holes in what stands in front count.
fn is_hidden(aim: u32, center: vec3<f32>, extent: vec3<f32>) -> bool {
    var coarser = aim + 1u;
    if aim >= SUN_VIEWS {
        if level_of_aim(aim) + 1u >= LOCAL_LEVELS { return false; }
        coarser = aim + LOCAL_VIEWS;
    } else if coarser >= LEVELS || shadows.levels[aim].turned != 0u {
        return false;
    }
    let foot = footprint(coarser, center, extent);
    if foot.beside || foot.lo.x > foot.hi.x { return false; }
    let texels = f32(side_of(coarser) * PAGE);
    let last = vec2<f32>(texels - 1.0);
    let lo = vec2<u32>(clamp(foot.lo - 1.0, vec2<f32>(0.0), last)) / (PAGE / HIDE_CELLS);
    let hi = vec2<u32>(clamp(foot.hi + 1.0, vec2<f32>(0.0), last)) / (PAGE / HIDE_CELLS);
    // What is that large is hardly ever hidden, and asking takes a while.
    if any(hi - lo > vec2<u32>(5u)) { return false; }
    // Depth is reversed. In a lamp's view a texel is as wide as a part of the distance, and so is the way to stay clear of.
    var nearest = foot.nearest * (1.0 + 8.0 / texels);
    if aim < SUN_VIEWS {
        let m = page_views[coarser].view_proj;
        nearest = foot.nearest + 6.0 / texels * length(vec3<f32>(m[0].z, m[1].z, m[2].z)) / length(vec3<f32>(m[0].x, m[1].x, m[2].x));
    }
    for (var y = lo.y; y <= hi.y; y++) {
        for (var x = lo.x; x <= hi.x; x++) {
            let page = page_at(coarser, vec2<u32>(x, y) / HIDE_CELLS);
            let slot = pages[page];
            if slot == 0u { return false; }
            let words = hides_at(slot - 1u);
            if pages[words] != page + 1u { return false; }
            let cell = (y % HIDE_CELLS) * HIDE_CELLS + x % HIDE_CELLS;
            if bitcast<f32>(pages[words + 1u + cell] & 0x7fffffffu) <= nearest { return false; }
        }
    }
    return true;
}
/// The box around a cluster as the bones hold it, in the space of its mesh: its middle, and half its size. The box of a pose
/// is around the whole figure. With that one every part of a figure would be drawn into every page the figure touches. That
/// is so much that the pages would have to take turns, and then an arm throws its shadow from where it was some frames ago.
fn box_in_pose(cluster: u32, instance: u32) -> array<vec3<f32>, 2> {
    let data = cluster_data(cluster);
    let count = vertex_count(cluster);
    var lo = vec3<f32>(1e30);
    var hi = vec3<f32>(-1e30);
    for (var vertex = 0u; vertex < count; vertex++) {
        let at = placed(cluster, data, vertex, instance);
        lo = min(lo, at);
        hi = max(hi, at);
    }
    return array<vec3<f32>, 2>((lo + hi) * 0.5, (hi - lo) * 0.5);
}
fn bin_of(foot: Footprint, place: vec2<u32>, masked: u32) -> u32 {
    let start = vec2<f32>(place * PAGE);
    let far = foot.beside || any(foot.lo < start - GUARD) || any(foot.hi > start + f32(PAGE) + GUARD);
    return masked + select(0u, 2u, far);
}
/// Texels by which a cluster has to stay clear of the edges of its page to be drawn without looking at them. More than all rounding.
/// The box around bricks has their cells and not the cards that are drawn for them, which reach some cells further, so those are never inside.
const CLEAR_OF = 1.0;
fn is_inside(cluster: u32, foot: Footprint, place: vec2<u32>) -> bool {
    let start = vec2<f32>(place * PAGE);
    return !has_bricks(cluster) && !foot.beside && all(foot.lo >= start + CLEAR_OF) && all(foot.hi <= start + f32(PAGE) - CLEAR_OF);
}

// FXC can't write to a place in a vector or an array that is only known at run time, in a loop.
fn one_in(bin: u32) -> vec4<u32> { return vec4<u32>(vec4<u32>(bin) == vec4<u32>(0u, 1u, 2u, 3u)); }
fn take_pairs(counter: u32, count: u32) -> u32 {
    if count == 0u { return 0u; }
    return atomicAdd(&state[counter], count);
}

/// 1 draws opaque clusters with few triangles by themselves, see trial.rs.
const TRIAL_SHORT_PAIRS = 0u;
/// 1 draws opaque clusters that lie wholly inside a page without a fragment shader, see trial.rs.
const TRIAL_INSIDE_PAIRS = 0u;
// The pairs that aren't in the four usual lists: with few triangles, inside the page, or both.
const ALONE_SHORT = 1u; const ALONE_INSIDE = 2u; const ALONE_BOTH = 3u;

@compute @workgroup_size(64)
fn cs_expand(@builtin(workgroup_id) group: vec3<u32>, @builtin(local_invocation_index) local: u32) {
    let at = number(group, local);
    if at >= atomicLoad(&state[S_SEEN]) { return; }
    let item = visible_clusters[at];
    let aim = aim_in(item.instance);
    let moves = (item.instance & MOVER) != 0u;
    let wants = select(DRAWN_STILL, DRAWN_ANY, moves);
    let instance = item.instance & ((1u << VIEW_SHIFT) - 1u);
    let c = headers[item.cluster];
    let world = instances[instance].world;
    // The finer shape that is missing may reach into a page this one doesn't touch, and that page has to wait too.
    let rough = is_rough(c, instance, aim);
    let more = select(0.0, c.self_error * stretch_of(instance) * instances[instance].max_scale, rough);
    var center = c.cull_center;
    var extent = c.half_extent;
    let pose = instances[instance].pose;
    if is_posed(item.cluster, instance) || uses_shapes(item.cluster, instance, false) {
        let around = box_in_pose(item.cluster, instance);
        center = around[0];
        extent = around[1];
    }
    let middle = to_world(world, center);
    let half = to_world_extent(world, extent) + more;
    let debris_cutoff = shadows.eye_limits.w;
    // Keep the same bit as GpuInstance::user in horizon_nanite::gpu. Only posed pieces use it here.
    if debris_cutoff != 0.0 && pose != 0u && (instances[instance].user & 0x80000000u) != 0u {
        let radius = length(half);
        let nearest = max(distance(middle, shadows.eye_scale.xyz) - radius, shadows.eye_limits.x);
        let cutoff = abs(debris_cutoff) * select(1.0, nearest, debris_cutoff > 0.0);
        if 2.0 * radius < cutoff { return; }
    }
    let foot = footprint(aim, middle, half);
    let flags = instances[instance].flags;
    // What moves by itself is drawn over the page as it stands, plants too.
    let sways = !moves && pose == 0u && wind_in_page(aim) && (flags & INSTANCE_SWAYS) != 0u && (c.layout_bits & CLUSTER_SWAYS) != 0u;
    if !sways && (shadows.flags & FLAG_LEAVES_HIDDEN) != 0u && is_hidden(aim, middle, half) { return; }
    var wide = foot;
    if sways {
        var reach = sway_room_of(c.layout_bits);
        if TRIAL_SUN_SWAY_BOUNDS != 0u && aim < SUN_VIEWS && (instances[instance].user & 0x7000u) != 0x7000u {
            reach = projected_reach(aim, instances[instance], field_reach(c.layout_bits, c.group, c.counts >> 24u));
        }
        wide = footprint(aim, to_world(world, center), to_world_extent(world, extent + reach) + more);
    }
    var found = all_of(aim);
    if !wide.beside { found = touched(aim, wide.lo, wide.hi); }
    if !found.any { return; }
    var own = found;
    if sways && !foot.beside { own = touched(aim, foot.lo, foot.hi); }
    // Leaves without holes need no look at their map. The pipelines without one draw both sides, as leaves need it.
    let is_masked = caster_phase(flags, instances[instance].user) != 0u ||
        ((flags & INSTANCE_NO_HOLES) == 0u && (((c.layout_bits >> 8u) & 1u) != 0u || (flags & INSTANCE_FORCE_MASKED) != 0u));
    let masked = select(BIN_OPAQUE, BIN_MASKED, is_masked);
    var next = vec4<u32>(0u);
    var next_under = vec4<u32>(0u);
    var next_sway = 0u;
    let is_short = TRIAL_SHORT_PAIRS != 0u && !is_masked && triangle_count(item.cluster) <= SHORT_TRIANGLES;
    var next_alone = vec4<u32>(0u);
    // Counts, takes its places, and then fills them.
    for (var round = 0u; round < 2u; round++) {
        for (var row = found.lo.y; row <= found.hi.y; row++) {
            for (var column = found.lo.x; column <= found.hi.x; column++) {
                let page = page_at(aim, vec2<u32>(column, row));
                if !is_drawn(wants, page) { continue; }
                let upright = sways && is_upright(pages[page] - 1u);
                if sways {
                    if !upright {
                        if round == 1u { put_sway(next_sway, at, page); }
                        next_sway++;
                    }
                    // Only the wind brings it into this page.
                    if !own.any || column < own.lo.x || column > own.hi.x || row < own.lo.y || row > own.hi.y {
                        if round == 1u && paired_budget() {
                            let slot = pages[page] - 1u;
                            atomicAdd(&state[S_WORK + slot * 2u], 1u);
                        }
                        continue;
                    }
                }
                let bin = bin_of(foot, vec2<u32>(column, row), masked);
                let under = !moves && (!sways || upright) && is_drawn(DRAWN_UNDER, page);
                if bin == BIN_OPAQUE && !under {
                    let inside = TRIAL_INSIDE_PAIRS != 0u && is_inside(item.cluster, foot, vec2<u32>(column, row));
                    let alone = select(0u, ALONE_SHORT, is_short) + select(0u, ALONE_INSIDE, inside);
                    if alone != 0u {
                        if round == 1u { put_alone(alone, lane(next_alone, alone), at, page, rough, moves); }
                        next_alone += one_in(alone);
                        continue;
                    }
                }
                if round == 1u { put_pair(bin, select(next[bin], next_under[bin], under), at, page, rough, under, moves); }
                if under { next_under += one_in(bin); } else { next += one_in(bin); }
            }
        }
        if round == 0u {
            next = vec4<u32>(take_pairs(S_PAIRS, next.x), take_pairs(S_PAIRS + 1u, next.y), take_pairs(S_PAIRS + 2u, next.z),
                take_pairs(S_PAIRS + 3u, next.w));
            next_under = vec4<u32>(take_pairs(S_UNDER_PAIRS, next_under.x), take_pairs(S_UNDER_PAIRS + 1u, next_under.y),
                take_pairs(S_UNDER_PAIRS + 2u, next_under.z), take_pairs(S_UNDER_PAIRS + 3u, next_under.w));
            next_sway = take_pairs(S_SWAY_PAIRS, next_sway);
            next_alone = vec4<u32>(0u, take_pairs(S_SHORT, next_alone.y), take_pairs(S_INSIDE, next_alone.z), take_pairs(S_SHORT_INSIDE, next_alone.w));
        }
    }
}
fn put_sway(at: u32, visible: u32, page: u32) {
    let slot = pages[page] - 1u;
    if at < sway_capacity() { pairs[SWAY_PAIRS + at] = visible | (slot << PAIR_SLOT); }
    else { lost_pair(slot); }
    atomicOr(&state[S_SWAYS + slot / 32u], 1u << (slot % 32u));
}
fn put_pair(bin: u32, at: u32, visible: u32, page: u32, rough: bool, under: bool, moves: bool) {
    let slot = pages[page] - 1u;
    let cap = pairs_cap(bin);
    if at < cap {
        pairs[pairs_from(bin) + select(at, cap - 1u - at, under)] = visible | (slot << PAIR_SLOT) | select(0u, PAIR_UNDER, under);
    } else { lost_pair(slot); }
    let cost = select(select(1u, WORK_FAR, bin >= 2u), SMALL_PAIRS / pairs_cap(bin), paired_budget());
    count_pair(slot, cost, rough, moves);
}
fn put_alone(alone: u32, at: u32, visible: u32, page: u32, rough: bool, moves: bool) {
    let slot = pages[page] - 1u;
    let inside = alone == ALONE_INSIDE;
    let cap = select(SHORT_PAIRS_CAP, INSIDE_PAIRS_CAP, inside);
    if at < cap {
        pairs[select(SHORT_PAIRS, INSIDE_PAIRS, inside) + select(at, cap - 1u - at, alone == ALONE_BOTH)] = visible | (slot << PAIR_SLOT);
    } else { lost_pair(slot); }
    count_pair(slot, 1u, rough, moves);
}
/// Notes what a pair says about the page in this slot.
fn count_pair(slot: u32, work: u32, rough: bool, moves: bool) {
    atomicAdd(&state[S_WORK + slot * 2u + u32(moves)], work);
    if moves { atomicOr(&state[S_MIXED + slot / 32u], 1u << (slot % 32u)); }
    if rough { atomicOr(&state[S_ROUGH + slot / 32u], 1u << (slot % 32u)); }
}
