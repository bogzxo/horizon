// shadow_bits.wgsl: the reads of cs_tile_bits (plan section 7.2), which finds the lights that reach a pixel, with one bit a lamp
// and four for the sun. Put it after common.wgsl, types.wgsl, shadow.wgsl and froxels.wgsl, and in front of tile_bits.wgsl.
//
// A soft edge needs many reads of the shadow map. Here each pixel makes one of them, at one of 16 places of the
// filter, and lighting.wgsl counts the bits of the 4 x 4 pixels around its own, which hold each of these places once.
// The places stay the same from frame to frame. When they turned, the edges crawled in a still picture: neighbouring
// pixels share most of their places, so TAA took the noise for a change and followed it. A light whose slot is
// `LAMP_ALONE` found no bit of its own, and lighting asks for its shadow itself.
//
// The sun is far brighter than what lies in its shadow, and its edges can be a hundred pixels wide. There one pixel in 16
// is a step anybody sees. So each pixel reads four places of the filter for the sun, and four bits hold what it found.
@group(0) @binding(0) var<uniform> view: GpuView;
@group(0) @binding(1) var<uniform> environment: GpuEnvironment;
@group(0) @binding(2) var<uniform> froxel: GpuFroxelView;
/// The places of `TILE` and then those of `SUN_TILE`, two in each.
@group(0) @binding(3) var<uniform> filter_places: array<vec4<f32>, 40>;
@group(0) @binding(4) var depth: texture_depth_2d;
@group(0) @binding(6) var gb_normal: texture_2d<u32>;
@group(0) @binding(7) var gb_params: texture_2d<f32>;
@group(0) @binding(12) var bits_out: texture_storage_2d<rg32uint, write>;
@group(1) @binding(0) var<storage, read> lights: array<GpuLight>;
@group(1) @binding(1) var<storage, read> light_masks: array<u32>;
@group(1) @binding(4) var<storage, read> lamp_slots: array<u32>;

const SUN_SHADOWS = 4u;
/// All bits of the sun, in the lowest places.
const ALL_SUN = (1u << SUN_BITS) - 1u;
/// Whether a leaf that the sun shines on from behind asks for the shadow on its other side here, `leaf_bits` in trial.rs.
const TRIAL_LEAF_BITS = 0u;
const TRIAL_FOREST_SUN = 1u;
fn forest_sun() -> bool {
    return TRIAL_FOREST_SUN != 0u && (view.flags & (VIEW_LANDSCAPE_SKY | VIEW_FINE_AIR)) == VIEW_LANDSCAPE_SKY;
}
/// The same for lamps, `leaf_lamps` there.
const TRIAL_LEAF_LAMPS = 1u;
/// Whether the places of a filter are projected together, `sun_once` in trial.rs.
const TRIAL_SUN_ONCE = 0u;
const TRIAL_SUN_FLAT = 0u;
/// Places in the unit disk: of the search for what throws the shadow, and of the filter.
struct ShadowTaps { search: vec2<f32>, edge: vec2<f32> }
/// A normal map may turn a surface away from a light that its neighbours still see. They count this pixel's bit, so it is
/// asked for up to here.
const TURNED_AWAY = 0.35;
/// The place of the filter that each pixel of a 4 x 4 tile reads, in the unit disk. They were searched for by computer, so
/// that any 4 x 4 pixels count an edge of any slant as evenly as possible. With places in no such order, edges had teeth
/// of 4 to 8 pixels.
const TILE = array<vec2<f32>, 16>(
    vec2<f32>(-0.3926, -0.3614), vec2<f32>(-0.4311, 0.5062), vec2<f32>(0.5147, 0.1385), vec2<f32>(0.3504, -0.2294),
    vec2<f32>(0.4644, 0.3559), vec2<f32>(0.3196, -0.4832), vec2<f32>(-0.3028, 0.6475), vec2<f32>(-0.4947, -0.5613),
    vec2<f32>(-0.4075, -0.3880), vec2<f32>(-0.4444, 0.4859), vec2<f32>(0.6071, -0.1947), vec2<f32>(0.2864, 0.2433),
    vec2<f32>(0.4501, 0.3369), vec2<f32>(0.3015, -0.4866), vec2<f32>(-0.4644, -0.5731), vec2<f32>(-0.4207, 0.6166));
