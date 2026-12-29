// waves.wgsl (water): where the surface of a body of water is. The mesh that draws its depth and the pass that lights it both ask
// here, and physics has the same table, so what floats sits on the wave that is seen. Goes after common.wgsl.
//
// The table holds a square of the surface that repeats after `metres`. Each of its points is moved sideways as well as up, which
// makes crests sharp and troughs wide. So it is asked by the place of a point at rest, and whoever has a place on the moved surface
// goes back to that first, see `at_rest`.
const MOST_WATERS = 8u;
const NO_WAVES = 0xffffffffu;
const IS_DISC = 1u;
/// Its surface isn't level, see river.wgsl.
const IS_RIVER = 2u;
/// Points of a table each way.
const POINTS = 64.0;

struct Water {
    place: vec3<f32>, metres: f32,       // the middle of the surface at rest, from the camera
    turn: vec2<f32>, half: vec2<f32>,    // cosine and sine, and half of its length and width
    taken: vec3<f32>, depth: f32,        // what a metre of it takes from light, and how deep it is
    color: vec3<f32>, foam: f32,         // the share of light that deep water sends back
    lengths: vec2<f32>, strengths: vec2<f32>,      // of the two layers of ripples: metres after which they repeat
    drifts: vec4<f32>,                   // how far each of them has gone, in its own lengths. Of a river see `turns` in river.rs
    table: u32, flags: u32, highest: f32, slope: f32,       // the layer, and what is usual for a slope in it
    first: u32, cuts: u32, passed: f32, turbulence: f32,
    blend: f32, inlet: u32, outlet: u32, pad: u32,    // of a river its cuts in `river_cuts`, the seconds since the last frame, and how wild it is
}
/// `below` is 1 more than the number of the water that the eye may be in, or 0, and `over` how high its surface at rest is over the eye.
/// `rings_middle` is the middle of the square with the rings from the camera, and `rings_eye` where the camera is in their texture.
struct Waters {
    count: u32, below: u32, over: f32, has_rings: u32,
    rings_middle: vec2<f32>, rings_eye: vec2<f32>,
    has_rivers: u32, clock: f32,
    streaks: vec2<f32>,                 // how far the wind has taken the streaks on lakes, in cells of `river_ring`
    all: array<Water>,
}
@group(0) @binding(27) var<storage, read> waters: Waters;
/// Two layers for each table: how far a point is moved, with the height in y, and then its slope along x and z, the mean square of
/// both together and how the surface bends. The smaller levels of the second hold how much the slopes differ below a texel.
@group(0) @binding(28) var wave_tables: texture_2d_array<f32>;
@group(0) @binding(29) var around_and_around: sampler;

/// From the world into the axes of a water, and back.
fn into_water(w: Water, p: vec3<f32>) -> vec3<f32> {
    return vec3<f32>(w.turn.x * p.x - w.turn.y * p.z, p.y, w.turn.y * p.x + w.turn.x * p.z);
}
fn out_of_water(w: Water, p: vec3<f32>) -> vec3<f32> {
    return vec3<f32>(w.turn.x * p.x + w.turn.y * p.z, p.y, w.turn.x * p.z - w.turn.y * p.x);
}

/// The nearest place that the water covers.
fn inside(w: Water, q: vec2<f32>) -> vec2<f32> {
    if (w.flags & IS_DISC) != 0u { return q / max(length(q / w.half), 1.0); }
    return clamp(q, -w.half, w.half);
}
/// How freely a point moves sideways: not at all at the wall of a pool, which it would leave.
fn free_at(w: Water, q: vec2<f32>) -> f32 {
    if (w.flags & IS_DISC) != 0u { return clamp((1.0 - length(q / w.half)) * min(w.half.x, w.half.y), 0.0, 1.0); }
    let left = w.half - abs(q);
    return clamp(min(left.x, left.y), 0.0, 1.0);
}

/// The level of the table for a mesh at this distance, whose squares grow with it. The surface that is lit has to be the one that
/// was drawn, so both take it from here.
fn mesh_level(w: Water, distance: f32) -> f32 { return log2(max(distance / 24.0 * POINTS / w.metres, 1.0)); }

/// Where the table has a point at rest. Its first point is at 0, which is the middle of a texel.
fn wave_place(w: Water, q: vec2<f32>) -> vec2<f32> { return q / w.metres + 0.5 / POINTS; }
/// How far a point at rest is moved.
fn moved_from(w: Water, q: vec2<f32>, level: f32) -> vec3<f32> {
    if w.table == NO_WAVES { return vec3<f32>(0.0); }
    let by = textureSampleLevel(wave_tables, around_and_around, wave_place(w, q), w.table, level).xyz;
    let free = free_at(w, q);
    return vec3<f32>(by.x * free, by.y, by.z * free) * w.blend;
}
/// The place at rest of a point of the moved surface. The processor cuts the sideways part so that it changes by less than 0.7 m
/// over a metre, so each round takes away at least a third of what is missing, and most of it in all but the sharpest crests.
fn at_rest(w: Water, place: vec2<f32>, level: f32) -> vec2<f32> {
    if w.table == NO_WAVES { return place; }
    var q = place;
    for (var i = 0u; i < 4u; i++) { q = place - moved_from(w, q, level).xz; }
    return q;
}
