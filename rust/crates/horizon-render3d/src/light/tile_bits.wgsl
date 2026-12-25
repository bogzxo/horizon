// tile_bits.wgsl: cs_tile_bits, which works on 8 x 8 pixels together. Goes after shadow_bits.wgsl, which says what it writes and
// whose bindings and reads it uses, and after tile_reach.wgsl and hidden.wgsl.
//
// A froxel is 160 pixels wide and reaches far into the picture, so half of its lamps give a pixel nothing. Here the pixels of a
// tile find the box around their places and that around their normals, and share the lamps out among them to see which of them
// reach into it. Every pixel goes over that shorter list, and lighting.wgsl does so too. A lamp is only left out if its light can
// arrive at none of the pixels, so the picture is the same.
//
// The pixels share the reads of the shadow maps as well. An edge of a shadow lies in few tiles, and in all others
// each pixel gets the same answer for a lamp. So a few pixels, spread over the tile and over the places of the filter, ask for
// each lamp first, and all 64 invocations share that work. Where they all say the same, the other pixels take their word, and
// where they don't, each asks for itself.
//
// For the sun each pixel first looks at five places for what throws a shadow. With `TRIAL_SUN_TILES` nobody asks for the four places
// of an edge if none of the 320 in a tile found anything, because then it is lit. The same goes for a tile right behind something,
// where all found it.
//
// Where the readers don't agree about a lamp that gives next to nothing beside what surely arrives, nobody sees which of them is
// right, and with `TRIAL_FAINT_EDGES` a pixel takes the word of the reader beside it.
//
// The memory of the group isn't cleared for it, so it clears what it adds to.
@group(0) @binding(15) var<storage, read_write> tile_lamps: array<u32>;

