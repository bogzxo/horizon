// cover.wgsl: whether the sky is above a place, by a map of the highest thing above each cell around the camera, and of the water
// there. cover.rs says what is in it and answers the same question for the processor. Also what water does to a colour, which grass shares with all other
// surfaces. Goes into modules that have a `view` and a `cover_map`.

/// Cells of a level each way. The finer level lies in the upper half of the texture. A cell of the other is this much larger.
const COVER_SIDE = 128;
const COVER_COARSER = 4.0;
/// Metres below what covers a place where it begins to be dry, and over how many more it gets so.
const COVER_BELOW = 0.3;
const COVER_SOFT = 0.3;
/// Metres below the surface of a water over which it gets dry. Rain ends there, so the bed of a puddle is as dry as that of a lake.
const COVER_WATER = 0.1;
/// For what asks about roofs alone, such as the surface of a water, which isn't below itself.
const NO_WATER = 1.0e9;

fn open_in(cell: vec2<i32>, level: i32, height: f32, depth_from: f32) -> f32 {
    let at = (cell & vec2<i32>(COVER_SIDE - 1)) + vec2<i32>(0, level * COVER_SIDE);
    let above = textureLoad(cover_map, at, 0).xy;
    return min(1.0 - smoothstep(COVER_BELOW, COVER_BELOW + COVER_SOFT, above.x - height), 1.0 - smoothstep(0.0, COVER_WATER, above.y - depth_from));
}
/// Each of the four cells around a place answers for itself, so a roof has a soft edge wherever its height lies. A slope is no
/// cover for itself, though the next cell of it lies higher, by `climbs` metres for each metre. Water is level, so how deep a place
/// lies counts from `depth_from` as it is.
fn open_on(place: vec3<f32>, climbs: f32, level: i32, per_metre: f32, depth_from: f32) -> f32 {
    let at = place.xz * per_metre - 0.5;
    let low = floor(at);
    let f = at - low;
    let cell = vec2<i32>(low);
    let height = place.y + climbs / per_metre;
    let near = mix(open_in(cell, level, height, depth_from), open_in(cell + vec2<i32>(1, 0), level, height, depth_from), f.x);
    let far = mix(open_in(cell + vec2<i32>(0, 1), level, height, depth_from), open_in(cell + vec2<i32>(1, 1), level, height, depth_from), f.x);
    return mix(near, far, f.y);
}
/// 1 for a place in the world with nothing above it, 0 for one below a roof or below water. The finer level goes over into the
/// coarser one long before its edge, where cells come in that nobody has asked about yet. Beyond both everything is open.
fn open_to_sky(place: vec3<f32>, climbs: f32) -> f32 {
    return open_from(place, climbs, place.y);
}
fn open_from(place: vec3<f32>, climbs: f32, depth_from: f32) -> f32 {
    let reach = view.weather.cover_reach;
    if reach <= 0.0 { return 1.0; }
    let away = abs(place.xz - view.weather.cover_at);
    let far = max(away.x, away.y) / reach;
    let coarse = smoothstep(0.75, 1.0, far);
    let gone = smoothstep(0.75, 1.0, far / COVER_COARSER);
    var open = gone;
    if coarse < 1.0 { open += (1.0 - coarse) * open_on(place, climbs, 0, view.weather.cover_scale, depth_from); }
    if coarse > 0.0 && gone < 1.0 { open += (coarse - gone) * open_on(place, climbs, 1, view.weather.cover_scale / COVER_COARSER, depth_from); }
    return open;
}

/// The part of the light that a surface full of water keeps in. See trial.rs.
const TRIAL_WET_DARK = 0.6;
/// A colour with so much water in it, from 0 to 1. Light goes to and fro in there, so dark colours lose more of it than light ones.
fn soaked_color(color: vec3<f32>, soaked: f32) -> vec3<f32> {
    let kept = TRIAL_WET_DARK * soaked;
    return color * (1.0 - kept) / (1.0 - kept * clamp(color, vec3<f32>(0.0), vec3<f32>(1.0)));
}
