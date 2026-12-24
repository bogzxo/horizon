// froxels.wgsl: the grid of the light masks (plan section 7.1), for the pass that fills them and for everything
// that reads them. The module declares `froxel: GpuFroxelView` beside it.
//
// `tan_half` is half the size of the image one metre away. For an orthographic view it is negative, and is half
// the size of the image at every distance. The image is taken one pixel larger each way, because the jitter
// moves it. The last slice has no end.

/// Metres from which on a pixel leaves the lamps out, or 0. `lamps_far` in trial.rs.
const TRIAL_LAMPS_FAR = 0.0;
fn without_lamps(position: vec3<f32>) -> bool {
    return TRIAL_LAMPS_FAR > 0.0 && dot(position, position) > TRIAL_LAMPS_FAR * TRIAL_LAMPS_FAR;
}

/// Half the image's size at a distance.
fn froxel_extent(distance: f32) -> vec2<f32> {
    return select(froxel.tan_half * distance, -froxel.tan_half, froxel.tan_half.x < 0.0);
}
fn slice_z(slice: u32) -> f32 {
    return froxel.z_near * pow(froxel.z_far / froxel.z_near, f32(slice) / f32(froxel.dims.z));
}
/// The froxel of a camera-relative position. Its 32 words of lights start at 32 times this number.
fn froxel_of(position: vec3<f32>) -> u32 {
    let p = (froxel.view * vec4<f32>(position, 1.0)).xyz;
    let distance = max(-p.z, froxel.z_near);
    let across = vec2<i32>(floor((p.xy / froxel_extent(distance) * 0.5 + 0.5) * vec2<f32>(froxel.dims.xy)));
    let at = vec2<u32>(clamp(across, vec2<i32>(0), vec2<i32>(froxel.dims.xy) - 1));
    let slice = log(distance / froxel.z_near) / log(froxel.z_far / froxel.z_near) * f32(froxel.dims.z);
    return (min(u32(slice), froxel.dims.z - 1u) * froxel.dims.y + at.y) * froxel.dims.x + at.x;
}

/// The part of a light's candela that arrives as lux: the inverse square, a window that ends it at the light's range,
/// and the cone of a spot.
fn arriving(light: GpuLight, to_light: vec3<f32>) -> f32 {
    let d2 = dot(to_light, to_light);
    let share = d2 / (light.range * light.range);
    let window = max(1.0 - share * share, 0.0);
    var part = window * window / max(d2, light.source_radius * light.source_radius);
    if light.kind == 1u {
        let c = dot(light.direction, -to_light) * inverseSqrt(max(d2, 1.0e-12));
        let cone = clamp((c - light.cos_outer) / max(light.cos_inner - light.cos_outer, 1.0e-4), 0.0, 1.0);
        part *= cone * cone;
    }
    return part;
}
