// direct_turns.wgsl: cs_direct_turns, the light of the sun and the lamps on every pixel, for pixels that take turns. Goes after
// lighting.wgsl, kept.wgsl and turns.wgsl of light. bits_turns.wgsl has said which pixels work.
//
// What is kept has no colour of the surface in it, or a texture would blur as the camera moves: lux as the surface gets them,
// and in alpha how bright the lights are in it as a mirror, as a part of what it mirrors of light from everywhere.
// `kept_light` in lighting.wgsl puts them together.
@group(0) @binding(16) var motion: texture_2d<u32>;
@group(0) @binding(20) var light_before: texture_2d<f32>;
@group(0) @binding(21) var light_now: texture_storage_2d<rgba16float, write>;
@group(0) @binding(22) var surface_now: texture_2d<u32>;

/// By how much the light of a pixel has to differ from what it was to count as changed.
const OTHER = 0.1;

fn is_other(now: vec4<f32>, before: vec4<f32>) -> bool {
    let a = vec2<f32>(dot(now.rgb, LUMA), now.a);
    let b = vec2<f32>(dot(before.rgb, LUMA), before.a);
    return any(abs(a - b) > max(a, b) * OTHER);
}

fn light_at(pixel: vec2<u32>) -> vec4<f32> {
    keeps_lux = true;
    lux_front = vec3<f32>(0.0);
    lux_behind = vec3<f32>(0.0);
    var p = point_at(pixel);
    if p.unlit { return vec4<f32>(0.0); }
    let diffuse = p.lit.diffuse;
    // Only the mirrored light is left in what `direct` gives, and the rest is in `lux_front` and `lux_behind`.
    p.lit.diffuse = vec3<f32>(0.0);
    let mirrored = direct(p, pixel, shadow_noise(pixel, 0u), seen_around(pixel, textureLoad(depth, pixel, 0)));
    var lux = lux_front;
    // Both sides of a leaf are one for the eye, each with its part in what it sees.
    if any(p.through > vec3<f32>(0.0)) { lux = (lux_front * diffuse + lux_behind * p.through) / max(diffuse + p.through, vec3<f32>(1.0e-5)); }
    let bright = dot(mirrored, LUMA) / max(dot(mirrors(p), LUMA), 1.0e-4);
    return min(vec4<f32>(lux, bright), vec4<f32>(BRIGHTEST));
}

@compute @workgroup_size(8, 8)       // 16 x 16 pixels
fn cs_direct_turns(@builtin(workgroup_id) group: vec3<u32>, @builtin(local_invocation_id) local: vec3<u32>, @builtin(local_invocation_index) index: u32) {
    let corner = group.xy * 16u;
    for (var i = 0u; i < 4u; i++) {
        let place = local.xy * 2u + vec2<u32>(i & 1u, i >> 1u);
        let pixel = corner + place;
        if any(vec2<f32>(pixel) >= view.viewport.xy) { continue; }
        let word = textureLoad(surface_now, pixel, 0).x;
        if word == 0u { textureStore(light_now, pixel, vec4<f32>(0.0)); continue; }
        let age = word >> 28u;
        if age == AGE_NEW { put_working(place, NOWHERE); continue; }
        let was = place_before(pixel, unpack2x16float(textureLoad(motion, pixel, 0).x));
        if age == AGE_KNOWN || was == NOWHERE { put_working(place, was); } else { _ = put_going_on(place, was); }
    }
    workgroupBarrier();
    if index == 0u { counts = vec2<u32>(atomicLoad(&working), atomicLoad(&going_on)); }
    let count = workgroupUniformLoad(&counts);
    for (var at = index; at < count.x; at += 64u) {
        let pixel = corner + place_of(at);
        let light = light_at(pixel);
        textureStore(light_now, pixel, light);
        if places_before[at] != NOWHERE {
            atomicAdd(&known, 1u);
            if is_other(light, textureLoad(light_before, pixel_before(places_before[at]), 0)) { atomicAdd(&changed, 1u); }
        }
    }
    workgroupBarrier();
    let works = atomicLoad(&changed) * 4u > atomicLoad(&known);
    for (var nth = index; nth < count.y; nth += 64u) {
        let at = 255u - nth;
        let pixel = corner + place_of(at);
        var light = vec4<f32>(0.0);
        if works { light = light_at(pixel); } else { light = textureLoad(light_before, pixel_before(places_before[at]), 0); }
        textureStore(light_now, pixel, light);
    }
}
