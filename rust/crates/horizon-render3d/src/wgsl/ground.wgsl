// ground.wgsl: up to four layers of ground on one mesh. Where two of them meet the higher one wins, so that sand and
// grass fill the joints between stones first. Goes after drift.wgsl and shade.wgsl, in a module of its own.
//
// Its GpuMaterial says something else than the others do:
//   base_color_map                    the mask: red, green and blue for layers 1 to 3, and what they leave for layer 0.
//                                     With MATERIAL_VERTEX_MASK in `flags` the colours of the vertices are it
//   uv_scale                          1 / metres that the mask covers along x and z of the instance
//   clearcoat, clearcoat_roughness    the middle of the mask, in metres from the instance along its x and z
//   metallic                          how hard the edges are, from 0 to 1
//   reserved                          the numbers of the layers in `materials`, and -1 for one that isn't there
// A layer is a material as others are, with 1 / metres of a repeat in `uv_scale`, its height in the alpha of the
// ORM map, and in `reserved.x` how much that counts. `reserved.y` says where the map keeps what `widened` takes for its
// bumps: 1 for alpha, if the layer has no heights, 2 for green, which then has no roughness, and 0 if there is nothing to add.
// `reserved.z` is how much its colour changes over many metres, and `reserved.w` is 1 if its pictures are moved about
// and 2 if each of them holds 2 x 2 images.
// `clearcoat` and `clearcoat_roughness` are how much the normal of the ground points up where the layer begins to lie on steep
// ground of the base by itself, and where it lies whole. Both are 0 if it asks for no slope. `emissive` has the two heights of the
// world between which it lies by itself, and how many metres to both sides of them it runs out, 0 if it asks for no height.
const GROUND = 6u;
/// Beside it in the G-buffer where a meadow covers the ground, `PIXEL_MEADOW` in horizon-nanite.
const MEADOW = 8u;
// A shade invocation resolves one pixel. Count candidate and winning
// layers, then their axes and colour projections including patch blends.
var<private> layer_counts: vec4<u32>;
const MATERIAL_VERTEX_MASK = 8u;
/// A layer with less of the mask than this isn't there.
const TRACE = 0.004;
const TRIAL_DISTANT_GRASS = 1u;
const TRIAL_LAYER_READS = 1u;
const TRIAL_ROCK_LEDGES = 0u;
const TRIAL_LITTER_MAPS = 1u;
const TRIAL_ROCK_DETAIL = 0u;
const TRIAL_SHORE_MIX = 1u;
const TRIAL_MEADOW_COVER = 1u;
const TRIAL_LITTER_LIGHT = 0u;
const TRIAL_TURF_LAYER = 1u;
const TRIAL_LAYER_BOUNDS = 1u;
const TRIAL_FAR_LAYERS = 1u;
const TRIAL_TUFT_WINDOWS = 1u;
/// A layer without an ORM map: no occlusion, nothing but its own roughness, no metal, and as high as the middle.
const PLAIN = vec4<f32>(1.0, 1.0, 0.0, 0.5);

/// Metres from the middle of the mask, for a direction or a place relative to the instance.
fn on_mask(way: vec2<f32>, along: vec2<f32>) -> vec2<f32> {
    return vec2<f32>(dot(way, along), dot(way, vec2<f32>(-along.y, along.x)));
}

/// What red, green and blue leave belongs to the base.
fn shares(painted: vec3<f32>) -> vec4<f32> {
    let sum = painted.r + painted.g + painted.b;
    return vec4<f32>(max(1.0 - sum, 0.0), painted) / max(sum, 1.0);
}

fn has_colors(cluster: u32) -> bool {
    let bits = headers[cluster].layout_bits;
    return attribute_words(cluster) - ((bits / CLUSTER_SWAYS) & 1u) - ((bits / CLUSTER_BONES) & 1u) * 2u > 2u;
}

/// How much of each layer the mask has here. `Terrain3D::frame` in Rust says the same for a brush.
fn mask_at(material: GpuMaterial, s: Surface, tint: vec3<f32>) -> vec4<f32> {
    if (material.flags & MATERIAL_VERTEX_MASK) != 0u {
        // A cluster without colours counts as white everywhere else, and here as not painted.
        return shares(select(vec3<f32>(0.0), s.color.rgb / max(tint, vec3<f32>(1.0 / 255.0)), has_colors(s.cluster)));
    }
    let m = instances[s.instance].world;
    let mirrored = select(1.0, -1.0, (instances[s.instance].flags & INSTANCE_MIRRORED) != 0u);
    let x = vec2<f32>(m[0].x, m[2].x) * mirrored;
    let along = select(vec2<f32>(1.0, 0.0), normalize(x), dot(x, x) > 0.0);
    let away = s.position.xz + (view.camera_pos.xz - vec2<f32>(m[0].w, m[2].w));
    let scale = material.uv_scale;
    let uv = (on_mask(away, along) - vec2<f32>(material.clearcoat, material.clearcoat_roughness)) * scale + 0.5;
    let dx = on_mask(s.position_dx.xz, along) * scale;
    let dy = on_mask(s.position_dy.xz, along) * scale;
    // The sampler starts again at the edge, and the other side must not show there.
    let texel = 0.5 / f32(512u << ((material.base_color_map >> 11u) & 3u));
    let edge = min(max(abs(dx), abs(dy)) * 0.5 + texel, vec2<f32>(0.5));
    let painted = sample_map(DATA_MAP, material.base_color_map, clamp(uv, edge, 1.0 - edge), dx, dy, vec4<f32>(0.0)).rgb;
    return shares(painted);
}

/// What of the base goes to the layers that lie on steep ground or between two heights by themselves. What is painted stays.
/// `by_rules` in Rust says the same for plants and steps.
fn ruled_ground(painted: vec4<f32>, numbers: vec4<f32>, up: f32, height: f32) -> vec4<f32> {
    var share = painted;
    for (var i = 1u; i < 4u; i++) {
        if numbers[i] < 0.0 { continue; }
        let begins = materials[u32(numbers[i])].clearcoat;
        let band = materials[u32(numbers[i])].emissive;
        if begins <= 0.0 && band.z <= 0.0 { continue; }
        var taken = share.x;
        if begins > 0.0 {
            if up >= begins { continue; }
            let part = saturate((begins - up) / max(begins - materials[u32(numbers[i])].clearcoat_roughness, 1.0e-4));
            taken *= part * part * (3.0 - 2.0 * part);
        }
        if band.z > 0.0 {
            taken *= smoothstep(band.x - band.z, band.x + band.z, height) * (1.0 - smoothstep(band.y - band.z, band.y + band.z, height));
        }
        share.x -= taken;
        share[i] += taken;
    }
    return share;
}

