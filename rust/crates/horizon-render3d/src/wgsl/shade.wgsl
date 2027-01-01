// shade.wgsl: one shader a class from tiles to the G-buffer, and motion (plan sections 6.2 and 6.5).
//
// The G-buffer, for whoever reads it. Nothing is written where the visibility buffer shows the sky, so look at
// the depth first (0 is the sky).
//   gb_color   square roots of base colour (linear) and metallic: `let c = load(); c * c`
//   gb_normal  pack2x16snorm of the octahedral shading normal, read as `normal_of` in geometry.wgsl does
//   gb_params  roughness, occlusion, clearcoat (of foliage, how much light comes through), and `class | coat roughness << 4` in the 8 bits
//              of alpha (of foliage, how much of what it mirrors is lost in the shade of other leaves)
//   hdr        emissive light, and all of the light of an unlit surface. 0 for the sky
// Fabric, skin and brushed metal have other numbers in the places of metallic, clearcoat and coat roughness, see kernels.wgsl.
// An unlit surface with MATERIAL_SHOWN has 1 for its coat roughness, and shown.wgsl adds its light once the exposure is known.
@group(0) @binding(0) var<uniform> view: GpuView;
@group(0) @binding(1) var visibility: texture_2d<u32>;
@group(0) @binding(2) var gb_color: texture_storage_2d<rgba8unorm, write>;
@group(0) @binding(3) var gb_normal: texture_storage_2d<r32uint, write>;
@group(0) @binding(4) var gb_params: texture_storage_2d<rgba8unorm, write>;
@group(0) @binding(5) var hdr: texture_storage_2d<rgba16float, write>;
@group(0) @binding(6) var motion: texture_storage_2d<r32uint, write>;
@group(2) @binding(2) var<storage, read> class_tiles: array<u32>;    // see classify.wgsl
// Model-space crown centres are shared by all placements of a mesh.
// A group has a small plan view of its trees, a single tree needs no map.
struct CrownTable {
    models: array<vec4<u32>, 128>,
    centres: array<vec4<f32>, 256>,
    colors: array<vec4<u32>, 64>,
    cells: array<vec4<u32>, 256>,
}
@group(2) @binding(3) var<uniform> crowns: CrownTable;
const TRIAL_CROWN_NORMALS = 1.0;
const TRIAL_CROWN_FILL = 0.0;
const TRIAL_BRANCH_LIGHT = 0.0;
const TRIAL_CROWN_RELIEF = 0.0;

// Share the transition with the light under nearby leaves.
fn distant_crown(position_from_eye: vec3<f32>) -> f32 {
    return smoothstep(16.0, 40.0, length(position_from_eye));
}

fn crown_at(mesh: u32, local: vec2<f32>) -> u32 {
    let model = crowns.models[mesh & 127u];
    if model.x != mesh { return 0u; }
    if model.w == 0u { return model.y; }
    let cell = vec2<u32>(clamp(local * bitcast<f32>(model.w) + 8.0, vec2<f32>(0.0), vec2<f32>(15.0)));
    let row = crowns.cells[model.z + cell.y];
    return (lane(row, cell.x >> 2u) >> ((cell.x & 3u) * 8u)) & 255u;
}

const CLASSES = 16u;
/// The list of those tiles whose standard pixels are all plain, see classify.wgsl.
const PLAIN_TILES = 8u;
const TILE_ROW = 64u;
const STANDARD = 0u; const PROTOTYPE = 1u; const CLEARCOAT = 2u; const UNLIT = 3u; const FOLIAGE = 5u;

/// Lights the surface here with one sun and a sky that never change, until deferred lighting does it.
override FIXED_SUN: bool = false;
const SUN_FROM = vec3<f32>(0.4243, 0.8, 0.4243);
const SUN_LIGHT = vec3<f32>(3.1, 2.95, 2.7);
const SKY_LIGHT = vec3<f32>(0.42, 0.5, 0.62);
const GROUND_LIGHT = vec3<f32>(0.2, 0.18, 0.16);

struct GBuffer {
    color: vec3<f32>, metallic: f32,
    normal: vec3<f32>, roughness: f32,
    emissive: vec3<f32>, occlusion: f32,
    clearcoat: f32, coat_roughness: f32,
}

fn octahedral(n: vec3<f32>) -> u32 {
    let p = n.xy / (abs(n.x) + abs(n.y) + abs(n.z));
    let folded = (1.0 - abs(p.yx)) * select(vec2<f32>(-1.0), vec2<f32>(1.0), p >= vec2<f32>(0.0));
    return pack2x16snorm(select(folded, p, n.z >= 0.0));
}

/// The GGX lobe times the cosine, with a specular colour of `f0`.
fn lobe(n: vec3<f32>, v: vec3<f32>, l: vec3<f32>, roughness: f32, f0: vec3<f32>) -> vec3<f32> {
    let h = normalize(v + l);
    let nl = max(dot(n, l), 0.0);
    let nv = max(dot(n, v), 1e-3);
    let nh = max(dot(n, h), 0.0);
    let a = max(roughness * roughness, 0.002);
    let d = nh * nh * (a * a - 1.0) + 1.0;
    let visible = 0.5 / max(nl * sqrt(nv * nv * (1.0 - a * a) + a * a) + nv * sqrt(nl * nl * (1.0 - a * a) + a * a), 1e-5);
    let fresnel = f0 + (1.0 - f0) * pow(1.0 - max(dot(v, h), 0.0), 5.0);
    return fresnel * (a * a / (3.14159265 * d * d) * visible * nl);
}
fn fixed_sun(g: GBuffer, v: vec3<f32>) -> vec3<f32> {
    let f0 = mix(vec3<f32>(0.04), g.color, g.metallic);
    let diffuse = g.color * (1.0 - g.metallic);
    let sky = mix(GROUND_LIGHT, SKY_LIGHT, 0.5 + 0.5 * g.normal.y) * g.occlusion;
    var light = (diffuse / 3.14159265 * max(dot(g.normal, SUN_FROM), 0.0) + lobe(g.normal, v, SUN_FROM, g.roughness, f0)) * SUN_LIGHT;
    light += (diffuse + f0 * (1.0 - 0.5 * g.roughness)) * sky;
    let coat = lobe(g.normal, v, SUN_FROM, g.coat_roughness, vec3<f32>(0.04));
    return light * (1.0 - 0.04 * g.clearcoat) + coat * SUN_LIGHT * g.clearcoat;
}

