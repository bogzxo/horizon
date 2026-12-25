// puddles.wgsl: where water stands after rain. Nobody paints puddles: the ground between them is higher by numbers that belong to
// its place in the world, and by what the map of heights in cover.wgsl knows of hollows. The fuller they are, the higher the water
// stands, so puddles begin small, grow together and dry up from their edges. Goes behind cover.wgsl and drops.wgsl.

/// How steep the ground may be, as the height of its normal: below the first no water stays, and from the second on all of it.
const STANDS = vec2<f32>(0.985, 0.997);
/// The constants with TRIAL in their names are switches, see trial.rs.
/// How far the water rises from empty to full puddles, in ground from 0 to 1. With 0.44 full ones cover about a third of it.
const TRIAL_PUDDLE_COVER = 0.44;
/// Metres from one low place to the next, more or less.
const TRIAL_PUDDLE_SIZE = 1.9;
/// From the edge of a puddle to where nothing of the ground sticks out any more, in the same measure. That is about 15 cm.
const TRIAL_PUDDLE_SHORE = 0.05;
/// How much lower a hollow lies for how it bends, in metres over square metres, and the most that this counts.
const TRIAL_PUDDLE_HOLLOW = 5.0;
const MOST_HOLLOW = 0.3;
/// What stands so much higher or lower beside a place is a wall or an edge, and says nothing about its ground.
const BESIDE = 0.5;
const TRIAL_PUDDLE_ROUGH = 0.04;
/// The part of the light that standing water keeps in.
const TRIAL_PUDDLE_DARK = 0.25;

/// A number from 0 to 1 for a corner of a grid.
fn corner_number(at: vec2<i32>) -> f32 {
    return f32(drop_number(u32(at.x) + drop_number(u32(at.y))) >> 8u) / 16777216.0;
}
/// Smooth hills from 0 to 1, one unit wide.
fn mounds(at: vec2<f32>) -> f32 {
    let low = floor(at);
    let f = at - low;
    let ease = f * f * (3.0 - 2.0 * f);
    let cell = vec2<i32>(low);
    let near = mix(corner_number(cell), corner_number(cell + vec2<i32>(1, 0)), ease.x);
    let far = mix(corner_number(cell + vec2<i32>(0, 1)), corner_number(cell + vec2<i32>(1, 1)), ease.x);
    return mix(near, far, ease.y);
}
/// How much the ground bends around a place, above 0 in a hollow, from the 16 nearest heights of the finer level. It has no
/// steps between the cells, and a slope that is even doesn't bend.
fn bends_at(place: vec3<f32>) -> f32 {
    let reach = view.weather.cover_reach;
    let away = abs(place.xz - view.weather.cover_at);
    let known = 1.0 - smoothstep(0.75, 1.0, max(away.x, away.y) / max(reach, 1.0e-3));
    if reach <= 0.0 || known <= 0.0 { return 0.0; }
    let at = place.xz * view.weather.cover_scale - 0.5;
    let low = floor(at);
    let t = at - low;
    let cell = vec2<i32>(low);
    // Weights of a cubic B-spline along x and along z, and how they bend.
    let u = 1.0 - t;
    var x = vec4<f32>(u.x * u.x * u.x, 3.0 * t.x * t.x * t.x - 6.0 * t.x * t.x + 4.0, 3.0 * u.x * u.x * u.x - 6.0 * u.x * u.x + 4.0, t.x * t.x * t.x) / 6.0;
    var z = vec4<f32>(u.y * u.y * u.y, 3.0 * t.y * t.y * t.y - 6.0 * t.y * t.y + 4.0, 3.0 * u.y * u.y * u.y - 6.0 * u.y * u.y + 4.0, t.y * t.y * t.y) / 6.0;
    var x_bends = vec4<f32>(u.x, 3.0 * t.x - 2.0, 1.0 - 3.0 * t.x, t.x);
    var z_bends = vec4<f32>(u.y, 3.0 * t.y - 2.0, 1.0 - 3.0 * t.y, t.y);
    var sum = 0.0;
    for (var row = 0; row < 4; row++) {
        for (var column = 0; column < 4; column++) {
            let there = (cell + vec2<i32>(column, row) - 1) & vec2<i32>(COVER_SIDE - 1);
            let higher = textureLoad(cover_map, there, 0).x - place.y;
            let counts = 1.0 - smoothstep(0.5 * BESIDE, BESIDE, abs(higher));
            sum += clamp(higher, -BESIDE, BESIDE) * counts * (x_bends[column] * z[row] + x[column] * z_bends[row]);
        }
    }
    return sum * view.weather.cover_scale * view.weather.cover_scale * known;
}

/// How much of a place lies under standing water, from 0 to 1. `open` is how much of the sky is above it, and `joints` is what
/// lies deeper there than all around it, from 0 to 1.
fn puddle_at(place: vec3<f32>, faces: vec3<f32>, open: f32, joints: f32) -> f32 {
    let level = smoothstep(STANDS.x, STANDS.y, faces.y);
    let full = view.weather.puddles * open;
    if level * full <= 0.0 { return 0.0; }
    let ground = 0.68 * mounds(place.xz / TRIAL_PUDDLE_SIZE) + 0.32 * mounds(place.xz / (0.37 * TRIAL_PUDDLE_SIZE) + 17.3);
    let hollow = clamp(TRIAL_PUDDLE_HOLLOW * bends_at(place), -MOST_HOLLOW, MOST_HOLLOW);
    // They get in and out of the picture slowly, however little water there is.
    let water = ground + hollow + 0.3 * joints - (1.0 - TRIAL_PUDDLE_COVER * sqrt(full));
    return level * smoothstep(0.0, TRIAL_PUDDLE_SHORE, water) * smoothstep(0.0, 0.1, full);
}
