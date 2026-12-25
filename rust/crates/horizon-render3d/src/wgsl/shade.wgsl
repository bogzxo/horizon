// shade.wgsl: one shader a class from tiles to the G-buffer, and motion (plan sections 6.2 and 6.5).
//
// The G-buffer, for whoever reads it. Nothing is written where the visibility buffer shows the sky, so look at
// the depth first (0 is the sky).
//   gb_color   square roots of base colour (linear) and metallic: `let c = load(); c * c`
//   gb_normal  pack2x16snorm of the octahedral shading normal, read as `normal_of` in geometry.wgsl does
//   gb_params  roughness, occlusion, clearcoat (of foliage, how much light comes through), and `class | coat roughness << 4` in the 8 bits
//              of alpha (of foliage, how much of what it mirrors is lost in the shade of other leaves, which only grass sets)
//   hdr        emissive light, and all of the light of an unlit surface. 0 for the sky
@group(0) @binding(0) var<uniform> view: GpuView;
@group(0) @binding(1) var visibility: texture_2d<u32>;
@group(0) @binding(2) var gb_color: texture_storage_2d<rgba8unorm, write>;
@group(0) @binding(3) var gb_normal: texture_storage_2d<r32uint, write>;
@group(0) @binding(4) var gb_params: texture_storage_2d<rgba8unorm, write>;
@group(0) @binding(5) var hdr: texture_storage_2d<rgba16float, write>;
@group(0) @binding(6) var motion: texture_storage_2d<r32uint, write>;
@group(2) @binding(2) var<storage, read> class_tiles: array<u32>;    // see classify.wgsl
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
fn sample_surface(handle: u32, m: Mapping, s: Surface, neutral: vec4<f32>) -> vec4<f32> {
    if !m.triplanar { return sample_map(handle, s.uv * m.scale, s.uv_dx * m.scale, s.uv_dy * m.scale, neutral); }
    if !has_map(handle) { return neutral; }
    let p = s.position + view.camera_pos;
    var sum = vec4<f32>(0.0);
    // v runs down an image and up a wall.
    let scale = m.scale * vec2<f32>(1.0, -1.0);
    if m.weights.x > 0.01 {
        sum += m.weights.x * sample_map(handle, p.zy * scale, s.position_dx.zy * scale, s.position_dy.zy * scale, neutral);
    }
    if m.weights.y > 0.01 {
        sum += m.weights.y * sample_map(handle, p.xz * m.scale, s.position_dx.xz * m.scale, s.position_dy.xz * m.scale, neutral);
    }
    if m.weights.z > 0.01 {
        sum += m.weights.z * sample_map(handle, p.xy * scale, s.position_dx.xy * scale, s.position_dy.xy * scale, neutral);
    }
    return sum;
}
fn mapping_of(material: GpuMaterial, s: Surface) -> Mapping {
    var w = max(pow(abs(s.normal), vec3<f32>(8.0)), vec3<f32>(0.0));
    w = select(w, vec3<f32>(0.0), w <= vec3<f32>(0.01));
    return Mapping(!PLAIN_ONLY && (material.flags & MATERIAL_TRIPLANAR) != 0u, w / (w.x + w.y + w.z), material.uv_scale);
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
fn widened(roughness: f32, kept: f32, strength: f32) -> f32 {
    const STEP = 1.5 / 255.0;
    let lost = max((1.0 - kept) * (1.0 - kept) - STEP * STEP, 0.0) * strength * strength;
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
        let t = tilt(sample_surface(material.normal_map, m, s, FLAT), strength);
        return normalize(s.tangent * t.x + s.bitangent * t.y + s.normal * t.z);
    }
    // Each side adds its tilt to the normal, in the plane that it is seen in.
    let p = s.position + view.camera_pos;
    let scale = m.scale * vec2<f32>(1.0, -1.0);
    var n = s.normal;
    if m.weights.x > 0.0 {
        let t = tilt(sample_map(material.normal_map, p.zy * scale, s.position_dx.zy * scale, s.position_dy.zy * scale, FLAT), strength);
        n += m.weights.x * vec3<f32>(0.0, t.y, t.x);
    }
    if m.weights.y > 0.0 {
        let t = tilt(sample_map(material.normal_map, p.xz * m.scale, s.position_dx.xz * m.scale, s.position_dy.xz * m.scale, FLAT), strength);
        n += m.weights.y * vec3<f32>(t.x, 0.0, -t.y);
    }
    if m.weights.z > 0.0 {
        let t = tilt(sample_map(material.normal_map, p.xy * scale, s.position_dx.xy * scale, s.position_dy.xy * scale, FLAT), strength);
        n += m.weights.z * vec3<f32>(t.x, t.y, 0.0);
    }
    return normalize(n);
}

fn emitted(material: GpuMaterial, m: Mapping, s: Surface) -> vec3<f32> {
    if all(material.emissive == vec3<f32>(0.0)) { return vec3<f32>(0.0); }
    // A map that hasn't arrived is dark. Most of an emissive map is, and white would flash.
    let absent = vec4<f32>(select(1.0, 0.0, (material.emissive_map & 0x8000u) != 0u));
    return material.emissive * sample_surface(material.emissive_map, m, s, absent).rgb;
}

