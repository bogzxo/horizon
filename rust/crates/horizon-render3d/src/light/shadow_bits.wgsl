// shadow_bits.wgsl: cs_shadow_bits (plan section 7.2), which lights reach a pixel, with two bits a light. Put it after
// common.wgsl, types.wgsl, shadow.wgsl and froxels.wgsl.
//
// A soft edge needs many reads of the shadow map. Here each pixel makes a few of them, at its own places of the filter,
// and lighting.wgsl adds up the 4 x 4 pixels around its own, which hold each of these places once.
// Each lamp gets one read. The sun and the two lamps that light a pixel most get three, and two bits hold how many of them
// the light passes, from 0 to `LAMP_READS`: the low bits of all lights in one word and the high bits in the other.
// With one read, an edge a hundred pixels wide has 16 steps anybody sees. Those of the other lamps are lost in the light of
// the strong ones. Where the first reads of 8 x 8 pixels all say the same of a lamp there is no edge, and it gets no more.
// The places stay the same from frame to frame. When they turned, the edges crawled in a still picture: neighbouring
// pixels share most of their places, so TAA took the noise for a change and followed it. A light whose slot is
// `LAMP_ALONE` found no bits of its own, and lighting asks for its shadow itself.
@group(0) @binding(0) var<uniform> view: GpuView;
@group(0) @binding(1) var<uniform> environment: GpuEnvironment;
@group(0) @binding(2) var<uniform> froxel: GpuFroxelView;
@group(0) @binding(4) var depth: texture_depth_2d;
@group(0) @binding(6) var gb_normal: texture_2d<u32>;
@group(0) @binding(7) var gb_params: texture_2d<f32>;
@group(0) @binding(12) var bits_out: texture_storage_2d<rg32uint, write>;
@group(0) @binding(14) var<uniform> probe_volumes: ProbeVolumes;
@group(1) @binding(0) var<storage, read> lights: array<GpuLight>;
@group(1) @binding(1) var<storage, read> light_masks: array<u32>;
@group(1) @binding(4) var<storage, read> lamp_slots: array<u32>;
/// For every 8 x 8 pixels the lamps whose light can arrive at any of them, a bit each. `light_masks` holds all that reach a
/// froxel, which is many times as wide. Only with `tile_lamps` in trial.rs.
@group(0) @binding(15) var<storage, read_write> tile_lamps: array<u32>;

const SUN_SHADOWS = 4u;
/// A normal map may turn a surface away from a light that its neighbours still see. They count this pixel's bits, so it is
/// asked for up to here.
const TURNED_AWAY = 0.35;
/// The places of the filter that each pixel of a 4 x 4 tile reads, in the unit disk. They were searched for by computer, so
/// that all of them lie evenly over the disc, and the first ones of the pixels alone do too.
const TILE = array<array<vec2<f32>, 3>, 16>(
    array<vec2<f32>, 3>(vec2<f32>(-0.7564, 0.2034), vec2<f32>(0.3329, -0.8997), vec2<f32>(0.1455, 0.8523)),
    array<vec2<f32>, 3>(vec2<f32>(0.1742, 0.1264), vec2<f32>(-0.2286, -0.0514), vec2<f32>(0.0545, -0.0113)),
    array<vec2<f32>, 3>(vec2<f32>(-0.4515, 0.0852), vec2<f32>(0.4484, -0.4227), vec2<f32>(0.0355, 0.3740)),
    array<vec2<f32>, 3>(vec2<f32>(0.2706, 0.5040), vec2<f32>(-0.6785, -0.1854), vec2<f32>(0.5481, -0.2930)),
    array<vec2<f32>, 3>(vec2<f32>(0.1480, -0.4520), vec2<f32>(0.0529, 0.6071), vec2<f32>(-0.4091, -0.5176)),
    array<vec2<f32>, 3>(vec2<f32>(0.3844, 0.7382), vec2<f32>(-0.6473, -0.5003), vec2<f32>(0.8951, -0.0540)),
    array<vec2<f32>, 3>(vec2<f32>(0.6909, -0.5073), vec2<f32>(-0.0863, 0.9574), vec2<f32>(-0.4897, -0.8000)),
    array<vec2<f32>, 3>(vec2<f32>(0.9116, 0.2534), vec2<f32>(-0.7641, 0.4818), vec2<f32>(0.4950, -0.7014)),
    array<vec2<f32>, 3>(vec2<f32>(-0.8953, -0.3219), vec2<f32>(0.8208, -0.2884), vec2<f32>(-0.5666, 0.7212)),
    array<vec2<f32>, 3>(vec2<f32>(-0.3077, 0.4453), vec2<f32>(-0.0914, -0.3995), vec2<f32>(0.3998, 0.2474)),
    array<vec2<f32>, 3>(vec2<f32>(-0.4382, -0.3379), vec2<f32>(0.4527, -0.0224), vec2<f32>(-0.2594, 0.5552)),
    array<vec2<f32>, 3>(vec2<f32>(-0.3019, 0.8061), vec2<f32>(-0.2573, -0.7951), vec2<f32>(0.6780, 0.4533)),
    array<vec2<f32>, 3>(vec2<f32>(-0.1773, -0.5838), vec2<f32>(0.5685, 0.3040), vec2<f32>(-0.5006, 0.1198)),
    array<vec2<f32>, 3>(vec2<f32>(0.6499, -0.0307), vec2<f32>(-0.5043, 0.3788), vec2<f32>(0.1668, -0.6648)),
    array<vec2<f32>, 3>(vec2<f32>(-0.0030, -0.9314), vec2<f32>(0.6144, 0.6593), vec2<f32>(-0.9377, 0.0294)),
    array<vec2<f32>, 3>(vec2<f32>(0.2010, -0.2294), vec2<f32>(-0.1050, 0.1790), vec2<f32>(-0.2363, -0.1988)));