/// The same for the sun, four places for each pixel of a tile, spread evenly over the disc of the sun. With the clumps of
/// `TILE` a wide edge had two jumps instead of a slope.
const SUN_TILE = array<array<vec2<f32>, 4>, 16>(
    array<vec2<f32>, 4>(vec2<f32>(-0.4289, -0.6815), vec2<f32>(0.0333, 0.9137), vec2<f32>(0.0037, -0.7552), vec2<f32>(-0.7723, -0.0716)),
    array<vec2<f32>, 4>(vec2<f32>(-0.0632, -0.4880), vec2<f32>(0.9170, 0.3890), vec2<f32>(0.4486, -0.0986), vec2<f32>(-0.1129, 0.1034)),
    array<vec2<f32>, 4>(vec2<f32>(0.8233, -0.2538), vec2<f32>(0.6258, -0.4750), vec2<f32>(-0.0255, 0.5514), vec2<f32>(-0.2531, 0.6047)),
    array<vec2<f32>, 4>(vec2<f32>(-0.7335, 0.3764), vec2<f32>(-0.0827, 0.3078), vec2<f32>(0.6010, 0.3159), vec2<f32>(0.1269, 0.4045)),
    array<vec2<f32>, 4>(vec2<f32>(0.2899, -0.7819), vec2<f32>(-0.6477, -0.6573), vec2<f32>(-0.5058, 0.5467), vec2<f32>(0.7859, 0.2154)),
    array<vec2<f32>, 4>(vec2<f32>(0.7317, -0.0606), vec2<f32>(0.3794, -0.5901), vec2<f32>(0.0173, -0.1969), vec2<f32>(-0.6014, -0.1918)),
    array<vec2<f32>, 4>(vec2<f32>(0.3076, 0.5368), vec2<f32>(-0.8902, 0.1109), vec2<f32>(-0.5720, -0.4430), vec2<f32>(0.3179, 0.7809)),
    array<vec2<f32>, 4>(vec2<f32>(-0.4402, 0.7510), vec2<f32>(0.3811, -0.3792), vec2<f32>(-0.9396, -0.2162), vec2<f32>(-0.1424, 0.7826)),
    array<vec2<f32>, 4>(vec2<f32>(0.1330, -0.5912), vec2<f32>(0.0884, 0.0000), vec2<f32>(0.1207, 0.7023), vec2<f32>(-0.2738, 0.3894)),
    array<vec2<f32>, 4>(vec2<f32>(0.1423, 0.1856), vec2<f32>(-0.5225, 0.0216), vec2<f32>(-0.4867, 0.3386), vec2<f32>(0.5871, -0.6897)),
    array<vec2<f32>, 4>(vec2<f32>(0.2473, -0.1573), vec2<f32>(-0.3561, 0.1470), vec2<f32>(0.1717, -0.3669), vec2<f32>(-0.3824, -0.2216)),
    array<vec2<f32>, 4>(vec2<f32>(-0.2259, -0.6279), vec2<f32>(0.9300, 0.0476), vec2<f32>(0.1310, -0.9388), vec2<f32>(0.7242, 0.5144)),
    array<vec2<f32>, 4>(vec2<f32>(-0.6675, 0.1760), vec2<f32>(0.5744, 0.0773), vec2<f32>(0.3883, 0.3272), vec2<f32>(-0.1578, -0.3038)),
    array<vec2<f32>, 4>(vec2<f32>(-0.4101, -0.8991), vec2<f32>(0.8459, -0.4793), vec2<f32>(0.5422, 0.7874), vec2<f32>(-0.1846, -0.8599)),
    array<vec2<f32>, 4>(vec2<f32>(-0.2611, -0.0462), vec2<f32>(-0.3025, 0.9324), vec2<f32>(0.5841, -0.2699), vec2<f32>(-0.7243, 0.5985)),
    array<vec2<f32>, 4>(vec2<f32>(0.5143, 0.5669), vec2<f32>(-0.3626, -0.4345), vec2<f32>(-0.7703, -0.3650), vec2<f32>(0.3423, 0.1250)));