/// One map by the surface's UV, or by world position from three sides.
struct Mapping { triplanar: bool, weights: vec3<f32>, scale: vec2<f32> }
fn sample_surface(kind: u32, handle: u32, m: Mapping, s: Surface, neutral: vec4<f32>) -> vec4<f32> {
    if !m.triplanar { return sample_map(kind, handle, s.uv * m.scale, s.uv_dx * m.scale, s.uv_dy * m.scale, neutral); }
    if !has_map(handle) { return neutral; }
    let p = s.position + view.camera_pos;
    var sum = vec4<f32>(0.0);
    // v runs down an image and up a wall.
    let scale = m.scale * vec2<f32>(1.0, -1.0);
    if m.weights.x > 0.01 {
        sum += m.weights.x * sample_map(kind, handle, p.zy * scale, s.position_dx.zy * scale, s.position_dy.zy * scale, neutral);
    }
    if m.weights.y > 0.01 {
        sum += m.weights.y * sample_map(kind, handle, p.xz * m.scale, s.position_dx.xz * m.scale, s.position_dy.xz * m.scale, neutral);
    }
    if m.weights.z > 0.01 {
        sum += m.weights.z * sample_map(kind, handle, p.xy * scale, s.position_dx.xy * scale, s.position_dy.xy * scale, neutral);
    }
    return sum;
}
fn mapping_of(material: GpuMaterial, s: Surface) -> Mapping {
    // The weights are only for a map from three sides, and nearly no pixel has one.
    if PLAIN_ONLY || (material.flags & MATERIAL_TRIPLANAR) == 0u { return Mapping(false, vec3<f32>(0.0), material.uv_scale); }
    var w = max(pow(abs(s.normal), vec3<f32>(8.0)), vec3<f32>(0.0));
    w = select(w, vec3<f32>(0.0), w <= vec3<f32>(0.01));
    return Mapping(true, w / (w.x + w.y + w.z), material.uv_scale);
}

const FLAT = vec4<f32>(0.5, 0.5, 1.0, 1.0);
/// Two channels are enough for a normal map. The third is what is left of the length.
fn tilt(texel: vec4<f32>, strength: f32) -> vec3<f32> {
    let xy = texel.xy * 2.0 - 1.0;
    return vec3<f32>(xy * strength, sqrt(max(1.0 - dot(xy, xy), 0.0)));
}
/// Bumps smaller than a pixel spread the light like a rougher surface. `kept` is what the cooked map has for how far the
/// normals of a texel point apart: one less the root of what their mean lacks to a length of 1 (Toksvig 2005).
/// Blocks miss a value by a step or so, which alone would take the shine off something polished. That much isn't counted, and
/// as it goes off the square nothing worth mentioning is missing from real bumps.
fn lost_bumps(kept: f32, strength: f32) -> f32 {
    const STEP = 1.5 / 255.0;
    return max((1.0 - kept) * (1.0 - kept) - STEP * STEP, 0.0) * strength * strength;
}
fn widened(roughness: f32, kept: f32, strength: f32) -> f32 {
    let lost = lost_bumps(kept, strength);
    let squared = roughness * roughness;
    return min(sqrt(sqrt(squared * squared + 2.0 * lost)), 1.0);
}
/// The roughness of a material with a normal map, of which the ORM map keeps in alpha what is lost from afar.
fn roughness_of(material: GpuMaterial, orm: vec4<f32>) -> f32 {
    return widened(material.roughness * orm.g, select(1.0, orm.a, has_map(material.normal_map)), material.normal_scale);
}
fn mapped_normal(material: GpuMaterial, m: Mapping, s: Surface) -> vec3<f32> {
    if !has_map(material.normal_map) { return s.normal; }
    let strength = material.normal_scale;
    if !m.triplanar {
        let t = tilt(sample_surface(NORMAL_MAP, material.normal_map, m, s, FLAT), strength);
        return normalize(s.tangent * t.x + s.bitangent * t.y + s.normal * t.z);
    }
    // Each side adds its tilt to the normal, in the plane that it is seen in.
    let p = s.position + view.camera_pos;
    let scale = m.scale * vec2<f32>(1.0, -1.0);
    var n = s.normal;
    if m.weights.x > 0.0 {
        let t = tilt(sample_map(NORMAL_MAP, material.normal_map, p.zy * scale, s.position_dx.zy * scale, s.position_dy.zy * scale, FLAT), strength);
        n += m.weights.x * vec3<f32>(0.0, t.y, t.x);
    }
    if m.weights.y > 0.0 {
        let t = tilt(sample_map(NORMAL_MAP, material.normal_map, p.xz * m.scale, s.position_dx.xz * m.scale, s.position_dy.xz * m.scale, FLAT), strength);
        n += m.weights.y * vec3<f32>(t.x, 0.0, -t.y);
    }
    if m.weights.z > 0.0 {
        let t = tilt(sample_map(NORMAL_MAP, material.normal_map, p.xy * scale, s.position_dx.xy * scale, s.position_dy.xy * scale, FLAT), strength);
        n += m.weights.z * vec3<f32>(t.x, t.y, 0.0);
    }
    return normalize(n);
}

