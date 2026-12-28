// args.wgsl: sizes of the dispatches and draws that follow. Goes after common.wgsl, views.wgsl and store.wgsl.
@group(0) @binding(2) var<uniform> size_of: vec4<u32>;
/// Of the culling run.
@group(2) @binding(2) var<storage, read_write> counters: array<atomic<u32>, 64>;

fn rows(groups: u32) -> vec4<u32> { return vec4<u32>(min(groups, ROW), (groups + ROW - 1u) / ROW, 1u, 0u); }

// The previous contents of a slot predict its cost poorly after a window moves.
// Before expanding or drawing anything, withdraw the entire batch if it grew too
// large. A missing entry falls back to the parent. Never publish half a shadow.
fn within_budget(work: u32) -> bool {
    if shadows.fixed_budget == 0u || shadows.work_limit > MOST_SHADOW_WORK { return true; }
    let count = min(atomicLoad(&state[S_DRAWN]), MOST_SLOTS);
    if count == 0u { return true; }
    let fits = work <= shadows.work_limit;
    for (var i = 0u; i < count; i++) {
        let index = orders[O_DRAWN + i] & 4095u;
        if fits {
            if size_of.x == 3u { atomicStore(&state[S_RETRY + index], 0u); }
        } else {
            let page = slots[index].page - 1u;
            pages[page] = 0u;
            slots[index].state = SLOT_STALE | SLOT_FRESH;
            slots[index].priority &= NOT_UNDER;
            let retry = atomicLoad(&state[S_RETRY + index]);
            atomicStore(&state[S_RETRY + index], select(1u, min(retry + 1u, 6u), count == 1u));
        }
    }
    if !fits {
        atomicStore(&state[S_DRAWN], 0u);
        atomicStore(&state[S_CALM], 0u);
    }
    return fits;
}

@compute @workgroup_size(1)
fn cs_sizes() {
    switch size_of.x {
        case 0u: {
            args[A_TOUCH] = rows((boxes_known() * shadows.view_count + 63u) / 64u);
        }
        case 1u: {
            // The aims with a page to draw, one after the other.
            var busy = 0u;
            for (var word = 0u; word < AIM_WORDS; word++) {
                var bits = atomicLoad(&state[S_AIM_BITS + word]);
                while bits != 0u {
                    orders[O_BUSY + busy] = word * 32u + firstTrailingBit(bits);
                    bits &= bits - 1u;
                    busy++;
                }
            }
            atomicStore(&state[S_BUSY], busy);
            let calm = atomicLoad(&state[S_DRAWN]) == 0u && atomicLoad(&state[S_UNREST]) == 0u;
            atomicStore(&state[S_CALM], select(0u, atomicLoad(&state[S_CALM]) + 1u, calm));
            args[A_GROUPS] = rows((busy * shadows.group_count + 63u) / 64u);
        }
        case 2u: {
            let listed = atomicLoad(&counters[C_CLUSTERS + 1u]);
            let accepted = within_budget((listed + 31u) / 32u);
            args[A_CLUSTERS] = rows(select(0u, (min(listed, CLUSTER_CAP) + 63u) / 64u, accepted));
        }
        case 3u: {
            let visible = atomicLoad(&counters[C_VISIBLE]);
            let bricks = atomicLoad(&counters[C_CUBES]) / 6u;
            // Charge both traversal and the geometry that survives. One unit
            // covers 32 tests, one cluster draw or a group of 16 bricks.
            let work = (atomicLoad(&counters[C_CLUSTERS + 1u]) + 31u) / 32u + visible + (bricks + 15u) / 16u;
            let seen = select(0u, min(visible, VISIBLE_CAP), within_budget(work));
            atomicStore(&state[S_SEEN], seen);
            args[A_EXPAND] = rows((seen + 63u) / 64u);
        }
        case 4u: {
            var far = 0u;
            for (var bin = 2u; bin < 4u; bin++) {
                far += min(atomicLoad(&state[S_PAIRS + bin]), pairs_cap(bin)) + min(atomicLoad(&state[S_UNDER_PAIRS + bin]), pairs_cap(bin));
            }
            args[A_TRIANGLES] = rows(far);
        }
        case 7u: { args[A_SWAYS] = rows(min(atomicLoad(&state[S_SWAY_PAIRS]), SWAY_PAIRS_CAP)); }
        case 6u: { args[A_INSTANCES] = rows(min(atomicLoad(&state[S_GROUPS]), GROUP_CAP)); }
        default: {
            args[A_CLEAR] = vec4<u32>(6u, atomicLoad(&state[S_DRAWN]), 0u, 0u);
            args[A_HIDES] = rows(atomicLoad(&state[S_DRAWN]));
            var overflow = atomicLoad(&counters[C_OVERFLOW]);
            if atomicLoad(&state[S_GROUPS]) > GROUP_CAP { overflow |= 32u; }
            if atomicLoad(&state[S_SWAY_PAIRS]) > SWAY_PAIRS_CAP { overflow |= 64u; }
            let short = atomicLoad(&state[S_SHORT]);
            let short_inside = atomicLoad(&state[S_SHORT_INSIDE]);
            let inside = atomicLoad(&state[S_INSIDE]);
            if short + short_inside > SHORT_PAIRS_CAP || inside > INSIDE_PAIRS_CAP { overflow |= 8u; }
            args[A_SHORT] = vec4<u32>(3u * SHORT_TRIANGLES, min(short, SHORT_PAIRS_CAP), 0u, 0u);
            args[A_INSIDE] = vec4<u32>(372u, min(inside, INSIDE_PAIRS_CAP), 0u, 0u);
            args[A_SHORT_INSIDE] = vec4<u32>(3u * SHORT_TRIANGLES, min(short_inside, SHORT_PAIRS_CAP), 0u, 0u);
            for (var bin = 0u; bin < 4u; bin++) {
                let count = atomicLoad(&state[S_PAIRS + bin]);
                let under = atomicLoad(&state[S_UNDER_PAIRS + bin]);
                if count + under > pairs_cap(bin) { overflow |= 8u; }
                if bin < 2u {
                    args[A_DRAWS + bin] = vec4<u32>(372u, min(count, pairs_cap(bin)), 0u, 0u);
                    args[A_UNDER_DRAWS + bin] = vec4<u32>(372u, min(under, pairs_cap(bin)), 0u, 0u);
                }
            }
            for (var list = 0u; list < 4u; list++) {
                let count = atomicLoad(&state[S_TRIANGLES + list]);
                let under = atomicLoad(&state[S_UNDER_TRIANGLES + list]);
                if count + under > LIST_TRIANGLES { overflow |= 16u; }
                let corners = select(15u, 3u, list < 2u);
                args[A_DRAWS + 2u + list] = vec4<u32>(corners * min(count, LIST_TRIANGLES), 1u, 0u, 0u);
                args[A_UNDER_DRAWS + 2u + list] = vec4<u32>(corners * min(under, LIST_TRIANGLES), 1u, 0u, 0u);
            }
            atomicStore(&state[S_OVERFLOW], overflow);
        }
    }
}