/// Whether both come from `filter_places`, the switch of that name in trial.rs. On DX12 a table in a shader is no constant: each pixel
/// fills a copy of its own, number by number, before it takes one place out of it.
const TRIAL_FILTER_PLACES = 0u;
fn lamp_places(place: u32) -> ShadowTaps {
    let search = (place + 1u) & 15u;
    if TRIAL_FILTER_PLACES != 0u {
        let a = filter_places[search >> 1u];
        let b = filter_places[place >> 1u];
        return ShadowTaps(select(a.xy, a.zw, (search & 1u) != 0u), select(b.xy, b.zw, (place & 1u) != 0u));
    }
    var tile = TILE;
    return ShadowTaps(tile[search], tile[place]);
}
fn sun_places(place: u32) -> array<vec2<f32>, 4> {
    if TRIAL_FILTER_PLACES != 0u {
        let a = filter_places[8u + place * 2u];
        let b = filter_places[9u + place * 2u];
        return array<vec2<f32>, 4>(a.xy, a.zw, b.xy, b.zw);
    }
    var all_places = SUN_TILE;
    return all_places[place];
}

/// Whether a light with its shadow views from `first` on reaches a point. `now` is the way its light travels to there, and
/// `pixel` the size of a pixel there, in metres.
///
/// The views of a lamp that moves are from where it was some frames ago, so all that is asked of them is measured from there.
/// Measured from where the lamp is by now, a wall it moves away from lies behind itself and is dark.
fn lamp_read(first: u32, source_radius: f32, position: vec3<f32>, now: vec3<f32>, shading: vec3<f32>, far_off: f32, pixel: f32,
    taps: ShadowTaps) -> bool {
    if first == 0u || TRIAL_LAMP_ASKS == 1u { return true; }
    let from_light = position - shadow_views[first].origin;
    let distance = max(length(from_light), 1.0e-6);
    let along = from_light / distance;
    // The lamp has come round to this side since then, of which the views know nothing.
    if dot(shading, now) < 0.0 && dot(shading, along) > 0.0 { return true; }
    let normal = shadow_facing(shading, along);
    let finest = shadow_views[first].texel_m * distance;
    let level = lamp_level_near(log2(max(pixel, 1e-9) / max(finest, 1e-9)) + bitcast<f32>(shadow_table[SHADOW_COARSER]));
    let texel = finest * f32(1u << level);
    let widest = SHADOW_REACH * texel;
    let search = clamp(source_radius * 2.0, SHADOW_SHARP * texel, widest);
    let push = lamp_push(first, level, from_light, search);
    let maps = lamp_maps(first);
    let ratio = local_ratio(maps, from_light + shadow_spread(taps.search, along, normal) * search, normal, finest, far_off, level, push);
    let radius = clamp(source_radius * ratio, SHADOW_SHARP * texel, widest);
    return local_ratio(maps, from_light + shadow_spread(taps.edge, along, normal) * radius, normal, finest, far_off, level, push) <= 0.0;
}

