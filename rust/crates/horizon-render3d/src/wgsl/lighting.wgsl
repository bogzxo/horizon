// lighting.wgsl: deferred lighting (plan section 7.1). One triangle covers the view and adds to the emissive light that
// is in the HDR image already, so nothing has to read and write that image at once. The depth test leaves out the sky.
// Put it after common.wgsl, types.wgsl, shadow.wgsl, froxels.wgsl, brdf.wgsl, responses.wgsl and the sky's light.wgsl.
/// `capture` is 1 for a face of a cube, 2 for one of a light probe.
/// With `split` a shader with `PLAIN` lights all pixels that have no other layer and no lamp without a slot, and one without it the rest.
/// With `own_light` a draw with `RESPONSES` lights fabric, skin and brushed metal. Without it they are lit as an ordinary surface.
struct LightingInputs { gi: u32, capture: u32, split: u32, own_light: u32, contact: u32, reserved0: u32, reserved1: u32, reserved2: u32 }
override PLAIN: bool = false;
// Outdoor main view with no local lights or active probe map.
override DAY_VIEW: bool = false;
// Lights the strands of hair and nothing else, see `lit_hair`. The other shaders leave those pixels to it.
override HAIR: bool = false;
// Lights fabric, skin and brushed metal and nothing else, see responses.wgsl.
override RESPONSES: bool = false;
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
@group(0) @binding(11) var sun_contacts: texture_2d<f32>;
@group(0) @binding(13) var shadow_bits: texture_2d<u32>;             // see shadow_bits.wgsl
@group(0) @binding(15) var<storage, read> tile_lamps: array<u32>;    // a bit for each lamp of 8 x 8 pixels, see tile_bits.wgsl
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
const TRIAL_LEAF_LIGHT = 1.0;
const TRIAL_SKY_FILL = 1.0;
const TRIAL_SHELTERED_SKY = 1.0;
const TRIAL_WOOD_LIGHT = 0u;
const TRIAL_LITTER_LIGHT = 0u;
const TRIAL_CROWN_NORMALS = 1.0;
const TRIAL_BRANCH_LIGHT = 0.0;
const SUN_SHADOWS = 4u;
const BRIGHTEST = 60000.0;
const LUMA = vec3<f32>(0.2126, 0.7152, 0.0722);
/// Whether the bits of a leaf that turns away from the sun are those of its other side, `leaf_bits` there.
const TRIAL_LEAF_BITS = 0u;
const TRIAL_SHARED_SUN = 0u;
const TRIAL_FOREST_BITS = 1u;
const TRIAL_LIGHT_FLOOR = 0u;
const TRIAL_FOREST_SUN = 1u;
fn forest_sun() -> bool {
    return DAY_VIEW || (TRIAL_FOREST_SUN != 0u && (view.flags & (VIEW_LANDSCAPE_SKY | VIEW_FINE_AIR)) == VIEW_LANDSCAPE_SKY);
}
const TRIAL_CLOUD_TILES = 0u;
/// How much of the sun and of lamps small gaps keep away that only the occlusion of a surface knows (Chan 2018).
const TRIAL_MICRO_SHADOW = 0.0;
/// 1 makes a surface rougher by how much its normal turns from pixel to pixel (Tokuyoshi and Kaplanyan 2021).
const TRIAL_SMOOTH_GLOSS = 0u;
/// 1 has rough surfaces send light back to where it comes from (Portsmouth, Kutz and Hill 2025).
const TRIAL_ROUGH_DIFFUSE = 0u;

fn cloud_light_at(pixel: vec2<u32>, position: vec3<f32>, sun: vec3<f32>) -> f32 {
    if TRIAL_CLOUD_TILES != 0u && froxel.light_count == 0u && (environment.flags & SUN_SHADOWS) != 0u && !is_left_out(LEFT_SUN_SHADOW) {
        let word = textureLoad(shadow_bits, pixel, 0).y;
        if (word & 0x10000u) != 0u { return unpack2x16float(word).x; }
    }
    return sun_past_clouds(position, sun);
}
/// The same for lamps, `leaf_lamps` there.
const TRIAL_LEAF_LAMPS = 1u;
/// How much of a lamp is lost where it lies outside of the cone that GTAO has found open, `cone_shadow` there.
const TRIAL_CONE_SHADOW = 1.0;
/// Over how much of the cosine that begins, so that the shade of small things has no hard end.
const CONE_EDGE = 0.3;

@vertex
fn vs_lighting(@builtin(vertex_index) index: u32) -> @builtin(position) vec4<f32> {
    return vec4<f32>(f32(index & 1u) * 4.0 - 1.0, f32(index >> 1u) * 4.0 - 1.0, 0.0, 1.0);
}

struct Point { position: vec3<f32>, to_eye: vec3<f32>, lit: Lit, roughness: f32, coat_roughness: f32, occlusion: f32, unlit: bool,
    crown: f32,
    tangent: vec3<f32>,               // along a strand of hair
    through: vec3<f32>,               // the part of the light on the other side of a leaf that comes out on this one
}

fn lighting_normal(pixel: vec2<u32>) -> vec3<f32> {
    let folded = unpack2x16snorm(textureLoad(gb_normal, pixel, 0).x);
    var n = vec3<f32>(folded, 1.0 - abs(folded.x) - abs(folded.y));
    n -= vec3<f32>(select(vec2<f32>(-1.0), vec2<f32>(1.0), n.xy >= vec2<f32>(0.0)) * max(-n.z, 0.0), 0.0);
    return normalize(n);
}

/// How rough a surface is for a pixel within which its normal turns. An edge of something is no bend.
fn smooth_gloss(pixel: vec2<u32>, n: vec3<f32>, roughness: f32) -> f32 {
    let last = vec2<u32>(view.viewport.xy) - 1u;
    let beside = lighting_normal(min(pixel ^ vec2<u32>(1u, 0u), last));
    let below = lighting_normal(min(pixel ^ vec2<u32>(0u, 1u), last));
    var turns = 0.0;
    if dot(beside, n) > 0.8 { turns += dot(beside - n, beside - n); }
    if dot(below, n) > 0.8 { turns += dot(below - n, below - n); }
    return sqrt(sqrt(min(pow(roughness, 4.0) + min(0.5 * turns, 0.18), 1.0)));
}

