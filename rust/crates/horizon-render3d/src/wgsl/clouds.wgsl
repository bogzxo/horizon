// clouds.wgsl: the layer of clouds over the land, and what it leaves of the sun at a place. The sky draws the same layer, so a
// cloud and its shadow belong together. `Clouds` of horizon-nature says where it is and holds the same numbers. Goes into
// modules that have a `view`.

/// The number from which on there is a cloud, with a cover of 0 and of 1, and over how much more it gets thick.
const CLOUD_EDGE = vec2<f32>(0.80, 0.05);
const CLOUD_SOFT = 0.16;
/// How far each layer of the pattern is pushed aside by the one before, or it would look like a carpet.
const CLOUD_PUSH = 0.7;
/// For each cell towards the wind, how much farther into the front.
const CLOUD_FRONT = 0.186;
/// The cloud cover at which the leading edge of the shelf cloud of a storm front is right above the camera, and the one at which it
/// begins to rise from the horizon.
const SHELF_CLOUD_COVER = vec2<f32>(0.95, 0.60);
/// Metres upwind of the camera to the trailing edge of the shelf cloud, below which the horizon stays bright. Heavy rain moves it
/// so much farther away that there is no bright horizon.
const SHELF_CLOUD_END = 3300.0;
const SHELF_CLOUD_END_IN_RAIN = 25000.0;
/// The cloud cover at which the near edge of the shelf cloud that leaves after the rain is right above the camera, and how many
/// metres it is downwind when no clouds are left.
const SHELF_CLOUD_EXIT = vec2<f32>(0.95, 5700.0);
/// Below this height in the sky, as a sine, the pattern of the clouds keeps its proportions. A flat layer would be pulled apart
/// sideways there until only lines are left of it. How far away a cloud is taken to be goes on to a lower one.
const CLOUD_MIN_ELEVATION = 0.50;
const CLOUD_MIN_ELEVATION_FOR_DISTANCE = 0.30;
const CLOUD_TILT = 0.015;