/// Of a pixel, with the slots of lamps in both.
const SLOT_WORDS = 2u;
/// For tests: each pixel asks for all lamps and for the sun by itself.
override EACH_ASKS: bool = false;
/// The sun and the lamps have a shader each, `bits_apart` in trial.rs. The one without lamps runs first and leaves four bits for each
/// pixel behind the lists of `tile_lamps`, a word for each row of a tile, and the one without the sun takes them in.
override SUN_APART: bool = false;
/// Whether the pixels of a tile tell each other what they found of the sun, `sun_tiles` in trial.rs. With 2 they do so after two reads.
const TRIAL_SUN_TILES = 0u;
/// The most that the lamps may give together to a matt pixel for which it takes the word of its reader, in percent of the light that
/// surely arrives there. `faint_edges` in trial.rs.
const TRIAL_FAINT_EDGES = 0.0;
/// Below this roughness a lamp can shine in a highlight far brighter than all others, so none is faint.
const FAINT_FROM = 0.4;
/// Of each pixel, with 1 in `w` where there is a surface.
var<workgroup> places: array<vec4<f32>, 64>;
var<workgroup> normals: array<vec3<f32>, 64>;
/// Of each eight pixels.
var<workgroup> rows: array<Extent, 8>;
/// The lamps of all froxels that the tile is in, those whose light can arrive, and those whose shadow is asked for.
var<workgroup> froxel_lamps: array<atomic<u32>, 32>;
var<workgroup> near_lamps: array<atomic<u32>, 32>;
var<workgroup> asked_lamps: array<atomic<u32>, 32>;
var<workgroup> some_leaf: atomic<u32>;
var<workgroup> about_tile: atomic<u32>;
/// The bits of the sun in each row, for `SUN_APART`.
var<workgroup> sun_rows: array<atomic<u32>, 8>;
/// `can_be` of all pixels that ask for the sun.
var<workgroup> sun_can_be: atomic<u32>;
/// Not 0 when the sun may shine somewhere in the tile, for `TRIAL_HIDDEN_SUN`.
var<workgroup> sun_arrives: atomic<u32>;
/// For readers: the lamps to ask for, that of each slot, the slots with a lamp, those with several, and what was found for each.
var<workgroup> many_asked: atomic<u32>;
var<workgroup> asked_list: array<u32, 64>;
var<workgroup> lamp_of: array<u32, 64>;
var<workgroup> taken: array<atomic<u32>, 2>;
var<workgroup> twice: array<atomic<u32>, 2>;
var<workgroup> some_lit: array<atomic<u32>, 2>;
var<workgroup> some_dark: array<atomic<u32>, 2>;
/// For `TRIAL_FAINT_EDGES`: the least that a slot's lamp gives to a reader, as the bits of a float, and for each reader two words with
/// the slots that it found lit.
var<workgroup> least_light: array<atomic<u32>, 1u + 63u * u32(TRIAL_FAINT_EDGES > 0.0)>;
var<workgroup> reader_lit: array<atomic<u32>, 1u + 15u * u32(TRIAL_FAINT_EDGES > 0.0)>;
/// What pixels leave to all others, each with its pixel in the lowest 6 bits and the place of the lamp in `lamp_of` above them. If there
/// is more than fits, pixels ask by themselves.
const LEFT_ROOM = 1024u;
var<workgroup> many_left: atomic<u32>;
var<workgroup> left_over: array<u32, LEFT_ROOM>;
/// Two words for each pixel.
var<workgroup> found_later: array<atomic<u32>, 128>;
/// While reads are counted: the slots in whose light one of 4 x 4 pixels lies, and those in whose shadow one does, two words for each.
var<workgroup> block_lit: array<atomic<u32>, 8>;
var<workgroup> block_dark: array<atomic<u32>, 8>;
/// The word and the bit of a slot, and a pixel's two words with nothing but that.
fn has_slot(slot: u32) -> bool { return slot < LAMP_SUN || slot >= LAMP_MORE; }
fn word_of(slot: u32) -> u32 { return select(0u, 1u, slot >= LAMP_MORE); }
fn bit_of(slot: u32) -> u32 { return 1u << (slot & 31u); }
fn bits_of(slot: u32) -> vec2<u32> { return select(vec2<u32>(bit_of(slot), 0u), vec2<u32>(0u, bit_of(slot)), word_of(slot) != 0u); }