fn point_at(pixel: vec2<u32>, grass: ptr<function, f32>) -> Point {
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
    let n = lighting_normal(pixel);
    // The gloss that a light probe happens to see is not there for the points around it.
    p.roughness = select(params.x, 1.0, !PLAIN && inputs.capture != 0u);
    if TRIAL_SMOOTH_GLOSS != 0u && (packed & 15u) != CLASS_FOLIAGE { p.roughness = smooth_gloss(pixel, n, p.roughness); }
    p.coat_roughness = f32(packed >> 4u) / 15.0;
    // These have other numbers where the rest has its metal and its coat.
    let special = !PLAIN && has_own_light(packed & 15u);
    let oil = p.coat_roughness;
    if RESPONSES { p.coat_roughness = OIL_ROUGH; }
    p.crown = 1.0;
    var bulk = false;
    if (packed & 15u) == 0u {
        p.crown = 1.0 - p.coat_roughness;
        if TRIAL_CROWN_NORMALS != 0.0 && (view.flags & VIEW_LANDSCAPE_SKY) != 0u {
            bulk = (packed & 128u) != 0u;
            p.crown = 1.0 - f32((packed >> 4u) & 7u) / 7.0;
        }
        p.coat_roughness = 0.0;
    }
    p.occlusion = params.y;
    let roots = textureLoad(gb_color, pixel, 0);
    let color = roots * roots;
    let n_v = clamp(dot(n, p.to_eye), 1.0e-3, 1.0);
    let table = textureSampleLevel(brdf_table, linear, table_place(n_v, p.roughness), 0.0).xy;
    var coat_table = vec2<f32>(1.0, 0.0);
    let layers = !PLAIN && !is_left_out(LEFT_LAYERS);
    let leaf = layers && (packed & 15u) == CLASS_FOLIAGE;
    // Leaf transmission also uses params.z. It never creates a clear coat.
    if layers && (!DAY_VIEW || (!leaf && params.z > 0.0)) {
        coat_table = textureSampleLevel(brdf_table, linear, table_place(n_v, p.coat_roughness), 0.0).xy;
    }
    // Ground | 8 carries unresolved grass cover instead of metallic.
    let field = (packed & 15u) == 14u;
    let metal = select(color.a, 0.0, field || (special && (packed & 15u) != CLASS_BRUSHED));
    var coat = select(params.z, 0.0, leaf || !layers || special);
    if RESPONSES && (packed & 15u) == CLASS_SKIN { coat = oil; }
    p.lit = lit_of(n, p.to_eye, color.rgb, metal, p.roughness, coat, p.coat_roughness, table, coat_table);
    if RESPONSES {
        own = response_at(packed & 15u, n, p.to_eye, color.rgb, p.roughness, roots.a, params.z, oil);
        // Ears and fingers let red light through.
        if own.kind == CLASS_SKIN { p.through = color.rgb * SKIN_DEEP * (0.5 * params.z); }
    }
    if bulk {
        p.lit.reflected = vec3<f32>(0.0);
        p.lit.boost = vec3<f32>(0.0);
    }
    if field {
        // A grazing ray crosses many stems. The ground seen through
        // the gaps still has its own reflection. Blades with different
        // orientations do not share a bright highlight from the sky.
        let gaps = 1.0 - color.a;
        let open = gaps * mix(gaps, 1.0, n_v);
        var mirror = open + (1.0 - open) * (0.016 + 0.13 * n_v);
        if (view.flags & VIEW_LANDSCAPE_SKY) != 0u {
            // Gaps between thinning blades show the projected mass of the
            // same blades, including their sky visibility and forward scatter.
            let metres = length(p.position);
            (*grass) = (0.74 * color.a * color.a) * smoothstep(10.0, 34.0, metres) * (1.0 - smoothstep(104.0, 208.0, metres));
            mirror = mix(mirror, 0.4, (*grass));
            let sky = exp(-CLOSED_LAYERS * (1.0 - LEAF_TRANSMISSION) * p.coat_roughness);
            let layer = mix(sky, sqrt(sky), 0.44 * p.coat_roughness);
            p.occlusion = mix(p.occlusion, layer, (*grass));
        }
        p.lit.reflected *= mirror;
        p.lit.boost *= mirror;
    }
    // A leaf gives no more than it gets, so what comes through is at most what it doesn't send back.
    if leaf {
        p.through = min(color.rgb * params.z, 1.0 - color.rgb) * (1.0 - color.a);
        if TRIAL_LEAF_LIGHT != 0.0 && (view.flags & VIEW_LANDSCAPE_SKY) != 0u {
            // A bright albedo texel describes the face of the leaf. The
            // opposite face cannot transmit that much of the beam. Keep
            // the material hue and ease from 3% towards 9% transmission.
            let light = dot(p.through, LUMA);
            let excess = max(light - 0.03, 0.0);
            let left = excess / (1.0 + excess / 0.06);
            p.through *= 1.0 - (excess - left) / max(light, 0.03);
        }
        // Leaves have no coat, so its roughness says how much of what they mirror is lost in the shade of others.
        p.lit.boost *= 1.0 - p.coat_roughness;
        p.lit.reflected *= 1.0 - p.coat_roughness;
    }
    return p;
}

/// How many of the pixels around one have a bit, for each of the 32 bits: bit `i` of the numbers together counts bit `i`, those
/// of `low` for 1, 2, 4 and 8 pixels and that of `all` for 16.
struct Count { low: vec4<u32>, all: u32 }
/// The two words of `cs_tile_bits`, counted, and how many pixels that was. `whole` is 1 for each 2 x 2 pixels around that lie on the
/// surface all four.
struct Seen { first: Count, second: Count, pixels: f32, whole: vec4<f32>, rim: vec2<f32>, contact: f32 }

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
fn sun_hits(taps: Four) -> u32 {
    let mask = ((1u << SUN_BITS) - 1u) << LAMP_SUN;
    let hits = countOneBits(taps.first & vec4<u32>(mask));
    return hits.x + hits.y + hits.z + hits.w;
}
/// The bits of the 4 x 4 pixels around one that lie on the same surface.
fn seen_around(pixel: vec2<u32>, middle: f32, ground: f32) -> Seen {
    let at = vec2<i32>(pixel);
    let sides = vec4<f32>(textureLoad(depth, at + vec2<i32>(1, 0), 0) - middle, middle - textureLoad(depth, at - vec2<i32>(1, 0), 0),
        textureLoad(depth, at + vec2<i32>(0, 1), 0) - middle, middle - textureLoad(depth, at - vec2<i32>(0, 1), 0));
    let slope = select(sides.yw, sides.xz, abs(sides.xz) < abs(sides.yw));
    var off = 0.003 * middle + 0.5 * (abs(slope.x) + abs(slope.y));
    // Strands beside each other are no plane. Those within some centimetres share their light.
    if HAIR { off = max(off, HAIR_DEEP * middle * middle / view.near); }
    // The middle of an even number of pixels is half a pixel off, and it stays there. If it changed sides from frame to frame,
    // the edges of shadows would swing wherever no TAA takes the mean.
    let sun_only = DAY_VIEW || (TRIAL_FOREST_BITS != 0u && froxel.light_count == 0u &&
        (view.flags & (VIEW_LANDSCAPE_SKY | VIEW_FINE_AIR)) == VIEW_LANDSCAPE_SKY);
    let more = !sun_only && (textureLoad(shadow_bits, pixel, 0).y & TILE_HAS_MORE) != 0u;
    let a = four_at(at, vec2<i32>(-1, -1), middle, slope, off, more);
    let b = four_at(at, vec2<i32>(1, -1), middle, slope, off, more);
    let c = four_at(at, vec2<i32>(-1, 1), middle, slope, off, more);
    let d = four_at(at, vec2<i32>(1, 1), middle, slope, off, more);
    let pixels = vec4<f32>(a.pixels, b.pixels, c.pixels, d.pixels);
    var seen: Seen;
    seen.pixels = dot(pixels, vec4<f32>(1.0));
    seen.whole = step(vec4<f32>(3.5), pixels);
    if sun_only {
        // Rim and centre both count in units of one fully lit pixel. No lamp reads a Count here.
        seen.rim.x = f32(sun_hits(a) + sun_hits(b) + sun_hits(c) + sun_hits(d)) / f32(SUN_BITS);
    } else {
        seen.first = count_bits(a.first, b.first, c.first, d.first);
        seen.second = seen.first;
    }
    // The shadow search already uses the angular size of the sun and the
    // blocker distance. Round off the 4 by 4 footprint where even one of
    // its 64 samples makes a bright square in deep shade. Only count taps
    // on the same plane, so a trunk cannot borrow light from behind it.
    if ground > 0.0 {
        let left = four_at(at, vec2<i32>(-3, 0), middle, slope, off, false);
        let right = four_at(at, vec2<i32>(3, 0), middle, slope, off, false);
        let top = four_at(at, vec2<i32>(0, -3), middle, slope, off, false);
        let bottom = four_at(at, vec2<i32>(0, 3), middle, slope, off, false);
        let bits = (sun_hits(left) + sun_hits(right)) + (sun_hits(top) + sun_hits(bottom));
        let samples = left.pixels + right.pixels + top.pixels + bottom.pixels;
        // Keep the round rim in deep shadow. Where light already passes
        // between leaves, give the central disc more weight than the rim.
        var weight = 0.55;
        if TRIAL_WOOD_LIGHT != 0u && (view.flags & VIEW_LANDSCAPE_SKY) != 0u && inputs.capture == 0u {
            let centre = f32(sun_hits(a) + sun_hits(b) + sun_hits(c) + sun_hits(d)) / f32(SUN_BITS);
            weight = mix(weight, 0.18, smoothstep(0.05, 0.35, centre / max(seen.pixels, 1.0)));
        }
        seen.rim += vec2<f32>(f32(bits) / f32(SUN_BITS), samples) * (weight * ground);
    }
    if more { seen.second = count_bits(a.second, b.second, c.second, d.second); }
    return seen;
}
fn count_of(count: Count, slot: u32) -> u32 {
    return dot((count.low >> vec4<u32>(slot)) & vec4<u32>(1u), vec4<u32>(1u, 2u, 4u, 8u)) + (((count.all >> slot) & 1u) << 4u);
}
/// The part of a light that arrives, 0 to 1.
fn open_to(seen: Seen, slot: u32) -> f32 {
    if slot >= LAMP_MORE { return f32(count_of(seen.second, slot - LAMP_MORE)) / max(seen.pixels, 1.0); }
    return f32(count_of(seen.first, slot)) / max(seen.pixels, 1.0);
}

