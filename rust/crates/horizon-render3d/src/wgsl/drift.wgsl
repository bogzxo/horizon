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
    let straw = 0.33 * (0.7 - density) + 0.72 * dry + 0.82 * broad;
    let flowers = smoothstep(0.19, 0.41, growth) * smoothstep(-0.06, 0.19, broad) * density;
    let green = vec3<f32>(1.0) + vec3<f32>(0.68, 0.14, -0.19) * straw + vec3<f32>(0.53, 0.47, 0.29) * growth;
    return green + vec3<f32>(0.33, 0.18, 0.12) * flowers;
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