/// Where the pictures of a layer are read: moved by `first`, and by `second` as much as `much` says. In metres.
struct Moves { first: vec3<f32>, second: vec3<f32>, much: f32, odd: bool }

fn move_of(number: f32, metres: f32) -> vec3<f32> {
    let i = i32(number);
    return vec3<f32>(corner(vec2<i32>(i, 101)), corner(vec2<i32>(i, 211)), corner(vec2<i32>(i, 307))) * metres;
}

/// Patches about as large as a repeat, each with its own move. `much` is 0 where only one of them can be seen.
fn moves_of(layer: GpuMaterial, at: vec2<f32>) -> Moves {
    if layer.reserved.w == 0.0 { return Moves(vec3<f32>(0.0), vec3<f32>(0.0), 0.0, false); }
    let metres = 1.0 / layer.uv_scale.x;
    let level = hills(aslant(at) * layer.uv_scale.x * 0.3) * 7.0;
    let number = floor(level);
    let much = level - number;
    let odd = (u32(number) & 1u) == 1u;
    if much <= 0.15 { return Moves(move_of(number, metres), vec3<f32>(0.0), 0.0, odd); }
    if much >= 0.85 { return Moves(move_of(number + 1.0, metres), vec3<f32>(0.0), 0.0, !odd); }
    return Moves(move_of(number, metres), move_of(number + 1.0, metres), much, odd);
}

fn moved(s: Surface, by: vec3<f32>) -> Surface {
    var other = s;
    other.position += by;
    return other;
}

// A 120 degree turn around (1,1,1) permutes the three projections.
// Keep the same number of texture reads. The turn follows the patch
// through both sides of a height blend and stays fixed in world space.
fn turn_rock(s: Surface) -> Surface {
    var other = s;
    other.position = (s.position + view.camera_pos).yzx * 0.57 - view.camera_pos;
    other.position_dx = s.position_dx.yzx * 0.57;
    other.position_dy = s.position_dy.yzx * 0.57;
    other.normal = s.normal.yzx;
    return other;
}

fn rock_orm(layer: GpuMaterial, m: Mapping, s: Surface, plain: vec4<f32>, turn: bool) -> vec4<f32> {
    var at = s;
    var mapping = m;
    if turn {
        at = turn_rock(s);
        mapping.weights = m.weights.yzx;
    }
    return sample_surface(DATA_MAP, layer.orm_map, mapping, at, plain);
}

// A short ripple across each tuft, turning with its leading shoot.
// Four overlapping circular windows hide the cell edges. Normalize
// their squared weights so even the contrast is free of the grid.
fn tuft_grain(place: vec2<f32>) -> vec3<f32> {
    let p = 3.0 * place - 0.5;
    let base = vec2<i32>(floor(p));
    var total = vec3<f32>(0.0);
    var power = 0.0;
    for (var i = 0u; i < 4u; i++) {
        let cell = base + vec2<i32>(i32(i & 1u), i32(i >> 1u));
        let r = p - vec2<f32>(cell);
        let circle = max(0.0, 1.0 - 1.5 * dot(r, r));
        if TRIAL_TUFT_WINDOWS != 0u && circle == 0.0 { continue; }
        let weight = circle * circle;
        let seed = tuft_seed(cell);
        let turn = 6.2831853 * seed.y;
        let across = vec2<f32>(-sin(turn), cos(turn));
        let phase = dot(r, across) * (10.0 + 8.0 * seed.x) + 6.2831853 * seed.z;
        total += weight * vec3<f32>(0.34 * sin(phase), 0.92 * cos(phase) * across);
        power += weight * weight;
    }
    return total * inverseSqrt(max(power, 0.001));
}

// The short, irregular edges of a stand remain visible between blades.
// When the camera rises, fade the strands before they become subpixel.
fn meadow_grain(place: vec2<f32>, pixel: f32, wind: vec2<f32>) -> vec3<f32> {
    let level = log2(clamp(1.45 * pixel, 0.018, 0.21));
    let scale = exp2(floor(level));
    let p = place - 0.16 * wind;
    let small = patch_relief(p / scale);
    let large = patch_relief(p / (2.0 * scale));
    let fine = mix(small, large, smoothstep(0.0, 1.0, fract(level)));
    let strands = 1.0 - smoothstep(0.031, 0.098, pixel);
    var blades = vec3<f32>(0.0);
    if strands > 0.0 { blades = tuft_grain(p); }
    return mix(fine, blades, 0.42 * strands) * (1.0 - smoothstep(0.18, 0.54, pixel));
}

// Even a white texel in the other patch cannot reach the start of the blend.
fn below_patch(much: f32, height: f32, first: f32) -> bool {
    return height >= 0.0 && much + 0.25 * min(height, 1.0) * (1.0 - first) < 0.39999;
}

struct GroundLayers { g: GBuffer, lost: f32, soaked: f32, meadow: f32, stone: f32 }

// A meadow with only the upward projection needs no layer ranking or
// indexed arrays. Keep the same shifts, derivatives and height blend.
fn turf_layer(layer: GpuMaterial, s: Surface, at: vec2<f32>, pixel: f32, covers: f32, trim: bool) -> GroundLayers {
    if TRIAL_SHADE_FLOOR == 2u { layer_counts.x = 9u; layer_counts.y = 1u; }
    let scale = layer.uv_scale;
    let dx = s.position_dx.xz * scale;
    let dy = s.position_dy.xz * scale;
    let way = moves_of(layer, at);
    let first = (s.position.xz + way.first.xz + view.camera_pos.xz) * scale;
    let second = (s.position.xz + way.second.xz + view.camera_pos.xz) * scale;
    let plain = vec4<f32>(PLAIN.rgb, select(PLAIN.a, 1.0, layer.reserved.y == 1.0));
    var orm = sample_map(DATA_MAP, layer.orm_map, first, dx, dy, plain);
    var much = 0.0;
    if way.much > 0.0 && !(TRIAL_LAYER_BOUNDS != 0u && below_patch(way.much, layer.reserved.x, orm.a)) {
        let other = sample_map(DATA_MAP, layer.orm_map, second, dx, dy, plain);
        let higher = 0.25 * min(layer.reserved.x, 1.0) * (other.a - orm.a);
        much = smoothstep(-0.1, 0.1, way.much - 0.5 + higher);
        orm = mix(orm, other, much);
    }
    let repeat = pixel * min(abs(scale.x), abs(scale.y));
    let detail = select(1.0, 1.0 - smoothstep(0.052, 0.18, repeat), trim);
    var g: GBuffer;
    for (var k = 0u; k < 2u; k++) {
        let weight = select(1.0 - much, much, k == 1u);
        if weight <= 0.01 { continue; }
        if TRIAL_SHADE_FLOOR == 2u { layer_counts.y += 16u; }
        let uv = select(first, second, k == 1u);
        g.color += weight * sample_map(COLOR_MAP, layer.base_color_map, uv, dx, dy, vec4<f32>(1.0)).rgb;
        var facing = s.normal;
        if detail > 0.0 && has_map(layer.normal_map) {
            let t = tilt(sample_map(NORMAL_MAP, layer.normal_map, uv, dx, dy, FLAT), layer.normal_scale);
            facing = mix(s.normal, normalize(s.normal + vec3<f32>(t.x, 0.0, -t.y)), detail);
        }
        g.normal += weight * facing;
    }
    let bumps = layer.reserved.y;
    let rough = layer.roughness * select(orm.g, 1.0, bumps == 2.0);
    let kept = select(select(1.0, orm.a, bumps == 1.0), orm.g, bumps == 2.0);
    g.color = layer.base_color.rgb * g.color * max(1.0 + layer.reserved.z * drift(at, covers), vec3<f32>(0.0));
    g.metallic = layer.metallic * orm.b;
    g.occlusion = orm.r;
    g.roughness = widened(rough, kept, layer.normal_scale);
    return GroundLayers(g, lost_bumps(kept, layer.normal_scale), soaks(layer, rough), 1.0, 0.0);
}

