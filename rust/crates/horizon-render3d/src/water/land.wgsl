// land.wgsl: terrain reflected by water outside the depth image, and shelter from the wind.
// The nearest sun grid has two extra planes, the unswept surface and the canopy above it.
const TRIAL_AEROSOL = 1.0;
const TRIAL_WATER_LAND = 1.0;
const TRIAL_OPEN_WATER = 0u;

fn open_water() -> bool {
    return TRIAL_OPEN_WATER != 0u && (view.flags & VIEW_LANDSCAPE_SKY) != 0u;
}
fn water_in_air() -> bool {
    return TRIAL_OPEN_WATER == 1u && (view.flags & VIEW_STREAMED_AIR) != 0u && textureDimensions(water_air).x > 1u;
}
const TRIAL_WATER_WIND = 1.0;
const TRIAL_WATER_DEPTH = 1.0;

fn lake_grid() -> u32 {
    if (view.flags & VIEW_LANDSCAPE_SKY) == 0u || TRIAL_DISTANT_SUN == 0.0 { return 0u; }
    return shadow_views[9].light;
}

fn lake_offset(base: u32, p: vec3<f32>) -> vec2<f32> {
    let centre = vec2<f32>(bitcast<f32>(shadow_table[base]), bitcast<f32>(shadow_table[base + 1u]));
    return (view.camera_pos.xz - centre) + p.xz;
}

struct Bank { top: f32, slope: vec2<f32>, index: u32, fraction: vec2<f32> }

fn bank_at(base: u32, delta: vec2<f32>) -> Bank {
    let point = clamp(delta / 32.0 + 96.0, vec2<f32>(0.0), vec2<f32>(190.999));
    let cell = vec2<u32>(point);
    let at = base + shadow_table[base + 2u] + cell.y * 192u + cell.x;
    let h = vec4<f32>(bitcast<f32>(shadow_table[at]), bitcast<f32>(shadow_table[at + 1u]),
        bitcast<f32>(shadow_table[at + 192u]), bitcast<f32>(shadow_table[at + 193u]));
    if any(h < vec4<f32>(-9.0e5)) { return Bank(-1.0e6, vec2<f32>(0.0), 0u, vec2<f32>(0.0)); }
    let f = fract(point);
    let rows = mix(h.xz, h.yw, f.x);
    let slope = vec2<f32>(mix(h.y - h.x, h.w - h.z, f.y), rows.y - rows.x) / 32.0;
    return Bank(mix(rows.x, rows.y, f.y), slope, at + 192u * 192u, f);
}

fn bank_color(bank: Bank) -> vec4<f32> {
    let at = bank.index;
    let a = unpack4x8unorm(shadow_table[at]);
    let b = unpack4x8unorm(shadow_table[at + 1u]);
    let c = unpack4x8unorm(shadow_table[at + 192u]);
    let d = unpack4x8unorm(shadow_table[at + 193u]);
    return mix(mix(a, b, bank.fraction.x), mix(c, d, bank.fraction.x), bank.fraction.y);
}

