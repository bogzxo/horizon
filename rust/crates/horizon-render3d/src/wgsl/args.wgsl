// args.wgsl: cs_make_args (plan section 5.2). Turns counters into the arguments of the next dispatches and draws.
struct DispatchArgs { x: u32, y: u32, z: u32, pad: u32 }                                    // 16 bytes
struct DrawArgs { vertex_count: u32, instance_count: u32, first_vertex: u32, first_instance: u32 }  // 16 bytes
struct FrameArgs {                    // 128 bytes, INDIRECT | STORAGE
    clusters: array<DispatchArgs, 2>, // by pass
    occluded_instances: DispatchArgs,
    software: DispatchArgs,           // of the pass being recorded
    draws: array<DrawArgs, 4>,        // pass 1 opaque, pass 1 masked, pass 2 opaque, pass 2 masked
}
struct ArgsParams { step: u32, mesh_shaders: u32, pad1: u32, pad2: u32 }
@group(0) @binding(0) var<uniform> args_params: ArgsParams;
@group(0) @binding(1) var<storage, read_write> counters: array<u32, 64>;
@group(0) @binding(2) var<storage, read_write> frame_args: FrameArgs;
@group(0) @binding(3) var<storage, read_write> node_args_even: array<DispatchArgs, 32>;

fn groups(count: u32, cap: u32, size: u32) -> DispatchArgs {
    return DispatchArgs((min(count, cap) + size - 1u) / size, 1u, 1u, 0u);
}
/// How many clusters of a bin come from place `first` of its list on. Culling counts only what has a place in the lists,
/// but nothing here may rely on that: what is drawn past the end of a list belongs to another bin or to nobody.
fn listed(bin: u32, first: u32) -> u32 { return min(counters[C_RASTER + bin], VISIBLE_CAP) - min(first, VISIBLE_CAP); }
/// Tier 1 reads the first three words as the task grid of `draw_mesh_tasks_indirect`, 32 clusters a group.
fn draw(bin: u32, first: u32) -> DrawArgs {
    let count = listed(bin, first);
    if args_params.mesh_shaders == 1u { return DrawArgs((count + 31u) / 32u, 1u, 1u, 0u); }
    return DrawArgs(MAX_TRIANGLES * 3u, count, 0u, 0u);
}
/// One group a cluster, in rows of 128: a single row could pass the limit of 65,535 groups.
fn rows(count: u32) -> DispatchArgs { return DispatchArgs(min(count, 128u), (count + 127u) / 128u, 1u, 0u); }

/// Steps: 0 after pass 1 nodes, 1 after pass 1 clusters, 2 after pass 2 instances, 3 after pass 2 nodes,
/// 4 after pass 2 clusters.
@compute @workgroup_size(1)
fn cs_make_args() {
    switch args_params.step {
        case 0u: { frame_args.clusters[0] = groups(counters[C_CLUSTERS], CLUSTER_CAP, 64u); }
        case 1u: {
            frame_args.draws[0] = draw(BIN_OPAQUE, 0u);
            frame_args.draws[1] = draw(BIN_MASKED, 0u);
            frame_args.software = rows(listed(BIN_SOFTWARE, 0u));
            for (var bin = 0u; bin < 3u; bin++) { counters[C_RASTER_P1 + bin] = counters[C_RASTER + bin]; }
            frame_args.occluded_instances = groups(counters[C_OCCLUDED_INSTANCES], QUEUE_CAP, 64u);
        }
        case 2u: { node_args_even[C_NODES_P2] = groups(counters[C_NODES_P2], QUEUE_CAP, 8u); }
        case 3u: {
            if counters[C_GROVE_SKIPPED] != 0u { counters[C_GROVE_PRIOR] = counters[C_GROVE_SKIPPED]; }
            frame_args.clusters[1] = groups(max(counters[C_CLUSTERS + 1u], counters[C_GROVE_SKIPPED]), CLUSTER_CAP, 64u);
        }
        default: {
            // After the second instance pass its dispatch slot is free.
            if counters[C_GROVE_SKIPPED] != 0u { frame_args.occluded_instances = rows(min(counters[C_GROVE_SKIPPED], CLUSTER_CAP)); }
            // Shadows append requests after both camera passes.
            counters[C_CAMERA_REQUESTS] = counters[C_REQUESTS];
            frame_args.draws[2] = draw(BIN_OPAQUE, counters[C_RASTER_P1 + BIN_OPAQUE]);
            frame_args.draws[3] = draw(BIN_MASKED, counters[C_RASTER_P1 + BIN_MASKED]);
            frame_args.software = rows(listed(BIN_SOFTWARE, counters[C_RASTER_P1 + BIN_SOFTWARE]));
        }
    }
}
