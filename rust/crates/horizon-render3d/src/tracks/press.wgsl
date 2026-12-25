// press.wgsl (tracks): a step of the ground's memory. Grass rises again, new snow fills prints, and what pressed on the ground
// since the last step is put in. Goes after tracks.wgsl, whose `tracks_map` holds the last step here, while `tracks` already
// says where the square is now. What has come into the square begins fresh.
struct Press {
    at: vec2<f32>, wide: f32, height: f32,      // from the lowest cell in cells, along x and z, and metres in the world
    grass: f32, snow: f32, pad: vec2<f32>,
}
struct Now {
    before: vec2<i32>,                          // the lowest cell in the last step
    count: u32, fresh: u32,                     // how many press, and whether nothing of the last step counts
    rises: f32, fills: f32, pad: vec2<f32>,     // how much goes away by itself
    low: vec2<f32>, high: vec2<f32>,            // around all that press, in cells
    all: array<Press, 32>,
}
@group(0) @binding(0) var<uniform> now: Now;
@group(0) @binding(1) var<uniform> tracks: Tracks;
@group(0) @binding(2) var tracks_map: texture_2d<f32>;
@group(0) @binding(3) var next_tracks: texture_storage_2d<rgba8unorm, write>;

@compute @workgroup_size(8, 8)
fn cs_tracks(@builtin(global_invocation_id) id: vec3<u32>) {
    let place = (vec2<i32>(id.xy) - tracks.first) & vec2<i32>(TRACKS_SIDE - 1);
    let before = tracks.first + place - now.before;
    var kept = vec4<f32>(0.0);
    if now.fresh == 0u && all(before >= vec2<i32>(0)) && all(before < vec2<i32>(TRACKS_SIDE)) {
        kept = textureLoad(tracks_map, vec2<i32>(id.xy), 0);
        kept.x = max(kept.x - now.rises, 0.0);
        kept.y = max(kept.y - now.fills, 0.0);
    }
    let p = vec2<f32>(place) + 0.5;
    if now.count > 0u && all(p >= now.low) && all(p <= now.high) {
        for (var i = 0u; i < min(now.count, 32u); i++) {
            let one = now.all[i];
            let to = p - one.at;
            let away = length(to) / one.wide;
            if away >= 1.0 { continue; }
            if !is_near(kept.z, one.height) { kept = vec4<f32>(0.0); }
            let deep = 1.0 - smoothstep(0.6, 1.0, away);
            if deep * one.grass > kept.x {
                kept.x = deep * one.grass;
                kept.w = fract(atan2(to.y, to.x) / TRACK_TURN);
            }
            kept.y = max(kept.y, deep * one.snow);
            kept.z = height_code(one.height);
        }
    }
    textureStore(next_tracks, id.xy, kept);
}