/// In which sixteenth of a step each pixel of a tile looks, so that neighbours look at places in between.
const CLOSE_TURNS = array<f32, 16>(0.0, 8.0, 2.0, 10.0, 12.0, 4.0, 14.0, 6.0, 3.0, 11.0, 1.0, 9.0, 15.0, 7.0, 13.0, 5.0);
/// How many of the lamps that light a pixel most get all of their reads, `soft_lamps` in trial.rs, and whether those look for
/// what lies close by, `lamp_contact` there.
const TRIAL_SOFT_LAMPS = 2u;
const TRIAL_LAMP_CONTACT = 1u;
/// Whether lighting gets a list of the lamps in each tile, and whether two pixels share the weak lamps, see trial.rs.
const TRIAL_TILE_LAMPS = 0u;
const TRIAL_SHARED_LAMPS = 0u;
/// Whether highlights and what lies close by are only looked for in tiles that have some, `soft_tiles` there.
const TRIAL_SOFT_TILES = 0u;
/// A lamp with less than this part of the light at a point is shared with the pixel beside it. Its shadow's edge then has 8
/// steps instead of 16, each of them a hundredth of the light at most.
const SHARED_LAMP = 0.1;
/// Metres. The way that is looked along is never longer, and things are taken to be this thick along the line of sight. If
/// they had no end, whatever stands in front of the way would darken what is far behind it.
const CLOSE_REACH = 0.05;
const CLOSE_THICKNESS = 0.015;
/// Whether something near a point keeps a lamp from it. A shadow map is asked some way above the surface and misses what lies
/// below that, like the cutlery on a table, which its texels are too large for anyway. So this follows the light through the
/// depth of the picture for as far as the map has missed. `lift` is how far above the surface that was asked, and `finest` the size
/// of a pixel there as shadows take it.
fn is_covered(position: vec3<f32>, normal: vec3<f32>, along: vec3<f32>, lift: f32, finest: f32, place: u32) -> bool {
    let reach = min(lift / max(-dot(normal, along), 0.15), CLOSE_REACH);
    let clip_here = view.view_proj * vec4<f32>(position, 1.0);
    // Faces of probes and cubes ask for finer shadows than their pixels are, and what stands between two of those is not known.
    let across = vec3<f32>(view.view_proj[0].x, view.view_proj[1].x, view.view_proj[2].x);
    let pixel = max(finest, 2.0 * clip_here.w / (length(across) * view.viewport.x));
    // Nobody sees that.
    if reach < 3.0 * pixel { return false; }
    var turns = CLOSE_TURNS;
    let start = position + normal * (0.5 * pixel);
    let clip_start = view.view_proj * vec4<f32>(start, 1.0);
    let clip_way = view.view_proj * vec4<f32>(-along * reach, 0.0);
    var looks = 8u;
    // Far away the way is only a few pixels long, and more looks would see the same ones again.
    if TRIAL_SOFT_TILES != 0u { looks = u32(clamp(reach / (2.0 * pixel), 3.0, 8.0)); }
    for (var i = 0u; i < looks; i++) {
        let part = (f32(i) + (turns[place] + 0.5) / 16.0) / f32(looks);
        let clip = clip_start + clip_way * part;
        if clip.w <= 0.0 || any(abs(clip.xy) >= vec2<f32>(clip.w)) { break; }
        let ndc = clip.xy / clip.w;
        let nearest = textureLoad(depth, vec2<u32>((ndc * vec2<f32>(0.5, -0.5) + 0.5) * view.viewport.xy), 0);
        if nearest * clip.w <= clip.z { continue; }
        let front = view.inv_view_proj * vec4<f32>(ndc, nearest, 1.0);
        let behind = distance(front.xyz / front.w, start - along * (reach * part));
        if behind > 0.5 * pixel && behind < CLOSE_THICKNESS { return true; }
    }
    return false;
}

