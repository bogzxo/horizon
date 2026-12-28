// atmosphere.wgsl: the tables of the sky (plan section 7.5, after Hillaire 2020). Lengths are kilometres and heights
// are above the ground, a sphere of radius EARTH whose top is at y = 0. Put it after common.wgsl and light.wgsl.
//
// Everything is worked out for a sun of 1 lux above the atmosphere. `sun_color` has the lux that arrive on the ground when the
// sun stands overhead. White is the colour of the real sun, which the air makes warmer. `outer()` is what that takes above the
// atmosphere.
struct SkyInputs {                    // 80 bytes
    to_sun: vec3<f32>, altitude: f32,
    sun_color: vec3<f32>, intensity: f32,
    sin_radius: f32, sky_r: f32, sky_g: f32, sky_b: f32,   // the share of the sky's light that is left, by colour
    sun_share: vec3<f32>, closed: f32,                     // the same of the sun's own light, and how closed clouds have the sky
    landscape: u32, daylight: u32, pad1: u32, pad2: u32,
}
fn sky_share() -> vec3<f32> { return vec3<f32>(inputs.sky_r, inputs.sky_g, inputs.sky_b); }
@group(0) @binding(0) var<uniform> inputs: SkyInputs;
@group(0) @binding(1) var linear: sampler;
@group(0) @binding(2) var transmittance_map: texture_2d<f32>;
@group(0) @binding(3) var scattered_map: texture_2d<f32>;
@group(0) @binding(4) var sky_view_map: texture_2d<f32>;
@group(0) @binding(5) var<uniform> sky_light: SkyLight;
@group(0) @binding(6) var sky_map: texture_2d<f32>;
@group(0) @binding(7) var<uniform> view: GpuView;
@group(1) @binding(0) var map_out: texture_storage_2d<rgba16float, write>;
@group(1) @binding(1) var air_out: texture_storage_3d<rgba16float, write>;
@group(1) @binding(2) var<storage, read_write> light_out: SkyLight;

const PI = 3.14159265;
const SPACE = 100.0;                  // height of the top
const GROUND_ALBEDO = 0.2;

/// What haze scatters and takes away in a kilometre at the ground. An optical depth of 0.065 in green, as over land on a clear
/// day, a tenth of it soot, and more in blue than in red (Angstrom's exponent of 1.3). With the 0.01 of the purest air the sky
/// gave 7,200 lux at noon, half of what is measured.
// Scale scattering and extinction together so all atmosphere tables use the same aerosol profile.
const TRIAL_AEROSOL = 1.0;
const TRIAL_SKY_FILL = 1.0;

// The camera darkens clear sky most at right angles to the sun. The
// multiplier is for the visible sky only, not the incident daylight.
fn sky_lens(mu: f32, nu: f32) -> vec3<f32> {
    let side = (1.0 - nu * nu) / (1.0 + nu * nu);
    let high = smoothstep(0.015, 0.46, mu) * smoothstep(0.025, 0.30, inputs.to_sun.y);
    let lens = vec3<f32>(1.0) - vec3<f32>(0.54, 0.32, 0.06) * (high * side);
    return lens * (1.0 + TRIAL_SKY_FILL * high * 0.19);
}
const HAZE = vec3<f32>(0.0370, 0.0488, 0.0652);
const HAZE_LOSS = vec3<f32>(0.0412, 0.0542, 0.0724);

/// How closed clouds have the sky, from 0 to 1. The share of its light by colour is made for level ground. Taken of the horizon
/// or of the ground below, which are warm, it would leave a pink haze.
fn closed() -> f32 {
    return inputs.closed * smoothstep(0.0, 0.06, inputs.to_sun.y);
}
/// What a closed sky sends from everywhere on average. Water turns all colours alike, so it hardly has one. Level ground gets as much
/// as from a clear sky, which is the root of the sun's height to within 8 %.
fn below_clouds() -> vec3<f32> {
    let light = dot(inputs.sun_color, vec3<f32>(0.2126, 0.7152, 0.0722)) * 0.142 * sqrt(max(inputs.to_sun.y, 0.0));
    return vec3<f32>(0.936, 1.006, 1.127) * light * inputs.intensity * inputs.sky_g / 3.14159265;
}

