// lighting.wgsl: deferred lighting (plan section 7.1). One triangle covers the view and adds to the emissive light that
// is in the HDR image already, so nothing has to read and write that image at once. The depth test leaves out the sky.
// Put it after common.wgsl, types.wgsl, shadow.wgsl, froxels.wgsl, brdf.wgsl and the sky's light.wgsl and kind.wgsl.
/// `capture` is 1 for a face of a cube, 2 for one of a light probe.
struct LightingInputs { gi: u32, capture: u32, tile_lamps: u32, lights: u32, goes_on: u32, unused_0: u32, unused_1: u32, unused_2: u32 }
@group(0) @binding(0) var<uniform> view: GpuView;
@group(0) @binding(1) var<uniform> environment: GpuEnvironment;
@group(0) @binding(2) var<uniform> froxel: GpuFroxelView;
@group(0) @binding(3) var<uniform> inputs: LightingInputs;
@group(0) @binding(4) var depth: texture_depth_2d;
@group(0) @binding(5) var gb_color: texture_2d<f32>;                 // see shade.wgsl
@group(0) @binding(6) var gb_normal: texture_2d<u32>;
@group(0) @binding(7) var gb_params: texture_2d<f32>;
@group(0) @binding(8) var occlusion_map: texture_2d<f32>;
@group(0) @binding(9) var indirect_map: texture_2d<f32>;
@group(0) @binding(10) var reflection_map: texture_2d<f32>;
@group(0) @binding(13) var shadow_bits: texture_2d<u32>;             // see shadow_bits.wgsl
@group(0) @binding(15) var<storage, read> tile_lamps: array<u32>;    // the same, for 8 x 8 pixels each, and what kind.wgsl says of them
/// What direct_turns.wgsl has found, or a single texel.
@group(0) @binding(23) var direct_light: texture_2d<f32>;
@group(1) @binding(0) var<storage, read> lights: array<GpuLight>;
@group(1) @binding(1) var<storage, read> light_masks: array<u32>;
@group(1) @binding(2) var brdf_table: texture_2d<f32>;
@group(1) @binding(3) var linear: sampler;
@group(1) @binding(4) var<storage, read> lamp_slots: array<u32>;
@group(1) @binding(5) var nearest: sampler;
@group(2) @binding(0) var<uniform> sky_light: SkyLight;
@group(2) @binding(1) var sky_map: texture_2d<f32>;

const GI_OFF = 0u; const GI_PROBES = 2u;
const CLASS_UNLIT = 3u; const CLASS_FOLIAGE = 5u;
const SUN_SHADOWS = 4u;
const BRIGHTEST = 60000.0;
const LUMA = vec3<f32>(0.2126, 0.7152, 0.0722);
/// Whether `cs_shadow_bits` lists the lamps of each tile, see trial.rs.
const TRIAL_TILE_LAMPS = 0u;
/// Whether tile_bits.wgsl does, `tile_list` there.
const TRIAL_TILE_LIST = 0u;
/// Whether one_read.wgsl wrote the bits, `one_read` there: one bit a lamp, and the last four for the sun.
const TRIAL_ONE_READ = 1u;
/// Whether lamps have slots in the second word too, `more_slots` there.
const TRIAL_MORE_SLOTS = 0u;
/// Whether tiles say where all of their pixels have the same bits, `tile_edges` there.
const TRIAL_TILE_EDGES = 0u;
/// Whether the shadow on the other side of a leaf has three reads of its edge in place of sixteen, `leaf_light` there.
const TRIAL_LEAF_LIGHT = 0u;
/// How much of a lamp is lost where it lies outside of the cone that GTAO has found open, `cone_shadow` there.
const TRIAL_CONE_SHADOW = 0.0;
/// Over how much of the cosine that begins, so that the shade of small things has no hard end.
const CONE_EDGE = 0.3;
/// The tiles that this pipeline lights, with `light_kinds` there.
override LIGHT_KIND: u32 = 4u;

@vertex
fn vs_lighting(@builtin(vertex_index) index: u32) -> @builtin(position) vec4<f32> {
    return vec4<f32>(f32(index & 1u) * 4.0 - 1.0, f32(index >> 1u) * 4.0 - 1.0, 0.0, 1.0);
}

