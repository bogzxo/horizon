// Two edge-aware steps at ray resolution. Use the diffuse neighbourhood
// to bound individual paths before interpolation. Multiple hits on the
// same small emitter must not raise each other's limit.
struct Filter {
    phase: u32, history: u32, reach: f32, max_frames: u32,
    room: vec3<f32>, use_probes: u32,
}
@group(0) @binding(0) var<uniform> config: Filter;
@group(0) @binding(1) var depths: texture_depth_2d;
@group(0) @binding(2) var normals: texture_2d<u32>;
@group(0) @binding(3) var source: texture_2d<f32>;
@group(0) @binding(4) var result: texture_storage_2d<rgba16float,write>;
override STEP: u32 = 1u;

const SIDE = 12u;
var<workgroup> light: array<vec4<f32>,144>;
var<workgroup> face: array<vec4<f32>,144>;

fn unpack_normal(word: u32) -> vec3<f32> {
    let f = unpack2x16snorm(word);
    var n = vec3<f32>(f,1.0 - abs(f.x) - abs(f.y));
    let sign_xy = select(vec2<f32>(-1.0),vec2<f32>(1.0),f >= vec2<f32>(0.0));
    n -= vec3<f32>(sign_xy * max(-n.z,0.0),0.0);
    return normalize(n);
}
fn put(i: u32,group: vec2<u32>,size: vec2<u32>) {
    if i >= 144u { return; }
    let p = vec2<i32>(group * 8u + vec2<u32>(i%SIDE,i/SIDE)) - 2;
    if all(p >= vec2<i32>(0)) && all(p < vec2<i32>((size+1u)/2u)) {
        var raw = textureLoad(source,p,0);
        let shift = vec2<u32>(config.phase & 1u,(config.phase >> 1u) & 1u);
        let at = min(vec2<u32>(p)*2u+shift,size-1u);
        let normal = unpack_normal(textureLoad(normals,at,0).x);
        let z = textureLoad(depths,at,0);
        if raw.a > 1.0 { raw.a = 0.0; }
        light[i] = raw;
        face[i] = vec4<f32>(normal,select(z,0.0,raw.a < 0.0));
    } else {
        face[i] = vec4<f32>(0.0);
        light[i] = vec4<f32>(0.0);
    }
}

@compute @workgroup_size(8,8)
fn diffuse_filter(@builtin(global_invocation_id) id: vec3<u32>, @builtin(local_invocation_id) lane: vec3<u32>,
                  @builtin(local_invocation_index) index: u32, @builtin(workgroup_id) group: vec3<u32>) {
    let size = textureDimensions(depths);
    put(index,group.xy,size);
    put(index+64u,group.xy,size);
    put(index+128u,group.xy,size);
    workgroupBarrier();
    if any(id.xy >= (size+1u)/2u) { return; }
    let center = lane.x+2u + (lane.y+2u)*SIDE;
    let surface = face[center];
    if surface.w <= 0.0 {
        textureStore(result,id.xy,vec4<f32>(0,0,0,-1));
        return;
    }
    var sum = vec4<f32>(0.0);
    var weight = 0.0;
    var energy = 0.0;
    var support = 0.0;
    let step = min(STEP,2u);
    for (var i = 0u; i < 9u; i++) {
        let ij = vec2<u32>(i%3u,i/3u);
        let k = center + (ij.x + SIDE*ij.y)*step - (SIDE+1u)*step;
        let f = face[k];
        let same = clamp((dot(surface.xyz,f.xyz)-0.55)*2.2222,0.0,1.0);
        let near = 1.0 - clamp(abs(surface.w-f.w)/max(0.07*surface.w,1e-8),0.0,1.0);
        let w = (same*near) * select(1.0,2.0,ij.x==1u) * select(1.0,2.0,ij.y==1u);
        let value = light[k];
        if STEP == 1u {
            // Estimate the local scale in log light. Do not give the centre
            // extra votes when deciding what is a plausible energy.
            let power = dot(value.rgb, vec3<f32>(0.25,0.5,0.25));
            energy += (same*near) * log2(1.0 + power);
            support += same*near;
        }
        sum += value*w;
        weight += w;
    }
    var average = sum/max(weight,1e-6);
    if STEP == 1u && support > 2.0 {
        let base = exp2(energy / support) - 1.0;
        let cap = 4.0 * base + 0.1;
        // Apply the bound to each sample, never the combined colour. A
        // rejected blue path must not tint all its warm neighbours.
        var total = vec3<f32>(0.0);
        for (var i = 0u; i < 9u; i++) {
            let ij = vec2<u32>(i%3u,i/3u);
            let k = center + ij.x + SIDE*ij.y - (SIDE+1u);
            let f = face[k];
            let same = clamp((dot(surface.xyz,f.xyz)-0.55)*2.2222,0.0,1.0);
            let near = 1.0 - clamp(abs(surface.w-f.w)/max(0.07*surface.w,1e-8),0.0,1.0);
            let w = (same*near) * select(1.0,2.0,ij.x==1u) * select(1.0,2.0,ij.y==1u);
            let value = light[k].rgb;
            let power = dot(value, vec3<f32>(0.25,0.5,0.25));
            total += value*(w * min(1.0,cap/max(power,1e-6)));
        }
        average = vec4<f32>(total / weight,average.a);
    }
    textureStore(result,id.xy,average);
}
