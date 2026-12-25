// around.wgsl (glass): what a layer mirrors where the light probes know it: lux from the way it mirrors, and in alpha the
// share of the sky there. The same as `cs_light_probes` for opaque surfaces, but for one of every four pixels, as this light
// changes little from one to the next. Glass.wgsl brings it back to every pixel. Goes after common.wgsl, types.wgsl, the sky's
// light.wgsl and gi.wgsl.
@group(0) @binding(0) var<uniform> view: GpuView;
@group(0) @binding(1) var glass_depth: texture_depth_2d;
@group(0) @binding(2) var glass_data: texture_2d<u32>;
@group(0) @binding(3) var<uniform> sky_light: SkyLight;
@group(0) @binding(4) var glass_around: texture_storage_2d<rgba16float, write>;

@compute @workgroup_size(4, 4)
fn cs_glass_around(@builtin(workgroup_id) group: vec3<u32>, @builtin(local_invocation_id) local: vec3<u32>) {
    let corner = pixel_of(group, local * 2u);
    let size = textureDimensions(glass_depth);
    if any(corner >= size) { return; }
    // The upper left pixel, or the first of the others that has glass.
    var pixel = corner;
    var z = 0.0;
    for (var i = 0u; i < 4u && z <= 0.0; i++) {
        pixel = min(corner + vec2<u32>(i & 1u, i >> 1u), size - 1u);
        z = textureLoad(glass_depth, pixel, 0);
    }
    if z <= 0.0 { return; }
    let ndc = (vec2<f32>(pixel) + 0.5) * view.viewport.zw * vec2<f32>(2.0, -2.0) + vec2<f32>(-1.0, 1.0);
    let at = view.inv_view_proj * vec4<f32>(ndc, z, 1.0);
    let p = at.xyz / at.w;
    let along = vec3<f32>(view.view_proj[0].z, view.view_proj[1].z, view.view_proj[2].z);
    let to_eye = normalize(select(-p, along, (view.flags & VIEW_ORTHO) != 0u));
    let folded = unpack2x16snorm(textureLoad(glass_data, pixel, 0).x);
    var n = vec3<f32>(folded, 1.0 - abs(folded.x) - abs(folded.y));
    n -= vec3<f32>(select(vec2<f32>(-1.0), vec2<f32>(1.0), n.xy >= vec2<f32>(0.0)) * max(-n.z, 0.0), 0.0);
    n = normalize(n);
    let way = reflect(-to_eye, n);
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
    textureStore(glass_around, corner / 2u, vec4<f32>(min(light.rgb, vec3<f32>(60000.0)), light.a));
}
