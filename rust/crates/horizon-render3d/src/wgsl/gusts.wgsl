// gusts.wgsl: the wind over the land, for all that it moves. Gusts travel as a map of cells that wind.rs makes anew in each
// frame, in whole numbers, so that every card gets the same bits. Goes into modules that have a `view`.

/// A cell of the gusts: how strong, 2047 for a storm, and the sine of how far it turns aside, 1023 for 1.
fn gust_in(cell: vec2<i32>, slow: bool, before: bool) -> vec2<i32> {
    let at = vec2<u32>(cell & vec2<i32>(31));
    let number = at.y * 32u + at.x;
    var four: vec4<u32>;
    if before { four = view.wind_before.gusts[number >> 2u]; } else { four = view.wind.gusts[number >> 2u]; }
    let word = lane(four, number);
    return vec2<i32>(i32(select(word & 2047u, (word >> 22u) * 2u, slow)), i32((word >> 11u) & 2047u) - 1023);
}
/// The gust at a place on the ground, in whole numbers. Of a large plant a whole cell is enough, small ones would show it.
fn gust_at(place: vec2<f32>, slow: bool, before: bool) -> vec2<i32> {
    let at = vec2<i32>(floor(place * view.wind.about.x));
    if slow { return gust_in((at + 32) >> vec2<u32>(6u), true, before); }
    let cell = at >> vec2<u32>(6u);
    let f = at & vec2<i32>(63);
    let low = gust_in(cell, false, before) * (64 - f.x) + gust_in(cell + vec2<i32>(1, 0), false, before) * f.x;
    let high = gust_in(cell + vec2<i32>(0, 1), false, before) * (64 - f.x) + gust_in(cell + vec2<i32>(1, 1), false, before) * f.x;
    return (low * (64 - f.y) + high * f.y) >> vec2<u32>(12u);
}

/// Cosine and sine of the way of the wind as something with this turn sees it, 1023 for 1.
fn way_at(turn: u32, aside: i32, before: bool) -> vec2<i32> {
    var word = 0;
    if before { word = view.wind_before.phases[turn & 63u].w; } else { word = view.wind.phases[turn & 63u].w; }
    let way = vec2<i32>((word << 16u) >> 16u, word >> 16u);
    let square = (aside * aside) >> 10u;
    let ahead = 1023 - (square >> 1u) - ((square * square) >> 13u);
    return vec2<i32>(way.x * ahead - way.y * aside, way.x * aside + way.y * ahead) >> vec2<u32>(10u);
}

/// How the air moves at a place, for what flies: how many times as fast as on average, and the cosine and sine of how far it
/// turns aside there. Between gusts it doesn't come to rest as leaves do.
fn air_at(place: vec2<f32>) -> vec3<f32> {
    let gust = vec2<f32>(gust_at(place, false, false));
    let aside = gust.y * (GUSTY / 1023.0);
    return vec3<f32>(mix(1.0, gust.x * view.wind.about.y, GUSTY), sqrt(1.0 - aside * aside), aside);
}
/// The same as in wind.rs.
const GUSTY = 0.6;

/// What the wind does to a plant with a phase, 2047 for the most: its stem, its branches and its leaves.
fn wind_at(phase: u32, gust: i32, slow: bool, before: bool) -> vec3<i32> {
    let number = (phase & 63u) + select(0u, 64u, slow);
    var words = vec3<i32>(0);
    if before { words = view.wind_before.phases[number].xyz; } else { words = view.wind.phases[number].xyz; }
    let low = (words << vec3<u32>(16u)) >> vec3<u32>(16u);
    let high = words >> vec3<u32>(16u);
    // In a breeze it sways a little and slowly, and the stronger the gust the more it has of the quick swaying of a storm.
    return vec3<i32>(low.x * gust, high.x * (2047 - gust) + low.y * gust, high.y * (2047 - gust) + low.z * gust) >> vec3<u32>(11u);
}
