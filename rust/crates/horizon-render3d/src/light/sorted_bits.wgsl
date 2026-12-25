// sorted_bits.wgsl: cs_sorted_bits, which finds the bits of shadow_bits.wgsl for the tiles of one list of sort_tiles.wgsl. The list says
// what they need, and each has a shader that knows of nothing else. Goes after tile_reach.wgsl and tile_work.wgsl.
//
// The pixels of a tile share the reads for lamps. An edge of a shadow lies in few tiles, and in all others each pixel gets the same
// answer for a lamp. So a few pixels, spread over the tile and over the places of the filter, ask for each lamp first. Where they
// all say the same, the other pixels take their word, and where they don't, each has to know for itself.
@group(0) @binding(16) var<storage, read> tile_work: array<u32>;
/// The next frame's `surface_before`.
@group(0) @binding(13) var surface_now: texture_storage_2d<r32uint, write>;

/// What the tiles of the list ask for.
override FOR_SUN: bool = true;
override FOR_LAMPS: bool = true;
/// Some of the lamps have the bits that they had in the frame before.
override FOR_PAST: bool = false;
/// `sort_tiles` in trial.rs. With 1 a pixel leaves what it has to know to all 64 invocations, because a few pixels, on an edge or beside
/// no reader, ask for many lamps and most for none. With 2 it asks by itself, which takes far less shared memory.
const TRIAL_SORT_TILES = 1u;
const EVENLY = TRIAL_SORT_TILES != 2u;
/// Lamps that a tile can ask for together. With more of them each pixel asks for all by itself.
const ROOM = 64u;

/// The lamps that the tile asks for.
var<workgroup> lamp_list: array<u32, ROOM>;
/// A bit for each of them, two words for those that a reader found lit and two for the dark.
var<workgroup> said: array<atomic<u32>, 4>;
/// For each of them two words, with a bit for every pixel that has to know.
var<workgroup> open_questions: array<atomic<u32>, 2u + 126u * u32(TRIAL_SORT_TILES != 2u)>;
/// What the readers found with `lamp_read` for each of the lamps: the sum in the lowest 24 bits and how many found something above them.
var<workgroup> widths: array<atomic<u32>, 1u + 63u * u32(TRIAL_SHARE_WIDTH != 0u)>;
const WIDTH_STEPS = 8192.0;
/// Two words for each pixel, with the slots of the lamps that it found lit in the end.
var<workgroup> found_later: array<atomic<u32>, 2u + 126u * u32(TRIAL_SORT_TILES != 2u)>;

fn bits_of(slot: u32) -> vec2<u32> { return select(vec2<u32>(1u << (slot & 31u), 0u), vec2<u32>(0u, 1u << (slot & 31u)), slot >= LAMP_MORE); }

/// A pixel of the tile, and whether there is a surface.
struct Place { depth: f32, position: vec3<f32>, normal: vec3<f32> }
fn place_at(pixel: vec2<u32>) -> Place {
    var place: Place;
    if any(vec2<f32>(pixel) >= view.viewport.xy) { return place; }
    place.depth = textureLoad(depth, pixel, 0);
    if place.depth == 0.0 { return place; }
    let ndc = (vec2<f32>(pixel) + 0.5) * view.viewport.zw * vec2<f32>(2.0, -2.0) + vec2<f32>(-1.0, 1.0);
    let at = view.inv_view_proj * vec4<f32>(ndc, place.depth, 1.0);
    place.position = at.xyz / at.w;
    place.normal = normal_at(pixel);
    return place;
}
fn pixel_in(corner: vec2<u32>, at: u32) -> vec2<u32> { return corner + vec2<u32>(at & 7u, at >> 3u); }
fn asking_from(place: Place, at: u32) -> Asking {
    return asking_at(place.position, place.normal, (at & 3u) | (((at >> 3u) & 3u) << 2u));
}

/// Whether a lamp lights a pixel, as `NO_LIGHT`, `DARK` or `LIT`.
fn ask(i: u32, from_here: Asking) -> u32 {
    if !shines_on(i, from_here.position, from_here.normal) { return NO_LIGHT; }
    let from_light = from_here.position - lights[i].position;
    let now = from_light / max(length(from_light), 1.0e-6);
    let lit = lamp_read(first_local_view(i), lights[i].source_radius, from_here.position, now, from_here.normal, from_here.far_off,
        from_here.across, from_here.taps);
    return select(DARK, LIT, lit);
}

/// Where the set bit with this number stands in a word, counted from 0.
fn bit_number(word: u32, wanted: u32) -> u32 {
    var rest = word;
    var left = wanted;
    var place = 0u;
    for (var half = 16u; half != 0u; half >>= 1u) {
        let below = countOneBits(rest & ((1u << half) - 1u));
        if left >= below {
            left -= below;
            rest >>= half;
            place += half;
        }
    }
    return place;
}