fn contact_at(pixel: vec2<u32>) -> f32 {
    if inputs.contact == 0u { return 1.0; }
    return textureLoad(sun_contacts, pixel, 0).x;
}

/// The part of the sun that arrives.
fn sun_open(seen: Seen) -> f32 {
    // Sum the four bit planes of the solar samples before normalising.
    let mask = ((1u << SUN_BITS) - 1u) << LAMP_SUN;
    let planes = countOneBits(seen.first.low & vec4<u32>(mask));
    let hits = dot(planes, vec4<u32>(1u, 2u, 4u, 8u)) + 16u * countOneBits(seen.first.all & mask);
    let mapped = (f32(hits) / f32(SUN_BITS) + seen.rim.x) / max(seen.pixels + seen.rim.y, 1.0);
    return min(mapped, seen.contact);
}

/// How much of the sun reaches the other side of a leaf.
fn sun_behind(p: Point, noise: vec2<f32>) -> f32 {
    return sun_shadow(p.position, -p.lit.normal, environment.sun_direction, environment.sun_cos_radius, noise);
}

/// The same for a lamp.
fn lamp_behind(i: u32, p: Point, noise: vec2<f32>) -> f32 {
    return local_shadow(i, lights[i].position, lights[i].source_radius, p.position, -p.lit.normal, noise);
}

/// What GTAO says of the pixel: the way that is most open, and the cosine at which the open cone around it ends.
var<private> cone: vec4<f32> = vec4<f32>(0.0, 0.0, 0.0, -1.0);
/// The part of a lamp in this direction that nothing small close by keeps away. An open surface has all of it at every angle.
fn cone_open(to_light: vec3<f32>) -> f32 {
    if TRIAL_CONE_SHADOW <= 0.0 { return 1.0; }
    return 1.0 - TRIAL_CONE_SHADOW * (1.0 - smoothstep(cone.w - CONE_EDGE, cone.w, dot(cone.xyz, to_light)));
}

/// 1 works out a lamp with fewer divisions and roots, and asks whether it is in shadow before anything else.
const TRIAL_QUICK_LAMPS = 0u;
/// `light_turns`: whether tiles with `TILE_IS_OLD` go on with the light of the frame before. sort_tiles.wgsl says which.
const TRIAL_LIGHT_TURNS = 0u;
const TILE_IS_OLD = 0x20000000u;
@group(0) @binding(14) var motion: texture_2d<u32>;
@group(0) @binding(16) var lit_before: texture_2d<f32>;
/// 1 discards the pixels that the other of two shaders lights, 0 adds nothing to them.
const TRIAL_DISCARD_OTHERS = 0u;

/// `facets` with one division in place of three.
fn quick_facets(n: vec3<f32>, h: vec3<f32>, n_l: f32, n_v: f32, alpha: f32) -> f32 {
    let a2 = alpha * alpha;
    let n_h = dot(n, h);
    let off = cross(n, h);
    let d = n_h * n_h * a2 + dot(off, off);
    let across = n_l * sqrt(n_v * n_v * (1.0 - a2) + a2) + n_v * sqrt(n_l * n_l * (1.0 - a2) + a2);
    return a2 * (0.5 / PI) / (d * d * across);
}
/// `answer` with these, and without `pow`.
fn quick_answer(s: Lit, l: vec3<f32>, spread: f32) -> vec3<f32> {
    let n_l = min(dot(s.normal, l), 1.0);
    if n_l <= 0.0 { return vec3<f32>(0.0); }
    let between = s.to_eye + l;
    let h = between * inverseSqrt(max(dot(between, between), 1.0e-12));
    let away = 1.0 - clamp(dot(s.to_eye, h), 0.0, 1.0);
    let squared = away * away;
    let grazing = squared * squared * away;
    let base = quick_facets(s.normal, h, n_l, s.n_v, min(s.alpha + spread * 0.5, 1.0));
    var light = s.diffuse * (1.0 / PI) + base * s.boost * (s.f0 + (1.0 - s.f0) * grazing);
    // A plain surface has no coat, and its shader has to know that without asking.
    if !PLAIN && s.coat > 0.0 {
        let coat = quick_facets(s.normal, h, n_l, s.n_v, min(s.coat_alpha + spread * 0.5, 1.0));
        light = light * (1.0 - s.coat_reflected) + s.coat * coat * s.coat_boost * (0.04 + 0.96 * grazing);
    }
    return light * n_l;
}
/// How a lamp's light gets to a place: the way to the lamp, the part of its candela that arrives as lux and the sine of half the
/// angle that it covers.
struct Arrival { way: vec3<f32>, part: f32, spread: f32 }
/// `arriving`, and what else is known of the way, with one root for all of it. It reads from the lamp only what it needs.
fn quick_arrival(i: u32, to_light: vec3<f32>) -> Arrival {
    let d2 = dot(to_light, to_light);
    let range = lights[i].range;
    let share = d2 / (range * range);
    if share >= 1.0 { return Arrival(vec3<f32>(0.0), 0.0, 0.0); }
    let over = inverseSqrt(max(d2, 1.0e-12));
    let way = to_light * over;
    let radius = lights[i].source_radius;
    let window = 1.0 - share * share;
    var part = window * window / max(d2, radius * radius);
    if lights[i].kind == 1u {
        let outer = lights[i].cos_outer;
        let cone = clamp((-dot(lights[i].direction, way) - outer) / max(lights[i].cos_inner - outer, 1.0e-4), 0.0, 1.0);
        part *= cone * cone;
    }
    return Arrival(way, part, min(radius * over, 1.0));
}

/// `answer` in the way that is switched on.
fn answer_now(s: Lit, l: vec3<f32>, spread: f32) -> vec3<f32> {
    if TRIAL_QUICK_LAMPS != 0u { return quick_answer(s, l, spread); }
    return answer(s, l, spread);
}
/// How much of the light from everywhere a rough surface returns after one bounce, EON's fit.
fn once_returned(cosine: f32, rough: f32) -> f32 {
    let c = 1.0 - cosine;
    let part = c * (0.0571085289 + c * (0.491881867 + c * (-0.332181442 + c * 0.0714429953)));
    return (1.0 + rough * part) / (1.0 + rough * 0.287793409);
}
/// What EON returns more than Lambert, which may be less than nothing. `alpha` stands for the roughness of the bumps that light
/// scatters between.
fn rough_diffuse(s: Lit, l: vec3<f32>) -> vec3<f32> {
    let n_l = dot(s.normal, l);
    if n_l <= 0.0 { return vec3<f32>(0.0); }
    let rough = sqrt(s.alpha);
    let turn = dot(l, s.to_eye) - n_l * s.n_v;
    let over = select(turn, turn / max(n_l, s.n_v), turn > 0.0);
    let one = (1.0 + rough * over) / (1.0 + rough * 0.287793409);
    let mean = (1.0 + rough * 0.072488212) / (1.0 + rough * 0.287793409);
    let many = s.diffuse * s.diffuse * mean / (1.0 - s.diffuse * (1.0 - mean));
    let left = (1.0 - once_returned(s.n_v, rough)) * (1.0 - once_returned(n_l, rough)) / max(1.0 - mean, 1.0e-5);
    return (s.diffuse * (one - 1.0) + many * left) * (n_l / PI);
}
const TRIAL_MATTE_LIGHT = 1u;
/// The same, or without what a surface mirrors if that is left out.
fn answer_to(s: Lit, l: vec3<f32>, spread: f32) -> vec3<f32> {
    if RESPONSES { return answer_own(s, l, spread); }
    if is_left_out(LEFT_GLOSS) || (TRIAL_MATTE_LIGHT != 0u && s.coat == 0.0 && all(s.boost == vec3<f32>(0.0))) {
        return s.diffuse / PI * clamp(dot(s.normal, l), 0.0, 1.0);
    }
    if TRIAL_ROUGH_DIFFUSE != 0u { return answer_now(s, l, spread) + rough_diffuse(s, l); }
    return answer_now(s, l, spread);
}
/// Both parts of a lamp's way in the way that is switched on.
fn arrival(i: u32, to_light: vec3<f32>) -> Arrival {
    if TRIAL_QUICK_LAMPS != 0u { return quick_arrival(i, to_light); }
    let part = arriving(lights[i], to_light);
    let distance = max(length(to_light), 1.0e-6);
    return Arrival(to_light / distance, part, min(lights[i].source_radius / distance, 1.0));
}

