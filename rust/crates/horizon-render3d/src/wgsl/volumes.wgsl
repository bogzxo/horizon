// volumes.wgsl: where the light probes are, and from where on fixed lamps give their light through them. Positions are relative
// to the camera. Put it after common.wgsl. The module declares `probe_volumes: ProbeVolumes` beside it.
struct ProbeVolume {                  // 144 bytes
    to_grid: mat3x4<f32>,             // rows; a probe stands wherever all three numbers are whole
    to_world: mat3x4<f32>,            // and back
    counts: vec3<u32>, first: u32,    // probes along each axis, and the number of the first
    spacing: vec3<f32>, blend: f32,   // metres between two, and over which the volume fades at its edge
    share: f32, pad0: f32, pad1: f32, pad2: f32,   // 0 while its probes have no light yet
}
struct ProbeVolumes {                 // 176 + 16 * 144 bytes, uniform. The first one that has a point wins
    count: u32, columns: u32, rows: u32,             // tiles of `probe_light`, whose right half has as many for the lamps
    // 0 once all probes have light. Before that 1 for a view that sees what is guessed, and 2 for the faces of probes, which
    // take no light from guesses.
    guesses: u32,
    // Lux that stand for what surfaces send back wherever no volume is. Inside of them the probes know it.
    ambient: vec3<f32>,
    goes_on: f32,                                    // 1 for a frame that follows the one before it, see turns.wgsl
    // Metres from which on the probes give the light of fixed lamps, one over the metres until they give all of it, how much of
    // this is in use, and one over the strength of the light of all probes.
    far: vec4<f32>,
    given: array<vec4<u32>, 8>,                      // a bit for each light that the probes have as it is now
    volumes: array<ProbeVolume, 16>,
}

/// How much a volume counts at a point, from 0 outside to 1.
fn volume_share(v: ProbeVolume, p: vec3<f32>) -> f32 {
    let at = to_world(v.to_grid, p);
    let inside = min(at, vec3<f32>(v.counts) - 1.0 - at) * v.spacing;
    let edge = min(inside.x, min(inside.y, inside.z));
    if edge < 0.0 { return 0.0; }
    return v.share * clamp(edge / max(v.blend, 1.0e-3), 0.0, 1.0);
}

/// The part of the light of the given lamps that comes through the probes at this distance from the camera.
fn far_part(p: vec3<f32>) -> f32 {
    if probe_volumes.far.z <= 0.0 { return 0.0; }
    return smoothstep(0.0, 1.0, (length(p) - probe_volumes.far.x) * probe_volumes.far.y) * probe_volumes.far.z;
}
/// The same where not every place lies in a volume. This much less comes from the lamps themselves.
fn far_inside(p: vec3<f32>) -> f32 {
    let part = far_part(p);
    if part <= 0.0 { return 0.0; }
    var rest = 1.0;
    for (var i = 0u; i < probe_volumes.count && rest > 0.001; i++) {
        rest -= volume_share(probe_volumes.volumes[i], p) * rest;
    }
    return part * (1.0 - rest);
}
/// From here on the lamps are left out.
const ALL_FAR = 0.995;
