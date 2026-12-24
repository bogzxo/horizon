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