// A quarter of the transmitted sun goes into a forward lobe. Its
// cosine-weighted integral at normal incidence equals the diffuse one
// (2 * integral of 5 x^9 over 0..1). Overlapping leaves still need a
// clear path through the sun pages and clouds for either term.
fn leaf_sun(p: Point, behind: f32, to_sun: vec3<f32>) -> vec3<f32> {
    let diffuse = p.through / PI * behind;
    if TRIAL_LEAF_LIGHT == 0.0 || (view.flags & VIEW_LANDSCAPE_SKY) == 0u { return diffuse; }
    let cosine = clamp(dot(-p.to_eye, to_sun), 0.0, 1.0);
    let square = cosine * cosine;
    let fourth = square * square;
    return diffuse * (0.75 + 1.25 * fourth * fourth);
}

/// The part of a light that the gaps of a surface let in, for the cosine to the light and the occlusion.
fn micro_open(p: Point, l: vec3<f32>) -> f32 {
    let closed = 1.0 - clamp(dot(p.lit.normal, l) + 2.0 * p.occlusion * p.occlusion - 1.0, 0.0, 1.0);
    return 1.0 - TRIAL_MICRO_SHADOW * closed;
}

fn direct(p: Point, pixel: vec2<u32>, noise: vec2<f32>, seen: Seen) -> vec3<f32> {
    var sum = vec3<f32>(0.0);
    let to_sun = -environment.sun_direction;
    if any(sky_light.sun > vec3<f32>(0.0)) {
        let spread = sqrt(max(1.0 - environment.sun_cos_radius * environment.sun_cos_radius, 0.0));
        let shadows = (environment.flags & SUN_SHADOWS) != 0u && !is_left_out(LEFT_SUN_SHADOW);
        if TRIAL_SHARED_SUN != 0u || forest_sun() {
            // A facing surface reflects the sun. Only the opposite side of a
            // leaf transmits it. Their cloud and distant shadow are the same.
            let behind = -dot(p.lit.normal, to_sun);
            let through = behind > 0.0 && any(p.through > vec3<f32>(0.0));
            if behind < 0.0 || through {
                var open = 1.0;
                if shadows {
                    var pages = sun_open(seen);
                    if through && TRIAL_LEAF_BITS == 0u && !forest_sun() && seen.contact > 0.0 { pages = min(seen.contact, sun_behind(p, noise)); }
                    open = distant_sun(pages, p.position, view.camera_pos, p.crown, to_sun.y);
                }
                if open > 0.0 {
                    var response: vec3<f32>;
                    if through { response = leaf_sun(p, behind, to_sun); }
                    else { response = answer_to(p.lit, to_sun, spread); }
                    if TRIAL_MICRO_SHADOW > 0.0 && !through { response *= micro_open(p, to_sun); }
                    sum += response * sky_light.sun * open * cloud_light_at(pixel, p.position, to_sun);
                }
            }
        } else {
            var open = 1.0;
            if shadows { open = distant_sun(sun_open(seen), p.position, view.camera_pos, p.crown, to_sun.y); }
            if TRIAL_MICRO_SHADOW > 0.0 { open *= micro_open(p, to_sun); }
            if open > 0.0 {
                sum += answer_to(p.lit, to_sun, spread) * sky_light.sun * open * cloud_light_at(pixel, p.position, to_sun);
            }
            // The other side of a leaf has a shadow of its own.
            let behind = -dot(p.lit.normal, to_sun);
            if behind > 0.0 && any(p.through > vec3<f32>(0.0)) {
                var lit = 1.0;
                if (environment.flags & SUN_SHADOWS) != 0u && !is_left_out(LEFT_SUN_SHADOW) {
                    if TRIAL_LEAF_BITS != 0u { lit = open; }
                    else if seen.contact == 0.0 { lit = 0.0; }
                    else { lit = min(seen.contact, distant_sun(sun_behind(p, noise), p.position, view.camera_pos, p.crown, to_sun.y)); }
                }
                if lit > 0.0 { sum += leaf_sun(p, behind, to_sun) * sky_light.sun * lit * cloud_light_at(pixel, p.position, to_sun); }
            }
        }
    }
    if TRIAL_SKY_FILL != 0.0 && (view.flags & VIEW_CANOPY_LIGHT) != 0u {
        // Opaque bark carries the openness of its own crown. A coarse
        // sun page can miss part of that crown at the edge of a gap.
        // Keep the direct beam in proportion to the gap that is open.
        sum *= mix(0.43, 1.0, p.crown);
    }
    if TRIAL_WOOD_LIGHT != 0u && (view.flags & VIEW_LANDSCAPE_SKY) != 0u &&
        inputs.capture == 0u && any(p.through > vec3<f32>(0.0)) {
        // A thin leaf lit from behind has a narrow peak towards the sun.
        // Apply it only to the direct beam, before adding local lamps.
        let rim = smoothstep(0.54, 0.96, dot(-p.to_eye, to_sun));
        let near = 1.0 - smoothstep(16.0, 40.0, length(p.position));
        sum *= 1.0 + 0.70 * rim * near;
    }
    let words = (froxel.light_count + 31u) / 32u;
    if DAY_VIEW || words == 0u || is_left_out(LEFT_LAMPS) { return sum; }
    let first = (pixel.y / 8u * ((textureDimensions(shadow_bits).x + 7u) / 8u) + pixel.x / 8u) * words;
    for (var word = 0u; word < words; word++) {
        var bits = tile_lamps[first + word];
        while bits != 0u {
            let i = word * 32u + firstTrailingBit(bits);
            bits &= bits - 1u;
            let slot = lamp_slots[i];
            // A plain surface has no light from its other side, so in the shadow of a lamp there is nothing left to work out.
            if TRIAL_QUICK_LAMPS != 0u && PLAIN && (slot < LAMP_SUN || slot >= LAMP_MORE) && !is_left_out(LEFT_LAMP_SHADOWS) {
                if open_to(seen, slot) <= 0.0 { continue; }
            }
            let to_light = lights[i].position - p.position;
            if any(p.through > vec3<f32>(0.0)) && dot(p.lit.normal, to_light) < 0.0 {
                let part = arriving(lights[i], to_light);
                if part <= 0.0 { continue; }
                var lit = 1.0;
                if slot != LAMP_OPEN && !is_left_out(LEFT_LAMP_SHADOWS) {
                    if TRIAL_LEAF_LAMPS != 0u && slot != LAMP_ALONE { lit = open_to(seen, slot); } else { lit = lamp_behind(i, p, noise); }
                }
                let behind = -dot(p.lit.normal, normalize(to_light));
                sum += p.through / PI * behind * lights[i].color * part * lit;
                if is_left_out(LEFT_OTHER_LAMPS) { return sum; }
                continue;
            }
            var open = 1.0;
            if (slot < LAMP_SUN || slot >= LAMP_MORE) && !is_left_out(LEFT_LAMP_SHADOWS) { open = open_to(seen, slot); }
            if open <= 0.0 { continue; }
            let found = arrival(i, to_light);
            if found.part <= 0.0 { continue; }
            let light = answer_to(p.lit, found.way, found.spread) * lights[i].color * found.part;
            if !PLAIN && slot == LAMP_ALONE && !is_left_out(LEFT_LAMP_SHADOWS) && any(light > vec3<f32>(0.0)) {
                open = local_shadow(i, lights[i].position, lights[i].source_radius, p.position, p.lit.normal, noise);
            }
            open *= cone_open(found.way);
            if TRIAL_MICRO_SHADOW > 0.0 { open *= micro_open(p, found.way); }
            sum += light * open;
            if is_left_out(LEFT_OTHER_LAMPS) { return sum; }
        }
    }
    return sum;
}

/// What a surface mirrors of light from everywhere.
fn mirrors(p: Point) -> vec3<f32> { return p.lit.reflected * (1.0 - p.lit.coat_reflected) + p.lit.coat_reflected; }

