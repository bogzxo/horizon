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

// Short grasses dry out between the taller stands.
fn tall_meadow(place: vec2<f32>) -> f32 {
    return smoothstep(0.18, 0.81, hills(aslant(place) / vec2<f32>(5.4, 8.2)));
}

// Ground and blades share the same bands of green and straw. The shorter
// scales disappear before their period drops below a few pixels.
fn meadow_color(place: vec2<f32>, covers: f32, density: f32) -> vec3<f32> {
    let p = aslant(place);
    let broad = hills(p / vec2<f32>(47.0, 32.0)) - 0.5;
    let growth = (hills(aslant(p) / vec2<f32>(4.8, 10.0) + 13.2 * broad) - 0.5)
        * (1.0 - smoothstep(1.2, 3.5, covers));
    let dry = (0.5 - tall_meadow(place)) * (1.0 - smoothstep(1.2, 4.0, covers));
    // Dark green stands, olive grass and dry seed-bearing stems interleave
    // on each slope. Keep the small bands in world space across all passes.
    let band = (hills(p / vec2<f32>(1.6, 4.3) + 3.2 * growth) - 0.5) * (1.0 - smoothstep(0.37, 1.5, covers));
    let straw = 0.43 * (0.74 - density) + 0.61 * dry + 0.49 * broad + 0.54 * band;
    let flowers = smoothstep(0.18, 0.42, growth + 0.23 * band) * smoothstep(-0.09, 0.17, broad) * density;
    let lush = vec3<f32>(0.28, 0.47, 0.53);
    let olive = vec3<f32>(0.59, 0.67, 0.58);
    let dry_tips = vec3<f32>(1.27, 0.94, 0.68);
    let green = mix(lush, olive, smoothstep(-0.46, 0.04, straw));
    let stems = mix(green, dry_tips, smoothstep(0.02, 0.52, straw));
    return stems * (1.0 + 0.48 * growth + 0.19 * band) + vec3<f32>(0.38, 0.21, 0.17) * flowers;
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
