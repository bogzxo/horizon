// tile_bits.wgsl: cs_tile_bits writes what cs_shadow_bits of one_read.wgsl writes, and works on 8 x 8 pixels together. For
// `tile_list` in trial.rs. Goes after one_read.wgsl, whose bindings and reads it uses.
//
// A froxel is 160 pixels wide and reaches far into the picture, so half of its lamps give a pixel nothing. Here the pixels of a
// tile find the box around their places and that around their normals, and share the lamps out among them to see which of them
// reach into it. Every pixel goes over that shorter list, and lighting.wgsl does so too. A lamp is only left out if its light can
// arrive at none of the pixels, so the picture is the same.
//
// With `tile_reads` the pixels share the reads of the shadow maps as well. An edge of a shadow lies in few tiles, and in all others
// each pixel gets the same answer for a lamp. So a few pixels, spread over the tile and over the places of the filter, ask for
// each lamp first, and all 64 invocations share that work. Where they all say the same, the other pixels take their word, and
// where they don't, each asks for itself.
//
// The memory of the group isn't cleared for it, so it clears what it adds to.
@group(0) @binding(15) var<storage, read_write> tile_lamps: array<u32>;

/// How many pixels of a tile ask for a lamp before the others do, 8 or 16, and 0 if each asks for itself. `tile_reads` in trial.rs.
const TRIAL_TILE_READS = 0u;
/// Whether a lamp is asked for by all pixels also where a reader found something close to the edge of the shadow, `tile_careful` there.
const TRIAL_TILE_CAREFUL = 1u;
/// A lamp gives at most this part of the brightest light of a pixel, and then the pixel takes the word of the reader beside it also at
/// the edge of its shadow. `weak_lamps` there.
const TRIAL_WEAK_LAMPS = 0.0;
/// Whether lamps have slots in the second word too, `more_slots` there.
const TRIAL_MORE_SLOTS = 0u;
/// Whether lighting wants to know where all pixels of a tile have the same bits, `tile_edges` there.
const TRIAL_TILE_EDGES = 0u;
const SLOT_WORDS = 1u + TRIAL_MORE_SLOTS;
const READERS = max(TRIAL_TILE_READS, 1u);
/// How much the normal of a pixel may differ from that of the reader beside it, as a cosine, and how far it may be from its plane, as
/// a part of the way to the eye.
const SAME_WAY = 0.7;
const SAME_PLANE = 0.003;

/// Of each pixel, with 1 in `w` where there is a surface.
var<workgroup> places: array<vec4<f32>, 64>;
var<workgroup> normals: array<vec3<f32>, 64>;
struct Extent { lo: vec3<f32>, hi: vec3<f32>, normal_lo: vec3<f32>, normal_hi: vec3<f32> }
/// Of each eight pixels.
var<workgroup> rows: array<Extent, 8>;
/// The lamps of all froxels that the tile is in, those whose light can arrive, and those whose shadow is asked for.
var<workgroup> froxel_lamps: array<atomic<u32>, 32>;
var<workgroup> near_lamps: array<atomic<u32>, 32>;
var<workgroup> asked_lamps: array<atomic<u32>, 32>;
var<workgroup> some_leaf: atomic<u32>;
var<workgroup> some_more: atomic<u32>;
/// For readers: the lamps to ask for, that of each slot, the slots with a lamp, those with several, and what was found for each.
var<workgroup> many_asked: atomic<u32>;
var<workgroup> asked_list: array<u32, 64>;
var<workgroup> lamp_of: array<u32, 64>;
/// The most that the lamp of a slot can give to a pixel of the tile, in lux, and which readers it reaches.
var<workgroup> most_of: array<f32, 64>;
var<workgroup> lit_by: array<atomic<u32>, 32>;
/// The most that a lamp gives to a reader, as the bits of a number, which go up as the number does.
var<workgroup> brightest: atomic<u32>;
var<workgroup> taken: array<atomic<u32>, 2>;
var<workgroup> twice: array<atomic<u32>, 2>;
var<workgroup> some_lit: array<atomic<u32>, 2>;
var<workgroup> some_dark: array<atomic<u32>, 2>;
/// The bits that a pixel of the tile has, and those that one doesn't have.
var<workgroup> some_have: array<atomic<u32>, 2>;
var<workgroup> some_lack: array<atomic<u32>, 2>;