/// Whether the maps of a layer hold 2 x 2 images, which `bed_patch` lays out.
fn has_variants(layer: GpuMaterial) -> bool {
    return TRIAL_LITTER_MAPS != 0u && layer.reserved.w == 2.0;
}

// Each scan has a 32 texel wrapped border in its 2048 texel quadrant.
// It is a share of the picture, so smaller ones have a smaller border.
// Rotate the sampling basis and take the inverse rotation for its slopes.
fn bed_direction(n: f32) -> vec2<f32> {
    let x = n * 0.754877666;
    let a = 2.0 * abs(fract(vec2<f32>(x, x + 0.25)) - 0.5) - 0.5;
    return normalize(a);
}

fn bed_patch(p: vec2<f32>, n: f32) -> vec3<f32> {
    let dir = bed_direction(n);
    let across = vec2<f32>(-dir.y, dir.x);
    let shift = move_of(n, 1.0).xz;
    let uv = fract(vec2<f32>(dot(p, dir), dot(p, across)) + shift);
    // Leaves, needles, roots and moss. Leaves occur between the other
    // materials so that roots emerge from pockets of litter.
    let k = i32(n);
    let slot = select(0, 1 + ((k >> 1) % 3), (k & 1) != 0);
    let origin = 0.5 * vec2<f32>(f32(slot & 1), f32(slot >> 1));
    return vec3<f32>(origin + (32.0 + 1984.0 * uv) / 4096.0, n);
}

fn bed_moves(p: vec2<f32>, scale: vec2<f32>, cover: f32, pixel: f32) -> Moves {
    let q = aslant(p);
    let broad = hills(q * 0.069);
    let clump = hills(p * 0.56 + vec2<f32>(8.2, 3.7));
    let seam = (hills(q * 2.37) - 0.5) * (1.0 - smoothstep(0.05, 0.19, pixel));
    let level = 1.15 + 5.2 * broad + 2.34 * clump + 0.57 * seam + 0.47 * cover;
    let n = floor(level);
    // Distort the repeats over the same 1.8 m pockets that select a scan.
    // The shift stays continuous where two different rotations exchange.
    let warp = vec2<f32>(clump, hills(q * 0.56 + vec2<f32>(3.4, 6.2))) - 0.5;
    let warped = (p + warp * 0.54) * scale;
    let a = bed_patch(warped, n);
    let b = bed_patch(warped, n + 1.0);
    return Moves(a, b, fract(level), false);
}

fn bed_sample(kind: u32, handle: u32, spot: vec3<f32>, m: Mapping, s: Surface, fallback: vec4<f32>) -> vec4<f32> {
    let d = bed_direction(spot.z);
    let basis = mat2x2<f32>(d, vec2<f32>(-d.y, d.x));
    let scale = m.scale * (1984.0 / 4096.0);
    let dx = (s.position_dx.xz * scale) * basis;
    let dy = (s.position_dy.xz * scale) * basis;
    return sample_map(kind, handle, spot.xy, dx, dy, fallback);
}

fn bed_height(layer: GpuMaterial, m: Mapping, s: Surface, plain: vec4<f32>, way: ptr<function, Moves>, pixel: f32) -> vec4<f32> {
    let first = bed_sample(DATA_MAP, layer.orm_map, (*way).first, m, s, plain);
    let d = (*way).much - 0.5;
    let moss = all((*way).first.xy > vec2<f32>(0.5)) || all((*way).second.xy > vec2<f32>(0.5));
    let band = select(0.055, 0.10, moss) + 0.19 * smoothstep(0.008, 0.086, pixel);
    // A neighbour that leaves the pair must be fully hidden at either end.
    let edge = 1.0 - smoothstep(0.19, 0.5, abs(d));
    let relief = select(0.42, 0.64, moss) * edge * clamp(layer.reserved.x, 0.0, 1.0);
    if d + relief * (1.0 - first.a) <= -band {
        (*way).much = 0.0;
        return first;
    }
    let second = bed_sample(DATA_MAP, layer.orm_map, (*way).second, m, s, plain);
    (*way).much = smoothstep(-band, band, d + relief * (second.a - first.a));
    return mix(first, second, (*way).much);
}