/// Between these the ends of what a surface mirrors begin to blur.
const DULL_FROM = 0.15;
const DULL_TO = 0.25;
/// What a surface mirrors of its surroundings. A ray finds something or not, and the bumps of wood or plaster tear the line between the
/// two into teeth of some pixels. A surface as rough as that has no such sharp line, so it takes the mean of the 4 x 4 pixels around
/// that lie on it. A bilinear read between four pixels is the mean of them.
fn reflected_at(place: vec2<f32>, roughness: f32, whole: vec4<f32>) -> vec4<f32> {
    let own = textureSampleLevel(reflection_map, linear, place, 0.0);
    let many = dot(whole, vec4<f32>(1.0));
    if roughness <= DULL_FROM || many == 0.0 || textureDimensions(reflection_map).x <= 1u { return own; }
    let one = view.viewport.zw;
    var sum = vec4<f32>(0.0);
    if whole.x != 0.0 { sum += textureSampleLevel(reflection_map, linear, place + vec2<f32>(-0.5, -0.5) * one, 0.0); }
    if whole.y != 0.0 { sum += textureSampleLevel(reflection_map, linear, place + vec2<f32>(1.5, -0.5) * one, 0.0); }
    if whole.z != 0.0 { sum += textureSampleLevel(reflection_map, linear, place + vec2<f32>(-0.5, 1.5) * one, 0.0); }
    if whole.w != 0.0 { sum += textureSampleLevel(reflection_map, linear, place + vec2<f32>(1.5, 1.5) * one, 0.0); }
    return mix(own, sum / many, smoothstep(DULL_FROM, DULL_TO, roughness));
}

// Estimate the light reflected by nearby surfaces above and below a patch of bark.
// Weight samples by separation in camera space. Never borrow colour from the sky or a distant ridge.
fn nearby_light(pixel: vec2<i32>, centre: f32) -> vec4<f32> {
    if any(pixel < vec2<i32>(0)) || any(pixel >= vec2<i32>(view.viewport.xy)) { return vec4<f32>(0.0); }
    let z = textureLoad(depth, pixel, 0);
    let metres = abs(view.near / max(z, 1.0e-8) - centre);
    let weight = 1.0 - smoothstep(1.0, 5.0, metres);
    let roots = textureLoad(gb_color, pixel, 0).rgb;
    let mask = (textureLoad(shadow_bits, pixel, 0).x >> LAMP_SUN) & 15u;
    return vec4<f32>(roots * roots * weight, weight * 0.25 * f32(countOneBits(mask)));
}

// Low leaves filter the blue of the sky. The diffuse part of the sunlight
// they send down is green. The G-buffer already holds how much sky is open.
fn through_crown(sky: vec3<f32>, crossed: f32) -> vec3<f32> {
    let sun = sky_light.sun * max(-environment.sun_direction.y, 0.0);
    let leaf = vec3<f32>(1.05, 1.15, 0.59);
    return mix(sky, sky * leaf, min(3.0 * crossed, 1.0)) + sun * leaf * (0.55 * crossed);
}

fn under_crown(p: Point, place: vec2<f32>, sky: vec3<f32>) -> vec3<f32> {
    let pixel = vec2<i32>(place * view.viewport.xy);
    let metres = view.near / max(textureLoad(depth, pixel, 0), 1.0e-8);
    let reach = min(48.0, 0.7 * view.viewport.y / max(metres, 1.0));
    let step_px = vec2<i32>(vec2<f32>(0.45, 1.0) * reach);
    let upper = nearby_light(pixel - step_px, metres);
    let lower = nearby_light(pixel + step_px, metres);
    // Tint only the light that crossed a leaf. The rest came through gaps.
    // As in shade.wgsl, T is 0.053 and open = exp(-layers * (1 - T)).
    let crossed = 1.0 - pow(max(p.occlusion, 1.0e-4), LEAF_TRANSMISSION / (1.0 - LEAF_TRANSMISSION));
    let leaf = upper.rgb;
    let colour = leaf / max(dot(leaf, LUMA), 1.0e-4);
    let green = smoothstep(0.0, 0.04, leaf.g - max(leaf.r, leaf.b));
    let tint = mix(vec3<f32>(1.0), min(colour, vec3<f32>(2.0)), green);
    let sun = sky_light.sun * max(-environment.sun_direction.y, 0.0);
    let through = through_crown(sky, crossed) * mix(vec3<f32>(1.0), tint, crossed);
    // The ground fills more of the lower hemisphere as the normal tilts downwards.
    let above = 0.5 + 0.5 * p.lit.normal.y;
    let bounce = mix(lower.rgb * lower.a, upper.rgb * upper.a, above);
    return through + sun * bounce * (1.0 - p.crown);
}

/// The light from everywhere else. A map with one texel is one that nobody has filled, and then the sky stands in.
fn ambient(p: Point, place: vec2<f32>, whole: vec4<f32>, stand: f32) -> vec3<f32> {
    let matte = TRIAL_MATTE_LIGHT != 0u && p.lit.coat == 0.0 && all(p.lit.reflected == vec3<f32>(0.0));
    let n = p.lit.normal;
    // GTAO gives how much is closed, and the way that is most open.
    var closed = vec4<f32>(0.0);
    if !is_left_out(LEFT_OCCLUSION) { closed = textureSampleLevel(occlusion_map, linear, place, 0.0); }
    // It takes the gaps between strands for deep holes. What the hair itself keeps away is in `occlusion`.
    if HAIR { closed.a *= HAIR_GTAO; }
    let bent = select(normalize(n + closed.xyz), n, closed.a == 0.0);
    let outdoors = TRIAL_SKY_FILL != 0.0 && (view.flags & VIEW_LANDSCAPE_SKY) != 0u;
    var diffuse_open = p.occlusion;
    if outdoors && (view.flags & VIEW_CANOPY_LIGHT) != 0u {
        // A ray blocked by foliage can reach another bright surface. Its
        // diffuse return travels through the stand only once. Keep the
        // near contact term and the specular visibility independent.
        let shelter = max(stand, 1.0 - p.crown);
        let in_wood = TRIAL_WOOD_LIGHT != 0u && inputs.capture == 0u &&
            (inputs.gi < GI_PROBES || textureDimensions(indirect_map).x == 1u);
        // The soil already receives transmitted daylight in through_crown.
        let bounce = select(0.44, 0.36, stand > 0.0);
        let bounced = select(0.28, bounce, in_wood) * (sqrt(p.occlusion) - p.occlusion);
        diffuse_open += bounced * shelter;
        if TRIAL_LITTER_LIGHT != 0u && stand > 0.0 {
            // Direct sun already has its own visibility. At the root of a
            // trunk the blocked side also loses most of the sky return.
            let foot = smoothstep(0.16, 0.72, stand) * (1.0 - smoothstep(32.0, 50.0, length(p.position)));
            let side = 1.0 - min(1.0, closed.a);
            diffuse_open *= mix(1.0, side * side, foot);
        }
    }
    let open = p.occlusion * (1.0 - closed.a);
    var arriving = environment.ambient * PI;
    var behind = arriving;
    var mirrored = environment.ambient;
    var coat_mirrored = environment.ambient;
    if inputs.gi != GI_OFF {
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
        } else {
            arriving = sky_irradiance(sky_light, bent);
            if (view.flags & VIEW_CANOPY_LIGHT) != 0u && inputs.capture == 0u {
                if stand > 0.0 {
                    let crossed = 1.0 - exp(-CLOSED_LAYERS * LEAF_TRANSMISSION * stand);
                    let lit = through_crown(arriving, crossed);
                    if TRIAL_LITTER_LIGHT != 0u {
                        // Part of the green return comes from sun-facing
                        // leaves. Project that part along the incoming beam
                        // instead of treating every fold as horizontal.
                        let sun = -environment.sun_direction;
                        let side = dot(bent, sun) - sun.y;
                        let correction = 0.55 * crossed * 0.74 * side;
                        arriving = max(vec3<f32>(0.0), lit + sky_light.sun * vec3<f32>(1.05, 1.15, 0.59) * correction);
                    } else { arriving = lit; }
                } else if p.crown < 1.0 && (environment.flags & SUN_SHADOWS) != 0u && !is_left_out(LEFT_SUN_SHADOW) {
                    let near = 1.0 - smoothstep(32.0, 64.0, length(p.position));
                    if near > 0.0 { arriving = mix(arriving, under_crown(p, place, arriving), near); }
                }
            }
            if any(p.through > vec3<f32>(0.0)) { behind = sky_irradiance(sky_light, -bent); }
        }
        if !matte {
            var way = reflect(-p.to_eye, n);
            if RESPONSES && own.stretch > 0.0 {
                // The normals of a grain lie across it, so what it mirrors is a mean of those.
                let turned = cross(cross(own.along, p.to_eye), own.along);
                way = reflect(-p.to_eye, normalize(mix(n, turned, own.stretch * clamp(4.0 * p.roughness, 0.0, 1.0) * 0.5)));
            }
            // A rough lobe leans towards the normal.
            let leaning = normalize(mix(way, n, p.roughness * p.roughness * 0.5));
            mirrored = textureSampleLevel(sky_map, linear, sky_map_place(leaning), sky_map_level(sky_map, p.roughness)).rgb;
            if p.lit.coat > 0.0 {
                coat_mirrored = textureSampleLevel(sky_map, linear, sky_map_place(way), sky_map_level(sky_map, p.coat_roughness)).rgb;
            }
            // Where there is no sky a smooth surface mirrors the light of its surroundings, as far as the probes know it.
            let around = arriving / PI * (1.0 - sky_share);
            mirrored = mirrored * sky_share + around + unknown;
            if HAIR {
                // A strand mirrors a ring of directions around it. The one that faces the eye the most says how bright the band across the
                // hair is there, and all of them together have next to no color.
                let across = normalize(p.to_eye - dot(p.to_eye, p.tangent) * p.tangent + 0.5 * n);
                let band = textureSampleLevel(sky_map, linear, sky_map_place(reflect(-p.to_eye, across)), sky_map_level(sky_map, 0.45)).rgb * sky_share + around + unknown;
                let light = 0.5 * (band + arriving / PI + unknown);
                mirrored = mix(vec3<f32>(dot(light, LUMA)), light, 0.4);
            }
            coat_mirrored = coat_mirrored * sky_share + around + unknown;
        }
        // The probe gain controls the returned light. An unobstructed
        // sky already carries incident irradiance in lux.
        let gain = environment.gi_intensity * select(1.0, 1.25, outdoors && inputs.gi < GI_PROBES);
        arriving = arriving * gain + unknown * PI;
        behind = behind * gain + unknown * PI;
    }
    let diffuse = (p.lit.diffuse * arriving + p.through * behind) / PI;
    if matte { return diffuse * (diffuse_open * (1.0 - closed.a)); }
    // Reflections are dimmed where the surface sees little of what is around it (Lagarde and de Rousiers 2014).
    let clear = clamp(pow(p.lit.n_v + open, exp2(-16.0 * p.roughness - 1.0)) - 1.0 + open, 0.0, 1.0);
    let known = reflected_at(place, p.roughness, whole);
    mirrored = mirrored * clear * (1.0 - known.a) + known.rgb;
    coat_mirrored = coat_mirrored * clear * (1.0 - known.a) + known.rgb;
    let base = diffuse * (diffuse_open * (1.0 - closed.a)) + p.lit.reflected * mirrored;
    let coated = base * (1.0 - p.lit.coat_reflected) + p.lit.coat_reflected * coat_mirrored;
    if RESPONSES && own.fuzz_share > 0.0 {
        let around = arriving / PI * (diffuse_open * (1.0 - closed.a));
        return coated * (1.0 - own.fuzz_share) + own.fuzz * own.fuzz_share * around;
    }
    return coated;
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

