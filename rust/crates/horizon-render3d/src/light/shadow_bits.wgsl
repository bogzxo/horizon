// shadow_bits.wgsl: cs_shadow_bits (plan section 7.2), which lights reach a pixel, with one bit a lamp and four for the sun. The
// second word stays empty. Put it after common.wgsl, types.wgsl, shadow.wgsl and froxels.wgsl.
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
@group(0) @binding(4) var depth: texture_depth_2d;
@group(0) @binding(6) var gb_normal: texture_2d<u32>;
@group(0) @binding(7) var gb_params: texture_2d<f32>;
@group(0) @binding(12) var bits_out: texture_storage_2d<rg32uint, write>;
@group(1) @binding(0) var<storage, read> lights: array<GpuLight>;
@group(1) @binding(1) var<storage, read> light_masks: array<u32>;
@group(1) @binding(4) var<storage, read> lamp_slots: array<u32>;

const SUN_SHADOWS = 4u;
/// Whether the lamp that lights a pixel most is also kept from it by things too small for its shadow map, `near_things` in trial.rs.
const TRIAL_NEAR_THINGS = 0u;
/// Whether a leaf that the sun shines on from behind asks for the shadow on its other side here, `leaf_bits` in trial.rs.
const TRIAL_LEAF_BITS = 0u;
/// Beside the sun a lamp with a smaller part of its light needs no such shadow.
const BESIDE_SUN = 0.05;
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

/// What `lamp_read` found last on its way to the edge of the shadow, 0 for nothing.
var<private> found_near: f32 = 0.0;

/// Whether a light with its shadow views from `first` on reaches a point. `pixel` is the size of a pixel there, in metres.
fn lamp_read(first: u32, source_radius: f32, from_light: vec3<f32>, distance: f32, along: vec3<f32>, shading: vec3<f32>,
    far_off: f32, pixel: f32, taps: ShadowTaps) -> bool {
    found_near = 0.0;
    if first == 0u { return true; }
    let normal = shadow_facing(shading, along);
    let finest = shadow_views[first].texel_m * distance;
    let level = lamp_level_near(log2(max(pixel, 1e-9) / max(finest, 1e-9)) + bitcast<f32>(shadow_table[SHADOW_COARSER]));
    let texel = finest * f32(1u << level);
    let widest = SHADOW_REACH * texel;
    let search = clamp(source_radius * 2.0, SHADOW_SHARP * texel, widest);
    let push = lamp_push(first, level, from_light, search);
    let maps = lamp_maps(first);
    let ratio = local_ratio(maps, from_light + shadow_spread(taps.search, along, normal) * search, normal, finest, far_off, level, push);
    found_near = ratio;
    let radius = clamp(source_radius * ratio, SHADOW_SHARP * texel, widest);
    return local_ratio(maps, from_light + shadow_spread(taps.edge, along, normal) * radius, normal, finest, far_off, level, push) <= 0.0;
}

/// Whether the sun reaches a point, asked at `SUN_BITS` places of the filter, with a bit for each. They look for what
/// throws the shadow together and all take the width it gives. With a search each, those that found nothing drew a hard
/// edge into the middle of a soft one.
fn sun_reads(position: vec3<f32>, shading: vec3<f32>, direction: vec3<f32>, cos_radius: f32, places: array<vec2<f32>, 4>) -> u32 {
    if !has_sun_shadow() { return (1u << SUN_BITS) - 1u; }
    var taps = places;
    let normal = shadow_facing(shading, direction);
    let level = sun_level(position);
    let sharp = SHADOW_SHARP * shadow_views[level].texel_m;
    let slope = sqrt(max(1.0 - cos_radius * cos_radius, 0.0)) / max(cos_radius, 0.1);
    // Things up to 50 m away soften the edge. The search is as wide as the penumbra those would have.
    let search = max(slope * 50.0, sharp);
    let search_level = sun_filter_level(level, search);
    let push = sun_push(level, position, search);
    let middle = max(sun_gap(level, position, normal, push), 0.0);
    var gaps = middle;
    var found = select(0.0, 1.0, middle > 0.0);
    for (var i = 0u; i < SUN_BITS; i++) {
        let gap = max(sun_gap(search_level, position + shadow_spread(taps[i], direction, normal) * search, normal, push), 0.0);
        gaps += gap;
        found += select(0.0, 1.0, gap > 0.0);
    }
    let axis = max(max(abs(direction.x), abs(direction.y)), abs(direction.z));
    let radius = clamp(slope * gaps / max(found, 1.0) / axis, sharp, search);
    let edge_level = sun_filter_level(level, radius);
    var lit = 0u;
    for (var i = 0u; i < SUN_BITS; i++) {
        let at = position + shadow_spread(taps[i], direction, normal) * radius;
        lit |= select(0u, 1u << i, sun_gap(edge_level, at, normal, push) <= 0.0);
    }
    return lit;
}

