// water.wgsl: everything about a pixel of water but its depth. It finds the place on the wave, the slope there, what is seen through
// the surface, what the surface mirrors, the light on it and its foam. Goes after lighting.wgsl, clear.wgsl, fog_look.wgsl, trace.wgsl,
// boxes.wgsl, waves.wgsl, river.wgsl, cover.wgsl, drops.wgsl, flow.wgsl and the glass's tiles.wgsl and on_tiles.wgsl.
@group(0) @binding(16) var water_depth: texture_depth_2d;
/// The picture without water.
@group(0) @binding(19) var behind: texture_2d<f32>;
@group(0) @binding(20) var smooth_sampler: sampler;
/// See around.wgsl. One texel without probes.
@group(0) @binding(21) var water_around: texture_2d_array<f32>;
/// The pyramid of trace.wgsl.
@group(0) @binding(22) var near_depth: texture_2d<f32>;
@group(0) @binding(23) var with_water: texture_storage_2d<rgba16float, write>;
/// The sum that fog.wgsl made, one texel without fog.
@group(0) @binding(24) var fog_map: texture_3d<f32>;
@group(2) @binding(2) var water_air: texture_3d<f32>;
@group(0) @binding(26) var water_motion: texture_storage_2d<r32uint, write>;

const INDEX = 1.333;
const F0 = 0.0204;
/// Two layers of ripples are the table of the waves once more, smaller and turned by angles that have nothing to do with each other.
/// A shape that is made smaller in all directions keeps its slopes.
const TURN_1 = vec2<f32>(0.7986, 0.6018);
const TURN_2 = vec2<f32>(-0.3289, 0.9444);
/// Metres of water over which foam at a shore goes out, and the share of light that foam sends back.
const FOAM_DEPTH = 0.3;
/// Metres that foam reaches from something steep, such as a post or a leg, in water without waves. Waves carry it further, by twice
/// their height and by `FOAM_WASHED` at most.
const FOAM_REACH = 0.08;
const FOAM_WASHED = 0.2;
const FOAM_WHITE = 0.55;
/// The share of the sun behind the white water of a fall that comes through it.
const GOES_THROUGH = 0.3;
/// Metres over which a shadow on a fall gets lighter, and the share of light that the ground before it sends back.
const SHADOW_SOFT = 0.35;
const GROUND_SENDS = 0.25;
/// Whether any of the waters may be a river. A scene with lakes alone has a pipeline without them.
override RIVERS: bool = true;
/// Steps of a ray that a river mirrors. It lies among plants, where rays go slowly, and its ripples hide what is missing.
const RIVER_STEPS = 24u;
/// Light patterns get lost further down.
const PATTERN_DEPTH = 5.0;
/// The share of the light from the ground that must get to the eye for a pattern to begin to show, and to show all of it.
const PATTERN_SEEN = vec2<f32>(0.02, 0.06);

struct Slope { by: vec2<f32>, spread: f32, bend: f32, foam: f32 }

fn place_of(pixel: vec2<f32>, depth: f32) -> vec3<f32> {
    let at = view.inv_view_proj * vec4<f32>(pixel * view.viewport.zw * vec2<f32>(2.0, -2.0) + vec2<f32>(-1.0, 1.0), depth, 1.0);
    return at.xyz / at.w;
}
fn turned(q: vec2<f32>, by: vec2<f32>) -> vec2<f32> { return vec2<f32>(by.x * q.x - by.y * q.y, by.y * q.x + by.x * q.y); }


/// See rings.wgsl: height, speed and slope of the rings.
@group(0) @binding(32) var rings_map: texture_2d<f32>;
/// Metres of the square that has them.
const RINGS_LENGTH = 32.0;

/// Rings around what falls or swims in it, as a slope that is added to that of the waves. A ring is lost where a pixel is wider
/// than it.
fn rings_at(w: Water, q: vec2<f32>, wide: f32) -> vec2<f32> {
    if waters.has_rings == 0u { return vec2<f32>(0.0); }
    let place = (out_of_water(w, vec3<f32>(q.x, 0.0, q.y)) + w.place).xz;
    let away = abs(place - waters.rings_middle) / (0.5 * RINGS_LENGTH);
    let border = max(away.x, away.y);
    if border >= 1.0 { return vec2<f32>(0.0); }
    let slope = textureSampleLevel(rings_map, around_and_around, place / RINGS_LENGTH + waters.rings_eye, 0.0).zw;
    let share = (1.0 - smoothstep(0.85, 1.0, border)) * (1.0 - smoothstep(0.2, 1.0, wide));
    return into_water(w, vec3<f32>(slope.x, 0.0, slope.y)).xz * share;
}

/// How the surface leans at a place at rest, over a piece of it `wide` metres across. What leans to and fro within that piece makes it
/// rougher, so far water gets dull in place of flickering, and the sun lies on it as a long path.
fn slope_at(w: Water, q: vec2<f32>, wide: f32, ripples: f32) -> Slope {
    var s: Slope;
    let rings = rings_at(w, q, wide);
    s.by = rings;
    if w.table == NO_WAVES { return s; }
    let texels = wide * POINTS;
    let waves = textureSampleLevel(wave_tables, around_and_around, wave_place(w, q), w.table + 1u, log2(max(texels / w.metres, 1.0)));
    let first = textureSampleLevel(wave_tables, around_and_around, turned(q, TURN_1) / w.lengths.x + w.drifts.xy, w.table + 1u, log2(max(texels / w.lengths.x, 1.0)));
    let second = textureSampleLevel(wave_tables, around_and_around, turned(q, TURN_2) / w.lengths.y + w.drifts.zw, w.table + 1u, log2(max(texels / w.lengths.y, 1.0)));
    let back_1 = vec2<f32>(TURN_1.x, -TURN_1.y);
    let back_2 = vec2<f32>(TURN_2.x, -TURN_2.y);
    let strength = w.strengths * ripples;
    s.by = waves.xy + turned(first.xy, back_1) * strength.x + turned(second.xy, back_2) * strength.y + rings;
    let lost = max(vec3<f32>(waves.z - dot(waves.xy, waves.xy), first.z - dot(first.xy, first.xy), second.z - dot(second.xy, second.xy)), vec3<f32>(0.0));
    s.spread = lost.x + lost.y * strength.x * strength.x + lost.z * strength.y * strength.y;
    // A smaller copy bends by so much more.
    s.bend = waves.w + first.w * strength.x * w.metres / w.lengths.x + second.w * strength.y * w.metres / w.lengths.y;
    // Two of the slopes lie about evenly on both sides of 0, and nobody sees that a pattern of foam is made of them.
    s.foam = (first.x + second.y + 0.7 * waves.x) / max(w.slope, 1.0e-4) * w.blend;
    s.by = mix(rings, s.by, w.blend);
    s.spread *= w.blend * w.blend;
    s.bend *= w.blend;
    return s;
}