struct Point { position: vec3<f32>, to_eye: vec3<f32>, lit: Lit, roughness: f32, coat_roughness: f32, occlusion: f32, unlit: bool,
    through: vec3<f32>,               // the part of the light on the other side of a leaf that comes out on this one
}

fn point_at(pixel: vec2<u32>) -> Point {
    var p: Point;
    let params = textureLoad(gb_params, pixel, 0);
    let packed = u32(params.a * 255.0 + 0.5);
    p.unlit = (packed & 15u) == CLASS_UNLIT;
    let ndc = (vec2<f32>(pixel) + 0.5) * view.viewport.zw * vec2<f32>(2.0, -2.0) + vec2<f32>(-1.0, 1.0);
    let at = view.inv_view_proj * vec4<f32>(ndc, textureLoad(depth, pixel, 0), 1.0);
    p.position = at.xyz / at.w;
    // Row 2 of an orthographic projection falls along the line of sight.
    let along = vec3<f32>(view.view_proj[0].z, view.view_proj[1].z, view.view_proj[2].z);
    p.to_eye = normalize(select(-p.position, along, (view.flags & VIEW_ORTHO) != 0u));
    let folded = unpack2x16snorm(textureLoad(gb_normal, pixel, 0).x);
    var n = vec3<f32>(folded, 1.0 - abs(folded.x) - abs(folded.y));
    n -= vec3<f32>(select(vec2<f32>(-1.0), vec2<f32>(1.0), n.xy >= vec2<f32>(0.0)) * max(-n.z, 0.0), 0.0);
    n = normalize(n);
    // The gloss that a light probe happens to see is not there for the points around it.
    p.roughness = select(params.x, 1.0, inputs.capture != 0u);
    p.coat_roughness = f32(packed >> 4u) / 15.0;
    p.occlusion = params.y;
    let roots = textureLoad(gb_color, pixel, 0);
    let color = roots * roots;
    let n_v = clamp(dot(n, p.to_eye), 1.0e-3, 1.0);
    let table = textureSampleLevel(brdf_table, linear, table_place(n_v, p.roughness), 0.0).xy;
    var coat_table = vec2<f32>(1.0, 0.0);
    let layers = LIGHT_KIND >= KIND_LAYERS && !is_left_out(LEFT_LAYERS);
    if layers { coat_table = textureSampleLevel(brdf_table, linear, table_place(n_v, p.coat_roughness), 0.0).xy; }
    let leaf = layers && (packed & 15u) == CLASS_FOLIAGE;
    p.lit = lit_of(n, p.to_eye, color.rgb, color.a, p.roughness, select(params.z, 0.0, leaf || !layers), p.coat_roughness, table, coat_table);
    // A leaf gives no more than it gets, so what comes through is at most what it doesn't send back.
    if leaf {
        p.through = min(color.rgb * params.z, 1.0 - color.rgb) * (1.0 - color.a);
        // Leaves have no coat, so its roughness says how much of what they mirror is lost in the shade of others.
        p.lit.boost *= 1.0 - p.coat_roughness;
        p.lit.reflected *= 1.0 - p.coat_roughness;
    }
    return p;
}

/// How many of the pixels around one have a bit, for each of the 32 bits: bit `i` of the numbers together counts bit `i`, those
/// of `low` for 1, 2, 4 and 8 pixels and that of `all` for 16.
struct Count { low: vec4<u32>, all: u32 }
/// The two words of `cs_shadow_bits`, counted, and how many pixels that was.
struct Seen { first: Count, second: Count, pixels: f32 }