/// The word and the bit of a slot, and a pixel's two words with nothing but that.
fn has_slot(slot: u32) -> bool { return slot < ONE_READ_SUN || (TRIAL_MORE_SLOTS != 0u && slot >= LAMP_MORE); }
fn word_of(slot: u32) -> u32 { return select(0u, 1u, TRIAL_MORE_SLOTS != 0u && slot >= LAMP_MORE); }
fn bit_of(slot: u32) -> u32 { return 1u << (slot & 31u); }
fn bits_of(slot: u32) -> vec2<u32> { return select(vec2<u32>(bit_of(slot), 0u), vec2<u32>(0u, bit_of(slot)), word_of(slot) != 0u); }

fn normal_at(pixel: vec2<u32>) -> vec3<f32> {
    let folded = unpack2x16snorm(textureLoad(gb_normal, pixel, 0).x);
    var normal = vec3<f32>(folded, 1.0 - abs(folded.x) - abs(folded.y));
    normal -= vec3<f32>(select(vec2<f32>(-1.0), vec2<f32>(1.0), normal.xy >= vec2<f32>(0.0)) * max(-normal.z, 0.0), 0.0);
    return normalize(normal);
}

fn around_row(row: u32) -> Extent {
    var all = Extent(vec3<f32>(1.0e30), vec3<f32>(-1.0e30), vec3<f32>(1.0), vec3<f32>(-1.0));
    for (var i = 0u; i < 8u; i++) {
        let place = places[row * 8u + i];
        if place.w == 0.0 { continue; }
        let normal = normals[row * 8u + i];
        all = Extent(min(all.lo, place.xyz), max(all.hi, place.xyz), min(all.normal_lo, normal), max(all.normal_hi, normal));
    }
    return all;
}
fn around_tile() -> Extent {
    var all = rows[0];
    for (var i = 1u; i < 8u; i++) {
        let row = rows[i];
        all = Extent(min(all.lo, row.lo), max(all.hi, row.hi), min(all.normal_lo, row.normal_lo), max(all.normal_hi, row.normal_hi));
    }
    return all;
}

/// Whether the light of a lamp may arrive at a pixel of the tile, and whether one of them asks for its shadow. All of it leaves a
/// little over for rounding.
fn reaches(light: GpuLight, tile: Extent, leaf: bool) -> vec2<bool> {
    let lo = tile.lo - light.position;
    let hi = tile.hi - light.position;
    let nearest = clamp(vec3<f32>(0.0), lo, hi);
    if dot(nearest, nearest) > light.range * light.range * 1.002 { return vec2<bool>(false); }
    if light.kind == 1u && light.cos_outer > 0.0 {
        // How far the ball around the box is from the side of the cone.
        let middle = (lo + hi) * 0.5;
        let radius = length(hi - lo) * 0.5;
        let along = dot(middle, light.direction);
        let aside = sqrt(max(dot(middle, middle) - along * along, 0.0));
        let sine = sqrt(max(1.0 - light.cos_outer * light.cos_outer, 0.0));
        if aside * light.cos_outer - along * sine > radius + 0.002 * (light.range + radius) { return vec2<bool>(false); }
    }
    // The least that a normal of the tile and a way from the lamp to it can have in common.
    let a = tile.normal_lo * lo;
    let b = tile.normal_lo * hi;
    let c = tile.normal_hi * lo;
    let d = tile.normal_hi * hi;
    let least = dot(min(min(a, b), min(c, d)), vec3<f32>(1.0));
    let far = length(max(abs(lo), abs(hi)));
    return vec2<bool>(leaf || least < 1.0e-3 * far, least < (TURNED_AWAY + 1.0e-3) * far);
}

fn strongest_part(color: vec3<f32>) -> f32 { return max(color.x, max(color.y, color.z)); }
/// More lux than a lamp gives to any place of the tile.
fn most_lux(light: GpuLight, tile: Extent) -> f32 {
    let nearest = clamp(vec3<f32>(0.0), tile.lo - light.position, tile.hi - light.position);
    let d2 = dot(nearest, nearest);
    let share = d2 / (light.range * light.range);
    let window = max(1.0 - share * share, 0.0);
    return strongest_part(light.color) * window * window / max(d2, light.source_radius * light.source_radius);
}

/// What a pixel needs to ask for a lamp.
struct Asking { position: vec3<f32>, normal: vec3<f32>, far_off: f32, across: f32, taps: ShadowTaps }

