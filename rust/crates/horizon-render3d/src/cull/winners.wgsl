// Submitted cluster slots change every frame. Remember the instance
// and mesh cluster instead. A missed bit only delays work to pass two.
@group(0) @binding(0) var ids: texture_2d<u32>;
@group(1) @binding(0) var<storage, read> submitted: array<GpuVisibleCluster>;
@group(1) @binding(1) var<storage, read_write> bins: array<atomic<u32>>;

@compute @workgroup_size(8, 8)
fn cs_winners(@builtin(global_invocation_id) id: vec3<u32>) {
    if any(id.xy >= textureDimensions(ids)) { return; }
    let index = textureLoad(ids, id.xy, 0).x;
    if index == 0u || index > VISIBLE_CAP { return; }
    let item = submitted[index - 1u];
    let bit = winner_bit(item.instance, item.cluster);
    atomicOr(&bins[3u * VISIBLE_CAP + (bit >> 5u)], 1u << (bit & 31u));
}
