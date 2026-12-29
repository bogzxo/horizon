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

// The age table follows the tagged masks. Two successive draws without
// a winning pixel qualify a cluster. Usually expire after three absences
// even when a previously visible cell is removed from the world.
@compute @workgroup_size(64)
fn cs_grove_age(@builtin(global_invocation_id) id: vec3<u32>) {
    let slot = BRICK_RECORDS + id.x;
    let prior = slot + 4u * VISIBLE_CAP;
    let record = atomicLoad(&bins[slot]);
    let tag = record & 0xffff0000u;
    let old = atomicLoad(&bins[prior]);
    var age = 0u;
    if TRIAL_GROVE_COMPACT == 8u {
        // Low nibble counts actual losing draws. Only after eight of
        // them may a slot survive seven absent frames instead of three.
        let losses = old & 15u;
        if record == 0u {
            let limit = select(3u, 7u, losses >= 8u);
            if losses >= 2u && ((old >> 4u) & 7u) < limit { age = old + 16u; }
        } else if record == tag {
            age = tag | select(1u, min(losses + 1u, 8u), (old & 0xffff0000u) == tag);
        }
    } else if record == 0u {
        if (old & 3u) == 2u && (old & 12u) < 12u { age = old + 4u; }
    } else if record == tag {
        age = tag | select(1u, 2u, (old & 0xffff0000u) == tag);
    }
    atomicStore(&bins[prior], age);
}

const TRIAL_GROVE_COMPACT = 0u;
const TRIAL_WINNER_QUADS = 0u;

@compute @workgroup_size(8, 8)
fn cs_winners(@builtin(global_invocation_id) id: vec3<u32>) {
    if any(id.xy >= textureDimensions(ids)) { return; }
    let pixel = textureLoad(ids, id.xy, 0).xy;
    let index = pixel.x;
    if index == 0u || index > VISIBLE_CAP { return; }
    // A matching neighbour with a lower index takes care of this bit.
    // Following matches always ends within the quad. Brick records need
    // an exact brick match too, even for pixels of the same cluster.
    var duplicate = false;
    if TRIAL_WINNER_QUADS != 0u {
        let left = textureLoad(ids, id.xy - vec2<u32>(id.x & 1u, 0u), 0).xy;
        let above = textureLoad(ids, id.xy - vec2<u32>(0u, id.y & 1u), 0).xy;
        let x = (id.x & 1u) != 0u && left.x == index;
        let y = (id.y & 1u) != 0u && above.x == index;
        duplicate = x || y;
        if duplicate && (arrayLength(&bins) <= BRICK_RECORDS ||
            (x && left.y / 6u == pixel.y / 6u) || (y && above.y / 6u == pixel.y / 6u)) { return; }
    }
    let item = submitted[index - 1u];
    if arrayLength(&bins) > BRICK_RECORDS && (clusters[item.cluster].layout_bits & CLUSTER_BRICKS) != 0u {
        let key = brick_key(item, objects[item.instance]);
        atomicOr(&bins[key.x], 1u << (pixel.y / 6u));
    }
    if duplicate { return; }
    let bit = winner_bit(item.instance, item.cluster);
    atomicOr(&bins[3u * VISIBLE_CAP + (bit >> 5u)], 1u << (bit & 31u));
}
