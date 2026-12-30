// hair.wgsl: strands of hair. Put it after common.wgsl, types.wgsl, geometry.wgsl, gusts.wgsl, wind.wgsl and resolve.wgsl.
//
// `cs_hair` brings the points of the strands that a view draws from the head at rest to where the bones of this frame have them.
// `vs_hair` makes a ribbon of each strand that faces the camera, and `fs_hair` writes it into the G-buffer. A strand is at least one
// pixel wide. What it is thinner than that, it leaves out: the share of the pixels it covers is that of its real width. The pixels
// change from frame to frame and come back after 32, less than TAA takes the mean of where nothing moves, so that stands still.
struct GpuHair {                      // 256 bytes
    low: vec3<f32>, points: u32,      // points of a strand in the file
    size: vec3<f32>, steps: u32,      // points of a strand that is drawn
    root: vec3<f32>, width: f32,      // meters near the root
    tip: vec3<f32>, roughness: f32,
    instance: u32, strands: u32,
    fade_from: f32,                   // the strand from which on they get thinner, down to nothing at the last one
    pixel: f32,                       // the size of a pixel at a depth of 1, in meters
    changes: u32,
    tip_width: f32,
    clumping: f32,                    // these four from 0 to 1, `wave` and `frizz` in meters
    frizz: f32,
    bones: array<vec4<u32>, 4>,       // two numbers of 16 bits for each pair
    wave: f32,
    wave_length: f32,                 // meters
    strand_words: u32,                // where in `groom` the words of the strands begin, and those of the guides
    guide_words: u32,
    regions: array<vec4<f32>, 5>,     // density, length of loose hair, length of hair that is tied back. The last number of the first two is
                                      // how much darker the roots are, and how much one strand differs from the next, both from 0 to 1.
                                      // That of the third and the fourth: meters of the widest wave and of the most frizz
}
@group(0) @binding(0) var<uniform> view: GpuView;
@group(0) @binding(1) var<uniform> hair: GpuHair;
/// Three words for each point of a strand, four for each strand and two for each point of a guide, see `Groom::words`.
@group(0) @binding(2) var<storage, read> groom: array<u32>;
@group(0) @binding(3) var<storage, read_write> posed_out: array<u32>;
@group(0) @binding(4) var<storage, read> posed_hair: array<u32>;

/// Words of a point in `posed_hair`: the place relative to the camera, the tangent, how far it came since the last frame, and the
/// direction out of the hair in the upper half of the last one.
const POSED_WORDS = 6u;
const MOST_STEPS = 32u;
/// The least share of its pixels that a strand tip covers, see `hair_solid` in trial.rs.
const TRIAL_HAIR_SOLID = 0.35;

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
/// What belongs to a whole strand.
struct Whole {
    guide: u32,
    /// Meters from the root to the tip, as in the file.
    long: f32,
    density: f32,
    /// How much of it there is. What is more than 1 goes on straight from the tip.
    length: f32,
    /// It is tied back or hangs from the knot, so that its bones hold it.
    is_held: bool,
}
fn whole(strand: u32) -> Whole {
    let at = hair.strand_words + strand * 4u;
    let word = groom[at];
    let by_guides = unpack2x16float(groom[at + 2u]);
    let region = hair.regions[min((word >> 16u) & 7u, 4u)];
    let is_tied = ((word >> 19u) & 1u) != 0u;
    return Whole(word & 0xffffu, bitcast<f32>(groom[at + 1u]), region.x * by_guides.y, select(region.y, region.z, is_tied) * by_guides.x, is_tied || ((word >> 16u) & 7u) == 4u);
}
/// How far a strand is drawn to its guide, from 0 to 1, and how far waves and frizz go to the side, in meters: what the figure says
/// and what is set for its guides.
struct Combed { clump: f32, wave: f32, frizz: f32 }
fn combed(strand: u32) -> Combed {
    let more = unpack4x8unorm(groom[hair.strand_words + strand * 4u + 3u]);
    let most = vec2<f32>(hair.regions[2].w, hair.regions[3].w);
    return Combed(min(hair.clumping + more.x, 1.0), min(hair.wave + more.y * most.x, most.x), min(hair.frizz + more.z * most.y, most.y));
}
fn guide_place(guide: u32, point: u32) -> vec3<f32> {
    let at = hair.guide_words + (guide * hair.points + point) * 2u;
    return hair.low + hair.size * vec3<f32>(f32(groom[at] & 0xffffu), f32(groom[at] >> 16u), f32(groom[at + 1u])) / 65535.0;
}
fn rest_normal(point: u32) -> vec3<f32> {
    return unfold(unpack4x8unorm(groom[point * 3u + 2u]).xy * 2.0 - 1.0);
}

