// Submitted cluster slots change every frame. Remember the instance
// and mesh cluster instead. A missed bit only delays work to pass two.
@group(0) @binding(0) var ids: texture_2d<u32>;
@group(1) @binding(0) var<storage, read> submitted: array<GpuVisibleCluster>;
@group(1) @binding(1) var<storage, read_write> bins: array<atomic<u32>>;

@group(1) @binding(2) var<storage, read> objects: array<GpuInstance>;
@group(1) @binding(3) var<storage, read> counts: array<u32, 64>;
@group(1) @binding(4) var<storage, read> clusters: array<GpuClusterHeader>;

// Clear precedes this dispatch. Keep one tag per slot. On a collision
// an unmatched cluster draws fully, and both sets of winners are kept.
@compute @workgroup_size(64)
fn cs_known(@builtin(global_invocation_id) id: vec3<u32>) {
    if id.x >= min(counts[C_VISIBLE], VISIBLE_CAP) { return; }
    let item = submitted[id.x];
    if (clusters[item.cluster].layout_bits & CLUSTER_BRICKS) == 0u { return; }
    let model = objects[item.instance];
    if (model.user & 12288u) == 0u { return; }
    let key = brick_key(item, model);
    atomicMax(&bins[key.x], key.y);
}

@compute @workgroup_size(8, 8)
fn cs_winners(@builtin(global_invocation_id) id: vec3<u32>) {
    if any(id.xy >= textureDimensions(ids)) { return; }
    let pixel = textureLoad(ids, id.xy, 0).xy;
    let index = pixel.x;
    if index == 0u || index > VISIBLE_CAP { return; }
    let item = submitted[index - 1u];
    if arrayLength(&bins) > BRICK_RECORDS && (clusters[item.cluster].layout_bits & CLUSTER_BRICKS) != 0u {
        let key = brick_key(item, objects[item.instance]);
        atomicOr(&bins[key.x], 1u << (pixel.y / 6u));
    }
    let bit = winner_bit(item.instance, item.cluster);
    atomicOr(&bins[3u * VISIBLE_CAP + (bit >> 5u)], 1u << (bit & 31u));
}
