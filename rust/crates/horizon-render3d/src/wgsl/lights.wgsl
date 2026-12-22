// lights.wgsl: cs_light_masks (plan section 7.1), which marks for each froxel the lights that may reach it. Put
// it after common.wgsl, types.wgsl and froxels.wgsl.
@group(0) @binding(0) var<uniform> froxel: GpuFroxelView;
@group(0) @binding(1) var<storage, read> lights: array<GpuLight>;
@group(0) @binding(2) var<storage, read_write> light_masks: array<u32>;   // 32 words (1024 lights) a froxel

/// A sphere, in view space, around all that a light reaches.
fn reach(light: GpuLight) -> vec4<f32> {
    var center = light.position;
    var radius = light.range;
    if light.kind == 1u {
        // The smallest sphere around the cone. Past 45 degrees it is the one around the cone's cap.
        let narrow = light.cos_outer > 0.7071;
        radius = light.range * select(sqrt(max(1.0 - light.cos_outer * light.cos_outer, 0.0)), 0.5 / light.cos_outer, narrow);
        center += light.direction * select(light.range * light.cos_outer, radius, narrow);
        if light.cos_outer <= 0.0 { center = light.position; radius = light.range; }
    }
    return vec4<f32>((froxel.view * vec4<f32>(center, 1.0)).xyz, radius);
}

@compute @workgroup_size(32)          // a workgroup is a froxel, an invocation one word of 32 lights
fn cs_light_masks(@builtin(workgroup_id) group: vec3<u32>, @builtin(local_invocation_index) word: u32) {
    let count = min(froxel.light_count, (word + 1u) * 32u);
    let index = group.x;
    let cell = vec3<u32>(index % froxel.dims.x, (index / froxel.dims.x) % froxel.dims.y, index / (froxel.dims.x * froxel.dims.y));
    if cell.z >= froxel.dims.z || word * 32u >= count { return; }     // nobody reads words past the last light
    let near = select(slice_z(cell.z), 0.0, cell.z == 0u);
    let far = select(slice_z(cell.z + 1u), 1.0e6, cell.z + 1u == froxel.dims.z);
    let lo = vec2<f32>(cell.xy) / vec2<f32>(froxel.dims.xy) * 2.0 - 1.0;
    let hi = vec2<f32>(cell.xy + 1u) / vec2<f32>(froxel.dims.xy) * 2.0 - 1.0;
    let at_near = froxel_extent(near);
    let at_far = froxel_extent(far);
    let box_lo = vec3<f32>(min(lo * at_near, lo * at_far), -far);
    let box_hi = vec3<f32>(max(hi * at_near, hi * at_far), -near);
    var mask = 0u;
    for (var i = word * 32u; i < count; i++) {
        let sphere = reach(lights[i]);
        let gap = sphere.xyz - clamp(sphere.xyz, box_lo, box_hi);
        // A little more than the light's reach, for the rounding here and in `froxel_of`.
        let radius = sphere.w + 1.0e-4 * (sphere.w + length(sphere.xyz));
        if dot(gap, gap) <= radius * radius { mask |= 1u << (i % 32u); }
    }
    light_masks[index * 32u + word] = mask;
}
