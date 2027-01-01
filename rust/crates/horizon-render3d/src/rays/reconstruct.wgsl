// RTXGI returns one cosine-weighted diffuse sample per 2x2 block. Load
// each half-resolution neighbourhood once per workgroup, including a
// one-texel border, then reconstruct the irradiance of the exact receiver.
// Never interpolate display colors or direct lighting across surfaces.
struct Reconstruction {
    phase: u32, history: u32, reach: f32, max_frames: u32,
    room: vec3<f32>, use_probes: u32,
}
@group(0) @binding(0) var<uniform> camera: GpuView;
@group(0) @binding(1) var<uniform> config: Reconstruction;
@group(0) @binding(2) var<uniform> sky: SkyLight;
@group(0) @binding(3) var depths: texture_depth_2d;
@group(0) @binding(4) var normals: texture_2d<u32>;
@group(0) @binding(5) var motion: texture_2d<u32>;
@group(0) @binding(6) var samples: texture_2d<f32>;
@group(0) @binding(7) var last_light: texture_2d<f32>;
@group(0) @binding(8) var last_surface: texture_2d<u32>;
@group(0) @binding(9) var probes: texture_2d<f32>;
@group(0) @binding(10) var current_light: texture_storage_2d<rgba16float,write>;
@group(0) @binding(11) var current_surface: texture_storage_2d<r32uint,write>;

var<workgroup> radiance: array<vec4<f32>,36>;
var<workgroup> faces: array<vec4<f32>,36>;

fn unfolded(f: vec2<f32>) -> vec3<f32> {
    var n = vec3<f32>(f,1.0 - abs(f.x) - abs(f.y));
    let sign_xy = select(vec2<f32>(-1.0),vec2<f32>(1.0),f >= vec2<f32>(0.0));
    n -= vec3<f32>(sign_xy * max(-n.z,0.0),0.0);
    return normalize(n);
}

fn fallback(at: vec2<u32>, n: vec3<f32>) -> vec4<f32> {
    if config.use_probes != 0u { return textureLoad(probes,at,0); }
    return vec4<f32>(sky_irradiance(sky,n) + config.room * 3.14159265,1.0);
}

fn project(at: vec2<u32>, z: f32) -> vec3<f32> {
    let ndc = (vec2<f32>(at)+0.5)*camera.viewport.zw*vec2<f32>(2,-2) + vec2<f32>(-1,1);
    let pos = camera.inv_view_proj * vec4<f32>(ndc,z,1);
    return pos.xyz / max(pos.w,1e-8);
}

@compute @workgroup_size(8,8)
fn reconstruct(@builtin(global_invocation_id) id: vec3<u32>, @builtin(local_invocation_id) lane: vec3<u32>,
               @builtin(local_invocation_index) index: u32, @builtin(workgroup_id) group: vec3<u32>) {
    let size = vec2<u32>(camera.viewport.xy);
    let shift = vec2<u32>(config.phase & 1u, (config.phase >> 1u) & 1u);
    if index < 36u {
        let corner = vec2<i32>(group.xy * 4u) - 1;
        let src = corner + vec2<i32>(i32(index%6u),i32(index/6u));
        if all(src >= vec2<i32>(0)) && all(src < vec2<i32>((size+1u)/2u)) {
            let at = min(vec2<u32>(src)*2u + shift,size-1u);
            let raw = textureLoad(samples,src,0);
            let z = textureLoad(depths,at,0);
            let n = unfolded(unpack2x16snorm(textureLoad(normals,at,0).x));
            // A cache termination and a fresh surface hit both hide the sky.
            radiance[index] = vec4<f32>(raw.rgb,clamp(raw.a,0.0,1.0));
            faces[index] = vec4<f32>(n,select(z,0.0,raw.a < 0.0));
        } else {
            faces[index] = vec4<f32>(0.0);
            radiance[index] = vec4<f32>(0.0);
        }
    }
    workgroupBarrier();
    let at = id.xy;
    if any(at >= size) { return; }
    let z = textureLoad(depths,at,0);
    if z <= 0.0 {
        textureStore(current_light,at,vec4<f32>(0.0));
        textureStore(current_surface,at,vec4<u32>(0u));
        return;
    }
    let folded = unpack2x16snorm(textureLoad(normals,at,0).x);
    let n = unfolded(folded);
    let p = project(at,z);
    let distance = length(p);
    let block = lane.xy / 2u;
    let offset = (vec2<f32>(at % 2u) - vec2<f32>(shift)) * 0.5;
    var sum = vec4<f32>(0.0);
    var weight = 0.0;
    var low = vec4<f32>(60000.0);
    var high = vec4<f32>(0.0);
    for (var i = 0u; i < 9u; i++) {
        let ij = vec2<u32>(i%3u,i/3u);
        let k = block.x + ij.x + (block.y+ij.y)*6u;
        let f = faces[k];
        let same = clamp((dot(n,f.xyz)-0.85) * 6.66667,0.0,1.0);
        let near = 1.0 - clamp(abs(z-f.w)/max(z*0.035,1e-8),0.0,1.0);
        let delta = vec2<f32>(ij)-1.0-offset;
        let w = (same*near)*(same*near) / (1.0 + dot(delta,delta));
        let light = radiance[k];
        sum += light*w;
        weight += w;
        if w > 0.001 {
            low = min(low,light);
            high = max(high,light);
        }
    }
    var lit = sum / max(weight,1e-5);
    if config.history != 0u && distance < config.reach {
        let came = (vec2<f32>(at)+0.5)*camera.viewport.zw - unpack2x16float(textureLoad(motion,at,0).x);
        if all(came >= vec2<f32>(0)) && all(came < vec2<f32>(1)) {
            let was = vec2<u32>(came*camera.viewport.xy);
            let packed = textureLoad(last_surface,was,0).x;
            let prev_n = unfolded(unpack4x8snorm(packed).xy);
            let prev_distance = unpack2x16float(packed).y;
            let expected = length(p + (camera.camera_pos - camera.prev_camera_pos));
            if packed != 0u && dot(prev_n,n) > 0.94 && abs(prev_distance-expected) < max(0.01,expected*0.015) {
                var old = textureLoad(last_light,was,0);
                if weight > 0.05 {
                    // Keep legitimate dark and bright paths across frames.
                    let slack = (high-low)*0.75 + 0.15*high + vec4<f32>(0.2);
                    old = clamp(old,low-slack,high+slack);
                    let blend = 1.0 / f32(max(1u,config.max_frames));
                    lit = mix(old,lit,max(blend,0.08));
                } else {
                    lit = old;
                    weight = 1.0;
                }
            }
        }
    }
    if weight <= 0.05 || distance > 0.85*config.reach {
        let fade = select(1.0,smoothstep(0.85*config.reach,config.reach,distance),weight > 0.05);
        lit = mix(lit,fallback(at,n),fade);
    }
    let mark = (pack4x8snorm(vec4<f32>(folded,0,0)) & 65535u) | pack2x16float(vec2<f32>(0,min(distance,65000.0)));
    textureStore(current_surface,at,vec4<u32>(mark));
    textureStore(current_light,at,clamp(lit,vec4<f32>(0.0),vec4<f32>(60000,60000,60000,1)));
}