fn emitted(material: GpuMaterial, m: Mapping, s: Surface) -> vec3<f32> {
    if all(material.emissive == vec3<f32>(0.0)) { return vec3<f32>(0.0); }
    // A map that hasn't arrived is dark. Most of an emissive map is, and white would flash.
    let absent = vec4<f32>(select(1.0, 0.0, (material.emissive_map & 0x8000u) != 0u));
    return material.emissive * sample_surface(COLOR_MAP, material.emissive_map, m, s, absent).rgb;
}

/// A pixel that a class has to shade. If it isn't `there`, nothing else counts.
struct Found { there: bool, pixel: vec2<u32>, material: u32, hit: Hit }
const TRIAL_PLANT_TILES = 1u;
fn is_of(material: u32, kind: u32) -> bool {
    let actual = materials[material].shader_class & 15u;
    return actual == kind || (TRIAL_PLANT_TILES != 0u && kind == STANDARD && actual == FOLIAGE);
}
fn find(group: vec3<u32>, local: vec2<u32>, kind: u32) -> Found {
    var none: Found;
    let list = select(kind, PLAIN_TILES, PLAIN_ONLY);
    let place = group.y * TILE_ROW + group.x;
    if place >= class_tiles[list * 4u + 3u] { return none; }
    let capacity = (arrayLength(&class_tiles) - CLASSES * 4u) / CLASSES;
    let tile = class_tiles[CLASSES * 4u + list * capacity + place];
    let pixel = vec2<u32>(tile & 0xffffu, tile >> 16u) * 8u + local;
    return find_pixel(pixel, kind);
}

fn find_pixel(pixel: vec2<u32>, kind: u32) -> Found {
    var none: Found;
    if any(pixel >= textureDimensions(visibility)) { return none; }
    let visible = textureLoad(visibility, pixel, 0).xy;
    if visible.x == 0u { return none; }
    let item = visible_clusters[visible.x - 1u];
    let data = cluster_data(item.cluster);
    let t = triangle(item.cluster, data, visible.y);
    let bricks = has_bricks(item.cluster);
    var number = 0u;
    if !bricks {
        number = material_of(item.instance, t.material_slot);
        if !is_of(number, kind) { return none; }
    }
    // Asked for in one place for both, because the compiled shader has all of it once for each place.
    let hit = hit_of(item, data, t, ndc_of(pixel));
    if bricks {
        // Each of its cells can have another material.
        number = material_of(item.instance, hit.material_slot);
        if !is_of(number, kind) { return none; }
    }
    return Found(true, pixel, number, hit);
}

/// Identical encoding for storage writes and raster color attachments.
struct PackedSurface {
    @location(0) color: vec4<f32>,
    @location(1) normal: u32,
    @location(2) parameters: vec4<f32>,
    @location(3) emission: vec4<f32>,
}
fn pack_surface(kind: u32, g: GBuffer, to_eye: vec3<f32>) -> PackedSurface {
    var light = g.emissive * view.glow.x;
    let coat = u32(clamp(g.coat_roughness, 0.0, 1.0) * 15.0 + 0.5);
    if kind == UNLIT {
        // Probes keep light for another exposure than today's.
        if coat == 0u || (view.flags & VIEW_OF_PROBE) != 0u { light += g.color; }
    } else if FIXED_SUN { light += fixed_sun(g, to_eye); }
    return PackedSurface(
        sqrt(clamp(vec4<f32>(g.color, g.metallic), vec4<f32>(0.0), vec4<f32>(1.0))),
        octahedral(g.normal),
        vec4<f32>(g.roughness, g.occlusion, g.clearcoat, f32(kind | (coat << 4u)) / 255.0),
        vec4<f32>(light, 1.0));
}

fn store_surface(pixel: vec2<u32>, value: PackedSurface) {
    textureStore(gb_color, pixel, value.color);
    textureStore(gb_normal, pixel, vec4<u32>(value.normal, 0u, 0u, 0u));
    textureStore(gb_params, pixel, value.parameters);
    textureStore(hdr, pixel, value.emission);
}

fn fill(pixel: vec2<u32>, kind: u32, g: GBuffer, to_eye: vec3<f32>) {
    store_surface(pixel, pack_surface(kind, g, to_eye));
}

/// The four samples partition the covered area. Use projected area to keep
/// one piece of stem from colouring the entire pixel when viewed from above.
struct BrickSample {
    color: vec3<f32>,
    normal: vec3<f32>,
    open: f32,
}