/// A lamp that lights a pixel, its way there, and its lux if nothing is in the way.
struct Strong { lamp: u32, lux: f32, along: vec3<f32>, distance: f32 }

/// What the first reads of 8 x 8 pixels say, a bit a slot.
var<workgroup> some_lit: atomic<u32>;
var<workgroup> some_dark: atomic<u32>;
/// The lamps whose light can arrive at one of the 8 x 8 pixels, for up to four such tiles, and where those of the pixel's own
/// begin.
var<workgroup> in_tile: array<atomic<u32>, 128>;
var<private> own_tile: u32 = 0u;
/// Something small keeps a lamp from one of the pixels that look first.
var<workgroup> some_covered: atomic<u32>;
/// What a pixel tells the one beside it: where it is, which slots it asked for, and which of those lamps reach it.
struct Told { position: vec3<f32>, asked: u32, normal: vec3<f32>, lit: u32 }
var<workgroup> told: array<Told, 64>;

/// A pixel between the two rounds of reads.
struct Asked {
    is_there: bool, position: vec3<f32>, normal: vec3<f32>, bits: vec2<u32>, worth: f32, far_off: f32, across: f32,
    strong: Strong, second: Strong,
    first: u32, mine: u32, later: u32,   // its froxel's word in `light_masks`, the slots it asked for and those that are left
    to_eye: vec3<f32>, roughness: f32,
}

/// How many times as strong a lamp is by its highlight, for a surface whose metal nobody knows here. Without it a lamp that
/// mirrors in a knife counted as a weak one, and its shadow had steps.
fn gloss(normal: vec3<f32>, to_eye: vec3<f32>, along: vec3<f32>, roughness: f32, spread: f32) -> f32 {
    let n_h = dot(normal, normalize(to_eye - along));
    let alpha = min(roughness * roughness + spread * 0.5 + 0.002, 1.0);
    let d = n_h * n_h * (alpha * alpha - 1.0) + 1.0;
    let n_l_n_v = max(-dot(normal, along), 0.05) * max(dot(normal, to_eye), 0.05);
    return 1.0 + 0.05 * alpha * alpha / (d * d * n_l_n_v);
}

/// Whether a leaf lies at a pixel, which takes light on both of its sides.
fn is_leaf(params: vec4<f32>) -> bool { return (u32(params.a * 255.0 + 0.5) & 15u) == 5u; }

fn note_in_tile(i: u32) { atomicOr(&in_tile[(own_tile + (i >> 5u)) & 127u], 1u << (i & 31u)); }

