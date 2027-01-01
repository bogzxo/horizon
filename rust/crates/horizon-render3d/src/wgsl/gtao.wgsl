// gtao.wgsl: how much of what is around a surface is closed off by what the depth image shows, and which way is open
// (plan section 7.6). The horizons and their integral are those of Jimenez et al. 2016, "Practical Realtime Strategies
// for Accurate Indirect Occlusion", and the bent normal is that of XeGTAO.
//
//   cs_gtao         every second pixel each way: two slices with six steps to each side
//   cs_gtao_smooth  averages the 4 x 4 pattern of the slices out, along the surface only, and then over the frames
//   cs_gtao_spread  back to every pixel, from the texels that lie on the pixel's own surface
//
// The images hold in rgb the open way less the normal, in world space, and in alpha the share that is closed. So zero is
// a surface that nothing stands over. Put it after common.wgsl and state.wgsl.
//
// The jitter turns whole patches darker at once, where an edge that closes them off falls into another texel of the depth
// levels. TAA follows that, because all pixels around change alike, so the mean over the frames is taken here.
struct GtaoInputs {
    to_view: mat4x4<f32>,             // camera-relative world -> view, looking down -Z
    scale: vec2<f32>,                 // view space for one unit of NDC, 1 m away
    radius: f32,                      // metres
    pixels: f32,                      // half-size pixels a metre covers, 1 m away
    far: f32,                         // of an orthographic view
    most: f32,                        // half-size pixels a slice may reach
    keep: u32,                        // the last frame goes on in this one
    ray_reach: f32,                   // distance covered by the optional ray scene
}
@group(0) @binding(0) var<uniform> inputs: GtaoInputs;
@group(0) @binding(9) var<uniform> view: GpuView;
@group(0) @binding(1) var depth: texture_depth_2d;
@group(0) @binding(2) var gb_normal: texture_2d<u32>;
@group(0) @binding(3) var hzb: texture_2d<f32>;
@group(0) @binding(4) var raw_out: texture_storage_2d<rgba8snorm, write>;
@group(0) @binding(5) var surface_out: texture_storage_2d<rg32uint, write>;
@group(0) @binding(6) var closed_map: texture_2d<f32>;
/// What `cs_gtao` found out about the surface of each texel, so that the passes after it don't: the bits of its distance along
/// the view, 0 for the sky, and its normal in world space with 8 bits an axis.
@group(0) @binding(7) var surface_map: texture_2d<u32>;
@group(0) @binding(8) var closed_out: texture_storage_2d<rgba8snorm, write>;
@group(0) @binding(10) var kept_map: texture_2d<u32>;
@group(0) @binding(11) var kept_out: texture_storage_2d<rg32uint, write>;
@group(0) @binding(12) var motion: texture_2d<u32>;