const TRIAL_FAR_CROWN = 0u;
fn brick_sample(h: Hit, s: Surface, primary: vec3<f32>, normal: vec3<f32>, plant: bool, filtered_leaf: vec4<f32>) -> BrickSample {
    let first = h.vertices.x;
    let m = instances[h.instance].world;
    let way = sight(h.world * h.lambda.value);
    let local = m[0].xyz * way.x + m[1].xyz * way.y + m[2].xyz * way.z;
    let slots = brick_look(h.cluster, h.data, first);
    let rounded = plant && TRIAL_CROWN_NORMALS != 0.0 && (view.flags & VIEW_LANDSCAPE_SKY) != 0u;
    let tint = instances[h.instance].tint;
    let dye = select(unpack4x8unorm(tint).rgb, vec3<f32>(1.0), tint == 0u);
    let words = attribute_words(h.cluster);
    let bits = headers[h.cluster].layout_bits;
    let painted = words - ((bits / CLUSTER_SWAYS) & 1u) - ((bits / CLUSTER_BONES) & 1u) * 2u > 2u;
    var sum = vec3<f32>(0.0);
    var facing = vec3<f32>(0.0);
    var open = 0.0;
    var area = 0.0;
    for (var i = 0u; i < 4u; i++) {
        let v = first + i;
        let n = normal_of(h.cluster, h.data, v);
        let projected = dot(local, n);
        // The projected area still sets the normal. Colour and shelter
        // belong to all four samples, including the ones seen edge on.
        let weight = select(abs(projected), 0.35 + 0.3 * abs(projected), rounded);
        // Turn two-sided samples towards the eye before averaging. Multiplying
        // by signed area both turns the normal and weights it by coverage.
        facing -= projected * n;
        var exposure = s.color.a;
        var color = primary;
        if v != h.look {
            if TRIAL_FAR_CROWN != 0u && filtered_leaf.w > 0.0 {
                color = filtered_leaf.rgb * dye;
            } else {
                let slot = slot_in(slots, v, h.material_slot);
                let mat = materials[material_of(h.instance, slot)];
                var other = s;
                other.uv = uv_of(h.cluster, h.data, v);
                other.material_slot = slot;
                color = mat.base_color.rgb * dye * sample_surface(COLOR_MAP, mat.base_color_map, mapping_of(mat, other), other, vec4<f32>(1.0)).rgb;
            }
            if painted {
                let paint = unpack4x8unorm(geometry_heap[attributes_at(h.cluster, h.data) + 2u + v * words]);
                color *= paint.rgb;
                exposure = paint.a;
            }
        }
        open += weight * exposure;
        sum += weight * color;
        area += weight;
    }
    if area <= 1.0e-6 { return BrickSample(primary, normal, s.color.a); }
    if !plant { return BrickSample(sum / area, normal, s.color.a); }
    let k = 1.0 / instances[h.instance].max_scale;
    let a = m[0].xyz * k;
    let b = m[1].xyz * k;
    let c = m[2].xyz * k;
    let cofactor = mat3x3<f32>(cross(b, c), cross(c, a), cross(a, b));
    let world = facing * cofactor;
    let oriented = select(world, -world, dot(world, way) > 0.0);
    let filtered = oriented / max(length(oriented), 1.0e-9);
    var result = BrickSample(sum / area, normalize(mix(normal, filtered, 0.8)), open / area);
    if rounded {
        // The lattice never moves with the wind. A brick keeps its tree
        // and its orientation as the wind blows it across the screen.
        let offset = h.local[0] - position(h.cluster, h.data, first);
        let rest = h.local * h.lambda.value - offset;
        let index = crown_at(instances[h.instance].mesh, rest.xz);
        if index != 0u {
            let profile = crowns.centres[index];
            let outward = (rest - profile.xyz) * vec3<f32>(1.0, profile.w, 1.0);
            let axis = outward * cofactor;
            let radial = axis / max(length(axis), 1.0e-6);
            // Interior leaves on the far side of a crown can be seen
            // through gaps. Keep their normal in the visible hemisphere.
            let front = radial - way * max(dot(radial, way), 0.0);
            let rounded_normal = mix(result.normal, front, 0.76);
            result.normal = rounded_normal / max(length(rounded_normal), 1.0e-6);
            let color = unpack4x8unorm(lane(crowns.colors[index >> 2u], index));
            result.color = mix(result.color, color.rgb * dye, 0.40);
            if TRIAL_CROWN_RELIEF != 0.0 && (tint >> 24u) < 128u {
                // The ellipsoid's gradient already includes (radius/depth)^2.
                // Its dot product with the offset gives distance squared in
                // units of the horizontal radius, even on a tall conifer.
                let radius = color.a * (255.0 / 8.0);
                let shell = dot(rest - profile.xyz, outward) / max(radius * radius, 0.0001);
                let outside = smoothstep(0.12, 0.96, shell);
                let upper = clamp(0.5 + 0.5 * radial.y, 0.0, 1.0);
                let exposed = outside * (0.52 + 0.48 * upper);
                // Once the crown spans only a few pixels, a single lit tip
                // should stand for the crown, not one fully exposed leaf.
                let clip = view.view_proj * vec4<f32>(s.position, 1.0);
                let projection = length(transpose(view.view_proj)[1].xyz) * view.viewport.y;
                let diameter = radius * projection / max(k * clip.w, 0.0001);
                let detail = smoothstep(2.0, 6.0, diameter);
                let mean = normalize(vec3<f32>(0.0, 0.48, 0.0) - way);
                let direction = mix(mean, result.normal, detail);
                result.normal = direction / max(length(direction), 1.0e-6);
                result.open = mix(0.56, result.open, detail);
                result.color = mix(color.rgb * dye, result.color, detail);
                result.color *= mix(1.0, 0.48 + 0.52 * mix(0.52, exposed, detail), distant_crown(s.position));
            }
        }
    }
    return result;
}


// A change of mineral follows the dip of the beds. The scan supplies
// the surface normal. Only the triangles can form a lip or a shadow.
fn bed_color(p: vec3<f32>, up: f32, pixel: f32) -> vec3<f32> {
    let q = vec2<f32>(0.8 * p.x - 0.6 * p.z, 0.6 * p.x + 0.8 * p.z);
    let region = patch_relief(q / 330.0).x;
    let wash = patch_relief((q + p.y * vec2<f32>(0.09, -0.13)) / 42.0).x;
    let level = p.y + 0.105 * p.x - 0.14 * p.z;
    let resolved = 1.0 - smoothstep(1.0, 6.0, pixel);
    let bed = resolved * patch_relief(vec2<f32>(q.y / 16.0, (level + 3.8 * wash) / 6.5)).x;
    let warm = smoothstep(-0.28, 0.31, wash + 0.63 * region + 0.62 * bed);
    let tint = mix(vec3<f32>(0.78, 0.84, 0.91), vec3<f32>(1.07, 0.89, 0.72), warm);
    let moss = smoothstep(0.53, 0.82, up) * smoothstep(0.21, 0.46, wash - region);
    return mix(tint, vec3<f32>(0.48, 0.61, 0.24), moss) * (1.0 + 0.52 * wash + 0.46 * region + 0.32 * bed);
}