/// Where `tile_lamps` has the first row of the sun's bits of a tile. In front of them are 32 words for each tile.
fn sun_rows_at(group: vec2<u32>) -> u32 {
    let tiles = (textureDimensions(bits_out) + 7u) / 8u;
    return tiles.x * tiles.y * 32u + (group.y * tiles.x + group.x) * 8u;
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

/// Whether a lamp lights a pixel, as `NO_LIGHT`, `DARK` or `LIT`.
fn ask(i: u32, from_here: Asking) -> u32 {
    if !shines_on(i, from_here.position, from_here.normal) { return NO_LIGHT; }
    let from_light = from_here.position - lights[i].position;
    let now = from_light / max(length(from_light), 1.0e-6);
    let lit = lamp_read(first_local_view(i), lights[i].source_radius, from_here.position, now, from_here.normal, from_here.far_off,
        from_here.across, from_here.taps);
    return select(DARK, LIT, lit);
}

fn is_beside(reader: u32, mine: Asking) -> bool {
    let place = places[reader_at(reader)];
    let normal = normals[reader_at(reader)];
    return place.w != 0.0 && dot(normal, mine.normal) > SAME_WAY
        && abs(dot(mine.position - place.xyz, normal)) < SAME_PLANE * length(mine.position);
}

/// The same for any pixel of the tile.
fn asking_in(at: u32) -> Asking { return asking_at(places[at].xyz, normals[at], (at & 3u) | (((at >> 3u) & 3u) << 2u)); }

/// What a lamp gives to a place if nothing is in the way, for each part of its colour.
fn light_at(i: u32, position: vec3<f32>) -> vec3<f32> { return lights[i].color * arriving(lights[i], lights[i].position - position); }

/// Notes what a reader has found for a lamp. A lamp that is dark for one of them, or behind it, is no light to count on.
fn tell_light(reader: u32, i: u32, from_here: Asking, is_lit: bool) {
    let slot = lamp_slots[i];
    var lux = 0.0;
    if is_lit {
        atomicOr(&reader_lit[reader * 2u + word_of(slot)], bit_of(slot));
        let to_light = normalize(lights[i].position - from_here.position);
        lux = dot(light_at(i, from_here.position), vec3<f32>(1.0 / 3.0)) * max(dot(from_here.normal, to_light), 0.0);
    }
    // Of floats that aren't negative the smaller one has the smaller bits.
    atomicMin(&least_light[slot], bitcast<u32>(lux));
}

/// Up to how much light lamps are faint for a pixel of this roughness, all of them together, by what the lamps give that all readers
/// found lit. A highlight gets brighter with the fourth power of the roughness as that falls, and the limit goes down as fast.
fn faint_up_to(roughness: f32) -> f32 {
    if roughness < FAINT_FROM { return 0.0; }
    var sure = 0.0;
    for (var half = 0u; half < SLOT_WORDS; half++) {
        var here = atomicLoad(&some_lit[half]) & ~atomicLoad(&some_dark[half]) & ~atomicLoad(&twice[half]);
        while here != 0u {
            let slot = firstTrailingBit(here);
            here &= here - 1u;
            sure += bitcast<f32>(atomicLoad(&least_light[half * 32u + slot]));
        }
    }
    let square = roughness * roughness;
    return sure * TRIAL_FAINT_EDGES * 0.01 * square * square;
}

/// Asks for some of the lamps from the places of the readers.
fn read_for_all(index: u32) {
    let jobs = atomicLoad(&many_asked) * READERS;
    for (var job = index; job < jobs; job += 64u) {
        let i = asked_list[job / READERS];
        let at = reader_at(job % READERS);
        if places[at].w == 0.0 { continue; }
        let from_here = asking_in(at);
        let answer = ask(i, from_here);
        let slot = lamp_slots[i];
        if TRIAL_FAINT_EDGES > 0.0 { tell_light(job % READERS, i, from_here, answer == LIT); }
        if answer == LIT {
            atomicOr(&some_lit[word_of(slot)], bit_of(slot));
        }
        if answer == DARK {
            atomicOr(&some_dark[word_of(slot)], bit_of(slot));
        }
    }
}

/// What a pixel still asks for once the readers are done: the bits it has from them, and the slots with several lamps. It leaves the
/// rest to all 64 invocations. A few pixels, on an edge or beside no reader, ask for all lamps and most for none, and if each asked
/// by itself, all of them would wait for those few.
struct Rest { bits: vec2<u32>, several: vec2<u32> }
fn leave_to_all(index: u32, mine: Asking, roughness: f32) -> Rest {
    let reader = reader_of(index);
    let beside = is_beside(reader, mine);
    // Below 0 it isn't known yet. Most pixels have nothing left to ask and never need it.
    var faint = select(0.0, -1.0, beside);
    // What the lamps give together that were left to the reader. Many faint ones can meet in a pixel.
    var given = 0.0;
    var rest = Rest(vec2<u32>(0u), vec2<u32>(0u));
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
            let i = lamp_of[half * 32u + slot];
            if !shines_on(i, mine.position, mine.normal) { continue; }
            if TRIAL_FAINT_EDGES > 0.0 && faint != 0.0 {
                if faint < 0.0 { faint = faint_up_to(roughness); }
                let light = light_at(i, mine.position);
                let most = max(light.x, max(light.y, light.z));
                if given + most < faint {
                    given += most;
                    found |= atomicLoad(&reader_lit[reader * 2u + half]) & (1u << slot);
                    continue;
                }
            }
            let at = atomicAdd(&many_left, 1u);
            if at < LEFT_ROOM {
                left_over[at] = index | ((half * 32u + slot) << 6u);
            } else if ask(i, mine) == LIT {
                found |= 1u << slot;
            }
        }
        if half == 0u { rest.bits.x = found; rest.several.x = shared_slots; } else { rest.bits.y = found; rest.several.y = shared_slots; }
    }
    return rest;
}

