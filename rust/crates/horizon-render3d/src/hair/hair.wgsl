// hair.wgsl: strands of hair. Put it after common.wgsl, types.wgsl, geometry.wgsl, gusts.wgsl, wind.wgsl and resolve.wgsl.
//
// `cs_hair` brings the points of the strands that a view draws from the head at rest to where the bones of this frame have them.
// `vs_hair` makes a ribbon of each strand that faces the camera, and `fs_hair` writes it into the G-buffer. A strand is at least one
// pixel wide. What it is thinner than that, it leaves out: the share of the pixels it covers is that of its real width. The pixels
// change from frame to frame through eight steps, the same number as TAA has places for a pixel, so their mean stands still.
struct GpuHair {                      // 160 bytes
    low: vec3<f32>, points: u32,      // points of a strand in the file
    size: vec3<f32>, steps: u32,      // points of a strand that is drawn
    root: vec3<f32>, width: f32,      // meters near the root
    tip: vec3<f32>, roughness: f32,
    instance: u32, strands: u32,
    fade_from: f32,                   // the strand from which on they get thinner, down to nothing at the last one
    pixel: f32,                       // the size of a pixel at a depth of 1, in meters
    changes: u32, pad_0: u32, pad_1: u32, pad_2: u32,
    bones: array<vec4<u32>, 4>,       // two numbers of 16 bits for each pair
}
@group(0) @binding(0) var<uniform> view: GpuView;
@group(0) @binding(1) var<uniform> hair: GpuHair;
/// Three words a point, see `Groom::words`.
@group(0) @binding(2) var<storage, read> groom: array<u32>;
@group(0) @binding(3) var<storage, read_write> posed_out: array<u32>;
@group(0) @binding(4) var<storage, read> posed_hair: array<u32>;

/// Words of a point in `posed_hair`: the place relative to the camera, the tangent, how far it came since the last frame, and the
/// direction out of the hair in the upper half of the last one.
const POSED_WORDS = 6u;
const MOST_STEPS = 32u;

fn fold(n: vec3<f32>) -> vec2<f32> {
    let p = n.xy / max(abs(n.x) + abs(n.y) + abs(n.z), 1.0e-9);
    return select((1.0 - abs(p.yx)) * select(vec2<f32>(-1.0), vec2<f32>(1.0), p >= vec2<f32>(0.0)), p, n.z >= 0.0);
}
fn unfold(p: vec2<f32>) -> vec3<f32> {
    var n = vec3<f32>(p, 1.0 - abs(p.x) - abs(p.y));
    n -= vec3<f32>(select(vec2<f32>(-1.0), vec2<f32>(1.0), n.xy >= vec2<f32>(0.0)) * max(-n.z, 0.0), 0.0);
    return normalize(n);
}

fn rest_place(point: u32) -> vec3<f32> {
    let xy = groom[point * 3u];
    let share = vec3<f32>(f32(xy & 0xffffu), f32(xy >> 16u), f32(groom[point * 3u + 1u] & 0xffffu)) / 65535.0;
    return hair.low + hair.size * share;
}
/// The two bones of a point as places in `instances`, and the share of the second.
struct Holds { bones: vec2<u32>, share: f32 }
fn holds(point: u32) -> Holds {
    let weight = groom[point * 3u + 1u] >> 16u;
    let pair = weight & 15u;
    let two = hair.bones[pair >> 2u][pair & 3u];
    let pose = instances[hair.instance].pose;
    let last = instances[pose].user;
    return Holds(min(vec2<u32>(two & 0xffffu, two >> 16u), vec2<u32>(last)) + pose + 1u, f32(weight >> 4u) / 4095.0);
}
fn held(by: Holds, p: vec3<f32>, before: bool) -> vec3<f32> {
    let at = vec4<f32>(p, 1.0);
    let first = on_bone(by.bones.x, at, before);
    if by.share <= 0.0 { return first; }
    return mix(first, on_bone(by.bones.y, at, before), by.share);
}

var<workgroup> strand: array<vec3<f32>, MOST_STEPS>;