fn hashed(n: u32) -> f32 {
    var h = n * 0x9e3779b9u;
    h = (h ^ (h >> 15u)) * 0xc2b2ae35u;
    return f32((h ^ (h >> 13u)) & 0xffffu) / 65536.0;
}
/// A smooth line through random values from -1 to 1, one at each whole number.
fn wander(at: f32, seed: u32) -> f32 {
    let k = u32(at);
    let r = at - f32(k);
    return mix(hashed(seed + k), hashed(seed + k + 1u), r * r * (3.0 - 2.0 * r)) * 2.0 - 1.0;
}

/// How far clumps, waves and frizz move a point of a strand, on the figure at rest. `along` is its place in points of the file,
/// `way` the direction of the strand, and `apart` the meters between two points that are drawn. The root stays where it is, and
/// nothing goes deeper into the head than it was.
fn styled(strand: u32, own: Whole, along: f32, p: vec3<f32>, way: vec3<f32>, normal: vec3<f32>, apart: f32) -> vec3<f32> {
    var off = vec3<f32>(0.0);
    let last = f32(hair.points - 1u);
    let share = min(along / last, 1.0);
    let style = combed(strand);
    if style.clump > 0.0 {
        let k = min(u32(along), hair.points - 2u);
        let to = mix(guide_place(own.guide, k), guide_place(own.guide, k + 1u), min(along - f32(k), 1.0)) - p;
        // A short hair beside a long guide stays where it is.
        off += to * style.clump * 0.85 * share * sqrt(share) * (1.0 - smoothstep(0.012, 0.03, length(to)));
    }
    if style.wave <= 0.0 && style.frizz <= 0.0 { return off; }
    let across = cross(way, normal);
    let side = across * inverseSqrt(max(dot(across, across), 1.0e-12));
    let up = cross(side, way);
    let s = own.long * along / last;
    let room = min(own.long * 10.0, 1.0);
    if style.wave > 0.0 {
        // The strands around a guide swing together. Fewer than three points on a wave can't show it.
        let turn = 6.2831853 * (s / hair.wave_length + hashed(own.guide)) + hashed(strand) - 0.5;
        let far = style.wave * room * smoothstep(0.0, 0.05, s) * (1.0 - smoothstep(0.3, 0.6, apart / hair.wave_length));
        off += (side * sin(turn) + up * (0.5 - 0.5 * cos(turn))) * far;
    }
    if style.frizz > 0.0 {
        let own_share = hashed(strand + 77u);
        let far = style.frizz * (0.25 + 1.5 * own_share * own_share) * room * smoothstep(0.0, 0.05, s) * (1.0 - smoothstep(0.03, 0.06, apart));
        off += (side * wander(s * 40.0, strand * 61u) + up * abs(wander(s * 40.0, strand * 61u + 31u))) * far;
    }
    return off;
}