// Use the screen trace for detail. Where it runs out, keep the skyline in
// world space. A wide ray grazes a crest before it loses the land entirely.
/// The light of the land, and in `a` the share of the sky that is left beside it.
fn reflected_land(p: vec3<f32>, way: vec3<f32>, spread: f32) -> vec4<f32> {
    let sky = vec4<f32>(0.0, 0.0, 0.0, 1.0);
    let base = lake_grid();
    if base == 0u { return sky; }
    let origin = lake_offset(base, p);
    var best = 0.0;
    var bank: Bank;
    var far = 0.0;
    var t = 12.0;
    for (var i = 0u; i < 16u; i++) {
        let delta = origin + way.xz * t;
        let edge = max(abs(delta.x), abs(delta.y));
        if edge >= 3040.0 { break; }
        let sample_bank = bank_at(base, delta);
        let above = sample_bank.top - (view.camera_pos.y + p.y);
        let blur = 2.5 + t * (0.012 + min(0.06, spread));
        let cover = smoothstep(0.0, 3.0, above) * smoothstep(-blur, blur, above - way.y * t);
        let weight = cover * (1.0 - smoothstep(2688.0, 3040.0, edge));
        if weight > best {
            bank = sample_bank;
            best = weight;
            far = t;
            if best > 0.98 { break; }
        }
        t = t * 1.32 + 13.0;
    }
    if best == 0.0 { return sky; }
    let trees = bank_color(bank);
    let n = normalize(vec3<f32>(-bank.slope.x, 1.0, -bank.slope.y));
    let soil = mix(vec3<f32>(0.19, 0.17, 0.14), vec3<f32>(0.12, 0.17, 0.055), smoothstep(0.63, 0.90, n.y));
    let albedo = mix(soil, trees.rgb, trees.a);
    let delta = origin + way.xz * far;
    let sun = -environment.sun_direction;
    let hit = vec3<f32>(p.x + way.x * far, bank.top - view.camera_pos.y, p.z + way.z * far);
    let lit = max(0.0, dot(n, sun)) * swept_sun(base, delta, bank.top, 0u) * sun_past_clouds(hit, sun);
    let diffuse = sky_irradiance(sky_light, n) * environment.gi_intensity + environment.ambient * PI;
    let land = albedo * (sky_light.sun * lit + diffuse) * ((1.0 - 0.35 * trees.a) / PI);
    // Approximate the short path in the valley with the same mean RGB
    // extinction per kilometre as atmosphere.wgsl. The water pass already
    // adds the local fog between the eye and the water, once.
    let km = max(0.0, (view.camera_pos.y + p.y + bank.top) * 0.0005);
    let loss = 0.017487 * exp(-km / 8.0) + 0.055933 * TRIAL_AEROSOL * exp(-km / 1.2);
    // The surface pass accounts for the eye leg when it samples the aerial volume.
    let path = select(length(p) + far, far, water_in_air());
    let through = exp(-loss * 0.001 * path) * (1.0 - fog_between(p, hit));
    let sky_share = select(0.0, 0.35 * smoothstep(48.0, 320.0, far) * smoothstep(0.0, 0.08, spread), open_water());
    return mix(sky, vec4<f32>(land, 0.0), best * through * (1.0 - sky_share));
}

/// Metres that a cell of the two sizes of streaks is long, and the cells after which they begin anew. The same numbers are in mod.rs.
const STREAKS_LONG = vec2<f32>(61.0, 23.0);
const STREAKS_AROUND = 256.0;

// The short waves travel with the wind above the lake. A bank or trees
// upwind shelter a patch of water in proportion to the angle they hide.
fn lake_ripples(p: vec3<f32>) -> f32 {
    let base = lake_grid();
    if base == 0u || TRIAL_WATER_WIND == 0.0 { return 1.0; }
    let gust = gust_at(view.camera_pos.xz + p.xz, false, false);
    let direction = vec2<f32>(way_at(0u, gust.y, false)) / 1023.0;
    let delta = lake_offset(base, p);
    let y = view.camera_pos.y + p.y;
    let near_top = bank_at(base, delta - direction * 32.0).top;
    let far_top = bank_at(base, delta - direction * 96.0).top;
    let angle = max((near_top - y) / 32.0, (far_top - y) / 96.0);
    let edge = max(abs(delta.x), abs(delta.y));
    let lee = smoothstep(0.025, 0.22, angle) * (1.0 - smoothstep(2656.0, 2912.0, edge));
    let strength = clamp(f32(gust.x) * view.wind.about.y, 0.0, 1.9);
    // A gust darkens the water in streaks that lie along it and run before it, with calm water left between them.
    let place = view.camera_pos.xz + p.xz;
    let steady = vec2<f32>(way_at(0u, 0, false)) / 1023.0;
    let ahead = dot(place, steady);
    let aside = dot(place, vec2<f32>(-steady.y, steady.x));
    let streak = river_ring(vec2<f32>(ahead / STREAKS_LONG.x - waters.streaks.x, aside / 17.0), STREAKS_AROUND)
        + 0.55 * river_ring(vec2<f32>(ahead / STREAKS_LONG.y - waters.streaks.y, aside / 6.3) + 5.1, STREAKS_AROUND);
    return mix(0.35, 0.16 + 0.78 * strength * exp(0.8 * streak), smoothstep(0.0, 3.0, view.wind.about.z)) * (1.0 - 0.76 * lee);
}