struct Air { rayleigh: vec3<f32>, mie: vec3<f32>, loss: vec3<f32> }
fn air_at(height: f32) -> Air {
    let rayleigh = exp(-height / 8.0);
    let mie = TRIAL_AEROSOL * exp(-height / 1.2);
    let ozone = max(1.0 - abs(height - 25.0) / 15.0, 0.0);
    let scattered = vec3<f32>(5.802e-3, 13.558e-3, 33.1e-3) * rayleigh;
    return Air(scattered, HAZE * mie, scattered + HAZE_LOSS * mie + vec3<f32>(0.650e-3, 1.881e-3, 0.085e-3) * ozone);
}

/// A ray by its start's height and the cosine of its angle with the vertical there. Differences of squared radii, which are
/// close to each other, are written as products.
struct Ray { height: f32, mu: f32 }
fn radius_term(r: Ray) -> f32 { return r.height * (2.0 * EARTH + r.height); }
fn to_ground(r: Ray) -> f32 {
    let b = (EARTH + r.height) * r.mu;
    let c = radius_term(r);
    let d = b * b - c;
    if b >= 0.0 || d < 0.0 { return -1.0; }
    return c / (sqrt(d) - b);
}
fn to_space(r: Ray) -> f32 {
    let b = (EARTH + r.height) * r.mu;
    let c = (SPACE - r.height) * (2.0 * EARTH + r.height + SPACE);
    let d = sqrt(b * b + c);
    return select(d - b, c / (d + b), b > 0.0);
}
fn height_after(r: Ray, t: f32) -> f32 {
    let q = radius_term(r) + t * (t + 2.0 * (EARTH + r.height) * r.mu);
    return max(q / (EARTH + sqrt(max(EARTH * EARTH + q, 0.0))), 0.0);
}

fn transmittance_place(r: Ray) -> vec2<f32> {
    let top = sqrt(SPACE * (2.0 * EARTH + SPACE));
    let rho = sqrt(max(radius_term(r), 0.0));
    let least = SPACE - r.height;
    let x = (to_space(r) - least) / (rho + top - least);
    return (vec2<f32>(clamp(x, 0.0, 1.0), rho / top) * vec2<f32>(255.0, 63.0) + 0.5) / vec2<f32>(256.0, 64.0);
}
/// How much of the sun arrives at a height. The ground hides it as it sets.
fn sun_through(height: f32, mu: f32) -> vec3<f32> {
    let horizon = -sqrt(height * (2.0 * EARTH + height)) / (EARTH + height);
    let risen = smoothstep(-1.0, 1.0, (mu - horizon) / max(inputs.sin_radius, 1.0e-3));
    if risen == 0.0 { return vec3<f32>(0.0); }
    return textureSampleLevel(transmittance_map, linear, transmittance_place(Ray(height, max(mu, horizon))), 0.0).rgb * risen;
}
/// The sun above the air, a glowing body of 5772 K (IAU 2015, resolution B3), in linear sRGB with a luminance of 1.
const SUNLIGHT = vec3<f32>(1.111, 0.976, 0.910);
fn outer() -> vec3<f32> {
    let down = textureSampleLevel(transmittance_map, linear, transmittance_place(Ray(0.0, 1.0)), 0.0).rgb;
    return inputs.sun_color * SUNLIGHT / dot(SUNLIGHT * down, vec3<f32>(0.2126, 0.7152, 0.0722));
}