/// Whether a question for the shadow of a lamp is worked out with less, `short_ask` in trial.rs. Nearly all of what it costs is the way
/// to the place in the map and not the read.
const TRIAL_SHORT_ASK = 0u;
/// `shadow_spread` for any place of a filter: `x` times its first number and `y` times its second.
struct SpreadWays { x: vec3<f32>, y: vec3<f32> }
/// `cosine` is that of `normal` and `along`.
fn spread_ways(along: vec3<f32>, normal: vec3<f32>, cosine: f32) -> SpreadWays {
    // `along` crossed with the axis up, or with that to the right where it is steep.
    let steep = abs(along.y) >= 0.9;
    let one = select(-along.z, along.z, steep);
    let other = select(along.x, -along.y, steep);
    let size = inverseSqrt(one * one + other * other);
    let side = select(vec3<f32>(one, 0.0, other), vec3<f32>(0.0, one, other), steep) * size;
    let up = cross(along, side);
    let slope = along / min(cosine, -0.15);
    return SpreadWays(side - slope * dot(normal, side), up - slope * dot(normal, up));
}
fn lamp_offset(wide: f32, far_off: f32) -> f32 { return max(SHADOW_OFFSET * wide, 0.5 * wide + far_off); }
/// `lamp_read` with everything that both looks at the map have in common worked out once. `now` needs no length of its own.
fn lamp_read_short(first: u32, source_radius: f32, position: vec3<f32>, now: vec3<f32>, shading: vec3<f32>, far_off: f32, pixel: f32,
    taps: ShadowTaps) -> bool {
    if first == 0u || TRIAL_LAMP_ASKS == 1u { return true; }
    let from_light = position - shadow_views[first].origin;
    let distance = max(length(from_light), 1.0e-6);
    let along = from_light / distance;
    var cosine = dot(shading, along);
    if cosine > 0.0 && dot(shading, now) < 0.0 { return true; }
    // The same as `shadow_facing`.
    var normal = shading;
    if cosine > -0.05 {
        normal = normalize(shading - along * (cosine + 0.05));
        cosine = dot(normal, along);
    }
    let finest = shadow_views[first].texel_m * distance;
    let level = lamp_level_near(log2(max(pixel, 1e-9) / max(finest, 1e-9)) + bitcast<f32>(shadow_table[SHADOW_COARSER]));
    let texel = finest * f32(1u << level);
    let widest = SHADOW_REACH * texel;
    let search = clamp(source_radius * 2.0, SHADOW_SHARP * texel, widest);
    let push = lamp_push(first, level, from_light, search);
    let maps = lamp_maps(first);
    let ways = spread_ways(along, normal, cosine);
    let middle = from_light + normal * lamp_offset(texel, far_off);
    let away = ways.x * taps.search.x + ways.y * taps.search.y;
    let ratio = lamp_ratio(maps, middle + away * search, normal, finest, far_off, level, push);
    let radius = clamp(source_radius * ratio, SHADOW_SHARP * texel, widest);
    let edge = ways.x * taps.edge.x + ways.y * taps.edge.y;
    return lamp_ratio(maps, middle + edge * radius, normal, finest, far_off, level, push) <= 0.0;
}
/// `local_ratio` for a point that is off its surface already as far as `wanted` asks for.
fn lamp_ratio(maps: LampMaps, start: vec3<f32>, normal: vec3<f32>, finest: f32, far_off: f32, wanted: u32, push: LampPush) -> f32 {
    var p = start;
    var level = wanted;
    for (var round = 0u; round < 2u; round++) {
        var view = maps.first;
        var across: vec2<f32>;
        var w: f32;
        if maps.is_cube {
            let a = abs(p);
            w = max(a.x, max(a.y, a.z));
            if a.x == w {
                across = vec2<f32>(select(p.z, -p.z, p.x < 0.0), p.y);
                view += select(0u, 1u, p.x < 0.0);
            } else if a.y == w {
                across = vec2<f32>(p.x, select(p.z, -p.z, p.y < 0.0));
                view += select(2u, 3u, p.y < 0.0);
            } else {
                across = vec2<f32>(select(-p.x, p.x, p.z < 0.0), p.y);
                view += select(4u, 5u, p.z < 0.0);
            }
        } else {
            let clip = maps.to_clip * vec4<f32>(p, 1.0);
            w = clip.w;
            across = clip.xy;
        }
        if w <= maps.near || any(abs(across) >= vec2<f32>(w)) { return 0.0; }
        let place = across / w * vec2<f32>(0.5, -0.5) + 0.5;
        let answer = lamp_answer(view, level, vec2<u32>(place * f32(LAMP_PAGES >> level)));
        if answer == 0u { return 0.0; }
        let there = answer >> 16u;
        if there == level || round == 1u {
            if TRIAL_LAMP_ASKS == 2u { return max((place.x + place.y) * 1.0e-9 * w / maps.near - 1.0, 0.0); }
            return max(lamp_depth(answer, place, view, w, maps.near, p, normal, push) * w / maps.near - 1.0, 0.0);
        }
        p += normal * (lamp_offset(finest * f32(1u << there), far_off) - lamp_offset(finest * f32(1u << level), far_off));
        level = there;
    }
    return 0.0;
}

