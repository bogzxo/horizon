// wet.wgsl: surfaces that rain has fallen on, after Lagarde, "Water drop 3b". Takes the place of dry.wgsl once something is
// wet. Water in the pores keeps light in, so what soaks it up gets darker, and more so the darker it is. A film over it makes it
// smoother and covers the smallest bumps. Goes after shade.wgsl and cover.wgsl.
@group(0) @binding(7) var cover_map: texture_2d<f32>;

/// What is left of the roughness of a surface under a film of water. See trial.rs.
const TRIAL_WET_ROUGH = 0.4;
/// How wet a wall gets, for 1 on level ground.
const WALL = 0.3333333;
/// Metres that a wall looks out, or it would lie below its own top.
const OUT = 0.4;
/// Nothing gets smoother than this by a film of water alone.
const FILM = 0.08;
/// Leaves stay too rough for a ray of their own, which would sparkle on every one of them.
const LEAF_FILM = 0.42;

/// How much of it water gets into, 0 for metal. A material says so itself, or else its roughness has to.
fn soaks(material: GpuMaterial, roughness: f32) -> f32 {
    let told = material.flags >> 24u;
    return select(clamp((roughness - 0.5) / 0.4, 0.0, 1.0), f32(told - 1u) / 254.0, told != 0u);
}

/// How wet a surface is that faces this way, from 0 to 1.
fn wetness_at(place: vec3<f32>, faces: vec3<f32>) -> f32 {
    let caught = WALL * smoothstep(-0.3, 0.0, faces.y) + (1.0 - WALL) * smoothstep(0.0, 0.7, faces.y);
    let wet = view.weather.wetness * caught;
    if wet <= 0.0 { return 0.0; }
    // Of a wall only its top climbs, and what hangs over it covers all of it.
    let climbs = (abs(faces.x) + abs(faces.z)) / max(faces.y, 0.5) * smoothstep(0.2, 0.5, faces.y);
    return wet * open_to_sky(place + vec3<f32>(faces.x, 0.0, faces.z) * OUT, climbs);
}

fn weathered(kind: u32, dry: GBuffer, s: Surface, soaked: f32) -> GBuffer {
    let wet = wetness_at(s.position + view.camera_pos, s.normal);
    if wet <= 0.0 { return dry; }
    var g = dry;
    g.color = soaked_color(g.color, clamp(soaked, 0.0, 1.0) * (1.0 - g.metallic) * wet);
    let film = max(g.roughness * TRIAL_WET_ROUGH, select(FILM, LEAF_FILM, kind == FOLIAGE));
    g.roughness = mix(g.roughness, min(g.roughness, film), wet);
    if kind == CLEARCOAT { g.coat_roughness = mix(g.coat_roughness, min(g.coat_roughness, max(g.coat_roughness * 0.5, FILM)), wet); }
    g.normal = normalize(mix(g.normal, s.normal, 0.3 * wet));
    return g;
}
