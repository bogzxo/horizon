// wet.wgsl: surfaces that rain has fallen on, after Lagarde, "Water drop 3b". Takes the place of dry.wgsl once something is
// wet. Water in the pores keeps light in, so what soaks it up gets darker, and more so the darker it is. A film over it makes it
// smoother and covers the smallest bumps, and in puddles it covers all of them. Goes after shade.wgsl, cover.wgsl, drops.wgsl and
// puddles.wgsl.
@group(0) @binding(7) var cover_map: texture_2d<f32>;

/// The constants with TRIAL in their names are switches, see trial.rs.
/// What is left of the roughness of a surface under a film of water.
const TRIAL_WET_ROUGH = 0.4;
/// How wet a wall gets, for 1 on level ground.
const WALL = 0.3333333;
/// Metres that a wall looks out, or it would lie below its own top.
const OUT = 0.4;
/// Nothing gets smoother than this by a film of water alone.
const TRIAL_WET_FILM = 0.08;
/// How far the film fills the bumps of a surface. With much less, wet stone glitters in single pixels.
const FILLS = 0.55;
/// How much of the normal variance below a pixel goes into the roughness of the wetness layer, against specular aliasing.
const FILM_BUMPS = 0.1;
/// Leaves stay too rough for a ray of their own, which would sparkle on every one of them.
const TRIAL_WET_LEAF = 0.42;
/// The drops on them are smooth, and only shown where each is some pixels wide.
const BEAD_ROUGH = 0.08;

/// How much of it water gets into, 0 for metal. A material says so itself, or else its roughness has to.
fn soaks(material: GpuMaterial, roughness: f32) -> f32 {
    let told = material.flags >> 24u;
    return select(clamp((roughness - 0.5) / 0.4, 0.0, 1.0), f32(told - 1u) / 254.0, told != 0u);
}

/// How much of it is still as dry as it was inside, from 0 to 1, see `GpuMaterial::keeping_dry`.
fn dry_inside(material: GpuMaterial) -> f32 { return f32((material.flags >> 18u) & 63u) / 63.0; }

/// How wet a surface is that faces this way, from 0 to 1, and how much of the sky is above it.
struct Rained { wet: f32, open: f32 }
fn rained_at(place: vec3<f32>, faces: vec3<f32>) -> Rained {
    let caught = WALL * smoothstep(-0.3, 0.0, faces.y) + (1.0 - WALL) * smoothstep(0.0, 0.7, faces.y);
    if caught <= 0.0 { return Rained(0.0, 0.0); }
    // Of a wall only its top climbs, and what hangs over it covers all of it.
    let climbs = (abs(faces.x) + abs(faces.z)) / max(faces.y, 0.5) * smoothstep(0.2, 0.5, faces.y);
    let open = open_to_sky(place + vec3<f32>(faces.x, 0.0, faces.z) * OUT, climbs);
    return Rained(view.weather.wetness * caught * open, open);
}

/// Metres between drops that lie on a leaf or on paint, more or less, and how many there are. From 1 on every place has one while
/// it is all wet.
const TRIAL_DROP_SIZE = 0.011;
const TRIAL_DROP_MANY = 1.2;
/// Pixels of how many metres begin and stop to show them.
const BEADS_SEEN = vec2<f32>(0.0011, 0.0026);
/// A drop here, by how far it covers the place and how it leans the surface along the tangent and the bitangent.
struct Bead { covers: f32, lean: vec2<f32> }
/// Drops keep their places on the picture of the surface, so they go with a leaf in the wind. Each has a square for itself.
fn bead_at(s: Surface, wet: f32) -> Bead {
    let wide = max(length(s.position_dx), length(s.position_dy));
    let shown = 1.0 - smoothstep(BEADS_SEEN.x, BEADS_SEEN.y, wide);
    let turned = abs(s.uv_dx.x * s.uv_dy.y - s.uv_dx.y * s.uv_dy.x);
    if shown <= 0.0 || turned <= 1.0e-14 { return Bead(0.0, vec2<f32>(0.0)); }
    // Metres for a step of 1 in the picture, which the triangle says. Powers of two, so that all of a leaf has the same squares.
    let metres = sqrt(length(cross(s.position_dx, s.position_dy)) / turned);
    let squares = exp2(round(log2(max(metres / TRIAL_DROP_SIZE, 1.0e-3))));
    let at = s.uv * squares;
    let cell = vec2<i32>(floor(at));
    let own = drop_number(u32(cell.x) + drop_number(u32(cell.y)));
    // The more water there is, the more of them there are and the larger they get.
    let left = wet * TRIAL_DROP_MANY - f32(own >> 24u) / 255.0;
    if left <= 0.0 { return Bead(0.0, vec2<f32>(0.0)); }
    let size = mix(0.12, 0.32, f32((own >> 16u) & 255u) / 255.0) * sqrt(min(left * 2.0, 1.0));
    let place = 0.5 + (vec2<f32>(f32(own & 255u), f32((own >> 8u) & 255u)) / 255.0 - 0.5) * (1.0 - 2.0 * size);
    // Smaller v is up, as for the bitangent.
    let away = (at - floor(at) - place) * vec2<f32>(1.0, -1.0) / size;
    let far = length(away);
    let edge = wide * squares / (metres * size);
    return Bead(shown * (1.0 - smoothstep(1.0 - edge, 1.0 + edge, far)), away * min(1.0 / max(far, 1.0e-4), 1.0));
}