fn ground_layers(material: GpuMaterial, s: Surface, at: vec2<f32>, share: vec4<f32>, stand: f32,
                 terrain: bool, pixel: f32, covers: f32, trace: f32, trim: bool) -> GroundLayers {
    let numbers = material.reserved;
    var far_mix = 0.0;
    if TRIAL_FAR_LAYERS != 0u && terrain { far_mix = smoothstep(150.0, 210.0, length(s.position)); }
    if far_mix == 0.0 && TRIAL_TURF_LAYER != 0u && terrain && numbers.x >= 0.0 && share.x > trace && all(share.yzw <= vec3<f32>(trace)) {
        let layer = materials[u32(numbers.x)];
        let m = mapping_of(layer, s);
        if m.triplanar && m.weights.y == 1.0 && !has_variants(layer) { return turf_layer(layer, s, at, pixel, covers, trim); }
    }
    var orm: array<vec4<f32>, 4>;
    var moves: array<Moves, 4>;
    // Close by, one ends where the other begins. From afar a pixel has a bit of both, and a hard edge would flicker.
    let band = mix(mix(0.6, 0.04, saturate(material.metallic)), 0.6, smoothstep(0.02, 0.25, covers));
    let raised = 0.46 * stand * s.color.a;
    var score = vec4<f32>(-8.0);
    for (var i = 0u; i < 4u; i++) {
        if share[i] <= trace { continue; }
        if numbers[i] < 0.0 {
            orm[i] = PLAIN;
            score[i] = share[i] + 0.5;
            continue;
        }
        let layer = materials[u32(numbers[i])];
        // A normalized height map cannot lift this layer any higher. A layer
        // below the blend band of the base also lies below the final winner.
        if TRIAL_LAYER_BOUNDS != 0u && terrain && i > 0u {
            let highest = share[i] + 0.5 + 0.5 * abs(layer.reserved.x);
            if highest + 0.00001 < score.x + raised - band { continue; }
        }
        let m = mapping_of(layer, s);
        if TRIAL_SHADE_FLOOR == 2u { layer_counts.x += 1u; }
        // Until its map has arrived nothing is lost of its bumps.
        let plain = vec4<f32>(PLAIN.rgb, select(PLAIN.a, 1.0, layer.reserved.y == 1.0));
        orm[i] = plain;
        if far_mix < 1.0 {
            var way: Moves;
            var found_orm: vec4<f32>;
            if has_variants(layer) {
                way = bed_moves(s.position.xz + view.camera_pos.xz, m.scale, s.color.a, pixel);
                found_orm = bed_height(layer, m, s, plain, &way, pixel);
            } else {
                way = moves_of(layer, at);
                let rotate = TRIAL_ROCK_DETAIL != 0u && terrain && i == 3u && m.triplanar;
                found_orm = rock_orm(layer, m, moved(s, way.first), plain, rotate && way.odd);
                if TRIAL_LAYER_BOUNDS != 0u && terrain && below_patch(way.much, layer.reserved.x, found_orm.a) {
                    way.much = 0.0;
                }
                if way.much > 0.0 {
                    // Between two patches the higher one wins, as between two layers.
                    let other = rock_orm(layer, m, moved(s, way.second), plain, rotate && !way.odd);
                    let higher = 0.25 * min(layer.reserved.x, 1.0) * (other.a - found_orm.a);
                    way.much = smoothstep(-0.1, 0.1, way.much - 0.5 + higher);
                    found_orm = mix(found_orm, other, way.much);
                }
            }
            orm[i] = mix(found_orm, plain, far_mix);
            moves[i] = way;
        }
        score[i] = share[i] + 0.5 + (orm[i].a - 0.5) * layer.reserved.x;
    }
    // The same patches that grow taller blades project above nearby
    // soil and stone. Keep the physical surface in the terrain grid.
    score.x += raised;
    let top = max(max(score.x, score.y), max(score.z, score.w));
    var part = max(score - (top - band), vec4<f32>(0.0)) * share;

    // Only the two that win are read. Between the second and the third there is hardly anything to see.
    var first = 0u;
    for (var i = 1u; i < 4u; i++) { if part[i] > part[first] { first = i; } }
    var second = select(0u, 1u, first == 0u);
    for (var i = 0u; i < 4u; i++) { if i != first && part[i] > part[second] { second = i; } }
    let fraction = part[second] / max(part[first] + part[second], 1e-6);
    // Keep the sum of the two weights at one across the cutoff.
    let much = select(fraction, fraction * smoothstep(0.01, 0.035, fraction), trim);
    var order = array<u32, 2>(first, second);
    var amount = array<f32, 2>(1.0 - much, much);

    let change = drift(at, covers);
    var g: GBuffer;
    var normal = vec3<f32>(0.0);
    var soaked = 0.0;
    var lost = 0.0;
    for (var i = 0u; i < 2u; i++) {
        let a = amount[i];
        if a <= 0.01 { continue; }
        let part_of = order[i];
        if numbers[part_of] < 0.0 {
            g.color += a * vec3<f32>(0.5);
            g.roughness += a;
            g.occlusion += a;
            normal += a * s.normal;
            continue;
        }
        let layer = materials[u32(numbers[part_of])];
        let varied = has_variants(layer);
        // The red layer of a landscape is the floor of its forest.
        let litter = varied && terrain && part_of == 1u;
        let m = mapping_of(layer, s);
        let way = moves[part_of];
        var axes = 1u;
        if TRIAL_SHADE_FLOOR == 2u {
            if m.triplanar && far_mix < 1.0 {
                let used = select(vec3<u32>(0u), vec3<u32>(1u), m.weights > vec3<f32>(0.01));
                axes = used.x + used.y + used.z;
            }
            layer_counts.x += 8u;
            layer_counts.y += axes;
        }
        // A whole repeat of detail across a few pixels is already
        // represented by the roughness in the ORM mip. Preserve the
        // world-space normal of the ridge and its broad fractures.
        let repeat = pixel * min(abs(m.scale.x), abs(m.scale.y));
        let detail = select(1.0, 1.0 - smoothstep(0.052, 0.18, repeat), trim);
        var painted = vec3<f32>(0.0);
        if far_mix < 1.0 {
            for (var k = 0u; k < 2u; k++) {
                let of_it = select(1.0 - way.much, way.much, k == 1u);
                if of_it <= 0.01 { continue; }
                if TRIAL_SHADE_FLOOR == 2u { layer_counts.y += 16u * axes; }
                if varied {
                    let spot = select(way.first, way.second, k == 1u);
                    let base = bed_sample(COLOR_MAP, layer.base_color_map, spot, m, s, vec4<f32>(1.0));
                    let needles = spot.x > 0.5 && spot.y < 0.5;
                    let value = dot(base.rgb, vec3<f32>(0.2126, 0.7152, 0.0722));
                    painted += of_it * mix(base.rgb, vec3<f32>(value), select(0.0, 0.15, needles && litter));
                    var facing = s.normal;
                    if detail > 0.0 && has_map(layer.normal_map) {
                        let texel = bed_sample(NORMAL_MAP, layer.normal_map, spot, m, s, FLAT);
                        let slope = tilt(texel, layer.normal_scale).xy;
                        let d = bed_direction(spot.z);
                        let world = d * slope.x - vec2<f32>(-d.y, d.x) * slope.y;
                        let bump = vec3<f32>(world.x, 0.0, world.y);
                        facing = normalize(s.normal + detail * (bump - s.normal * dot(bump, s.normal)));
                    }
                    normal += a * of_it * (1.0 - far_mix) * facing;
                    continue;
                }
                var there = moved(s, select(way.first, way.second, k == 1u));
                var mapping = m;
                let turn = TRIAL_ROCK_DETAIL != 0u && terrain && part_of == 3u && m.triplanar && way.odd != (k == 1u);
                if turn {
                    there = turn_rock(there);
                    mapping.weights = m.weights.yzx;
                }
                painted += of_it * sample_surface(COLOR_MAP, layer.base_color_map, mapping, there, vec4<f32>(1.0)).rgb;
                var facing = s.normal;
                if detail > 0.0 {
                    let mapped = mapped_normal(layer, mapping, there);
                    facing = mix(s.normal, select(mapped, mapped.zxy, turn), detail);
                }
                normal += a * of_it * (1.0 - far_mix) * facing;
            }
        }
        if far_mix > 0.0 {
            // One world-anchored projection per winning layer. Fade the
            // filtered colours, not the coordinates of unrelated patches.
            if TRIAL_SHADE_FLOOR == 2u { layer_counts.y += 16u; }
            var coarse = m;
            if m.triplanar {
                let axis = select(select(2u, 0u, m.weights.x >= m.weights.z), 1u,
                    m.weights.y >= max(m.weights.x, m.weights.z));
                coarse.weights = vec3<f32>(0.0);
                coarse.weights[axis] = 1.0;
            }
            var broad = s;
            broad.position_dx *= 2.0;
            broad.position_dy *= 2.0;
            broad.uv_dx *= 2.0;
            broad.uv_dy *= 2.0;
            let filtered = sample_surface(COLOR_MAP, layer.base_color_map, coarse, broad, vec4<f32>(1.0));
            painted = mix(painted, filtered.rgb, far_mix);
            normal += a * far_mix * s.normal;
        }
        var albedo = layer.base_color.rgb * painted * max(1.0 + layer.reserved.z * change, vec3<f32>(0.0));
        if litter {
            // Retain the veins of sunlit leaves. Compress bright scan
            // outliers in reflectance, before lighting and weather.
            let y = dot(albedo, vec3<f32>(0.2126, 0.7152, 0.0722));
            albedo *= 1.24 / (1.0 + 3.8 * y);
            albedo *= 1.0 + 0.32 * detail * (orm[part_of].a - 0.5);
        }
        if terrain && part_of == 3u {
            // The broken face exposes a grey interior. Keep the luminance
            // detail of the weathered rock without staining the grass beside it.
            let grey = dot(albedo, vec3<f32>(0.2126, 0.7152, 0.0722));
            albedo = 0.54 * mix(vec3<f32>(grey), albedo, 0.12);
            // The layer's height is already in the filtered ORM alpha.
            albedo *= 1.0 + 0.38 * detail * layer.reserved.x * (orm[part_of].a - 0.5);
        }
        g.color += a * albedo;
        g.occlusion += a * orm[part_of].r;
        let bumps = layer.reserved.y;
        let rough = layer.roughness * select(orm[part_of].g, 1.0, bumps == 2.0);
        let kept = select(select(1.0, orm[part_of].a, bumps == 1.0), orm[part_of].g, bumps == 2.0);
        g.roughness += a * widened(rough, kept, layer.normal_scale);
        lost += a * lost_bumps(kept, layer.normal_scale);
        soaked += a * soaks(layer, rough);
        g.metallic += a * layer.metallic * orm[part_of].b;
    }
    let meadow = select(0.0, amount[0], first == 0u) + select(0.0, amount[1], second == 0u);
    let stone = select(0.0, amount[0], first == 3u) + select(0.0, amount[1], second == 3u);
    g.normal = normal;
    return GroundLayers(g, lost, soaked, meadow, stone);
}