/// What a pixel knows about the sun before it asks for its edge: the level it reads, how wide the edge is, and which answers it still
/// can get. `is_dark` when the sun's centre doesn't reach the pixel itself, `is_turned` when its surface seems to face away from
/// the sun and `normal` is another than its own. `reach` is only for a sun that moves.
struct SunLook { normal: vec3<f32>, level: u32, push: vec4<f32>, radius: f32, can_be: u32, is_dark: bool, is_turned: bool, reach: SunReach }
const SUN_OPEN = 1u; const SUN_CLOSED = 2u;

/// Looks for what throws the shadow of the sun on a point, at its middle and at `SUN_BITS` places. They look together and all take
/// the width they find. With a search each, those that found nothing drew a hard edge into the middle of a soft one.
fn sun_look(position: vec3<f32>, shading: vec3<f32>, direction: vec3<f32>, cos_radius: f32, places: array<vec2<f32>, 4>) -> SunLook {
    return sun_search(position, shading, direction, cos_radius, places, SUN_BITS, 0u);
}

// A single lookup replaces the blocker search AND edge filter only
// inside one certified 8x8 cell on a static page. Both filters fit the
// search radius. Grazing receivers can move by up to seven radii along
// the sun. Allow for the normal bias changing with distance as well.
fn uniform_sun(level: u32, position: vec3<f32>, normal: vec3<f32>, radius: f32) -> u32 {
    let table = shadow_views[6].light;
    if table == 0u || sun_moves() { return 0u; }
    let map = sun_map(level, position, normal, vec4<f32>(0.0));
    let entry = sun_page(map, map.clip);
    if entry == 0u { return 0u; }
    let texel = sun_texel(map.clip);
    let page = sun_entry(level, vec2<u32>(texel) / SHADOW_PAGE);
    let words = table + (entry - 1u) * 257u;
    if shadow_table[words] != page + 1u { return 0u; }
    let cell = vec2<u32>(texel) / 8u;
    let record = shadow_table[words + 1u + (cell.y & 15u) * 16u + (cell.x & 15u)];
    if (record & 0x80000000u) == 0u { return 0u; }
    let scale = shadow_views[level].texel_m;
    let far = vec3<f32>(length(position) + radius * 8.0, 0.0, 0.0);
    let bias = shadow_offset(far, max(scale, 2.0 * sun_pixel(far)))
             - shadow_offset(position, max(scale, 2.0 * sun_pixel(position)));
    let edge = abs(texel - (vec2<f32>(cell) * 8.0 + 4.0));
    if max(edge.x, edge.y) + (radius + bias) / scale >= 3.98 { return 0u; }
    let raw = bitcast<f32>(record & 0x7fffffffu);
    let depth = select(0.0, raw + bitcast<f32>(shadow_table[SHADOW_DEPTH_SHIFT + entry - 1u]), raw != 0.0);
    let gap = (depth - map.clip.z) * SUN_DEPTH_RANGE;
    if abs(gap) <= 8.0 * radius + bias + 0.02 { return 0u; }
    return select(SUN_OPEN, SUN_CLOSED, gap > 0.0);
}