/// Adds three numbers of one bit for each of the 32 lights: the sums, and what is carried.
fn add_bits(a: u32, b: u32, c: u32) -> vec2<u32> {
    let odd = a ^ b;
    return vec2<u32>(odd ^ c, (a & b) | (odd & c));
}
/// How many of four words have each bit, as three words for 1, 2 and 4.
fn count_four(words: vec4<u32>) -> vec3<u32> {
    let odd = words.xz ^ words.yw;
    let both = words.xz & words.yw;
    return vec3<u32>(odd.x ^ odd.y, both.x ^ both.y ^ (odd.x & odd.y), both.x & both.y);
}
/// How many of sixteen words have each bit. No loop, because what a loop writes to by its number stays in slow memory.
fn count_bits(a4: vec4<u32>, b4: vec4<u32>, c4: vec4<u32>, d4: vec4<u32>) -> Count {
    let a = count_four(a4);
    let b = count_four(b4);
    let c = count_four(c4);
    let d = count_four(d4);
    let ones = count_four(vec4<u32>(a.x, b.x, c.x, d.x));
    let twos = count_four(vec4<u32>(a.y, b.y, c.y, d.y));
    let fours = count_four(vec4<u32>(a.z, b.z, c.z, d.z));
    // `ones` counts from 1 on, `twos` from 2 on and `fours` from 4 on, so they are added a step apart.
    let four = add_bits(ones.z, twos.y, ones.y & twos.x);
    let eight = add_bits(twos.z, fours.y, four.y);
    let last = four.x & fours.x;
    return Count(vec4<u32>(ones.x, ones.y ^ twos.x, four.x ^ fours.x, eight.x ^ last), fours.z | eight.y | (eight.x & last));
}
/// The words of 2 x 2 pixels, 0 for those that don't count, and how many do.
struct Four { first: vec4<u32>, second: vec4<u32>, pixels: f32 }

/// Of 2 x 2 pixels, `corner` away from one, those that lie on its surface. The depth is linear across a plane on the screen, so
/// where the surface goes on is known from the pixels beside it.
fn four_at(at: vec2<i32>, corner: vec2<i32>, middle: f32, slope: vec2<f32>, off: f32, both: bool) -> Four {
    let place = vec2<f32>(at + corner + 1) * view.viewport.zw;
    let steps = vec2<f32>(corner);
    let expected = middle + slope.x * (steps.x + vec4<f32>(0.0, 1.0, 1.0, 0.0)) + slope.y * (steps.y + vec4<f32>(1.0, 1.0, 0.0, 0.0));
    let same = abs(textureGather(depth, nearest, place) - expected) < vec4<f32>(off);
    let first = select(vec4<u32>(0u), textureGather(0, shadow_bits, nearest, place), same);
    var second = first;
    if both { second = select(vec4<u32>(0u), textureGather(1, shadow_bits, nearest, place), same); }
    return Four(first, second, dot(vec4<f32>(same), vec4<f32>(1.0)));
}
/// The bits of the 4 x 4 pixels around one that lie on the same surface.
fn seen_around(pixel: vec2<u32>, middle: f32) -> Seen {
    let at = vec2<i32>(pixel);
    let sides = vec4<f32>(textureLoad(depth, at + vec2<i32>(1, 0), 0) - middle, middle - textureLoad(depth, at - vec2<i32>(1, 0), 0),
        textureLoad(depth, at + vec2<i32>(0, 1), 0) - middle, middle - textureLoad(depth, at - vec2<i32>(0, 1), 0));
    let slope = select(sides.yw, sides.xz, abs(sides.xz) < abs(sides.yw));
    let off = 0.003 * middle + 0.5 * (abs(slope.x) + abs(slope.y));
    // The middle of an even number of pixels is half a pixel off, and it stays there. If it changed sides from frame to frame,
    // the edges of shadows would swing wherever no TAA takes the mean.
    let more = TRIAL_ONE_READ != 0u && TRIAL_MORE_SLOTS != 0u && (textureLoad(shadow_bits, pixel, 0).y & TILE_HAS_MORE) != 0u;
    let both = TRIAL_ONE_READ == 0u || more;
    let a = four_at(at, vec2<i32>(-1, -1), middle, slope, off, both);
    let b = four_at(at, vec2<i32>(1, -1), middle, slope, off, both);
    let c = four_at(at, vec2<i32>(-1, 1), middle, slope, off, both);
    let d = four_at(at, vec2<i32>(1, 1), middle, slope, off, both);
    let count = count_bits(a.first, b.first, c.first, d.first);
    var seen = Seen(count, count, a.pixels + b.pixels + c.pixels + d.pixels);
    if TRIAL_ONE_READ != 0u && !more { return seen; }
    // The words differ only where a light passes some of the reads of a pixel, which is at the edges of a few lights.
    if any(((a.first ^ a.second) | (b.first ^ b.second) | (c.first ^ c.second) | (d.first ^ d.second)) != vec4<u32>(0u)) {
        seen.second = count_bits(a.second, b.second, c.second, d.second);
    }
    return seen;
}
/// What a pixel says of itself. That is the same as around it where no shadow has an edge.
fn seen_alone(pixel: vec2<u32>) -> Seen {
    let bits = textureLoad(shadow_bits, pixel, 0);
    return Seen(Count(vec4<u32>(bits.x, 0u, 0u, 0u), 0u), Count(vec4<u32>(bits.y, 0u, 0u, 0u), 0u), 1.0);
}
/// Whether the 4 x 4 pixels around one may have different bits. They lie in up to four tiles, and each of their corners in one of those.
fn is_edge_near(pixel: vec2<u32>) -> bool {
    let at = vec2<i32>(pixel);
    let last = vec2<i32>(textureDimensions(shadow_bits)) - 1;
    let lo = max(at - 1, vec2<i32>(0));
    let hi = min(at + 2, last);
    let a = textureLoad(shadow_bits, lo, 0).xy;
    let b = textureLoad(shadow_bits, vec2<i32>(hi.x, lo.y), 0).xy;
    let c = textureLoad(shadow_bits, vec2<i32>(lo.x, hi.y), 0).xy;
    let d = textureLoad(shadow_bits, hi, 0).xy;
    return ((a.y | b.y | c.y | d.y) & TILE_HAS_EDGE) != 0u || any(((a ^ b) | (a ^ c) | (a ^ d)) != vec2<u32>(0u));
}
fn count_of(count: Count, slot: u32) -> u32 {
    return dot((count.low >> vec4<u32>(slot)) & vec4<u32>(1u), vec4<u32>(1u, 2u, 4u, 8u)) + (((count.all >> slot) & 1u) << 4u);
}
/// The part of a light that arrives, 0 to 1.
fn open_to(seen: Seen, slot: u32) -> f32 {
    if TRIAL_ONE_READ != 0u {
        if TRIAL_MORE_SLOTS != 0u && slot >= LAMP_MORE { return f32(count_of(seen.second, slot - LAMP_MORE)) / max(seen.pixels, 1.0); }
        return f32(count_of(seen.first, slot)) / max(seen.pixels, 1.0);
    }
    return f32(count_of(seen.first, slot) + 2u * count_of(seen.second, slot)) / (max(seen.pixels, 1.0) * f32(LAMP_READS));
}

