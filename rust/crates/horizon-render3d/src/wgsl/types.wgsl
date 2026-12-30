// types.wgsl: structs that several modules share and common.wgsl doesn't hold. Mirrors horizon-nanite/src/gpu.rs
// field for field. Put it after common.wgsl, and don't declare these structs again in a module.
struct GpuMaterial {                  // 128 bytes
    base_color: vec4<f32>,
    emissive: vec3<f32>, alpha_cutoff: f32,
    metallic: f32, roughness: f32, normal_scale: f32, occlusion: f32,
    clearcoat: f32, clearcoat_roughness: f32, uv_scale: vec2<f32>,
    base_color_map: u32, normal_map: u32, orm_map: u32, emissive_map: u32,
    shader_class: u32, flags: u32, opacity: f32, ior: f32,
    grid_major: u32, grid_minor: u32, grid_major_m: f32, grid_minor_m: f32,
    reserved: vec4<f32>,              // x: how much light comes through foliage, or how far glass is filled (glass.wgsl)
}
struct GpuLight {                     // 64 bytes
    position: vec3<f32>, range: f32,  // camera-relative
    color: vec3<f32>, kind: u32,      // linear, candela; 0 omni, 1 spot
    direction: vec3<f32>, cos_outer: f32,
    cos_inner: f32, source_radius: f32, shadow: u32, flags: u32,
}
struct GpuFroxelView {                // 96 bytes
    view: mat4x4<f32>,                // camera-relative world -> view, looking down -Z
    tan_half: vec2<f32>, z_near: f32, z_far: f32,
    dims: vec3<u32>, light_count: u32,
}
struct GpuShadowView {                // 96 bytes
    view_proj: mat4x4<f32>,           // relative to `origin` -> clip
    origin: vec3<f32>, texel_m: f32,  // camera-relative
    page_table_base: u32, pages_x: u32,
    kind: u32, light: u32,            // 0 sun clipmap level, 1 spot, 2 cube face
}
struct GpuEnvironment {               // 112 bytes, uniform
    sun_direction: vec3<f32>, sun_cos_radius: f32,   // the way the light travels
    sun_color: vec3<f32>, sky_intensity: f32,        // linear, lux
    ambient: vec3<f32>, gi_intensity: f32,
    fog_color: vec3<f32>, fog_density: f32,
    fog_height: f32, fog_falloff: f32, fog_anisotropy: f32, exposure_bias: f32,
    gi_mode: u32, tone_map: u32, flags: u32, probe_count: u32,
    stars: vec4<f32>,                 // how they are turned, zeros for none
}

/// Whether a response is one that lighting.wgsl lights in a draw of its own.
fn has_own_light(kind: u32) -> bool { return kind - CLASS_FABRIC < 3u; }
/// One direction in a surface with this normal, the same wherever the normal is the same (Duff et al. 2017).
fn grain_frame(n: vec3<f32>) -> vec3<f32> {
    let side = select(-1.0, 1.0, n.z >= 0.0);
    let a = -1.0 / (side + n.z);
    return vec3<f32>(1.0 + side * n.x * n.x * a, side * n.x * n.y * a, -side * n.x);
}
/// The unit vector of two octahedral numbers.
fn unfolded(p: vec2<f32>) -> vec3<f32> {
    var n = vec3<f32>(p, 1.0 - abs(p.x) - abs(p.y));
    n -= vec3<f32>(select(vec2<f32>(-1.0), vec2<f32>(1.0), n.xy >= vec2<f32>(0.0)) * max(-n.z, 0.0), 0.0);
    return normalize(n);
}