fn weathered(kind: u32, dry: GBuffer, s: Surface, soaked: f32, bumps: f32, inside: f32) -> GBuffer {
    if inside >= 1.0 { return dry; }
    let place = s.position + view.camera_pos;
    let rained = rained_at(place, s.normal);
    if rained.open <= 0.0 { return dry; }
    // Leaves and paint are too smooth for water to stay on them.
    var water = 0.0;
    if kind != FOLIAGE && kind != CLEARCOAT { water = puddle_at(place, s.normal, rained.open, 1.0 - dry.occlusion); }
    // Under a puddle everything is wet, also when all around it has dried.
    water *= 1.0 - inside;
    let wet = max(rained.wet * (1.0 - inside), water);
    if wet <= 0.0 { return dry; }
    var g = dry;
    g.color = soaked_color(g.color, clamp(soaked, 0.0, 1.0) * (1.0 - g.metallic) * wet);
    let smooth_film = max(g.roughness * TRIAL_WET_ROUGH, select(TRIAL_WET_FILM, TRIAL_WET_LEAF, kind == FOLIAGE));
    let film = min(sqrt(sqrt(pow(smooth_film, 4.0) + 2.0 * FILM_BUMPS * bumps)), 1.0);
    // On a slope porous materials absorb rain and shed the rest. A
    // continuous glossy layer can still form on level ground or a coating.
    let drains = (1.0 - smoothstep(0.91,0.994,s.normal.y)) * (1.0 - g.metallic);
    let porous = select(saturate(soaked) * drains,0.0,kind == CLEARCOAT || kind == FOLIAGE);
    let film_wet = wet * (1.0 - porous);
    g.roughness = mix(g.roughness, min(g.roughness, film), film_wet);
    if kind == CLEARCOAT { g.coat_roughness = mix(g.coat_roughness, min(g.coat_roughness, max(g.coat_roughness * 0.5, TRIAL_WET_FILM)), wet); }
    g.normal = normalize(mix(g.normal, s.normal, FILLS * film_wet));
    if kind == FOLIAGE || kind == CLEARCOAT {
        let bead = bead_at(s, rained.wet);
        if bead.covers > 0.0 {
            g.normal = normalize(mix(g.normal, normalize(s.normal + s.tangent * bead.lean.x + s.bitangent * bead.lean.y), bead.covers));
            g.roughness = mix(g.roughness, BEAD_ROUGH, bead.covers);
        }
    }
    if water <= 0.0 { return g; }
    // Standing water is level, whatever lies under it, and mirrors what is above.
    // Seen at a low angle a pixel is long and narrow, and rings still show across it.
    let wide = sqrt(length(s.position_dx) * length(s.position_dy));
    let rings = rings_at(place.xz, view.weather.rain * rained.open, wide);
    g.normal = normalize(mix(g.normal, normalize(vec3<f32>(-rings.x, 1.0, -rings.y)), water));
    let rough = min(sqrt(sqrt(pow(TRIAL_PUDDLE_ROUGH, 4.0) + 2.0 * rings.z)), 1.0);
    g.roughness = mix(g.roughness, rough, water);
    g.metallic *= 1.0 - water;
    // Some of the light stays in the water on its way down and up.
    g.color *= 1.0 - TRIAL_PUDDLE_DARK * water;
    g.occlusion = mix(g.occlusion, 1.0, water);
    return g;
}
