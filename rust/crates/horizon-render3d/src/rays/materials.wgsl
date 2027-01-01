// A diffuse ray footprint is normally much larger than a texel. Evaluate
// the last mip once per material, rather than fetching a full material at
// each ray hit. Match the neutral values and residency bits in resolve.wgsl.
struct Response { diffuse: vec4<f32>, emission: vec4<f32> }
@group(0) @binding(0) var<storage,read> surfaces: array<GpuMaterial>;
@group(0) @binding(1) var<storage,read_write> responses: array<Response>;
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

fn average(handle: u32, neutral: vec3<f32>) -> vec3<f32> {
    let layer = handle & 2047u;
    let kind = (handle >> 11u) & 15u;
    if (handle & 32768u) == 0u || layer >= 256u || kind >= 8u { return neutral; }
    let bit = kind*256u + layer;
    if ((lane(ready[bit >> 7u],bit >> 5u) >> (bit & 31u)) & 1u) == 0u { return neutral; }
    let uv = vec2<f32>(0.5);
    switch kind {
        case 0u: { return textureSampleLevel(color_0,linear,uv,layer,16.0).rgb; }
        case 1u: { return textureSampleLevel(color_1,linear,uv,layer,16.0).rgb; }
        case 2u: { return textureSampleLevel(color_2,linear,uv,layer,16.0).rgb; }
        case 3u: { return textureSampleLevel(color_3,linear,uv,layer,16.0).rgb; }
        case 4u: { return textureSampleLevel(orm_0,linear,uv,layer,16.0).rgb; }
        case 5u: { return textureSampleLevel(orm_1,linear,uv,layer,16.0).rgb; }
        case 6u: { return textureSampleLevel(orm_2,linear,uv,layer,16.0).rgb; }
        default: { return textureSampleLevel(orm_3,linear,uv,layer,16.0).rgb; }
    }
}

@compute @workgroup_size(64)
fn responses_for_rays(@builtin(global_invocation_id) id: vec3<u32>) {
    let i = id.x;
    if i >= arrayLength(&responses) { return; }
    let m = surfaces[i];
    let base = m.base_color.rgb * average(m.base_color_map,vec3<f32>(1.0));
    let metal = m.metallic * average(m.orm_map,vec3<f32>(1.0)).b;
    let absent = vec3<f32>(select(1.0,0.0,(m.emissive_map & 32768u) != 0u));
    let glow = m.emissive * average(m.emissive_map,absent);
    responses[i] = Response(vec4<f32>(base * (1.0 - metal),1.0),vec4<f32>(glow,0.0));
}
