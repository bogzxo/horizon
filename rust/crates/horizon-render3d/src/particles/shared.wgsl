// shared.wgsl: what the passes for particles have in common. Mirrors mod.rs field for field. Goes after common.wgsl.
struct Emitter {                      // 336 bytes
    place: mat3x4<f32>,               // rows; from the emitter into the world
    before: mat3x4<f32>,              // the same a frame ago
    /// Its places in `particles`, a ring. This frame bears `born` of them from `start` on.
    first: u32, count: u32, start: u32, born: u32,
    /// `span` is the time over which they were born, up to now.
    seconds: f32, span: f32, life: f32, life_spread: f32,
    size: vec3<f32>, shape: u32,      // metres; SHAPE_*
    direction: vec3<f32>, narrow: f32,    // the cosine of the angle that they may be off it
    speed: f32, speed_spread: f32, drag: f32, turbulence: f32,
    pull: vec3<f32>, swirls: f32,     // m/s in a second; how many swirls a metre has
    wind: vec3<f32>, time: f32,       // m/s on average, see air_at
    start_size: f32, end_size: f32, size_spread: f32, stretch: f32,
    start_color: vec4<f32>, end_color: vec4<f32>,
    start_glow: f32, end_glow: f32, lit: f32, covers: f32,     // how much it hides what is behind it, 0 only adds light
    fade_in: f32, fade_out: f32, soft: f32, turn: f32,
    look: u32, lands: u32, bounce: f32, flags: u32,            // LOOK_*, LANDS_*, EMITTER_*
    /// The heights of the ground: where they start, how many to a side, metres between two and the cell with the lowest numbers.
    floor_first: u32, floor_side: u32, floor_cell: f32, material: u32,
    floor_low: vec2<i32>, seed: u32, serial: u32,
}
struct Particle {                     // 48 bytes
    position: vec3<f32>, age: f32,    // in the world, or as the emitter sees it with EMITTER_LOCAL
    velocity: vec3<f32>, life: f32,   // 0 is a free place
    chance: u32, state: u32, pad0: u32, pad1: u32,
}
struct Shown {                        // 112 bytes, one of them as a view sees it
    center: vec3<f32>, size: f32,     // camera-relative, half the width
    along: vec3<f32>, turn: f32,      // half the way it is drawn out by; radians
    color: vec4<f32>,                 // with the opacity
    glow: vec3<f32>, age: f32,        // from 0 to 1
    air: vec3<f32>, soft: f32,        // light from everywhere, as radiance of something white
    direct: vec2<u32>, fog: vec2<u32>,    // half floats: the same of the sun and the lamps, and what lies in front of it
    toward: vec2<f32>, look: u32, more: u32,   // where that light comes from, seen from the camera; see `more_of`
}

const MOST_EMITTERS = 128u;
const SHAPE_POINT = 0u; const SHAPE_BOX = 1u; const SHAPE_BALL = 2u; const SHAPE_DISC = 3u;
const LOOK_DOT = 0u; const LOOK_SMOKE = 1u; const LOOK_SPARK = 2u; const LOOK_DROP = 3u;
const LANDS_NOT = 0u; const LANDS_ENDS = 1u; const LANDS_BOUNCES = 2u; const LANDS_STAYS = 3u; const LANDS_SPLASHES = 4u;
const EMITTER_LOCAL = 1u; const EMITTER_OUTSIDE = 2u;
/// In `more` of `Shown`.
const DRAWN_OUT = 0x2000u;
const FLYING = 0u; const LYING = 1u; const SPLASHING = 2u;
/// Seconds that a drop is seen after it has hit something.
const SPLASH = 0.16;
/// Where nobody found a ground.
const NO_FLOOR = -1.0e8;

/// Four numbers from 0 to 1 that nobody can tell from chance (O'Neill 2014, Jarzynski and Olano 2020).
fn chances(a: u32, b: u32, c: u32) -> vec4<f32> {
    var v = vec4<u32>(a, b, c, a ^ (b << 16u)) * 1664525u + 1013904223u;
    v += v.yzxy * v.wxyz;
    v ^= v >> vec4<u32>(16u);
    v += v.yzxy * v.wxyz;
    return vec4<f32>(v >> vec4<u32>(8u)) / 16777216.0;
}
