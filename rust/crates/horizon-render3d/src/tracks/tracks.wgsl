// tracks.wgsl: what the ground remembers of whoever went over it. A square of cells around the camera holds how far grass is
// trodden down and how far snow is pressed in. mod.rs says how it goes along. Goes into modules that have a uniform `tracks` and a
// texture `tracks_map`.
//
// A cell keeps its texel wherever the camera is: x is the grass, y the snow, z the height at which it happened, and w the way
// from the middle of what pressed, in which grass lies.
struct Tracks {
    first: vec2<i32>,       // the lowest cell of the square, in cells of the world
    is_there: u32, pad: u32,
}

const TRACKS_SIDE = 512;
const TRACK_CELL = 0.125;
/// Metres after which heights begin again.
const TRACK_HEIGHTS = 32.0;
/// Metres up to which a print belongs to a place above or below it. So steps on a bridge leave nothing under it.
const TRACK_NEAR = 0.75;
const TRACK_TURN = 6.2831853;

struct Track {
    grass: f32,             // 0 for grass that stands, 1 for grass that lies
    snow: f32,              // 0 for snow as it fell, 1 where it is pressed in to the ground
    away: vec2<f32>,        // where grass lies along x and z, as long as `grass`
}

fn height_code(height: f32) -> f32 {
    return f32(u32(round(fract(height / TRACK_HEIGHTS) * 256.0)) & 255u) / 255.0;
}
fn is_near(code: f32, height: f32) -> bool {
    let off = fract(code * 255.0 / 256.0 - height / TRACK_HEIGHTS + 0.5) - 0.5;
    return abs(off) * TRACK_HEIGHTS < TRACK_NEAR;
}

/// What a cell of the world holds for somebody at this height.
fn track_in(cell: vec2<i32>, height: f32) -> vec4<f32> {
    let at = cell - tracks.first;
    if tracks.is_there == 0u || any(at < vec2<i32>(0)) || any(at >= vec2<i32>(TRACKS_SIDE)) { return vec4<f32>(0.0); }
    let kept = textureLoad(tracks_map, cell & vec2<i32>(TRACKS_SIDE - 1), 0);
    if !is_near(kept.z, height) { return vec4<f32>(0.0); }
    // Towards the border they fade, so that none goes out all at once.
    let far = abs(vec2<f32>(at) / f32(TRACKS_SIDE / 2) - 1.0);
    let shows = 1.0 - smoothstep(0.8, 0.97, max(far.x, far.y));
    let turn = kept.w * TRACK_TURN;
    return vec4<f32>(kept.xy, kept.x * vec2<f32>(cos(turn), sin(turn))) * shows;
}

/// Of the cell around a place in the world. One read, enough for a blade.
fn track_at(place: vec3<f32>) -> Track {
    let one = track_in(vec2<i32>(floor(place.xz / TRACK_CELL)), place.y);
    return Track(one.x, one.y, one.zw);
}

/// Between the cells around a place in the world, for what is seen as one surface.
fn smooth_track_at(place: vec3<f32>) -> Track {
    let at = place.xz / TRACK_CELL - 0.5;
    let low = floor(at);
    let f = at - low;
    let cell = vec2<i32>(low);
    let near = mix(track_in(cell, place.y), track_in(cell + vec2<i32>(1, 0), place.y), f.x);
    let far = mix(track_in(cell + vec2<i32>(0, 1), place.y), track_in(cell + vec2<i32>(1, 1), place.y), f.x);
    let one = mix(near, far, f.y);
    return Track(one.x, one.y, one.zw);
}
