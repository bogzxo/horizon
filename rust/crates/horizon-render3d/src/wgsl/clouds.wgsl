// clouds.wgsl: the layer of clouds over the land, and what it leaves of the sun at a place. The sky draws the same layer, so a
// cloud and its shadow belong together. `Clouds` of horizon-nature says where it is and holds the same numbers. Goes into
// modules that have a `view`.

/// The number from which on there is a cloud, with a cover of 0 and of 1, and over how much more it gets thick.
const CLOUD_EDGE = vec2<f32>(0.80, 0.05);
const CLOUD_SOFT = 0.16;
/// How far each layer of the pattern is pushed aside by the one before, or it would look like a carpet.
const CLOUD_PUSH = 0.7;
/// The sun is taken to stand at least this high, as a sine. Shadows from farther away would be nowhere near their cloud.
const CLOUD_LOWEST = 0.12;
/// For each cell towards the wind, how much farther into the front.
const CLOUD_FRONT = 0.186;
/// The cover at which the edge of the dark bank that comes with a front is right above the camera, and the one at which it begins to
/// rise from behind the horizon.
const CLOUD_BANK = vec2<f32>(0.86, 0.60);
/// Metres from the camera towards the wind to where the bank ends, with a bright strip below it. A cloudburst puts it so much farther
/// away that there is no strip.
const CLOUD_BANK_END = 7000.0;
const CLOUD_BANK_GROWS = 25000.0;
/// Below this height in the sky, as a sine, the pattern of the clouds keeps its proportions. A flat layer would be pulled apart
/// sideways there until only lines are left of it.
const CLOUD_LOW = 0.30;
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
/// How much of the sky they cover at a place in cells, how much of the dark bank there is, how far that is behind the bank's edge in
/// metres, and how much of the bright strip behind it. While clouds come there are more of them where the wind comes from, so a
/// storm has a front. Above the camera it is what the weather says, and so is the light. `field` and `mass` make the edges uneven.
/// When they go again the ground is wet, and then the sky gets clear from where the wind comes.
struct CloudFront { cover: f32, bank: f32, behind: f32, strip: f32 }
fn cloud_front(place: vec2<f32>, field: f32, mass: f32) -> CloudFront {
    let cover = view.clouds.cover;
    let here = view.camera_pos.xz * view.clouds.per_metre - view.clouds.gone;
    let ahead = dot(place - here, view.clouds.from_wind);
    let comes = 1.0 - 2.0 * smoothstep(0.3, 0.8, view.weather.wetness);
    let evenly = clamp(cover + 1.8 * cover * (1.0 - cover) * tanh(clamp(ahead * CLOUD_FRONT, -8.0, 8.0)) * comes, 0.0, 1.0);
    let there = max(comes, 0.0) * smoothstep(CLOUD_BANK.y - 0.05, CLOUD_BANK.y + 0.08, cover);
    if there <= 0.0 { return CloudFront(evenly, 0.0, 0.0, 0.0); }
    let metres = ahead / view.clouds.per_metre + (field - 0.5) * 3200.0 + (mass - 0.5) * 2200.0;
    let edge = CLOUD_BANK_END * (CLOUD_BANK.x - cover) / (CLOUD_BANK.x - CLOUD_BANK.y);
    let end = CLOUD_BANK_END + CLOUD_BANK_GROWS * view.clouds.heavy;
    let strip = smoothstep(-250.0, 350.0, metres - end);
    let bank = smoothstep(-500.0, 900.0, metres - edge) * (1.0 - strip) * there;
    return CloudFront(clamp(evenly * (1.0 - 0.8 * strip * there) + 0.5 * bank, 0.0, 1.0), bank, max(metres - edge, 0.0), strip * there);
}
fn cloud_edge(cover: f32) -> f32 { return mix(CLOUD_EDGE.x, CLOUD_EDGE.y, cover); }
/// How much of the light a cloud takes that has this number, from 0 to 1.
fn cloud_dense(field: f32, cover: f32) -> f32 {
    let edge = cloud_edge(cover);
    return smoothstep(edge, edge + CLOUD_SOFT, field);
}
/// Where a way from a camera-relative place goes through the layer, in cells. `steep` is how much it climbs for each metre.
fn cloud_place(from_eye: vec3<f32>, way: vec2<f32>, steep: f32) -> vec2<f32> {
    let from_ground = from_eye + view.camera_pos;
    let up = max(view.clouds.height - from_ground.y, 0.0);
    return (from_ground.xz + way * (up / steep)) * view.clouds.per_metre - view.clouds.gone;
}

/// Where one sees it from the camera in this direction, in cells, and how many metres away that is taken to be.
fn cloud_seen(direction: vec3<f32>) -> vec3<f32> {
    let up = max(view.clouds.height - view.camera_pos.y, 50.0);
    let level = max(length(direction.xz), 1.0e-4);
    let far = up / (max(direction.y, CLOUD_LOW) + CLOUD_TILT) * exp(max(CLOUD_LOW - direction.y, 0.0) / (CLOUD_LOW + CLOUD_TILT));
    let way = direction.xz / level * min(level, sqrt(1.0 - CLOUD_LOW * CLOUD_LOW));
    return vec3<f32>((view.camera_pos.xz + way * far) * view.clouds.per_metre - view.clouds.gone, far);
}

/// What the sun has at a camera-relative place, for 1 on average. The light of the sun already is that of the average, so that light
/// probes and what is far away have it too.
fn sun_past_clouds(p: vec3<f32>, to_sun: vec3<f32>) -> f32 {
    if view.clouds.cover <= 0.0 { return 1.0; }
    // The sun is so wide that nothing smaller than this has a shadow on the ground.
    let place = cloud_place(p, to_sun.xz, max(to_sun.y, CLOUD_LOWEST));
    let field = cloud_field(place, 3.0);
    return mix(1.0, view.clouds.thin, cloud_dense(field, cloud_front(place, field, 0.5).cover)) * view.clouds.gain;
}