/// Whether the shader with `PLAIN` lights a pixel.
fn is_plain(pixel: vec2<u32>) -> bool {
    let params = textureLoad(gb_params, pixel, 0);
    let kind = u32(params.a * 255.0 + 0.5) & 15u;
    return params.z == 0.0 && kind != CLASS_FOLIAGE && kind != CLASS_HAIR && !has_own_light(kind)
        && (textureLoad(shadow_bits, pixel, 0).y & TILE_HAS_ALONE) == 0u;
}

/// Metres in depth within which strands share the bits of their shadows, and how much of GTAO counts for them.
const HAIR_DEEP = 0.04;
const HAIR_GTAO = 0.35;
/// How far the scales of a strand lean its highlight to the root, in radians, and by how much that differs between strands.
const HAIR_SHIFT = 0.035;
const HAIR_UNEVEN = 0.16;
/// Up to this height of a pixel, in meters, the strands in it are told apart.
const HAIR_ALONE = 0.0006;
/// How much of what is around it a head of hair mirrors, of what a smooth surface would.
const HAIR_MIRRORS = 0.45;
/// The same for black hair, which has nothing else in the shade. Without a sheen of the sky it would be a hole.
const HAIR_MIRRORS_BLACK = 1.0;
/// The parts of the light: from the surface, through the strand, back out of it, and what many strands scatter together.
const HAIR_LOBES = vec4<f32>(1.05, 0.6, 1.0, 1.0);

fn hair_lobe(width: f32, angle: f32) -> f32 { return exp(-0.5 * angle * angle / (width * width)) / (2.5066283 * width); }
fn hair_fresnel(cosine: f32) -> f32 {
    // Hair has a refractive index of 1.55.
    let away = 1.0 - clamp(cosine, 0.0, 1.0);
    let square = away * away;
    return 0.0465 + 0.9535 * square * square * away;
}
struct HairPoint { tangent: vec3<f32>, normal: vec3<f32>, to_eye: vec3<f32>, color: vec3<f32>, roughness: f32, uneven: f32, glint: f32, tint: vec3<f32>, layers: vec3<f32> }

/// What a strand lets through, for hair that has this color as a whole. The light has gone through many strands before it comes back
/// out, so one alone is much lighter than all of them.
fn hair_strand(color: vec3<f32>) -> vec3<f32> { return sqrt(color); }
/// The broader, less saturated color from light scattered by many strands.
fn hair_many(color: vec3<f32>) -> vec3<f32> {
    let peak = max(color.r, max(color.g, color.b));
    let diffuse = max(peak - 0.006 - 0.07 * pow(peak, 0.6), 0.3 * peak);
    let tinted = color * (1.1 * diffuse / max(peak, 1.0e-4));
    // Take the reflected share from the whole color. Repeated scattering also softens its saturation.
    return mix(tinted, vec3<f32>(dot(tinted, LUMA)), 0.18);
}
/// How many layers of strands the light feels in each color channel. Transmission uses those channels separately, while surface
/// reflection and scattering among many strands use one brightness.
fn hair_layers(color: vec3<f32>) -> vec3<f32> { return clamp(log(hair_strand(color) * 0.92) * -0.6, vec3<f32>(0.1), vec3<f32>(1.25)); }
/// How much a strand mirrors beside the next one. Without a difference a highlight on dark hair is a gray sheet.
fn hair_glint(uneven: f32) -> f32 { let n = fract(uneven * 6.4 + 0.31); return 0.25 + 2.25 * n * n; }

/// The light that a strand sends to the eye for each lux from `l`. The three lobes are those of Karis, "Physically Based Hair Shading
/// in Unreal", SIGGRAPH 2016 course notes, after Marschner et al. 2003 and d'Eon et al. 2011. `inside` is the part of the light that
/// arrives here in dark brown hair. More of it comes through lighter strands, and it takes on more of their color the deeper that is.
fn hair_answer(h: HairPoint, l: vec3<f32>, spread: f32, inside: f32) -> vec3<f32> {
    let sin_l = clamp(dot(h.tangent, l), -1.0, 1.0);
    let sin_v = clamp(dot(h.tangent, h.to_eye), -1.0, 1.0);
    let cos_d = max(cos(0.5 * abs(asin(sin_v) - asin(sin_l))), 0.05);
    let flat_l = l - sin_l * h.tangent;
    let flat_v = h.to_eye - sin_v * h.tangent;
    let cos_phi = dot(flat_l, flat_v) * inverseSqrt(dot(flat_l, flat_l) * dot(flat_v, flat_v) + 1.0e-4);
    let half_phi = sqrt(clamp(0.5 + 0.5 * cos_phi, 0.0, 1.0));
    let wide = h.roughness * h.roughness + 0.5 * spread;
    let shift = HAIR_SHIFT + HAIR_UNEVEN * (h.uneven - 0.5);
    let sum = sin_l + sin_v;

    // Off the surface.
    let first = hair_lobe(wide, sum + 2.0 * shift) * 0.25 * half_phi * hair_fresnel(sqrt(clamp(0.5 + 0.5 * dot(l, h.to_eye), 0.0, 1.0)));
    // Through the strand, and mostly through a second one behind it.
    let bends = 1.0 / (1.19 / cos_d + 0.36 * cos_d);
    let across = half_phi * (1.0 + bends * (0.6 - 0.8 * cos_phi));
    let enters = 1.0 - hair_fresnel(cos_d * sqrt(clamp(1.0 - across * across, 0.0, 1.0)));
    let long = 0.5 * sqrt(max(1.0 - across * across * bends * bends, 0.0)) / cos_d;
    let second = hair_lobe(0.5 * wide, sum - shift) * exp(-3.65 * cos_phi - 3.98) * enters * enters * pow(h.tint, vec3<f32>(2.0 * long));
    // Back from its far side.
    let turned = hair_fresnel(0.5 * cos_d);
    let third = hair_lobe(2.0 * wide, sum - 4.0 * shift) * exp(17.0 * cos_phi - 16.78) * (1.0 - turned) * (1.0 - turned) * turned
        * pow(h.tint, vec3<f32>(2.0 / cos_d));

    // Against the light the strands in front of the eye shade each other, except at the edge of the head.
    let edge = 1.0 - clamp(dot(h.normal, h.to_eye), 0.0, 1.0);
    let behind = mix(1.0, edge * edge * edge, clamp(-1.5 * dot(l, h.to_eye), 0.0, 1.0));

    // Where the head turns away from the light the shadow ends in steps, so the lobes fade out before.
    let facing = smoothstep(0.0, 0.35, dot(h.normal, l));

    let wrapped = clamp((dot(h.normal, l) + 0.4) / 1.4, 0.0, 1.0);
    let many = hair_many(h.color) * wrapped * wrapped / PI;
    let filtered = pow(vec3<f32>(max(inside, 1.0e-3)), h.layers);
    let open = dot(filtered, LUMA);
    // Soften the neutral cuticle reflection. The other lobes take on the color of the fibers they pass through.
    let surface = (HAIR_LOBES.x * h.glint * first * behind * facing + HAIR_LOBES.w * many) * open;
    let through = (HAIR_LOBES.y * second * behind + HAIR_LOBES.z * third) * facing * filtered;
    return surface + through;
}

