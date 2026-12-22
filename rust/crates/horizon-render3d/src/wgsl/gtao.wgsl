// gtao.wgsl: how much of what is around a surface is closed off by what the depth image shows, and which way is open
// (plan section 7.6). The horizons and their integral are those of Jimenez et al. 2016, "Practical Realtime Strategies
// for Accurate Indirect Occlusion", and the bent normal is that of XeGTAO.
//
//   cs_gtao         every second pixel each way: two slices with six steps to each side
//   cs_gtao_smooth  averages the 4 x 4 pattern of the slices out, along the surface only
//   cs_gtao_spread  back to every pixel, from the texels that lie on the pixel's own surface
//
// The images hold in rgb the open way less the normal, in world space, and in alpha the share that is closed. So zero is
// a surface that nothing stands over. Put it after common.wgsl.
struct GtaoInputs {
    to_view: mat4x4<f32>,             // camera-relative world -> view, looking down -Z
    scale: vec2<f32>,                 // view space for one unit of NDC, 1 m away
    radius: f32,                      // metres
    pixels: f32,                      // half-size pixels a metre covers, 1 m away
    far: f32,                         // of an orthographic view
    turn: f32, shift: f32,            // of the slices and the steps in this frame, 0 to 1
    most: f32,                        // half-size pixels a slice may reach
}
@group(0) @binding(0) var<uniform> inputs: GtaoInputs;
@group(0) @binding(9) var<uniform> view: GpuView;
@group(0) @binding(1) var depth: texture_depth_2d;
@group(0) @binding(2) var gb_normal: texture_2d<u32>;
@group(0) @binding(3) var hzb: texture_2d<f32>;
@group(0) @binding(4) var raw_out: texture_storage_2d<rgba8snorm, write>;
@group(0) @binding(5) var distance_out: texture_storage_2d<r32float, write>;
@group(0) @binding(6) var closed_map: texture_2d<f32>;
@group(0) @binding(7) var distance_map: texture_2d<f32>;
@group(0) @binding(8) var closed_out: texture_storage_2d<rgba8snorm, write>;

const PI = 3.14159265;
const SLICES = 2u;
const STEPS = 6u;
/// Of the radius, over which an occluder fades out.
const FADE = 0.6;

fn is_ortho() -> bool { return (view.flags & VIEW_ORTHO) != 0u; }
fn distance_of(d: f32) -> f32 {
    if is_ortho() { return inputs.far - d * (inputs.far - view.near); }
    return view.near / d;
}
/// View space from a place in the image, 0 to 1 with y down, and the distance along the view.
fn place(uv: vec2<f32>, distance: f32) -> vec3<f32> {
    let ndc = uv * vec2<f32>(2.0, -2.0) + vec2<f32>(-1.0, 1.0) - view.jitter.xy;
    return vec3<f32>(ndc * inputs.scale * select(distance, 1.0, is_ortho()), -distance);
}
/// Half-size pixels a metre covers this far away.
fn pixels_at(distance: f32) -> f32 {
    return inputs.pixels / select(distance, 1.0, is_ortho());
}
fn normal_at(pixel: vec2<u32>) -> vec3<f32> {
    return (inputs.to_view * vec4<f32>(world_normal_at(pixel), 0.0)).xyz;
}
fn world_normal_at(pixel: vec2<u32>) -> vec3<f32> {
    let folded = unpack2x16snorm(textureLoad(gb_normal, pixel, 0).x);
    var n = vec3<f32>(folded, 1.0 - abs(folded.x) - abs(folded.y));
    n -= vec3<f32>(select(vec2<f32>(-1.0), vec2<f32>(1.0), n.xy >= vec2<f32>(0.0)) * max(-n.z, 0.0), 0.0);
    return normalize(n);
}

/// The cosine between the way to the eye and what stands at a sample, or `least` where nothing does.
fn horizon(at: vec2<f32>, mip: u32, size: vec2<f32>, p: vec3<f32>, n: vec3<f32>, to_eye: vec3<f32>, reach: f32, least: f32) -> f32 {
    if any(at < vec2<f32>(0.0)) || any(at >= size) { return least; }
    let texel = vec2<u32>(at) >> vec2<u32>(mip);
    let d = textureLoad(hzb, texel, mip).x;
    if d <= 0.0 { return least; }
    let middle = (vec2<f32>(texel) + 0.5) * f32(2u << mip) * view.viewport.zw;
    let way = place(middle, distance_of(d)) - p;
    let far = length(way);
    // A texel's middle lies a little beside the slice, and there also a flat surface may seem to rise.
    if dot(way, n) < 0.01 * far { return least; }
    let counts = clamp((reach - far) / (reach * FADE), 0.0, 1.0);
    return mix(least, dot(way, to_eye) / max(far, 1.0e-6), counts);
}