fn asking_at(position: vec3<f32>, normal: vec3<f32>, place: u32) -> Asking {
    var tile = TILE;
    let taps = ShadowTaps(tile[(place + 1u) & 15u], tile[place]);
    return Asking(position, normal, shadow_level_of_detail(position), sun_pixel(position), taps);
}

/// What `ask` finds: the lamp doesn't light the pixel, something is in the way, or nothing is.
const NO_LIGHT = 0u; const DARK = 1u; const LIT = 2u;
fn ask(i: u32, from_here: Asking) -> u32 {
    let from_light = from_here.position - lights[i].position;
    let range = lights[i].range;
    let d2 = dot(from_light, from_light);
    if d2 >= range * range { return NO_LIGHT; }
    let distance = sqrt(max(d2, 1.0e-12));
    let along = from_light / distance;
    if dot(from_here.normal, along) >= TURNED_AWAY { return NO_LIGHT; }
    if lights[i].kind == 1u && dot(lights[i].direction, along) <= lights[i].cos_outer { return NO_LIGHT; }
    let lit = lamp_read(first_local_view(i), lights[i].source_radius, from_light, distance, along, from_here.normal, from_here.far_off,
        from_here.across, from_here.taps);
    return select(DARK, LIT, lit);
}

/// The pixel of a reader in the tile. There is one in each 2 x 2 pixels, or in every other of them, and those of 16 readers have
/// each place of the 4 x 4 pixels of the filter once.
fn reader_at(reader: u32) -> u32 {
    var cell = vec2<u32>(reader & 3u, reader >> 2u);
    if TRIAL_TILE_READS == 8u { cell = vec2<u32>((reader & 1u) * 2u + ((reader >> 1u) & 1u), reader >> 1u); }
    let at = cell * 2u + (cell >> vec2<u32>(1u));
    return at.y * 8u + at.x;
}
/// The reader beside a pixel.
fn reader_of(index: u32) -> u32 {
    let cell = vec2<u32>((index & 7u) >> 1u, index >> 4u);
    if TRIAL_TILE_READS == 8u { return cell.y * 2u + (cell.x >> 1u); }
    return cell.y * 4u + cell.x;
}
fn is_beside(reader: u32, mine: Asking) -> bool {
    let place = places[reader_at(reader)];
    let normal = normals[reader_at(reader)];
    return place.w != 0.0 && dot(normal, mine.normal) > SAME_WAY
        && abs(dot(mine.position - place.xyz, normal)) < SAME_PLANE * length(mine.position);
}

/// Asks for some of the lamps from the places of the readers.
fn read_for_all(index: u32) {
    let jobs = atomicLoad(&many_asked) * READERS;
    for (var job = index; job < jobs; job += 64u) {
        let i = asked_list[job / READERS];
        let at = reader_at(job % READERS);
        let place = places[at];
        if place.w == 0.0 { continue; }
        let answer = ask(i, asking_at(place.xyz, normals[at], (at & 3u) | (((at >> 3u) & 3u) << 2u)));
        let slot = lamp_slots[i];
        if answer == LIT {
            atomicOr(&some_lit[word_of(slot)], bit_of(slot));
            if TRIAL_WEAK_LAMPS > 0.0 {
                let to_light = lights[i].position - place.xyz;
                let facing = max(dot(normals[at], normalize(to_light)), 0.0);
                atomicMax(&brightest, bitcast<u32>(strongest_part(lights[i].color) * arriving(lights[i], to_light) * facing));
                atomicOr(&lit_by[(job % READERS) * 2u + word_of(slot)], bit_of(slot));
            }
        }
        // Something that a reader found on its way to the edge is close to the shadow, even if the reader itself is lit.
        if answer == DARK || (answer == LIT && TRIAL_TILE_CAREFUL != 0u && found_near > 0.0) {
            atomicOr(&some_dark[word_of(slot)], bit_of(slot));
        }
    }
}