/// How far the wind moves a point of a strand, in the axes of the world. `s` is its way from the root in meters and `out` the direction
/// out of the hair. Hair that its bones hold only flutters here, because the wind moves the bones.
fn blown(own: Whole, s: f32, out: vec3<f32>, before: bool) -> vec3<f32> {
    let foot = vec2<f32>(instances[hair.instance].world[0].w, instances[hair.instance].world[2].w);
    let gust = gust_at(foot, false, before);
    let phase = u32(hashed(own.guide) * 64.0);
    let swings = vec3<f32>(wind_at(phase, gust.x, false, before)) / 2047.0;
    let across = f32(wind_at(phase + 16u, gust.x, false, before).y) / 2047.0;
    let way = vec2<f32>(way_at(0u, gust.y, before)) / 1023.0;
    let far = select(0.45 * vec3<f32>(1.0, 0.5, 0.25), vec3<f32>(0.0, 0.06, 0.05), own.is_held) * min(s, 0.3) * smoothstep(0.01, 0.2, s);
    let along = dot(swings, far);
    let aside = across * far.y;
    var off = vec3<f32>(along * way.x - aside * way.y, 0.0, along * way.y + aside * way.x);
    // Nothing is blown into the head, and a strand that is blown aside doesn't get longer.
    off -= out * min(dot(off, out), 0.0);
    off.y += 0.5 * dot(off, off) / max(s, 0.02);
    return off;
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
        let own = whole(group.x);
        // A Catmull-Rom curve through the points of the file.
        let along = own.length * f32(step) * f32(hair.points - 1u) / f32(hair.steps - 1u);
        let k = min(u32(along), hair.points - 2u);
        // More than 1 past the last point of the file.
        let past = along - f32(k);
        let r = min(past, 1.0);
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
        let way = normalize(c - b + vec3<f32>(0.0, -1.0e-7, 0.0));
        p += (c - b) * (past - r);
        p += styled(group.x, own, along, p, way, normalize(mix(rest_normal(first + k), rest_normal(first + k + 1u), r) + vec3<f32>(0.0, 1.0e-6, 0.0)),
            own.long * own.length / f32(hair.steps - 1u));
        let by = holds(first + k);
        let then = holds(first + k + 1u);
        var now = held(by, p, false);
        var before = held(by, p, true);
        if r > 0.0 {
            now = mix(now, held(then, p, false), r);
            before = mix(before, held(then, p, true), r);
        }
        var place = from_eye(instances[hair.instance].world, now, view.camera_pos);
        // Both from the same eye, so that hair that stands still has moved by exactly nothing.
        var was = from_eye(instances[hair.instance].prev_world, before, view.camera_pos);
        next = u32(r > 0.5);
        let nearest = first + k + next;
        let normal = rest_normal(nearest);
        let main = holds(nearest);
        let bone = select(main.bones.x, main.bones.y, main.share > 0.5);
        let turned = vec3<f32>(dot(instances[bone].world[0].xyz, normal), dot(instances[bone].world[1].xyz, normal), dot(instances[bone].world[2].xyz, normal));
        let world = instances[hair.instance].world;
        out = normalize(vec3<f32>(dot(world[0].xyz, turned), dot(world[1].xyz, turned), dot(world[2].xyz, turned)) + vec3<f32>(0.0, 1.0e-9, 0.0));
        if view.wind.about.z > 0.0 {
            let s = own.long * along / f32(hair.points - 1u);
            place += blown(own, s, out, false);
            was += blown(own, s, out, true);
        }
        came = was - place;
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
    /// How light the strand is and how much it mirrors, from 0 to 1. It is much the same for all strands of a lock.
    @location(6) @interpolate(flat, first) tone: f32,
    @location(7) @interpolate(flat, first) number: u32,
    @location(8) in_file: f32,
}

fn chance_of(strand: u32) -> f32 {
    var h = strand * 0x9e3779b9u;
    h = (h ^ (h >> 16u)) * 0x85ebca6bu;
    return f32((h ^ (h >> 13u)) & 0xffffu) / 65536.0;
}