/// The part of the sun that arrives.
fn sun_open(seen: Seen) -> f32 {
    if TRIAL_ONE_READ == 0u { return open_to(seen, LAMP_SUN); }
    return (open_to(seen, 28u) + open_to(seen, 29u) + open_to(seen, 30u) + open_to(seen, 31u)) * 0.25;
}

/// How much of the sun reaches the other side of a leaf.
fn sun_behind(p: Point, noise: vec2<f32>) -> f32 {
    if TRIAL_LEAF_LIGHT != 0u {
        return f32(sun_taps(p.position, -p.lit.normal, environment.sun_direction, environment.sun_cos_radius, leaf_places(noise))) / f32(LAMP_READS);
    }
    return sun_shadow(p.position, -p.lit.normal, environment.sun_direction, environment.sun_cos_radius, noise);
}

/// The same for a lamp.
fn lamp_behind(i: u32, p: Point, noise: vec2<f32>) -> f32 {
    if TRIAL_LEAF_LIGHT != 0u {
        let from_light = p.position - lights[i].position;
        let distance = max(length(from_light), 1.0e-6);
        return f32(local_taps(first_local_view(i), lights[i].source_radius, from_light, distance, from_light / distance, -p.lit.normal,
            shadow_level_of_detail(p.position), sun_pixel(p.position), leaf_places(noise))) / f32(LAMP_READS);
    }
    return local_shadow(i, lights[i].position, lights[i].source_radius, p.position, -p.lit.normal, noise);
}

/// Set by a pass that wants the lux on the front of a surface and on its back apart from what it mirrors. `direct` adds them up here.
var<private> keeps_lux: bool = false;
var<private> lux_front: vec3<f32>;
var<private> lux_behind: vec3<f32>;

