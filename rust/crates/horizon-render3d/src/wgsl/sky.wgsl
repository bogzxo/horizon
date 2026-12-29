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

const SUN_IS_MOON = 8u;
/// Candela a square metre. The real moon has 3,000, which an eye that is used to the night sees as a white spot.
const MOON_BRIGHTNESS = 9.0;
/// The dark plains of the moon: place on the disc, how wide and how dark.
const MARIA = array<vec4<f32>, 7>(
    vec4<f32>(-0.28, 0.45, 0.30, 0.42), vec4<f32>(0.22, 0.38, 0.19, 0.45), vec4<f32>(0.38, 0.12, 0.23, 0.48), vec4<f32>(0.70, 0.28, 0.12, 0.45),
    vec4<f32>(-0.62, 0.08, 0.34, 0.36), vec4<f32>(-0.24, -0.34, 0.24, 0.32), vec4<f32>(-0.55, -0.42, 0.13, 0.36),
);

/// The moon's disc, always full. It has no darker edge.
fn moon_disc(direction: vec3<f32>, to_moon: vec3<f32>, pixel: f32) -> vec3<f32> {
    let radius = sqrt(2.0 * (1.0 - environment.sun_cos_radius));
    let off = direction - to_moon;
    let covered = clamp((radius - length(off)) / max(pixel, 1.0e-6) + 0.5, 0.0, 1.0);
    if covered <= 0.0 { return vec3<f32>(0.0); }
    let right = normalize(cross(to_moon, vec3<f32>(0.0, 1.0, 1.0e-3)));
    let at = vec2<f32>(dot(off, right), dot(off, cross(right, to_moon))) / radius;
    var bright = 1.0;
    for (var i = 0u; i < 7u; i++) {
        let plain = MARIA[i];
        let away = (at - plain.xy) / plain.z;
        bright *= 1.0 - plain.w * exp(-dot(away, away) * 1.4);
    }
    return vec3<f32>(1.0, 0.97, 0.9) * MOON_BRIGHTNESS * bright * covered;
}

/// Cells along a side of a cube around the world. Each has one star, so only one has to be looked at.
const STAR_CELLS = 58.0;
/// Candela a square metre of the faintest star, and of the brightest.
const STAR_FAINT = 0.035;
const STAR_BRIGHT = 14.0;
/// How wide a star is at least, as a part of the distance. On a screen with more pixels it stays as large as it is.
const STAR_SIZE = 0.0008;

fn star_dice(cell: vec3<u32>) -> vec4<f32> {
    var v = cell * 1664525u + 1013904223u;
    v.x += v.y * v.z; v.y += v.z * v.x; v.z += v.x * v.y;
    v ^= v >> vec3<u32>(16u);
    v.x += v.y * v.z; v.y += v.z * v.x; v.z += v.x * v.y;
    return vec4<f32>(vec3<f32>(v & vec3<u32>(0xffffu)), f32(v.x >> 16u)) / 65535.0;
}