// Carry the wind field downstream in two phases. Its coordinates are
// world distances, independent of the segment count and the bank width.
fn carried_surface(w: Water, r: Reach, p: vec3<f32>, wide: f32, flow: vec4<f32>) -> Slope {
    var lake = w;
    if w.outlet < waters.count && waters.all[w.outlet].table != NO_WAVES {
        lake = waters.all[w.outlet];
    } else {
        // An isolated stream still has the shared wind spectrum.
        lake.metres = 16.0;
        lake.lengths = vec2<f32>(3.7, 1.24);
        lake.drifts = vec4<f32>(0.0);
    }
    let phase = (w.drifts.y + w.drifts.x) * 0.25;
    let travel = 4.0 * PERIOD * r.speed * r.along;
    let a = fract(phase) - 0.5;
    let b = fract(phase + 0.5) - 0.5;
    let share = smoothstep(0.0, 0.5, abs(a));
    let start = into_water(lake, p - lake.place).xz;
    let way = into_water(lake, vec3<f32>(travel.x, 0.0, travel.y)).xz;
    let one = slope_at(lake, start - way * a, wide, 0.74);
    let two = slope_at(lake, start - way * b, wide, 0.74);
    let lean = mix(one.by, two.by, share);
    let world = out_of_water(lake, vec3<f32>(lean.x, 0.0, lean.y)).xz;
    let gain = flow.z * inverseSqrt(1.0 - 2.0 * share * (1.0 - share));
    var s: Slope;
    s.by = into_world(r, flow.xy) + world * gain;
    s.spread = mix(one.spread, two.spread, share) * gain * gain + 0.0025 * flow.w;
    s.bend = mix(one.bend, two.bend, share) * gain;
    return s;
}

/// How the surface leans at a place, of a river if `cut` is one of its pieces.
fn leans_at(w: Water, cut: u32, at: vec3<f32>, wide: f32) -> Slope {
    let q = into_water(w, at - w.place).xz;
    if !RIVERS || cut == NO_CUT { return slope_at(w, q, wide, lake_ripples(at)); }
    var s = stream_at(w, reach_of(w, cut, at), wide);
    s.by += rings_at(w, q, wide);
    return s;
}

/// What the probes know, from the quarter-size texels around a pixel that have water.
fn known_around(pixel: vec2<u32>, layer: u32) -> vec4<f32> {
    let last = textureDimensions(water_around) - 1u;
    let at = (vec2<f32>(pixel) + 0.5) * 0.25 - 0.5;
    let corner = vec2<i32>(floor(at));
    let f = at - floor(at);
    var sum = vec4<f32>(0.0);
    var total = 1.0e-4;
    for (var i = 0; i < 4; i++) {
        let step = vec2<i32>(i & 1, i >> 1u);
        let texel = min(vec2<u32>(max(corner + step, vec2<i32>(0))), last);
        let sides = mix(1.0 - f, f, vec2<f32>(step));
        let weight = (sides.x * sides.y + 1.0e-4) * textureLoad(water_around, texel, 1u, 0).a;
        sum += textureLoad(water_around, texel, layer, 0) * weight;
        total += weight;
    }
    return sum / total;
}

/// Two even numbers from 0 to 1 that differ from pixel to pixel and from frame to frame, for the antialiasing to take the mean of.
fn noise_at(pixel: vec2<u32>) -> vec2<f32> {
    if open_water() {
        // Radius and azimuth start independently. A fixed rotation in
        // each dimension visits new slopes while the camera stands still.
        var h = pixel.x * 0x9e3779b1u + pixel.y * 0x85ebca77u;
        h = (h ^ (h >> 16u)) * 0x7feb352du;
        h = (h ^ (h >> 15u)) * 0x846ca68bu;
        let start = vec2<f32>(f32(h & 65535u), f32(h >> 16u)) / 65536.0;
        return fract(start + vec2<f32>(0.7548777, 0.5698403) * f32(view.frame & 1023u));
    }
    let at = vec2<f32>(pixel) + 5.588238 * f32(view.frame & 63u);
    let a = fract(52.9829189 * fract(dot(at, vec2<f32>(0.06711056, 0.00583715))));
    return vec2<f32>(a, fract(a * 61.8033989 + 0.7548777 * f32(view.frame & 63u)));
}

/// Whether one of the four texels that a filtered look at `place` takes its colour from has something else than what was found there at
/// the depth `z`: what stands before the water, or a thing that is a tenth nearer.
fn has_other(place: vec2<f32>, z: f32) -> bool {
    let corner = vec2<i32>(floor(place * view.viewport.xy - 0.5));
    let last = vec2<i32>(view.viewport.xy) - 1;
    var before = false;
    for (var i = 0; i < 4; i++) {
        let texel = clamp(corner + vec2<i32>(i & 1, i >> 1u), vec2<i32>(0), last);
        let found = textureLoad(depth, texel, 0);
        before = before || found > 1.1 * z || found >= textureLoad(water_depth, texel, 0);
    }
    return before;
}

/// How many pixels the second look may be beside the way before the way is followed step by step.
const UNSETTLED: f32 = 2.0;

/// What lies left and right of something that stands before the water, as places in the picture, how far a pixel is from the left one to
/// the right one, and how deep the ground is there in between. Nothing is known where the thing is too wide.
struct Sides { left: vec2<f32>, right: vec2<f32>, share: f32, down: f32, is_known: bool }

/// Looks for the ground beside what stands before the water at `asked`, in the same row, up to a fifth of the height of the picture away.
/// The ground behind a post is most like the one at both sides of it.
fn sides_of(p: vec3<f32>, asked: vec2<f32>) -> Sides {
    let at = asked * view.viewport.xy;
    var ways = vec2<f32>(0.0);
    var downs = vec2<f32>(0.0);
    var texels = array<vec2<u32>, 2>(vec2<u32>(0u), vec2<u32>(0u));
    for (var side = 0u; side < 2u; side++) {
        var hides = 0.0;
        var free = max(view.viewport.y / 200.0, 1.5);
        var is_free = false;
        for (var i = 0u; i < 12u; i++) {
            let step = select(free, mix(hides, free, 0.5), is_free);
            let x = at.x + select(-step, step, side == 1u);
            if x < 0.0 || x >= view.viewport.x { break; }
            let texel = vec2<u32>(vec2<f32>(x, at.y));
            let found = textureLoad(depth, texel, 0);
            if found >= textureLoad(water_depth, texel, 0) {
                hides = step;
                if !is_free { free *= 1.7; if free > 0.2 * view.viewport.y { break; } }
                continue;
            }
            // From here on the steps between the last place that is hidden and this one are halved, until the edge is found.
            is_free = true;
            free = step;
            ways[side] = step;
            texels[side] = texel;
            downs[side] = p.y - place_of(vec2<f32>(texel) + 0.5, max(found, 1.0e-9)).y;
            if free - hides < 1.0 { break; }
        }
    }
    var sides: Sides;
    sides.is_known = any(ways > vec2<f32>(0.0));
    // With one side alone all of it is that side.
    sides.share = select(ways.x / max(ways.x + ways.y, 1.0e-5), select(0.0, 1.0, ways.x == 0.0), any(ways == vec2<f32>(0.0)));
    sides.left = (vec2<f32>(texels[0]) + 0.5) * view.viewport.zw;
    sides.right = (vec2<f32>(texels[1]) + 0.5) * view.viewport.zw;
    sides.down = mix(downs.x, downs.y, sides.share);
    return sides;
}

struct Under { light: vec3<f32>, way: f32, down: f32, place: vec3<f32>, is_ground: bool, texel: vec2<u32> }

/// The place `to` as long as it goes less than half the way from `straight` to the border of the screen. Beyond the border nobody knows what is
/// there, so what goes further is taken back bit by bit. In this way the ground is stretched there, and nothing is seen twice.
fn kept_in(straight: vec2<f32>, to: vec2<f32>) -> vec2<f32> {
    let off = to - straight;
    let room = select(straight, 1.0 - straight, off > vec2<f32>(0.0));
    let part = abs(off) / max(room, vec2<f32>(1.0e-5));
    let kept = select(1.0 - 0.5 * exp(1.0 - 2.0 * part), part, part < vec2<f32>(0.5));
    return clamp(straight + sign(off) * room * kept, view.viewport.zw * 0.5, 1.0 - view.viewport.zw * 0.5);
}