/// What GTAO says of the pixel: the way that is most open, and the cosine at which the open cone around it ends.
var<private> cone: vec4<f32> = vec4<f32>(0.0, 0.0, 0.0, -1.0);
/// The part of a lamp in this direction that nothing small close by keeps away. An open surface has all of it at every angle.
fn cone_open(to_light: vec3<f32>) -> f32 {
    if TRIAL_CONE_SHADOW <= 0.0 { return 1.0; }
    return 1.0 - TRIAL_CONE_SHADOW * (1.0 - smoothstep(cone.w - CONE_EDGE, cone.w, dot(cone.xyz, to_light)));
}

/// `answer`, or without what a surface mirrors if that is left out.
fn answer_to(s: Lit, l: vec3<f32>, spread: f32) -> vec3<f32> {
    if is_left_out(LEFT_GLOSS) { return s.diffuse / PI * clamp(dot(s.normal, l), 0.0, 1.0); }
    return answer(s, l, spread);
}

fn direct(p: Point, pixel: vec2<u32>, noise: vec2<f32>, seen: Seen) -> vec3<f32> {
    var sum = vec3<f32>(0.0);
    let to_sun = -environment.sun_direction;
    if any(sky_light.sun > vec3<f32>(0.0)) {
        let spread = sqrt(max(1.0 - environment.sun_cos_radius * environment.sun_cos_radius, 0.0));
        let open = select(1.0, sun_open(seen), (environment.flags & SUN_SHADOWS) != 0u && !is_left_out(LEFT_SUN_SHADOW));
        if open > 0.0 {
            sum += answer_to(p.lit, to_sun, spread) * sky_light.sun * open;
            if keeps_lux { lux_front += clamp(dot(p.lit.normal, to_sun), 0.0, 1.0) * sky_light.sun * open; }
        }
        // The other side of a leaf has a shadow of its own, and no pixel holds its bit.
        let behind = -dot(p.lit.normal, to_sun);
        if LIGHT_KIND >= KIND_LAYERS && behind > 0.0 && any(p.through > vec3<f32>(0.0)) {
            var lit = 1.0;
            if (environment.flags & SUN_SHADOWS) != 0u && !is_left_out(LEFT_SUN_SHADOW) {
                lit = sun_behind(p, noise);
            }
            if keeps_lux { lux_behind += behind * sky_light.sun * lit; } else { sum += p.through / PI * behind * sky_light.sun * lit; }
        }
    }
    let words = (froxel.light_count + 31u) / 32u;
    if words == 0u || LIGHT_KIND == KIND_SUN || is_left_out(LEFT_LAMPS) { return sum; }
    let by_tile = (TRIAL_TILE_LAMPS != 0u || TRIAL_TILE_LIST != 0u) && inputs.tile_lamps != 0u;
    var first = 0u;
    if by_tile {
        first = (pixel.y / 8u * ((textureDimensions(shadow_bits).x + 7u) / 8u) + pixel.x / 8u) * words;
    } else {
        first = froxel_of(p.position) * 32u;
    }
    for (var word = 0u; word < words; word++) {
        var bits = 0u;
        if by_tile { bits = tile_lamps[first + word]; } else { bits = light_masks[first + word]; }
        while bits != 0u {
            let i = word * 32u + firstTrailingBit(bits);
            bits &= bits - 1u;
            let slot = lamp_slots[i];
            let to_light = lights[i].position - p.position;
            if LIGHT_KIND >= KIND_LAYERS && any(p.through > vec3<f32>(0.0)) && dot(p.lit.normal, to_light) < 0.0 {
                let part = arriving(lights[i], to_light);
                if part <= 0.0 { continue; }
                var lit = 1.0;
                if slot != LAMP_OPEN && !is_left_out(LEFT_LAMP_SHADOWS) {
                    lit = lamp_behind(i, p, noise);
                }
                let behind = -dot(p.lit.normal, normalize(to_light));
                if keeps_lux { lux_behind += behind * lights[i].color * part * lit; } else { sum += p.through / PI * behind * lights[i].color * part * lit; }
                if is_left_out(LEFT_OTHER_LAMPS) { return sum; }
                continue;
            }
            var open = 1.0;
            if (slot < LAMP_SUN || (TRIAL_MORE_SLOTS != 0u && slot >= LAMP_MORE)) && !is_left_out(LEFT_LAMP_SHADOWS) { open = open_to(seen, slot); }
            if open <= 0.0 { continue; }
            let part = arriving(lights[i], to_light);
            if part <= 0.0 { continue; }
            let distance = max(length(to_light), 1.0e-6);
            let spread = min(lights[i].source_radius / distance, 1.0);
            let light = answer_to(p.lit, to_light / distance, spread) * lights[i].color * part;
            if slot == LAMP_ALONE && !is_left_out(LEFT_LAMP_SHADOWS) && any(light > vec3<f32>(0.0)) {
                open = local_shadow(i, lights[i].position, lights[i].source_radius, p.position, p.lit.normal, noise);
            }
            open *= cone_open(to_light / distance);
            sum += light * open;
            if keeps_lux { lux_front += clamp(dot(p.lit.normal, to_light / distance), 0.0, 1.0) * lights[i].color * part * open; }
            if is_left_out(LEFT_OTHER_LAMPS) { return sum; }
        }
    }
    return sum;
}

