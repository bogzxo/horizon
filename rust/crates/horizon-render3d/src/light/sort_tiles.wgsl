// sort_tiles.wgsl: cs_sort_tiles, which finds out for every tile of 8 x 8 pixels which lights may reach it, and sorts the tiles by
// what they have to ask of the shadow maps. Goes after tile_reach.wgsl, tile_work.wgsl and past_bits.wgsl.
//
// One invocation does a tile, so nothing goes through shared memory. That is short: a card runs only as many tiles at once as fit in,
// and a shader that knows of the sun and of lamps makes tiles slower that have only one of them to ask for, above all on DX12.
//
// What it leaves in `tile_lamps` is the same as tile_bits.wgsl does, and lighting.wgsl reads it. A lamp may be in there that no pixel's own
// froxel has, because the froxels of a tile are taken as a box across. Its light then arrives nowhere, or is there by right.
@group(0) @binding(15) var<storage, read_write> tile_lamps: array<u32>;
@group(0) @binding(16) var<storage, read_write> tile_work: array<atomic<u32>>;
@group(0) @binding(17) var nearest: sampler;
@group(0) @binding(5) var gb_color: texture_2d<f32>;
@group(0) @binding(11) var<uniform> turns: Turns;
/// A bit for each lamp with another shadow than in the frame before, see changed_lamps.wgsl.
@group(0) @binding(18) var<storage, read> changed: array<u32>;

/// The normals of 2 x 2 pixels, each axis by itself.
struct Normals { x: vec4<f32>, y: vec4<f32>, z: vec4<f32> }
fn unfold_four(words: vec4<u32>) -> Normals {
    let a = unpack2x16snorm(words.x);
    let b = unpack2x16snorm(words.y);
    let c = unpack2x16snorm(words.z);
    let d = unpack2x16snorm(words.w);
    var x = vec4<f32>(a.x, b.x, c.x, d.x);
    var y = vec4<f32>(a.y, b.y, c.y, d.y);
    let z = 1.0 - abs(x) - abs(y);
    let below = max(-z, vec4<f32>(0.0));
    x -= select(vec4<f32>(-1.0), vec4<f32>(1.0), x >= vec4<f32>(0.0)) * below;
    y -= select(vec4<f32>(-1.0), vec4<f32>(1.0), y >= vec4<f32>(0.0)) * below;
    let over = inverseSqrt(x * x + y * y + z * z);
    return Normals(x * over, y * over, z * over);
}
fn least(all: vec4<f32>, there: vec4<bool>, none: f32) -> f32 {
    let some = select(vec4<f32>(none), all, there);
    return min(min(some.x, some.y), min(some.z, some.w));
}
fn most(all: vec4<f32>, there: vec4<bool>, none: f32) -> f32 {
    let some = select(vec4<f32>(none), all, there);
    return max(max(some.x, some.y), max(some.z, some.w));
}

/// The froxels of the pixels: from where to where they go across, and a bit for each of their slices.
var<private> first: vec2<u32>;
var<private> last: vec2<u32>;
var<private> slices: u32;
fn take_froxel(position: vec3<f32>) {
    let cell = froxel_cell(position);
    first = min(first, cell.xy);
    last = max(last, cell.xy);
    slices |= 1u << cell.z;
}

fn put_in_list(tile: vec2<u32>, kind: u32) {
    let at = atomicAdd(&tile_work[kind * 4u + 3u], 1u);
    if at % TILE_ROW == 0u { atomicAdd(&tile_work[kind * 4u + 1u], 1u); }
    atomicStore(&tile_work[list_at(kind) + at], tile.x | (tile.y << 16u));
}

/// `show_turns` in trial.rs. Then a tile whose turn it is says too what of it could have waited, or the map would have holes.
const TRIAL_SHOW_TURNS = 0u;

