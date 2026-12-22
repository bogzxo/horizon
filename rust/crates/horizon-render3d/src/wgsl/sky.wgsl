// sky.wgsl: draws the sky and the sun behind everything, and lays the air over what is far away (plan section 7.5). Alpha
// is how much of what is there gets lost: all of it for the sky. Put it after common.wgsl, types.wgsl and the
// sky's light.wgsl.
@group(0) @binding(0) var<uniform> view: GpuView;
@group(0) @binding(1) var<uniform> environment: GpuEnvironment;
@group(0) @binding(2) var depth: texture_depth_2d;
@group(1) @binding(0) var<uniform> sky_light: SkyLight;
@group(1) @binding(1) var sky_view_map: texture_2d<f32>;
@group(1) @binding(2) var air_map: texture_3d<f32>;
@group(1) @binding(3) var linear: sampler;

/// The triangle lies where the air begins to show, so the depth test drops everything nearer.
@vertex
fn vs_sky(@builtin(vertex_index) index: u32) -> @builtin(position) vec4<f32> {
    let has_air = sky_light.mode == SKY_ATMOSPHERE && (view.flags & VIEW_ORTHO) == 0u;
    let z = select(0.0, min(view.near / AIR_FROM, 1.0), has_air);
    return vec4<f32>(f32(index & 1u) * 4.0 - 1.0, f32(index >> 1u) * 4.0 - 1.0, z, 1.0);
}

/// The sun's disc, darker towards its edge.
fn sun_disc(direction: vec3<f32>, to_sun: vec3<f32>, pixel: f32) -> vec3<f32> {
    let around = 1.0 - environment.sun_cos_radius;
    if around <= 0.0 || around > 0.1 { return vec3<f32>(0.0); }
    let radius = sqrt(2.0 * around);
    let off = length(direction - to_sun);
    let covered = clamp((radius - off) / max(pixel, 1.0e-6) + 0.5, 0.0, 1.0);
    let edge = sqrt(max(1.0 - off * off / (radius * radius), 0.0));
    return sky_light.sun / (6.2831853 * around) * covered * (0.4 + 0.6 * edge) / 0.8;
}

@fragment
fn fs_sky(@builtin(position) at: vec4<f32>) -> @location(0) vec4<f32> {
    let place = at.xy * view.viewport.zw;
    let ndc = place * vec2<f32>(2.0, -2.0) + vec2<f32>(-1.0, 1.0);
    let near = view.inv_view_proj * vec4<f32>(ndc, 1.0, 1.0);
    let along = -vec3<f32>(view.view_proj[0].z, view.view_proj[1].z, view.view_proj[2].z);
    let direction = normalize(select(near.xyz / near.w, along, (view.flags & VIEW_ORTHO) != 0u));
    let pixel = length(fwidth(direction)) * 0.7;
    let z = textureLoad(depth, vec2<u32>(at.xy), 0);
    if z > 0.0 {
        let there = view.inv_view_proj * vec4<f32>(ndc, z, 1.0);
        return air_before(air_map, linear, place, length(there.xyz / there.w));
    }
    let to_sun = -environment.sun_direction;
    let found = textureSampleLevel(sky_view_map, linear, sky_view_place(sky_light.altitude, direction, to_sun), 0.0);
    var light = found.rgb + found.a * sky_light.ground;
    if sky_light.mode == SKY_ATMOSPHERE && found.a == 0.0 { light += sun_disc(direction, to_sun, pixel); }
    return vec4<f32>(min(light, vec3<f32>(SKY_BRIGHTEST)), 1.0);
}
