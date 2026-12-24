// bits_turns.wgsl: cs_bits_turns, the same as cs_shadow_bits for pixels that take turns. Goes after shadow_bits.wgsl, kept.wgsl
// and turns.wgsl of light. It also says in `surface_now` which pixels work in this frame, for direct_turns.wgsl.
@group(0) @binding(3) var<uniform> inputs: TurnInputs;
@group(0) @binding(16) var motion: texture_2d<u32>;
@group(0) @binding(17) var bits_before: texture_2d<u32>;
@group(0) @binding(18) var surface_before: texture_2d<u32>;
@group(0) @binding(19) var surface_now: texture_storage_2d<r32uint, write>;

/// The normals and depths of the group and of a pixel around it.
const RING = 18u;
var<workgroup> surfaces: array<vec4<f32>, 324>;
/// The surfaces of those that go on, as the next frame has to know them.
var<workgroup> words: array<u32, 256>;

/// A smooth surface shows its highlights somewhere else as soon as the eye moves, so it works in every frame then.
const SMOOTH = 0.25;

/// Whether something else begins beside a pixel, `at` in `surfaces`. With one place of the jitter such a pixel has one surface,
/// and with the next another one.
fn at_edge(at: u32) -> bool {
    let here = surfaces[at];
    let a = surfaces[at - 1u];
    let b = surfaces[at + 1u];
    let c = surfaces[at - RING];
    let d = surfaces[at + RING];
    if has_step(a.w, here.w, b.w) || has_step(c.w, here.w, d.w) { return true; }
    return min(min(dot(a.xyz, here.xyz), dot(b.xyz, here.xyz)), min(dot(c.xyz, here.xyz), dot(d.xyz, here.xyz))) < EDGE_TURN;
}

/// Sorts a pixel into those that work and those that go on.
fn sort_in(pixel: vec2<u32>, place: vec2<u32>, frame: u32) {
    let at = (place.y + 1u) * RING + place.x + 1u;
    let here = surfaces[at];
    if here.w == 0.0 {
        textureStore(surface_now, pixel, vec4<u32>(0u));
        textureStore(bits_out, pixel, vec4<u32>(0u));
        return;
    }
    if inputs.goes_on == 0u { put_working(place, NOWHERE); return; }
    let moved = unpack2x16float(textureLoad(motion, pixel, 0).x);
    let was = place_before(pixel, moved);
    if was == NOWHERE { put_working(place, NOWHERE); return; }
    let ndc = (vec2<f32>(pixel) + 0.5) * view.viewport.zw * vec2<f32>(2.0, -2.0) + vec2<f32>(-1.0, 1.0);
    let found = view.inv_view_proj * vec4<f32>(ndc, here.w, 1.0);
    let word = textureLoad(surface_before, pixel_before(was), 0).x;
    if !was_here(word, found.xyz / found.w, here.xyz) { put_working(place, NOWHERE); return; }
    let age = max(word >> 28u, AGE_KNOWN) + 1u;
    var works = turn_comes(pixel, TRIAL_LIGHT_TURNS, frame) || age > oldest() || at_edge(at);
    if !works && any(abs(moved) * view.viewport.xy > vec2<f32>(0.01)) { works = textureLoad(gb_params, pixel, 0).x < SMOOTH; }
    if works { put_working(place, was); return; }
    words[put_going_on(place, was)] = packed(view.near / here.w, here.xyz, min(age, 15u));
}

