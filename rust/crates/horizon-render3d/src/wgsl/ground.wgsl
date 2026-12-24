// ground.wgsl: up to four layers of ground on one mesh. Where two of them meet the higher one wins, so that sand and
// grass fill the joints between stones first. Goes after shade.wgsl, in a module of its own.
//
// Its GpuMaterial says something else than the others do:
//   base_color_map                    the mask: red, green and blue for layers 1 to 3, and what they leave for layer 0.
//                                     With MATERIAL_VERTEX_MASK in `flags` the colours of the vertices are it
//   uv_scale                          1 / metres that the mask covers along x and z of the instance
//   clearcoat, clearcoat_roughness    the middle of the mask, in metres from the instance along its x and z
//   metallic                          how hard the edges are, from 0 to 1
//   reserved                          the numbers of the layers in `materials`, and -1 for one that isn't there
// A layer is a material as others are, with 1 / metres of a repeat in `uv_scale`, its height in the alpha of the
// ORM map, and in `reserved.x` how much that counts.
const GROUND = 6u;
const MATERIAL_VERTEX_MASK = 8u;
/// A layer with less of the mask than this isn't there.
const TRACE = 0.004;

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

/// How much of each layer the mask has here. `Ground3D::frame` in Rust says the same for a brush.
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
    let painted = sample_map(material.base_color_map, clamp(uv, edge, 1.0 - edge), dx, dy, vec4<f32>(0.0)).rgb;
    return shares(painted);
}

@compute @workgroup_size(8, 8)
fn cs_shade_ground(@builtin(workgroup_id) group: vec3<u32>, @builtin(local_invocation_id) local: vec3<u32>) {
    let found = find(group, local.xy, GROUND);
    if !found.there { return; }
    let material = materials[found.material];
    let s = surface_at(found.visible, found.pixel);
    let word = instances[s.instance].tint;
    let tint = select(unpack4x8unorm(word).rgb, vec3<f32>(1.0), word == 0u);
    var share = mask_at(material, s, tint);
    let numbers = material.reserved;
    // What is painted with a layer that isn't there shows the base.
    let missing = numbers < vec4<f32>(0.0);
    share.x += dot(select(vec3<f32>(0.0), share.yzw, missing.yzw), vec3<f32>(1.0));
    share = select(share, vec4<f32>(0.0), vec4<bool>(false, missing.yzw));

    var orm: array<vec4<f32>, 4>;
    var score = vec4<f32>(-8.0);
    for (var i = 0u; i < 4u; i++) {
        if share[i] <= TRACE { continue; }
        if numbers[i] < 0.0 {
            orm[i] = vec4<f32>(1.0, 1.0, 0.0, 0.5);
            score[i] = share[i] + 0.5;
            continue;
        }
        let layer = materials[u32(numbers[i])];
        orm[i] = sample_surface(layer.orm_map, mapping_of(layer, s), s, vec4<f32>(1.0, 1.0, 0.0, 0.5));
        score[i] = share[i] + 0.5 + (orm[i].a - 0.5) * layer.reserved.x;
    }
    // Close by, one ends where the other begins. From afar a pixel has a bit of both, and a hard edge would flicker.
    let covers = max(length(s.position_dx), length(s.position_dy));
    let band = mix(mix(0.6, 0.04, saturate(material.metallic)), 0.6, smoothstep(0.02, 0.25, covers));
    let top = max(max(score.x, score.y), max(score.z, score.w));
    var part = max(score - (top - band), vec4<f32>(0.0)) * share;

    // Only the two that win are read. Between the second and the third there is hardly anything to see.
    var first = 0u;
    for (var i = 1u; i < 4u; i++) { if part[i] > part[first] { first = i; } }
    var second = select(0u, 1u, first == 0u);
    for (var i = 0u; i < 4u; i++) { if i != first && part[i] > part[second] { second = i; } }
    let much = part[second] / max(part[first] + part[second], 1e-6);
    var order = array<u32, 2>(first, second);
    var amount = array<f32, 2>(1.0 - much, much);

    var g: GBuffer;
    var normal = vec3<f32>(0.0);
    for (var i = 0u; i < 2u; i++) {
        let a = amount[i];
        if a <= 0.01 { continue; }
        let at = order[i];
        if numbers[at] < 0.0 {
            g.color += a * vec3<f32>(0.5);
            g.roughness += a;
            g.occlusion += a;
            normal += a * s.normal;
            continue;
        }
        let layer = materials[u32(numbers[at])];
        let m = mapping_of(layer, s);
        g.color += a * layer.base_color.rgb * sample_surface(layer.base_color_map, m, s, vec4<f32>(1.0)).rgb;
        g.occlusion += a * orm[at].r;
        g.roughness += a * layer.roughness * orm[at].g;
        g.metallic += a * layer.metallic * orm[at].b;
        normal += a * mapped_normal(layer, m, s);
    }
    g.color *= select(s.color.rgb, tint, (material.flags & MATERIAL_VERTEX_MASK) != 0u);
    g.normal = normalize(normal);
    fill(found.pixel, GROUND, g, s.to_eye);
}
