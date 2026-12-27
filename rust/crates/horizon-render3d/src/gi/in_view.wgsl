// in_view.wgsl: marks the light probes that light what a view shows, so that those get their light before all others. Goes after
// common.wgsl, types.wgsl and volumes.wgsl.
@group(0) @binding(0) var<uniform> view: GpuView;
@group(0) @binding(1) var depth: texture_depth_2d;
@group(0) @binding(2) var<uniform> probe_volumes: ProbeVolumes;
@group(0) @binding(3) var<storage, read_write> marks: array<atomic<u32>>;   // a bit for each probe

/// Pixels between two that are looked at. A cell that lights fewer than so many can wait.
const APART = 6u;

@compute @workgroup_size(8, 8)
fn cs_probes_in_view(@builtin(global_invocation_id) id: vec3<u32>) {
    let pixel = id.xy * APART + APART / 2u;
    if any(vec2<f32>(pixel) >= view.viewport.xy) { return; }
    let z = textureLoad(depth, pixel, 0);
    if z <= 0.0 { return; }
    let ndc = (vec2<f32>(pixel) + 0.5) * view.viewport.zw * vec2<f32>(2.0, -2.0) + vec2<f32>(-1.0, 1.0);
    let at = view.inv_view_proj * vec4<f32>(ndc, z, 1.0);
    let p = at.xyz / at.w;
    for (var i = 0u; i < probe_volumes.count; i++) {
        let v = probe_volumes.volumes[i];
        let last = vec3<f32>(v.counts) - 1.0;
        // A little before the surface, or the probes behind a wall would be marked for its front.
        let before = p - normalize(p) * min(0.1 * max(v.spacing.x, max(v.spacing.y, v.spacing.z)), length(p));
        let grid = to_world(v.to_grid, before);
        if any(grid < vec3<f32>(0.0)) || any(grid > last) { continue; }
        let cell = vec3<u32>(clamp(floor(grid), vec3<f32>(0.0), last - 1.0));
        for (var k = 0u; k < 8u; k++) {
            let c = cell + (vec3<u32>(k, k >> 1u, k >> 2u) & vec3<u32>(1u));
            let index = v.first + c.x + v.counts.x * (c.y + v.counts.y * c.z);
            atomicOr(&marks[index >> 5u], 1u << (index & 31u));
        }
        return;
    }
}
