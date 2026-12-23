// list.wgsl (glass): which clusters of the masked bin belong to instances with glass. Goes after common.wgsl.
@group(0) @binding(0) var<storage, read> counters: array<u32, 64>;
@group(0) @binding(1) var<storage, read_write> list_args: array<u32, 4>;    // of cs_glass_list
@group(0) @binding(2) var<storage, read_write> draw_args: array<atomic<u32>, 4>;
@group(0) @binding(3) var<storage, read> instances: array<GpuInstance>;
@group(0) @binding(4) var<storage, read> visible_clusters: array<GpuVisibleCluster>;
@group(0) @binding(5) var<storage, read> raster_list: array<u32>;
@group(0) @binding(6) var<storage, read_write> glass_list: array<u32>;

fn masked_count() -> u32 { return min(counters[C_RASTER + BIN_MASKED], VISIBLE_CAP); }

@compute @workgroup_size(1)
fn cs_glass_args() {
    list_args = array<u32, 4>((masked_count() + 63u) / 64u, 1u, 1u, 0u);
    atomicStore(&draw_args[0], MAX_TRIANGLES * 3u);
    atomicStore(&draw_args[1], 0u);
}

var<workgroup> found: atomic<u32>;
var<workgroup> first: u32;
@compute @workgroup_size(64)
fn cs_glass_list(@builtin(global_invocation_id) id: vec3<u32>, @builtin(local_invocation_index) local: u32) {
    var visible = NONE;
    if id.x < masked_count() {
        visible = raster_list[BIN_MASKED * VISIBLE_CAP + id.x];
        if (instances[visible_clusters[visible].instance].flags & INSTANCE_GLASS) == 0u { visible = NONE; }
    }
    var place = 0u;
    if visible != NONE { place = atomicAdd(&found, 1u); }
    workgroupBarrier();
    if local == 0u {
        let count = atomicLoad(&found);
        if count != 0u { first = atomicAdd(&draw_args[1], count); }
    }
    workgroupBarrier();
    if visible != NONE { glass_list[first + place] = visible; }
}
