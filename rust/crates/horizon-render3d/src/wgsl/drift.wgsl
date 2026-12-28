// drift.wgsl: how the colour of ground changes over many metres. The ground itself and the grass on it both take it from here,
// or the grass would have another colour than what it stands on.

/// A number from 0 to 1 for each corner of a grid.
fn corner(at: vec2<i32>) -> f32 {
    var h = (u32(at.x) * 0x8da6b343u) ^ (u32(at.y) * 0xd8163841u);
    h = (h ^ (h >> 15u)) * 0x2c1b3c6du;
    h = (h ^ (h >> 12u)) * 0x297a2d39u;
    return f32((h ^ (h >> 15u)) >> 8u) / 16777215.0;
}

/// Hills from 0 to 1, one unit apart.
fn hills(at: vec2<f32>) -> f32 {
    let cell = floor(at);
    let t = at - cell;
    let w = t * t * (3.0 - 2.0 * t);
    let i = vec2<i32>(cell);
    let low = mix(corner(i), corner(i + vec2<i32>(1, 0)), w.x);
    let high = mix(corner(i + vec2<i32>(0, 1)), corner(i + vec2<i32>(1, 1)), w.x);
    return mix(low, high, w.y);
}

/// The way to `at` on a grid that lies aslant, so that it never runs along the pictures.
fn aslant(at: vec2<f32>) -> vec2<f32> {
    return vec2<f32>(0.8 * at.x + 0.6 * at.y, 0.8 * at.y - 0.6 * at.x);
}

/// Brightness and hue that change over many metres, around 0, so that one repeat doesn't look like the next.
fn drift(at: vec2<f32>, covers: f32) -> vec3<f32> {
    let way = aslant(at);
    let wide = (hills(way / 9.0) - 0.5) * (1.0 - smoothstep(2.0, 6.0, covers));
    let close = (hills(way / 2.3 + 17.0) - 0.5) * (1.0 - smoothstep(0.5, 1.5, covers));
    let hue = hills(way / 15.0 + 41.0) - 0.5;
    return vec3<f32>(0.5 * wide + 0.25 * close) + hue * vec3<f32>(0.22, 0.0, -0.22);
}

/// Where `drift` is asked for a place in the world. Walls get other numbers than the floor below them.
fn drift_at(here: vec3<f32>) -> vec2<f32> { return here.xz + here.y * vec2<f32>(0.6, 0.8); }

fn mixed(v: vec3<u32>) -> vec3<u32> {     // pcg3d, Jarzynski and Olano 2020
    var a = v * 1664525u + 1013904223u;
    a.x += a.y * a.z; a.y += a.z * a.x; a.z += a.x * a.y;
    a ^= a >> vec3<u32>(16u);
    a.x += a.y * a.z; a.y += a.z * a.x; a.z += a.x * a.y;
    return a;
}
fn chances(v: vec3<u32>) -> vec3<f32> { return vec3<f32>(mixed(v) >> vec3<u32>(8u)) / 16777216.0; }

// One seed per third of a metre. The leading shoot and the short
// strands visible between roots follow the same direction.
fn tuft_seed(cell: vec2<i32>) -> vec3<f32> {
    return chances(vec3<u32>(vec2<u32>(cell), 77u));
}

// The ragged boundary between tall and short plants continues from the
// roots into the terrain, even when the last mesh has gone.
fn tall_meadow(place: vec2<f32>) -> f32 {
    let p = aslant(place);
    let fray = hills(p * vec2<f32>(1.7, 0.92)) - 0.5;
    return smoothstep(0.16, 0.84, hills(p / vec2<f32>(2.7, 4.6)) + 0.32 * fray);
}

// Height and gradients of the two scales in tall_meadow, in world XZ.
// Fade each scale only when its footprint becomes smaller than a pixel.
fn meadow_relief(place: vec2<f32>, pixel: f32) -> vec3<f32> {
    let p = aslant(place);
    let stand = patch_relief(p / vec2<f32>(2.7, 4.6)) * (1.0 - smoothstep(1.8, 5.7, pixel));
    let fray = patch_relief(p * vec2<f32>(1.7, 0.92)) * (1.0 - smoothstep(0.37, 1.35, pixel));
    let height = stand.x + 0.32 * fray.x;
    let slope = stand.yz / vec2<f32>(2.7, 4.6) + 0.32 * fray.yz * vec2<f32>(1.7, 0.92);
    return vec3<f32>(height, 0.8 * slope.x - 0.6 * slope.y, 0.6 * slope.x + 0.8 * slope.y);
}

// Dry stalks and olive leaves grow together. Fade the smallest changes
// first so a distant hillside keeps the same mean colour.
fn meadow_color(place: vec2<f32>, covers: f32, density: f32) -> vec3<f32> {
    let p = aslant(place);
    // A dry reach crosses several smaller patches. Keep its seed and
    // extent common to the blade tips and the field beyond them.
    let reach = hills(aslant(p) / vec2<f32>(91.0, 63.0)) - 0.5;
    let broad = hills(p / vec2<f32>(32.0, 21.0) + 1.43 * reach) - 0.5;
    let growth = (hills(aslant(p) / vec2<f32>(2.4, 5.2) + 8.2 * broad) - 0.5)
        * (1.0 - smoothstep(0.7, 2.0, covers));
    let band = (hills(p / vec2<f32>(0.53, 1.37) + 1.7 * growth) - 0.5)
        * (1.0 - smoothstep(0.14, 0.53, covers));
    let straw = 0.28 * (0.77 - density) + 0.47 * reach + 0.45 * broad + 0.55 * growth + 0.47 * band;
    let green = mix(vec3<f32>(0.57, 0.57, 0.46), vec3<f32>(0.83, 0.68, 0.52), smoothstep(-0.42, 0.04, straw));
    let stems = mix(green, vec3<f32>(1.17, 0.83, 0.64), smoothstep(0.04, 0.45, straw));
    return stems * (1.0 + 0.24 * band + 0.13 * growth);
}

// Fraction of the dense stand still resolved into blades. The same
// distance law as the root draw, projected onto the line of sight.
// At grazing angles even a few shoots can hide the ground. Looking
// straight down we see the crown of the grass, not a bed of cut stalks.
fn meadow_roots(distance: f32) -> f32 {
    return pow(min(6.4 / max(distance, 0.01), 1.0), 1.25);
}

fn resolved_grass(distance: f32, steep: f32) -> f32 {
    return meadow_roots(distance) * (1.0 - smoothstep(0.18, 0.94, steep));
}

// Even a distant slope shows some of the shade between its blades.
// This is the colour of the whole stand, averaged over tips and stems.
fn stand_mean(density: f32) -> vec3<f32> {
    return vec3<f32>(1.0) - density * vec3<f32>(0.23, 0.25, 0.28);
}

// Height and derivatives of a patch. Differentiating the interpolation
// gives the slope without reading a height map several times.
fn patch_relief(p: vec2<f32>) -> vec3<f32> {
    let i = vec2<i32>(floor(p));
    let f = fract(p);
    let q = f * f * (3.0 - 2.0 * f);
    let a = corner(i);
    let b = corner(i + vec2<i32>(1, 0));
    let c = corner(i + vec2<i32>(0, 1));
    let d = corner(i + vec2<i32>(1, 1));
    let low = mix(a, b, q.x);
    let high = mix(c, d, q.x);
    let slope = 6.0 * f * (1.0 - f) * vec2<f32>(mix(b - a, d - c, q.y), high - low);
    return vec3<f32>(mix(low, high, q.y) - 0.5, slope);
}
