// focus.wgsl: depth of field. Each point that isn't in focus becomes a disc, or a shape with as many sides as the lens has
// blades, whose size follows from focal length, aperture and distance as in a camera with 35 mm film.
//
// cs_focus_half makes a picture of half the size with the blur of each pixel, two smaller ones of it, and for tiles of 8 by 8
// pixels the largest blur in them. cs_focus_gather collects for each pixel the discs that reach it: those behind the focus,
// which spare what is sharp in front of them, and those in front of it, which lie over everything. cs_focus_lay puts both on
// the sharp picture. After lens.wgsl.
//
// Glass has no depth of its own here, so a pane is as sharp as what is seen through it.

@group(0) @binding(5) var half_picture: texture_2d<f32>;              // light, and the blur as a radius in its pixels, below 0 in front
@group(0) @binding(6) var tiles: texture_2d<u32>;
@group(0) @binding(7) var behind: texture_2d<f32>;
@group(0) @binding(8) var before: texture_2d<f32>;                    // times its share, which is in alpha
@group(0) @binding(9) var written: texture_storage_2d<rgba16float, write>;
@group(0) @binding(10) var written_too: texture_storage_2d<rgba16float, write>;
@group(0) @binding(11) var written_tiles: texture_storage_2d<r32uint, write>;
@group(0) @binding(12) var<storage, read> adapted: Adapted;
@group(0) @binding(13) var written_fours: texture_storage_2d<rgba16float, write>;
@group(0) @binding(14) var written_sixteens: texture_storage_2d<rgba16float, write>;

/// Nothing counts as brighter than this many whites, or a lamp far out of focus would be a disc as bright as the sun.
const GLINT: f32 = 64.0;
const PI: f32 = 3.14159265;
/// The discs are collected from the middle and three rings with 8, 16 and 24 places. Each place stands for an equal part of the disc if
/// the middle reaches out to 1 / 7 of its radius and the rings are 2 / 7 wide, so they lie at 2, 4 and 6 / 7 of it.
const PLACES: f32 = 49.0;
const RINGS: f32 = 3.5;

/// The radius of the blur in pixels of the whole picture, below 0 for what lies in front of the focus.
fn blur_of(metres: f32) -> f32 { return clamp(lens.spread * (1.0 - lens.focus / metres), -lens.widest, lens.widest); }

/// Light and blur of the group, then of four of them together, and then of sixteen.
var<workgroup> cells: array<vec4<f32>, 64>;
var<workgroup> fours: array<vec4<f32>, 16>;

/// Four become one, and those that are more out of focus count more, or what is sharp would get into the discs around it.
fn together(a: vec4<f32>, b: vec4<f32>, c: vec4<f32>, d: vec4<f32>) -> vec4<f32> {
    let weights = abs(vec4<f32>(a.a, b.a, c.a, d.a)) + 0.01;
    return (a * weights.x + b * weights.y + c * weights.z + d * weights.w) / dot(weights, vec4<f32>(1.0));
}

@compute @workgroup_size(8, 8)
fn cs_focus_half(
    @builtin(workgroup_id) group: vec3<u32>,
    @builtin(global_invocation_id) id: vec3<u32>,
    @builtin(local_invocation_index) index: u32,
) {
    let whole = textureDimensions(picture);
    var lights: array<vec3<f32>, 4>;
    var each: vec4<f32>;
    for (var i = 0u; i < 4u; i++) {
        let at = min(id.xy * 2u + vec2<u32>(i & 1u, i >> 1u), whole - 1u);
        lights[i] = textureLoad(picture, at, 0).rgb;
        each[i] = blur_of(metres_at(at));
    }
    // What is nearest says how much, and pixels that are as much out of focus make up the light. A mean over the edge of a sharp
    // thing would draw its colour out into what is behind it.
    let blur = min(min(each.x, each.y), min(each.z, each.w));
    let weights = clamp(1.0 - abs(each - blur) / (2.0 + 0.5 * abs(blur)), vec4<f32>(0.0), vec4<f32>(1.0)) + 1.0e-4;
    let light = (lights[0] * weights.x + lights[1] * weights.y + lights[2] * weights.z + lights[3] * weights.w)
        / dot(weights, vec4<f32>(1.0));
    let most_light = vec3<f32>(GLINT / max(adapted.exposure, 1.0e-9));
    let cell = vec4<f32>(min(light, most_light), blur * 0.5);
    // One outside of the picture goes nowhere.
    textureStore(written, id.xy, cell);
    cells[index] = cell;
    workgroupBarrier();
    if index < 16u {
        let at = vec2<u32>(index & 3u, index >> 2u);
        let first = at.y * 16u + at.x * 2u;
        let four = together(cells[first], cells[first + 1u], cells[first + 8u], cells[first + 9u]);
        textureStore(written_fours, group.xy * 4u + at, four);
        fours[index] = four;
    }
    workgroupBarrier();
    if index < 4u {
        let at = vec2<u32>(index & 1u, index >> 1u);
        let first = at.y * 8u + at.x * 2u;
        let all = together(fours[first], fours[first + 1u], fours[first + 4u], fours[first + 5u]);
        textureStore(written_sixteens, group.xy * 2u + at, all);
    }
    if index != 0u { return; }
    var most = vec2<f32>(0.0);
    for (var i = 0u; i < 64u; i++) { most = max(most, vec2<f32>(cells[i].a, -cells[i].a)); }
    textureStore(written_tiles, group.xy, vec4<u32>(pack2x16float(most), 0u, 0u, 0u));
}

/// How far the opening reaches at this angle, for 1 in the direction of a corner.
fn opening(angle: f32) -> f32 {
    if lens.blades < 5.0 { return 1.0; }
    let half_side = PI / lens.blades;
    let turned = angle + 0.3;
    return cos(half_side) / cos(turned - 2.0 * half_side * floor(turned / (2.0 * half_side)) - half_side);
}