/// Two random numbers from 0 to 1 for a corner of the pattern, which repeats after 64 cells of its largest layer.
fn cloud_corner(corner: vec2<i32>, layer: u32) -> vec2<f32> {
    let at = vec2<u32>(corner) & vec2<u32>((64u << layer) - 1u);
    var h = (at.x | (at.y << 12u) | (layer << 24u)) * 0x9E3779B1u;
    h ^= h >> 15u;
    h *= 0x85EBCA77u;
    h ^= h >> 13u;
    h *= 0xC2B2AE3Du;
    h ^= h >> 16u;
    return vec2<f32>(vec2<u32>(h & 0xffffu, h >> 16u)) / 65535.0;
}
fn cloud_noise(place: vec2<f32>, layer: u32) -> vec2<f32> {
    let low = floor(place);
    let part = place - low;
    let f = part * part * part * (part * (part * 6.0 - 15.0) + 10.0);
    let at = vec2<i32>(low);
    let near = mix(cloud_corner(at, layer), cloud_corner(at + vec2<i32>(1, 0), layer), f.x);
    let far = mix(cloud_corner(at + vec2<i32>(0, 1), layer), cloud_corner(at + vec2<i32>(1, 1), layer), f.x);
    return mix(near, far, f.y);
}
/// How much cloud there is at a place, given in cells, from 0 to 1 and 0.5 on average. The last of the layers comes in bit by
/// bit, at most 6.
fn cloud_field(place: vec2<f32>, layers: f32) -> f32 {
    var at = place;
    var sum = 0.0;
    var all = 0.0;
    var part = 0.5;
    for (var layer = 0u; layer < 6u; layer++) {
        let counts = part * clamp(layers - f32(layer), 0.0, 1.0);
        if counts <= 0.0 { break; }
        let found = cloud_noise(at, layer);
        sum += counts * found.x;
        all += counts;
        part *= 0.5;
        at = at * 2.0 + (found.yx - 0.5) * CLOUD_PUSH;
    }
    return sum / max(all, 1.0e-4);
}
/// A pattern four times as wide, from 0 to 1, that gives the clouds heavy parts and light ones. It repeats with the other.
fn cloud_mass(place: vec2<f32>) -> f32 {
    let at = place * 0.25;
    let low = floor(at);
    let part = at - low;
    let f = part * part * (3.0 - 2.0 * part);
    let a = vec2<i32>(low);
    let near = mix(cloud_corner(a & vec2<i32>(15), 7u).x, cloud_corner((a + vec2<i32>(1, 0)) & vec2<i32>(15), 7u).x, f.x);
    let far = mix(cloud_corner((a + vec2<i32>(0, 1)) & vec2<i32>(15), 7u).x, cloud_corner((a + 1) & vec2<i32>(15), 7u).x, f.x);
    return mix(near, far, f.y);
}
/// The storm front so many metres upwind of the camera: the cloud cover, the density of the shelf cloud, metres behind its leading
/// edge, and how much of the bright horizon behind it is seen. While clouds come there are more of them upwind. Above the camera it
/// is what the weather says, and so is the light. `field` and `mass` make the edges uneven. When the ground is wet the storm is
/// passing, so the sky clears from upwind, and once the rain is over the shelf cloud moves off downwind.
struct CloudFront { cover: f32, shelf: f32, behind: f32, strip: f32 }
fn cloud_front(ahead: f32, field: f32, mass: f32) -> CloudFront {
    let cover = view.clouds.cover;
    // Fair cumulus advects in world space. A front centred on the eye
    // would carry a clear patch of ground along with the camera.
    var front = 1.0;
    if (view.flags & VIEW_LANDSCAPE_SKY) != 0u {
        front = smoothstep(0.40, 0.55, cover) + smoothstep(0.0, 0.1, max(view.clouds.heavy, view.weather.wetness));
        if front == 0.0 { return CloudFront(cover, 0.0, 0.0, 0.0); }
    }
    let comes = min(front, 1.0) * (1.0 - 2.0 * smoothstep(0.3, 0.8, view.weather.wetness));
    let evenly = clamp(cover + 1.8 * cover * (1.0 - cover) * tanh(clamp(ahead * view.clouds.per_metre * CLOUD_FRONT, -8.0, 8.0)) * comes, 0.0, 1.0);
    let there = max(comes, 0.0) * smoothstep(SHELF_CLOUD_COVER.y - 0.05, SHELF_CLOUD_COVER.y + 0.08, cover);
    // Without a gap in the clouds nothing has passed yet.
    let goes = max(-comes, 0.0) * (1.0 - view.clouds.heavy) * smoothstep(0.05, 0.3, cover) * (1.0 - smoothstep(0.92, 1.0, cover));
    let uneven = (field - 0.5) * 3200.0 + (mass - 0.5) * 2200.0;
    if goes > 0.0 {
        let gone = SHELF_CLOUD_EXIT.y * (SHELF_CLOUD_EXIT.x - cover) / SHELF_CLOUD_EXIT.x;
        let left = smoothstep(-500.0, 900.0, uneven - ahead - gone) * goes;
        // Its back is not darker than the rest of it, as the edge that comes is.
        return CloudFront(clamp(evenly + 0.5 * left, 0.0, 1.0), left, 1.0e6, 0.0);
    }
    if there <= 0.0 { return CloudFront(evenly, 0.0, 0.0, 0.0); }
    let metres = ahead + uneven;
    let edge = SHELF_CLOUD_END * (SHELF_CLOUD_COVER.x - cover) / (SHELF_CLOUD_COVER.x - SHELF_CLOUD_COVER.y);
    let end = SHELF_CLOUD_END + SHELF_CLOUD_END_IN_RAIN * view.clouds.heavy;
    let strip = smoothstep(-250.0, 350.0, metres - end);
    let shelf = smoothstep(-500.0, 900.0, metres - edge) * (1.0 - strip) * there;
    return CloudFront(clamp(evenly * (1.0 - 0.8 * strip * there) + 0.5 * shelf, 0.0, 1.0), shelf, max(metres - edge, 0.0), strip * there);
}
fn cloud_edge(cover: f32) -> f32 { return mix(CLOUD_EDGE.x, CLOUD_EDGE.y, cover); }
/// How much of the light a cloud takes that has this number, from 0 to 1.
fn cloud_dense(field: f32, cover: f32) -> f32 {
    let edge = cloud_edge(cover);
    return smoothstep(edge, edge + CLOUD_SOFT, field);
}
/// How far it is to the layer in this direction from so many metres below it, for one that keeps its proportions below `low`.
fn cloud_reach(up: f32, direction: vec3<f32>, low: f32) -> f32 {
    return up / (max(direction.y, low) + CLOUD_TILT) * exp(max(low - direction.y, 0.0) / (low + CLOUD_TILT));
}
/// What one sees of the layer from a camera-relative place in this direction. `place` is in cells and `wide` is how many metres that is
/// away in the pattern. `far` is how many metres away it is taken to be, and `ahead` how many of them go towards the wind. The
/// shadows are found the same way, so the sun is gone where a cloud is seen before it.
struct CloudSeen { place: vec2<f32>, wide: f32, far: f32, ahead: f32 }
fn cloud_seen(from_eye: vec3<f32>, direction: vec3<f32>) -> CloudSeen {
    let from_ground = from_eye + view.camera_pos;
    let up = max(view.clouds.height - from_ground.y, 50.0);
    let level = max(length(direction.xz), 1.0e-4);
    let way = direction.xz / level;
    let wide = cloud_reach(up, direction, CLOUD_MIN_ELEVATION);
    let far = cloud_reach(up, direction, CLOUD_MIN_ELEVATION_FOR_DISTANCE);
    let across = way * wide * min(level, sqrt(1.0 - CLOUD_MIN_ELEVATION * CLOUD_MIN_ELEVATION));
    let away = from_eye.xz + way * far * min(level, sqrt(1.0 - CLOUD_MIN_ELEVATION_FOR_DISTANCE * CLOUD_MIN_ELEVATION_FOR_DISTANCE));
    return CloudSeen((from_ground.xz + across) * view.clouds.per_metre - view.clouds.gone, wide, far, dot(away, view.clouds.from_wind));
}

/// What the sun has at a camera-relative place, for 1 on average. The light of the sun already is that of the average, so that light
/// probes and what is far away have it too.
fn sun_past_clouds(p: vec3<f32>, to_sun: vec3<f32>) -> f32 {
    if view.clouds.cover <= 0.0 { return 1.0; }
    // The sun is so wide that nothing smaller than this has a shadow on the ground.
    let seen = cloud_seen(p, to_sun);
    let field = cloud_field(seen.place, 3.0);
    return mix(1.0, view.clouds.thin, cloud_dense(field, cloud_front(seen.ahead, field, 0.5).cover)) * view.clouds.gain;
}
