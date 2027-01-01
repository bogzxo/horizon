// G-buffer points are camera-relative. The scene stores world transforms.
// Every acceleration structure contains opaque triangles only. Consequently
// traversal can finish in a single Proceed, including an early hit.
struct SunTrace {
    to_sun: vec3<f32>, reach: f32,
    radius: f32, phase: u32, bend: u32, padding: u32,
}
@group(0) @binding(0) var<uniform> camera: GpuView;
@group(0) @binding(1) var<uniform> sun: SunTrace;
@group(0) @binding(2) var scene: acceleration_structure;
@group(0) @binding(3) var zbuffer: texture_depth_2d;
@group(0) @binding(4) var normals: texture_2d<u32>;
@group(0) @binding(5) var contacts: texture_2d<f32>;
@group(0) @binding(6) var visibility: texture_storage_2d<r32float, write>;
@group(0) @binding(7) var surface: texture_2d<f32>;

fn sample_sun(pixel: vec2<u32>) -> vec3<f32> {
    let d = sun.to_sun;
    if sun.radius == 0.0 { return d; }
    let axis = select(vec3<f32>(0,1,0), vec3<f32>(1,0,0), abs(d.y) > 0.95);
    let u = normalize(cross(axis,d));
    let v = cross(d,u);
    let noise = fract(52.982 * fract(dot(vec2<f32>(pixel), vec2<f32>(0.06711056,0.00583715))));
    let theta = 6.2831853 * fract(noise + f32(sun.phase) * 0.61803399);
    let r = sun.radius * sqrt(fract(17.0 * noise + f32(sun.phase) * 0.375));
    return normalize(d + r * (cos(theta) * u + sin(theta) * v));
}

fn openness(pixel: vec2<u32>) -> f32 {
    let z = textureLoad(zbuffer,pixel,0);
    if z <= 0.0 { return 1.0; }
    var contact = 1.0;
    if sun.bend != 0u {
        contact = textureLoad(contacts,pixel,0).x;
        if contact == 0.0 { return 0.0; }
    }
    let ndc = (vec2<f32>(pixel)+0.5)*camera.viewport.zw*vec2<f32>(2,-2) + vec2<f32>(-1,1);
    let at = camera.inv_view_proj * vec4<f32>(ndc,z,1.);
    let relative = at.xyz/at.w;
    let distance = length(relative);
    if distance >= sun.reach { return contact; }
    let folded = unpack2x16snorm(textureLoad(normals,pixel,0).x);
    var n = vec3<f32>(folded, 1.0 - abs(folded.x) - abs(folded.y));
    n -= vec3<f32>(select(vec2<f32>(-1.0),vec2<f32>(1.0),n.xy>=vec2<f32>(0.0))*max(-n.z,0.0),0.);
    n = normalize(n);
    // Match the map receiver margin. A leaf, a strand and translucent skin
    // can respond to the sun on the back face. An unlit surface cannot.
    let material = textureLoad(surface,pixel,0);
    let kind = u32(material.a * 255.0 + 0.5) & 15u;
    let transmits = kind == CLASS_HAIR || ((kind == 5u || kind == CLASS_SKIN) && material.z > 0.);
    if kind == 3u || (!transmits && dot(n, sun.to_sun) <= -0.35) { return contact; }
    let ray = sample_sun(pixel);
    let side = select(-1.0,1.0,dot(n,ray)>0.);
    let bias = max(0.0005,0.4*distance*camera.viewport.w);
    let origin = camera.camera_pos + (relative + n*side*bias);
    var query: ray_query;
    // Force opaque, accept the first hit and terminate traversal.
    rayQueryInitialize(&query,scene,RayDesc(5u,1u,bias, sun.reach,origin,ray));
    let pending = rayQueryProceed(&query);
    let hit = rayQueryGetCommittedIntersection(&query);
    if pending || hit.kind == 0u { return contact; }
    let fade = smoothstep(sun.reach*0.85,sun.reach,max(distance,hit.t));
    return min(fade,contact);
}

@compute @workgroup_size(8,8)
fn trace_sun(@builtin(global_invocation_id) id: vec3<u32>) {
    if any(id.xy >= vec2<u32>(camera.viewport.xy)) { return; }
    textureStore(visibility,id.xy,vec4<f32>(openness(id.xy)));
}
