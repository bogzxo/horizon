// around.wgsl (glass): what a layer mirrors where the light probes know it: lux from the way it mirrors, and in alpha the
// share of the sky there. The same as `cs_light_probes` for opaque surfaces. Goes after common.wgsl, types.wgsl, the sky's
// light.wgsl and gi.wgsl.
@group(0) @binding(0) var<uniform> view: GpuView;
@group(0) @binding(1) var glass_depth: texture_depth_2d;
@group(0) @binding(2) var glass_data: texture_2d<u32>;
@group(0) @binding(3) var<uniform> sky_light: SkyLight;
@group(0) @binding(4) var glass_around: texture_storage_2d<rgba16float, write>;

@compute @workgroup_size(8, 8)
fn cs_glass_around(@builtin(workgroup_id) group: vec3<u32>, @builtin(local_invocation_id) local: vec3<u32>) {
    let pixel = pixel_of(group, local);
    if any(pixel >= textureDimensions(glass_depth)) { return; }
    let z = textureLoad(glass_depth, pixel, 0);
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
    for (var i = 0u; i < probe_volumes.count && rest > 0.001; i++) {
        let share = volume_share(probe_volumes.volumes[i], p) * rest;
        if share <= 0.0 { continue; }
        light += volume_light(probe_volumes.volumes[i], p, n, way) * share;
        rest -= share;
    }
    if rest > 0.001 { light += vec4<f32>(sky_irradiance(sky_light, way), 1.0) * rest; }
    textureStore(glass_around, pixel, vec4<f32>(min(light.rgb, vec3<f32>(60000.0)), light.a));
}
