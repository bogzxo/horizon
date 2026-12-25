// around.wgsl (water): what the light probes know of the way the calm surface mirrors, and of the light that falls on it, for one of
// 4 x 4 pixels. This light changes little from one to the next. In the first layer lux from the way it mirrors and the share of the
// sky there, in the second lux from above, and 1 where there is water. Goes after common.wgsl, types.wgsl, the sky's light.wgsl,
// gi.wgsl, the glass's tiles.wgsl and on_tiles.wgsl.
@group(0) @binding(0) var<uniform> view: GpuView;
@group(0) @binding(1) var water_depth: texture_depth_2d;
@group(0) @binding(2) var<uniform> sky_light: SkyLight;
@group(0) @binding(3) var water_around: texture_storage_2d_array<rgba16float, write>;
/// The first words of `Waters`: where the eye may be below the surface every pixel is part of it.
struct WatersHead { count: u32, below: u32, over: f32, pad: u32 }
@group(0) @binding(27) var<uniform> waters: WatersHead;

fn known(p: vec3<f32>, n: vec3<f32>, way: vec3<f32>) -> vec4<f32> {
    var light = vec4<f32>(0.0);
    var rest = 1.0;
    var outside = vec4<f32>(0.0);
    if probe_volumes.guesses != 0u { outside = light_outside(sky_irradiance(sky_light, way)); }
    for (var i = 0u; i < min(probe_volumes.count, 16u) && rest > 0.001; i++) {
        let share = volume_share(probe_volumes.volumes[i], p) * rest;
        if share <= 0.0 { continue; }
        light += volume_light(probe_volumes.volumes[i], p, n, n, n, way, outside) * share;
        rest -= share;
    }
    if rest > 0.001 { light += light_outside(sky_irradiance(sky_light, way)) * rest; }
    return vec4<f32>(min(light.rgb, vec3<f32>(60000.0)), light.a);
}

@compute @workgroup_size(2, 2)
fn cs_water_around(@builtin(workgroup_id) group: vec3<u32>, @builtin(local_invocation_id) local: vec3<u32>) {
    let corner = pixel_of(group, local * 4u);
    let size = textureDimensions(water_depth);
    if any(corner >= size) { return; }
    var pixel = corner;
    var z = 0.0;
    for (var i = 0u; i < 16u; i++) {
        if z > 0.0 { break; }
        pixel = min(corner + vec2<u32>(i & 3u, i >> 2u), size - 1u);
        z = textureLoad(water_depth, pixel, 0);
    }
    if z <= 0.0 {
        // Someone below the surface sees water without one. The light that comes into it above the eye is what counts there.
        if waters.below != 0u {
            let light = known(vec3<f32>(0.0, waters.over, 0.0), vec3<f32>(0.0, 1.0, 0.0), vec3<f32>(0.0, 1.0, 0.0));
            textureStore(water_around, corner / 4u, 1u, vec4<f32>(light.rgb, 1.0));
        }
        return;
    }
    let ndc = (vec2<f32>(pixel) + 0.5) * view.viewport.zw * vec2<f32>(2.0, -2.0) + vec2<f32>(-1.0, 1.0);
    let at = view.inv_view_proj * vec4<f32>(ndc, z, 1.0);
    let p = at.xyz / at.w;
    let along = vec3<f32>(view.view_proj[0].z, view.view_proj[1].z, view.view_proj[2].z);
    let to_eye = normalize(select(-p, along, (view.flags & VIEW_ORTHO) != 0u));
    let up = vec3<f32>(0.0, 1.0, 0.0);
    var way = reflect(-to_eye, up);
    way.y = abs(way.y);
    textureStore(water_around, corner / 4u, 0u, known(p, up, way));
    textureStore(water_around, corner / 4u, 1u, vec4<f32>(known(p, up, up).rgb, 1.0));
}