// The first UV of streamed terrain is stand density. The downhill
// direction of that field points towards the more open sky. Evaluate
// the gradient on the actual terrain triangle, independent of the eye.
fn canopy_opening(h: Hit) -> vec2<f32> {
    let a = h.world[1].xz - h.world[0].xz;
    let b = h.world[2].xz - h.world[0].xz;
    let determinant = a.x * b.y - a.y * b.x;
    if abs(determinant) < 1.0e-6 { return vec2<f32>(0.0); }
    let first = uv_of(h.cluster, h.data, h.vertices.x).x;
    let da = first - uv_of(h.cluster, h.data, h.vertices.y).x;
    let db = first - uv_of(h.cluster, h.data, h.vertices.z).x;
    let slope = vec2<f32>(da * b.y - db * a.y, db * a.x - da * b.x) / determinant;
    // Average the opening over a crown radius. Flat stands have no preferred side.
    return slope * inverseSqrt(0.04 + dot(slope, slope));
}

@compute @workgroup_size(8, 8)
fn cs_shade_ground(@builtin(workgroup_id) group: vec3<u32>, @builtin(local_invocation_id) local: vec3<u32>) {
    let found = find(group, local.xy, GROUND);
    if !found.there { return; }
    let material = materials[found.material];
    let s = surface_of(found.hit);
    if TRIAL_SHADE_FLOOR == 1u || TRIAL_SHADE_FLOOR == 7u { grey_surface(found.pixel, GROUND, s); return; }
    let word = instances[s.instance].tint;
    let tint = select(unpack4x8unorm(word).rgb, vec3<f32>(1.0), word == 0u);
    var share = mask_at(material, s, tint);
    let numbers = material.reserved;
    // What is painted with a layer that isn't there shows the base.
    let missing = numbers < vec4<f32>(0.0);
    share.x += dot(select(vec3<f32>(0.0), share.yzw, missing.yzw), vec3<f32>(1.0));
    share = select(share, vec4<f32>(0.0), vec4<bool>(false, missing.yzw));
    share = ruled_ground(share, numbers, s.normal.y, s.position.y + view.camera_pos.y);

    let at = drift_at(s.position + view.camera_pos);
    let covers = max(length(s.position_dx), length(s.position_dy));

    // Bit 11 is set only on generated terrain. A part of an ordinary model
    // can have the same number as an index into its whole.
    let flags = instances[s.instance].flags;
    let user = instances[s.instance].user;
    let streamed = (user & 0xfffffffeu) == 2048u || (user & 0xffff0800u) == 0x53540800u;
    let terrain = streamed && (flags & (INSTANCE_WHOLE | INSTANCE_PART)) == 0u;
    let place = s.position.xz + view.camera_pos.xz;
    if terrain && share.x > TRACE && share.z > TRACE && covers < 1.2 {
        // Break the outline of paths and exposed banks without moving
        // anything under water or changing the other two material shares.
        let fray = hills(aslant(place) * 1.72) - 0.5;
        let edge = min(share.x, share.z) * (1.0 - smoothstep(0.17, 1.2, covers));
        let shift = 1.8 * fray * edge;
        share.x += shift;
        share.z -= shift;
    }

    let pixel = sqrt(length(cross(s.position_dx, s.position_dy)));
    // A painted height can still bring a thin layer to the surface
    // nearby. At a distance its mask dominates the filtered height.
    // Up to four layers read two ORM samples each. Only the two
    // winners read colour and normals, on at most three axes per map.
    let trim = terrain && TRIAL_LAYER_READS != 0u;
    let far_layer = select(0.0, smoothstep(0.027, 0.24, pixel), trim);
    let trace = TRACE + 0.026 * far_layer;
    var stand = vec3<f32>(0.0);
    let grass = terrain && TRIAL_DISTANT_GRASS != 0u;
    if grass && share.x > trace {
        stand = meadow_relief(place, pixel);
    }
    let layers = ground_layers(material, s, at, share, stand.x, terrain, pixel, covers, trace, trim);
    var g = layers.g;
    var normal = g.normal;
    let lost = layers.lost;
    let soaked = layers.soaked;
    let meadow = layers.meadow;
    let stone = layers.stone;
    g.color *= select(s.color.rgb, tint, (material.flags & MATERIAL_VERTEX_MASK) != 0u);
    if grass && meadow > 0.01 {
        // The fourth channel of the terrain mask is density. Low grass
        // shows more of the soil, even beyond the last clump mesh.
        let density = clamp(s.color.a, 0.0, 1.0);
        let patches = meadow_color(place, min(covers, 1.62 * pixel), density);
        // At a distance the eye sees the sunlit side of each tussock.
        // A second, broader scale survives across the valley. It also
        // breaks up the wind front as it crosses shorter grass.
        let across = aslant(aslant(place)) / vec2<f32>(6.8, 10.3);
        let mass = patch_relief(across) * (1.0 - smoothstep(4.0, 12.0, pixel));
        let wave = carried(place, 0u, 0.45, 0.0, false).xz * (1.0 - smoothstep(2.7, 8.5, pixel));
        let bends = dot(wave, vec2<f32>(way_at(0u, 0, false)) / 1023.0);
        var grain = vec3<f32>(0.0);
        if pixel < 0.54 { grain = meadow_grain(place, pixel, wave); }
        let distant = smoothstep(0.037, 0.34, pixel);
        let gap = smoothstep(0.02, 0.41, -grain.x - 0.19 * stand.x);
        let large = vec2<f32>(0.28 * mass.y - 0.96 * mass.z, 0.96 * mass.y + 0.28 * mass.z);
        let slope = stand.yz * (0.51 + 0.46 * distant) + large * (0.11 + 0.12 * distant)
            + grain.yz * 0.46 - wave * (0.21 + 0.23 * distant + 0.12 * stand.x);
        let hollow = max(0.0, -stand.x - 0.09);
        let value = (0.38 + 0.34 * distant) * stand.x + (0.19 + 0.23 * distant) * mass.x
            + 0.86 * grain.x - 0.24 * gap + distant * (bends * (0.29 + 0.21 * mass.x) - 0.29 * hollow);
        // Looking through the blades we see shaded roots and dead stems.
        // As the tufts thin out, the ground takes on the light of their tips.
        let remaining = meadow_roots(length(s.position));
        let height = clamp(0.94 + 0.31 * stand.x, 0.78, 1.1);
        // Shade needs overlapping shoots. As roots disappear, the gaps
        // open up and a smaller fraction of what remains lies in shadow.
        let overlap = remaining * sqrt(remaining);
        let shade = overlap * (1.0 - exp(-2.65 * density * height));
        let roots = remaining * shade;
        let under = mix(stand_mean(density), vec3<f32>(0.106, 0.092, 0.076), roots);
        g.color *= mix(vec3<f32>(1.0), patches * under * max(0.21, 1.0 + density * value), meadow);
        g.occlusion *= 1.0 - meadow * (0.37 * density * gap + 0.29 * roots + 0.28 * distant * hollow);
        normal -= vec3<f32>(slope.x, 0.0, slope.y) * (density * meadow);
        g.roughness = mix(g.roughness, max(g.roughness, 0.86), meadow);
    }
    // Scanned relief is resolved up close. Keep the minerals as distant
    // folds take over the normals, occlusion and runoff of the wall.
    let folds = smoothstep(40.0, 80.0, length(s.position));
    if terrain && stone > 0.01 && TRIAL_SHADE_FLOOR != 5u {
        let silt = share.z * smoothstep(1.1, 4.0, s.bank_height) * smoothstep(0.32, 0.78, share.w);
        let wet = (1.0 - folds) * (1.0 - smoothstep(0.61, 0.86, s.normal.y)) * smoothstep(0.026, 0.14, silt);
        let rock = bed_color(s.position + view.camera_pos, s.normal.y, pixel);
        g.color *= mix(vec3<f32>(1.0), rock * (1.0 - 0.37 * wet), stone);
        g.roughness = mix(g.roughness, min(g.roughness, 0.41), stone * wet);
    }
    if terrain && stone > 0.01 && folds > 0.0 && TRIAL_SHADE_FLOOR != 5u {
        // Two oblique fracture planes meet in broken facets. Project both
        // through the hill so that even a vertical wall has detail. Keep
        // their spacing in metres as the height grid changes resolution.
        let p = s.position + view.camera_pos;
        let a = vec3<f32>(0.79, 0.37, 0.49);
        let b = vec3<f32>(-0.57, 0.08, 0.82);
        let c = cross(b, a);
        let q = vec3<f32>(dot(a, p), dot(b, p), dot(c, p));
        let weather = patch_relief((q.xy + q.z * vec2<f32>(0.31, -0.27)) / 38.0);
        let bent = q + vec3<f32>(5.6, -4.7, 3.3) * weather.x;
        let face = patch_relief(bent.xz / vec2<f32>(10.7, 8.3));
        let flank = patch_relief((bent.yz + vec2<f32>(1.6, -2.3) * face.x) / vec2<f32>(6.1, 5.7));
        // Dip the beds through the mountain, with wider joints above
        // faults. Keep the broad breaks after the small cracks filter out.
        let bedding = vec3<f32>(0.19, 1.0, -0.12);
        let level = dot(bedding, p) + 9.0 * weather.x;
        let beds = patch_relief(vec2<f32>(q.y * 0.015 + 0.21 * weather.x, level * 0.040));
        let scale = 1.0 - smoothstep(8.0, 23.0, pixel);
        // Break the face into long ribs. The horizontal gradient changes
        // sign across a cut. Its colour follows the same fracture even
        // after the pixel spans several metres of the exposed wall.
        let fault = patch_relief(vec2<f32>(q.y + 0.34 * q.x, level) / vec2<f32>(51.0, 127.0));
        let cut = fault.x + 0.18 * weather.x;
        let side_width = 0.015 + min(pixel, 16.0) * 0.008;
        let bank = 2.0 * smoothstep(-side_width, side_width, cut) - 1.0;
        let exposed = (1.0 - smoothstep(0.62, 0.88, s.normal.y)) * (1.0 - smoothstep(12.0, 39.0, pixel));
        let ribs = bank * (fault.y * (b + 0.34 * a) + 0.40 * fault.z * bedding);
        let seam = (1.0 - smoothstep(0.0, side_width + 0.05, abs(cut))) * exposed;
        let joint_width = 0.053 + 0.016 * min(pixel, 7.0);
        let split = 1.0 - smoothstep(0.0, joint_width, abs(beds.x + 0.27 * weather.x));
        let broad = 1.0 - smoothstep(2.1, 8.0, covers);
        let fine = 1.0 - smoothstep(0.32, 1.8, covers);
        let joint = face.x - flank.x;
        let edge = 1.0 - smoothstep(0.0, 0.064 + 0.09 * covers, abs(joint));
        let side = smoothstep(-0.07, 0.07, joint);
        let planes = mix(b * flank.y + c * flank.z, a * face.y + c * face.z, side);
        let apron = smoothstep(0.68, 0.91, s.normal.y);
        let chips = patch_relief((q.xy + q.z * vec2<f32>(-0.74, 0.41)) / mix(1.75, 0.48, apron));
        let chip = fine * (1.0 - apron * smoothstep(0.12, 0.55, covers));
        let ledge = 0.23 * beds.z * bedding + 0.15 * beds.y * b;
        var slope = 0.30 * broad * planes + 0.29 * chip * (a * chips.y + b * chips.z)
            + scale * ledge + 0.61 * exposed * ribs;
        var strata = 0.0;
        if TRIAL_ROCK_LEDGES != 0u && p.y > 300.0 {
            // The narrow beds follow the dip of the 192 m formation.
            // Fade each frequency before a pixel spans half its period.
            let dip = vec3<f32>(0.018, 1.0, -0.024);
            let altitude = dot(dip, p) + 1.4 * weather.x;
            let bands = vec2<f32>(0.19634954, 0.57119866) * altitude;
            let resolved = vec2<f32>(1.0) - smoothstep(vec2<f32>(5.0, 1.6), vec2<f32>(15.0, 5.1), vec2<f32>(pixel));
            let weight = resolved * smoothstep(300.0, 400.0, p.y) * exposed;
            slope += dip * dot(weight * vec2<f32>(0.37, 0.19), cos(bands));
            strata = dot(weight * vec2<f32>(0.19, 0.10), sin(bands));
        }
        normal -= folds * stone * (slope - s.normal * dot(slope, s.normal));
        let relief = strata + broad * (0.46 * (max(face.x, flank.x) - 0.11) - 0.16 * edge) + 0.32 * chip * chips.x
            + scale * (0.36 * beds.x - 0.21 * split + 0.23 * weather.x)
            + exposed * (0.76 * (abs(cut) - 0.20) - 0.09) - 0.29 * seam;
        // A narrow wash of silt in the rock mask follows the carved
        // gullies down the slope. The river shelf has its own wetness.
        let flow = hills(place / vec2<f32>(5.9, 8.1) + 0.42 * weather.x);
        let runoff = smoothstep(0.012, 0.14, share.z) * smoothstep(0.32, 0.78, share.w)
            * smoothstep(1.1, 4.0, s.bank_height) * (0.74 + 0.50 * (flow - 0.5) * broad);
        let stain = seam * smoothstep(0.12, 0.4, weather.x);
        let mineral = vec3<f32>(1.0) + stain * vec3<f32>(0.14, 0.03, -0.05);
        let dark = max(0.21, 1.0 + relief) * (1.0 - 0.42 * runoff);
        // Looking along a steep face, ledges hide the bright tops of
        // shelves. Approximate that masking where only the folds remain.
        let steep = 1.0 - smoothstep(0.50, 0.73, s.normal.y);
        let grazing = 1.0 - smoothstep(0.06, 0.51, abs(dot(s.normal, s.to_eye)));
        let masking = steep * grazing;
        let cavity = mix(vec3<f32>(1.0), vec3<f32>(0.32, 0.35, 0.39), masking);
        g.color *= mix(vec3<f32>(1.0), mineral * dark * cavity, folds * stone);
        g.roughness = mix(g.roughness, min(g.roughness, 0.43), folds * stone * runoff);
        g.roughness = max(g.roughness, 0.81 * masking * folds * stone);
        g.occlusion *= 1.0 + folds * stone * clamp(relief, -0.67, 0.0);
    }
    // Break up the litter between the trunks. The red channel is leaf
    // cover. In gaps between leaves the same low mat appears in the
    // terrain and among the real blades, even in nearly closed stands.
    if terrain && s.stand > 0.16 && share.y > TRACE && pixel < 0.82 {
        let floor_light = smoothstep(0.16, 0.72, s.stand) * (1.0 - smoothstep(0.36, 0.82, pixel));
        let spores = patch_relief(aslant(place) * vec2<f32>(1.28, 0.91));
        let moss = smoothstep(0.07, 0.44, s.color.a + 0.41 * spores.x + 0.34 * share.x);
        let carpet = mix(vec3<f32>(0.126, 0.084, 0.042), vec3<f32>(0.056, 0.109, 0.023), moss);
        let raised = 1.0 + 0.54 * spores.x;
        // Scans bring their own moss.
        let red = material.reserved.y;
        let scanned = red >= 0.0 && has_variants(materials[u32(max(red, 0.0))]);
        g.color = mix(g.color, carpet * raised, floor_light * select(0.19 + 0.39 * moss, 0.04, scanned));
        let slope = vec2<f32>(0.8 * spores.y - 0.6 * spores.z, 0.6 * spores.y + 0.8 * spores.z);
        normal -= vec3<f32>(slope.x, 0.0, slope.y) * (0.18 * floor_light * moss);
        if TRIAL_LITTER_LIGHT != 0u {
            // Small curled leaves sit on broader folds. Filter each by
            // its longer footprint so the ridges disappear without crawl.
            let foliage = floor_light * smoothstep(0.04, 0.62, share.y);
            let fine = 1.0 - smoothstep(0.034, 0.12, covers);
            let medium = 1.0 - smoothstep(0.13, 0.42, covers);
            let leaves = patch_relief(aslant(place) * vec2<f32>(4.1, 6.3));
            let ridges = patch_relief(place * vec2<f32>(1.86, 2.67));
            let curl = vec2<f32>(0.8 * leaves.y - 0.6 * leaves.z, 0.6 * leaves.y + 0.8 * leaves.z);
            let tilt = 0.52 * fine * curl + 0.39 * medium * ridges.yz;
            let lifted = vec3<f32>(tilt.x, 0.0, tilt.y);
            normal -= foliage * (lifted - dot(lifted, s.normal) * s.normal);
            let gap = canopy_opening(found.hit);
            let toward = dot(normalize(normal).xz, gap);
            let hollow = max(0.0, -leaves.x * fine - ridges.x * medium * 0.65);
            g.occlusion *= max(0.0, 1.0 + foliage * (0.82 * toward - 0.48 * hollow));
        }
    }
    // Signed metres above the water follow the same triangles as the bed.
    // The shelf of an inside bend therefore exposes more gravel than a cut bank.
    let bank_pixel = terrain && s.bank_height < 1.1 && TRIAL_SHADE_FLOOR != 6u;
    if bank_pixel && TRIAL_SHORE_MIX != 0u {
        // The waterline stays at zero. Widen only the exposed mud on a
        // shallow point bar, with pebbles collected in small pockets.
        let bars = hills(aslant(place) * 0.089);
        let peat = hills(aslant(aslant(place)) * 0.67);
        let spread = min(0.13, 0.12 * pixel);
        let bar = smoothstep(0.24, 0.79, bars + 0.32 * (peat - 0.5));
        let lip = 0.047 + bar * (0.11 + 0.21 * peat);
        let bank = 1.0 - smoothstep(-0.01 - spread, lip + spread, s.bank_height);
        let wet = 1.0 - smoothstep(-spread, 0.041 + 0.56 * lip + spread, s.bank_height);
        let bed = 1.0 - smoothstep(-1.5, -0.15, s.bank_height);
        let gravel = bank * (1.0 - bed) * bar * smoothstep(0.62, 0.93, s.normal.y);
        let loam = mix(vec3<f32>(0.085, 0.058, 0.033), vec3<f32>(0.058, 0.074, 0.031), peat);
        g.color = mix(g.color, loam, bank * (0.52 + 0.32 * peat));
        if gravel > TRACE {
            var color = vec3<f32>(0.108, 0.098, 0.078);
            if covers < 0.14 {
                let warped = aslant(place) + 0.22 * vec2<f32>(peat, bars);
                let q = warped / vec2<f32>(0.174, 0.123);
                let i = vec2<i32>(floor(q));
                let center = vec2<f32>(corner(i), corner(i + vec2<i32>(37, 83)));
                let d = fract(q) - (0.32 + 0.36 * center);
                let r = 0.16 + 0.16 * corner(i + vec2<i32>(-11, 5));
                let detail = 1.0 - smoothstep(0.018, 0.14, covers);
                let pebble = 1.0 - smoothstep(0.4, 1.0, dot(d, d) / (r * r));
                let stone_color = mix(vec3<f32>(0.092, 0.079, 0.072), vec3<f32>(0.25, 0.23, 0.19), center.x);
                color = mix(color, mix(loam, stone_color, pebble), detail);
                let tilt = vec3<f32>(0.8 * d.x - 0.6 * d.y, 0.0, 0.6 * d.x + 0.8 * d.y);
                normal += tilt * (gravel * detail * pebble * 0.93 / r);
            }
            g.color = mix(g.color, color, gravel);
        }
        g.color *= mix(vec3<f32>(1.0), vec3<f32>(0.44, 0.45, 0.42), wet);
        g.color *= mix(vec3<f32>(1.0), vec3<f32>(0.31, 0.39, 0.45), bed);
        g.roughness = mix(g.roughness, min(0.32, g.roughness), wet);
    } else if bank_pixel {
        let height = s.bank_height;
        let spread = min(0.36, 0.26 * covers);
        let bars = hills(aslant(place) * 0.105);
        let peat = hills(aslant(aslant(place)) * 0.53);
        let lip = 0.06 + 0.36 * bars + 0.13 * peat;
        let exposed = 1.0 - smoothstep(0.014 - spread, lip + spread, height);
        let wet = 1.0 - smoothstep(0.018 - spread, 0.18 + 0.73 * bars * peat + spread, height);
        let bed = 1.0 - smoothstep(-1.5, -0.15, height);
        let gravel = exposed * (1.0 - bed) * smoothstep(0.26, 0.63, bars) * smoothstep(0.63, 0.95, s.normal.y);
        if gravel > TRACE {
            let stones = patch_relief(aslant(place) / vec2<f32>(0.16, 0.105));
            let detail = 1.0 - smoothstep(0.035, 0.16, covers);
            let stone_height = detail * stones.x;
            let color = vec3<f32>(0.17, 0.14, 0.105) * (1.0 + 0.68 * stone_height);
            g.color = mix(g.color, color, gravel * 0.69);
            let tilt = vec3<f32>(0.8 * stones.y - 0.6 * stones.z, 0.0, 0.6 * stones.y + 0.8 * stones.z);
            normal -= tilt * (0.23 * gravel * detail);
            g.occlusion *= 1.0 + 0.35 * gravel * min(0.0, stone_height);
        }
        let mud = exposed * (1.0 - gravel) * (0.43 + 0.39 * peat);
        let loam = mix(vec3<f32>(0.091, 0.062, 0.037), vec3<f32>(0.064, 0.076, 0.034), bars);
        g.color = mix(g.color, loam, mud);
        g.color *= mix(vec3<f32>(1.0), vec3<f32>(0.53, 0.51, 0.46), wet);
        g.color *= mix(vec3<f32>(1.0), vec3<f32>(0.31, 0.39, 0.45), bed);
        g.roughness = mix(g.roughness, min(0.32, g.roughness), wet);
    }
    g.normal = normalize(normal);
    if terrain {
        g.occlusion *= stand_sky(s.stand);
        // Bare ground has no clearcoat. Carry the shade separately from material AO.
        g.coat_roughness = s.stand * TRIAL_PLANT_SKY;
    }
    var surface = weathered(GROUND, g, s, soaked, lost, 0.0);
    var kind = GROUND;
    // Lossy ORM maps can leave a few counts in the metal channel even
    // across a whole mip of grass. Filtering never takes those to zero.
    let noise_floor = select(0.0, 8.0 / 255.0, TRIAL_MEADOW_COVER != 0u);
    if grass && meadow > 0.01 && surface.metallic <= noise_floor {
        // A stand of grass hides the reflecting surface below its tips.
        // Mark only non-metallic meadow pixels in the G-buffer. Their
        // otherwise empty metal channel carries the projected cover.
        // The fourth coat nibble still describes the trees above them.
        let mass = clamp(s.color.a, 0.0, 1.0);
        let visible = 1.0 - resolved_grass(length(s.position), abs(dot(s.to_eye, s.normal)));
        let dry = smoothstep(0.48, 0.84, surface.roughness);
        surface.metallic = meadow * dry * visible * (0.62 + 0.38 * mass);
        kind = GROUND | MEADOW;
    }
    fill(found.pixel, kind, surface, s.to_eye);
    if TRIAL_SHADE_FLOOR == 2u {
        layer_counts.z = u32(bank_pixel) | (u32(stone > 0.01) << 1u) | (u32(meadow > 0.01) << 2u)
            | (u32(s.normal.y > 0.94) << 3u) | (u32(length(s.position) >= 210.0) << 4u);
        layer_counts.w = 222u;
        material_count(found.pixel, kind, layer_counts);
    }
}
