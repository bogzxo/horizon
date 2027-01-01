// A screen hit can cover part of a lobe. Fill only the part it could not
// see, with the closest surface along the same direction in the full scene.
struct ReflectedLight {
    sun: vec3<f32>, reach: f32,
    sunlight: vec3<f32>, count: u32,
    ambient: vec3<f32>, padding: u32,
}
@group(1) @binding(0) var geometry: acceleration_structure;
@group(1) @binding(1) var<uniform> reflected_light: ReflectedLight;
@group(1) @binding(2) var<storage,read> hit_table: array<u32>;
@group(1) @binding(3) var<storage,read> ray_instances: array<GpuInstance>;
@group(1) @binding(4) var<storage,read> ray_slots: array<u32>;
@group(1) @binding(5) var<storage,read> ray_materials: array<GpuMaterial>;
@group(1) @binding(6) var<storage,read> ray_lamps: array<GpuLight>;
@group(1) @binding(7) var specular_raw: texture_storage_2d<rgba16float,write>;
@group(1) @binding(8) var specular_distance: texture_storage_2d<r32float,write>;

fn store_reflection(pixel: vec2<u32>, light: vec4<f32>) {
    textureStore(specular_raw, pixel, light);
    textureStore(specular_distance, pixel, vec4<f32>(hit_distance,0,0,0));
}

@group(2) @binding(0) var color_0: texture_2d_array<f32>;
@group(2) @binding(1) var color_1: texture_2d_array<f32>;
@group(2) @binding(2) var color_2: texture_2d_array<f32>;
@group(2) @binding(3) var color_3: texture_2d_array<f32>;
@group(2) @binding(12) var map_sampler: sampler;
@group(2) @binding(13) var<uniform> resident: array<vec4<u32>,121>;

fn reflected_color(map: u32, uv: vec2<f32>, footprint: f32, neutral: vec3<f32>) -> vec3<f32> {
    if (map & 32768u) == 0u { return vec3<f32>(1.0); }
    let layer = map & 2047u;
    let pool = (map >> 11u) & 15u;
    if layer >= 256u || pool >= 4u { return neutral; }
    let bit = pool * 256u + layer;
    if ((lane(resident[bit >> 7u],bit >> 5u) >> (bit & 31u)) & 1u) == 0u { return neutral; }
    // LOD grows with the ray cone. Texture pools start at 512 texels.
    let lod = max(log2(footprint * 512.0) + f32(pool), 0.0);
    switch pool {
        case 0u: { return textureSampleLevel(color_0,map_sampler,uv,layer,lod).rgb; }
        case 1u: { return textureSampleLevel(color_1,map_sampler,uv,layer,lod).rgb; }
        case 2u: { return textureSampleLevel(color_2,map_sampler,uv,layer,lod).rgb; }
        default: { return textureSampleLevel(color_3,map_sampler,uv,layer,lod).rgb; }
    }
}

fn sees_light(origin: vec3<f32>, dir: vec3<f32>, far: f32) -> bool {
    if far <= 0.002 { return true; }
    var q: ray_query;
    rayQueryInitialize(&q,geometry,RayDesc(5u,1u,0.001,far - 0.001,origin,dir));
    let pending = rayQueryProceed(&q);
    return !pending && rayQueryGetCommittedIntersection(&q).kind == 0u;
}