/// A strand for each group.
@compute @workgroup_size(32)
fn cs_hair(@builtin(workgroup_id) group: vec3<u32>, @builtin(local_invocation_index) step: u32) {
    let first = group.x * hair.points;
    let is_there = step < hair.steps;
    var next = 0u;
    var came = vec3<f32>(0.0);
    var out = vec3<f32>(0.0, 1.0, 0.0);
    if is_there {
        // A Catmull-Rom curve through the points of the file.
        let along = f32(step) * f32(hair.points - 1u) / f32(hair.steps - 1u);
        let k = min(u32(along), hair.points - 2u);
        let r = along - f32(k);
        let b = rest_place(first + k);
        let c = rest_place(first + k + 1u);
        var p = b;
        if r > 0.0 {
            var a = 2.0 * b - c;
            var d = 2.0 * c - b;
            if k > 0u { a = rest_place(first + k - 1u); }
            if k + 2u < hair.points { d = rest_place(first + k + 2u); }
            p = b + 0.5 * r * (c - a + r * (2.0 * a - 5.0 * b + 4.0 * c - d + r * (3.0 * (b - c) + d - a)));
        }
        let by = holds(first + k);
        let then = holds(first + k + 1u);
        var now = held(by, p, false);
        var before = held(by, p, true);
        if r > 0.0 {
            now = mix(now, held(then, p, false), r);
            before = mix(before, held(then, p, true), r);
        }
        let place = from_eye(instances[hair.instance].world, now, view.camera_pos);
        // Both from the same eye, so that hair that stands still has moved by exactly nothing.
        came = from_eye(instances[hair.instance].prev_world, before, view.camera_pos) - place;
        next = u32(r > 0.5);
        let nearest = first + k + next;
        let normal = unfold(unpack4x8unorm(groom[nearest * 3u + 2u]).xy * 2.0 - 1.0);
        let main = holds(nearest);
        let bone = select(main.bones.x, main.bones.y, main.share > 0.5);
        let turned = vec3<f32>(dot(instances[bone].world[0].xyz, normal), dot(instances[bone].world[1].xyz, normal), dot(instances[bone].world[2].xyz, normal));
        let world = instances[hair.instance].world;
        out = normalize(vec3<f32>(dot(world[0].xyz, turned), dot(world[1].xyz, turned), dot(world[2].xyz, turned)) + vec3<f32>(0.0, 1.0e-9, 0.0));
        strand[step] = place;
    }
    workgroupBarrier();
    if !is_there { return; }
    let after = min(step + 1u, hair.steps - 1u);
    let way = strand[after] - strand[max(step, 1u) - 1u];
    let place = strand[step];
    let at = (group.x * hair.steps + step) * POSED_WORDS;
    posed_out[at] = bitcast<u32>(place.x);
    posed_out[at + 1u] = bitcast<u32>(place.y);
    posed_out[at + 2u] = bitcast<u32>(place.z);
    posed_out[at + 3u] = pack2x16snorm(fold(normalize(way + vec3<f32>(0.0, 1.0e-9, 0.0))));
    posed_out[at + 4u] = pack2x16float(came.xy);
    posed_out[at + 5u] = (pack2x16float(vec2<f32>(came.z, 0.0)) & 0xffffu) | (pack4x8unorm(vec4<f32>(fold(out) * 0.5 + 0.5, 0.0, 0.0)) << 16u);
}

struct Ribbon {
    @builtin(position) clip: vec4<f32>,
    @location(0) position: vec3<f32>,
    @location(1) normal: vec3<f32>,
    @location(2) tangent: vec3<f32>,
    @location(3) came: vec3<f32>,
    /// From the root to the tip, the share of its pixels that the strand covers, and how much light comes to it.
    @location(4) along: vec3<f32>,
    @location(5) @interpolate(flat, first) chance: f32,
}

fn chance_of(strand: u32) -> f32 {
    var h = strand * 0x9e3779b9u;
    h = (h ^ (h >> 16u)) * 0x85ebca6bu;
    return f32((h ^ (h >> 13u)) & 0xffffu) / 65536.0;
}

