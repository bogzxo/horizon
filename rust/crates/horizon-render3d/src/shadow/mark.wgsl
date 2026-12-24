// mark.wgsl: which pages the pixels of a view want. Goes after common.wgsl, types.wgsl, shadow.wgsl, views.wgsl
// and store.wgsl. It looks at one pixel in 16, and in the next three frames at others. A page that is found
// later is missing until then, and there the next coarser page answers. The first frame looks at all of these pixels at once.
@group(0) @binding(2) var<uniform> view: GpuView;
@group(1) @binding(0) var depth_image: texture_depth_2d;

/// Texels around a point whose pages are wanted too, for the filter.
const MARGIN = 4.0;
const NOTHING = 0xffffffffu;
/// Of all the light that lamps send to a point. A lamp that gives less gets a coarser shadow, one level for each half.
const FULL_SHARE = 0.1;
/// Below this part nobody asks for its shadow. `LEAST_LAMP` in lamp.wgsl, and less because here nobody knows which lamps
/// the surface faces.
const NO_SHARE = 0.00125;
/// Lights near a tile that get a place of their own below. The others write straight into the mask.
const TILE_LIGHTS = 16u;

var<workgroup> keys: array<u32, 64>;
var<workgroup> depth_lo: atomic<u32>;
var<workgroup> depth_hi: atomic<u32>;
var<workgroup> near_lights: array<atomic<u32>, 8>;
/// For each light of the tile and each of its views, the three words of its pages.
var<workgroup> wanted_pages: array<atomic<u32>, 288>;

fn place_at(pixel: vec2<f32>, depth: f32) -> vec3<f32> {
    let ndc = (pixel * view.viewport.zw * 2.0 - 1.0) * vec2<f32>(1.0, -1.0);
    let p = view.inv_view_proj * vec4<f32>(ndc, depth, 1.0);
    return p.xyz / p.w;
}
/// The pages of a point in a view: the first and the last column and row.
fn pages_around(texel: vec2<f32>, side: u32) -> vec4<u32> {
    let last = vec2<f32>(f32(side * PAGE) - 1.0);
    let lo = vec2<u32>(clamp(texel - MARGIN, vec2<f32>(0.0), last)) / PAGE;
    return vec4<u32>(lo, vec2<u32>(clamp(texel + MARGIN, vec2<f32>(0.0), last)) / PAGE);
}

/// The six largest so far. Only that many lamps get fine pages for a point, the others have the page with their whole view.
struct Strongest { a: vec3<f32>, b: vec3<f32> }
fn least_of(v: vec3<f32>) -> f32 { return min(v.x, min(v.y, v.z)); }
/// With `value` in the place of the first that equals `least`.
fn put_for(v: vec3<f32>, least: f32, value: f32) -> vec3<f32> {
    if v.x == least { return vec3<f32>(value, v.yz); }
    if v.y == least { return vec3<f32>(v.x, value, v.z); }
    return vec3<f32>(v.xy, value);
}
fn taken_in(s: Strongest, value: f32) -> Strongest {
    let a = least_of(s.a);
    let b = least_of(s.b);
    if value <= min(a, b) { return s; }
    if a <= b { return Strongest(put_for(s.a, a, value), s.b); }
    return Strongest(s.a, put_for(s.b, b, value));
}

/// What a lamp sends to a point, `from_light` from it, without the way the surface faces, which nobody knows here. Outside its
/// cone it is nothing. Otherwise spots that shine elsewhere take the fine pages from the lamps that light the point.
fn sent(light: MarkLight, from_light: vec3<f32>) -> f32 {
    if shadow_views[light.first].kind != 2u {
        // The view of a spot is a little wider than its cone.
        let clip = shadow_views[light.first].view_proj * vec4<f32>(from_light, 1.0);
        if length(clip.xy) >= clip.w { return 0.0; }
    }
    let d2 = dot(from_light, from_light);
    let share = d2 / (light.range * light.range);
    let window = max(1.0 - share * share, 0.0);
    return abs(light.candela) * window * window / max(d2, max(light.source_radius * light.source_radius, 1e-4));
}

@compute @workgroup_size(8, 8)
fn cs_mark(
    @builtin(global_invocation_id) id: vec3<u32>,
    @builtin(local_invocation_index) local: u32,
    @builtin(workgroup_id) group: vec3<u32>,
) {
    mark(id.xy, local, group.xy, shadows.mark_step, shadows.mark_at, (shadows.flags & FLAG_SUN) != 0u);
}
/// The part of the picture that lamps reach whose views are new in this frame. What those need has to be known at once, and
/// for that every other pixel is looked at. The rest of the picture is left to `cs_mark`.
@compute @workgroup_size(8, 8)
fn cs_mark_near(
    @builtin(global_invocation_id) id: vec3<u32>,
    @builtin(local_invocation_index) local: u32,
    @builtin(workgroup_id) group: vec3<u32>,
) {
    mark(id.xy + shadows.near_at * 8u, local, group.xy + shadows.near_at, 2u, vec2<u32>(0u), false);
}