const TRIAL_SHADE_FLOOR = 0u;

// The surface snapshot reads these bytes before water. Grass can
// replace a terrain pixel, so require the marker in both attachments.
fn material_count(pixel: vec2<u32>, kind: u32, record: vec4<u32>) {
    textureStore(gb_color, pixel, vec4<f32>(record) / 255.0);
    textureStore(gb_params, pixel, vec4<f32>(173.0, 91.0, 0.0, f32(kind)) / 255.0);
}

// Keep the normal and material class so a plain material still takes
// the usual visibility, shadow and G-buffer paths in the timing run.
const LIGHTNESS = vec3<f32>(0.2126, 0.7152, 0.0722);
/// How bright cards of hair are in a view that draws strands up to them, against the same color without strands.
const HAIR_CARDS = 0.68;
/// The mean color of a map, which its last mip is.
fn mean_of(handle: u32) -> vec3<f32> {
    return sample_map(COLOR_MAP, handle, vec2<f32>(0.5), vec2<f32>(1.0, 0.0), vec2<f32>(0.0, 1.0), vec4<f32>(1.0)).rgb;
}
/// A figure with another color of hair than its model has. `color` is that of a hair card, or of skin with painted hair on the scalp.
/// There the mean of the cards says what hair looks like, and the mean of the skin what doesn't.
fn dyed(material: GpuMaterial, instance: u32, color: vec3<f32>) -> vec3<f32> {
    let wanted = unpack4x8unorm(material.grid_major).rgb;
    let cards = ((instances[instance].flags >> INSTANCE_STRANDS_SHIFT) & 63u);
    if cards == 0u { return color; }
    let own = max(mean_of(materials[material_of(instance, cards - 1u)].base_color_map), vec3<f32>(1.0e-3));
    if (material.grid_major >> 24u) == 0u { return color * (wanted * wanted / own); }
    let light = dot(color, LIGHTNESS);
    let hair = dot(own, LIGHTNESS);
    // Skin in shadow, brows, nostrils and lips are dark too, but redder than the scalp. The brows keep their color.
    let redder = color.r * own.g / max(color.g * own.r, 1.0e-5);
    let share = (1.0 - smoothstep(1.2 * hair, dot(mean_of(material.base_color_map), LIGHTNESS), light)) * (1.0 - smoothstep(1.2, 1.5, redder));
    return max(color + share * (wanted * wanted * clamp(light / hair, 0.5, 1.5) - color), vec3<f32>(0.0));
}

fn grey(kind: u32, s: Surface) -> PackedSurface {
    var g: GBuffer;
    g.color = vec3<f32>(0.18);
    g.roughness = 1.0;
    g.normal = s.normal;
    g.occlusion = 1.0;
    return pack_surface(kind, g, s.to_eye);
}

fn grey_surface(pixel: vec2<u32>, kind: u32, s: Surface) {
    store_surface(pixel, grey(kind, s));
}