/// The way a pixel looks when it asks for the sun. What comes through a leaf arrives on its other side, and on the side that is
/// seen the sun gives it nothing then, so nobody misses the bits of that one.
fn sunny_side(pixel: vec2<u32>, normal: vec3<f32>) -> vec3<f32> {
    if TRIAL_LEAF_BITS == 0u || dot(normal, environment.sun_direction) <= 0.0 { return normal; }
    let params = textureLoad(gb_params, pixel, 0);
    let shines = (u32(params.a * 255.0 + 0.5) & 15u) == 5u && params.z > 0.0;
    return select(normal, -normal, shines);
}

@compute @workgroup_size(8, 8)
fn cs_shadow_bits(@builtin(global_invocation_id) id: vec3<u32>) {
    let pixel = id.xy;
    if any(vec2<f32>(pixel) >= view.viewport.xy) { return; }
    let seen = textureLoad(depth, pixel, 0);
    if seen == 0.0 { return; }                                       // the sky, which nobody counts
    let ndc = (vec2<f32>(pixel) + 0.5) * view.viewport.zw * vec2<f32>(2.0, -2.0) + vec2<f32>(-1.0, 1.0);
    let at = view.inv_view_proj * vec4<f32>(ndc, seen, 1.0);
    let position = at.xyz / at.w;
    let folded = unpack2x16snorm(textureLoad(gb_normal, pixel, 0).x);
    var normal = vec3<f32>(folded, 1.0 - abs(folded.x) - abs(folded.y));
    normal -= vec3<f32>(select(vec2<f32>(-1.0), vec2<f32>(1.0), normal.xy >= vec2<f32>(0.0)) * max(-normal.z, 0.0), 0.0);
    normal = normalize(normal);

    let place = (pixel.x & 3u) | ((pixel.y & 3u) << 2u);
    var tile = TILE;
    let taps = ShadowTaps(tile[(place + 1u) & 15u], tile[place]);

    var bits = 0u;
    let sunny = sunny_side(pixel, normal);
    if (environment.flags & SUN_SHADOWS) != 0u && any(environment.sun_color > vec3<f32>(0.0))
        && dot(sunny, environment.sun_direction) < TURNED_AWAY && !is_left_out(LEFT_SUN_SHADOW) {
        var places = SUN_TILE;
        bits = sun_reads(position, sunny, environment.sun_direction, environment.sun_cos_radius, places[place]) << LAMP_SUN;
    }
    let words = select((froxel.light_count + 31u) / 32u, 0u, is_left_out(LEFT_LAMPS | LEFT_LAMP_SHADOWS));
    if words != 0u {
        let far_off = shadow_level_of_detail(position);
        let across = sun_pixel(position);
        let first = froxel_of(position) * 32u;
        // The lamp that lights the pixel most, once `TRIAL_NEAR_THINGS` asks for it.
        var most = 0.0;
        if TRIAL_NEAR_THINGS != 0u && (bits >> LAMP_SUN) != 0u {
            let sun = environment.sun_color;
            most = BESIDE_SUN * max(sun.x, max(sun.y, sun.z)) * max(-dot(normal, environment.sun_direction), 0.0);
        }
        var strongest = 0xffffffffu;
        for (var word = 0u; word < words; word++) {
            var here = light_masks[first + word];
            while here != 0u {
                let i = word * 32u + firstTrailingBit(here);
                here &= here - 1u;
                let slot = lamp_slots[i];
                if slot >= LAMP_SUN { continue; }
                let from_light = position - lights[i].position;
                let range = lights[i].range;
                let d2 = dot(from_light, from_light);
                if d2 >= range * range { continue; }
                let distance = sqrt(max(d2, 1.0e-12));
                let along = from_light / distance;
                if dot(normal, along) >= TURNED_AWAY { continue; }
                if lights[i].kind == 1u && dot(lights[i].direction, along) <= lights[i].cos_outer { continue; }
                if lamp_read(first_local_view(i), lights[i].source_radius, from_light, distance, along, normal, far_off, across, taps) {
                    bits |= 1u << slot;
                    if TRIAL_NEAR_THINGS != 0u {
                        let share = d2 / (range * range);
                        let window = max(1.0 - share * share, 0.0);
                        let color = lights[i].color;
                        let lux = max(color.x, max(color.y, color.z)) * window * window * max(-dot(normal, along), 0.0) / max(d2, 1.0e-4);
                        if lux > most { most = lux; strongest = i; }
                    }
                }
                if is_left_out(LEFT_OTHER_LAMPS) { word = words; here = 0u; }
            }
        }
        if TRIAL_NEAR_THINGS != 0u && strongest != 0xffffffffu {
            let maps = first_local_view(strongest);
            let from_light = position - lights[strongest].position;
            let distance = max(length(from_light), 1.0e-6);
            // Without maps nothing was asked, and nothing missed.
            if maps != 0u && is_covered(position, normal, from_light / distance, local_lift(maps, distance, far_off, across), across, place) {
                bits &= ~(1u << lamp_slots[strongest]);
            }
        }
    }
    textureStore(bits_out, pixel, vec4<u32>(bits, 0u, 0u, 0u));
    if COUNTS_READS { count_pixel(pixel, position, normal); }
}