@compute @workgroup_size(8, 8)
fn cs_transmittance(@builtin(global_invocation_id) id: vec3<u32>) {
    let at = vec2<f32>(id.xy) / vec2<f32>(255.0, 63.0);
    let top = sqrt(SPACE * (2.0 * EARTH + SPACE));
    let rho = top * at.y;
    let height = rho * rho / (EARTH + sqrt(EARTH * EARTH + rho * rho));
    let least = SPACE - height;
    let far = least + at.x * (rho + top - least);
    let mu = select((SPACE - height) * (2.0 * EARTH + height + SPACE) - far * far, 1.0, far <= 0.0) / select(2.0 * (EARTH + height) * far, 1.0, far <= 0.0);
    let ray = Ray(height, clamp(mu, -1.0, 1.0));
    var depth = vec3<f32>(0.0);
    for (var i = 0u; i < 80u; i++) { depth += air_at(height_after(ray, far * (f32(i) + 0.5) / 80.0)).loss; }
    textureStore(map_out, id.xy, vec4<f32>(exp(-depth * far / 80.0), 1.0));
}

struct March { light: vec3<f32>, through: vec3<f32>, again: vec3<f32> }
/// A step of a ray: its length, the air in it, and there the height and the cosine between the vertical and the sun.
struct Part { size: f32, height: f32, mu: f32, air: Air }
/// `nu` is the cosine between the ray and the sun, `mu_sun` the one between the vertical and the sun at the start.
fn part_of(ray: Ray, mu_sun: f32, nu: f32, start: f32, to: f32, i: u32, steps: u32) -> Part {
    // Shorter steps near the start, where most of the air is.
    let a = f32(i) / f32(steps);
    let b = f32(i + 1u) / f32(steps);
    let t0 = start + (to - start) * a * a;
    let t1 = start + (to - start) * b * b;
    let t = mix(t0, t1, 0.4);
    let height = height_after(ray, t);
    let mu = clamp(((EARTH + ray.height) * mu_sun + t * nu) / (EARTH + height), -1.0, 1.0);
    return Part(t1 - t0, height, mu, air_at(height));
}
/// Adds what a step sends to the start of the ray, by the light it scatters for each kilometre.
fn gather(m: ptr<function, March>, part: Part, source: vec3<f32>) {
    let kept = exp(-part.air.loss * part.size);
    let share = (*m).through * (1.0 - kept) / max(part.air.loss, vec3<f32>(1.0e-9));
    (*m).light += source * share;
    (*m).again += (part.air.rayleigh + part.air.mie) * share;
    (*m).through *= kept;
}
/// Adds the light scattered to the start of a ray between two distances.
fn march(m: ptr<function, March>, ray: Ray, mu_sun: f32, nu: f32, start: f32, to: f32, steps: u32) {
    let rayleigh_phase = 3.0 / (16.0 * PI) * (1.0 + nu * nu);
    let g = 0.8;
    let mie_phase = 3.0 / (8.0 * PI) * (1.0 - g * g) * (1.0 + nu * nu) / ((2.0 + g * g) * pow(1.0 + g * g - 2.0 * g * nu, 1.5));
    for (var i = 0u; i < steps; i++) {
        let part = part_of(ray, mu_sun, nu, start, to, i, steps);
        let place = (vec2<f32>(part.mu * 0.5 + 0.5, part.height / SPACE) * 31.0 + 0.5) / 32.0;
        let more = textureSampleLevel(scattered_map, linear, place, 0.0).rgb;
        let once = sun_through(part.height, part.mu) * (part.air.rayleigh * rayleigh_phase + part.air.mie * mie_phase);
        gather(m, part, once + (part.air.rayleigh + part.air.mie) * more);
    }
}