/// What of a tile can go on as it was in the frame before: the slots of lamps whose bits can, and the light of all of it. That has to
/// be new as well, or it would get older than one frame.
struct Calm { waits: vec2<u32>, light: bool, is_new: bool }
/// `asked` are the bits of the lamps that the tile would ask for.
fn calm(corner: vec2<u32>, asked: vec2<u32>) -> Calm {
    let nothing = Calm(vec2<u32>(0u), false, false);
    var some = vec2<u32>(0u);
    var every = vec2<u32>(0xffffffffu);
    var young = true;
    var same_place = true;
    // For the light only.
    var stays = true;
    var is_new = true;
    var usual = true;
    var color_lo = vec4<f32>(1.0);
    var color_hi = vec4<f32>(0.0);
    var params_lo = vec4<f32>(1.0);
    var params_hi = vec4<f32>(0.0);
    var normal = vec3<f32>(0.0);
    var bends = false;
    for (var i = 0u; i < 64u; i++) {
        let pixel = corner + vec2<u32>(i & 7u, i >> 3u);
        if any(vec2<f32>(pixel) >= view.viewport.xy) { continue; }
        let seen = textureLoad(depth, pixel, 0);
        if seen == 0.0 { continue; }
        let was = pixel_before(pixel);
        if any(was >= textureDimensions(surface_before)) { return nothing; }
        let word = textureLoad(surface_before, was, 0).x;
        if word == 0u { return nothing; }
        young = young && ((view.frame - (word >> 28u)) & 15u) < TURN_AGE;
        let ndc = (vec2<f32>(pixel) + 0.5) * view.viewport.zw * vec2<f32>(2.0, -2.0) + vec2<f32>(-1.0, 1.0);
        let at = view.inv_view_proj * vec4<f32>(ndc, seen, 1.0);
        let position = at.xyz / at.w;
        let faces = normal_at(pixel);
        if !stands_still(pixel, ndc, position) || !was_here(word, position, faces) { return nothing; }
        // With another place of the filter it is only good for what is the same all over the tile.
        same_place = same_place && all(((was ^ pixel) & vec2<u32>(3u)) == vec2<u32>(0u));
        let before = textureLoad(bits_before, was, 0).xy;
        some |= before;
        every &= before;
        if TRIAL_LIGHT_TURNS == 0u {
            if !young { return nothing; }
            continue;
        }
        stays = stays && all(was == pixel);
        is_new = is_new && (before.y & TILE_IS_OLD) == 0u;
        let color = textureLoad(gb_color, pixel, 0);
        let params = textureLoad(gb_params, pixel, 0);
        let class_of = u32(params.a * 255.0 + 0.5) & 15u;
        usual = usual && class_of != 3u && class_of != 5u;
        color_lo = min(color_lo, color);
        color_hi = max(color_hi, color);
        params_lo = min(params_lo, params);
        params_hi = max(params_hi, params);
        if all(normal == vec3<f32>(0.0)) { normal = faces; }
        bends = bends || dot(normal, faces) < 0.9995;
    }
    // Some of the pixels are lit by such a lamp and some are not. An edge of its shadow goes through the tile, or its light ends there.
    let differ = some ^ every;
    let edges = select(differ, vec2<u32>(0u), TRIAL_SHADOW_TURNS == 2u && same_place);
    let waits = select(vec2<u32>(0u), asked & ~edges, TRIAL_SHADOW_TURNS != 0u && young);
    // The bits of the sun count here too.
    let even = all((differ & (asked | vec2<u32>(ALL_SUN << LAMP_SUN, 0u))) == vec2<u32>(0u)) && !bends && params_lo.x >= DULL
        && all(color_hi - color_lo <= vec4<f32>(LOOKS_SAME)) && all(params_hi - params_lo <= vec4<f32>(LOOKS_SAME));
    return Calm(waits, TRIAL_LIGHT_TURNS != 0u && usual && (even || (TRIAL_LIGHT_TURNS == 2u && stays)), is_new);
}

fn bit_of(slot: u32) -> vec2<u32> {
    return select(vec2<u32>(1u << (slot & 31u), 0u), vec2<u32>(0u, 1u << (slot & 31u)), slot >= LAMP_MORE);
}
/// Takes the lamps with these slots out of what a tile asks for. Whether any is left.
fn take_out(record: u32, waits: vec2<u32>) -> bool {
    var some = false;
    for (var word = 0u; word < light_words(); word++) {
        var left = 0u;
        for (var here = atomicLoad(&tile_work[record + word]); here != 0u; here &= here - 1u) {
            if all((bit_of(lamp_slots[word * 32u + firstTrailingBit(here)]) & waits) == vec2<u32>(0u)) { left |= here & (~here + 1u); }
        }
        atomicStore(&tile_work[record + word], left);
        some = some || left != 0u;
    }
    return some;
}