/// The largest blur behind and in front of the focus that can reach the tile.
var<workgroup> found: array<vec2<f32>, 81>;

@compute @workgroup_size(8, 8)
fn cs_focus_gather(
    @builtin(workgroup_id) group: vec3<u32>,
    @builtin(global_invocation_id) id: vec3<u32>,
    @builtin(local_invocation_index) index: u32,
) {
    let count = vec2<i32>(textureDimensions(tiles));
    for (var i = index; i < 81u; i += 64u) {
        let beside = vec2<i32>(i32(i % 9u), i32(i / 9u)) - 4;
        let at = vec2<i32>(group.xy) + beside;
        var here = vec2<f32>(0.0);
        if all(abs(beside) <= vec2<i32>(i32(lens.reach))) && all(at >= vec2<i32>(0)) && all(at < count) {
            here = unpack2x16float(textureLoad(tiles, at, 0).x);
            // Those that stay in their own tiles are left out.
            let gap = f32(max(max(abs(beside.x), abs(beside.y)) - 1, 0)) * 8.0;
            here = select(vec2<f32>(0.0), here, here >= vec2<f32>(gap));
        }
        found[i] = here;
    }
    workgroupBarrier();
    let size = textureDimensions(written);
    if any(id.xy >= size) { return; }
    var most = vec2<f32>(0.0);
    for (var i = 0u; i < 81u; i++) { most = max(most, found[i]); }
    let own = textureLoad(half_picture, id.xy, 0);
    let widest = max(most.x, most.y);
    if widest < 0.5 {
        textureStore(written, id.xy, vec4<f32>(own.rgb, 1.0));
        textureStore(written_too, id.xy, vec4<f32>(0.0));
        return;
    }
    let uv = (vec2<f32>(id.xy) + 0.5) / vec2<f32>(size);
    let texel = 1.0 / vec2<f32>(size);
    // Of all discs that are behind, and of all in front.
    var far = vec4<f32>(own.rgb, 1.0) * f32(own.a >= 0.0) + vec4<f32>(own.rgb, 1.0) * 1.0e-3;
    var near = vec4<f32>(0.0);
    // The part of the opening that one place stands for, times that of the whole disc.
    let share = widest * widest / PLACES;
    // Each place looks at as much as lies between two of them, or a small lamp would become 49 dots.
    let level = clamp(log2(max(widest / RINGS, 1.0)), 0.0, 2.0);
    if own.a < -0.5 { near = vec4<f32>(own.rgb, 1.0) * min(share / (own.a * own.a), 1.0); }
    for (var ring = 1u; ring < 4u; ring++) {
        let places = ring * 8u;
        let out = widest * f32(ring) / RINGS;
        for (var i = 0u; i < places; i++) {
            let angle = 2.0 * PI * (f32(i) + 0.5 * f32(ring & 1u)) / f32(places);
            let shape = opening(angle);
            let at = uv + vec2<f32>(cos(angle), sin(angle)) * out * shape * texel;
            let one = textureSampleLevel(half_picture, linear, at, level);
            let light = one.rgb;
            // Behind the focus a disc is here only as wide as this place is out of focus itself, so nothing goes over an edge
            // that is sharp.
            let back = min(one.a, abs(own.a));
            let reaches = clamp(back - out + 1.0, 0.0, 1.0) * f32(one.a > 0.0);
            far += vec4<f32>(light, 1.0) * reaches;
            let front = -one.a;
            let covers = clamp(front - out + 1.0, 0.0, 1.0) * f32(front > 0.5);
            near += vec4<f32>(light, 1.0) * covers * min(share / max(front * front, 0.25), 1.0);
        }
    }
    textureStore(written, id.xy, vec4<f32>(far.rgb / far.a, 1.0));
    let lies = clamp(near.a, 0.0, 1.0);
    textureStore(written_too, id.xy, vec4<f32>(near.rgb / max(near.a, 1.0e-4) * lies, lies));
}

/// The mean of 3 by 3 pixels, whose middle ones count twice, from four taps. It fills what the rings leave out.
fn smoothed(from_map: texture_2d<f32>, uv: vec2<f32>, texel: vec2<f32>) -> vec4<f32> {
    return (textureSampleLevel(from_map, linear, uv + texel * vec2<f32>(-0.5, -0.5), 0.0)
        + textureSampleLevel(from_map, linear, uv + texel * vec2<f32>(0.5, -0.5), 0.0)
        + textureSampleLevel(from_map, linear, uv + texel * vec2<f32>(-0.5, 0.5), 0.0)
        + textureSampleLevel(from_map, linear, uv + texel * vec2<f32>(0.5, 0.5), 0.0)) * 0.25;
}

@compute @workgroup_size(8, 8)
fn cs_focus_lay(@builtin(global_invocation_id) id: vec3<u32>) {
    let size = textureDimensions(written);
    if any(id.xy >= size) { return; }
    let sharp = textureLoad(picture, id.xy, 0);
    let uv = (vec2<f32>(id.xy) + 0.5) / vec2<f32>(size);
    let texel = 1.0 / vec2<f32>(textureDimensions(behind));
    let front = smoothed(before, uv, texel);
    // Half the size is too coarse for what is hardly out of focus.
    let share = smoothstep(0.7, 2.5, blur_of(metres_at(id.xy)));
    var light = sharp.rgb;
    if share > 0.0 { light = mix(light, smoothed(behind, uv, texel).rgb, share); }
    light = light * (1.0 - front.a) + front.rgb;
    textureStore(written, id.xy, vec4<f32>(light, sharp.a));
}