/// The place in the picture of a point that is so far on along the way of the light.
fn place_along(p: vec3<f32>, way: vec3<f32>, share: f32) -> vec2<f32> {
    let clip = view.view_proj * vec4<f32>(p + way * share, 1.0);
    return clip.xy / max(clip.w, view.near) * vec2<f32>(0.5, -0.5) + 0.5;
}

/// How far below what the picture has there the way of the light is, in metres of height, and less than 0 where it is still before it. What
/// stands before the water, or nearer than the place `p` where the light goes in, is far above it.
fn sunk_below(p: vec3<f32>, way: vec3<f32>, share: f32) -> f32 {
    let at = p + way * share;
    let clip = view.view_proj * vec4<f32>(at, 1.0);
    let there = clip.xy / max(clip.w, view.near) * vec2<f32>(0.5, -0.5) + 0.5;
    if any(there <= vec2<f32>(0.0)) || any(there >= vec2<f32>(1.0)) { return -1.0; }
    let texel = vec2<u32>(there * view.viewport.xy);
    let found = textureLoad(depth, texel, 0);
    if found < clip.z / max(clip.w, view.near) { return -1.0; }
    let thing = place_of(vec2<f32>(texel) + 0.5, found);
    return select(max(thing.y - at.y, 0.0), 1000.0, found >= textureLoad(water_depth, texel, 0) || length(thing) < length(p));
}

/// Where the way of the light from `p` ends, as a share of `way`, followed step by step. Where it goes on behind something and isn't seen
/// again it is the last place before that, and `y` is 0. Less than 0 if it meets nothing.
fn end_of(p: vec3<f32>, way: vec3<f32>) -> vec2<f32> {
    let hardly = 0.02 - 0.03 * way.y;
    var before = 0.0;
    var hidden = -1.0;
    var is_behind = false;
    for (var i = 1u; i < 16u; i++) {
        let share = f32(i) / 15.0;
        let sunk = sunk_below(p, way, share);
        if sunk < 0.0 { before = share; is_behind = false; continue; }
        if is_behind { continue; }
        // It has met something between the last step and this one, or gone behind its edge.
        var free = before;
        var met = share;
        for (var k = 0u; k < 5u; k++) {
            let middle = mix(free, met, 0.5);
            if sunk_below(p, way, middle) < 0.0 { free = middle; } else { met = middle; }
        }
        if sunk_below(p, way, met) < hardly { return vec2<f32>(met, 1.0); }
        if hidden < 0.0 { hidden = free; }
        is_behind = true;
    }
    return vec2<f32>(hidden, 0.0);
}

/// What is seen through the surface at `p`, along the way that light takes in the water. The picture has it, drawn as if there were no
/// water, but at another place. The depth there says where the way really ends, and that is looked up a second time.
fn seen_under(w: Water, pixel: vec2<u32>, p: vec3<f32>, along: vec3<f32>) -> Under {
    var under: Under;
    let straight = (vec2<f32>(pixel) + 0.5) * view.viewport.zw;
    var z = textureLoad(depth, pixel, 0);
    var ground = place_of(vec2<f32>(pixel) + 0.5, max(z, 1.0e-9));
    var place = straight;
    let first = p.y - ground.y;
    under.texel = pixel;
    let steep = max(-along.y, 0.25);
    var longest = 0.0;
    var is_known = true;
    // Behind something the ground is taken from both sides of it.
    var other = straight;
    var share_of_other = 0.0;
    for (var i = 0u; i < 2u; i++) {
        let long = clamp(p.y - ground.y, 0.0, w.depth) / steep;
        longest = max(longest, long);
        let clip = view.view_proj * vec4<f32>(p + along * long, 1.0);
        if clip.w <= view.near { break; }
        let asked = kept_in(straight, clip.xy / clip.w * vec2<f32>(0.5, -0.5) + 0.5);
        let texel = vec2<u32>(asked * view.viewport.xy);
        let found = textureLoad(depth, texel, 0);
        // Something that stands in front of the water, or beside it, isn't under it, and nobody knows what it hides. The last place
        // before it takes over then. A jump back to the straight way would draw the outline of it into the water a second time.
        var beyond = asked;
        var hidden = found >= textureLoad(water_depth, texel, 0);
        // The way in the water only leads away from the camera. What is nearer than the surface may be the front of a wall below
        // the water, seen past its top.
        if !hidden && length(place_of(vec2<f32>(texel) + 0.5, max(found, 1.0e-9))) < length(p) {
            for (var k = 0u; k < 5u; k++) {
                let between = mix(place, asked, (f32(k) + 0.5) * 0.2);
                let there = vec2<u32>(between * view.viewport.xy);
                if textureLoad(depth, there, 0) >= textureLoad(water_depth, there, 0) { beyond = between; hidden = true; break; }
            }
        }
        var sides: Sides;
        if hidden { sides = sides_of(p, beyond); }
        if sides.is_known {
            // The second look goes as deep as the ground is at the sides.
            is_known = false;
            ground = p + along * clamp(sides.down, 0.0, w.depth) / steep;
            let is_left = sides.share < 0.5;
            place = select(sides.right, sides.left, is_left);
            other = select(sides.left, sides.right, is_left);
            share_of_other = select(1.0 - sides.share, sides.share, is_left);
            under.texel = vec2<u32>(place * view.viewport.xy);
            z = textureLoad(depth, under.texel, 0);
            continue;
        }
        if hidden {
            is_known = false;
            for (var k = 0u; k < 5u; k++) {
                let middle = mix(place, beyond, 0.5);
                let there = vec2<u32>(middle * view.viewport.xy);
                let seen = textureLoad(depth, there, 0);
                if seen >= textureLoad(water_depth, there, 0) { beyond = middle; continue; }
                place = middle;
                under.texel = there;
                z = seen;
            }
            // The middle of the texel, so that none of what stands beside it gets in.
            place = (vec2<f32>(under.texel) + 0.5) * view.viewport.zw;
            // The ground goes on behind it as it sank up to there, so a wall gets no lighter patch where only its upper part is seen.
            let last = p.y - place_of(vec2<f32>(under.texel) + 0.5, max(z, 1.0e-9)).y;
            let share = distance(place, straight) / max(distance(asked, straight), 1.0e-6);
            let sinks = (last - first) / clamp(share, 0.03, 1.0);
            // The pixels beside it look a second time, further along if the ground was deeper there.
            let again = select(1.0, clamp((first + sinks) / max(first, 0.01), 0.0, 3.0), i == 0u);
            ground = p + along * clamp(first + sinks * again, 0.0, w.depth) / steep;
            break;
        }
        is_known = true;
        share_of_other = 0.0;
        place = asked;
        under.texel = texel;
        z = found;
        ground = place_of(vec2<f32>(texel) + 0.5, max(found, 1.0e-9));
    }
    // Two looks are enough where the ground goes on evenly. At the edge of something they jump between what lies on both sides of it, and
    // the edge would be seen a second time.
    let long = clamp(p.y - ground.y, 0.0, w.depth) / steep;
    if is_known && distance(kept_in(straight, place_along(p, along, long)) * view.viewport.xy, place * view.viewport.xy) > UNSETTLED {
        let way = along * max(longest, long);
        let end = end_of(p, way);
        if end.x >= 0.0 {
            place = kept_in(straight, place_along(p, way, end.x));
            under.texel = vec2<u32>(place * view.viewport.xy);
            z = textureLoad(depth, under.texel, 0);
            ground = place_of(vec2<f32>(under.texel) + 0.5, max(z, 1.0e-9));
            // Nobody knows the ground behind something, and it goes on as deep as it was before that. The last place before it lies right at
            // its edge, so the middle of the texel is taken, or a filtered look would mix in what hides the ground.
            if end.y == 0.0 {
                ground = p + along * clamp(p.y - ground.y, 0.0, w.depth) / steep;
                place = (vec2<f32>(under.texel) + 0.5) * view.viewport.zw;
            }
        }
    }
    if any(under.texel != pixel) && has_other(place, z) { place = (vec2<f32>(under.texel) + 0.5) * view.viewport.zw; }
    under.light = textureSampleLevel(behind, smooth_sampler, place, 0.0).rgb;
    if share_of_other > 0.0 { under.light = mix(under.light, textureSampleLevel(behind, smooth_sampler, other, 0.0).rgb, share_of_other); }
    under.is_ground = z > 0.0;
    under.place = ground;
    under.down = select(w.depth, clamp(p.y - ground.y, 0.0, w.depth), under.is_ground);
    under.way = select(w.depth / steep, distance(p, ground), under.is_ground);
    return under;
}