/// Light that was scattered twice or more, as if it came equally from everywhere, for each lux above the atmosphere.
@compute @workgroup_size(8, 8)
fn cs_scattered(@builtin(global_invocation_id) id: vec3<u32>) {
    let at = vec2<f32>(id.xy) / 31.0;
    let mu_sun = at.x * 2.0 - 1.0;
    let height = clamp(at.y * SPACE, 0.001, SPACE - 0.001);
    let sun = vec3<f32>(sqrt(max(1.0 - mu_sun * mu_sun, 0.0)), mu_sun, 0.0);
    var once = vec3<f32>(0.0);
    var again = vec3<f32>(0.0);
    for (var i = 0u; i < 64u; i++) {
        let mu = 1.0 - (f32(i) + 0.5) / 32.0;
        let turn = f32(i) * 2.3999632;
        let side = sqrt(1.0 - mu * mu);
        let nu = dot(vec3<f32>(side * cos(turn), mu, side * sin(turn)), sun);
        let ray = Ray(height, mu);
        let ground = to_ground(ray);
        let far = select(ground, to_space(ray), ground < 0.0);
        var m = March(vec3<f32>(0.0), vec3<f32>(1.0), vec3<f32>(0.0));
        for (var step = 0u; step < 20u; step++) {
            let part = part_of(ray, mu_sun, nu, 0.0, far, step, 20u);
            // The first bounce goes equally in all directions here.
            gather(&m, part, sun_through(part.height, part.mu) * (part.air.rayleigh + part.air.mie) / (4.0 * PI));
        }
        if ground >= 0.0 {
            let mu_there = clamp(((EARTH + height) * mu_sun + far * nu) / EARTH, -1.0, 1.0);
            m.light += m.through * sun_through(0.0, mu_there) * max(mu_there, 0.0) * GROUND_ALBEDO / PI;
        }
        once += m.light / 64.0;
        again += m.again / 64.0;
    }
    textureStore(map_out, id.xy, vec4<f32>(once / (1.0 - again), 1.0));
}

/// The sky in every direction from the camera's height. Alpha is how much of the ground's light arrives, 0 above the horizon.
@compute @workgroup_size(8, 8)
fn cs_sky_view(@builtin(global_invocation_id) id: vec3<u32>) {
    let u = f32(id.x) / 191.0;
    let below = id.y >= 54u;
    let v = f32(id.y % 54u) / 53.0;
    let height = inputs.altitude;
    let dip = asin(sqrt(height * (2.0 * EARTH + height)) / (EARTH + height));
    // The first row on each side is just off the horizon.
    let lift = select((1.0 - v) * (1.0 - v) * (0.5 * PI + dip) + 1.0e-5, -v * v * (0.5 * PI - dip) - 1.0e-5, below) - dip;
    let mu = sin(lift);
    let away = 2.0 * u * u - 1.0;     // minus the cosine between the flat directions
    let mu_sun = inputs.to_sun.y;
    let nu = clamp(mu * mu_sun - cos(lift) * sqrt(max(1.0 - mu_sun * mu_sun, 0.0)) * away, -1.0, 1.0);
    let ray = Ray(height, mu);
    let ground = to_ground(ray);
    let hits = below && ground >= 0.0;
    var m = March(vec3<f32>(0.0), vec3<f32>(1.0), vec3<f32>(0.0));
    march(&m, ray, mu_sun, nu, 0.0, select(to_space(ray), ground, hits), 32u);
    // Brighter overhead than at the horizon, as closed skies are.
    let dull = below_clouds() * select(0.55 + 0.675 * max(mu, 0.0), 0.6 * (1.0 - dot(m.through, vec3<f32>(1.0 / 3.0))), hits);
    var clear = m.light * outer() * inputs.intensity * sky_share();
    if inputs.landscape != 0u {
        // Deepen clear air at right angles to the sun. The angular factor
        // follows Rayleigh polarization. Keep the bright aerosol horizon,
        // the sun's aureole, the twilight colours and the storm sky.
        clear *= sky_lens(mu, nu);
    }
    let light = min(mix(clear, dull, closed()), vec3<f32>(SKY_BRIGHTEST));
    textureStore(map_out, id.xy, vec4<f32>(light, select(0.0, dot(m.through, vec3<f32>(1.0 / 3.0)), hits)));
}

fn seen(direction: vec3<f32>) -> vec4<f32> {
    return textureSampleLevel(sky_view_map, linear, sky_view_place(inputs.altitude, direction, inputs.to_sun), 0.0);
}

const RINGS = 32u;
const TURNS = 64u;
/// By turn: the light times each basis function in rgb, and in alpha the same for what the ground adds, for each unit it sends.
/// The last one is the sky's light on level ground.
var<workgroup> parts: array<array<vec4<f32>, 10>, TURNS>;
var<workgroup> sums: array<vec4<f32>, 10>;