/// The lamp with this number among those that the tile asks for. `ROOM` of them are looked up at once.
fn lamp_number(record: u32, wanted: u32) -> u32 {
    var before = 0u;
    let words = light_words();
    for (var word = 0u; word < words; word++) {
        let here = tile_work[record + word];
        let many = countOneBits(here);
        if wanted < before + many { return word * 32u + bit_number(here, wanted - before); }
        before += many;
    }
    return 0u;
}
fn many_lamps(record: u32) -> u32 {
    var many = 0u;
    let words = light_words();
    for (var word = 0u; word < words; word++) { many += countOneBits(tile_work[record + word]); }
    return many;
}

/// Leaves what a reader has found for a lamp.
fn tell_width(lamp: u32) {
    if TRIAL_SHARE_WIDTH == 0u || found_ratio <= 0.0 { return; }
    atomicAdd(&widths[lamp], (1u << 24u) + u32(min(found_ratio, 15.0) * WIDTH_STEPS));
}
/// Lets `lamp_read` take the mean of that. Where no reader found anything the edge is as sharp as edges get.
fn take_width(lamp: u32) {
    if TRIAL_SHARE_WIDTH == 0u { return; }
    let all = atomicLoad(&widths[lamp]);
    given_ratio = f32(all & 0xffffffu) / (WIDTH_STEPS * f32(max(all >> 24u, 1u)));
}

/// Asks for some of the lamps from the places of the readers.
fn read_for_all(corner: vec2<u32>, index: u32, many: u32) {
    looks_once = true;
    for (var job = index; job < many * READERS; job += 64u) {
        let at = reader_at(job % READERS);
        let place = place_at(pixel_in(corner, at));
        if place.depth == 0.0 { continue; }
        let lamp = job / READERS;
        found_ratio = 0.0;
        let answer = ask(lamp_list[lamp], asking_from(place, at));
        tell_width(lamp);
        if answer != NO_LIGHT { atomicOr(&said[select(2u, 0u, answer == LIT) + (lamp >> 5u)], 1u << (lamp & 31u)); }
    }
    looks_once = false;
}

/// Goes over what the pixels left, first all questions for the first lamp and then those for the next one. So invocations that run
/// together nearly always ask for the same lamp.
fn read_what_is_left(corner: vec2<u32>, index: u32, many: u32) {
    var lamp = 0u;
    var before = 0u;
    var pixels = vec2<u32>(atomicLoad(&open_questions[0]), atomicLoad(&open_questions[1]));
    var here = countOneBits(pixels.x) + countOneBits(pixels.y);
    for (var job = index; ; job += 64u) {
        while lamp < many && job >= before + here {
            before += here;
            here = 0u;
            lamp++;
            if lamp < many {
                pixels = vec2<u32>(atomicLoad(&open_questions[lamp * 2u]), atomicLoad(&open_questions[lamp * 2u + 1u]));
                here = countOneBits(pixels.x) + countOneBits(pixels.y);
            }
        }
        if lamp >= many { break; }
        let number = job - before;
        let low = countOneBits(pixels.x);
        let is_low = number < low;
        let at = bit_number(select(pixels.y, pixels.x, is_low), select(number - low, number, is_low)) + select(32u, 0u, is_low);
        let i = lamp_list[lamp];
        take_width(lamp);
        if ask(i, asking_from(place_at(pixel_in(corner, at)), at)) != LIT { continue; }
        let slot = lamp_slots[i];
        atomicOr(&found_later[at * 2u + select(0u, 1u, slot >= LAMP_MORE)], 1u << (slot & 31u));
    }
}

/// The bits of all lamps of the tile, each pixel by itself.
fn bits_of_all(record: u32, mine: Asking) -> vec2<u32> {
    var bits = vec2<u32>(0u);
    let words = light_words();
    for (var word = 0u; word < words; word++) {
        for (var here = tile_work[record + word]; here != 0u; here &= here - 1u) {
            let i = word * 32u + firstTrailingBit(here);
            if ask(i, mine) == LIT { bits |= bits_of(lamp_slots[i]); }
        }
    }
    return bits;
}