fn evaluate_surface(found: Found, dispatch: u32) -> PackedSurface {
    let material = materials[found.material];
    let leaf = TRIAL_PLANT_TILES != 0u && dispatch == STANDARD && (material.shader_class & 15u) == FOLIAGE;
    let kind = select(dispatch, FOLIAGE, leaf);
    var s = surface_of(found.hit);
    let brick = has_bricks(found.hit.cluster) && (kind == STANDARD || kind == FOLIAGE);
    if TRIAL_SHADE_FLOOR == 1u || (TRIAL_SHADE_FLOOR == 3u && brick) || (TRIAL_SHADE_FLOOR == 4u && !brick) {
        return grey(kind, s);
    }
    let plant = brick && TRIAL_PLANT_SKY != 0.0 && has_plant_sky(found.hit.instance);
    // A two-by-two footprint in the filtered leaf maps replaces four
    // reads only if all four have the same material. The vertex colours,
    // shelter, normal distribution and crown relief remain independent.
    var filtered_leaf = vec4<f32>(0.0);
    if TRIAL_FAR_CROWN != 0u && plant && kind == FOLIAGE && dot(s.position, s.position) > 2500.0 &&
        (view.flags & VIEW_LANDSCAPE_SKY) != 0u && (instances[s.instance].user & 0x3000u) != 0u {
        let h = found.hit;
        let slots = brick_look(h.cluster, h.data, h.vertices.x) >> 16u;
        if h.material_slot >= 16u || slots == h.material_slot * 0x1111u {
            let footprint = 1.0 + smoothstep(50.0, 100.0, length(s.position));
            s.uv_dx *= footprint;
            s.uv_dy *= footprint;
            filtered_leaf.w = 1.0;
        }
    }

    var g: GBuffer;
    g.normal = s.normal;
    g.occlusion = 1.0;
    var bumps = 0.0;
    if kind == PROTOTYPE {
        var place = s.position + view.camera_pos;
        var right = s.position_dx;
        var down = s.position_dy;
        var normal = s.normal;
        if (material.flags & MATERIAL_OWN_GRID) != 0u {
            // The axes of the block at their true length, so that the squares keep their metre.
            let m = instances[s.instance].world;
            let turn = transpose(mat3x3<f32>(normalize(vec3<f32>(m[0].x, m[1].x, m[2].x)),
                normalize(vec3<f32>(m[0].y, m[1].y, m[2].y)), normalize(vec3<f32>(m[0].z, m[1].z, m[2].z))));
            place = turn * (place - vec3<f32>(m[0].w, m[1].w, m[2].w));
            right = turn * right;
            down = turn * down;
            normal = turn * normal;
        }
        let p = prototype_surface(material, place, right, down, normal, s.normal.y);
        g.color = p.color * s.color.rgb;
        g.roughness = p.roughness;
        g.metallic = material.metallic;
        g.emissive = material.emissive;
    } else {
        let m = mapping_of(material, s);
        let albedo = sample_surface(COLOR_MAP, material.base_color_map, m, s, vec4<f32>(1.0)).rgb;
        g.color = material.base_color.rgb * s.color.rgb * albedo;
        if (material.flags & MATERIAL_DYED) != 0u { g.color = dyed(material, s.instance, g.color); }
        // Where cards take over from the strands they are as dark, because strands shade each other.
        if view.clouds.strands > 0.0 && ((instances[s.instance].flags >> INSTANCE_STRANDS_SHIFT) & 63u) == s.material_slot + 1u { g.color *= HAIR_CARDS; }
        if TRIAL_FAR_CROWN != 0u { filtered_leaf = vec4<f32>(material.base_color.rgb * albedo, filtered_leaf.w); }
        g.emissive = emitted(material, m, s);
        if kind != UNLIT {
            let orm = sample_surface(DATA_MAP, material.orm_map, m, s, vec4<f32>(1.0));
            g.occlusion = 1.0 + material.occlusion * (orm.r - 1.0);
            g.roughness = roughness_of(material, orm);
            bumps = lost_bumps(select(1.0, orm.a, has_map(material.normal_map)), material.normal_scale);
            g.metallic = material.metallic * orm.b;
            // A single leaf's tangent space does not describe an entire brick.
            if !plant { g.normal = mapped_normal(material, m, s); }
            // Resolve bark below the first texel of the trunk atlas. Only
            // opaque tree surfaces use this detail, never leaves or shrubs.
            if kind == STANDARD && !brick && !m.triplanar && has_plant_sky(s.instance)
                && (instances[s.instance].tint >> 24u) < 128u && dot(s.position, s.position) < 81.0
                && has_map(material.normal_map) && has_map(material.base_color_map) {
                let footprint = max(length(s.position_dx), length(s.position_dy));
                let weight = (1.0 - smoothstep(0.0016, 0.009, footprint)) *
                    (1.0 - smoothstep(4.0, 9.0, length(s.position)));
                if weight > 0.0 {
                    // Integer repeats preserve UV seams. Remove the local
                    // mean so the material retains its original reflectance.
                    let repeat = vec2<f32>(8.0, 5.0) * m.scale;
                    let uv = s.uv * repeat;
                    let dx = s.uv_dx * repeat;
                    let dy = s.uv_dy * repeat;
                    let pores = sample_map(COLOR_MAP, material.base_color_map, uv, dx, dy, vec4<f32>(1.0)).rgb;
                    let mean = sample_map(COLOR_MAP, material.base_color_map, uv, 9.0 * dx, 9.0 * dy, vec4<f32>(1.0)).rgb;
                    let contrast = clamp((pores - mean) / (mean + 0.035), vec3<f32>(-0.53), vec3<f32>(0.53));
                    g.color *= vec3<f32>(1.0) + (0.66 * weight) * contrast;
                    let grain = tilt(sample_map(NORMAL_MAP, material.normal_map, uv, dx, dy, FLAT), material.normal_scale);
                    g.normal = normalize(g.normal + (0.72 * weight) * (s.tangent * grain.x + s.bitangent * grain.y));
                }
            }
        } else if (material.flags & MATERIAL_SHOWN) != 0u { g.coat_roughness = 1.0 / 15.0; }
        if kind == CLEARCOAT {
            g.clearcoat = material.clearcoat;
            g.coat_roughness = material.clearcoat_roughness;
        }
        if kind == FOLIAGE { g.clearcoat = material.reserved.x; }
    }
    // Solid bark keeps its own material and normal. Crown colour and
    // the average sky exposure of leaves do not apply below the branches.
    let bark = plant && kind == STANDARD && material.alpha_cutoff <= 0.0
        && (instances[s.instance].tint >> 24u) < 128u;
    var branch = 0.0;
    if brick {
        let surface = brick_sample(found.hit, s, g.color, g.normal, plant && !bark, filtered_leaf);
        g.color = surface.color;
        g.normal = surface.normal;
        s.color.a = surface.open;
        if bark && TRIAL_BRANCH_LIGHT != 0.0 && TRIAL_CROWN_NORMALS != 0.0 &&
            (view.flags & VIEW_LANDSCAPE_SKY) != 0u && dot(s.position, s.position) > 256.0 {
            // A cell of solid wood can be inside a crown. Keep its normal
            // and the exposed trunk below the lowest branches.
            let h = found.hit;
            let offset = h.local[0] - position(h.cluster, h.data, h.vertices.x);
            let rest = h.local * h.lambda.value - offset;
            let index = crown_at(instances[s.instance].mesh, rest.xz);
            if index != 0u {
                let profile = crowns.centres[index];
                let leaf = unpack4x8unorm(lane(crowns.colors[index >> 2u], index));
                let radius = leaf.a * (255.0 / 8.0);
                let delta = rest - profile.xyz;
                let shell = dot(delta, delta * vec3<f32>(1.0, profile.w, 1.0)) / max(radius * radius, 0.0001);
                branch = distant_crown(s.position) * (1.0 - smoothstep(0.65, 1.15, shell));
                let cell = heap_vec4(lattice_of(h.cluster, h.data)).w * instances[s.instance].max_scale;
                let clip = view.view_proj * vec4<f32>(s.position, 1.0);
                let pixels = cell * length(transpose(view.view_proj)[1].xyz) * view.viewport.y / max(2.0 * clip.w, 0.0001);
                let tint = unpack4x8unorm(instances[s.instance].tint).rgb;
                let unresolved = 1.0 - smoothstep(1.0, 3.0, pixels);
                g.color = mix(g.color, leaf.rgb * tint, unresolved * branch) * (1.0 - 0.48 * branch);
                s.color.a = min(s.color.a, 1.0 - 0.70 * branch);
                g.roughness = max(g.roughness, 0.94 * branch);
            }
        }
    }
    let user = instances[s.instance].user;
    let outcrop = kind == STANDARD && ((user & 0xffff8000u) == 0x8000u || (user & 0xffff8000u) == 0x53548000u)
        && (instances[s.instance].flags & (INSTANCE_WHOLE | INSTANCE_PART)) == 0u;
    if outcrop {
        // A mossy stone scaled to a cliff block exposes bare mineral on
        // its sides. Preserve the texture's relief, but limit the moss to
        // sheltered upward faces instead of scaling the patch with the mesh.
        let world = instances[s.instance].world;
        let size = length(vec3<f32>(world[0].y, world[1].y, world[2].y));
        let face = smoothstep(1.25, 2.8, size);
        let moss = smoothstep(0.56, 0.98, s.normal.y) * (1.0 - smoothstep(1.2, 4.4, size));
        let stone = face * (1.0 - moss);
        let value = dot(g.color, vec3<f32>(0.2126, 0.7152, 0.0722));
        let mineral = 0.112 * value / (0.053 + value);
        if (user & 0x3000u) == 0u {
            // A solid scan and its host wall cut through the same beds.
            // Keep the scan's grain and part of the local mineral colour.
            let pixel = sqrt(length(cross(s.position_dx, s.position_dy)));
            // The local +Z of the scan is the wall normal. A flat spot
            // on a vertical wall cannot support a patch of turf.
            let plane = normalize(vec3<f32>(world[0].z, world[1].z, world[2].z));
            let shelter = smoothstep(0.7661, 0.86, plane.y);
            let host = bed_color(s.position + view.camera_pos, s.normal.y * shelter, pixel);
            let bare = vec3<f32>(g.color.r, min(g.color.g, max(g.color.r, g.color.b)), g.color.b);
            g.color = mix(mix(bare, g.color, shelter), mineral * host, 0.60);
        } else {
            g.color = mix(g.color, vec3<f32>(mineral), stone);
        }
        g.roughness = max(g.roughness, 0.88 * stone);
        g.metallic *= 1.0 - stone;
    }
    let sky = plant_visibility(found.hit, s);
    // The ambient light passes through leaves. Geometric cover still determines the direct sun.
    var transmitted = sky;
    if (view.flags & VIEW_CANOPY_LIGHT) != 0u && has_plant_sky(found.hit.instance) {
        let alpha = instances[found.hit.instance].tint >> 24u;
        let density = stand_density(alpha);
        if alpha >= 128u {
            // Even the tips of a shrub lie below the neighbouring trees.
            transmitted = min(sky, stand_sky(density));
            if TRIAL_MEADOW_STRAW != 0u {
                // Light green ground cover in the open turns to straw.
                // Keep the energy of the original leaf and leave trees alone.
                let leaf_y = dot(g.color, vec3<f32>(0.2126, 0.7152, 0.0722));
                let green = smoothstep(0.01, 0.09, g.color.g - max(g.color.r, g.color.b));
                let warm = mix(g.color, vec3<f32>(leaf_y * 1.17, leaf_y * 0.98, leaf_y * 0.70),
                               green * (0.52 - 0.29 * density));
                g.color = warm;
            }
        } else if sky < 1.0 {
            // A trunk has its own crown even on the edge of a stand.
            transmitted = max(pow(sky, 1.0 - LEAF_TRANSMISSION), stand_sky(mix(0.55, 1.0, density)));
        }
    }
    if TRIAL_CROWN_NORMALS != 0.0 && (view.flags & VIEW_LANDSCAPE_SKY) != 0u && has_plant_sky(s.instance) {
        let surface = (instances[s.instance].user & 16384u) != 0u;
        if kind == FOLIAGE || surface || (brick && !bark) {
            // The outer layer is a mix of leaves and gaps. Light travelling
            // farther into the crown crosses more leaves before it escapes.
            let cover = mix(0.54, 0.89, sqrt(sky));
            let tint = vec3<f32>(1.0, 1.0, 0.64);
            g.color *= tint * cover;
            if TRIAL_CROWN_RELIEF != 0.0 && (surface || (instances[s.instance].tint >> 24u) < 128u) {
                // The brick normal or the slope of a canopy patch faces the
                // sun. The sky fraction records the leaves above this one.
                // A whole patch transmits less than a single backlit leaf.
                let far = distant_crown(s.position);
                let edge = sqrt(sky);
                let value = dot(g.color, vec3<f32>(0.2126, 0.7152, 0.0722));
                let scattered = mix(g.color * vec3<f32>(0.86, 0.80, 1.23), vec3<f32>(value), 0.11);
                g.color = mix(g.color, scattered * (0.65 + 0.35 * edge), far);
                if kind == FOLIAGE { g.clearcoat *= mix(1.0, 0.23 + 0.55 * edge, far); }
            }
            g.roughness = max(g.roughness, 0.90);
            g.metallic = 0.0;
            if kind == FOLIAGE {
                // A brick contains many orientations. A single bright sky
                // reflection cannot represent their combined response.
                g.coat_roughness = select(0.76, 1.0, brick);
                if TRIAL_CROWN_FILL != 0.0 && (view.flags & VIEW_CANOPY_LIGHT) != 0u
                    && (instances[s.instance].tint >> 24u) < 128u {
                    // Only the sky behind a nearby leaf lights its underside.
                    // The distant crown model already averages its lit faces.
                    let near = 1.0 - distant_crown(s.position);
                    let above = smoothstep(-0.16, 0.38, -s.to_eye.y);
                    let share = near * above;
                    // At optical depth d the open fraction T is exp(-d).
                    // Neighbouring leaves half way to the sky see sqrt(T).
                    // They return light through the gaps along shorter paths.
                    // Preserve the dark core, material occlusion and contact.
                    let halfway = sqrt(transmitted);
                    let side = sqrt(halfway);
                    let return_light = mix(halfway, side, 0.36);
                    transmitted = mix(transmitted, return_light, share);
                    // Reduce the green peak in linear light. A little of the
                    // reflected sky comes through with the leaf's own colour.
                    let value = dot(g.color, vec3<f32>(0.2126, 0.7152, 0.0722));
                    let soft = mix(g.color * vec3<f32>(0.78, 0.83, 1.03), vec3<f32>(value), 0.045);
                    g.color = mix(g.color, soft, share);
                    g.clearcoat *= 1.0 - 0.22 * share;
                }
            }
        }
    }
    g.occlusion *= transmitted;
    // Standard materials have no clearcoat. Keep the shelter of a streamed
    // crown here so terrain and buildings never receive its self-shadow.
    if kind == STANDARD && TRIAL_PLANT_SKY != 0.0 && has_plant_sky(found.hit.instance) {
        g.coat_roughness = 1.0 - sky;
        if TRIAL_CROWN_NORMALS != 0.0 && (view.flags & VIEW_LANDSCAPE_SKY) != 0u {
            // Three bits for shadow depth and one for an unresolved
            // crown. Bark keeps its sky reflection at close range.
            let bulk = (brick && !bark) || branch > 0.5 || (instances[s.instance].user & 16384u) != 0u;
            g.coat_roughness = (round((1.0 - sky) * 7.0) + select(0.0, 8.0, bulk)) / 15.0;
        }
    }
    var result = pack_surface(kind, weathered(kind, g, s, soaks(material, g.roughness), bumps, dry_inside(material)), s.to_eye);
    if TRIAL_SHADE_FLOOR == 2u {
        result.color = vec4<f32>(vec4<u32>(u32(brick), u32(plant), u32(outcrop), 221u)) / 255.0;
        result.parameters = vec4<f32>(173.0, 91.0, 0.0, f32(kind)) / 255.0;
    }
    return result;
}