/// The sun and the ground at the camera, and the sky's light by direction in nine numbers a colour.
@compute @workgroup_size(64)
fn cs_sky_light(@builtin(local_invocation_index) id: u32) {
    // Each invocation goes from the top to the bottom at one turn.
    let turn = (f32(id) + 0.5) * 2.0 * PI / f32(TURNS);
    var mine: array<vec4<f32>, 10>;
    for (var ring = 0u; ring < RINGS; ring++) {
        let y = 1.0 - (f32(ring) + 0.5) * 2.0 / f32(RINGS);
        let d = vec3<f32>(sqrt(1.0 - y * y) * vec2<f32>(cos(turn), sin(turn)), y).xzy;
        var radiance = seen(d);
        if TRIAL_SKY_FILL != 0.0 && inputs.landscape != 0u && y > 0.0 {
            // Undo the lens only on the clear component. Overcast light
            // was mixed in afterwards and retains its own angular profile.
            let diffuse = below_clouds() * (0.55 + 0.675 * y) * closed();
            let clear = max(radiance.rgb - diffuse, vec3<f32>(0.0));
            let lens = sky_lens(y, clamp(dot(d, inputs.to_sun), -1.0, 1.0));
            radiance = vec4<f32>(diffuse + clear / lens, radiance.a);
        }
        if TRIAL_SKY_FILL != 0.0 && inputs.daylight != 0u {
            // Irradiance is measured on the sky side of the display gain.
            radiance = vec4<f32>(radiance.rgb / 0.74, radiance.a);
        }
        let light = radiance * (4.0 * PI / f32(RINGS * TURNS));
        mine[0] += light;
        mine[1] += light * d.y;
        mine[2] += light * d.z;
        mine[3] += light * d.x;
        mine[4] += light * d.x * d.y;
        mine[5] += light * d.y * d.z;
        mine[6] += light * (3.0 * d.z * d.z - 1.0);
        mine[7] += light * d.x * d.z;
        mine[8] += light * (d.x * d.x - d.y * d.y);
        if y > 0.0 { mine[9] += light * y; }
    }
    parts[id] = mine;
    workgroupBarrier();
    if id < 10u {
        var sum = vec4<f32>(0.0);
        for (var i = 0u; i < TURNS; i++) { sum += parts[i][id]; }
        sums[id] = sum;
    }
    workgroupBarrier();
    if id != 0u { return; }

    let above = outer();
    let path = sun_through(inputs.altitude, inputs.to_sun.y);
    var sun = above * path;
    if inputs.daylight != 0u && inputs.to_sun.y > 0.15 {
        // A daylight white point for the direct beam. Remove most of the
        // tint of the solar spectrum and its path through the air, keeping
        // the illuminance and any colour the author gave the light. The
        // cool diffuse sky supplies the rest. Leave sunrise and sunset warm.
        let luma = vec3<f32>(0.2126, 0.7152, 0.0722);
        let white = inputs.sun_color * (dot(sun, luma) / max(dot(inputs.sun_color, luma), 1.0e-6));
        sun = mix(sun, white, 0.91 * smoothstep(0.15, 0.57, inputs.to_sun.y));
    }
    // The ground goes with the sky, as in the light of the probes, where both are one part.
    let ground = (sums[9].rgb + sun * max(inputs.to_sun.y, 0.0) * sky_share() * (1.0 - closed())) * GROUND_ALBEDO / PI;
    // The squares of the basis functions' factors, times pi, 2 pi / 3 and pi / 4 for the cosine.
    var factors = array<f32, 9>(0.25, 0.5, 0.5, 0.5, 0.9375, 0.9375, 0.078125, 0.9375, 0.234375);
    for (var i = 0u; i < 9u; i++) { light_out.sh[i] = vec4<f32>((sums[i].rgb + sums[i].a * ground) * factors[i], 0.0); }
    light_out.sun = sun * inputs.sun_share;
    light_out.mode = SKY_ATMOSPHERE;
    light_out.ground = ground;
    light_out.altitude = inputs.altitude;
    light_out.outer = above * inputs.sun_share;
    light_out.landscape = inputs.landscape;
}