@compute @workgroup_size(8, 8)
fn cs_gtao(@builtin(global_invocation_id) id: vec3<u32>) {
    let texels = textureDimensions(raw_out);
    if any(id.xy >= texels) { return; }
    let pixel = id.xy * 2u;
    let d = textureLoad(depth, pixel, 0);
    var closed = vec4<f32>(0.0);
    var distance = 0.0;
    if d > 0.0 {
        distance = distance_of(d);
        let p = place((vec2<f32>(pixel) + 0.5) * view.viewport.zw, distance);
        let wanted = inputs.radius * pixels_at(distance);
        let long = min(wanted, inputs.most);
        if long > 1.5 { closed = closed_around(id.xy, p, normal_at(pixel), long, inputs.radius * long / wanted, vec2<f32>(texels)); }
    }
    textureStore(raw_out, id.xy, closed);
    textureStore(distance_out, id.xy, vec4<f32>(distance, 0.0, 0.0, 0.0));
}

/// acos to within 0.0001 (Abramowitz and Stegun, 4.4.45).
fn angle_of(cosine: f32) -> f32 {
    let x = abs(cosine);
    let angle = (((-0.0187293 * x + 0.0742610) * x - 0.2121144) * x + 1.5707288) * sqrt(max(1.0 - x, 0.0));
    return select(angle, PI - angle, cosine < 0.0);
}

fn closed_around(at: vec2<u32>, p: vec3<f32>, n: vec3<f32>, long: f32, reach: f32, size: vec2<f32>) -> vec4<f32> {
    let to_eye = select(normalize(-p), vec3<f32>(0.0, 0.0, 1.0), is_ortho());
    // Sixteen directions and four offsets in every 4 x 4 texels, which the next pass averages.
    let turn = fract((f32(((at.x + at.y) & 3u) << 2u) + f32(at.x & 3u) + inputs.turn) / 16.0);
    let shift = fract(f32((at.y - at.x) & 3u) * 0.25 + inputs.shift);
    let middle = vec2<f32>(at) + 0.25;
    // Around the way to the eye, as directions spread evenly over the image are not even towards its corners.
    let right = normalize(vec3<f32>(1.0, 0.0, 0.0) - to_eye * to_eye.x);
    let above = cross(to_eye, right);
    var closed = 0.0;
    var lost = vec3<f32>(0.0);
    for (var slice = 0u; slice < SLICES; slice++) {
        let angle = (f32(slice) + turn) * PI / f32(SLICES);
        let side = right * cos(angle) + above * sin(angle);
        let way = normalize(side.xy * to_eye.z - to_eye.xy * side.z);
        let axis = cross(side, to_eye);
        let in_slice = n - axis * dot(n, axis);
        let share = max(length(in_slice), 1.0e-5);
        let cos_n = clamp(dot(in_slice, to_eye) / share, -1.0, 1.0);
        let sign = select(-1.0, 1.0, dot(side, in_slice) >= 0.0);
        let sin_n = sign * sqrt(1.0 - cos_n * cos_n);
        // Below the surface itself nothing is lost.
        let least = vec2<f32>(-sin_n, sin_n);
        var most = least;
        for (var i = 0u; i < STEPS; i++) {
            let part = (f32(i) + shift) / f32(STEPS);
            let out = part * part * long + 1.0;
            let mip = u32(clamp(log2(out) - 3.0, 0.0, 5.0));
            let off = vec2<f32>(way.x, -way.y) * out;
            most.x = max(most.x, horizon(middle + off, mip, size, p, n, to_eye, reach, least.x));
            most.y = max(most.y, horizon(middle - off, mip, size, p, n, to_eye, reach, least.y));
        }
        // What is lost against the open slice, so that two slices are exact where nothing is lost. With c and s for the
        // cosines and sines of the two horizons, whose angles are h1 and -h0, the integrals of the paper come down to this.
        let c = clamp(most, vec2<f32>(-1.0), vec2<f32>(1.0));
        let s = vec2<f32>(1.0, -1.0) * sqrt(1.0 - c * c);
        let g = sign * angle_of(cos_n);
        let width = angle_of(c.x) - angle_of(c.y);
        closed += share * (0.5 * cos_n + g * sin_n - 0.5 * width * sin_n
            + 0.5 * ((dot(c, c) - 1.0) * cos_n + dot(s, c) * sin_n));
        let c3 = dot(c * c, c);
        let s3 = dot(s * s, s);
        lost += share / 3.0 * (side * ((3.0 * (c.x + c.y) - c3) * sin_n - s3 * cos_n) + to_eye * (c3 * cos_n - s3 * sin_n));
    }
    // The open way is as long as much is open, so that means of several texels lean to those that see the most.
    // It is taken a little shorter than it is, or nothing at all would be left of the normal where everything is closed.
    return vec4<f32>(lost * -1.48 / f32(SLICES) * mat3x3<f32>(inputs.to_view[0].xyz, inputs.to_view[1].xyz, inputs.to_view[2].xyz),
        clamp(closed / f32(SLICES), 0.0, 1.0));
}