/// The bits of the lamps for a pixel, once the readers are done. The sun gives it so many lux.
fn bits_after_readers(index: u32, mine: Asking, words: u32, sun: f32) -> vec2<u32> {
    let reader = reader_of(index);
    let beside = is_beside(reader, mine);
    let weak = TRIAL_WEAK_LAMPS * max(bitcast<f32>(atomicLoad(&brightest)), sun);
    var bits = vec2<u32>(0u);
    var several = vec2<u32>(0u);
    for (var half = 0u; half < SLOT_WORDS; half++) {
        let lit = atomicLoad(&some_lit[half]);
        let shared_slots = atomicLoad(&twice[half]);
        var here = atomicLoad(&taken[half]) & ~shared_slots;
        var found = 0u;
        if beside {
            let known = here & (lit ^ atomicLoad(&some_dark[half]));
            found = known & lit;
            here &= ~known;
        }
        while here != 0u {
            let slot = firstTrailingBit(here);
            here &= here - 1u;
            if TRIAL_WEAK_LAMPS > 0.0 && beside && most_of[half * 32u + slot] < weak {
                found |= atomicLoad(&lit_by[reader * 2u + half]) & (1u << slot);
                continue;
            }
            if ask(lamp_of[half * 32u + slot], mine) == LIT { found |= 1u << slot; }
        }
        if half == 0u { bits.x = found; several.x = shared_slots; } else { bits.y = found; several.y = shared_slots; }
    }
    // Two lamps with the same slot never reach the same point, but both may reach into the tile.
    if any(several != vec2<u32>(0u)) { bits |= bits_of_list(mine, words, several); }
    return bits;
}

/// The bits of all lamps in the list of the tile whose slot is one of these.
fn bits_of_list(mine: Asking, words: u32, slots: vec2<u32>) -> vec2<u32> {
    var bits = vec2<u32>(0u);
    for (var word = 0u; word < words; word++) {
        var here = atomicLoad(&asked_lamps[word]);
        while here != 0u {
            let i = word * 32u + firstTrailingBit(here);
            here &= here - 1u;
            let bit = bits_of(lamp_slots[i]);
            if any((slots & bit) != vec2<u32>(0u)) && ask(i, mine) == LIT { bits |= bit; }
        }
    }
    return bits;
}