/// Looks at one pixel in `step` by `step`, the one at `at` in each.
fn mark(id: vec2<u32>, local: u32, group: vec2<u32>, step: u32, at: vec2<u32>, sun: bool) {
    let pixel = id * step + at;
    var depth = 0.0;
    if all(vec2<f32>(pixel) < view.viewport.xy) { depth = textureLoad(depth_image, pixel, 0); }
    let lit = depth > 0.0;
    var position = vec3<f32>(0.0);
    if lit { position = place_at(vec2<f32>(pixel) + 0.5, depth); }

    if sun {
        var level = NO_LEVEL;
        if lit { level = sun_level(position); }
        // The level in the spare table wants its pages there too.
        for (var round = 0u; round < select(1u, 2u, shadows.spare_level != NO_LEVEL); round++) {
            var key = NOTHING;
            if lit && (round == 0u || level == shadows.spare_level) {
                let seen_in = select(level, SPARE, round == 1u);
                let around = pages_around(sun_texel(sun_clip(seen_in, position)), SUN_PAGES);
                key = (seen_in << 20u) | (around.x << 15u) | (around.y << 10u) | (around.z << 5u) | around.w;
            }
            workgroupBarrier();
            keys[local] = key;
            workgroupBarrier();
            // Most pixels want what their neighbours want.
            let told = (local % 8u != 0u && keys[max(local, 1u) - 1u] == key) || (local >= 8u && keys[max(local, 8u) - 8u] == key);
            if key != NOTHING && !told {
                for (var row = (key >> 10u) & 31u; row <= (key & 31u); row++) {
                    let bits = row_bits(key >> 20u, row, (key >> 15u) & 31u, (key >> 5u) & 31u);
                    atomicOr(&masks[M_WANTED + bits.x], bits.y);
                }
            }
        }
    }

    if shadows.light_count == 0u { return; }
    // Depths are positive, so their bits are in the same order. 0 and the sky are left out.
    if lit { atomicMax(&depth_hi, bitcast<u32>(depth)); atomicMax(&depth_lo, ~bitcast<u32>(depth)); }
    workgroupBarrier();
    let hi = bitcast<f32>(atomicLoad(&depth_hi));
    let lo = bitcast<f32>(~atomicLoad(&depth_lo));
    if hi > 0.0 {
        var least = vec3<f32>(1e30);
        var most = vec3<f32>(-1e30);
        for (var i = 0u; i < 8u; i++) {
            let corner = vec2<f32>((group + (vec2<u32>(i, i >> 1u) & vec2<u32>(1u))) * 8u * step);
            let p = place_at(corner, select(lo, hi, i >= 4u));
            least = min(least, p);
            most = max(most, p);
        }
        for (var i = local; i < shadows.light_count; i += 64u) {
            let light = shadows.lights[i];
            let away = light.position - clamp(light.position, least, most);
            if dot(away, away) <= light.range * light.range { atomicOr(&near_lights[i / 32u], 1u << (i % 32u)); }
        }
    }
    workgroupBarrier();
    var all_sent = 0.0;
    var strongest = Strongest(vec3<f32>(0.0), vec3<f32>(0.0));
    for (var word = 0u; word < 8u && lit; word++) {
        var bits = atomicLoad(&near_lights[word]);
        while bits != 0u {
            let light = shadows.lights[word * 32u + firstTrailingBit(bits)];
            bits &= bits - 1u;
            // It counts once, whether or not it has moved.
            if light.candela < 0.0 { continue; }
            let here = sent(light, position - light.position);
            all_sent += here;
            strongest = taken_in(strongest, here);
        }
    }
    let sixth = min(least_of(strongest.a), least_of(strongest.b));
    var place = 0u;
    for (var word = 0u; word < 8u; word++) {
        var bits = atomicLoad(&near_lights[word]);
        while bits != 0u {
            let light = shadows.lights[word * 32u + firstTrailingBit(bits)];
            bits &= bits - 1u;
            let mine = place;
            place++;
            let from_light = position - light.position;
            if !lit || dot(from_light, from_light) > light.range * light.range { continue; }
            let seen_by = local_view(light.first, from_light);
            let clip = shadow_views[seen_by].view_proj * vec4<f32>(from_light, 1.0);
            if clip.w <= clip.z || any(abs(clip.xy) >= vec2<f32>(clip.w)) { continue; }
            let here = sent(light, from_light);
            let share = here / max(all_sent, 1e-20);
            if share < NO_SHARE { continue; }
            let moving = select(0.0, shadows.moving_coarser, light.source_radius < 0.0);
            let weak = select(max(log2(FULL_SHARE / share), 0.0), f32(LAMP_LEVELS), here < sixth) + moving;
            let level = lamp_level_near(max(lamp_level(position, shadow_views[seen_by].texel_m * length(from_light)), 0.0) + weak);
            let side = LAMP_PAGES >> level;
            let around = pages_around((clip.xy / clip.w * vec2<f32>(0.5, -0.5) + 0.5) * f32(side * PAGE), side);
            for (var row = around.y; row <= around.w; row++) {
                let start = level_start(level) + row * side;
                let pages = ((2u << around.z) - (1u << around.x)) << (start % 32u);
                if mine < TILE_LIGHTS {
                    atomicOr(&wanted_pages[(mine * 6u + seen_by - light.first) * 3u + start / 32u], pages);
                } else {
                    atomicOr(&masks[M_WANTED + shadow_views[seen_by].page_table_base / 32u + start / 32u], pages);
                }
            }
        }
    }
    workgroupBarrier();
    // The views of the lights by their places, which every invocation counts for itself.
    place = 0u;
    for (var word = 0u; word < 8u; word++) {
        var bits = atomicLoad(&near_lights[word]);
        while bits != 0u {
            let light = shadows.lights[word * 32u + firstTrailingBit(bits)];
            bits &= bits - 1u;
            for (var i = 0u; i < 18u; i++) {
                let at = place * 18u + i;
                if at >= 288u || at % 64u != local { continue; }
                let found = atomicLoad(&wanted_pages[at]);
                if found != 0u { atomicOr(&masks[M_WANTED + (LOCAL_PAGES + (light.first - SUN_VIEWS + i / 3u) * LOCAL_STRIDE) / 32u + i % 3u], found); }
            }
            place++;
        }
    }
}
