// args.wgsl: sizes of the dispatches and draws that follow. Goes after common.wgsl, views.wgsl and store.wgsl.
@group(0) @binding(2) var<uniform> size_of: vec4<u32>;
/// Of the culling run.
@group(2) @binding(2) var<storage, read_write> counters: array<atomic<u32>, 64>;

fn rows(groups: u32) -> vec4<u32> { return vec4<u32>(min(groups, ROW), (groups + ROW - 1u) / ROW, 1u, 0u); }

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
        case 2u: { args[A_CLUSTERS] = rows((min(atomicLoad(&counters[C_CLUSTERS + 1u]), CLUSTER_CAP) + 63u) / 64u); }
        case 3u: {
            let seen = min(atomicLoad(&counters[C_VISIBLE]), VISIBLE_CAP);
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
        case 7u: { args[A_SWAYS] = rows(min(atomicLoad(&state[S_SWAY_PAIRS]), sway_capacity())); }
        case 6u: { args[A_INSTANCES] = rows(min(atomicLoad(&state[S_GROUPS]), GROUP_CAP)); }
        default: {
            args[A_CLEAR] = vec4<u32>(6u, atomicLoad(&state[S_DRAWN]), 0u, 0u);
            args[A_HIDES] = rows(atomicLoad(&state[S_DRAWN]));
            let stopped = atomicLoad(&counters[C_OVERFLOW]);
            var overflow = stopped & 255u;
            let lost_views = (stopped >> 8u) | atomicLoad(&state[S_LOST_VIEWS]);
            // Later stages saw only the entries that fit upstream. Scale their
            // demand back up before estimating the next batch, with room for
            // differences between pages. No readback or CPU wait.
            var demand = f32(atomicLoad(&state[S_GROUPS])) / f32(GROUP_CAP);
            if (overflow & 1u) != 0u {
                var nodes = 0u;
                for (var level = 0u; level < 16u; level++) {
                    nodes = max(nodes, atomicLoad(&counters[C_NODES_P1 + level]));
                }
                demand = max(1.0, demand) * max(1.0, f32(nodes) / f32(QUEUE_CAP));
            }
            let clusters = f32(atomicLoad(&counters[C_CLUSTERS + 1u])) / f32(CLUSTER_CAP);
            let visible = f32(atomicLoad(&counters[C_VISIBLE])) / f32(VISIBLE_CAP);
            demand = max(demand, max(1.0, demand) * clusters);
            demand = max(demand, max(1.0, demand) * visible);
            var load = f32(atomicLoad(&state[S_SWAY_PAIRS])) / f32(sway_capacity());
            if atomicLoad(&state[S_GROUPS]) > GROUP_CAP { overflow |= 32u; }
            if atomicLoad(&state[S_SWAY_PAIRS]) > sway_capacity() { overflow |= 64u; }
            let short = atomicLoad(&state[S_SHORT]);
            let short_inside = atomicLoad(&state[S_SHORT_INSIDE]);
            let inside = atomicLoad(&state[S_INSIDE]);
            if short + short_inside > SHORT_PAIRS_CAP || inside > INSIDE_PAIRS_CAP { overflow |= 8u; }
            load = max(load, max(f32(short + short_inside) / f32(SHORT_PAIRS_CAP), f32(inside) / f32(INSIDE_PAIRS_CAP)));
            // Lists filled from opposite ends may have overwritten either side.
            var collision = short + short_inside > SHORT_PAIRS_CAP && min(short, short_inside) != 0u;
            args[A_SHORT] = vec4<u32>(3u * SHORT_TRIANGLES, min(short, SHORT_PAIRS_CAP), 0u, 0u);
            args[A_INSIDE] = vec4<u32>(372u, min(inside, INSIDE_PAIRS_CAP), 0u, 0u);
            args[A_SHORT_INSIDE] = vec4<u32>(3u * SHORT_TRIANGLES, min(short_inside, SHORT_PAIRS_CAP), 0u, 0u);
            for (var bin = 0u; bin < 4u; bin++) {
                let count = atomicLoad(&state[S_PAIRS + bin]);
                let under = atomicLoad(&state[S_UNDER_PAIRS + bin]);
                load = max(load, f32(count + under) / f32(pairs_cap(bin)));
                if count + under > pairs_cap(bin) { overflow |= 8u; collision |= min(count, under) != 0u; }
                if bin < 2u {
                    args[A_DRAWS + bin] = vec4<u32>(372u, min(count, pairs_cap(bin)), 0u, 0u);
                    args[A_UNDER_DRAWS + bin] = vec4<u32>(372u, min(under, pairs_cap(bin)), 0u, 0u);
                }
            }
            for (var list = 0u; list < 4u; list++) {
                let count = atomicLoad(&state[S_TRIANGLES + list]);
                let under = atomicLoad(&state[S_UNDER_TRIANGLES + list]);
                load = max(load, f32(count + under) / f32(LIST_TRIANGLES));
                if count + under > LIST_TRIANGLES { overflow |= 16u; collision |= min(count, under) != 0u; }
                let corners = select(15u, 3u, list < 2u);
                args[A_DRAWS + 2u + list] = vec4<u32>(corners * min(count, LIST_TRIANGLES), 1u, 0u, 0u);
                args[A_UNDER_DRAWS + 2u + list] = vec4<u32>(corners * min(under, LIST_TRIANGLES), 1u, 0u, 0u);
            }
            let batch = atomicLoad(&state[S_DRAWN]);
            demand = max(demand, max(1.0, demand) * load);
            let fit = u32(f32(batch) * 0.8 / max(demand, 0.001));
            atomicStore(&state[S_FIT], select(clamp(fit, 1u, shadows.slots), 0u, batch == 0u));
            atomicStore(&state[S_ISOLATE], 0u);
            if overflow != 0u {
                // Withdraw incomplete entries before lighting reads the table.
                // A dropped cluster only implicates pages of its own view.
                // A dropped pair identifies the slot exactly.
                for (var i = 0u; i < batch; i++) {
                    let at = orders[O_DRAWN + i] & 4095u;
                    let page = slots[at].page - 1u;
                    let view = view_of(page);
                    let retry = atomicLoad(&state[S_RETRY + at]);
                    if collision || (lost_views & (1u << min(view, SUN_VIEWS))) != 0u || (retry & LOST_PAIR) != 0u {
                        if (slots[at].state & REPLACES_SUN) != 0u {
                            // Suppress clears, draws and wind updates for this slot.
                            // The old depth and its adjustment remain readable.
                            slots[at].state = SLOT_STALE | SLOT_FRESH;
                            orders[O_DRAWN + i] = at | (15u << 12u);
                            atomicAnd(&state[S_RETRY + at], ~LOST_PAIR);
                        } else {
                            pages[page] = 0u;
                        }
                        if batch == 1u && view < SUN_VIEWS {
                            atomicStore(&state[S_ISOLATE], at + 1u);
                            atomicStore(&state[S_RETRY + at], min((retry & ~LOST_PAIR) + 1u, 16u));
                        }
                    }
                }
            }
            if atomicLoad(&state[S_REBASE]) != 0u {
                for (var i = 0u; i < batch; i++) {
                    let at = orders[O_DRAWN + i] & 4095u;
                    if (slots[at].state & SLOT_DRAWN) != 0u { pages[DEPTH_SHIFT + at] = 0u; }
                }
            }
            atomicStore(&state[S_OVERFLOW], overflow);
        }
    }
}
