// fill.wgsl: makes the pictures of the reflection probes (plan section 7.4).
//
//   cs_box_face    one of six views, as a face of a cube image. Alpha is 0 where the sky shows, which comes from its own map
//   cs_box_shrink  the next smaller level, without a blur, for the pass after it
//   cs_box_blur    a level as a surface of its roughness mirrors it: 64 ways, each from a level that fits how far apart they
//                  are (Krivanek and Colbert 2008), all with the surface seen from straight above (Karis 2013)
// Put it after common.wgsl and types.wgsl.
struct Fill { face: u32, side: u32, roughness: f32, texels: f32, lamps: u32 }   // texels a side of the finest level
@group(0) @binding(0) var hdr: texture_2d<f32>;
@group(0) @binding(1) var depth: texture_depth_2d;
@group(0) @binding(2) var<uniform> fill: Fill;
@group(0) @binding(3) var image: texture_storage_2d<rgba16float, write>;
@group(0) @binding(4) var larger: texture_2d<f32>;
@group(0) @binding(5) var smooth_sampler: sampler;
@group(0) @binding(6) var cube: texture_cube<f32>;
@group(0) @binding(8) var gb_normal: texture_2d<u32>;
@group(0) @binding(9) var<uniform> view: GpuView;
@group(0) @binding(10) var<storage, read> lights: array<GpuLight>;

/// Metres. How far the body of a lamp may reach from its light.
const BODY = 0.35;

/// The most light that a surface may send. Every surface gets a lamp's own light from the lamp, with a highlight, so the shade
/// or bulb around it must not shine out of the picture a second time. A lamp's body is what lies close to it and faces away, and
/// the inside of a shade, which is closer still than a wall behind the lamp.
fn most_of(pixel: vec2<u32>, z: f32) -> vec3<f32> {
    var most = vec3<f32>(60000.0);
    if fill.lamps == 0u { return most; }
    let ndc = (vec2<f32>(pixel) + 0.5) * view.viewport.zw * vec2<f32>(2.0, -2.0) + vec2<f32>(-1.0, 1.0);
    let at = view.inv_view_proj * vec4<f32>(ndc, z, 1.0);
    let p = at.xyz / at.w;
    let folded = unpack2x16snorm(textureLoad(gb_normal, pixel, 0).x);
    var n = vec3<f32>(folded, 1.0 - abs(folded.x) - abs(folded.y));
    n -= vec3<f32>(select(vec2<f32>(-1.0), vec2<f32>(1.0), n.xy >= vec2<f32>(0.0)) * max(-n.z, 0.0), 0.0);
    for (var i = 0u; i < fill.lamps; i++) {
        let to_light = lights[i].position - p;
        let reach = max(2.0 * lights[i].source_radius, select(0.0, BODY, dot(n, to_light) <= 0.0));
        if dot(to_light, to_light) > reach * reach || all(lights[i].color <= vec3<f32>(0.0)) { continue; }
        // About as bright as a white wall a metre away from the lamp.
        most = min(most, max(lights[i].color, vec3<f32>(0.0)) / 3.14159265);
    }
    return most;
}

@compute @workgroup_size(8, 8)
fn cs_box_face(@builtin(global_invocation_id) id: vec3<u32>) {
    let size = textureDimensions(image);
    if any(id.xy >= size) { return; }
    // A cube image is seen from inside with its left and right changed, and the view up with its top and bottom.
    var place = id.xy;
    if fill.face == 2u { place.y = size.y - 1u - place.y; } else { place.x = size.x - 1u - place.x; }
    let z = textureLoad(depth, place, 0);
    var seen = vec4<f32>(0.0);
    if z > 0.0 { seen = vec4<f32>(min(textureLoad(hdr, place, 0).rgb, most_of(place, z)), 1.0); }
    textureStore(image, id.xy, seen);
}

@compute @workgroup_size(8, 8)
fn cs_box_shrink(@builtin(global_invocation_id) id: vec3<u32>) {
    if any(id.xy >= textureDimensions(image)) { return; }
    let p = id.xy * 2u;
    textureStore(image, id.xy, (textureLoad(larger, p, 0) + textureLoad(larger, p + vec2<u32>(1u, 0u), 0)
        + textureLoad(larger, p + vec2<u32>(0u, 1u), 0) + textureLoad(larger, p + vec2<u32>(1u, 1u), 0)) * 0.25);
}

/// The way through a place of a face, -1 to 1 from left to right and from top to bottom.
fn way_through(face: u32, at: vec2<f32>) -> vec3<f32> {
    switch face {
        case 0u: { return vec3<f32>(1.0, -at.y, -at.x); }
        case 1u: { return vec3<f32>(-1.0, -at.y, at.x); }
        case 2u: { return vec3<f32>(at.x, 1.0, at.y); }
        case 3u: { return vec3<f32>(at.x, -1.0, -at.y); }
        case 4u: { return vec3<f32>(at.x, -at.y, 1.0); }
        default: { return vec3<f32>(-at.x, -at.y, -1.0); }
    }
}

const WAYS = 64u;
@compute @workgroup_size(8, 8)
fn cs_box_blur(@builtin(global_invocation_id) id: vec3<u32>) {
    if any(id.xy >= vec2<u32>(fill.side)) { return; }
    let n = normalize(way_through(fill.face, (vec2<f32>(id.xy) + 0.5) / f32(fill.side) * 2.0 - 1.0));
    if fill.roughness <= 0.0 {
        textureStore(image, id.xy, textureSampleLevel(cube, smooth_sampler, n, 0.0));
        return;
    }
    let side = normalize(cross(select(vec3<f32>(0.0, 1.0, 0.0), vec3<f32>(1.0, 0.0, 0.0), abs(n.y) > 0.9), n));
    let other = cross(n, side);
    let a = fill.roughness * fill.roughness;
    let texel = 4.0 * 3.14159265 / (6.0 * fill.texels * fill.texels);
    var sum = vec4<f32>(0.0);
    var total = 0.0;
    for (var i = 0u; i < WAYS; i++) {
        let turn = 6.2831853 * (f32(i) + 0.5) / f32(WAYS);
        let part = f32(reverseBits(i)) * 2.3283064365386963e-10;
        let cos_h = sqrt((1.0 - part) / (1.0 + (a * a - 1.0) * part));
        let sin_h = sqrt(max(1.0 - cos_h * cos_h, 0.0));
        let h = side * (cos(turn) * sin_h) + other * (sin(turn) * sin_h) + n * cos_h;
        let way = 2.0 * cos_h * h - n;
        let cos_l = dot(n, way);
        if cos_l <= 0.0 { continue; }
        // With the eye along the normal the density of a way is a quarter of that of its half vector.
        let q = cos_h * cos_h * (a * a - 1.0) + 1.0;
        let density = a * a / (3.14159265 * q * q) * 0.25;
        let level = max(0.5 * log2(1.0 / (f32(WAYS) * density * texel)) + 1.0, 0.0);
        sum += textureSampleLevel(cube, smooth_sampler, way, level) * cos_l;
        total += cos_l;
    }
    textureStore(image, id.xy, sum / max(total, 1.0e-4));
}
