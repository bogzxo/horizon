// instances.wgsl: the first stage of the shadow pages' culling run, the instances of every group that touches a page
// to draw. One workgroup looks at one group. Goes after cull.wgsl and store.wgsl.
struct Pairing { count: u32 }
var<workgroup> pairing: Pairing;

@compute @workgroup_size(64)
fn cs_shadow_instances(@builtin(workgroup_id) group: vec3<u32>, @builtin(local_invocation_index) local: u32) {
    if local == 0u { pairing.count = min(atomicLoad(&state[S_GROUPS]), GROUP_CAP); }
    let count = workgroupUniformLoad(&pairing).count;
    let at = group.y * ROW + group.x;
    var instance = 0u;
    var place = DROP;
    if at < count {
        let pair = orders[O_GROUPS + at];
        instance = (pair & ((1u << GROUP_SHIFT) - 1u)) * GROUP + local;
        if instance < shadows.instance_count && (instances[instance].flags & (INSTANCE_VISIBLE | INSTANCE_NO_SHADOW)) == INSTANCE_VISIBLE {
            look_through(pair >> GROUP_SHIFT, instance);
            mover = select(0u, MOVER, moves[instance] != 0u);
            if judge_instance(instance) == SEEN { place = atomicAdd(&wanted[SEEN], 1u); }
        }
    }
    workgroupBarrier();
    if local == 0u { take_nodes(SEEN, params.src_count); }
    workgroupBarrier();
    if place != DROP { put_node(params.src_region, places[SEEN] + place, GpuWorkItem(instance, 0u)); }
}