fn shade(group: vec3<u32>, local: vec2<u32>, dispatch: u32) {
    let found = find(group, local, dispatch);
    if found.there {
        store_surface(found.pixel, evaluate_surface(found, dispatch));
    }
}

@vertex
fn vs_material(@builtin(vertex_index) index: u32) -> @builtin(position) vec4<f32> {
    let xy = vec2<f32>(f32((index << 1u) & 2u), f32(index & 2u));
    return vec4<f32>(xy * 2.0 - 1.0, 0.0, 1.0);
}

// Keep the exact triangle and the same analytical gradients as the compute
// path, including when adjacent fragments belong to unrelated triangles.
@fragment
fn fs_material(@builtin(position) at: vec4<f32>) -> PackedSurface {
    let found = find_pixel(vec2<u32>(at.xy), STANDARD);
    if !found.there { discard; }
    return evaluate_surface(found, STANDARD);
}

@compute @workgroup_size(8, 8)
fn cs_shade_standard(@builtin(workgroup_id) group: vec3<u32>, @builtin(local_invocation_id) local: vec3<u32>) {
    shade(group, local.xy, STANDARD);
}
/// With `PLAIN_ONLY`.
@compute @workgroup_size(8, 8)
fn cs_shade_plain(@builtin(workgroup_id) group: vec3<u32>, @builtin(local_invocation_id) local: vec3<u32>) {
    shade(group, local.xy, STANDARD);
}
@compute @workgroup_size(8, 8)
fn cs_shade_prototype(@builtin(workgroup_id) group: vec3<u32>, @builtin(local_invocation_id) local: vec3<u32>) {
    shade(group, local.xy, PROTOTYPE);
}
@compute @workgroup_size(8, 8)
fn cs_shade_clearcoat(@builtin(workgroup_id) group: vec3<u32>, @builtin(local_invocation_id) local: vec3<u32>) {
    shade(group, local.xy, CLEARCOAT);
}
@compute @workgroup_size(8, 8)
fn cs_shade_unlit(@builtin(workgroup_id) group: vec3<u32>, @builtin(local_invocation_id) local: vec3<u32>) {
    shade(group, local.xy, UNLIT);
}
@compute @workgroup_size(8, 8)
fn cs_shade_foliage(@builtin(workgroup_id) group: vec3<u32>, @builtin(local_invocation_id) local: vec3<u32>) {
    shade(group, local.xy, FOLIAGE);
}

@compute @workgroup_size(8, 8)
fn cs_motion(@builtin(global_invocation_id) id: vec3<u32>) {
    let pixel = id.xy;
    if any(pixel >= textureDimensions(visibility)) { return; }
    textureStore(motion, pixel, vec4<u32>(moved_at(pixel, textureLoad(visibility, pixel, 0).xy), 0u, 0u, 0u));
}