/// A lamp as a point sees it if nothing is in the way, with less than no lux if its light can't arrive there.
fn lamp_at(i: u32, position: vec3<f32>, normal: vec3<f32>, to_eye: vec3<f32>, roughness: f32) -> Strong {
    let from_light = position - lights[i].position;
    let range = lights[i].range;
    let d2 = dot(from_light, from_light);
    let distance = sqrt(max(d2, 1.0e-12));
    let along = from_light / distance;
    if d2 >= range * range || (lights[i].kind == 1u && dot(lights[i].direction, along) <= lights[i].cos_outer) {
        return Strong(i, -1.0, along, distance);
    }
    let share = d2 / (range * range);
    let window = max(1.0 - share * share, 0.0);
    let color = lights[i].color;
    let lux = max(color.x, max(color.y, color.z)) * window * window * max(-dot(normal, along), 0.0) / max(d2, 1.0e-4);
    return Strong(i, lux * gloss(normal, to_eye, along, roughness, min(lights[i].source_radius / distance, 1.0)), along, distance);
}

/// Asks for the shadows of the lamps that `wanted` has the slots of, or of all but the weak ones that the pixel beside this one
/// asks for, if `share_below` is more than 0. Those are left in `later`.
fn ask(p: ptr<function, Asked>, to_eye: vec3<f32>, roughness: f32, far: f32, places: array<vec2<f32>, 3>, wanted: u32, share_below: f32,
    odd: u32) -> f32 {
    var arrived = 0.0;
    let words = (froxel.light_count + 31u) / 32u;
    for (var word = 0u; word < words; word++) {
        var here = light_masks[(*p).first + word];
        if far >= ALL_FAR { here &= ~probe_volumes.given[word >> 2u][word & 3u]; }
        while here != 0u {
            let i = word * 32u + firstTrailingBit(here);
            here &= here - 1u;
            let slot = lamp_slots[i];
            if slot >= LAMP_SUN || ((wanted >> slot) & 1u) == 0u { continue; }
            let lamp = lamp_at(i, (*p).position, (*p).normal, to_eye, roughness);
            if lamp.lux < 0.0 || dot((*p).normal, lamp.along) >= TURNED_AWAY { continue; }
            let is_strong = i == (*p).strong.lamp || i == (*p).second.lamp;
            if lamp.lux < share_below && !is_strong && (slot & 1u) != odd { (*p).later |= 1u << slot; continue; }
            (*p).mine |= 1u << slot;
            let maps = first_local_view(i);
            if maps == 0u || local_tap(maps, lights[i].source_radius, lamp.along * lamp.distance, lamp.distance, lamp.along,
                (*p).normal, (*p).far_off, (*p).across, places) {
                (*p).bits |= number_at(slot, LAMP_READS);
                arrived += lamp.lux;
            } else {
                atomicOr(&some_dark, 1u << slot);
            }
        }
    }
    return arrived;
}

/// The number of a light at its place in both words.
fn number_at(slot: u32, lit: u32) -> vec2<u32> { return vec2<u32>(lit & 1u, lit >> 1u) << vec2<u32>(slot); }