// The short search keeps its centre sample and blocker estimate when a neighbouring pixel
// disagrees. The subsequent edge filter still reads all four places on every such pixel.
fn sun_search(position: vec3<f32>, shading: vec3<f32>, direction: vec3<f32>, cos_radius: f32,
              places: array<vec2<f32>, 4>, count: u32, start: u32) -> SunLook {
    let normal = shadow_facing(shading, direction);
    if !has_sun_shadow() { return SunLook(normal, 0u, vec4<f32>(0.0), 0.0, SUN_OPEN, false, false, SunReach(0.0, 0.0)); }
    var taps = places;
    let level = sun_level(position);
    let sharp = SHADOW_SHARP * shadow_views[level].texel_m;
    let slope = sqrt(max(1.0 - cos_radius * cos_radius, 0.0)) / max(cos_radius, 0.1);
    // Things up to 50 m away soften the edge. The search is as wide as the penumbra those would have.
    let search = max(slope * 50.0, sharp);
    let search_level = sun_filter_level(level, search);
    let push = sun_push(level, position, search);
    if TRIAL_SUN_FLAT != 0u && level == search_level && push.w == 0.0 && (view.flags & VIEW_LANDSCAPE_SKY) != 0u {
        let answer = uniform_sun(level, position, normal, search);
        if answer != 0u {
            return SunLook(normal, level, push, -1.0, answer, answer == SUN_CLOSED, false, SunReach(0.0, 0.0));
        }
    }
    let middle = max(sun_gap(level, position, normal, push), 0.0);
    var reach = SunReach(0.0, 0.0);
    var gaps = middle;
    var found = select(0u, 1u, middle > 0.0);
    // Each has a loop of its own, so that a sun that stands still doesn't pay for one that moves.
    if TRIAL_SUN_ONCE != 0u || sun_moves() {
        let around = sun_filter(search_level, position, normal, direction, search, push);
        reach = sun_reached(reach, middle);
        for (var i = start; i < start + count; i++) {
            let gap = max(sun_filter_gap(around, taps[i], sun_guess(i, direction), position, normal, push, direction), 0.0);
            gaps += gap;
            found += select(0u, 1u, gap > 0.0);
            reach = sun_reached(reach, gap);
        }
    } else {
        for (var i = start; i < start + count; i++) {
            let gap = max(sun_gap(search_level, position + shadow_spread(taps[i], direction, normal) * search, normal, push), 0.0);
            gaps += gap;
            found += select(0u, 1u, gap > 0.0);
        }
    }
    let axis = max(max(abs(direction.x), abs(direction.y)), abs(direction.z));
    let radius = clamp(slope * gaps / max(f32(found), 1.0) / axis, sharp, search);
    // In a wide shadow small holes give a little light that only the reads of the edge find, so nobody takes it for dark.
    let dark = found == count + 1u && radius <= 2.0 * sharp;
    let can_be = select(select(SUN_OPEN | SUN_CLOSED, SUN_CLOSED, dark), SUN_OPEN, found == 0u);
    return SunLook(normal, level, push, radius, can_be, middle > 0.0, dot(shading, direction) > -0.05, reach);
}

/// Which answers a pixel can get after two reads, at its middle and at one place of the search. The 64 pixels of a tile look at all 64
/// places of `SUN_TILE` once, so where all of them say the same nobody has to look any further.
fn sun_first(position: vec3<f32>, shading: vec3<f32>, direction: vec3<f32>, cos_radius: f32, places: array<vec2<f32>, 4>, which: u32) -> u32 {
    var place = places;
    if !has_sun_shadow() { return SUN_OPEN; }
    let normal = shadow_facing(shading, direction);
    let level = sun_level(position);
    let sharp = SHADOW_SHARP * shadow_views[level].texel_m;
    let slope = sqrt(max(1.0 - cos_radius * cos_radius, 0.0)) / max(cos_radius, 0.1);
    let search = max(slope * 50.0, sharp);
    let push = sun_push(level, position, search);
    let middle = sun_gap(level, position, normal, push);
    let search_level = sun_filter_level(level, search);
    let at = position + shadow_spread(place[which], direction, normal) * search;
    var beside = 0.0;
    if sun_moves() {
        beside = sun_gap_there(search_level, at, normal, push, sun_guess(which, direction), direction);
    } else {
        beside = sun_gap(search_level, at, normal, push);
    }
    if middle <= 0.0 && beside <= 0.0 { return SUN_OPEN; }
    let axis = max(max(abs(direction.x), abs(direction.y)), abs(direction.z));
    // The same as `dark` in `sun_look`.
    let dark = middle > 0.0 && beside > 0.0 && slope * max(middle, beside) / axis <= 2.0 * sharp;
    return select(SUN_OPEN | SUN_CLOSED, SUN_CLOSED, dark);
}

