// instances.wgsl: the first stage of the shadow pages' culling run, every instance in every view with a page to
// draw. Goes after cull.wgsl and store.wgsl.
struct Pairing { views: u32 }
var<workgroup> pairing: Pairing;

@compute @workgroup_size(64)
fn cs_shadow_instances(@builtin(workgroup_id) group: vec3<u32>, @builtin(local_invocation_index) local: u32) {
    if local == 0u { pairing.views = atomicLoad(&state[S_BUSY]); }
    let count = workgroupUniformLoad(&pairing).views * shadows.instance_count;
    let at = number(group, local);
    var instance = 0u;
    var place = DROP;
    if at < count {
        instance = at % shadows.instance_count;
        if (instances[instance].flags & (INSTANCE_VISIBLE | INSTANCE_NO_SHADOW)) == INSTANCE_VISIBLE {
            look_through(orders[O_BUSY + at / shadows.instance_count]);
            if judge_instance(instance) == SEEN { place = atomicAdd(&wanted[SEEN], 1u); }
        }
    }
    workgroupBarrier();
    if local == 0u { take_nodes(SEEN, params.src_count); }
    workgroupBarrier();
    if place != DROP { put_node(params.src_region, places[SEEN] + place, GpuWorkItem(instance, 0u)); }
}