/// Asks for some of what the pixels left.
fn read_what_is_left(index: u32) {
    let count = min(atomicLoad(&many_left), LEFT_ROOM);
    for (var job = index; job < count; job += 64u) {
        let at = left_over[job] & 63u;
        let place = left_over[job] >> 6u;
        if ask(lamp_of[place], asking_in(at)) == LIT { atomicOr(&found_later[at * 2u + (place >> 5u)], 1u << (place & 31u)); }
    }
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

/// The slots of the tile whose lamp shines on a pixel if nothing is in the way.
fn slots_that_shine(mine: Asking) -> vec2<u32> {
    var found = vec2<u32>(0u);
    for (var half = 0u; half < SLOT_WORDS; half++) {
        var here = atomicLoad(&taken[half]) & ~atomicLoad(&twice[half]);
        while here != 0u {
            let slot = half * 32u + firstTrailingBit(here);
            here &= here - 1u;
            if shines_on(lamp_of[slot], mine.position, mine.normal) { found[half] |= 1u << (slot & 31u); }
        }
    }
    return found;
}
/// Counts for how many of these lamps the pixels around say the same.
fn count_calm(index: u32, asking: vec2<u32>) {
    let block = ((index >> 5u) * 2u + ((index >> 2u) & 1u)) * 2u;
    var here = vec2<u32>(0u);
    var tile = vec2<u32>(0u);
    for (var half = 0u; half < SLOT_WORDS; half++) {
        here[half] = asking[half] & ~(atomicLoad(&block_lit[block + half]) & atomicLoad(&block_dark[block + half]));
        var lit = 0u;
        var dark = 0u;
        for (var other = half; other < 8u; other += SLOT_WORDS) {
            lit |= atomicLoad(&block_lit[other]);
            dark |= atomicLoad(&block_dark[other]);
        }
        tile[half] = asking[half] & ~(lit & dark);
    }
    count_one(COUNTED_ASKING, countOneBits(asking.x) + countOneBits(asking.y));
    count_one(COUNTED_CALM, countOneBits(here.x) + countOneBits(here.y));
    count_one(COUNTED_CALM_TILE, countOneBits(tile.x) + countOneBits(tile.y));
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
    if index == 0u {
        atomicStore(&some_leaf, 0u);
        atomicStore(&many_asked, 0u);
        atomicStore(&many_left, 0u);
        atomicStore(&about_tile, 0u);
        atomicStore(&sun_can_be, 0u);
        atomicStore(&sun_arrives, 0u);
    }
    atomicStore(&found_later[index * 2u], 0u);
    atomicStore(&found_later[index * 2u + 1u], 0u);
    if index < 2u {
        atomicStore(&taken[index], 0u);
        atomicStore(&twice[index], 0u);
        atomicStore(&some_lit[index], 0u);
        atomicStore(&some_dark[index], 0u);
    }
    if TRIAL_FAINT_EDGES > 0.0 {
        atomicStore(&least_light[index], 0xffffffffu);
        atomicStore(&reader_lit[index & 15u], 0u);
    }

    if SUN_APART && index < 8u { atomicStore(&sun_rows[index], 0u); }
    if COUNTS_READS && index < 8u {
        atomicStore(&block_lit[index], 0u);
        atomicStore(&block_dark[index], 0u);
    }

    var seen = 0.0;
    if all(vec2<f32>(pixel) < view.viewport.xy) { seen = textureLoad(depth, pixel, 0); }
    let is_there = seen != 0.0;                                      // or the sky, which nobody counts
    var mine: Asking;
    var bits = vec2<u32>(0u);
    // Of a coat 0, because it can be smooth on anything.
    var roughness = 0.0;
    if is_there {
        let ndc = (vec2<f32>(pixel) + 0.5) * view.viewport.zw * vec2<f32>(2.0, -2.0) + vec2<f32>(-1.0, 1.0);
        let at = view.inv_view_proj * vec4<f32>(ndc, seen, 1.0);
        let place = (pixel.x & 3u) | ((pixel.y & 3u) << 2u);
        mine = asking_at(at.xyz / at.w, normal_at(pixel), place);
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
        let is_leaf = (u32(params.a * 255.0 + 0.5) & 15u) == 5u;
        if is_leaf || params.z == 0.0 { roughness = params.x; }
        if is_leaf && params.z > 0.0 && atomicLoad(&some_leaf) == 0u { atomicStore(&some_leaf, 1u); }
    }
    workgroupBarrier();

    let tile = around_tile();
    let sunny = sunny_side(pixel, mine.normal);
    let sun = environment.sun_direction;
    var own_places: array<vec2<f32>, 4>;
    var look: SunLook;
    let sun_alone = EACH_ASKS || TRIAL_SUN_TILES == 0u;
    let sun_shines = (environment.flags & SUN_SHADOWS) != 0u && any(environment.sun_color > vec3<f32>(0.0)) && !is_left_out(LEFT_SUN_SHADOW);
    var sun_hides = false;
    if TRIAL_HIDDEN_SUN != 0u && !EACH_ASKS && sun_shines {
        if sun_comes_through(sun_cells(tile), index) && atomicLoad(&sun_arrives) == 0u { atomicStore(&sun_arrives, 1u); }
        workgroupBarrier();
        sun_hides = atomicLoad(&sun_arrives) == 0u;
    }
    if is_there && sun_shines && !sun_hides && dot(sunny, sun) < TURNED_AWAY {
        let least = dot(min(tile.normal_lo * sun, tile.normal_hi * sun), vec3<f32>(1.0));
        // The box around the normals doesn't know the other side of a leaf.
        if least < TRIAL_TILE_AWAY + 1.0e-3 || dot(sunny, mine.normal) < 0.0 {
            own_places = sun_places((pixel.x & 3u) | ((pixel.y & 3u) << 2u));
            if !sun_alone && TRIAL_SUN_TILES == 2u {
                let which = ((pixel.x >> 2u) & 1u) | (((pixel.y >> 2u) & 1u) << 1u);
                look.can_be = sun_first(mine.position, sunny, sun, environment.sun_cos_radius, own_places[which]);
            } else {
                look = sun_look(mine.position, sunny, sun, environment.sun_cos_radius, own_places);
            }
            if sun_alone {
                bits.x = sun_reads(pixel, mine.position, look, sun, own_places) << LAMP_SUN;
            } else if (atomicLoad(&sun_can_be) & look.can_be) != look.can_be {
                atomicOr(&sun_can_be, look.can_be);
            }
        }
    }
    if words != 0u {
        let leaf = atomicLoad(&some_leaf) != 0u;
        for (var i = index; i < froxel.light_count; i += 64u) {
            if ((atomicLoad(&froxel_lamps[i / 32u]) >> (i & 31u)) & 1u) == 0u { continue; }
            let found = reaches(lights[i], tile, leaf);
            if TRIAL_HIDDEN_LAMPS != 0u && any(found) && is_hidden_from(i, tile, leaf) { continue; }
            if found.x { atomicOr(&near_lamps[i / 32u], 1u << (i & 31u)); }
            let slot = lamp_slots[i];
            if found.x && slot >= LAMP_ALONE {
                atomicOr(&about_tile, select(TILE_HAS_MORE, TILE_HAS_ALONE, slot == LAMP_ALONE));
            }
            if !found.y || !has_slot(slot) { continue; }
            atomicOr(&asked_lamps[i / 32u], 1u << (i & 31u));
            let half = word_of(slot);
            if (atomicOr(&taken[half], bit_of(slot)) & bit_of(slot)) == 0u {
                lamp_of[half * 32u + (slot & 31u)] = i;
                asked_list[atomicAdd(&many_asked, 1u) & 63u] = i;
            } else {
                atomicOr(&twice[half], bit_of(slot));
            }
        }
    }
    workgroupBarrier();

    if !sun_alone && look.can_be != 0u {
        let can_be = atomicLoad(&sun_can_be);
        if can_be == (SUN_OPEN | SUN_CLOSED) {
            if TRIAL_SUN_TILES == 2u { look = sun_look(mine.position, sunny, sun, environment.sun_cos_radius, own_places); }
            bits.x = sun_reads(pixel, mine.position, look, sun, own_places) << LAMP_SUN;
        } else if can_be == SUN_OPEN {
            bits.x = ALL_SUN << LAMP_SUN;
        }
    }
    if SUN_APART {
        let row = sun_rows_at(group.xy) + (index >> 3u);
        let shift = (index & 7u) * 4u;
        if is_left_out(LEFT_LAMPS) {
            atomicOr(&sun_rows[index >> 3u], (bits.x >> LAMP_SUN) << shift);
            workgroupBarrier();
            if (index & 7u) == 0u { tile_lamps[row] = atomicLoad(&sun_rows[index >> 3u]); }
            return;
        }
        bits.x = ((tile_lamps[row] >> shift) & ALL_SUN) << LAMP_SUN;
    }
    if index < words {
        let across = (textureDimensions(bits_out).x + 7u) / 8u;
        tile_lamps[(group.y * across + group.x) * words + index] = atomicLoad(&near_lamps[index & 31u]);
    }
    // Without a lamp in the world nobody has to wait for the others.
    if words != 0u && !EACH_ASKS && !is_left_out(LEFT_LAMP_SHADOWS) {
        read_for_all(index);
        workgroupBarrier();
        var rest = Rest(vec2<u32>(0u), vec2<u32>(0u));
        if is_there { rest = leave_to_all(index, mine, roughness); }
        workgroupBarrier();
        read_what_is_left(index);
        workgroupBarrier();
        bits |= rest.bits | vec2<u32>(atomicLoad(&found_later[index * 2u]), atomicLoad(&found_later[index * 2u + 1u]));
        // Two lamps with the same slot never reach the same point, but both may reach into the tile.
        if any(rest.several != vec2<u32>(0u)) { bits |= bits_of_list(mine, words, rest.several); }
    }
    if EACH_ASKS && is_there && !is_left_out(LEFT_LAMP_SHADOWS) { bits |= bits_of_list(mine, words, vec2<u32>(0xffffffffu)); }
    if COUNTS_READS {
        var asking = vec2<u32>(0u);
        if is_there {
            asking = slots_that_shine(mine);
            let block = ((index >> 5u) * 2u + ((index >> 2u) & 1u)) * 2u;
            for (var half = 0u; half < SLOT_WORDS; half++) {
                atomicOr(&block_lit[block + half], asking[half] & bits[half]);
                atomicOr(&block_dark[block + half], asking[half] & ~bits[half]);
            }
        }
        workgroupBarrier();
        if is_there { count_calm(index, asking); }
    }
    if !is_there { return; }
    bits.y |= atomicLoad(&about_tile);
    textureStore(bits_out, pixel, vec4<u32>(bits, 0u, 0u));
    if COUNTS_READS {
        tile_listed = 0u;
        for (var word = 0u; word < words; word++) { tile_listed += countOneBits(atomicLoad(&near_lamps[word])); }
        count_pixel(pixel, mine.position, mine.normal);
    }
}