/// The plane through a point, for telling what else lies on it. `n` is its normal in view space, `faces` the same in world
/// space, and `pixels` how many half-size ones a metre covers there.
struct Plane { n: vec3<f32>, height: f32, pixels: f32, faces: vec3<f32> }
fn plane_at(pixel: vec2<u32>, distance: f32, faces: vec3<f32>) -> Plane {
    let n = (inputs.to_view * vec4<f32>(faces, 0.0)).xyz;
    return Plane(n, dot(n, place((vec2<f32>(pixel) + 0.5) * view.viewport.zw, distance)), pixels_at(distance), faces);
}
/// 1 for what lies on a plane, less the farther off it lies, in pixels of that place, and nothing for what faces another
/// way: right in a corner the floor lies on the plane of the wall too.
fn on_plane(plane: Plane, pixel: vec2<u32>, distance: f32, faces: vec3<f32>) -> f32 {
    let off = dot(plane.n, place((vec2<f32>(pixel) + 0.5) * view.viewport.zw, distance)) - plane.height;
    return clamp(2.0 - abs(off) * plane.pixels, 0.0, 1.0) * clamp(3.0 * dot(plane.faces, faces) - 1.5, 0.0, 1.0);
}

const REACH = 2u;
const ROW = 12u;
/// As the image holds it, with 8 bits a channel.
var<workgroup> near_closed: array<u32, 144>;
/// The normal in world space with 8 bits an axis, and the distance.
var<workgroup> near_faces: array<u32, 144>;
var<workgroup> near_distance: array<f32, 144>;
/// Means along the rows of near_closed, for the eight columns in the middle.
var<workgroup> rows: array<vec4<f32>, 96>;

var<workgroup> some: atomic<u32>;
var<workgroup> closes: bool;

/// The weight of a texel that is `k - REACH` texels along `way` from the middle of a plane, as far as it lies on it. The
/// pattern repeats after four texels, so the outer two of five share a weight.
fn weight_of(plane: Plane, i: u32, pixel: vec2<u32>, way: vec2<u32>, k: u32) -> f32 {
    let there = near_distance[i];
    if there <= 0.0 { return 0.0; }
    // Left of the image and above it these wrap around to places far off, which weigh nothing.
    let on = on_plane(plane, pixel + way * (k * 2u - 2u * REACH), there, unpack4x8snorm(near_faces[i]).xyz);
    return select(1.0, 0.5, k == 0u || k == 4u) * on;
}
fn plane_of(i: u32, pixel: vec2<u32>) -> Plane {
    return plane_at(pixel, near_distance[i], normalize(unpack4x8snorm(near_faces[i]).xyz));
}