/// A pixel that a class has to shade. If it isn't `there`, nothing else counts.
struct Found { there: bool, pixel: vec2<u32>, material: u32, hit: Hit }
fn is_of(material: u32, kind: u32) -> bool { return (materials[material].shader_class & 15u) == kind; }
fn find(group: vec3<u32>, local: vec2<u32>, kind: u32) -> Found {
    var none: Found;
    let list = select(kind, PLAIN_TILES, PLAIN_ONLY);
    let place = group.y * TILE_ROW + group.x;
    if place >= class_tiles[list * 4u + 3u] { return none; }
    let capacity = (arrayLength(&class_tiles) - CLASSES * 4u) / CLASSES;
    let tile = class_tiles[CLASSES * 4u + list * capacity + place];
    let pixel = vec2<u32>(tile & 0xffffu, tile >> 16u) * 8u + local;
    if any(pixel >= textureDimensions(visibility)) { return none; }
    let visible = textureLoad(visibility, pixel, 0).xy;
    if visible.x == 0u { return none; }
    let item = visible_clusters[visible.x - 1u];
    let bricks = has_bricks(item.cluster);
    var number = 0u;
    if !bricks {
        number = material_of(item.instance, triangle(item.cluster, cluster_data(item.cluster), visible.y).material_slot);
        if !is_of(number, kind) { return none; }
    }
    // Asked for in one place for both, because the compiled shader has all of it once for each place.
    let hit = hit_at(visible, ndc_of(pixel));
    if bricks {
        // Each of its cells can have another material.
        number = material_of(item.instance, hit.material_slot);
        if !is_of(number, kind) { return none; }
    }
    return Found(true, pixel, number, hit);
}

/// Writes the G-buffer.
fn fill(pixel: vec2<u32>, kind: u32, g: GBuffer, to_eye: vec3<f32>) {
    var light = g.emissive;
    if kind == UNLIT { light += g.color; } else if FIXED_SUN { light += fixed_sun(g, to_eye); }
    let coat = u32(clamp(g.coat_roughness, 0.0, 1.0) * 15.0 + 0.5);
    textureStore(gb_color, pixel, sqrt(clamp(vec4<f32>(g.color, g.metallic), vec4<f32>(0.0), vec4<f32>(1.0))));
    textureStore(gb_normal, pixel, vec4<u32>(octahedral(g.normal), 0u, 0u, 0u));
    textureStore(gb_params, pixel, vec4<f32>(g.roughness, g.occlusion, g.clearcoat, f32(kind | (coat << 4u)) / 255.0));
    textureStore(hdr, pixel, vec4<f32>(light, 1.0));
}

fn shade(group: vec3<u32>, local: vec2<u32>, kind: u32) {
    let found = find(group, local, kind);
    if !found.there { return; }
    let material = materials[found.material];
    let s = surface_of(found.hit);

    var g: GBuffer;
    g.normal = s.normal;
    g.occlusion = 1.0;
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
        g.color = material.base_color.rgb * s.color.rgb * sample_surface(material.base_color_map, m, s, vec4<f32>(1.0)).rgb;
        g.emissive = emitted(material, m, s);
        if kind != UNLIT {
            let orm = sample_surface(material.orm_map, m, s, vec4<f32>(1.0));
            g.occlusion = 1.0 + material.occlusion * (orm.r - 1.0);
            g.roughness = roughness_of(material, orm);
            g.metallic = material.metallic * orm.b;
            g.normal = mapped_normal(material, m, s);
        }
        if kind == CLEARCOAT {
            g.clearcoat = material.clearcoat;
            g.coat_roughness = material.clearcoat_roughness;
        }
        if kind == FOLIAGE { g.clearcoat = material.reserved.x; }
    }
    fill(found.pixel, kind, g, s.to_eye);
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

/// Whether a cluster is where it was in the last frame. One with bones never is, because a figure that stays in its place moves
/// its arms and legs all the same.
fn stands(cluster: u32, instance: u32) -> bool {
    if sways(cluster, instance) || is_posed(cluster, instance) { return false; }
    let now = instances[instance].world;
    let before = instances[instance].prev_world;
    return all(now[0] == before[0]) && all(now[1] == before[1]) && all(now[2] == before[2]);
}
@group(0) @binding(9) var depth_map: texture_depth_2d;
@compute @workgroup_size(8, 8)
fn cs_motion(@builtin(global_invocation_id) id: vec3<u32>) {
    let pixel = id.xy;
    if any(pixel >= textureDimensions(visibility)) { return; }
    let visible = textureLoad(visibility, pixel, 0).xy;
    let ndc = ndc_of(pixel);
    var moved: vec2<f32>;
    if visible.x == 0u {
        // Infinitely far away in a perspective view, where w is 0 and only the camera's turn counts.
        let far = view.inv_view_proj * vec4<f32>(ndc, 0.0, 1.0);
        moved = motion_from(vec4<f32>(far.xyz + far.w * (view.camera_pos - view.prev_camera_pos), far.w), far);
    } else if stands(visible_clusters[visible.x - 1u].cluster, visible_clusters[visible.x - 1u].instance) {
        // Nearly everything. The depth knows the place, so the triangle need not be fetched again.
        let at = view.inv_view_proj * vec4<f32>(ndc, textureLoad(depth_map, pixel, 0), 1.0);
        let now = at.xyz / at.w;
        moved = motion_from(vec4<f32>(now + (view.camera_pos - view.prev_camera_pos), 1.0), vec4<f32>(now, 1.0));
    } else {
        moved = motion_of(place_at(visible, ndc));
    }
    textureStore(motion, pixel, vec4<u32>(pack2x16float(moved), 0u, 0u, 0u));
}