/// How flat the thing in a texel is, 1 for level ground and 0 for a wall. Of the texels on both sides the nearer one counts, as the
/// other may show something else. They are some texels away, so that a buckle on a boot or a joint in a wall is no ground.
fn flatness(texel: vec2<u32>) -> f32 {
    let at = place_of(vec2<f32>(texel) + 0.5, max(textureLoad(depth, texel, 0), 1.0e-9));
    let last = vec2<i32>(textureDimensions(depth)) - 1;
    var ways = array<vec3<f32>, 2>(vec3<f32>(0.0), vec3<f32>(0.0));
    for (var i = 0; i < 4; i++) {
        let side = select(-4, 4, (i & 1) == 1);
        let other = vec2<i32>(texel) + select(vec2<i32>(side, 0), vec2<i32>(0, side), i >= 2);
        if any(other < vec2<i32>(0)) || any(other > last) { continue; }
        let way = (place_of(vec2<f32>(other) + 0.5, max(textureLoad(depth, other, 0), 1.0e-9)) - at) * f32(side);
        let known = ways[i >> 1u];
        if dot(known, known) == 0.0 || dot(way, way) < dot(known, known) { ways[i >> 1u] = way; }
    }
    let across = cross(ways[0], ways[1]);
    return abs(across.y) / max(length(across), 1.0e-12);
}

/// How close below the water at `p` something is, from 0 to 1 at the surface. Over flat ground its depth counts. Beside a wall or a leg
/// it is how far the water is from it, since one sees far down on such a thing where the water isn't shallow at all.
fn closeness(w: Water, p: vec3<f32>, texel: vec2<u32>, at: vec3<f32>) -> f32 {
    let down = max(p.y - at.y, 0.0);
    if down >= FOAM_DEPTH { return 0.0; }
    let reach = FOAM_REACH + min(2.0 * w.highest, FOAM_WASHED);
    let beside = 1.0 - clamp(distance(p.xz, at.xz) / reach, 0.0, 1.0);
    // Small waves only wash over what lies just below them, so debris on a pond isn't white all over.
    let washed = clamp(w.highest * 0.5, 0.02, FOAM_DEPTH);
    return mix(beside, 1.0 - min(down / washed, 1.0), smoothstep(0.35, 0.7, flatness(texel)));
}

/// How much brighter or darker the ground is where the waves above it gather the light of the sun. A crest does it like a lens.
fn pattern_at(w: Water, cut: u32, under: Under, wide: f32) -> f32 {
    let sun = refract(environment.sun_direction, vec3<f32>(0.0, 1.0, 0.0), 1.0 / INDEX);
    let above = under.place - sun * (under.down / max(-sun.y, 0.2));
    // The sun isn't a point, and the water between scatters, so the pattern gets softer further down.
    let s = leans_at(w, cut, above, max(wide, 0.02 + 0.05 * under.down));
    let gathered = 1.0 / max(abs(1.0 + (1.0 - 1.0 / INDEX) * min(under.down, 1.5) * s.bend), 0.25);
    let fades = 1.0 - smoothstep(0.3, 1.0, under.down / PATTERN_DEPTH);
    return mix(1.0, min(gathered, 3.0), fades);
}

/// The share that a clear surface mirrors, from either side.
fn mirrored_by(n_v: f32, index: f32) -> f32 {
    let g2 = index * index - 1.0 + n_v * n_v;
    if g2 <= 0.0 { return 1.0; }
    let g = sqrt(g2);
    let a = (g - n_v) / (g + n_v);
    let b = (n_v * (g + n_v) - 1.0) / (n_v * (g - n_v) + 1.0);
    return clamp(0.5 * a * a * (1.0 + b * b), 0.0, 1.0);
}

/// `open` is what comes from the sun where nothing stands in its way.
struct OnWater { from_sun: vec3<f32>, from_above: vec3<f32>, open: vec3<f32> }

const TRIAL_WATER_EDGES = 0u;

// A neighbour of the receiver in the resident shadow level. Keep the
// sample on the water plane, including where it crosses a page edge.
fn water_sun_tap(map: SunMap, push: vec4<f32>, level: u32, at: vec3<f32>, offset: vec2<f32>) -> f32 {
    let m = shadow_views[level].view_proj;
    let shift = offset * vec2<f32>(2.0, -2.0) / f32(SUN_PAGES * SHADOW_PAGE);
    let det = m[0].x * m[2].y - m[2].x * m[0].y;
    let xz = vec2<f32>(m[2].y * shift.x - m[2].x * shift.y, m[0].x * shift.y - m[0].y * shift.x) / det;
    let clip = map.clip + vec3<f32>(shift, m[0].z * xz.x + m[2].z * xz.y);
    let entry = sun_page(map, clip);
    var gap: f32;
    if entry != 0u {
        gap = sun_gap_at(map, clip, entry, push);
    } else {
        let up = vec3<f32>(0.0, 1.0, 0.0);
        gap = sun_gap(level + 1u, at + vec3<f32>(xz.x, 0.0, xz.y), up, push);
    }
    // At the waterline a caster and receiver can meet within the
    // uncertainty of the light's mesh. Fade that contact over its extent.
    let extent = max(shadow_views[level].texel_m, shadow_level_of_detail(at));
    return 1.0 - smoothstep(0.0, max(0.01, extent * 2.0), gap);
}

// A page down the chain can have texels several metres wide. Filtering
// around the requested level left the sharp edge of each of those texels
// in the sun glint. Interpolate visibility at the four resident centres.
fn water_sun(p: vec3<f32>, jitter: vec2<f32>) -> f32 {
    let up = vec3<f32>(0.0, 1.0, 0.0);
    let first = sun_level(p);
    let push = sun_push(first, p, 0.0);
    for (var level = first; level < SUN_LEVELS; level++) {
        let map = sun_map(level, p, up, push);
        if sun_page(map, map.clip) == 0u { continue; }
        // On a distant reflective surface a rough lobe spreads the
        // glint over several texels. Rotate two opposing pairs across
        // its footprint, still using four depth reads. Keep contact
        // shadows sharp for a viewer standing at the water's edge.
        let size = sun_pixel(p);
        if size > 0.06 {
            let radius = min(5.0, (size - 0.06) * 14.0) / shadow_views[level].texel_m;
            let angle = jitter.x * 1.57079633;
            let axis = vec2<f32>(cos(angle), sin(angle)) * radius;
            let u = axis * sqrt(jitter.y);
            let v = vec2<f32>(-axis.y, axis.x) * sqrt(1.0 - jitter.y);
            return 0.25 * (water_sun_tap(map, push, level, p, u) + water_sun_tap(map, push, level, p, -u)
                         + water_sun_tap(map, push, level, p, v) + water_sun_tap(map, push, level, p, -v));
        }
        let part = fract(sun_texel(map.clip) - 0.5);
        let a = water_sun_tap(map, push, level, p, -part);
        let b = water_sun_tap(map, push, level, p, vec2<f32>(1.0, 0.0) - part);
        let c = water_sun_tap(map, push, level, p, vec2<f32>(0.0, 1.0) - part);
        let d = water_sun_tap(map, push, level, p, vec2<f32>(1.0) - part);
        return mix(mix(a, b, part.x), mix(c, d, part.x), part.y);
    }
    return 1.0;
}

