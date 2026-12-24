// tile_bits.wgsl: cs_tile_bits writes what cs_shadow_bits of one_read.wgsl writes, and works on 8 x 8 pixels together. For
// `tile_list` in trial.rs. Goes after one_read.wgsl, whose bindings and reads it uses.
//
// A froxel is 160 pixels wide and reaches far into the picture, so half of its lamps give a pixel nothing. Here the pixels of a
// tile find the box around their places and that around their normals, and share the lamps out among them to see which of them
// reach into it. Every pixel goes over that shorter list, and lighting.wgsl does so too. A lamp is only left out if its light can
// arrive at none of the pixels, so the picture is the same.
//
// The memory of the group isn't cleared for it, so it clears what it adds to.
@group(0) @binding(15) var<storage, read_write> tile_lamps: array<u32>;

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

/// What a pixel needs to ask for a lamp.
struct Asking { position: vec3<f32>, normal: vec3<f32>, far_off: f32, across: f32, taps: ShadowTaps }

/// Whether a lamp may light a pixel and nothing is in the way. A lamp that can't has its bit at 0, as in one_read.wgsl.
fn is_lit(i: u32, from_here: Asking) -> bool {
    let from_light = from_here.position - lights[i].position;
    let range = lights[i].range;
    let d2 = dot(from_light, from_light);
    if d2 >= range * range { return false; }
    let distance = sqrt(max(d2, 1.0e-12));
    let along = from_light / distance;
    if dot(from_here.normal, along) >= TURNED_AWAY { return false; }
    if lights[i].kind == 1u && dot(lights[i].direction, along) <= lights[i].cos_outer { return false; }
    return lamp_read(first_local_view(i), lights[i].source_radius, from_light, distance, along, from_here.normal, from_here.far_off,
        from_here.across, from_here.taps);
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
    if index == 0u { atomicStore(&some_leaf, 0u); }

    var seen = 0.0;
    if all(vec2<f32>(pixel) < view.viewport.xy) { seen = textureLoad(depth, pixel, 0); }
    let is_there = seen != 0.0;                                      // or the sky, which nobody counts
    var mine: Asking;
    var bits = 0u;
    if is_there {
        let ndc = (vec2<f32>(pixel) + 0.5) * view.viewport.zw * vec2<f32>(2.0, -2.0) + vec2<f32>(-1.0, 1.0);
        let at = view.inv_view_proj * vec4<f32>(ndc, seen, 1.0);
        let place = (pixel.x & 3u) | ((pixel.y & 3u) << 2u);
        var tile = TILE;
        mine.position = at.xyz / at.w;
        mine.normal = normal_at(pixel);
        mine.far_off = shadow_level_of_detail(mine.position);
        mine.across = sun_pixel(mine.position);
        mine.taps = ShadowTaps(tile[(place + 1u) & 15u], tile[place]);
        if (environment.flags & SUN_SHADOWS) != 0u && any(environment.sun_color > vec3<f32>(0.0))
            && dot(mine.normal, environment.sun_direction) < TURNED_AWAY && !is_left_out(LEFT_SUN_SHADOW) {
            var sun_places = SUN_TILE;
            bits = sun_reads(mine.position, mine.normal, environment.sun_direction, environment.sun_cos_radius, sun_places[place]) << ONE_READ_SUN;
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
            if found.y && lamp_slots[i] < ONE_READ_SUN { atomicOr(&asked_lamps[i / 32u], 1u << (i & 31u)); }
        }
    }
    workgroupBarrier();

    if index < words {
        let across = (textureDimensions(bits_out).x + 7u) / 8u;
        tile_lamps[(group.y * across + group.x) * words + index] = atomicLoad(&near_lamps[index & 31u]);
    }
    if !is_there { return; }
    if !is_left_out(LEFT_LAMP_SHADOWS) {
        for (var word = 0u; word < words; word++) {
            var here = atomicLoad(&asked_lamps[word]);
            while here != 0u {
                let i = word * 32u + firstTrailingBit(here);
                here &= here - 1u;
                if is_lit(i, mine) { bits |= 1u << lamp_slots[i]; }
            }
        }
    }
    textureStore(bits_out, pixel, vec4<u32>(bits, 0u, 0u, 0u));
    if COUNTS_READS {
        tile_listed = 0u;
        for (var word = 0u; word < words; word++) { tile_listed += countOneBits(atomicLoad(&near_lamps[word])); }
        count_pixel(pixel, mine.position, mine.normal);
    }
}
