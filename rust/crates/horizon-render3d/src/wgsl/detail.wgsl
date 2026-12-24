// detail.wgsl: how large an error may be on the screen. Goes before cull.wgsl, which picks the levels of detail, and before
// brick.wgsl, which mixes two of them. Both have a `view` and `instances`.

/// A level of bricks takes over bit by bit while its error grows from the allowed one to this much more. Whole levels
/// change at once, and from one frame to the next that shows. Views that don't fade have 0, and so have shadow pages.
fn fade() -> f32 { return max(view.detail.y - 1.0, 0.0); }

/// What an instance's errors are multiplied by: its scale and the view's, over how much coarser than others it may be.
/// The shadow pages leave that out, because they are drawn once for every camera.
fn error_scale(instance: u32) -> f32 {
    let bits = instances[instance].flags >> INSTANCE_COARSER_SHIFT;
    let coarser = select(1.0, f32((8u + (bits & 7u)) << (bits >> 3u)) / 8.0, view.detail.y != 0.0);
    return instances[instance].max_scale * view.lod_scale / coarser;
}

/// One over the distance from which on the error of an instance grows, 0 for never.
fn falloff(instance: u32) -> f32 {
    let leaves = (instances[instance].flags & INSTANCE_LEAVES) != 0u && (view.flags & VIEW_COARSER_LEAVES) == 0u;
    return select(view.detail.x, 0.0, leaves);
}

/// By how much the wind can carry the vertices of an instance off, in the space of its mesh. `bits` are those of the mesh
/// or of one of its clusters.
fn sway_room(instance: u32, bits: u32) -> f32 {
    if (instances[instance].flags & INSTANCE_SWAYS) == 0u || (bits & CLUSTER_SWAYS) == 0u { return 0.0; }
    return exp2(f32((bits >> ROOM_SHIFT) & 31u) - 16.0) * 1.001 * max(view.detail.z, view.detail.w);
}

/// Where the triangles of something may be: its box in the space of the mesh, with room for the wind. A pose can carry them
/// anywhere, so everything an instance with one has is judged by the box of the whole.
struct Room { center: vec3<f32>, extent: vec3<f32> }
fn room_of(instance: u32, center: vec3<f32>, extent: vec3<f32>, bits: u32) -> Room {
    let pose = instances[instance].pose;
    if pose != 0u { return Room(instances[pose].world[0].xyz, instances[pose].world[1].xyz); }
    return Room(center, extent + sway_room(instance, bits));
}
/// The sphere whose distance tells how fine a group has to be. With a pose it is the one round the whole for all of them,
/// which then agree without knowing where their bones are.
fn sphere_of(instance: u32, sphere: vec4<f32>) -> vec4<f32> {
    let pose = instances[instance].pose;
    if pose != 0u { return instances[pose].world[0]; }
    return sphere;
}
/// The most by which the bones stretch an error.
fn stretch_of(instance: u32) -> f32 {
    let pose = instances[instance].pose;
    if pose != 0u { return instances[pose].world[1].w; }
    return 1.0;
}
