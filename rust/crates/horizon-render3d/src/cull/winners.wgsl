// Submitted cluster slots change every frame. Remember the instance
// and mesh cluster instead. A missed bit only delays work to pass two.
@group(0) @binding(0) var ids: texture_2d<u32>;
@group(0) @binding(1) var first_depth: texture_depth_2d;
@group(0) @binding(2) var<uniform> camera: GpuView;
@group(0) @binding(3) var<storage, read_write> previous: array<f32>;
const TRIAL_BRICK_GUARD = 0u;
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
// a winning pixel qualify a cluster. Expire history after three absences
// even when a previously visible cell is removed from the world.
@compute @workgroup_size(64)
fn cs_grove_age(@builtin(global_invocation_id) id: vec3<u32>) {
    let slot = BRICK_RECORDS + id.x;
    let prior = slot + 4u * VISIBLE_CAP;
    let record = atomicLoad(&bins[slot]);
    let tag = record & 0xffff0000u;
    let old = atomicLoad(&bins[prior]);
    var age = 0u;
    if record == 0u {
        if TRIAL_BRICK_GUARD != 0u && (camera.flags & VIEW_BRICK_PACK) != 0u {
            // A skipped cluster has no submission this frame. Remember
            // its tag at most until all sixteen bricks have had a turn.
            if old != 0u && (old & 60u) < 60u { age = old + 4u; }
        } else if (old & 3u) == 2u && (old & 12u) < 12u { age = old + 4u; }
    } else if record == tag {
        age = tag | select(1u, 2u, (old & 0xffff0000u) == tag);
    }
    atomicStore(&bins[prior], age);
}

// Forward-project the last complete frame, including solid occluders.
// For reverse-Z perspective the w row is the unit forward vector.
// Remove the old jitter from the two scaled orthogonal camera axes.
@compute @workgroup_size(8, 8)
fn cs_exposed(@builtin(global_invocation_id) id: vec3<u32>) {
    let size = textureDimensions(first_depth);
    if any(id.xy >= size) || (camera.flags & (VIEW_GROVE_TWO | VIEW_GROVE_FOUR)) == 0u
        || (camera.flags & (VIEW_ORTHO | VIEW_BRICK_PACK)) != VIEW_BRICK_PACK { return; }
    let z = previous[id.y * size.x + id.x];
    if z <= 0.0 { return; }
    let m = transpose(camera.prev_view_proj);
    let forward = m[3].xyz;
    let right = m[0].xyz - forward * camera.jitter.z;
    let up = m[1].xyz - forward * camera.jitter.w;
    let ndc = ((vec2<f32>(id.xy) + 0.5) * camera.viewport.zw - 0.5) * vec2<f32>(2.0, -2.0) - camera.jitter.zw;
    let ray = forward + right * (ndc.x / dot(right, right)) + up * (ndc.y / dot(up, up));
    let delta = camera.prev_camera_pos - camera.camera_pos;
    let clip = camera.view_proj * vec4<f32>(ray * (camera.near / z) + delta, 1.0);
    if clip.w <= camera.near { return; }
    let target_px = (clip.xy / clip.w * vec2<f32>(0.5, -0.5) + 0.5) * camera.viewport.xy;
    if any(target_px < vec2<f32>(0.0)) || any(target_px >= camera.viewport.xy) { return; }
    let at = vec2<u32>(target_px);
    let now = textureLoad(first_depth, at, 0);
    if now == 0.0 || now * clip.w < clip.z * 0.98 {
        let tile = at / 8u;
        let row = exposure_row(arrayLength(&bins), size, camera.flags, tile.y);
        atomicOr(&bins[row + tile.x / 32u], 1u << (tile.x & 31u));
    }
}

const TRIAL_WINNER_QUADS = 0u;

@compute @workgroup_size(8, 8)
fn cs_winners(@builtin(global_invocation_id) id: vec3<u32>) {
    if any(id.xy >= textureDimensions(ids)) { return; }
    if TRIAL_BRICK_GUARD != 0u && (camera.flags & VIEW_BRICK_PACK) != 0u {
        previous[id.y * textureDimensions(ids).x + id.x] = textureLoad(first_depth, id.xy, 0);
    }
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