fn lit_hair(pixel: vec2<u32>, place: vec2<f32>) -> vec4<f32> {
    let params = textureLoad(gb_params, pixel, 0);
    let packed = u32(params.a * 255.0 + 0.5);
    if (packed & 15u) != CLASS_HAIR { discard; }
    let z = textureLoad(depth, pixel, 0);
    let at = view.inv_view_proj * vec4<f32>(place * vec2<f32>(2.0, -2.0) + vec2<f32>(-1.0, 1.0), z, 1.0);
    let roots = textureLoad(gb_color, pixel, 0);
    let folded = vec2<f32>(roots.a, params.z) * 2.0 - 1.0;
    var tangent = vec3<f32>(folded, 1.0 - abs(folded.x) - abs(folded.y));
    tangent -= vec3<f32>(select(vec2<f32>(-1.0), vec2<f32>(1.0), tangent.xy >= vec2<f32>(0.0)) * max(-tangent.z, 0.0), 0.0);

    var p: Point;
    p.position = at.xyz / at.w;
    let along = vec3<f32>(view.view_proj[0].z, view.view_proj[1].z, view.view_proj[2].z);
    p.to_eye = normalize(select(-p.position, along, (view.flags & VIEW_ORTHO) != 0u));
    p.roughness = max(params.x, 0.5);
    // Light from all around also comes through the strands above.
    p.occlusion = sqrt(params.y);
    p.crown = 1.0;
    let color = max(roots.rgb * roots.rgb, vec3<f32>(1.0e-4));
    // A pixel from further away has many strands, and one of them says nothing about the others. It would sparkle in motion.
    let beside = view.inv_view_proj * vec4<f32>((place + vec2<f32>(0.0, view.viewport.w)) * vec2<f32>(2.0, -2.0) + vec2<f32>(-1.0, 1.0), z, 1.0);
    let alone = clamp(HAIR_ALONE / max(distance(beside.xyz / beside.w, p.position), 1.0e-6), 0.0, 1.0);
    let own = f32(packed >> 4u) / 15.0;
    let h = HairPoint(normalize(tangent), lighting_normal(pixel), p.to_eye, color, params.x, mix(0.5, own, alone), mix(1.0, hair_glint(own), alone), hair_strand(color), hair_layers(color));
    let n_v = clamp(dot(h.normal, p.to_eye), 0.25, 1.0);
    let table = textureSampleLevel(brdf_table, linear, table_place(n_v, p.roughness), 0.0).xy;
    p.lit = lit_of(h.normal, p.to_eye, h.color, 0.0, p.roughness, 0.0, 0.0, table, vec2<f32>(1.0, 0.0));
    let lightest = max(color.r, max(color.g, color.b));
    p.lit.reflected *= mix(HAIR_MIRRORS_BLACK, HAIR_MIRRORS, smoothstep(0.008, 0.03, lightest)) * h.glint;
    p.tangent = h.tangent;
    // From all around, too, more light comes out of the depth of lighter hair.
    p.lit.diffuse = max(h.color - p.lit.reflected, 0.3 * h.color) * pow(vec3<f32>(max(p.occlusion, 0.02)), h.layers - 1.0);

    var seen = seen_around(pixel, z, 0.0);
    seen.contact = contact_at(pixel);
    var light = vec3<f32>(0.0);
    if !is_left_out(LEFT_AMBIENT) { light = ambient(p, place, vec4<f32>(0.0), 0.0); }
    // The shadow maps know only the outside of the hair. Further in less light arrives.
    let inside = smoothstep(0.0, 0.45, params.y);
    let to_sun = -environment.sun_direction;
    if any(sky_light.sun > vec3<f32>(0.0)) {
        var open = 1.0;
        if (environment.flags & SUN_SHADOWS) != 0u && !is_left_out(LEFT_SUN_SHADOW) {
            open = distant_sun(sun_open(seen), p.position, view.camera_pos, p.crown, to_sun.y);
        }
        if open > 0.0 {
            let spread = sqrt(max(1.0 - environment.sun_cos_radius * environment.sun_cos_radius, 0.0));
            // The cards that throw the shadow lie in many layers, and light that comes in low is lost between them. The strands on
            // top get all of it.
            open = smoothstep(0.0, mix(0.3, 0.6, clamp(-1.5 * dot(to_sun, h.to_eye), 0.0, 1.0)), open);
            light += hair_answer(h, to_sun, spread, inside) * sky_light.sun * open * cloud_light_at(pixel, p.position, to_sun);
        }
    }
    let words = (froxel.light_count + 31u) / 32u;
    if words == 0u || is_left_out(LEFT_LAMPS) { return vec4<f32>(min(light, vec3<f32>(BRIGHTEST)), 1.0); }
    let first = (pixel.y / 8u * ((textureDimensions(shadow_bits).x + 7u) / 8u) + pixel.x / 8u) * words;
    for (var word = 0u; word < words; word++) {
        var bits = tile_lamps[first + word];
        while bits != 0u {
            let i = word * 32u + firstTrailingBit(bits);
            bits &= bits - 1u;
            let found = arrival(i, lights[i].position - p.position);
            if found.part <= 0.0 { continue; }
            let slot = lamp_slots[i];
            var open = 1.0;
            if !is_left_out(LEFT_LAMP_SHADOWS) {
                if slot < LAMP_SUN || slot >= LAMP_MORE { open = open_to(seen, slot); }
                else if slot == LAMP_ALONE {
                    let normal = select(h.normal, -h.normal, dot(h.normal, found.way) < 0.0);
                    open = local_shadow(i, lights[i].position, lights[i].source_radius, p.position, normal, shadow_noise(pixel, 0u));
                }
            }
            if open <= 0.0 { continue; }
            light += hair_answer(h, found.way, found.spread, inside) * lights[i].color * found.part * open;
        }
    }
    return vec4<f32>(min(light, vec3<f32>(BRIGHTEST)), 1.0);
}