/// The sun, and one read of every lamp.
fn first_round(pixel: vec2<u32>, place: u32, places: array<vec2<f32>, 3>) -> Asked {
    var asked: Asked;
    if any(vec2<f32>(pixel) >= view.viewport.xy) { return asked; }
    let seen = textureLoad(depth, pixel, 0);
    if seen == 0.0 { return asked; }                                  // the sky, which nobody counts
    let ndc = (vec2<f32>(pixel) + 0.5) * view.viewport.zw * vec2<f32>(2.0, -2.0) + vec2<f32>(-1.0, 1.0);
    let at = view.inv_view_proj * vec4<f32>(ndc, seen, 1.0);
    let position = at.xyz / at.w;
    let folded = unpack2x16snorm(textureLoad(gb_normal, pixel, 0).x);
    var normal = vec3<f32>(folded, 1.0 - abs(folded.x) - abs(folded.y));
    normal -= vec3<f32>(select(vec2<f32>(-1.0), vec2<f32>(1.0), normal.xy >= vec2<f32>(0.0)) * max(-normal.z, 0.0), 0.0);
    normal = normalize(normal);

    let params = textureLoad(gb_params, pixel, 0);
    let roughness = params.x;
    let leaf = is_leaf(params);
    // As in lighting.wgsl.
    let line = vec3<f32>(view.view_proj[0].z, view.view_proj[1].z, view.view_proj[2].z);
    let to_eye = normalize(select(-position, line, (view.flags & VIEW_ORTHO) != 0u));

    var bits = vec2<u32>(0u);
    // Lux from which on a lamp is worth more than one read. Beside the sun nobody sees the steps of a weak one.
    var worth = 0.0;
    var by_sun = 0.0;
    if (environment.flags & SUN_SHADOWS) != 0u && any(environment.sun_color > vec3<f32>(0.0))
        && dot(normal, environment.sun_direction) < TURNED_AWAY {
        let lit = sun_taps(position, normal, environment.sun_direction, environment.sun_cos_radius, places);
        bits = number_at(LAMP_SUN, lit);
        let sun = environment.sun_color;
        by_sun = max(sun.x, max(sun.y, sun.z)) * max(-dot(normal, environment.sun_direction), 0.0) * f32(lit) / f32(LAMP_READS);
        worth = by_sun * f32(LAMP_READS) * 0.01;
    }
    var far_off = 0.0;
    var across = 0.0;
    var strong = Strong(0u, 0.0, vec3<f32>(0.0), 0.0);
    var second = strong;
    var dark = 0u;
    var first = 0u;
    let words = (froxel.light_count + 31u) / 32u;
    if words != 0u {
        let far = far_inside(position);
        far_off = shadow_level_of_detail(position);
        across = sun_pixel(position);
        first = froxel_of(position) * 32u;
        if TRIAL_SHARED_LAMPS != 0u {
            // How much light there would be without a shadow says which lamps are weak.
            var all = by_sun;
            for (var word = 0u; word < words; word++) {
                var here = light_masks[first + word];
                if far >= ALL_FAR { here &= ~probe_volumes.given[word >> 2u][word & 3u]; }
                while here != 0u {
                    let i = word * 32u + firstTrailingBit(here);
                    here &= here - 1u;
                    let lamp = lamp_at(i, position, normal, to_eye, roughness);
                    if lamp.lux < 0.0 { continue; }
                    if TRIAL_TILE_LAMPS != 0u && (leaf || lamp.lux > 0.0) { note_in_tile(i); }
                    all += lamp.lux;
                    if lamp_slots[i] >= LAMP_SUN { continue; }
                    if lamp.lux > strong.lux {
                        second = strong;
                        strong = lamp;
                    } else if lamp.lux > second.lux {
                        second = lamp;
                    }
                }
            }
            var p = Asked(true, position, normal, bits, max(worth, strong.lux * 0.05), far_off, across, strong, second, first, 0u, 0u, to_eye, roughness);
            let arrived = by_sun + ask(&p, to_eye, roughness, far, places, 0xffffffffu, SHARED_LAMP * all, (pixel.x ^ pixel.y) & 1u);
            // Where the strong lamps are behind something a weak one may be most of the light, and then its edge shows.
            if p.later != 0u && arrived < 0.5 * all {
                ask(&p, to_eye, roughness, far, places, p.later, 0.0, 0u);
                p.later = 0u;
            }
            atomicOr(&some_lit, p.bits.x);
            return p;
        }
        for (var word = 0u; word < words; word++) {
            var here = light_masks[first + word];
            if far >= ALL_FAR { here &= ~probe_volumes.given[word >> 2u][word & 3u]; }
            while here != 0u {
                let i = word * 32u + firstTrailingBit(here);
                here &= here - 1u;
                let slot = lamp_slots[i];
                if TRIAL_TILE_LAMPS == 0u && slot >= LAMP_SUN { continue; }
                let from_light = position - lights[i].position;
                let range = lights[i].range;
                let d2 = dot(from_light, from_light);
                if d2 >= range * range { continue; }
                let distance = sqrt(max(d2, 1.0e-12));
                let along = from_light / distance;
                if TRIAL_TILE_LAMPS == 0u && dot(normal, along) >= TURNED_AWAY { continue; }
                if lights[i].kind == 1u && dot(lights[i].direction, along) <= lights[i].cos_outer { continue; }
                if TRIAL_TILE_LAMPS != 0u {
                    if leaf || dot(normal, along) < 0.0 { note_in_tile(i); }
                    if slot >= LAMP_SUN || dot(normal, along) >= TURNED_AWAY { continue; }
                }
                let maps = first_local_view(i);
                if maps == 0u { bits |= number_at(slot, LAMP_READS); continue; }
                let share = d2 / (range * range);
                let window = max(1.0 - share * share, 0.0);
                let color = lights[i].color;
                var lux = max(color.x, max(color.y, color.z)) * window * window * max(-dot(normal, along), 0.0) / max(d2, 1.0e-4);
                if TRIAL_SOFT_TILES == 0u { lux *= gloss(normal, to_eye, along, roughness, min(lights[i].source_radius / distance, 1.0)); }
                if local_tap(maps, lights[i].source_radius, from_light, distance, along, normal, far_off, across, places) {
                    bits |= number_at(slot, LAMP_READS);
                } else {
                    dark |= 1u << slot;
                }
                if lux > strong.lux {
                    second = strong;
                    strong = Strong(i, lux, along, distance);
                } else if lux > second.lux {
                    second = Strong(i, lux, along, distance);
                }
            }
        }
    }
    atomicOr(&some_lit, bits.x);
    atomicOr(&some_dark, dark);
    worth = max(worth, strong.lux * 0.05);
    return Asked(true, position, normal, bits, worth, far_off, across, strong, second, first, 0u, 0u, to_eye, roughness);
}