/// Strands whose roots are within a few millimeters of each other make up a lock. Without locks all strands differ by themselves, and
/// the mean of the many in a pixel looks like a single smooth sheet.
fn tone_of(strand: u32) -> f32 {
    let at = strand * hair.points * 3u;
    let root = vec3<f32>(f32(groom[at] & 0xffffu), f32(groom[at] >> 16u), f32(groom[at + 1u] & 0xffffu)) / 65535.0 * hair.size;
    let cell = vec3<u32>(root / 0.0035);
    return mix(hashed(cell.x * 73u + cell.y * 5779u + cell.z * 91813u), hashed(strand + 40503u), 0.35);
}

/// The share of its pixels that a strand covers where it is thinner than them. A pixel that is hit in every tenth frame is a dot that
/// comes and goes. So of ten strands that each cover a tenth, three cover a third and the others have ended, each at a place of its own.
/// Together they cover the same.
fn covers(share: f32, strand: u32, along: f32) -> f32 {
    // Keep the fine roots as they were. Away from the scalp, favor fewer continuous tips at the same mean coverage.
    let solid = TRIAL_HAIR_SOLID * smoothstep(0.18, 0.62, along);
    if solid <= 0.0 || share >= solid { return share; }
    let stay = share / max(solid, 0.01);
    // Those next to the border between the ones that end and the ones that stay are in between, so that none goes in one step as the
    // camera comes closer.
    let between = max(0.4 * min(stay, 1.0 - stay), 1.0e-4);
    return solid * clamp((stay - hashed(strand + 1313u)) / between + 0.5, 0.0, 1.0);
}

@vertex
fn vs_hair(@builtin(vertex_index) vertex: u32, @builtin(instance_index) number: u32) -> Ribbon {
    let step = vertex >> 1u;
    let at = (number * hair.steps + step) * POSED_WORDS;
    let place = vec3<f32>(bitcast<f32>(posed_hair[at]), bitcast<f32>(posed_hair[at + 1u]), bitcast<f32>(posed_hair[at + 2u]));
    let tangent = unfold(unpack2x16snorm(posed_hair[at + 3u]));
    let last = posed_hair[at + 5u];
    let along = f32(step) / f32(hair.steps - 1u);
    let own = whole(number);
    let in_file = u32(min(along * own.length, 1.0) * f32(hair.points - 1u) + 0.5);
    let kept = unpack4x8unorm(groom[(number * hair.points + in_file) * 3u + 2u]);

    let sight = vec3<f32>(view.view_proj[0].z, view.view_proj[1].z, view.view_proj[2].z);
    let to_eye = select(-place, sight, (view.flags & VIEW_ORTHO) != 0u);
    let across = cross(tangent, to_eye);
    let side = across * inverseSqrt(max(dot(across, across), 1.0e-12));
    let deep = max((view.view_proj * vec4<f32>(place, 1.0)).w, view.near);
    let pixel = hair.pixel * deep;
    // Thinner to the tip. The last strands of a selection go out one by one as fewer are drawn, and so do those that a region doesn't
    // want. More than there are is made up for by wider ones.
    let ends = clamp((f32(hair.strands) - f32(number)) / max(f32(hair.strands) - hair.fade_from, 1.0), 0.0, 1.0);
    let there = clamp((own.density * 1.05 - hashed(number + 7919u)) * 20.0, 0.0, 1.0) * max(own.density, 1.0);
    let real = mix(hair.width, hair.tip_width, smoothstep(0.55, 1.0, along)) * kept.w * ends * there;
    let wide = max(real, pixel);

    let edge = f32(vertex & 1u) - 0.5;
    let position = place + side * (edge * wide);
    var out: Ribbon;
    out.clip = view.view_proj * vec4<f32>(position, 1.0);
    // Behind the camera, so that nothing is left of it.
    if there <= 0.0 { out.clip = vec4<f32>(0.0, 0.0, -1.0, 1.0); }
    out.position = position;
    out.normal = unfold(unpack4x8unorm(last >> 16u).xy * 2.0 - 1.0);
    out.tangent = tangent;
    out.came = vec3<f32>(unpack2x16float(posed_hair[at + 4u]), unpack2x16float(last).x);
    out.along = vec3<f32>(along, covers(real / wide, number, along), kept.z);
    out.chance = chance_of(number);
    out.tone = tone_of(number);
    out.number = number;
    out.in_file = along * own.length;
    return out;
}

