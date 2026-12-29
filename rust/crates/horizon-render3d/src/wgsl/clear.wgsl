// clear.wgsl: the light of the sun and the lamps on something that is mostly clear, a pane of glass or water. Goes after lighting.wgsl.
/// The light of the sun and the lamps. The bits that say which lamps reach a pixel are those of the opaque surface behind, so
/// glass and water read the shadow maps themselves, and only for light that would be seen: `least` is what may be left out. It reads each
/// map once. A filter takes 25 reads for each lamp and layer, for soft edges on something that is mostly clear.
fn pane_direct(p: Point, least: f32) -> vec3<f32> {
    return pane_with_sun(p, least, -1.0);
}
/// Water can supply the sun coverage already measured over its footprint.
fn pane_with_sun(p: Point, least: f32, visibility: f32) -> vec3<f32> {
    var sum = vec3<f32>(0.0);
    if any(sky_light.sun > vec3<f32>(0.0)) {
        let spread = sqrt(max(1.0 - environment.sun_cos_radius * environment.sun_cos_radius, 0.0));
        var light = answer_now(p.lit, -environment.sun_direction, spread) * sky_light.sun;
        if max(light.r, max(light.g, light.b)) > least {
            if (environment.flags & SUN_SHADOWS) != 0u {
                if visibility >= 0.0 {
                    light *= visibility;
                } else {
                    light *= select(0.0, 1.0, sun_lit_now(p.position, p.lit.normal, environment.sun_direction));
                }
            }
            sum += light * sun_past_clouds(p.position, -environment.sun_direction);
        }
    }
    // A froxel has 32 words, one bit for each light there can be.
    let words = min((froxel.light_count + 31u) / 32u, 32u);
    if words == 0u { return sum; }
    let clear = all(p.lit.diffuse <= vec3<f32>(0.0));
    let first = froxel_of(p.position) * 32u;
    for (var word = 0u; word < words; word++) {
        var bits = light_masks[first + word];
        while bits != 0u {
            let i = word * 32u + firstTrailingBit(bits);
            bits &= bits - 1u;
            let to_light = lights[i].position - p.position;
            if dot(p.lit.normal, to_light) <= 0.0 { continue; }
            let part = arriving(lights[i], to_light);
            if part <= 0.0 { continue; }
            let distance = max(length(to_light), 1.0e-6);
            let spread = min(lights[i].source_radius / distance, 1.0);
            // Clear glass shows a lamp only near the way it mirrors, and most lamps are far from it. This is more than the
            // facets there can ever send, twice over for what rounding does.
            if clear {
                let h = p.to_eye * distance + to_light;
                let n_h = dot(p.lit.normal, h);
                let a = min(p.lit.alpha + spread * 0.5, 1.0);
                let q = max(1.0 - n_h * n_h / dot(h, h) * (1.0 - a * a), a * a);
                let most = p.lit.boost.x * part * a * a / (2.0 * PI * p.lit.n_v * q * q);
                if max(lights[i].color.r, max(lights[i].color.g, lights[i].color.b)) * most <= least { continue; }
            }
            let light = answer_now(p.lit, to_light / distance, spread) * lights[i].color * part;
            if max(light.r, max(light.g, light.b)) <= least { continue; }
            sum += light * select(0.0, 1.0, local_lit(i, p.position, p.lit.normal));
        }
    }
    return sum;
}