/// What a surface mirrors of light from everywhere.
fn mirrors(p: Point) -> vec3<f32> { return p.lit.reflected * (1.0 - p.lit.coat_reflected) + p.lit.coat_reflected; }

/// The light of the sun and the lamps from what direct_turns.wgsl keeps of it.
fn kept_light(p: Point, pixel: vec2<u32>) -> vec3<f32> {
    let kept = textureLoad(direct_light, pixel, 0);
    let color = kept.rgb / max(dot(kept.rgb, LUMA), 1.0e-6);
    return (p.lit.diffuse * (1.0 - p.lit.coat_reflected) + p.through) / PI * kept.rgb + mirrors(p) * color * kept.a;
}

/// The light from everywhere else. A map with one texel is one that nobody has filled, and then the sky stands in.
fn ambient(p: Point, place: vec2<f32>) -> vec3<f32> {
    let n = p.lit.normal;
    // GTAO gives how much is closed, and the way that is most open.
    var closed = vec4<f32>(0.0);
    if !is_left_out(LEFT_OCCLUSION) { closed = textureSampleLevel(occlusion_map, linear, place, 0.0); }
    let bent = select(normalize(n + closed.xyz), n, closed.a == 0.0);
    let open = p.occlusion * (1.0 - closed.a);
    var arriving = environment.ambient * PI;
    var behind = arriving;
    var mirrored = environment.ambient;
    var coat_mirrored = environment.ambient;
    if inputs.gi != GI_OFF {
        arriving = sky_irradiance(sky_light, bent);
        behind = sky_irradiance(sky_light, -bent);
        var sky_share = 1.0;
        // Without probes nothing knows the light that streets and walls send back, and the ambient stands for it.
        var unknown = environment.ambient;
        if inputs.gi >= GI_PROBES && textureDimensions(indirect_map).x > 1u && !is_left_out(LEFT_PROBES) {
            // They know it, and where no volume is it's in what they give.
            unknown = vec3<f32>(0.0);
            // Of the pixel's own size, so this is the pixel. Alpha is how much of what is around it is sky.
            let found = textureSampleLevel(indirect_map, linear, place, 0.0);
            arriving = found.rgb;
            // For a leaf it's what both of its sides get together.
            behind = found.rgb;
            sky_share = found.a;
        }
        let way = reflect(-p.to_eye, n);
        // A rough lobe leans towards the normal.
        let leaning = normalize(mix(way, n, p.roughness * p.roughness * 0.5));
        mirrored = textureSampleLevel(sky_map, linear, sky_map_place(leaning), sky_map_level(sky_map, p.roughness)).rgb;
        if p.lit.coat > 0.0 {
            coat_mirrored = textureSampleLevel(sky_map, linear, sky_map_place(way), sky_map_level(sky_map, p.coat_roughness)).rgb;
        }
        // Where there is no sky a smooth surface mirrors the light of its surroundings, as far as the probes know it.
        let around = arriving / PI * (1.0 - sky_share);
        mirrored = mirrored * sky_share + around + unknown;
        coat_mirrored = coat_mirrored * sky_share + around + unknown;
        arriving = arriving * environment.gi_intensity + unknown * PI;
        behind = behind * environment.gi_intensity + unknown * PI;
    }
    // Reflections are dimmed where the surface sees little of what is around it (Lagarde and de Rousiers 2014).
    let clear = clamp(pow(p.lit.n_v + open, exp2(-16.0 * p.roughness - 1.0)) - 1.0 + open, 0.0, 1.0);
    let known = textureSampleLevel(reflection_map, linear, place, 0.0);
    mirrored = mirrored * clear * (1.0 - known.a) + known.rgb;
    coat_mirrored = coat_mirrored * clear * (1.0 - known.a) + known.rgb;
    let base = (p.lit.diffuse * arriving + p.through * behind) / PI * open + p.lit.reflected * mirrored;
    return base * (1.0 - p.lit.coat_reflected) + p.lit.coat_reflected * coat_mirrored;
}