/// The stars, which turn with the time of day.
fn stars(direction: vec3<f32>, pixel: f32) -> vec3<f32> {
    let turn = vec4<f32>(-environment.stars.xyz, environment.stars.w);
    if dot(turn, turn) < 0.5 || direction.y <= 0.0 { return vec3<f32>(0.0); }
    let d = direction + 2.0 * cross(turn.xyz, cross(turn.xyz, direction) + turn.w * direction);
    let size = abs(d);
    let side = select(select(2u, 1u, size.y >= size.z), 0u, size.x >= max(size.y, size.z));
    let flat_place = select(select(d.xy, d.xz, side == 1u), d.yz, side == 0u) / size[side];
    let place = (flat_place * 0.5 + 0.5) * STAR_CELLS;
    let cell = floor(place);
    let dice = star_dice(vec3<u32>(vec2<u32>(cell), side * 2u + select(0u, 1u, d[side] < 0.0)));
    let there = ((cell + 0.12 + 0.76 * dice.xy) / STAR_CELLS) * 2.0 - 1.0;
    // On the same side, so the distance of the two is that along it, seen from the middle.
    let apart = length(there - flat_place) * size[side] * mix(1.0, size[side], 0.5);
    let wide = max(pixel, STAR_SIZE);
    // Three times as many for each step that is two and a half times fainter, as in nature.
    let light = min(STAR_FAINT * pow(max(dice.z, 1.0e-4), -0.8), STAR_BRIGHT) * exp(-(apart * apart) / (wide * wide));
    let color = mix(vec3<f32>(1.0, 0.78, 0.56), vec3<f32>(0.72, 0.85, 1.0), smoothstep(0.0, 0.7, dice.w));
    return color * light * exp(-0.12 / max(direction.y, 0.02));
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

/// Metres after which the haze has taken most of a cloud, and how thick one gets until it is at its darkest.
const CLOUD_HAZE = 30000.0;
const CLOUD_THICK = 0.55;
// Narrow the visible transition around half coverage. Leave the broad shadow filter unchanged.
const TRIAL_CLOUD_EDGE = 1.0;
const TRIAL_DAY_CLOUDS = 0u;
/// What the heavy part of a cloud sends for what the sky does on average, in fair weather and in a cloudburst.
const CLOUD_DARK = vec2<f32>(0.6, 0.2);
/// And what its thin part sends.
const CLOUD_THIN_BRIGHTNESS = vec2<f32>(1.55, 0.7);
/// The same for the shelf cloud of a storm front, its heavy part and its thin one, and how bright the horizon behind it is.
const SHELF_CLOUD_BRIGHTNESS = 0.10;
const SHELF_CLOUD_THIN_BRIGHTNESS = 0.45;
const HORIZON_BRIGHTNESS = 1.6;
/// How fast the sun's disc is lost behind a cloud, and how bright a thin one is around it. The disc is some ten thousand times as
/// bright as the sky, so what little a share of the cover leaves of it would still be white.
const SUN_DISC_EXTINCTION = 16.0;
const SUN_CORONA_INTENSITY = 0.9;
/// A cloud of this density in front of what the sky sends from this way, and in alpha how much of that it hides. It is bright where
/// it is thin and where the sun gets at it, and dark below its middle. All of them together send what `sky_irradiance` says that
/// the ground gets from a closed sky. `towards_sun` is the density a little nearer to the sun, and `bulges` how far it hangs down.
fn cloud_light(behind: vec3<f32>, direction: vec3<f32>, to_sun: vec3<f32>, seen: CloudSeen, field: f32, mass_here: f32, towards_sun: f32, bulges: f32) -> vec4<f32> {
    // Water sends all colours back alike.
    let sent = sky_irradiance(sky_light, vec3<f32>(0.0, 1.0, 0.0)) / 3.14159265;
    let plain = mix(sent, dot(sent, vec3<f32>(0.2126, 0.7152, 0.0722)) * vec3<f32>(0.93, 1.0, 1.12), 0.7);
    let near = exp(-seen.far / CLOUD_HAZE);
    let front = cloud_front(seen.ahead, field, mass_here);
    let cover = front.cover;
    let low = max(cloud_edge(cover), 0.27);
    // Heavy parts lie together. Nothing is as thick or as thin as it can be, or there would be flat patches.
    let mass = (mass_here - 0.5) * 0.9 * clamp(cover * 1.3 - 0.3, 0.0, 1.0);
    let thick = 0.5 + 0.5 * tanh(((field - low) / CLOUD_THICK + mass - 0.42) * 2.4);
    let above = max(towards_sun - low, 0.0) / CLOUD_THICK;
    let across = max(dot(direction, to_sun), 0.0);
    let onward = max(1.0 - thick, 0.35 + 1.6 * pow(across, 8.0));
    let from_sun = sky_light.sun * view.clouds.gain * 0.15 * onward * exp(-3.2 * above);
    let heavy = max(view.clouds.heavy, 0.55 * view.clouds.cover * view.clouds.cover);
    let dark = mix(mix(CLOUD_DARK.x, CLOUD_DARK.y, heavy), SHELF_CLOUD_BRIGHTNESS, front.shelf);
    let thin = mix(mix(CLOUD_THIN_BRIGHTNESS.x, CLOUD_THIN_BRIGHTNESS.y, heavy), SHELF_CLOUD_THIN_BRIGHTNESS, front.shelf);
    // The leading edge of the shelf cloud is its darkest part.
    let shade = (1.0 - 0.5 * front.shelf) * (1.0 - 0.35 * front.shelf * exp(-front.behind / 2600.0));
    var own = plain * mix(thin, dark, thick) * shade * (1.0 + bulges) + from_sun * (1.0 - 0.9 * front.shelf);
    // Far away single clouds can't be told apart any more, and the haze has the colour of all of them.
    var opacity = cloud_dense(field, cover);
    if TRIAL_CLOUD_EDGE < 1.0 {
        // Keep the existing soft transition in storms and at the horizon.
        let weight = near * (1.0 - smoothstep(0.35, 0.8, cover)) * (1.0 - view.clouds.heavy);
        let width = mix(1.0, TRIAL_CLOUD_EDGE, weight) * CLOUD_SOFT;
        let middle = cloud_edge(cover) + 0.5 * CLOUD_SOFT;
        opacity = smoothstep(middle - 0.5 * width, middle + 0.5 * width, field);
    }
    if sky_light.landscape != 0u {
        // Follow the same half-density contour as the broad shadow on
        // the ground. The visible rim is much thinner than that shadow.
        let fair = (1.0 - front.shelf) * (1.0 - heavy) * (1.0 - smoothstep(0.62, 0.96, cover));
        let detail = smoothstep(0.0, 0.12, direction.y) * smoothstep(0.0, 0.20, to_sun.y) * fair;
        let middle = cloud_edge(cover) + 0.5 * CLOUD_SOFT;
        let exposed = smoothstep(-0.055, 0.085, field - towards_sun);
        // A sun-facing rim has extra radiance. Give its opacity 0.10
        // field units to change at full exposure instead of sharpening
        // both edges at once. Retain the narrower edge on shaded sides.
        let half_width = select(0.26, mix(0.26, 0.3125, exposed), TRIAL_DAY_CLOUDS != 0u) * TRIAL_CLOUD_EDGE * CLOUD_SOFT;
        opacity = mix(opacity, smoothstep(middle - half_width, middle + half_width, field), detail);

        // At an exposed edge the density falls off towards the sun.
        // Along a dark base there is water both above and sunward.
        let body = smoothstep(-0.02, 0.17, field - middle);
        let above_rim = max(towards_sun - middle + 0.025, 0.0);
        let rim = (1.0 - body) * (0.18 + 0.82 * exposed);
        let sunward = (0.24 + 0.76 * rim) * exp(-14.0 * above_rim);
        let core = select(vec3<f32>(0.34, 0.39, 0.48), vec3<f32>(0.53, 0.59, 0.67) + 0.13 * exposed, TRIAL_DAY_CLOUDS != 0u);
        let bounce = mix(vec3<f32>(0.98), core, body);
        let base = plain * bounce * (1.0 - 0.46 * bulges);
        let edge = sky_light.sun * view.clouds.gain * sunward * (0.085 + 0.16 * pow(across, 12.0));
        own = mix(own, base + edge, detail);
    }
    let hides = mix(smoothstep(0.0, 1.0, cover) * 0.9, opacity, near);
    // Thin clouds are bright close to the sun, thick ones let nothing of it through.
    let around = 0.3 * pow(across, 60.0) + pow(across, 900.0);
    let glow = sky_light.sun * view.clouds.gain * SUN_CORONA_INTENSITY * around * hides * exp(-3.0 * thick) * (1.0 - front.shelf);
    let open = mix(behind, sent * HORIZON_BRIGHTNESS, front.strip * (1.0 - 0.6 * view.clouds.heavy));
    return vec4<f32>(mix(open, mix(plain * 0.8, own, near), hides) + glow, hides);
}
/// The layer of clouds in front of what the sky and the sun's disc send from this way.
fn under_clouds(behind: vec3<f32>, disc: vec3<f32>, direction: vec3<f32>, to_sun: vec3<f32>) -> vec3<f32> {
    if view.clouds.cover <= 0.0 || direction.y <= 0.0 { return behind + disc; }
    let seen = cloud_seen(vec3<f32>(0.0), direction);
    let place = seen.place;
    var field = cloud_field(place, 6.0);
    if TRIAL_DAY_CLOUDS != 0u && sky_light.landscape != 0u && view.clouds.heavy < 1.0 {
        // Follow the ray up through the bottom tenth of the cloud layer.
        // The taller parts share a broad base, with less fine relief aloft.
        let thickness = 0.12 * seen.wide * view.clouds.per_metre;
        let upper = cloud_field(place + direction.xz * thickness, 4.0);
        let fair = (1.0 - view.clouds.heavy) * (1.0 - smoothstep(0.55, 0.85, view.clouds.cover));
        field += max(upper - 0.04 - field, 0.0) * fair * smoothstep(0.025, 0.14, direction.y) * smoothstep(0.0, 0.20, to_sun.y);
    }
    let towards = to_sun.xz * (180.0 * view.clouds.per_metre / max(to_sun.y, 0.35));
    // What bulges down is darker on the side that is seen, and what lies behind it a little brighter.
    let nearer = place - normalize(direction.xz + vec2<f32>(1.0e-5, 0.0)) * (seen.wide * 0.05 * view.clouds.per_metre);
    let bulges = clamp((field - cloud_field(nearer, 4.0)) * 2.2, -0.5, 0.5);
    var sunward = cloud_field(place + towards, 4.0);
    if sky_light.landscape != 0u && (view.flags & VIEW_FINE_AIR) != 0u {
        // Include the first 45 m above the base. A thin edge can see the
        // sun through a gap that the coarser 180 m sample steps across.
        sunward = mix(sunward, cloud_field(place + towards * 0.25, 5.0), 0.55);
    }
    let light = cloud_light(behind, direction, to_sun, seen, field, cloud_mass(place), sunward, bulges);
    return light.rgb + disc * exp(-SUN_DISC_EXTINCTION * light.a);
}

/// How much of what is seen below the horizon has its haze, by the angle. The ground of a scene ends somewhere, and what the
/// planet has behind that end is a bare plain that is much brighter than the sky above it. Without the haze a flat band with a
/// hard edge stands there. The light of the sky knows nothing of it.
const HAZE_BELOW = 0.35;              // radians, at which a third of it is left
fn haze_below(direction: vec3<f32>) -> f32 {
    let angle = asin(clamp(-direction.y, 0.0, 1.0)) / HAZE_BELOW;
    return exp(-angle * angle);
}
/// How far below the horizon single clouds go on, in radians. Further down the haze has the colour of all of them, or each would
/// hang from the horizon as a streak of light.
const CLOUDS_BELOW = 0.03;
/// Densities that stand for all that `cloud_field` has, and how often each is there. The mean light of the clouds isn't that of a
/// mean cloud, as the thin ones have most of it. These five are at most 4% off.
const CLOUD_DENSITIES = array<vec2<f32>, 5>(vec2<f32>(0.286, 0.1), vec2<f32>(0.393, 0.22), vec2<f32>(0.5, 0.36), vec2<f32>(0.607, 0.22), vec2<f32>(0.714, 0.1));
/// What the sky sends from just above the horizon on the same side, and in alpha how much of the sun's disc is left behind it.
fn haze_at_the_horizon(direction: vec3<f32>, to_sun: vec3<f32>) -> vec4<f32> {
    let level = normalize(vec3<f32>(direction.x, 1.0e-3 * length(direction.xz), direction.z));
    let behind = textureSampleLevel(sky_view_map, linear, sky_view_place(sky_light.altitude, level, to_sun), 0.0).rgb;
    if view.clouds.cover <= 0.0 { return vec4<f32>(behind, 1.0); }
    let seen = cloud_seen(vec3<f32>(0.0), level);
    // Where the clouds are heavy and where they are light changes so slowly from side to side that nobody sees a streak in it.
    let mass = cloud_mass(seen.place);
    var all = vec4<f32>(0.0);
    for (var i = 0u; i < 5u; i++) {
        let some = CLOUD_DENSITIES[i];
        all += some.y * cloud_light(behind, level, to_sun, seen, some.x, mass, some.x, 0.0);
    }
    let left = exp(-SUN_DISC_EXTINCTION * all.a);
    let part = asin(clamp(-direction.y, 0.0, 1.0)) / CLOUDS_BELOW;
    if part > 3.0 { return vec4<f32>(all.rgb, left); }
    return vec4<f32>(mix(all.rgb, under_clouds(behind, vec3<f32>(0.0), level, to_sun), exp(-part * part)), left);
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
    var disc = vec3<f32>(0.0);
    if sky_light.mode == SKY_ATMOSPHERE && found.a == 0.0 {
        if (environment.flags & SUN_IS_MOON) != 0u { disc = moon_disc(direction, to_sun, pixel); } else { disc = sun_disc(direction, to_sun, pixel); }
        disc *= select(1.0, view.clouds.gain, view.clouds.cover > 0.0);
        light += stars(direction, pixel) * select(1.0, 0.0, any(disc > vec3<f32>(0.0)));
    }
    if direction.y < 0.0 {
        // From a hill the edge of the planet lies a little below the level of the eye, and the haze closes that gap too.
        let haze = haze_at_the_horizon(direction, to_sun);
        light = mix(light, haze.rgb, haze_below(direction)) + disc * haze.a;
    } else {
        light = under_clouds(light, disc, direction, to_sun);
    }
    light += bolt_light(at.xy, direction);
    return vec4<f32>(min(light, vec3<f32>(SKY_BRIGHTEST)), 1.0);
}