/// The bits of the lamps. Barriers inside, so all 64 invocations come here.
fn lamp_bits(corner: vec2<u32>, record: u32, index: u32, there: bool, mine: Asking) -> vec2<u32> {
    let wanted = many_lamps(record);
    let many = min(wanted, ROOM);
    if index < 4u { atomicStore(&said[index], 0u); }
    if TRIAL_SHARE_WIDTH != 0u { atomicStore(&widths[index], 0u); }
    if EVENLY {
        atomicStore(&open_questions[index * 2u], 0u);
        atomicStore(&open_questions[index * 2u + 1u], 0u);
        atomicStore(&found_later[index * 2u], 0u);
        atomicStore(&found_later[index * 2u + 1u], 0u);
    }
    if index < many { lamp_list[index] = lamp_number(record, index); }
    workgroupBarrier();
    if wanted <= ROOM { read_for_all(corner, index, many); }
    workgroupBarrier();
    var bits = vec2<u32>(0u);
    if there && wanted > ROOM {
        bits = bits_of_all(record, mine);
    } else if there {
        let reader = place_at(pixel_in(corner, reader_at(reader_of(index))));
        let beside = reader.depth != 0.0 && dot(reader.normal, mine.normal) > SAME_WAY
            && abs(dot(mine.position - reader.position, reader.normal)) < SAME_PLANE * length(mine.position);
        let lit = vec2<u32>(atomicLoad(&said[0]), atomicLoad(&said[1]));
        let dark = vec2<u32>(atomicLoad(&said[2]), atomicLoad(&said[3]));
        // Two lamps with the same slot never reach the same point, but both may reach into the tile, and what the readers of the one
        // say is wrong for the pixels of the other.
        let words = light_words();
        let several = vec2<u32>(tile_work[record + words], tile_work[record + words + 1u]);
        for (var lamp = 0u; lamp < many; lamp++) {
            let i = lamp_list[lamp];
            let own = bits_of(lamp_slots[i]);
            let high = lamp >= 32u;
            let is_lit = ((select(lit.x, lit.y, high) >> (lamp & 31u)) & 1u) != 0u;
            let is_dark = ((select(dark.x, dark.y, high) >> (lamp & 31u)) & 1u) != 0u;
            if beside && is_lit != is_dark && all((several & own) == vec2<u32>(0u)) {
                if is_lit { bits |= own; }
            } else if EVENLY {
                if shines_on(i, mine.position, mine.normal) { atomicOr(&open_questions[lamp * 2u + (index >> 5u)], 1u << (index & 31u)); }
            } else {
                take_width(lamp);
                if ask(i, mine) == LIT { bits |= own; }
            }
        }
    }
    if EVENLY {
        workgroupBarrier();
        if wanted <= ROOM { read_what_is_left(corner, index, many); }
        workgroupBarrier();
        bits |= vec2<u32>(atomicLoad(&found_later[index * 2u]), atomicLoad(&found_later[index * 2u + 1u]));
    }
    return bits;
}

/// Leaves for the next frame what lies in a pixel, and the frame in which its bits were found.
fn remember(pixel: vec2<u32>, place: Place, asked: u32) {
    if !TAKES_TURNS || any(vec2<f32>(pixel) >= view.viewport.xy) { return; }
    var word = 0u;
    if place.depth != 0.0 { word = packed((view.view_proj * vec4<f32>(place.position, 1.0)).w, place.normal, asked & 15u); }
    textureStore(surface_now, pixel, vec4<u32>(word, 0u, 0u, 0u));
}

@compute @workgroup_size(8, 8)
fn cs_sorted_bits(@builtin(workgroup_id) group: vec3<u32>, @builtin(local_invocation_index) index: u32) {
    let kind = u32(FOR_SUN) * WORK_SUN + u32(FOR_LAMPS) * WORK_LAMPS + u32(FOR_PAST) * WORK_PAST;
    let number = group.y * TILE_ROW + group.x;
    if number >= tile_work[kind * 4u + 3u] { return; }
    let packed = tile_work[list_at(kind) + number];
    let tile = vec2<u32>(packed & 0xffffu, packed >> 16u);
    let record = record_at(tile);
    let pixel = pixel_in(tile * 8u, index);
    let about = tile_work[record + light_words() + 2u];
    if kind == 0u {
        if all(vec2<f32>(pixel) < view.viewport.xy) { textureStore(bits_out, pixel, vec4<u32>(0u, about, 0u, 0u)); }
        if TAKES_TURNS { remember(pixel, place_at(pixel), view.frame); }
        return;
    }
    let place = place_at(pixel);
    let there = place.depth != 0.0;
    var mine: Asking;
    if there { mine = asking_from(place, index); }
    var bits = vec2<u32>(0u);
    if FOR_SUN && there {
        let sun = environment.sun_direction;
        let sunny = sunny_side(pixel, mine.normal);
        if dot(sunny, sun) < TURNED_AWAY {
            let places = sun_places((pixel.x & 3u) | ((pixel.y & 3u) << 2u));
            bits.x = sun_reads(pixel, mine.position, sun_look(mine.position, sunny, sun, environment.sun_cos_radius, places), sun, places) << LAMP_SUN;
        }
    }
    if FOR_LAMPS { bits |= lamp_bits(tile * 8u, record, index, there, mine); }
    var asked = view.frame;
    if FOR_PAST && there {
        let was = pixel_before(pixel);
        let waits = vec2<u32>(tile_work[record + light_words() + 3u], tile_work[record + light_words() + 4u]);
        bits |= textureLoad(bits_before, was, 0).xy & waits;
        // The oldest of them count.
        asked = textureLoad(surface_before, was, 0).x >> 28u;
    }
    remember(pixel, place, asked);
    if there { textureStore(bits_out, pixel, vec4<u32>(bits.x, bits.y | about, 0u, 0u)); }
}