/// Sun reaching the water at p and diffuse light from above.
fn light_on(pixel: vec2<u32>, p: vec3<f32>) -> OnWater {
    let up = vec3<f32>(0.0, 1.0, 0.0);
    var light = OnWater(vec3<f32>(0.0), environment.ambient * PI, vec3<f32>(0.0));
    let sun_down = max(-environment.sun_direction.y, 0.0);
    if any(sky_light.sun > vec3<f32>(0.0)) && sun_down > 0.0 {
        light.open = sky_light.sun * sun_down * sun_past_clouds(p, -environment.sun_direction);
        light.from_sun = light.open;
        if (environment.flags & SUN_SHADOWS) != 0u {
            var visible = 0.0;
            if TRIAL_WATER_EDGES != 0u && open_water() && has_sun_shadow() && !sun_moves() && sun_down > 0.04 {
                visible = water_sun(p, noise_at(pixel));
            } else if open_water() && has_sun_shadow() {
                // The same two samples cover the body and its sun glint.
                // Integrate over the footprint on the water plane, which
                // stretches towards the eye at grazing angles.
                let jitter = noise_at(pixel) - 0.5;
                let along = normalize(p.xz + vec2<f32>(1.0e-5, 0.0));
                let extent = max(sun_pixel(p), shadow_views[sun_level(p)].texel_m);
                let offset = extent * (along * (jitter.x / max(abs(p.y) / max(length(p), 0.01), 0.18)) + vec2<f32>(-along.y, along.x) * jitter.y);
                let step = vec3<f32>(offset.x, 0.0, offset.y);
                visible = select(0.0, 0.5, sun_lit_now(p + step, up, environment.sun_direction))
                        + select(0.0, 0.5, sun_lit_now(p - step, up, environment.sun_direction));
            } else {
                visible = select(0.0, 1.0, sun_lit_now(p, up, environment.sun_direction));
            }
            light.from_sun *= distant_sun(visible, p, view.camera_pos, 1.0, -environment.sun_direction.y);
        }
    }
    if inputs.gi != GI_OFF {
        light.from_above += sky_irradiance(sky_light, up) * environment.gi_intensity;
        if textureDimensions(water_around).x > 1u { light.from_above = known_around(pixel, 1u).rgb * environment.gi_intensity; }
    }
    return light;
}

/// How much brighter or darker the light of the sun is on what lies below the surface, as a factor for all its light.
fn sun_below(w: Water, cut: u32, under: Under, wide: f32, light: OnWater) -> f32 {
    if !under.is_ground || under.down <= 0.0 || under.down >= PATTERN_DEPTH || all(light.from_sun <= vec3<f32>(0.0)) { return 1.0; }
    if (environment.flags & SUN_SHADOWS) != 0u {
        let visible = select(0.0, 1.0, sun_lit_now(under.place, vec3<f32>(0.0, 1.0, 0.0), environment.sun_direction));
        if distant_sun(visible, under.place, view.camera_pos, 1.0, -environment.sun_direction.y) < 0.5 { return 1.0; }
    }
    // Only the part that comes from the sun has the pattern.
    let of_sun = dot(light.from_sun, LUMA) / max(dot(light.from_sun + light.from_above, LUMA), 1.0e-6);
    return mix(1.0, pattern_at(w, cut, under, wide), of_sun);
}

/// Whether the light of a pixel ends its way in the water that the eye may be in, so near to the eye that nothing lies between.
fn begins_below(pixel: vec2<u32>) -> bool {
    if waters.below == 0u { return false; }
    let w = waters.all[waters.below - 1u];
    let near = place_of(vec2<f32>(pixel) + 0.5, 1.0);
    // A river is level enough around the eye.
    if (w.flags & IS_RIVER) != 0u { return near.y < waters.over && near.y > waters.over - w.depth; }
    let local = into_water(w, near - w.place);
    if any(inside(w, local.xz) != local.xz) || local.y < -w.depth { return false; }
    return local.y < moved_from(w, at_rest(w, local.xz, 0.0), 0.0).y;
}
/// What a way through the water from the eye leaves of `light`, with what the water sends towards the eye.
fn through_water(w: Water, pixel: vec2<u32>, light: vec3<f32>, way: f32) -> vec3<f32> {
    let above = vec3<f32>(0.0, waters.over, 0.0);
    let falls = light_on(pixel, above);
    // Less light comes as far down as the eye is.
    let own = w.color * (falls.from_sun + falls.from_above) / PI * exp(-w.taken * max(waters.over, 0.0));
    let left = exp(-w.taken * way);
    return light * left + own * (1.0 - left);
}

/// A reflection ray often passes just behind a crown or the lip of the bank.
/// The front of that object is a better estimate than open sky. Only accept
/// opaque samples above the water, beyond its origin and close to the ray.
/// The probe or sky retains the rest, including off-screen directions.
fn shore_light(p: vec3<f32>, way: vec3<f32>, found: Found, reflected: vec3<f32>, footprint: f32) -> vec3<f32> {
    if found.share >= 0.999 || all(textureDimensions(near_depth) == vec2<u32>(1u)) { return reflected; }
    let scale = clamp(footprint, 0.125, 4.0);
    var result = reflected;
    var best = 0.0;
    for (var i = 0u; i < 6u; i++) {
        // The first sample is the occluder recorded by the depth traversal.
        // The others cover a bank a few pixels wide, then the taller trees behind it.
        var uv = found.pixel * view.viewport.zw;
        if i > 0u {
            uv = place_along(p, way, scale * f32(4u << i));
        } else if found.hidden == 0.0 {
            continue;
        }
        let edge = min(uv, 1.0 - uv);
        let border = smoothstep(0.0, 0.08, min(edge.x, edge.y));
        if border <= best { continue; }
        let pixel = vec2<u32>(uv * view.viewport.xy);
        let z = textureLoad(depth, pixel, 0);
        if z <= textureLoad(water_depth, pixel, 0) { continue; }
        let offset = place_of(vec2<f32>(pixel) + 0.5, z) - p;
        let along = dot(offset, way);
        if along <= 0.0 || offset.y <= 0.0 { continue; }
        let gap = length(offset - way * along);
        let radius = 2.0 * scale + 0.14 * along;
        let weight = border * (1.0 - smoothstep(radius * 0.25, radius, gap)) * smoothstep(0.0, scale, offset.y);
        if weight > best {
            best = weight;
            result = textureLoad(behind, pixel, 0).rgb;
        }
        if best > 0.96 { break; }
    }
    return mix(reflected, result, 0.88 * best);
}

