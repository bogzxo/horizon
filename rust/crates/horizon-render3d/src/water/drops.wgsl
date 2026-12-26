// drops.wgsl (water): rings that drops of rain leave on water, worked out for each pixel. Nothing is simulated and nothing is kept.
// Goes after cover.wgsl, which knows what lies under a roof.
//
// Squares lie over the water in layers that are turned against each other. In each square a drop falls again and again, each time
// at another place, and its ring goes out before it reaches the side of the square. So a pixel only asks its own square of each
// layer. How hard it rains is the share of drops that really fall.
/// See weather.rs. One texel in a world without rain.
@group(0) @binding(33) var cover_map: texture_2d<f32>;

const DROP_LAYERS = 4u;
/// Metres along the side of a square.
const DROP_SQUARE = 0.5;
/// Seconds that a ring lasts, and metres that it gets wider in one. The smallest waves on water are no slower than this.
const DROP_LASTS = 0.6;
const DROP_FAST = 0.2;
/// Metres from the middle of a ring to its crest when it begins, from the crest to where it ends, and how steep it is then.
const DROP_FIRST = 0.015;
const DROP_WIDE = 0.032;
const DROP_STEEP = 0.35;
/// The mean square of all these slopes in the strongest rain, added up by numbers over a large surface.
const DROP_SPREAD = 0.00157;
/// So far a drop may fall from the middle of its square, in squares.
const DROP_ROOM = 0.5 - (DROP_FIRST + DROP_FAST * DROP_LASTS + DROP_WIDE) / DROP_SQUARE;

fn drop_number(v: u32) -> u32 {
    let state = v * 747796405u + 2891336453u;
    let word = ((state >> ((state >> 28u) + 4u)) ^ state) * 277803737u;
    return (word >> 22u) ^ word;
}

/// How the rings lean the surface along x and z at a place of the world, for a pixel that is `wide` metres across. In z the mean
/// square of what such a pixel can't show, so far water gets duller in the rain.
fn drops_at(p: vec3<f32>, wide: f32) -> vec3<f32> {
    if view.weather.rain <= 0.0 { return vec3<f32>(0.0); }
    // Fewer drops come in below the edge of a roof, and none behind it. The surface isn't below its own
    // water, though the troughs of its waves lie under its height at rest.
    let rain = view.weather.rain * open_from(p, 0.0, NO_WATER);
    if rain <= 0.0 { return vec3<f32>(0.0); }
    let place = p.xz;
    let shown = 1.0 - smoothstep(0.01, 0.03, wide);
    var slope = vec2<f32>(0.0);
    for (var layer = 0u; layer < DROP_LAYERS && shown > 0.0; layer++) {
        let by = vec2<f32>(cos(f32(layer) * 1.1), sin(f32(layer) * 1.1));
        let at = vec2<f32>(by.x * place.x + by.y * place.y, by.x * place.y - by.y * place.x) / DROP_SQUARE + f32(layer) * vec2<f32>(0.37, 0.61);
        let square = vec2<u32>(vec2<i32>(floor(at)));
        let own = drop_number(square.x + drop_number(square.y + drop_number(layer)));
        let time = view.weather.seconds / DROP_LASTS + f32(own & 0xffffu) / 65536.0;
        let age = fract(time);
        let this_one = drop_number(own ^ u32(time));
        if f32(this_one >> 20u) >= rain * 4096.0 { continue; }
        let fell = (vec2<f32>(f32(this_one & 1023u), f32((this_one >> 10u) & 1023u)) / 1023.0 * 2.0 - 1.0) * DROP_ROOM;
        let away = (fract(at) - 0.5 - fell) * DROP_SQUARE;
        let far = length(away);
        let on_ring = (far - DROP_FIRST - DROP_FAST * DROP_LASTS * age) / DROP_WIDE;
        let inside = max(1.0 - on_ring * on_ring, 0.0);
        let left = 1.0 - age;
        let steep = away * (DROP_STEEP * left * sqrt(left) * sin(5.0265 * on_ring) * inside * inside / max(far, 1.0e-4));
        slope += vec2<f32>(by.x * steep.x - by.y * steep.y, by.y * steep.x + by.x * steep.y);
    }
    return vec3<f32>(slope * shown, DROP_SPREAD * rain * (1.0 - shown * shown));
}
