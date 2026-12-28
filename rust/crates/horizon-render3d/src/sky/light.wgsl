// light.wgsl (sky): what the sky gives to the passes that read it, for everyone who binds the maps of `SkyMaps`. It has no
// bindings: the maps are handed over.
struct SkyLight {                     // 192 bytes, uniform
    sun: vec3<f32>, mode: u32,        // lux that arrive at the camera across the sun's direction; SKY_*
    ground: vec3<f32>, altitude: f32, // light that leaves the ground below the horizon; km above it
    outer: vec3<f32>, landscape: u32,       // lux of the sun above the atmosphere
    sh: array<vec4<f32>, 9>,          // see sky_irradiance
}
const SKY_NONE = 0u; const SKY_ATMOSPHERE = 1u; const SKY_COLOR = 2u;
const SKY_BRIGHTEST = 60000.0;        // a little less than a half float holds
const EARTH = 6360.0;                 // km

/// Lux that arrive at a surface with normal `n` from the whole sky and the ground, without the sun.
fn sky_irradiance(light: SkyLight, n: vec3<f32>) -> vec3<f32> {
    let e = light.sh[0] + light.sh[1] * n.y + light.sh[2] * n.z + light.sh[3] * n.x
        + light.sh[4] * (n.x * n.y) + light.sh[5] * (n.y * n.z) + light.sh[6] * (3.0 * n.z * n.z - 1.0)
        + light.sh[7] * (n.x * n.z) + light.sh[8] * (n.x * n.x - n.y * n.y);
    return max(e.rgb, vec3<f32>(0.0));
}

/// Where the sky view has a direction. Its left edge is towards the sun and the right one away from it. The upper half ends at
/// the horizon and the lower one starts there, with most rows next to it.
fn sky_view_place(altitude: f32, direction: vec3<f32>, to_sun: vec3<f32>) -> vec2<f32> {
    let flat_sun = to_sun.xz / max(length(to_sun.xz), 1.0e-5);
    let flat_way = direction.xz / max(length(direction.xz), 1.0e-5);
    let u = sqrt(clamp(0.5 - 0.5 * dot(flat_sun, flat_way), 0.0, 1.0));
    let dip = asin(sqrt(altitude * (2.0 * EARTH + altitude)) / (EARTH + altitude));   // of the horizon, from level
    let above = asin(clamp(direction.y, -1.0, 1.0)) + dip;
    let v = select(1.0 - sqrt(clamp(above / (1.5707963 + dip), 0.0, 1.0)), sqrt(clamp(-above / (1.5707963 - dip), 0.0, 1.0)), above < 0.0);
    return vec2<f32>((u * 191.0 + 0.5) / 192.0, (v * 53.0 + select(0.5, 54.5, above < 0.0)) / 108.0);
}

/// The place of a direction in the sky map, and the way back. The middle is straight up, and the seam is below the horizon.
fn sky_map_place(d: vec3<f32>) -> vec2<f32> {
    let p = d.xz / (abs(d.x) + abs(d.y) + abs(d.z));
    let folded = (1.0 - abs(p.yx)) * select(vec2<f32>(-1.0), vec2<f32>(1.0), p >= vec2<f32>(0.0));
    return select(folded, p, d.y >= 0.0) * 0.5 + 0.5;
}
fn sky_map_way(place: vec2<f32>) -> vec3<f32> {
    let p = place * 2.0 - 1.0;
    var d = vec3<f32>(p.x, 1.0 - abs(p.x) - abs(p.y), p.y);
    let fold = max(-d.y, 0.0);
    d.x -= select(-fold, fold, d.x >= 0.0);
    d.z -= select(-fold, fold, d.z >= 0.0);
    return normalize(d);
}
/// The level of the sky map that is blurred as a surface of a roughness blurs its reflections.
fn sky_map_level(map: texture_2d<f32>, roughness: f32) -> f32 { return roughness * f32(textureNumLevels(map) - 1u); }

/// The aerial perspective of a point: light added on the way in rgb, and the share of its own light lost in alpha.
/// `place` is on the screen, from 0 to 1. There is none within `AIR_FROM` metres.
const AIR_FROM = 60.0;
const AIR_REACH = 32000.0;            // metres
fn air_before(map: texture_3d<f32>, linear: sampler, place: vec2<f32>, distance: f32) -> vec4<f32> {
    let fade = clamp((distance - AIR_FROM) / AIR_FROM, 0.0, 1.0);
    return textureSampleLevel(map, linear, vec3<f32>(place, sqrt(distance / AIR_REACH)), 0.0) * fade;
}