/// The other reads of the lamps that light a pixel most, for the slots of which `edges` has a bit, and what lies close by. Only
/// two lamps, so the cost of this does not grow with them.
fn second_round(asked: Asked, edges: u32, place: u32, places: array<vec2<f32>, 3>) -> vec2<u32> {
    var bits = asked.bits;
    var strong = asked.strong;
    for (var round = 0u; round < TRIAL_SOFT_LAMPS; round++) {
        if strong.lux > asked.worth {
            let i = strong.lamp;
            let slot = lamp_slots[i];
            let maps = first_local_view(i);
            let whole = number_at(slot, LAMP_READS);
            var lit = select(0u, LAMP_READS, (bits.x & whole.x) != 0u);
            if (edges & whole.x) != 0u {
                lit = local_taps(maps, lights[i].source_radius, asked.position - lights[i].position, strong.distance, strong.along,
                    asked.normal, asked.far_off, asked.across, places);
            }
            // Without maps nothing was asked, and nothing missed.
            if TRIAL_LAMP_CONTACT != 0u && lit != 0u && maps != 0u {
                let lift = local_lift(maps, strong.distance, asked.far_off, asked.across);
                if is_covered(asked.position, asked.normal, strong.along, lift, asked.across, place) { lit = 0u; }
            }
            bits = (bits & ~whole) | number_at(slot, lit);
        }
        strong = asked.second;
    }
    return bits;
}

// The same with `soft_tiles`: a few pixels look for what lies close by, then the others where one of them has found something.
// How much a lamp mirrors only counts where its shadow has an edge, so nobody works that out elsewhere.

/// Whether something small keeps the strongest lamp from a pixel.
fn is_near_covered(asked: Asked, place: u32) -> bool {
    if TRIAL_LAMP_CONTACT == 0u || TRIAL_SOFT_LAMPS == 0u || asked.strong.lux <= asked.worth { return false; }
    let slot = lamp_slots[asked.strong.lamp];
    let maps = first_local_view(asked.strong.lamp);
    if maps == 0u || ((asked.bits.x >> slot) & 1u) == 0u { return false; }
    let lift = local_lift(maps, asked.strong.distance, asked.far_off, asked.across);
    return is_covered(asked.position, asked.normal, asked.strong.along, lift, asked.across, place);
}