@compute @workgroup_size(8, 8)       // 16 x 16 pixels
fn cs_bits_turns(@builtin(workgroup_id) group: vec3<u32>, @builtin(local_invocation_id) local: vec3<u32>, @builtin(local_invocation_index) index: u32) {
    let corner = group.xy * 16u;
    let last = vec2<i32>(view.viewport.xy) - 1;
    for (var i = index; i < RING * RING; i += 64u) {
        let at = clamp(vec2<i32>(corner + vec2<u32>(i % RING, i / RING)) - 1, vec2<i32>(0), last);
        surfaces[i] = vec4<f32>(out_of_square(unpack2x16snorm(textureLoad(gb_normal, at, 0).x)), textureLoad(depth, at, 0));
    }
    workgroupBarrier();
    let frame = past_the_jitter(view.frame);
    for (var i = 0u; i < 4u; i++) {
        let place = local.xy * 2u + vec2<u32>(i & 1u, i >> 1u);
        let pixel = corner + place;
        if all(vec2<f32>(pixel) < view.viewport.xy) { sort_in(pixel, place, frame); }
    }
    workgroupBarrier();
    if index == 0u { counts = vec2<u32>(atomicLoad(&working), atomicLoad(&going_on)); }
    let count = workgroupUniformLoad(&counts);

    var tile = TILE;
    // First those that work, and then the others, if something has changed.
    for (var part = 0u; part < 2u; part++) {
        var many = count.x;
        if part == 1u {
            workgroupBarrier();
            if index == 0u { all_work = select(0u, 1u, atomicLoad(&changed) * 8u > atomicLoad(&known)); }
            if workgroupUniformLoad(&all_work) == 0u { break; }
            many = count.y;
        }
        for (var from_here = 0u; from_here < many; from_here += 64u) {
            let nth = from_here + index;
            let at = select(nth, 255u - min(nth, 255u), part == 1u);
            var asked: Asked;
            var pixel = vec2<u32>(0u);
            var place = 0u;
            var places: array<vec2<f32>, 3>;
            if nth < many {
                let in_group = place_of(at);
                pixel = corner + in_group;
                place = (pixel.x & 3u) | ((pixel.y & 3u) << 2u);
                places = tile[place];
                own_tile = ((in_group.y >> 3u) * 2u + (in_group.x >> 3u)) * ((froxel.light_count + 31u) / 32u);
                asked = first_round(pixel, place, places);
                if TRIAL_SHARED_LAMPS != 0u && asked.later != 0u {
                    ask(&asked, asked.to_eye, asked.roughness, places, asked.later, 0.0, 0u);
                }
            }
            workgroupBarrier();
            var covered = false;
            if TRIAL_SOFT_TILES != 0u {
                covered = (index & 1u) == 0u && asked.is_there && is_near_covered(asked, place);
                if covered { atomicOr(&some_covered, 1u); }
                workgroupBarrier();
            }
            if asked.is_there {
                let edges = atomicLoad(&some_lit) & atomicLoad(&some_dark);
                var bits = vec2<u32>(0u);
                if TRIAL_SOFT_TILES != 0u {
                    if (index & 1u) != 0u && atomicLoad(&some_covered) != 0u { covered = is_near_covered(asked, place); }
                    bits = soft_round(asked, edges, covered, places);
                } else {
                    bits = second_round(asked, edges, place, places);
                }
                textureStore(bits_out, pixel, vec4<u32>(bits, 0u, 0u));
                if COUNTS_READS { count_pixel(pixel, asked.position, asked.normal); }
                let was = places_before[at];
                if part == 0u && was != NOWHERE {
                    atomicAdd(&known, 1u);
                    if any(textureLoad(bits_before, pixel_before(was), 0).xy != bits) { atomicAdd(&changed, 1u); }
                }
                let here = surfaces[(place_of(at).y + 1u) * RING + place_of(at).x + 1u];
                let age = select(AGE_KNOWN, AGE_NEW, was == NOWHERE);
                textureStore(surface_now, pixel, vec4<u32>(packed(view.near / here.w, here.xyz, age), 0u, 0u, 0u));
            }
            workgroupBarrier();
        }
    }
    if workgroupUniformLoad(&all_work) == 0u {
        for (var nth = index; nth < count.y; nth += 64u) {
            let at = 255u - nth;
            let pixel = corner + place_of(at);
            textureStore(bits_out, pixel, vec4<u32>(textureLoad(bits_before, pixel_before(places_before[at]), 0).xy, 0u, 0u));
            textureStore(surface_now, pixel, vec4<u32>(words[at], 0u, 0u, 0u));
            if COUNTS_READS { count_one(COUNTED_WORKING, 0u); }
        }
    }
    if TRIAL_TILE_LAMPS != 0u {
        let long = (froxel.light_count + 31u) / 32u;
        let tiles = (vec2<u32>(textureDimensions(bits_out)) + 7u) / 8u;
        for (var i = index; i < long * 4u; i += 64u) {
            let own = group.xy * 2u + vec2<u32>((i / long) & 1u, (i / long) >> 1u);
            if any(own >= tiles) { continue; }
            tile_lamps[(own.y * tiles.x + own.x) * long + i % long] = atomicLoad(&in_tile[i & 127u]);
        }
    }
}
