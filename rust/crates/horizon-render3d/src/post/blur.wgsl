// blur.wgsl: motion blur, from the motion of each pixel that the antialiasing already has. So whatever moves is blurred for
// itself: a figure by each of its bones, a leaf by the wind, and all of it by the camera. After McGuire 2012 and Jimenez 2014.
// Put it after lens.wgsl.
//
// cs_blur_tiles keeps the longest motion in every 16 by 16 pixels. cs_blur asks the tiles around for the longest motion that
// can reach it and collects light along that and along its own. A place in front of something counts where it has moved over
// it, and one behind only where that itself moves, so what stands still keeps its edges.

@group(0) @binding(5) var motion: texture_2d<u32>;
@group(0) @binding(6) var tiles: texture_2d<u32>;
@group(0) @binding(9) var written: texture_storage_2d<rgba16float, write>;
@group(0) @binding(11) var written_tiles: texture_storage_2d<r32uint, write>;

const TILE: u32 = 16u;
/// Below this many pixels nobody sees any blur.
const LEAST: f32 = 0.75;
/// A place to collect from for every so many pixels of the way, and how many at least and at most.
const APART: f32 = 2.5;
const FEWEST: f32 = 4.0;
const MOST: f32 = 14.0;

/// The way that a pixel goes while the shutter is open, in pixels.
fn way_at(pixel: vec2<u32>) -> vec2<f32> {
    let way = unpack2x16float(textureLoad(motion, source_pixel(pixel), 0).x) * lens.shutter / lens.pixel_size;
    let far = length(way);
    // Also what is no number.
    if !(far < 1.0e5) { return vec2<f32>(0.0); }
    return way * min(lens.longest / max(far, 1.0e-6), 1.0);
}

var<workgroup> ways: array<vec2<f32>, 64>;

/// Every second pixel each way speaks for its tile.
@compute @workgroup_size(8, 8)
fn cs_blur_tiles(
    @builtin(workgroup_id) group: vec3<u32>,
    @builtin(local_invocation_id) local: vec3<u32>,
    @builtin(local_invocation_index) index: u32,
) {
    let odd = vec2<u32>((local.y ^ lens.frame) & 1u, (local.x ^ (lens.frame >> 1u)) & 1u);
    let at = min(group.xy * TILE + local.xy * 2u + odd, vec2<u32>(round(1.0 / lens.pixel_size)) - 1u);
    ways[index] = way_at(at);
    workgroupBarrier();
    if index != 0u { return; }
    var most = vec2<f32>(0.0);
    for (var i = 0u; i < 64u; i++) {
        if dot(ways[i], ways[i]) > dot(most, most) { most = ways[i]; }
    }
    textureStore(written_tiles, group.xy, vec4<u32>(pack2x16float(most), 0u, 0u, 0u));
}

/// From the tiles around. A group is a quarter of one.
var<workgroup> around: array<vec2<f32>, 25>;

/// 1 where `a` is at most as far away as `b`, and less the farther it is behind.
fn in_front(a: f32, b: f32) -> f32 { return clamp(1.0 - (a - b) / (0.03 * min(a, b) + 0.01), 0.0, 1.0); }
/// How much of a way of this length goes past a place so far from its middle.
fn passes_by(away: f32, long: f32) -> f32 { return clamp(1.0 - away / max(long, 1.0e-3), 0.0, 1.0); }

@compute @workgroup_size(8, 8)
fn cs_blur(
    @builtin(workgroup_id) group: vec3<u32>,
    @builtin(global_invocation_id) id: vec3<u32>,
    @builtin(local_invocation_index) index: u32,
) {
    let count = vec2<i32>(textureDimensions(tiles));
    if index < 25u {
        let beside = vec2<i32>(i32(index % 5u), i32(index / 5u)) - 2;
        let at = vec2<i32>(group.xy / 2u) + beside;
        var way = vec2<f32>(0.0);
        if all(at >= vec2<i32>(0)) && all(at < count) {
            way = unpack2x16float(textureLoad(tiles, at, 0).x);
            // Half of the way lies to each side. What can't come as far as this tile doesn't count.
            let gap = vec2<f32>(max(abs(beside) - 1, vec2<i32>(0))) * f32(TILE);
            if any(abs(way) * 0.5 < gap) { way = vec2<f32>(0.0); }
        }
        around[index] = way;
    }
    workgroupBarrier();
    let size = textureDimensions(written);
    if any(id.xy >= size) { return; }
    let own = textureLoad(picture, id.xy, 0);
    var most = vec2<f32>(0.0);
    for (var i = 0u; i < 25u; i++) {
        if dot(around[i], around[i]) > dot(most, most) { most = around[i]; }
    }
    let far = length(most);
    if !(far >= LEAST) {
        textureStore(written, id.xy, own);
        return;
    }
    let way = way_at(id.xy);
    let long = length(way) * 0.5;
    let here = metres_at(id.xy);
    // Steps that begin a little further in each pixel leave no copies of an edge beside each other. The pattern stays where it is
    // from frame to frame, so nothing flickers.
    let shift = fract(52.9829189 * fract(dot(vec2<f32>(id.xy), vec2<f32>(0.06711056, 0.00583715)))) - 0.5;
    let steps = u32(clamp(ceil(far / APART), FEWEST, MOST));
    let last = vec2<f32>(size) - 1.0;
    // Where a pixel itself hardly moves, all places lie on the way of what goes past it.
    let own_too = long > LEAST;
    var weights = 1.0 / max(long, 1.0);
    var sum = own.rgb * weights;
    for (var i = 0u; i < steps; i++) {
        let share = (f32(i) + 0.5 + shift * 0.9) / f32(steps) - 0.5;
        let along = select(most, way, own_too && (i & 1u) == 1u);
        let at = vec2<f32>(id.xy) + along * share;
        // A mirror at the edge of the picture would show there what isn't on it.
        if any(at < vec2<f32>(0.0)) || any(at > last) { continue; }
        let pixel = vec2<u32>(at + 0.5);
        let away = length(along * share);
        let there = metres_at(pixel);
        let its = length(way_at(pixel)) * 0.5;
        let weight = in_front(there, here) * passes_by(away, its) + in_front(here, there) * passes_by(away, long)
            + 2.0 * f32(away <= min(its, long) * 0.95);
        sum += textureLoad(picture, pixel, 0).rgb * weight;
        weights += weight;
    }
    textureStore(written, id.xy, vec4<f32>(sum / weights, own.a));
}