const PI = 3.14159265;
const SLICES = 2u;
const STEPS = 6u;
/// Of the radius, over which an occluder fades out.
const FADE = 0.6;
/// `gtao_once` and `gtao_open` in trial.rs.
const TRIAL_GTAO_ONCE = 0u;
const TRIAL_GTAO_CENTRE = 0u;
const TRIAL_GTAO_OPEN = 0u;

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
/// The normal of a half-size texel, whose own pixel is its upper left one.
fn face_of(texel: vec2<u32>, surface: vec2<u32>) -> vec3<f32> {
    if TRIAL_GTAO_ONCE != 0u { return normalize(unpack4x8snorm(surface.y).xyz); }
    return world_normal_at(texel * 2u);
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

/// Whether the first slice of any of the 8 x 8 texels found something. They look 16 ways, so what stands around a tile is in one.
var<workgroup> around: atomic<u32>;
/// Less than this closes off nothing that anybody sees.
const OPEN = 0.01;

@compute @workgroup_size(8, 8)
fn cs_gtao(@builtin(global_invocation_id) id: vec3<u32>, @builtin(local_invocation_index) index: u32) {
    if TRIAL_GTAO_OPEN != 0u {
        if index == 0u { atomicStore(&around, 0u); }
        workgroupBarrier();
    }
    let texels = textureDimensions(raw_out);
    let inside = all(id.xy < texels);
    let pixel = id.xy * 2u;
    var d = 0.0;
    if inside { d = textureLoad(depth, pixel, 0); }
    var closed = vec4<f32>(0.0);
    var distance = 0.0;
    var faces = vec3<f32>(0.0);
    var p = vec3<f32>(0.0);
    var n = vec3<f32>(0.0);
    var long = 0.0;
    var reach = 0.0;
    if d > 0.0 {
        distance = distance_of(d);
        faces = world_normal_at(pixel);
        p = place((vec2<f32>(pixel) + 0.5) * view.viewport.zw, distance);
        n = (inputs.to_view * vec4<f32>(faces, 0.0)).xyz;
        let wanted = inputs.radius * pixels_at(distance);
        long = min(wanted, inputs.most);
        reach = inputs.radius * long / wanted;
    }
    // Every other texel begins with the other slice, so that the first ones of a tile look all around.
    let first = (id.x + id.y) & 1u;
    if long > 1.5 { closed = closed_in(id.xy, p, n, long, reach, vec2<f32>(texels), first); }
    if TRIAL_GTAO_OPEN != 0u {
        if closed.w > OPEN { atomicStore(&around, 1u); }
        workgroupBarrier();
    }
    if long > 1.5 && (TRIAL_GTAO_OPEN == 0u || atomicLoad(&around) != 0u) {
        closed += closed_in(id.xy, p, n, long, reach, vec2<f32>(texels), 1u - first);
    }
    if !inside { return; }
    // The open way is as long as much is open, so that means of several texels lean to those that see the most.
    // It is taken a little shorter than it is, or nothing at all would be left of the normal where everything is closed.
    let way = closed.xyz * -1.48 / f32(SLICES) * mat3x3<f32>(inputs.to_view[0].xyz, inputs.to_view[1].xyz, inputs.to_view[2].xyz);
    textureStore(raw_out, id.xy, vec4<f32>(way, clamp(closed.w / f32(SLICES), 0.0, 1.0)));
    textureStore(surface_out, id.xy, vec4<u32>(bitcast<u32>(distance), pack4x8snorm(vec4<f32>(faces, 0.0)), 0u, 0u));
}

/// acos to within 0.0001 (Abramowitz and Stegun, 4.4.45).
fn angle_of(cosine: f32) -> f32 {
    let x = abs(cosine);
    let angle = (((-0.0187293 * x + 0.0742610) * x - 0.2121144) * x + 1.5707288) * sqrt(max(1.0 - x, 0.0));
    return select(angle, PI - angle, cosine < 0.0);
}

/// What one slice loses: in view space the way it leans, and the closed share.
fn closed_in(at: vec2<u32>, p: vec3<f32>, n: vec3<f32>, long: f32, reach: f32, size: vec2<f32>, slice: u32) -> vec4<f32> {
    let to_eye = select(normalize(-p), vec3<f32>(0.0, 0.0, 1.0), is_ortho());
    // Sixteen directions and four offsets in every 4 x 4 texels, which the next pass averages. They are the same in
    // each frame, as TAA doesn't take all of a pattern that turns out of a picture that stands still.
    let turn = (f32(((at.x + at.y) & 3u) << 2u) + f32(at.x & 3u)) / 16.0;
    let shift = f32((at.y - at.x) & 3u) * 0.25;
    let middle = vec2<f32>(at) + 0.25;
    // Around the way to the eye, as directions spread evenly over the image are not even towards its corners.
    let right = normalize(vec3<f32>(1.0, 0.0, 0.0) - to_eye * to_eye.x);
    let above = cross(to_eye, right);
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
    let closed = share * (0.5 * cos_n + g * sin_n - 0.5 * width * sin_n
        + 0.5 * ((dot(c, c) - 1.0) * cos_n + dot(s, c) * sin_n));
    let c3 = dot(c * c, c);
    let s3 = dot(s * s, s);
    let lost = share / 3.0 * (side * ((3.0 * (c.x + c.y) - c3) * sin_n - s3 * cos_n) + to_eye * (c3 * cos_n - s3 * sin_n));
    return vec4<f32>(lost, closed);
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

/// What a half-size texel holds over the frames: the open way and the closed share, its distance, how many frames are in
/// it, and how far a frame has been off the mean of late.
struct Kept { closed: vec4<f32>, distance: f32, count: f32, swing: f32 }
/// Frames that count for what stands still, and under a camera that moves. The jitter repeats after eight.
const STILL_FRAMES = 31.0;
const MOVING_FRAMES = 12.0;
/// The share of a change that is taken for a real one even where nothing ever swung.
const CALM = 0.06;
/// How far beside its place, as a share of the distance, something may have been a frame ago and still be the same surface. The
/// distance is kept to 0.4 %. With more than that the depth of a curtain's fold takes over the light of the fold before it.
const SAME_PLACE = 0.01;
/// Swings count up to here under a camera that moves. What just came into view beside an edge has the swing of that edge.
const MOVING_SWING = 0.1;

/// A frame that is no further than this from the mean, a step and a half of what the bits hold, is where the mean is going.
const THERE = vec4<f32>(1.5 / 511.0, 1.5 / 511.0, 1.5 / 511.0, 1.5 / 2046.0);

/// In 62 bits. `chance`, 0 to 1, rounds up or down, or a long mean would never get to where it is going. Once it `is_there`
/// the light is rounded to what is nearest, or a picture in which nothing moves would never come to rest.
fn pack_kept(k: Kept, chance: f32, is_there: bool) -> vec2<u32> {
    let up = select(chance, 0.5, is_there);
    let way = vec3<u32>(clamp(k.closed.xyz * 0.5 + 0.5, vec3<f32>(0.0), vec3<f32>(1.0)) * 1022.0 + up);
    let share = u32(clamp(k.closed.w, 0.0, 1.0) * 2046.0 + up);
    let far = select(0u, u32(clamp((log2(max(k.distance, 1.0e-6)) + 7.0) * 85.0, 1.0, 2047.0)), k.distance > 0.0);
    let swing = u32(clamp(k.swing, 0.0, 1.0) * 30.0 + chance);
    return vec2<u32>(share | (way.x << 11u) | (way.y << 21u), way.z | (far << 10u) | (u32(k.count) << 21u) | (swing << 26u));
}
fn closed_of(bits: vec2<u32>) -> vec4<f32> {
    let way = vec3<u32>(bits.x >> 11u, bits.x >> 21u, bits.y) & vec3<u32>(1023u);
    return vec4<f32>((vec3<f32>(way) - 511.0) / 511.0, f32(bits.x & 2047u) / 2046.0);
}
fn unpack_kept(bits: vec2<u32>) -> Kept {
    let far = (bits.y >> 10u) & 2047u;
    return Kept(closed_of(bits), select(0.0, exp2((f32(far) + 0.5) / 85.0 - 7.0), far != 0u), f32((bits.y >> 21u) & 31u), f32((bits.y >> 26u) & 31u) / 30.0);
}

/// What was known a frame ago of the surface that a pixel shows now. `steep` is how much the distance changes from one
/// texel to the next.
fn kept_before(pixel: vec2<u32>, distance: f32, moved: vec2<f32>, steep: f32) -> Kept {
    var found = Kept(vec4<f32>(0.0), 0.0, 0.0, 0.0);
    let size = vec2<i32>(textureDimensions(kept_map));
    let uv = (vec2<f32>(pixel) + 0.5) * view.viewport.zw;
    // How far away it was from the last camera.
    let here = place(uv, distance) * mat3x3<f32>(inputs.to_view[0].xyz, inputs.to_view[1].xyz, inputs.to_view[2].xyz);
    let clip = view.prev_view_proj * vec4<f32>(here + view.camera_pos - view.prev_camera_pos, 1.0);
    let was = select(clip.w, inputs.far - clip.z * (inputs.far - view.near), is_ortho());
    let at = ((uv - moved) * view.viewport.xy - 0.5) * 0.5;
    let corner = floor(at);
    let f = at - corner;
    var total = 0.0;
    for (var i = 0u; i < 4u; i++) {
        let step = vec2<f32>(f32(i & 1u), f32(i >> 1u));
        let texel = vec2<i32>(corner + step);
        if any(texel < vec2<i32>(0)) || any(texel >= size) { continue; }
        let one = unpack_kept(textureLoad(kept_map, texel, 0).xy);
        if one.distance <= 0.0 || abs(one.distance - was) > SAME_PLACE * was + 2.0 * steep { continue; }
        let sides = mix(1.0 - f, f, step);
        let weight = sides.x * sides.y;
        found.closed += one.closed * weight;
        found.count += one.count * weight;
        found.swing += one.swing * weight;
        total += weight;
    }
    if total < 0.05 { return Kept(vec4<f32>(0.0), 0.0, 0.0, 0.0); }
    found.closed /= total;
    found.count /= total;
    found.swing /= total;
    return found;
}

/// Mixes a frame into the mean of the ones before it.
///
/// The jitter shows an edge in some of its eight frames and not in others, and a thing that comes by or goes away changes
/// the same texels. What the jitter does comes back, so it stays within what the texel has swung by of late. What goes
/// beyond that is real, and the mean starts anew.
///
/// Under a camera that moves much of the image has just come into view, and the closest thing to its past is that of what
/// was in front of it. A limit from which on the mean starts anew would leave patches of old light, with edges that flicker.
/// So there the mean stays, and is only never far from the frame. In a dark gap the same difference is a larger share of the
/// light, so there it is smaller.
fn over_frames(now: vec4<f32>, texel: vec2<u32>, distance: f32, steep: f32) -> vec2<u32> {
    let chance = random(vec3<u32>(texel, view.frame));
    if inputs.keep == 0u { return pack_kept(Kept(now, distance, 1.0, 0.0), chance, true); }
    let pixel = texel * 2u;
    let moved = unpack2x16float(textureLoad(motion, pixel, 0).x);
    let still = length(moved * view.viewport.xy) < 1.0 / 512.0;
    var old: Kept;
    if still {
        // Also where the jitter shows one surface and then the one behind it: what belongs to neither alone stands still.
        let bits = textureLoad(kept_map, texel, 0).xy;
        // The sky has no use for it, but the leaf that is there in the next frame does.
        if distance <= 0.0 { return bits; }
        old = unpack_kept(bits);
    } else {
        if distance <= 0.0 { return vec2<u32>(0u); }
        old = kept_before(pixel, distance, moved, steep);
    }
    var count = min(old.count, select(MOVING_FRAMES, STILL_FRAMES, still) - 1.0);
    var swing = 0.0;
    // What begins anew has nothing to be the mean of either. Under a camera that moves it is always left to chance.
    var is_there = still;
    if count >= 1.0 {
        let off = abs(now - old.closed);
        is_there = still && all(off < THERE);
        swing = max(off.w, 0.5 * max(off.x, max(off.y, off.z)));
        if still {
            if swing > CALM + 1.75 * old.swing { count = 0.0; is_there = true; }
        } else {
            let most = vec4<f32>(2.0, 2.0, 2.0, 1.0) * CALM * clamp(2.0 * (1.0 - now.w), 0.15, 1.0);
            old.closed = now + clamp(old.closed - now, -most, most);
            swing = min(swing, MOVING_SWING);
        }
    } else {
        count = 0.0;
    }
    let mean = select(mix(old.closed, now, 1.0 / (count + 1.0)), now, is_there);
    return pack_kept(Kept(mean, distance, count + 1.0, max(swing, old.swing * 0.97)), chance, is_there);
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
    let texels = vec2<i32>(textureDimensions(kept_out));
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
        let surface = textureLoad(surface_map, at, 0).xy;
        near_distance[i] = bitcast<f32>(surface.x);
        if TRIAL_GTAO_ONCE != 0u {
            near_faces[i] = surface.y;
        } else {
            near_faces[i] = pack4x8snorm(vec4<f32>(world_normal_at(vec2<u32>(at) * 2u), 0.0));
        }
    }
    workgroupBarrier();
    if index == 0u { closes = atomicLoad(&some) != 0u; }
    let middle = (local.y + REACH) * ROW + local.x + REACH;
    // Most of an outdoor view is open, and there is nothing to average.
    if !workgroupUniformLoad(&closes) {
        if inside { textureStore(kept_out, at, vec4<u32>(over_frames(vec4<f32>(0.0), at, near_distance[middle], steep_at(middle)), 0u, 0u)); }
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
    textureStore(kept_out, at, vec4<u32>(over_frames(sum / max(total, 1.0e-3), at, near_distance[middle], steep_at(middle)), 0u, 0u));
}
/// How much the distance changes from a texel to the next, on the sides where the surface goes on.
fn steep_at(i: u32) -> f32 {
    let d = near_distance[i];
    let across = min(abs(near_distance[i - 1u] - d), abs(near_distance[i + 1u] - d));
    return across + min(abs(near_distance[i - ROW] - d), abs(near_distance[i + ROW] - d));
}

/// Each invocation writes the four pixels around one texel and the three after it.
@compute @workgroup_size(8, 8)
fn cs_gtao_spread(@builtin(global_invocation_id) id: vec3<u32>) {
    let size = textureDimensions(closed_out);
    if any(id.xy * 2u >= size) { return; }
    let last = textureDimensions(kept_map) - 1u;
    var closed: array<vec4<f32>, 4>;
    var surface: array<vec4<f32>, 4>;
    var some = vec4<f32>(0.0);
    for (var i = 0u; i < 4u; i++) {
        closed[i] = closed_of(textureLoad(kept_map, min(id.xy + vec2<u32>(i & 1u, i >> 1u), last), 0).xy);
        some = max(some, abs(closed[i]));
    }
    // Most of an outdoor view is open.
    let open = all(some == vec4<f32>(0.0));
    if !open {
        for (var i = 0u; i < 4u; i++) {
            let at = min(id.xy + vec2<u32>(i & 1u, i >> 1u), last);
            let bits = textureLoad(surface_map, at, 0).xy;
            surface[i] = vec4<f32>(face_of(at, bits), bitcast<f32>(bits.x));
        }
    }
    for (var part = 0u; part < 4u; part++) {
        // Even pixels have a texel of their own, odd ones lie between two.
        let odd = vec2<u32>(part & 1u, part >> 1u);
        let pixel = id.xy * 2u + odd;
        var sum = vec4<f32>(0.0);
        // At the sampled pixel only the first texel can contribute. Its
        // weight divides out. Sky can retain old occlusion for a later leaf.
        if TRIAL_GTAO_CENTRE != 0u && part == 0u {
            textureStore(closed_out, pixel, select(vec4<f32>(0.0), closed[0], !open && surface[0].w > 0.0));
            continue;
        }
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
