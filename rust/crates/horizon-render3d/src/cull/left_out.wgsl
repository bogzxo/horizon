// left_out.wgsl: which clusters a view leaves out and why. Goes after cull.wgsl with `LEFT_OUT`, whose instance and node passes then
// leave nothing out. It asks for no page and marks none as used, so looking at what isn't drawn changes nothing of what is.

struct LeftOutArgs {                  // INDIRECT | STORAGE
    clusters: GpuDispatchArgs,
    draw: array<u32, 4>,              // vertices, instances, first vertex, first instance
}
@group(2) @binding(7) var<storage, read_write> left_out_args: LeftOutArgs;

/// The most clusters that are drawn of those left out, `left_out::MOST`. All are counted.
const MOST_LEFT_OUT = 131072u;
/// The counter that says how many clusters stand for one of the list. It stays from frame to frame: each frame finds out for the next
/// one how many are too many.
const C_THIN = 58u;

/// Whether this is the level of detail of a cluster's place, as far as its pages are there.
fn is_the_level(c: GpuClusterHeader, instance: u32) -> bool {
    let refined = refine(sphere_of(instance, c.parent_sphere), sphere_of(instance, c.lod_sphere), errors_of(c) * stretch_of(instance),
                         instances[instance].world, instances[instance].max_scale, error_scale(instance), falloff(instance), group_distances(instance, c));
    return refined.x && resident(c.page) && (!refined.y || c.child_page == NONE || !resident(c.child_page));
}

/// The first reason in the order in which `judge_cluster` asks.
fn why_left_out(c: GpuClusterHeader, instance: u32) -> u32 {
    let room = cluster_room(instance, c, false);
    let box = world_box(instances[instance].world, view.camera_pos, room.center, room.extent);
    if !in_frustum(box) { return WHY_OUTSIDE; }
    if is_covered(c, instance) { return WHY_HIDDEN; }
    if shows_its_back(c, instance, room) { return WHY_AWAY; }
    if meets_no_pixel(project_box(box, view.view_proj)) { return WHY_SMALL; }
    return select(WHY_DRAWN, WHY_HIDDEN, is_behind(box));
}

/// Always the same ones of a scene, wherever they are in the lists.
fn stands_for_others(item: GpuWorkItem, thin: u32) -> bool {
    var h = (item.index * 64u + item.instance) * 0x9e3779b1u;
    h = (h ^ (h >> 15u)) * 0x85ebca77u;
    return (h >> 8u) % max(thin, 1u) == 0u;
}

@compute @workgroup_size(1)
fn cs_left_out_args() {
    atomicStore(&left_out_args.clusters.x, (min(atomicLoad(&counters[C_CLUSTERS]), CLUSTER_CAP) + 63u) / 64u);
    left_out_args.clusters.y = 1u;
    left_out_args.clusters.z = 1u;
}

@compute @workgroup_size(64)
fn cs_left_out(@builtin(global_invocation_id) id: vec3<u32>) {
    if id.x >= min(atomicLoad(&counters[C_CLUSTERS]), CLUSTER_CAP) { return; }
    let item = cluster_queue[id.x];
    // Nobody culled a new plant that isn't seen yet, and with this bit its number is none of a cluster.
    if (item.index & COMES) != 0u { return; }
    let c = headers[item.index];
    if !is_the_level(c, item.instance) { return; }
    let why = why_left_out(c, item.instance);
    atomicAdd(&counters[C_WHY_CLUSTERS + why], 1u);
    if why == WHY_DRAWN || !stands_for_others(item, atomicLoad(&counters[C_THIN])) { return; }
    let at = atomicAdd(&counters[C_VISIBLE], 1u);
    if at >= MOST_LEFT_OUT { return; }
    visible_clusters[at] = GpuVisibleCluster(item.instance, item.index);
    raster_list[at] = why;
}

/// The hardware draws nothing past the end of the list.
@compute @workgroup_size(1)
fn cs_left_out_draw() {
    left_out_args.draw = array<u32, 4>(MAX_TRIANGLES * 3u, min(atomicLoad(&counters[C_VISIBLE]), MOST_LEFT_OUT), 0u, 0u);
    var all = 0u;
    for (var why = WHY_OUTSIDE; why <= WHY_SMALL; why++) { all += atomicLoad(&counters[C_WHY_CLUSTERS + why]); }
    atomicStore(&counters[C_THIN], (all + MOST_LEFT_OUT - 1u) / MOST_LEFT_OUT);
}
