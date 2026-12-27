// volumes.wgsl: where the light probes are. Positions are relative to the camera. Put it after common.wgsl. The module declares `probe_volumes: ProbeVolumes` beside it.
struct ProbeVolume {                  // 144 bytes
    to_grid: mat3x4<f32>,             // rows; a probe stands wherever all three numbers are whole
    to_world: mat3x4<f32>,            // and back
    counts: vec3<u32>, first: u32,    // probes along each axis, and the number of the first
    spacing: vec3<f32>, blend: f32,   // metres between two, and over which the volume fades at its edge
    share: f32, pad0: f32, pad1: f32, pad2: f32,   // 0 while its probes have no light yet
}
/// A box in which the light of this frame isn't that of the frames before, see `Jumps` in grid.rs.
struct JumpBox { low: vec3<f32>, high: vec3<f32> }
struct ProbeVolumes {                 // 48 + 16 * 144 + 8 * 32 bytes, uniform. The first one that has a point wins
    count: u32, columns: u32, rows: u32,             // tiles of `probe_light`
    // 0 once all probes have light. Before that 1 for a view that sees what is guessed, and 2 for the faces of probes, which
    // take no light from guesses. Those have 3 later.
    guesses: u32,
    // Lux that stand for what surfaces send back wherever no volume is. Inside of them the probes know it.
    ambient: vec3<f32>,
    goes_on: f32,                                    // 1 for a frame that follows the one before it, 2 with the same camera, see turns.wgsl
    // The most lux that a place without light is thought to have, from what the probes around the camera found, and how much
    // that is known, from 0 to 1.
    most: f32, most_known: f32,
    jumps: u32,                                      // how many of `jump_boxes` there are
    tint: u32,                                       // the red and the blue share of the light that is only thought to be there, 0 for white
    volumes: array<ProbeVolume, 16>,
    jump_boxes: array<JumpBox, 8>,
}

/// How much a volume counts at a point, from 0 outside to 1.
fn volume_share(v: ProbeVolume, p: vec3<f32>) -> f32 {
    let at = to_world(v.to_grid, p);
    let inside = min(at, vec3<f32>(v.counts) - 1.0 - at) * v.spacing;
    let edge = min(inside.x, min(inside.y, inside.z));
    if edge < 0.0 { return 0.0; }
    return v.share * clamp(edge / max(v.blend, 1.0e-3), 0.0, 1.0);
}