// Deterministic direct light for a specular hit, with a bounded number of
// shadow rays. Search a fixed light list, independent of screen tile culling.
fn hit_lighting(rel: vec3<f32>, face: vec3<f32>) -> vec3<f32> {
    let origin = view.camera_pos + (rel + face * 0.002);
    var lux = reflected_light.ambient;
    let cosine = dot(face,reflected_light.sun);
    if cosine > 0.0 && any(reflected_light.sunlight > vec3<f32>(0.0)) {
        if sees_light(origin,reflected_light.sun,reflected_light.reach) {
            lux += reflected_light.sunlight * cosine;
        }
    }
    var best = vec3<f32>(0.0);
    var power = 0.0;
    var to_light = vec3<f32>(0.0);
    var far = 0.0;
    let count = min(reflected_light.count,64u);
    for (var i = 0u; i < count; i++) {
        let lamp = ray_lamps[i];
        let delta = lamp.position - rel;
        let d2 = max(dot(delta,delta),1e-7);
        if d2 >= lamp.range*lamp.range || dot(face,delta) <= 0.0 { continue; }
        let dir = delta * inverseSqrt(d2);
        let ratio = d2 / (lamp.range * lamp.range);
        var falloff = (1.0-ratio*ratio)*(1.0-ratio*ratio) / max(d2,lamp.source_radius*lamp.source_radius);
        if lamp.kind == 1u {
            let cone = saturate((-dot(dir,lamp.direction)-lamp.cos_outer)/max(lamp.cos_inner-lamp.cos_outer,0.0001));
            falloff *= cone * cone;
        }
        let energy = lamp.color * (falloff * saturate(dot(dir,face)));
        let y = dot(energy,LUMA);
        if y > power {
            power = y;
            best = energy;
            to_light = dir;
            far = sqrt(d2);
        }
    }
    if power > 0.0 {
        if sees_light(origin,to_light,far) { lux += best; }
    }
    return lux;
}

fn continue_reflection(light: vec4<f32>, p: vec3<f32>, n: vec3<f32>, way: vec3<f32>, roughness: f32) -> vec4<f32> {
    let need = 1.0 - smoothstep(ROUGH_FROM,ROUGH_TO,roughness) - light.a;
    if need <= 0.005 || dot(n,way) <= 0.0 { return light; }
    let distance = length(p);
    if distance >= reflected_light.reach { return light; }
    let bias = max(0.001, 0.5 * distance * view.viewport.w);
    let origin = p + n * bias;
    var q: ray_query;
    // Mask 2 is the visible world. Mask 1 is reserved for shadow queries.
    rayQueryInitialize(&q,geometry,RayDesc(1u,2u,bias,reflected_light.reach,view.camera_pos+origin,way));
    let pending = rayQueryProceed(&q);
    let hit = rayQueryGetCommittedIntersection(&q);
    if pending || hit.kind == 0u { return light; }
    let start = 2u * (hit_table[hit.instance_index] + hit.primitive_index);
    let packed = hit_table[start + 1u];
    let slot = ray_instances[hit.instance_custom_data].material_base + (packed & 255u);
    let m = ray_materials[ray_slots[slot]];
    var uv = vec2<f32>(0.0);
    let offset = packed >> 8u;
    if offset != 0u {
        let i = start + offset;
        let a = unpack2x16float(hit_table[i]);
        let b = unpack2x16float(hit_table[i+1u]);
        let c = unpack2x16float(hit_table[i+2u]);
        uv = (a + (b-a) * hit.barycentrics.x + (c-a) * hit.barycentrics.y) * m.uv_scale;
    }
    let folded = unpack2x16snorm(hit_table[start]);
    var local = vec3<f32>(folded, 1.0-abs(folded.x)-abs(folded.y));
    local -= vec3<f32>(select(vec2<f32>(-1.0),vec2<f32>(1.0),local.xy >= vec2<f32>(0.0)) * max(-local.z,0.0),0.0);
    let normal = normalize((local * hit.world_to_object).xyz);
    let face = select(normal,-normal,dot(normal,way)>0.0);
    let rel = origin + way * hit.t;
    let cone = max((distance + hit.t) * view.viewport.w, roughness * roughness * hit.t);
    let footprint = max(0.0001, 0.35 * cone * max(abs(m.uv_scale.x),abs(m.uv_scale.y)));
    let diffuse = m.base_color.rgb * (1.0 - m.metallic) * reflected_color(m.base_color_map,uv,footprint,vec3<f32>(1.0));
    let emission = m.emissive * view.glow.x * reflected_color(m.emissive_map,uv,footprint,vec3<f32>(0.0));
    var radiance = emission;
    if m.shader_class == CLASS_UNLIT {
        radiance += diffuse;
    } else if any(diffuse > vec3<f32>(0.0)) {
        radiance += diffuse * hit_lighting(rel,face) * 0.318309886;
    }
    if need >= light.a { hit_distance = hit.t; }
    let edge = max(distance, hit.t) / reflected_light.reach;
    let share = need * (1.0-smoothstep(0.85,1.0,edge));
    return light + vec4<f32>(clamp(radiance,vec3<f32>(0.0),vec3<f32>(60000.0))*share,share);
}