/// Alpha is the part of the light in the HDR image that stays.
@fragment
fn fs_lighting(@builtin(position) at: vec4<f32>) -> @location(0) vec4<f32> {
    let pixel = vec2<u32>(at.xy);
    if HAIR { return lit_hair(pixel, at.xy * view.viewport.zw); }
    if RESPONSES { if !has_own_light(u32(textureLoad(gb_params, pixel, 0).a * 255.0 + 0.5) & 15u) { discard; } }
    else if !DAY_VIEW && TRIAL_DISCARD_OTHERS != 0u && inputs.split != 0u && is_plain(pixel) != PLAIN { discard; }
    if is_left_out(LEFT_ALL) || (!DAY_VIEW && !RESPONSES && inputs.split != 0u && is_plain(pixel) != PLAIN) { return vec4<f32>(0.0, 0.0, 0.0, 1.0); }
    if TRIAL_LIGHT_FLOOR != 0u {
        // Read the same three attachments without the BRDF, probes,
        // sky or neighbourhood filtering. The mask holds a single tap.
        let kind = u32(textureLoad(gb_params, pixel, 0).a * 255.0 + 0.5) & 15u;
        if kind == CLASS_UNLIT { return vec4<f32>(0.0, 0.0, 0.0, 1.0); }
        let cosine = max(0.0, dot(lighting_normal(pixel), -environment.sun_direction));
        let open = f32((textureLoad(shadow_bits, pixel, 0).x >> LAMP_SUN) & 1u);
        let root = textureLoad(gb_color, pixel, 0).rgb;
        return vec4<f32>(root * root * sky_light.sun * (cosine * open / PI), 1.0);
    }
    if !PLAIN {
        let kind = u32(textureLoad(gb_params, pixel, 0).a * 255.0 + 0.5) & 15u;
        if kind == CLASS_HAIR || (!RESPONSES && inputs.own_light != 0u && has_own_light(kind)) { return vec4<f32>(0.0, 0.0, 0.0, 1.0); }
    }
    if TRIAL_LIGHT_TURNS != 0u && (textureLoad(shadow_bits, pixel, 0).y & TILE_IS_OLD) != 0u {
        let came = at.xy - unpack2x16float(textureLoad(motion, pixel, 0).x) * view.viewport.xy;
        // What glows by itself is in there too.
        return vec4<f32>(textureLoad(lit_before, vec2<u32>(came), 0).rgb, 0.0);
    }
    var grass = 0.0;
    let p = point_at(pixel, &grass);
    var kept = 1.0;
    if !DAY_VIEW && !PLAIN && inputs.capture == 2u && is_shade_of_lamp(p.position) { kept = 0.0; }
    if p.unlit { return vec4<f32>(0.0, 0.0, 0.0, kept); }
    // Only generated ground stores stand density in place of clearcoat roughness.
    let packed = u32(textureLoad(gb_params, pixel, 0).a * 255.0 + 0.5);
    let kind = packed & 15u;
    let stand = select(0.0, p.coat_roughness, (kind & 7u) == 6u && (view.flags & VIEW_CANOPY_LIGHT) != 0u);
    var seen: Seen;
    if is_left_out(LEFT_NEIGHBOURS) {
        // What the pixel says of itself.
        let bits = textureLoad(shadow_bits, pixel, 0);
        seen = Seen(Count(vec4<u32>(bits.x, 0u, 0u, 0u), 0u), Count(vec4<u32>(bits.y, 0u, 0u, 0u), 0u), 1.0, vec4<f32>(0.0), vec2<f32>(0.0), 1.0);
    } else {
        seen = seen_around(pixel, textureLoad(depth, pixel, 0), stand * (1.0 - smoothstep(16.0, 32.0, length(p.position))));
    }
    seen.contact = contact_at(pixel);
    var around = vec3<f32>(0.0);
    if !is_left_out(LEFT_AMBIENT) {
        around = ambient(p, at.xy * view.viewport.zw, seen.whole, stand);
        // The visibility stored by streamed grass, trees and ground already
        // includes the stand. The residual sky and its diffuse return also
        // fade in a closed stand. Leave the sun and actual probes alone.
        if TRIAL_SHELTERED_SKY != 0.0 && (view.flags & VIEW_CANOPY_LIGHT) != 0u && inputs.capture == 0u &&
            (inputs.gi < GI_PROBES || textureDimensions(indirect_map).x == 1u) &&
            (stand > 0.0 || p.crown < 1.0 || kind == CLASS_FOLIAGE) {
            let near = 1.0 - smoothstep(40.0, 96.0, length(p.position));
            // A trunk sees the openings to the side and the ground below.
            // Use the sky visibility of the surface, including its own crown.
            let upright = 1.0 - abs(p.lit.normal.y);
            let side = select(0.0, upright * sqrt(sqrt(p.occlusion)), kind == 0u);
            let canopy = near * (1.0 - smoothstep(0.0, 0.30, p.occlusion)) * (1.0 - side);
            // Stand visibility has already attenuated the irradiance.
            // Retain diffuse return from the ground and adjacent crowns.
            let wooded = TRIAL_WOOD_LIGHT != 0u && (view.flags & VIEW_LANDSCAPE_SKY) != 0u;
            let lost = select(2.0 / 3.0, select(0.36, 0.48, stand > 0.0), wooded);
            around = mix(around, vec3<f32>(dot(around, LUMA)), 0.13 * canopy) * (1.0 - lost * canopy);
        }
    }
    if TRIAL_CONE_SHADOW > 0.0 {
        let closed = textureSampleLevel(occlusion_map, linear, at.xy * view.viewport.zw, 0.0);
        // The part of a hemisphere that a cone leaves open, weighted by the cosine, is the square of the sine of its angle.
        if closed.a > 0.0 { cone = vec4<f32>(normalize(p.lit.normal + closed.xyz), sqrt(min(closed.a, 1.0))); }
    }
    var light = direct(p, pixel, shadow_noise(pixel, 0u), seen) + around;
    // A distant clump includes leaves lit from behind even if its mean
    // normal faces away. Thin upper branches let more of that light through.
    let crown = kind == 0u && (packed & 128u) != 0u;
    let wood = TRIAL_WOOD_LIGHT != 0u;
    if (wood || TRIAL_BRANCH_LIGHT != 0.0) && (view.flags & VIEW_LANDSCAPE_SKY) != 0u &&
        (crown || kind == CLASS_FOLIAGE || grass > 0.0) && inputs.capture == 0u {
        let sun = -environment.sun_direction;
        // Fade into the forward lobe only as the view turns toward the
        // sun. A side-lit view keeps its ordinary diffuse response.
        let axis = vec2<f32>(view.view_proj[0].w, view.view_proj[2].w);
        let facing = smoothstep(0.0, 0.48, dot(axis, sun.xz));
        let forward = facing * smoothstep(0.08, 0.60, dot(-p.to_eye.xz, sun.xz));
        let daylight = smoothstep(0.0, 0.20, sun.y);
        let thin = smoothstep(0.10, 0.78, select(p.occlusion, p.crown, crown));
        let upper = smoothstep(-0.46, 0.32, p.lit.normal.y);
        // Near, individually resolved leaves transmit the direct beam
        // in leaf_sun. A crown normal represents several layers even close up.
        let distance_weight = smoothstep(16.0, 40.0, length(p.position));
        let old_share = forward * daylight * distance_weight * upper * thin;
        var share = old_share;
        if wood {
            // Resolved leaves keep their direct light. Shaded ones get a
            // small return from the illuminated back of the leaf cluster.
            // The crown surface stores the openness of the whole clump,
            // so even a closed texel may contain sunlit outer leaf tips.
            let layers = select(p.occlusion, p.crown, crown);
            let shell = mix(0.16, 1.0, sqrt(layers)) * mix(0.38, 1.0, upper);
            let reach = select(distance_weight, 0.35 + 0.65 * distance_weight, crown);
            share = max(old_share, forward * daylight * reach * shell);
        }
        if grass > 0.0 { share *= grass; }
        if share > 0.0 {
            // The diffuse field supplies the scattered part even beside a
            // shadow. Only the unblocked solar beam can light a bright rim.
            var open = 1.0;
            if (environment.flags & SUN_SHADOWS) != 0u && !is_left_out(LEFT_SUN_SHADOW) {
                open = distant_sun(sun_open(seen), p.position, view.camera_pos, p.crown, sun.y);
            }
            let sunlight = sky_light.sun * cloud_light_at(pixel, p.position, sun);
            let beam = sunlight * open;
            let leaf = min(0.42 * p.lit.diffuse, vec3<f32>(0.095));
            var scatter = 0.96 * around + beam * leaf / PI;
            if wood {
                // The canopy and distant bricks stand for multiple layers.
                // Scattered light can reach them from the lit side even
                // where the visible side lies in the crown's shadow.
                let diffuse = sunlight * max(sun.y, 0.0);
                scatter += diffuse * leaf * (0.32 / PI) * distance_weight;
            }
            light += share * vec3<f32>(1.24, 1.05, 0.58) * scatter;
        }
    }
    return vec4<f32>(min(light, vec3<f32>(BRIGHTEST)), kept);
}
