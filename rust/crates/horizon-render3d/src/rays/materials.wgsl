// A diffuse bounce can use a broad albedo footprint. A bulb cannot lend
// its emission to its housing. Store a small linear emission map after
// the ordinary two-vector responses for materials that have one.
@group(0) @binding(0) var<storage,read> surfaces: array<GpuMaterial>;
@group(0) @binding(1) var<storage,read_write> responses: array<vec4<u32>>;
@group(1) @binding(0) var color_0: texture_2d_array<f32>;
@group(1) @binding(1) var color_1: texture_2d_array<f32>;
@group(1) @binding(2) var color_2: texture_2d_array<f32>;
@group(1) @binding(3) var color_3: texture_2d_array<f32>;
@group(1) @binding(4) var orm_0: texture_2d_array<f32>;
@group(1) @binding(5) var orm_1: texture_2d_array<f32>;
@group(1) @binding(6) var orm_2: texture_2d_array<f32>;
@group(1) @binding(7) var orm_3: texture_2d_array<f32>;
@group(1) @binding(12) var linear: sampler;
@group(1) @binding(13) var<uniform> ready: array<vec4<u32>,121>;

fn response_at(handle: u32, neutral: vec3<f32>, uv: vec2<f32>, lod: f32) -> vec3<f32> {
    let layer = handle & 2047u;
    let kind = (handle >> 11u) & 15u;
    if (handle & 32768u) == 0u || layer >= 256u || kind >= 8u { return neutral; }
    let bit = kind*256u + layer;
    if ((lane(ready[bit >> 7u],bit >> 5u) >> (bit & 31u)) & 1u) == 0u { return neutral; }
    switch kind {
        case 0u: { return textureSampleLevel(color_0,linear,uv,layer,lod).rgb; }
        case 1u: { return textureSampleLevel(color_1,linear,uv,layer,lod).rgb; }
        case 2u: { return textureSampleLevel(color_2,linear,uv,layer,lod).rgb; }
        case 3u: { return textureSampleLevel(color_3,linear,uv,layer,lod).rgb; }
        case 4u: { return textureSampleLevel(orm_0,linear,uv,layer,lod).rgb; }
        case 5u: { return textureSampleLevel(orm_1,linear,uv,layer,lod).rgb; }
        case 6u: { return textureSampleLevel(orm_2,linear,uv,layer,lod).rgb; }
        default: { return textureSampleLevel(orm_3,linear,uv,layer,lod).rgb; }
    }
}

fn average(handle: u32, neutral: vec3<f32>) -> vec3<f32> {
    return response_at(handle, neutral, vec2<f32>(0.5), 16.0);
}

@compute @workgroup_size(64)
fn responses_for_rays(@builtin(workgroup_id) group: vec3<u32>, @builtin(local_invocation_index) lane_id: u32) {
    let i = group.x + group.y * 32768u;
    if i >= arrayLength(&surfaces) { return; }
    let m = surfaces[i];
    let mapped = (m.emissive_map & 32768u) != 0u && any(m.emissive > vec3<f32>(0.0));
    let first = 2u * arrayLength(&surfaces) + 64u * i;
    let store_mask = mapped && first + 64u <= arrayLength(&responses);
    if lane_id == 0u {
        let base = m.base_color.rgb * average(m.base_color_map,vec3<f32>(1.0));
        let metal = m.metallic * average(m.orm_map,vec3<f32>(1.0)).b;
        var glow = m.emissive;
        if mapped && !store_mask { glow *= average(m.emissive_map,vec3<f32>(0.0)); }
        let uv = pack2x16float(m.uv_scale);
        responses[2u*i] = vec4<u32>(bitcast<vec3<u32>>(base * (1.0 - metal)),uv);
        responses[2u*i+1u] = vec4<u32>(bitcast<vec3<u32>>(glow),select(0u,first*16u,store_mask));
    }
    if store_mask {
        // Each lane fills four neighbours. Sample the source mip belonging
        // to this footprint, not the brightest level or the final 1x1.
        let dimension_class = (m.emissive_map >> 11u) & 15u;
        var width = 16u;
        switch dimension_class {
            case 0u: { width = textureDimensions(color_0,0).x; }
            case 1u: { width = textureDimensions(color_1,0).x; }
            case 2u: { width = textureDimensions(color_2,0).x; }
            default: { width = textureDimensions(color_3,0).x; }
        }
        let lod = max(log2(f32(width)) - 4.0, 0.0);
        var values = vec4<u32>(0u);
        for (var j = 0u; j < 4u; j++) {
            let at = vec2<u32>((lane_id % 4u) * 4u + j,lane_id / 4u);
            let uv = (vec2<f32>(at) + 0.5) / 16.0;
            let rgb = response_at(m.emissive_map, vec3<f32>(0.0), uv, lod);
            values[j] = pack4x8unorm(vec4<f32>(rgb,1.0));
        }
        responses[first + lane_id] = values;
    }
}