/// Whether places behind a wall give no light, `behind_walls` in trial.rs.
const TRIAL_BEHIND_WALLS = 1u;
/// Whether a place of the filter around a pixel, `away` from its `position`, lies behind another surface that is seen there. The
/// places lie in the plane of the pixel's surface, and beside a wall some of them are inside of it or on its other side, where the
/// sun may shine. A map of the sun has only what is nearest to it, so it can't tell a closed room from a roof on posts, but the
/// screen can. Far away the texels are so large that places reach through walls of 20 cm, and the edges of a closed hall had
/// lines of sunlight. Past the edge of the picture nobody knows, and there the few pixels beside it take no light from it: a little
/// more shade at the end of a shadow is less to see than a line of light in a dark room.
///
/// What is seen counts as a plane without an end at first. Where the way to the place goes through that plane, a second look tells
/// whether the wall is there too, or has ended and there is open ground behind.
fn is_behind(pixel: vec2<u32>, position: vec3<f32>, normal: vec3<f32>, away: vec3<f32>) -> bool {
    if is_behind_from(pixel, position, normal, away, vec3<f32>(0.0)) { return true; }
    // On a surface that is seen very flat, a place behind the wall at its end is still shown by a pixel of the surface itself. Two
    // pixels above it is the wall.
    return is_behind_from(pixel, position, normal, away, normal * 2.0 * sun_pixel(position));
}
/// The same, looked for `above` the surface.
fn is_behind_from(pixel: vec2<u32>, position: vec3<f32>, normal: vec3<f32>, away: vec3<f32>, above: vec3<f32>) -> bool {
    let middle = vec2<f32>(pixel) + 0.5;
    let clip = view.view_proj * vec4<f32>(position + away + above, 1.0);
    if clip.w <= 0.0 { return false; }
    let way = on_screen(clip) - middle;
    let steps = max(abs(way.x), abs(way.y));
    let one = way / max(steps, 1.0e-6);
    // Within the pixel it is the next one that way that shows the wall.
    var there = middle + select(way, one, steps < 1.0);
    var wall = vec4<f32>(0.0);
    for (var look = 0u; look < 2u; look++) {
        if any(there < vec2<f32>(0.0)) || any(there >= view.viewport.xy) { return look > 0u || steps < 8.0; }
        let other = vec2<u32>(there);
        let seen = textureLoad(depth, other, 0);
        // The sky, and leaves and blades of grass, which keep nothing apart.
        if seen == 0.0 || (u32(textureLoad(gb_params, other, 0).a * 255.0 + 0.5) & 15u) == 5u { return false; }
        let ndc = (floor(there) + 0.5) * view.viewport.zw * vec2<f32>(2.0, -2.0) + vec2<f32>(-1.0, 1.0);
        let at = view.inv_view_proj * vec4<f32>(ndc, seen, 1.0);
        let place = at.xyz / at.w;
        let facing = normal_at(other);
        if look > 0u && dot(facing, wall.xyz) > 0.9 && abs(dot(wall.xyz, place) - wall.w) < 0.1 * length(away) { return true; }
        // The same surface, with a normal map on it or a little bent.
        if dot(facing, normal) > 0.7 { return false; }
        let before = dot(facing, position - place);
        let through = dot(facing, away);
        if before <= -0.25 * length(away) || before + through >= 0.0 { return false; }
        wall = vec4<f32>(facing, dot(facing, place));
        there = on_screen(view.view_proj * vec4<f32>(position + away * clamp(-before / through, 0.0, 1.0) + above, 1.0));
        if all(above == vec3<f32>(0.0)) { there += one; }
    }
    // Two walls that meet, and the place is behind both.
    return true;
}
fn on_screen(clip: vec4<f32>) -> vec2<f32> {
    return (clip.xy / clip.w * vec2<f32>(0.5, -0.5) + 0.5) * view.viewport.xy;
}

