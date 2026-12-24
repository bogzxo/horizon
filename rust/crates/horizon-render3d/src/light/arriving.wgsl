// arriving.wgsl: what a lamp gives to a place, for every pass that lights something. Put it after types.wgsl.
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