// At a low angle several metres of a bend project onto a single pixel.
// Filter the gradient and the speed that sets ripple variance together.
// Consecutive sections use the same values at their shared endpoint.
fn water_section(w: Water, i: u32) -> vec2<f32> {
    let section = river_cuts[w.first + min(i, w.cuts - 1u)];
    return vec2<f32>(clamp(section.slope, -FALL.x, FALL.x), section.speed);
}
fn wide_section(w: Water, i: u32) -> vec2<f32> {
    let ends = water_section(w, max(i, 2u) - 2u) + water_section(w, i + 2u);
    let sides = water_section(w, max(i, 1u) - 1u) + water_section(w, i + 1u);
    return (ends + 4.0 * sides + 6.0 * water_section(w, i)) * 0.0625;
}

@compute @workgroup_size(8, 8)
fn cs_water(@builtin(workgroup_id) group: vec3<u32>, @builtin(local_invocation_id) local_id: vec3<u32>) {
    let pixel = pixel_of(group, local_id);
    if any(pixel >= textureDimensions(depth)) { return; }
    let z = textureLoad(water_depth, pixel, 0);
    let z_behind = textureLoad(depth, pixel, 0);
    let is_inside = begins_below(pixel);
    if z <= z_behind {
        // Only where the eye may be below the surface all pixels come back from here.
        if waters.below == 0u { return; }
        var picture = textureLoad(behind, pixel, 0).rgb;
        if is_inside {
            let w = waters.all[waters.below - 1u];
            let place = place_of(vec2<f32>(pixel) + 0.5, max(z_behind, 1.0e-9));
            let far = length(place);
            let down = clamp(waters.over - place.y, 0.0, w.depth);
            let wide = froxel_extent(max(far, view.near)).y * 2.0 * view.viewport.w;
            let ground = Under(picture, far, down, place, z_behind > 0.0, pixel);
            picture *= sun_below(w, NO_CUT, ground, wide, light_on(pixel, vec3<f32>(0.0, waters.over, 0.0))) * exp(-w.taken * down);
            picture = through_water(w, pixel, picture, select(1000.0, far, z_behind > 0.0));
        }
        textureStore(with_water, pixel, vec4<f32>(clamp(picture, vec3<f32>(0.0), vec3<f32>(BRIGHTEST)), 1.0));
        return;
    }
    let p = place_of(vec2<f32>(pixel) + 0.5, z);
    let far = length(p);
    let is_flat = (view.flags & VIEW_ORTHO) != 0u;
    let along = vec3<f32>(view.view_proj[0].z, view.view_proj[1].z, view.view_proj[2].z);
    let to_eye = normalize(select(-p, along, is_flat));
    var w: Water;
    var cut = NO_CUT;
    var reach: Reach;
    let mark = textureLoad(river_map, pixel, 0).x;
    w = waters.all[(max(mark, 1u) - 1u) >> 13u];
    if RIVERS && (w.flags & IS_RIVER) != 0u {
        cut = (mark - 1u) & 8191u;
        reach = reach_of(w, cut, p);
        if open_water() && reach.fall == 0.0 && reach.own > 0.0 {
            let pixel_m = froxel_extent(max(far, view.near)).y * 2.0 * view.viewport.w;
            let footprint = pixel_m / max(abs(to_eye.y), 0.08);
            let first = river_cuts[w.first + cut].gone;
            let last = river_cuts[w.first + cut + 1u].gone;
            let t = clamp((reach.gone - first) / max(last - first, 0.001), 0.0, 1.0);
            let mean = mix(wide_section(w, cut), wide_section(w, cut + 1u), t);
            let amount = select(smoothstep(0.3, 4.0, footprint) * reach.own, smoothstep(0.04, 0.4, footprint), TRIAL_RIVER_CURRENT != 0u) * (1.0 - smoothstep(0.22, FALL.x, abs(reach.slope)));
            reach.slope = mix(reach.slope, mean.x, amount);
            reach.fast = mix(reach.fast, mean.y, amount);
            reach.speed = reach.fast * (1.0 - reach.bank * reach.bank);
            if TRIAL_RIVER_CURRENT != 0u { reach.speed = mix(lane_speed(reach), reach.speed, smoothstep(0.18, FALL.x, abs(reach.slope))); }
        }
    }
    // Where it goes down steeply its front is seen from below as well.
    let faces = normalize(vec3<f32>(-reach.along.x * reach.slope, 1.0, -reach.along.y * reach.slope));

    // A pixel covers a piece of the surface that gets long where one looks along it.
    let pixel_side = froxel_extent(max(far, view.near)).y * 2.0 * view.viewport.w;
    let wide = pixel_side / sqrt(max(abs(dot(to_eye, faces)), 0.02));
    let noise = noise_at(pixel);
    var slope: Slope;
    var streaks = 0.0;
    var tone = 1.0;
    if !RIVERS || cut == NO_CUT {
        slope = slope_at(w, at_rest(w, into_water(w, p - w.place).xz, mesh_level(w, far)), wide, lake_ripples(p));
    } else {
        if open_water() {
            if TRIAL_RIVER_CURRENT != 0u && reach.fall == 0.0 {
                let flow = current_at(w, reach, wide);
                slope = carried_surface(w, reach, p, wide, flow);
                var rapid = reach;
                let outside = max(0.0, -sign(reach.aside) * reach.bend * reach.bank);
                let narrow = 1.0 - smoothstep(18.0, 32.0, abs(reach.aside) + reach.rest);
                let press = max(narrow, smoothstep(0.04, 0.34, outside));
                rapid.white *= press * (0.14 + 0.86 * flow.w);
                streaks = white_at(w, rapid, p, wide);
            } else {
                slope = stream_at(w, reach, wide);
                if reach.fall < 1.0 { streaks = white_at(w, reach, p, wide); }
            }
            slope.by += rings_at(w, into_water(w, p - w.place).xz, wide);
        } else {
            slope = leans_at(w, cut, p, wide);
        }
        if !open_water() && reach.fall < 1.0 { streaks = white_at(w, reach, p, wide); }
        if reach.fall > 0.0 {
            let sheet = sheet_at(w, reach, wide);
            streaks = mix(streaks, sheet.white, reach.fall);
            tone = mix(1.0, sheet.tone, reach.fall);
            slope.by += into_world(reach, sheet.by * reach.fall) - reach.along * reach.slope;
            reach.shown *= mix(1.0, sheet.whole, reach.fall);
        }
        // It becomes the lake that it flows into, before its surface ends there.
        var other = w;
        let end = select(w.inlet, w.outlet, 2u * cut + 2u >= w.cuts);
        if reach.own < 1.0 && end < waters.count { other = waters.all[end]; }
        if (other.flags & IS_RIVER) == 0u {
            let rest = at_rest(other, into_water(other, p - other.place).xz, mesh_level(other, far));
            let its = slope_at(other, rest, wide, lake_ripples(p));
            slope.by = mix(out_of_water(other, vec3<f32>(its.by.x, 0.0, its.by.y)).xz, slope.by, reach.own);
            slope.spread = mix(its.spread, slope.spread, reach.own);
            slope.foam = mix(its.foam, slope.foam, reach.own);
            slope.bend = mix(its.bend, slope.bend, reach.own);
            streaks *= reach.own;
            w.foam = mix(other.foam, w.foam, reach.own);
            w.color = mix(other.color, w.color, reach.own);
            w.taken = mix(other.taken, w.taken, reach.own);
            w.depth = mix(other.depth, w.depth, reach.own);
            w.highest = mix(other.highest, w.highest, reach.own);
        }
    }
    let drops = drops_at(view.camera_pos + p, wide);
    slope.by += into_water(w, vec3<f32>(drops.x, 0.0, drops.y)).xz;
    slope.spread += drops.z;
    if open_water() {
        // Roll the last resolved ripples into the slope variance. Keep
        // the tilt of a river and the energy of its unresolved waves.
        let base = reach.along * reach.slope * select(1.0, reach.own, TRIAL_RIVER_CURRENT != 0u);
        let wave = slope.by - base;
        let resolved = 1.0 - 0.72 * smoothstep(0.20, 1.5, wide);
        slope.by = base + wave * resolved;
        slope.spread += dot(wave, wave) * (1.0 - resolved * resolved);
    }
    let is_below = dot(to_eye, faces) < 0.0;
    var n = normalize(out_of_water(w, vec3<f32>(-slope.by.x, 1.0, -slope.by.y)));
    if is_below { n = -n; }
    // A slope that turns away is behind another one in truth.
    n = normalize(n + to_eye * max(0.02 - dot(n, to_eye), 0.0));
    let n_v = clamp(dot(n, to_eye), 1.0e-3, 1.0);
    let roughness = clamp(sqrt(sqrt(slope.spread + 2.0e-6)), 0.03, 0.6);

    // The table has both parts of what a rough surface sends back, and what it mirrors from inside only the exact way knows.
    let table = textureSampleLevel(brdf_table, linear, table_place(n_v, roughness), 0.0).xy;
    var mirrors = returned(vec3<f32>(F0), table).x;
    if is_below { mirrors = mirrored_by(n_v, 1.0 / INDEX); }

    // Light goes to and fro in white water that falls, so a shadow on it has a soft edge. Each pixel looks from another place on a line
    // through its own, and the next frame on one across it. Nine pixels beside each other have nine places evenly along the line, which
    // the antialiasing takes the mean of. Places spread over a disc left a pattern of dots.
    var lit_at = p;
    if RIVERS && reach.fall > 0.0 {
        let around = SHADOW_SOFT * reach.fall * 0.7 * (2.0 * noise.x - 1.0) * vec2<f32>(1.0, select(-1.0, 1.0, (view.frame & 1u) == 0u));
        let down = normalize(vec3<f32>(reach.along.x, reach.slope, reach.along.y));
        lit_at += vec3<f32>(-reach.along.y, 0.0, reach.along.x) * around.x + down * around.y;
    }
    let on_water = light_on(pixel, lit_at);
    let from_sun = on_water.from_sun;
    // Half of what a wall sees is the ground, which sends back some of what falls on it.
    let from_below = (on_water.open + on_water.from_above) * GROUND_SENDS;
    let from_above = on_water.from_above * (0.5 + 0.5 * faces.y) + from_below * (0.5 - 0.5 * faces.y);
    let on_it = from_sun + from_above;

    var seen = vec3<f32>(0.0);
    var sent = vec3<f32>(0.0);
    var share_behind = vec3<f32>(0.0);
    var foam = 0.0;
    let bent = refract(-to_eye, n, select(1.0 / INDEX, INDEX, is_below));
    // How much light deep water sends back by itself.
    let own = w.color * on_it / PI;
    if is_below {
        // Out of the water: what is above it, moved by the waves. The way through the water is in front of the surface.
        let ground = place_of(vec2<f32>(pixel) + 0.5, max(z_behind, 1.0e-9));
        let clip = view.view_proj * vec4<f32>(p + bent * min(distance(p, ground), 20.0), 1.0);
        var place = (vec2<f32>(pixel) + 0.5) * view.viewport.zw;
        if clip.w > view.near && dot(bent, bent) > 0.0 { place = clamp(clip.xy / clip.w * vec2<f32>(0.5, -0.5) + 0.5, view.viewport.zw * 0.5, 1.0 - view.viewport.zw * 0.5); }
        seen = textureSampleLevel(behind, smooth_sampler, place, 0.0).rgb;
        share_behind = vec3<f32>(1.0);
    } else {
        var under = seen_under(w, pixel, p, bent);
        // Light loses its colour on the way down to the ground and on the way back.
        var path = under.way + under.down;
        var scatter = 2.0 * under.way;
        if TRIAL_WATER_DEPTH != 0.0 && (view.flags & VIEW_LANDSCAPE_SKY) != 0u && under.is_ground {
            // At a grazing angle a long ray can still lie in clear shallows.
            // Keep the bank's reflected light down to the first few centimetres.
            let depth_m = max(0.0, p.y - under.place.y);
            let deep = smoothstep(0.02, 1.8, depth_m);
            path *= mix(0.48, 1.0, deep);
            scatter = mix(2.0 * depth_m, scatter, deep);
            mirrors *= smoothstep(0.0, 0.075, depth_m);
        }
        share_behind = exp(-w.taken * path);
        // Shallow water is clear, since what gives water its colour goes down where it rests and along where it flows. So a brook
        // shows its stones, and only deep water its own colour.
        let veil = 1.0 - exp(-w.taken * scatter);
        sent = own * veil * veil;
        // Foam where the ground or something that swims lies close below, torn by the same waves. What the pixel would show without
        // water doesn't count, as it is seen elsewhere.
        var close = 0.0;
        if under.is_ground && p.y - under.place.y < FOAM_DEPTH {
            var washes = 1.0;
            // The rock behind a fall lies close to all of it.
            // Beside a bank it is the bank, which water flows along and doesn't break on.
            if RIVERS && cut != NO_CUT { washes = washes_at(w, reach, wide) * (1.0 - reach.fall) * mix(1.0, mix(0.35, 1.0, smoothstep(0.2, 0.9, reach.rest)), reach.own); }
            if washes > 0.0 { close = washes * closeness(w, p, under.texel, under.place); }
            // Where a river runs out on its bank it is a film that no foam lies on, so its edge is wet ground and no white seam.
            if RIVERS && cut != NO_CUT { streaks *= mix(1.0, smoothstep(0.01, 0.09, p.y - under.place.y), reach.own * (1.0 - reach.fall)); }
        }
        let torn = slope.foam * 0.25 * (1.0 - smoothstep(0.05, 0.5, wide));
        foam = clamp(w.foam, 0.0, 1.0) * smoothstep(0.2, 1.0, close + torn * smoothstep(0.0, 0.3, close)) * 0.85;
        foam = max(foam, clamp(w.foam, 0.0, 1.0) * streaks * 0.95);
        // Below white water, and in water that lets nothing through, nobody sees how the light lies on the ground.
        let passes = (1.0 - mirrors) * (1.0 - foam) * dot(share_behind, LUMA);
        if passes > PATTERN_SEEN.x { under.light *= mix(1.0, sun_below(w, cut, under, wide, on_water), smoothstep(PATTERN_SEEN.x, PATTERN_SEEN.y, passes)); }
        seen = under.light * share_behind;
    }

    // What it mirrors. Each frame takes another one of the slopes that lie within the pixel, and the antialiasing their mean.
    let off = sqrt(-log(max(1.0 - noise.x * 0.98, 1.0e-3)) * slope.spread) * vec2<f32>(cos(6.2831853 * noise.y), sin(6.2831853 * noise.y));
    // The land lookup already integrates over the unresolved slopes.
    // Keep the long ray close to the mean direction or one random facet
    // can put an isolated sky pixel in the middle of a reflected hill.
    var jitter = off;
    if TRIAL_WATER_EDGES != 0u && open_water() && !is_below {
        let far_share = smoothstep(0.025, 0.28, wide);
        jitter *= mix(1.0, min(1.0, 0.003 / max(length(off), 0.0001)), far_share);
    }
    var facet = normalize(n + vec3<f32>(jitter.x, 0.0, jitter.y));
    facet = normalize(facet + to_eye * max(0.02 - dot(facet, to_eye), 0.0));
    var way = reflect(-to_eye, facet);
    var mirrored = own;
    if !is_below {
        // A ray that goes down would meet the next wave, which mirrors about the same sky.
        way = normalize(vec3<f32>(way.x, max(abs(way.y), 0.002), way.z));
        mirrored = environment.ambient;
        if inputs.gi != GI_OFF {
            let sky = textureSampleLevel(sky_map, smooth_sampler, sky_map_place(way), sky_map_level(sky_map, roughness)).rgb;
            mirrored = sky + environment.ambient;
            if textureDimensions(water_around).x > 1u {
                let found = known_around(pixel, 0u);
                var sky_weight = found.a;
                if open_water() {
                    // Near probes cannot resolve distant outdoor water.
                    sky_weight = mix(sky_weight, 1.0, smoothstep(0.20, 1.25, pixel_side));
                }
                mirrored = sky * sky_weight + found.rgb / PI * (1.0 - sky_weight);
            }
        }
        let landscape = TRIAL_WATER_LAND != 0.0 && (view.flags & VIEW_LANDSCAPE_SKY) != 0u;
        // At a mouth both meshes can win the depth test. They must follow
        // the same ray for the same distance over their shared surface.
        let short_ray = RIVERS && cut != NO_CUT && (!landscape || reach.own >= 1.0);
        var found = trace_within(p + vec3<f32>(0.0, 0.002 + 0.002 * far, 0.0), way, select(TRACE_STEPS, RIVER_STEPS, short_ray));
        if landscape && found.share > 0.0 {
            let hit = vec2<u32>(found.pixel);
            let z = textureLoad(depth, hit, 0);
            if z <= textureLoad(water_depth, hit, 0) {
                found.share = 0.0;
            } else {
                let above = place_of(vec2<f32>(hit) + 0.5, z).y - p.y;
                found.share *= smoothstep(0.0, max(0.10, pixel_side), above);
                if TRIAL_WATER_EDGES != 0u && open_water() {
                    // When the unresolved cone spans several pixels,
                    // hand the distant part to the filtered terrain.
                    let distance_m = length(place_of(vec2<f32>(hit) + 0.5, z) - p);
                    let cone = distance_m * sqrt(slope.spread);
                    found.share *= 1.0 - 0.86 * smoothstep(0.5, 4.0, cone) * smoothstep(12.0, 90.0, distance_m);
                }
            }
        }
        if landscape && found.share < 0.999 {
            mirrored = reflected_land(p, way, mirrored, sqrt(slope.spread));
        }
        let boxed = boxed_light(p, way, roughness, smooth_sampler);
        mirrored = mirrored * (1.0 - boxed.a) + boxed.rgb;
        let shore = shore_light(p, way, found, mirrored, pixel_side);
        if open_water() {
            // The short search grows wider than a tree at a distance.
            // Fade its estimate and retain the measured ray hit below.
            mirrored = mix(shore, mirrored, smoothstep(0.50, 2.0, pixel_side));
        } else {
            mirrored = shore;
        }
        if found.share > 0.0 {
            mirrored = mix(mirrored, textureSampleLevel(behind, smooth_sampler, found.pixel * view.viewport.zw, 0.0).rgb, found.share);
        }
    }

    // The sun and the lamps on the surface and on the foam.
    let white = FOAM_WHITE * tone * foam;
    var lit = lit_of(n, to_eye, vec3<f32>(0.0), 0.0, roughness, 0.0, 0.0, table, table);
    lit.f0 = vec3<f32>(F0);
    lit.reflected = vec3<f32>(mirrors);
    lit.boost = vec3<f32>(mirrors / (F0 * table.x + table.y));
    lit.diffuse = vec3<f32>(white * (1.0 - mirrors));
    let point = Point(lit_at, to_eye, lit, roughness, 0.0, 1.0, false, 1.0, vec3<f32>(0.0));

    let through = (1.0 - mirrors) * (1.0 - foam);
    var fog = vec4<f32>(0.0);
    if textureDimensions(fog_map).x > 1u { fog = fog_seen(p); }
    if water_in_air() && !is_below {
        let air = air_before(water_air, smooth_sampler, (vec2<f32>(pixel) + 0.5) * view.viewport.zw, far);
        fog += air * (1.0 - fog.a);
    }
    // The picture behind has all the fog as far as the ground. The part of it in front of the water loses no colour.
    let passes = through * share_behind;
    var light = seen * through + (1.0 - passes) * fog.rgb + (sent * through + mirrored * mirrors * (1.0 - foam * 0.5) + lit.diffuse / PI * from_above) * (1.0 - fog.a);
    var visibility = -1.0;
    if open_water() && !is_below && reach.fall == 0.0 && on_water.open.g > 0.0 {
        visibility = on_water.from_sun.g / on_water.open.g;
    }
    light += pane_with_sun(point, max(light.r, max(light.g, light.b)) * 0.002, visibility) * (1.0 - fog.a);
    if RIVERS && reach.fall > 0.0 {
        // The sun goes on inside white water, so what stands edge-on to it is lit too, and some comes out behind. `pane_direct` has what
        // meets the front of a smooth wall already. With that alone a fall with the sun beside it was white and grey in blotches.
        let faces_sun = -dot(n, environment.sun_direction);
        let spread = 0.25 * ((1.0 + faces_sun) * (1.0 + faces_sun) + GOES_THROUGH * (1.0 - faces_sun) * (1.0 - faces_sun)) - max(faces_sun, 0.0);
        light += lit.diffuse / PI * from_sun * (spread / max(-environment.sun_direction.y, 0.1) * reach.fall * (1.0 - fog.a));
    }
    if is_inside { light = through_water(w, pixel, light, far); }
    if RIVERS && cut != NO_CUT && reach.shown < 1.0 { light = mix(textureLoad(behind, pixel, 0).rgb, light, smoothstep(0.0, 1.0, reach.shown)); }
    if open_water() && TRIAL_OPEN_WATER == 2u { light = (seen + sent) * through; }
    if open_water() && TRIAL_OPEN_WATER == 3u { light = mirrored * mirrors * (1.0 - foam * 0.5); }
    textureStore(with_water, pixel, vec4<f32>(clamp(light, vec3<f32>(0.0), vec3<f32>(BRIGHTEST)), 1.0));

    // The antialiasing goes with what is mostly seen, the surface or the ground.
    if dot(passes, LUMA) < 0.5 {
        // What is seen on a river goes along with it.
        let gone = normalize(vec3<f32>(reach.along.x, reach.slope, reach.along.y) + vec3<f32>(0.0, 1.0e-6, 0.0)) * (reach.speed * w.passed);
        let before = view.prev_view_proj * vec4<f32>(p - gone + (view.camera_pos - view.prev_camera_pos), 1.0);
        let now = view.view_proj * vec4<f32>(p, 1.0);
        var moved = vec2<f32>(2.0);
        if before.w > 0.0 { moved = clamp(((now.xy / now.w - view.jitter.xy) - (before.xy / before.w - view.jitter.zw)) * vec2<f32>(0.5, -0.5), vec2<f32>(-2.0), vec2<f32>(2.0)); }
        textureStore(water_motion, pixel, vec4<u32>(pack2x16float(moved), 0u, 0u, 0u));
    }
}