/// Whether the sun reaches a pixel, with a bit for each of the `SUN_BITS` places of the filter.
fn sun_reads(pixel: vec2<u32>, position: vec3<f32>, look: SunLook, direction: vec3<f32>, places: array<vec2<f32>, 4>) -> u32 {
    if !has_sun_shadow() { return ALL_SUN; }
    var taps = places;
    if TRIAL_SUN_FLAT != 0u && look.radius < 0.0 { return select(0u, ALL_SUN, look.can_be == SUN_OPEN); }
    let edge_level = sun_filter_level(look.level, look.radius);
    var lit = 0u;
    // Two loops, as in `sun_look`.
    if TRIAL_SUN_ONCE != 0u || sun_moves() {
        let around = sun_filter(edge_level, position, look.normal, direction, look.radius, look.push);
        let slack = sun_slack(edge_level, look.radius);
        for (var i = 0u; i < SUN_BITS; i++) {
            let gap = sun_gap_now(around, taps[i], look.reach, slack, position, look.normal, look.push, direction);
            if sun_reaches(pixel, position, look, direction, taps[i], gap) { lit |= 1u << i; }
        }
    } else {
        for (var i = 0u; i < SUN_BITS; i++) {
            let gap = sun_gap(edge_level, position + shadow_spread(taps[i], direction, look.normal) * look.radius, look.normal, look.push);
            if sun_reaches(pixel, position, look, direction, taps[i], gap) { lit |= 1u << i; }
        }
    }
    return lit;
}
/// Whether a place of the filter gives a pixel light, when what is nearest to the sun there is `gap` metres in front of it.
fn sun_reaches(pixel: vec2<u32>, position: vec3<f32>, look: SunLook, direction: vec3<f32>, place: vec2<f32>, gap: f32) -> bool {
    if gap > 0.0 { return false; }
    if TRIAL_BEHIND_WALLS == 0u || !look.is_dark { return true; }
    let away = shadow_spread(place, direction, look.normal) * look.radius;
    // A surface that seems to face away from the sun asks for it because of normal maps. Its places lie in a plane that the
    // light only grazes, up to seven widths of the filter towards the sun, which far away is more than a metre. A wall that
    // really faces away had places in front of its other side, and the narrow end of a floor beside it counted their light as
    // its own. So such a place has to be lit without its way towards the sun too.
    if look.is_turned && gap + max(-dot(away, direction), 0.0) > 0.0 { return false; }
    return !is_behind(pixel, position, look.normal, away);
}

/// Whether light comes through the surface of a pixel from its other side, as it does through a leaf.
fn is_leaf(pixel: vec2<u32>) -> bool {
    let params = textureLoad(gb_params, pixel, 0);
    let kind = u32(params.a * 255.0 + 0.5) & 15u;
    return ((kind == 5u || kind == CLASS_SKIN) && params.z > 0.0) || kind == CLASS_HAIR;
}
fn is_foliage(pixel: vec2<u32>) -> bool { return (u32(textureLoad(gb_params, pixel, 0).a * 255.0 + 0.5) & 15u) == 5u; }
fn is_hair(pixel: vec2<u32>) -> bool { return (u32(textureLoad(gb_params, pixel, 0).a * 255.0 + 0.5) & 15u) == CLASS_HAIR; }

/// Metres. Strands lie as far as this above and below the cards that throw their shadow.
const HAIR_LIFT = 0.012;
/// The place that a pixel asks from. Strands ask from above the cards, or those would throw their shadow on them at random.
fn asks_from(pixel: vec2<u32>, position: vec3<f32>, normal: vec3<f32>) -> vec3<f32> {
    return position + normal * select(0.0, HAIR_LIFT, is_hair(pixel));
}

/// The way a pixel looks when it asks for the sun. What comes through a leaf arrives on its other side, and on the side that is
/// seen the sun gives it nothing then, so nobody misses the bits of that one.
fn sunny_side(pixel: vec2<u32>, normal: vec3<f32>) -> vec3<f32> {
    // Light goes through hair from every side.
    if dot(normal, environment.sun_direction) > 0.0 && is_hair(pixel) { return -normal; }
    if (TRIAL_LEAF_BITS == 0u && !forest_sun()) || dot(normal, environment.sun_direction) <= 0.0 { return normal; }
    return select(normal, -normal, is_leaf(pixel));
}
