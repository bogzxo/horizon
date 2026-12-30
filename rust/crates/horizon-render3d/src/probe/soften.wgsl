// soften.wgsl (reflections): softens the edge between what the rays found and where they found nothing. A rough surface mirrors
// all that lies within a cone, so such an edge is as wide on it as the cone where it meets the thing. One ray a pixel makes a line
// of it, which looks like a cut in the surface.
//
// The share is averaged, and beyond the edge the light too. Where a ray found something its own light stays, so that what a surface
// mirrors keeps its shapes up to the edge. Places where all rays around found something, or none did, stay as they are. Goes after
// common.wgsl.
@group(0) @binding(0) var<uniform> view: GpuView;
@group(0) @binding(1) var depth: texture_depth_2d;
@group(0) @binding(2) var gb_normal: texture_2d<u32>;
@group(0) @binding(3) var gb_params: texture_2d<f32>;
/// What `cs_reflect` left.
@group(0) @binding(4) var sharp: texture_2d<f32>;
/// `spreads` of reflect.wgsl.
@group(0) @binding(5) var spreads: texture_2d<f32>;
@group(0) @binding(6) var linear: sampler;
@group(0) @binding(7) var reflections: texture_storage_2d<rgba16float, write>;

/// Smoother surfaces keep sharp edges, puddles with rain on them too, and from the second one on the edge has its whole width.
const SOFT_FROM = 0.22;
const SOFT_TO = 0.3;
/// `ROUGH_TO` of reflect.wgsl. Rougher ones follow no ray.
const NO_RAYS = 0.4;
/// Pixels. A tile knows of edges in the tiles beside it, and not further away.
const WIDEST = 16.0;
const CLASS_FOLIAGE = 5u;

fn faces(pixel: vec2<u32>) -> vec3<f32> {
    let folded = unpack2x16snorm(textureLoad(gb_normal, pixel, 0).x);
    var n = vec3<f32>(folded, 1.0 - abs(folded.x) - abs(folded.y));
    n -= vec3<f32>(select(vec2<f32>(-1.0), vec2<f32>(1.0), n.xy >= vec2<f32>(0.0)) * max(-n.z, 0.0), 0.0);
    return normalize(n);
}
fn stands_at(pixel: vec2<u32>, z: f32) -> vec3<f32> {
    let ndc = (vec2<f32>(pixel) + 0.5) * view.viewport.zw * vec2<f32>(2.0, -2.0) + vec2<f32>(-1.0, 1.0);
    let at = view.inv_view_proj * vec4<f32>(ndc, z, 1.0);
    return at.xyz / at.w;
}

/// Pixels over which the edge near a pixel is spread, 0 where there is none.
fn spread_at(pixel: vec2<u32>, roughness: f32) -> f32 {
    let tile = 8.0 / (vec2<f32>(textureDimensions(spreads)) * 8.0);
    let at = (vec2<f32>(pixel) + 0.5) / 8.0 * tile;
    // Between the tiles it changes smoothly, or the tiles would show.
    var most = textureSampleLevel(spreads, linear, at, 0.0).xyz;
    most = max(most, textureSampleLevel(spreads, linear, at + vec2<f32>(tile.x, 0.0), 0.0).xyz);
    most = max(most, textureSampleLevel(spreads, linear, at - vec2<f32>(tile.x, 0.0), 0.0).xyz);
    most = max(most, textureSampleLevel(spreads, linear, at + vec2<f32>(0.0, tile.y), 0.0).xyz);
    most = max(most, textureSampleLevel(spreads, linear, at - vec2<f32>(0.0, tile.y), 0.0).xyz);
    let differ = smoothstep(0.1, 0.4, most.y + most.z - 1.0);
    return min(roughness * roughness * most.x, WIDEST) * differ * smoothstep(SOFT_FROM, SOFT_TO, roughness);
}

fn softened(pixel: vec2<u32>) -> vec4<f32> {
    let own = textureLoad(sharp, pixel, 0);
    let params = textureLoad(gb_params, pixel, 0);
    let roughness = params.x;
    if roughness <= SOFT_FROM || roughness >= NO_RAYS || (u32(params.a * 255.0 + 0.5) & 15u) == CLASS_FOLIAGE { return own; }
    let z = textureLoad(depth, pixel, 0);
    if z <= 0.0 { return own; }
    let spread = spread_at(pixel, roughness);
    if spread < 1.0 { return own; }
    let n = faces(pixel);
    let p = stands_at(pixel, z);
    let most = vec2<i32>(view.viewport.xy) - 1;
    var sum = own;
    var total = 1.0;
    // Around in a spiral, each step by the golden angle, so that no two lie in a line.
    var way = vec2<f32>(1.0, 0.0);
    for (var i = 0u; i < 12u; i++) {
        way = vec2<f32>(dot(way, vec2<f32>(-0.737369, -0.675490)), dot(way, vec2<f32>(0.675490, -0.737369)));
        let far = sqrt((f32(i) + 0.5) / 12.0);
        let other = vec2<u32>(clamp(vec2<i32>(pixel) + vec2<i32>(round(way * far * spread)), vec2<i32>(0), most));
        let other_z = textureLoad(depth, other, 0);
        if other_z <= 0.0 { continue; }
        // The same surface, as the light of another one belongs to other ways.
        let off = abs(dot(stands_at(other, other_z) - p, n));
        var weight = 1.0 - smoothstep(0.01, 0.03, off / max(length(p), 0.01));
        weight *= smoothstep(0.8, 0.95, dot(faces(other), n));
        weight *= 1.0 - smoothstep(0.05, 0.15, abs(textureLoad(gb_params, other, 0).x - roughness));
        weight *= 1.0 - 0.6 * far * far;
        sum += textureLoad(sharp, other, 0) * weight;
        total += weight;
    }
    if sum.a <= 0.0 { return own; }
    let share = sum.a / total;
    // The more of its own light a pixel has, compared with those around, the less it takes of theirs.
    let light = mix(sum.rgb / sum.a, own.rgb / max(own.a, 1.0e-4), saturate(own.a / share));
    return vec4<f32>(light * share, share);
}

@compute @workgroup_size(8, 8)
fn cs_soften(@builtin(global_invocation_id) id: vec3<u32>) {
    if all(id.xy < textureDimensions(reflections)) { textureStore(reflections, id.xy, softened(id.xy)); }
}