@vertex
fn vs_hair(@builtin(vertex_index) vertex: u32, @builtin(instance_index) number: u32) -> Ribbon {
    let step = vertex >> 1u;
    let at = (number * hair.steps + step) * POSED_WORDS;
    let place = vec3<f32>(bitcast<f32>(posed_hair[at]), bitcast<f32>(posed_hair[at + 1u]), bitcast<f32>(posed_hair[at + 2u]));
    let tangent = unfold(unpack2x16snorm(posed_hair[at + 3u]));
    let last = posed_hair[at + 5u];
    let along = f32(step) / f32(hair.steps - 1u);
    let in_file = u32(along * f32(hair.points - 1u) + 0.5);
    let kept = unpack4x8unorm(groom[(number * hair.points + in_file) * 3u + 2u]);

    let sight = vec3<f32>(view.view_proj[0].z, view.view_proj[1].z, view.view_proj[2].z);
    let to_eye = select(-place, sight, (view.flags & VIEW_ORTHO) != 0u);
    let across = cross(tangent, to_eye);
    let side = across * inverseSqrt(max(dot(across, across), 1.0e-12));
    let deep = max((view.view_proj * vec4<f32>(place, 1.0)).w, view.near);
    let pixel = hair.pixel * deep;
    // Thinner to the tip. The last strands of a selection go out one by one as fewer are drawn.
    let ends = clamp((f32(hair.strands) - f32(number)) / max(f32(hair.strands) - hair.fade_from, 1.0), 0.0, 1.0);
    let real = hair.width * kept.w * mix(1.0, 0.42, smoothstep(0.55, 1.0, along)) * ends;
    let wide = max(real, pixel);

    let edge = f32(vertex & 1u) - 0.5;
    let position = place + side * (edge * wide);
    var out: Ribbon;
    out.clip = view.view_proj * vec4<f32>(position, 1.0);
    out.position = position;
    out.normal = unfold(unpack4x8unorm(last >> 16u).xy * 2.0 - 1.0);
    out.tangent = tangent;
    out.came = vec3<f32>(unpack2x16float(posed_hair[at + 4u]), unpack2x16float(last).x);
    out.along = vec3<f32>(along, real / wide, kept.z);
    out.chance = chance_of(number);
    return out;
}

struct HairPixel {
    @location(0) color: vec4<f32>,
    @location(1) normal: u32,
    @location(2) params: vec4<f32>,
    @location(3) emissive: vec4<f32>,
    @location(4) motion: u32,
}

/// Interleaved gradient noise (Jimenez 2014), another one for each strand, moved on by an eighth in each frame.
fn left_out(pixel: vec2<f32>, chance: f32) -> f32 {
    let even = fract(52.9829189 * fract(dot(pixel, vec2<f32>(0.06711056, 0.00583715))));
    let turn = select(0u, view.frame & 7u, hair.changes != 0u);
    let step = ((turn & 1u) << 2u) | (turn & 2u) | (turn >> 2u);
    return fract(even + chance + f32(step) * 0.125);
}

/// The layout of the G-buffer is that of shade.wgsl. For `CLASS_HAIR` the metallic value and the clearcoat hold the tangent, and the
/// roughness of the clearcoat a number of the strand.
@fragment
fn fs_hair(in: Ribbon) -> HairPixel {
    if in.along.y < 1.0 && left_out(floor(in.clip.xy), in.chance) >= in.along.y { discard; }
    // Darker at the root, and no strand is quite like the next one.
    let base = mix(hair.root, hair.tip, smoothstep(0.1, 1.0, in.along.x)) * mix(0.65, 1.0, smoothstep(0.0, 0.18, in.along.x)) * (0.8 + 0.4 * in.chance);
    let tangent = fold(normalize(in.tangent)) * 0.5 + 0.5;
    var out: HairPixel;
    out.color = vec4<f32>(sqrt(clamp(base, vec3<f32>(0.0), vec3<f32>(1.0))), tangent.x);
    out.normal = pack2x16snorm(fold(normalize(in.normal)));
    out.params = vec4<f32>(hair.roughness, in.along.z, tangent.y, f32(CLASS_HAIR | (u32(in.chance * 15.99) << 4u)) / 255.0);
    out.emissive = vec4<f32>(0.0);
    let before = in.position + in.came + view.camera_pos - view.prev_camera_pos;
    out.motion = pack2x16float(motion_from(vec4<f32>(before, 1.0), vec4<f32>(in.position, 1.0)));
    return out;
}