@compute @workgroup_size(8, 8)
fn cs_tile_bits(
    @builtin(global_invocation_id) id: vec3<u32>,
    @builtin(workgroup_id) group: vec3<u32>,
    @builtin(local_invocation_index) index: u32,
) {
    let pixel = id.xy;
    let words = select((froxel.light_count + 31u) / 32u, 0u, is_left_out(LEFT_LAMPS));
    atomicStore(&froxel_lamps[index & 31u], 0u);
    atomicStore(&near_lamps[index & 31u], 0u);
    atomicStore(&asked_lamps[index & 31u], 0u);
    atomicStore(&lit_by[index & 31u], 0u);
    if index == 0u {
        atomicStore(&some_leaf, 0u);
        atomicStore(&many_asked, 0u);
        atomicStore(&some_more, 0u);
        atomicStore(&brightest, 0u);
    }
    if index < 2u {
        atomicStore(&taken[index], 0u);
        atomicStore(&twice[index], 0u);
        atomicStore(&some_lit[index], 0u);
        atomicStore(&some_dark[index], 0u);
        atomicStore(&some_have[index], 0u);
        atomicStore(&some_lack[index], 0u);
    }

    var seen = 0.0;
    if all(vec2<f32>(pixel) < view.viewport.xy) { seen = textureLoad(depth, pixel, 0); }
    let is_there = seen != 0.0;                                      // or the sky, which nobody counts
    var mine: Asking;
    var bits = vec2<u32>(0u);
    if is_there {
        let ndc = (vec2<f32>(pixel) + 0.5) * view.viewport.zw * vec2<f32>(2.0, -2.0) + vec2<f32>(-1.0, 1.0);
        let at = view.inv_view_proj * vec4<f32>(ndc, seen, 1.0);
        let place = (pixel.x & 3u) | ((pixel.y & 3u) << 2u);
        mine = asking_at(at.xyz / at.w, normal_at(pixel), place);
        if (environment.flags & SUN_SHADOWS) != 0u && any(environment.sun_color > vec3<f32>(0.0))
            && dot(mine.normal, environment.sun_direction) < TURNED_AWAY && !is_left_out(LEFT_SUN_SHADOW) {
            var sun_places = SUN_TILE;
            bits.x = sun_reads(mine.position, mine.normal, environment.sun_direction, environment.sun_cos_radius, sun_places[place]) << ONE_READ_SUN;
        }
    }
    places[index] = vec4<f32>(mine.position, select(0.0, 1.0, is_there));
    normals[index] = mine.normal;
    workgroupBarrier();

    if index < 8u { rows[index] = around_row(index); }
    if is_there && words != 0u {
        let first = froxel_of(mine.position) * 32u;
        for (var word = 0u; word < words; word++) {
            let mask = light_masks[first + word];
            // Nearly always another pixel was here before.
            if (mask & ~atomicLoad(&froxel_lamps[word])) != 0u { atomicOr(&froxel_lamps[word], mask); }
        }
        let params = textureLoad(gb_params, pixel, 0);
        if (u32(params.a * 255.0 + 0.5) & 15u) == 5u && params.z > 0.0 && atomicLoad(&some_leaf) == 0u { atomicStore(&some_leaf, 1u); }
    }
    workgroupBarrier();

    if words != 0u {
        let tile = around_tile();
        let leaf = atomicLoad(&some_leaf) != 0u;
        for (var i = index; i < froxel.light_count; i += 64u) {
            if ((atomicLoad(&froxel_lamps[i / 32u]) >> (i & 31u)) & 1u) == 0u { continue; }
            let found = reaches(lights[i], tile, leaf);
            if found.x { atomicOr(&near_lamps[i / 32u], 1u << (i & 31u)); }
            let slot = lamp_slots[i];
            if TRIAL_MORE_SLOTS != 0u && found.x && slot >= LAMP_MORE { atomicStore(&some_more, TILE_HAS_MORE); }
            if !found.y || !has_slot(slot) { continue; }
            atomicOr(&asked_lamps[i / 32u], 1u << (i & 31u));
            if TRIAL_TILE_READS == 0u { continue; }
            let half = word_of(slot);
            if (atomicOr(&taken[half], bit_of(slot)) & bit_of(slot)) == 0u {
                lamp_of[half * 32u + (slot & 31u)] = i;
                if TRIAL_WEAK_LAMPS > 0.0 { most_of[half * 32u + (slot & 31u)] = most_lux(lights[i], tile); }
                asked_list[atomicAdd(&many_asked, 1u) & 63u] = i;
            } else {
                atomicOr(&twice[half], bit_of(slot));
            }
        }
    }
    workgroupBarrier();

    if index < words {
        let across = (textureDimensions(bits_out).x + 7u) / 8u;
        tile_lamps[(group.y * across + group.x) * words + index] = atomicLoad(&near_lamps[index & 31u]);
    }
    if TRIAL_TILE_READS != 0u && !is_left_out(LEFT_LAMP_SHADOWS) {
        read_for_all(index);
        workgroupBarrier();
    }
    if is_there && !is_left_out(LEFT_LAMP_SHADOWS) {
        var sun = 0.0;
        if TRIAL_WEAK_LAMPS > 0.0 && (bits.x >> ONE_READ_SUN) == (1u << ONE_READ_SUN_BITS) - 1u {
            sun = strongest_part(environment.sun_color) * max(-dot(mine.normal, environment.sun_direction), 0.0);
        }
        if TRIAL_TILE_READS != 0u { bits |= bits_after_readers(index, mine, words, sun); } else { bits |= bits_of_list(mine, words, vec2<u32>(0xffffffffu)); }
    }
    var edge = 0u;
    if TRIAL_TILE_EDGES != 0u {
        if is_there {
            for (var half = 0u; half < SLOT_WORDS; half++) {
                let mine_here = select(bits.x, bits.y, half != 0u);
                atomicOr(&some_have[half], mine_here);
                atomicOr(&some_lack[half], ~mine_here);
            }
        }
        workgroupBarrier();
        if !is_there {
            textureStore(bits_out, pixel, vec4<u32>(0u, TILE_HAS_EDGE, 0u, 0u));
            return;
        }
        for (var half = 0u; half < SLOT_WORDS; half++) {
            if (atomicLoad(&some_have[half]) & atomicLoad(&some_lack[half])) != 0u { edge = TILE_HAS_EDGE; }
        }
    }
    if !is_there { return; }
    bits.y |= atomicLoad(&some_more) | edge;
    textureStore(bits_out, pixel, vec4<u32>(bits, 0u, 0u));
    if COUNTS_READS {
        tile_listed = 0u;
        for (var word = 0u; word < words; word++) { tile_listed += countOneBits(atomicLoad(&near_lamps[word])); }
        count_pixel(pixel, mine.position, mine.normal);
    }
}
