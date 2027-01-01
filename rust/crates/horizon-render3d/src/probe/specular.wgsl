// Reconstruct the specular lobe in the tangent plane of its receiver.
// Sharp mirrors keep the exact ray. Rough surfaces integrate neighbouring
// rays in a compressed radiance domain to keep subpixel bulbs from flashing.
@group(0) @binding(0) var<uniform> view: GpuView;
@group(0) @binding(1) var depth: texture_depth_2d;
@group(0) @binding(2) var normals: texture_2d<u32>;
@group(0) @binding(3) var material: texture_2d<f32>;
@group(0) @binding(4) var raw: texture_2d<f32>;
@group(0) @binding(5) var distances: texture_2d<f32>;
@group(0) @binding(6) var resolved: texture_storage_2d<rgba16float,write>;

struct Settings {
    sun: vec3<f32>, reach: f32,
    sunlight: vec3<f32>, count: u32,
    ambient: vec3<f32>, neural: u32,
}
@group(0) @binding(7) var<uniform> settings: Settings;

const SIDE = 12u;
var<workgroup> light: array<vec4<f32>,144>;
var<workgroup> planes: array<vec4<f32>,144>;
var<workgroup> spread: array<f32,144>;

fn read_surface(i:u32, group:vec2<u32>) {
    if i >= 144u { return; }
    let pixel = vec2<i32>(group*8u + vec2<u32>(i%SIDE,i/SIDE)) - 2;
    if any(pixel < vec2<i32>(0)) || any(pixel >= vec2<i32>(textureDimensions(raw))) {
        planes[i] = vec4<f32>(0.0);
        light[i] = vec4<f32>(0.0);
        spread[i] = 1.0;
        return;
    }
    let folded = unpack2x16snorm(textureLoad(normals,pixel,0).x);
    var n = vec3<f32>(folded,1.0-abs(folded.x)-abs(folded.y));
    n -= vec3<f32>(select(vec2<f32>(-1.0),vec2<f32>(1.0),folded >= vec2<f32>(0.0))*max(-n.z,0.0),0.0);
    planes[i] = vec4<f32>(normalize(n),textureLoad(depth,pixel,0));
    light[i] = textureLoad(raw,pixel,0);
    spread[i] = textureLoad(material,pixel,0).x;
}

// A single ray that found a tiny emitter represents much less than the
// whole lobe. Remove just these outliers before neural reconstruction.
// Keep the original ray, hue, alpha and hit distance everywhere else.
fn guard_ray(centre:u32, own:vec4<f32>, f:vec4<f32>) -> vec4<f32> {
    let luma = vec3<f32>(0.2126,0.7152,0.0722);
    let y = dot(own.rgb,luma);
    if y < 0.25 { return own; }
    var near = 0u;
    var high = 0.0;
    var second = 0.0;
    for (var j=0u; j<3u; j++) {
        for (var i=0u; i<3u; i++) {
            let k = centre + i + j*SIDE - SIDE - 1u;
            let g = planes[k];
            if k == centre || abs(g.w-f.w)>0.045*f.w || dot(f.xyz,g.xyz)<0.83
                || abs(spread[k]-spread[centre])>0.12 { continue; }
            let neighbour = dot(light[k].rgb,luma);
            second = max(second,min(neighbour,high));
            high = max(high,neighbour);
            near++;
        }
    }
    if near < 3u { return own; }
    let ceiling = max(0.25, 3.0 * second);
    return vec4<f32>(own.rgb * min(1.0,ceiling/y),own.a);
}

fn integrate(pixel:vec2<u32>, centre:u32) -> vec4<f32> {
    let own = light[centre];
    let f = planes[centre];
    let r = spread[centre];
    if f.w <= 0.0 || r < 0.045 || r >= 0.4 { return own; }
    let ray = textureLoad(distances,pixel,0).x;
    let eye = view.near / max(f.w,1e-8);
    let cone = r * r * view.viewport.y * ray / max(eye + ray,0.001);
    let share = smoothstep(0.3, 1.8, cone);
    if share <= 0.0 { return own; }
    if settings.neural != 0u { return mix(own,guard_ray(centre,own,f),share); }
    var sum = vec4<f32>(0.0);
    var total = 0.0;
    let extent = select(1u,2u,cone > 1.0);
    let side = 2u * extent + 1u;
    for (var y=0u; y < side; y++) {
        for (var x=0u; x < side; x++) {
            let k = centre + x + y*SIDE - extent*(SIDE+1u);
            let g = planes[k];
            let delta = vec2<f32>(f32(x),f32(y)) - f32(extent);
            let shape = 1.0 / (1.0 + 0.35 * dot(delta,delta));
            let same = smoothstep(0.83,0.98,dot(g.xyz,f.xyz));
            let near = 1.0 - smoothstep(0.01,0.045,abs(g.w-f.w)/max(f.w,1e-8));
            let match_roughness = 1.0 - smoothstep(0.04,0.12,abs(spread[k]-r));
            let sample = light[k];
            let power = dot(sample.rgb,vec3<f32>(0.2126,0.7152,0.0722));
            let w = shape * same * near * match_roughness * inverseSqrt(1.0 + power);
            total += w;
            sum += w * sample;
        }
    }
    return mix(own,sum / max(total,1e-8),share);
}

@compute @workgroup_size(8,8)
fn resolve_specular(@builtin(global_invocation_id) id:vec3<u32>, @builtin(local_invocation_id) local:vec3<u32>,
    @builtin(local_invocation_index) i:u32, @builtin(workgroup_id) group:vec3<u32>) {
    read_surface(i,group.xy);
    read_surface(i+64u,group.xy);
    read_surface(i+128u,group.xy);
    workgroupBarrier();
    if all(id.xy < textureDimensions(raw)) {
        textureStore(resolved,id.xy,integrate(id.xy,local.x+2u+(local.y+2u)*SIDE));
    }
}