struct HairPixel {
    @location(0) color: vec4<f32>,
    @location(1) normal: u32,
    @location(2) params: vec4<f32>,
    @location(3) emissive: vec4<f32>,
    @location(4) motion: u32,
}

/// Interleaved gradient noise (Jimenez 2014), another one for each strand, moved on by an eighth in each frame. The jitter of TAA has eight
/// places too, so every eight frames the steps begin somewhere else. Otherwise each place always met the same step, and hair at rest kept a
/// pattern of dots.
fn left_out(pixel: vec2<f32>, chance: f32) -> f32 {
    let even = fract(52.9829189 * fract(dot(pixel, vec2<f32>(0.06711056, 0.00583715))));
    let turn = select(0u, view.frame & 31u, hair.changes != 0u);
    let step = (((turn & 1u) << 2u) | (turn & 2u) | ((turn >> 2u) & 1u)) + (((turn >> 3u) & 1u) << 2u) + ((turn >> 4u) << 1u);
    return fract(even + chance + f32(step) * 0.125);
}

/// The same ribbon and coverage as the color pass, at the depth it wrote.
@fragment
fn fs_hair_pick(in: Ribbon) -> @location(0) vec2<u32> {
    if in.along.y < 1.0 && left_out(floor(in.clip.xy), in.chance) >= in.along.y { discard; }
    // The groom's length can be up to four times the original.
    // A short strand can follow only a small part of a guide. Keep precision near the root
    // and still represent the large shares produced when that strand is grown.
    let share = max(0.0, in.in_file);
    let along = min(65534u, u32(round(share / (1.0 + share) * 65535.0)));
    return vec2<u32>(hair.instance, (along << 16u) | (in.number + 1u));
}

/// The layout of the G-buffer is that of shade.wgsl. For `CLASS_HAIR` the metallic value and the clearcoat hold the tangent, and the
/// roughness of the clearcoat a number of the strand.
@fragment
fn fs_hair(in: Ribbon) -> HairPixel {
    if in.along.y < 1.0 && left_out(floor(in.clip.xy), in.chance) >= in.along.y { discard; }
    let base = mix(hair.root, hair.tip, smoothstep(0.1, 1.0, in.along.x)) * mix(1.0 - hair.regions[0].w, 1.0, smoothstep(0.0, 0.18, in.along.x));
    // A strand has more or less of the pigment that all of them have, so lighter ones are also less saturated.
    let own = pow(max(base, vec3<f32>(1.0e-4)), vec3<f32>(1.0 + hair.regions[1].w * (0.5 - in.tone) * 1.3));
    let tangent = fold(normalize(in.tangent)) * 0.5 + 0.5;
    var out: HairPixel;
    out.color = vec4<f32>(sqrt(clamp(own, vec3<f32>(0.0), vec3<f32>(1.0))), tangent.x);
    out.normal = pack2x16snorm(fold(normalize(in.normal)));
    out.params = vec4<f32>(hair.roughness, in.along.z, tangent.y, f32(CLASS_HAIR | (u32(in.tone * 15.99) << 4u)) / 255.0);
    out.emissive = vec4<f32>(0.0);
    let before = in.position + in.came + view.camera_pos - view.prev_camera_pos;
    out.motion = pack2x16float(motion_from(vec4<f32>(before, 1.0), vec4<f32>(in.position, 1.0)));
    return out;
}