/// The bits of a pixel once all is known, with whether something small keeps the strongest lamp from it.
fn soft_round(asked: Asked, edges: u32, covered: bool, places: array<vec2<f32>, 3>) -> vec2<u32> {
    var bits = asked.bits;
    let mine = edges & ~(1u << LAMP_SUN);
    if mine != 0u && TRIAL_SOFT_LAMPS != 0u {
        var strong = Strong(0u, 0.0, vec3<f32>(0.0), 0.0);
        var second = strong;
        let far = far_inside(asked.position);
        let words = (froxel.light_count + 31u) / 32u;
        for (var word = 0u; word < words; word++) {
            var here = light_masks[asked.first + word];
            if far >= ALL_FAR { here &= ~probe_volumes.given[word >> 2u][word & 3u]; }
            while here != 0u {
                let i = word * 32u + firstTrailingBit(here);
                here &= here - 1u;
                let slot = lamp_slots[i];
                if slot >= LAMP_SUN || ((mine >> slot) & 1u) == 0u { continue; }
                let lamp = lamp_at(i, asked.position, asked.normal, asked.to_eye, asked.roughness);
                if lamp.lux > strong.lux {
                    second = strong;
                    strong = lamp;
                } else if lamp.lux > second.lux {
                    second = lamp;
                }
            }
        }
        for (var round = 0u; round < TRIAL_SOFT_LAMPS; round++) {
            if strong.lux > asked.worth {
                let i = strong.lamp;
                let slot = lamp_slots[i];
                let lit = local_taps(first_local_view(i), lights[i].source_radius, asked.position - lights[i].position, strong.distance,
                    strong.along, asked.normal, asked.far_off, asked.across, places);
                bits = (bits & ~number_at(slot, LAMP_READS)) | number_at(slot, lit);
            }
            strong = second;
        }
    }
    if covered { bits &= ~number_at(lamp_slots[asked.strong.lamp], LAMP_READS); }
    return bits;
}

/// The lamps that were left to the pixel beside this one.
fn take_from_beside(pixel: vec2<u32>, p: ptr<function, Asked>, beside: Told, places: array<vec2<f32>, 3>) {
    // At the edge of a thing the pixel beside this one is on another one.
    let same = dot(beside.normal, (*p).normal) > 0.9
        && abs(dot(beside.position - (*p).position, (*p).normal)) < 0.003 * length((*p).position);
    let known = select(0u, beside.asked, same) & (*p).later;
    (*p).bits |= vec2<u32>(beside.lit & known);
    let left = (*p).later & ~known;
    if left == 0u { return; }
    ask(p, vec3<f32>(0.0, 1.0, 0.0), 1.0, far_inside((*p).position), places, left, 0.0, 0u);
}

@compute @workgroup_size(8, 8)
fn cs_shadow_bits(
    @builtin(global_invocation_id) id: vec3<u32>,
    @builtin(workgroup_id) group: vec3<u32>,
    @builtin(local_invocation_index) index: u32,
) {
    let place = (id.x & 3u) | ((id.y & 3u) << 2u);
    var tile = TILE;
    let places = tile[place];
    var asked = first_round(id.xy, place, places);
    if TRIAL_SHARED_LAMPS != 0u { told[index] = Told(asked.position, asked.mine, asked.normal, asked.bits.x); }
    workgroupBarrier();
    if TRIAL_TILE_LAMPS != 0u {
        let words = (froxel.light_count + 31u) / 32u;
        if index < words {
            let across = (textureDimensions(bits_out).x + 7u) / 8u;
            tile_lamps[(group.y * across + group.x) * words + index] = atomicLoad(&in_tile[index & 31u]);
        }
    }
    if TRIAL_SHARED_LAMPS != 0u && asked.later != 0u { take_from_beside(id.xy, &asked, told[index ^ 1u], places); }
    if TRIAL_SOFT_TILES != 0u {
        // One pixel of each 2 x 2 looks first.
        let is_first = (index & 9u) == 0u;
        var covered = is_first && asked.is_there && is_near_covered(asked, place);
        if covered { atomicOr(&some_covered, 1u); }
        workgroupBarrier();
        if !asked.is_there { return; }
        if !is_first && atomicLoad(&some_covered) != 0u { covered = is_near_covered(asked, place); }
        let soft = soft_round(asked, atomicLoad(&some_lit) & atomicLoad(&some_dark), covered, places);
        textureStore(bits_out, id.xy, vec4<u32>(soft, 0u, 0u));
        return;
    }
    if !asked.is_there { return; }
    let edges = atomicLoad(&some_lit) & atomicLoad(&some_dark);
    textureStore(bits_out, id.xy, vec4<u32>(second_round(asked, edges, place, places), 0u, 0u));
}