/// Metres from the glowing part of a lamp within which another glowing surface is taken for its shade.
const SHADE_REACH = 0.3;
/// A light probe gets the light of a lamp from what it shines on. The glass or shade around the lamp glows because of that same
/// light, so it only looks bright and lights nothing a second time. Where no lamp is lit a glowing surface is a light itself.
fn is_shade_of_lamp(position: vec3<f32>) -> bool {
    let words = (froxel.light_count + 31u) / 32u;
    if words == 0u { return false; }
    let first = froxel_of(position) * 32u;
    for (var word = 0u; word < words; word++) {
        var bits = light_masks[first + word];
        while bits != 0u {
            let i = word * 32u + firstTrailingBit(bits);
            bits &= bits - 1u;
            let near = distance(lights[i].position, position) < lights[i].source_radius + SHADE_REACH;
            if near && any(lights[i].color > vec3<f32>(0.0)) { return true; }
        }
    }
    return false;
}

/// Alpha is the part of the light in the HDR image that stays.
@fragment
fn fs_lighting(@builtin(position) at: vec4<f32>) -> @location(0) vec4<f32> {
    let pixel = vec2<u32>(at.xy);
    if is_left_out(LEFT_ALL) { return vec4<f32>(0.0, 0.0, 0.0, 1.0); }
    if LIGHT_KIND != KIND_ANY {
        let tiles = (textureDimensions(depth) + 7u) / 8u;
        let tile = pixel.y / 8u * tiles.x + pixel.x / 8u;
        if tile_lamps[arrayLength(&tile_lamps) - tiles.x * tiles.y + tile] != LIGHT_KIND { discard; }
    }
    let p = point_at(pixel);
    let kept = select(1.0, 0.0, inputs.capture == 2u && is_shade_of_lamp(p.position));
    if p.unlit { return vec4<f32>(0.0, 0.0, 0.0, kept); }
    var around = vec3<f32>(0.0);
    if !is_left_out(LEFT_AMBIENT) { around = ambient(p, at.xy * view.viewport.zw); }
    if TRIAL_LIGHT_TURNS != 0u && textureDimensions(direct_light).x > 1u {
        return vec4<f32>(min(kept_light(p, pixel) + around, vec3<f32>(BRIGHTEST)), kept);
    }
    var seen: Seen;
    // Where all pixels around it say the same, counting them gives what the pixel says itself.
    let tiles_say = TRIAL_TILE_EDGES != 0u && TRIAL_TILE_LIST != 0u && TRIAL_ONE_READ != 0u && inputs.tile_lamps != 0u;
    if LIGHT_KIND < KIND_EDGES || is_left_out(LEFT_NEIGHBOURS) || (tiles_say && !is_edge_near(pixel)) {
        seen = seen_alone(pixel);
    } else {
        seen = seen_around(pixel, textureLoad(depth, pixel, 0));
    }
    if TRIAL_CONE_SHADOW > 0.0 {
        let closed = textureSampleLevel(occlusion_map, linear, at.xy * view.viewport.zw, 0.0);
        // The part of a hemisphere that a cone leaves open, weighted by the cosine, is the square of the sine of its angle.
        if closed.a > 0.0 { cone = vec4<f32>(normalize(p.lit.normal + closed.xyz), sqrt(min(closed.a, 1.0))); }
    }
    let light = direct(p, pixel, shadow_noise(pixel, 0u), seen) + around;
    return vec4<f32>(min(light, vec3<f32>(BRIGHTEST)), kept);
}