@compute @workgroup_size(8, 8)
fn cs_sort_tiles(@builtin(global_invocation_id) id: vec3<u32>) {
    let tiles = tiles_each_way();
    if any(id.xy >= tiles) { return; }
    let words = light_words();
    let own = (id.y * tiles.x + id.x) * words;
    var all = Extent(vec3<f32>(1.0e30), vec3<f32>(-1.0e30), vec3<f32>(1.0), vec3<f32>(-1.0));
    var leaf = false;
    first = froxel.dims.xy;
    last = vec2<u32>(0u);
    slices = 0u;
    // As a read of four pixels has them.
    let right = vec4<f32>(0.5, 1.5, 1.5, 0.5);
    let down = vec4<f32>(1.5, 1.5, 0.5, 0.5);
    for (var i = 0u; i < 16u; i++) {
        let corner = vec2<f32>(id.xy * 8u + vec2<u32>(i & 3u, i >> 2u) * 2u);
        // Beyond the edge a read gives the pixels at the edge once more.
        let there = (corner.x + right < vec4<f32>(view.viewport.x)) & (corner.y + down < vec4<f32>(view.viewport.y));
        let place = (corner + 1.0) * view.viewport.zw;
        let seen = select(vec4<f32>(0.0), textureGather(depth, nearest, place), there);
        let is_there = seen > vec4<f32>(0.0);
        if !any(is_there) { continue; }
        let normals = unfold_four(textureGather(0, gb_normal, nearest, place));
        all.normal_lo = min(all.normal_lo, vec3<f32>(least(normals.x, is_there, 1.0), least(normals.y, is_there, 1.0), least(normals.z, is_there, 1.0)));
        all.normal_hi = max(all.normal_hi, vec3<f32>(most(normals.x, is_there, -1.0), most(normals.y, is_there, -1.0), most(normals.z, is_there, -1.0)));
        let class_of = vec4<u32>(textureGather(3, gb_params, nearest, place) * 255.0 + 0.5) & vec4<u32>(15u);
        let leaves = is_there & ((class_of == vec4<u32>(5u)) | (class_of == vec4<u32>(CLASS_SKIN)));
        // As in `is_leaf`, light goes through hair from every side.
        leaf = leaf || any(is_there & (class_of == vec4<u32>(CLASS_HAIR)));
        if any(leaves) { leaf = leaf || any(leaves & (textureGather(2, gb_params, nearest, place) > vec4<f32>(0.0))); }
        let x = (corner.x + right) * view.viewport.z * 2.0 - 1.0;
        let y = 1.0 - (corner.y + down) * view.viewport.w * 2.0;
        // Four places at once, by the columns of the matrix.
        let m = view.inv_view_proj;
        let w = m[0].w * x + m[1].w * y + m[2].w * seen + m[3].w;
        let px = (m[0].x * x + m[1].x * y + m[2].x * seen + m[3].x) / w;
        let py = (m[0].y * x + m[1].y * y + m[2].y * seen + m[3].y) / w;
        let pz = (m[0].z * x + m[1].z * y + m[2].z * seen + m[3].z) / w;
        all.lo = min(all.lo, vec3<f32>(least(px, is_there, 1.0e30), least(py, is_there, 1.0e30), least(pz, is_there, 1.0e30)));
        all.hi = max(all.hi, vec3<f32>(most(px, is_there, -1.0e30), most(py, is_there, -1.0e30), most(pz, is_there, -1.0e30)));
        if words == 0u { continue; }
        if is_there.x { take_froxel(vec3<f32>(px.x, py.x, pz.x)); }
        if is_there.y { take_froxel(vec3<f32>(px.y, py.y, pz.y)); }
        if is_there.z { take_froxel(vec3<f32>(px.z, py.z, pz.z)); }
        if is_there.w { take_froxel(vec3<f32>(px.w, py.w, pz.w)); }
    }
    let empty = all.lo.x > all.hi.x;

    var kind = 0u;
    if (environment.flags & SUN_SHADOWS) != 0u && any(environment.sun_color > vec3<f32>(0.0)) && !is_left_out(LEFT_SUN_SHADOW) && !empty {
        let sun = environment.sun_direction;
        let turned = dot(min(all.normal_lo * sun, all.normal_hi * sun), vec3<f32>(1.0));
        // The box around the normals doesn't know the other side of a leaf.
        if turned < TRIAL_TILE_AWAY + 1.0e-3 || ((TRIAL_LEAF_BITS != 0u || forest_sun()) && leaf) { kind = WORK_SUN; }
    }
    let record = record_at(id.xy);
    var taken = vec2<u32>(0u);
    var twice = vec2<u32>(0u);
    var about = 0u;
    // Slots of lamps with another shadow than before.
    var news = vec2<u32>(0u);
    var relit = false;
    for (var word = 0u; word < words; word++) {
        var here = 0u;
        for (var rest = slices; rest != 0u; rest &= rest - 1u) {
            for (var y = first.y; y <= last.y; y++) {
                for (var x = first.x; x <= last.x; x++) {
                    here |= light_masks[froxel_number(vec3<u32>(x, y, firstTrailingBit(rest))) * 32u + word];
                }
            }
        }
        var near = 0u;
        var asked = 0u;
        for (; here != 0u; here &= here - 1u) {
            let bit = here & (~here + 1u);
            let i = word * 32u + firstTrailingBit(here);
            let found = reaches(lights[i], all, leaf);
            let slot = lamp_slots[i];
            if found.x {
                near |= bit;
                if slot >= LAMP_ALONE { about |= select(TILE_HAS_MORE, TILE_HAS_ALONE, slot == LAMP_ALONE); }
            }
            // One without a shadow, or without a bit of its own.
            if !found.y || (slot >= LAMP_SUN && slot < LAMP_MORE) { continue; }
            asked |= bit;
            let own_bit = bit_of(slot);
            twice |= taken & own_bit;
            taken |= own_bit;
            if TAKES_TURNS && (changed[word] & bit) != 0u { news |= own_bit; }
        }
        tile_lamps[own + word] = near;
        atomicStore(&tile_work[record + word], asked);
        if TAKES_TURNS { relit = relit || (near & turns.relit[word >> 2u][word & 3u]) != 0u; }
    }
    atomicStore(&tile_work[record + words], twice.x);
    atomicStore(&tile_work[record + words + 1u], twice.y);
    let asks = any(taken != vec2<u32>(0u)) && !is_left_out(LEFT_LAMP_SHADOWS);
    if asks { kind |= WORK_LAMPS; }
    var waits = vec2<u32>(0u);
    // For the map: how many lamps can wait, how many are asked for, and whether the light can wait.
    var shown = (countOneBits(taken.x) + countOneBits(taken.y)) << 8u;
    if TAKES_TURNS && turns.goes_on != 0u && !empty {
        let frame = past_the_jitter(view.frame);
        let bits_can = TRIAL_SHADOW_TURNS != 0u && any((taken & ~news) != vec2<u32>(0u)) && !(leaf && TRIAL_SHADOW_TURNS == 1u);
        let bits_wait = bits_can && !turn_comes(id.xy, TURN_PARTS, frame);
        // Nobody knows here what a new page of the sun changes.
        let sun_rests = (kind & WORK_SUN) == 0u || (turns.pages_new == 0u && turns.plants == 0u);
        let light_can = TRIAL_LIGHT_TURNS != 0u && turns.light_goes_on != 0u && !relit && !leaf && !any(news != vec2<u32>(0u)) && sun_rests;
        let light_waits = light_can && !turn_comes(id.xy, 2u, frame);
        if bits_wait || light_waits || (TRIAL_SHOW_TURNS != 0u && (bits_can || light_can)) {
            let found = calm(id.xy * 8u, taken & ~news);
            if bits_can { shown += countOneBits(found.waits.x) + countOneBits(found.waits.y); }
            if light_can && found.light { shown |= 0x10000u; }
            if bits_wait && any(found.waits != vec2<u32>(0u)) {
                kind |= WORK_PAST;
                waits = found.waits;
                if !take_out(record, waits) { kind &= ~WORK_LAMPS; }
            }
            if light_waits && found.light && found.is_new { about |= TILE_IS_OLD; }
        }
    }
    atomicStore(&tile_work[record + words + 2u], about);
    atomicStore(&tile_work[record + words + 3u], waits.x);
    atomicStore(&tile_work[record + words + 4u], waits.y);
    if TRIAL_SHOW_TURNS != 0u { atomicStore(&tile_work[map_at(id.xy)], select(shown, 0u, empty)); }
    // The next frame has to know where nothing was.
    if empty && !TAKES_TURNS { return; }
    put_in_list(id.xy, kind);
}