@compute @workgroup_size(8, 8)
fn cs_gtao_smooth(
    @builtin(workgroup_id) group: vec3<u32>,
    @builtin(local_invocation_id) local: vec3<u32>,
    @builtin(local_invocation_index) index: u32,
) {
    let texels = vec2<i32>(textureDimensions(closed_out));
    let corner = vec2<i32>(group.xy * 8u) - i32(REACH);
    let at = group.xy * 8u + local.xy;
    let inside = all(at < vec2<u32>(texels));
    if index == 0u { atomicStore(&some, 0u); }
    workgroupBarrier();
    for (var i = index; i < 144u; i += 64u) {
        let at = clamp(corner + vec2<i32>(vec2<u32>(i % ROW, i / ROW)), vec2<i32>(0), texels - 1);
        let closed = pack4x8snorm(textureLoad(closed_map, at, 0));
        near_closed[i] = closed;
        if closed != 0u { atomicStore(&some, 1u); }
        near_faces[i] = pack4x8snorm(vec4<f32>(world_normal_at(vec2<u32>(at) * 2u), 0.0));
        near_distance[i] = textureLoad(distance_map, at, 0).x;
    }
    workgroupBarrier();
    if index == 0u { closes = atomicLoad(&some) != 0u; }
    // Most of an outdoor view is open, and there is nothing to average.
    if !workgroupUniformLoad(&closes) {
        if inside { textureStore(closed_out, at, vec4<f32>(0.0)); }
        return;
    }
    for (var i = index; i < 96u; i += 64u) {
        let middle = i / 8u * ROW + i % 8u + REACH;
        let pixel = (group.xy * 8u + vec2<u32>(i % 8u, i / 8u) - vec2<u32>(0u, REACH)) * 2u;
        var sum = vec4<f32>(0.0);
        var total = 0.0;
        if near_distance[middle] > 0.0 {
            let plane = plane_of(middle, pixel);
            for (var k = 0u; k < 5u; k++) {
                let other = middle + k - REACH;
                let weight = weight_of(plane, other, pixel, vec2<u32>(1u, 0u), k);
                sum += unpack4x8snorm(near_closed[other]) * weight;
                total += weight;
            }
        }
        rows[i] = sum / max(total, 1.0e-3);
    }
    workgroupBarrier();
    if !inside { return; }
    let middle = (local.y + REACH) * ROW + local.x + REACH;
    var sum = vec4<f32>(0.0);
    var total = 0.0;
    if near_distance[middle] > 0.0 {
        let plane = plane_of(middle, at * 2u);
        for (var k = 0u; k < 5u; k++) {
            let weight = weight_of(plane, middle + k * ROW - REACH * ROW, at * 2u, vec2<u32>(0u, 1u), k);
            sum += rows[index + k * 8u] * weight;
            total += weight;
        }
    }
    textureStore(closed_out, at, sum / max(total, 1.0e-3));
}

/// Each invocation writes the four pixels around one texel and the three after it.
@compute @workgroup_size(8, 8)
fn cs_gtao_spread(@builtin(global_invocation_id) id: vec3<u32>) {
    let size = textureDimensions(closed_out);
    if any(id.xy * 2u >= size) { return; }
    let last = textureDimensions(closed_map) - 1u;
    var closed: array<vec4<f32>, 4>;
    var surface: array<vec4<f32>, 4>;
    var some = vec4<f32>(0.0);
    for (var i = 0u; i < 4u; i++) {
        closed[i] = textureLoad(closed_map, min(id.xy + vec2<u32>(i & 1u, i >> 1u), last), 0);
        some = max(some, abs(closed[i]));
    }
    // Most of an outdoor view is open.
    let open = all(some == vec4<f32>(0.0));
    if !open {
        for (var i = 0u; i < 4u; i++) {
            let at = min(id.xy + vec2<u32>(i & 1u, i >> 1u), last);
            surface[i] = vec4<f32>(world_normal_at(at * 2u), textureLoad(distance_map, at, 0).x);
        }
    }
    for (var part = 0u; part < 4u; part++) {
        // Even pixels have a texel of their own, odd ones lie between two.
        let odd = vec2<u32>(part & 1u, part >> 1u);
        let pixel = id.xy * 2u + odd;
        var sum = vec4<f32>(0.0);
        let d = select(textureLoad(depth, min(pixel, size - 1u), 0), 0.0, open);
        if d > 0.0 {
            let plane = plane_at(pixel, distance_of(d), world_normal_at(pixel));
            var total = 0.0;
            for (var i = 0u; i < 4u; i++) {
                let corner = vec2<u32>(i & 1u, i >> 1u);
                if any(corner > odd) || surface[i].w <= 0.0 { continue; }
                // A little for each, so that a pixel with no texel on its surface still gets something.
                let at = min(id.xy + corner, last) * 2u;
                let weight = on_plane(plane, at, surface[i].w, surface[i].xyz) + 1.0e-3;
                sum += closed[i] * weight;
                total += weight;
            }
            sum /= max(total, 1.0e-3);
        }
        textureStore(closed_out, pixel, sum);
    }
}