@compute @workgroup_size(8, 8)
fn cs_sky_map(@builtin(global_invocation_id) id: vec3<u32>) {
    let found = seen(sky_map_way((vec2<f32>(id.xy) + 0.5) / vec2<f32>(textureDimensions(map_out))));
    textureStore(map_out, id.xy, vec4<f32>(found.rgb + found.a * sky_light.ground, 1.0));
}

/// A rougher level of the sky map, from the sharp one, with a GGX lobe seen from straight ahead.
@compute @workgroup_size(8, 8)
fn cs_sky_blur(@builtin(global_invocation_id) id: vec3<u32>) {
    let size = textureDimensions(map_out).x;
    let n = sky_map_way((vec2<f32>(id.xy) + 0.5) / f32(size));
    // Level 5, of 2 px, is for a roughness of 1.
    let roughness = (6.0 - log2(f32(size))) / 5.0;
    let alpha = roughness * roughness;
    let side = normalize(cross(select(vec3<f32>(1.0, 0.0, 0.0), vec3<f32>(0.0, 1.0, 0.0), abs(n.y) < 0.9), n));
    let other = cross(n, side);
    var sum = vec4<f32>(0.0);
    for (var i = 0u; i < 96u; i++) {
        let u = (f32(i) + 0.5) / 96.0;
        let turn = f32(i) * 2.3999632;
        let c2 = (1.0 - u) / (1.0 + (alpha * alpha - 1.0) * u);
        let away = sqrt(max(1.0 - c2, 0.0));
        let h = side * (away * cos(turn)) + other * (away * sin(turn)) + n * sqrt(c2);
        let l = 2.0 * dot(n, h) * h - n;
        let n_l = dot(n, l);
        if n_l > 0.0 { sum += vec4<f32>(textureSampleLevel(sky_map, linear, sky_map_place(l), 0.0).rgb, 1.0) * n_l; }
    }
    textureStore(map_out, id.xy, vec4<f32>(sum.rgb / max(sum.a, 1.0e-6), 1.0));
}

/// The air between the camera and everything on the screen, by distance: slice s ends at the square of its share of AIR_REACH.
@compute @workgroup_size(8, 8)
fn cs_air(@builtin(global_invocation_id) id: vec3<u32>) {
    let place = (vec2<f32>(id.xy) + 0.5) / 32.0;
    // Where a ray through the screen is at depth 1. It starts at the camera.
    let at = view.inv_view_proj * vec4<f32>(place * vec2<f32>(2.0, -2.0) + vec2<f32>(-1.0, 1.0), 1.0, 1.0);
    let direction = normalize(at.xyz / at.w);
    // Here depth comes from the surface. A valley below sea level still
    // has air all the way to its floor. height_after keeps the optical
    // coefficients at sea level below the datum. Sky rays keep the globe.
    let terrain = (view.flags & VIEW_STREAMED_AIR) != 0u;
    let altitude = select(inputs.altitude, clamp(view.camera_pos.y * 0.001, -1.0, SPACE - 1.0), terrain);
    let ray = Ray(altitude, direction.y);
    let nu = clamp(dot(direction, inputs.to_sun), -1.0, 1.0);
    let ground = to_ground(ray);
    let end = select(ground, to_space(ray), ground < 0.0 || terrain);
    let light = outer() * inputs.intensity * sky_share();
    let dull = below_clouds() * 0.75;
    var m = March(vec3<f32>(0.0), vec3<f32>(1.0), vec3<f32>(0.0));
    var start = 0.0;
    for (var slice = 0u; slice < 32u; slice++) {
        let share = (f32(slice) + 0.5) / 32.0;
        let to = min(share * share * AIR_REACH * 0.001, end);
        if to > start { march(&m, ray, inputs.to_sun.y, nu, start, to, 2u); }
        start = max(start, to);
        let lost = 1.0 - dot(m.through, vec3<f32>(1.0 / 3.0));
        let air = mix(m.light * light, dull * lost, closed());
        textureStore(air_out, vec3<u32>(id.xy, slice), vec4<f32>(min(air, vec3<f32>(SKY_BRIGHTEST)), lost));
    }
}
