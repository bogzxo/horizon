// follow.wgsl: strands of hair go along with their guides when somebody moves these, see style.rs. Put it after common.wgsl.
//
// `cs_follow` runs once for each change and not in each frame. It writes the points and the strands of a groom as hair.wgsl reads them.
struct GpuFollow {                    // 80 bytes
    low: vec3<f32>, points: u32,      // the box of the places in the file, and points of a strand
    size: vec3<f32>, strand_words: u32,
    new_low: vec3<f32>, guide_words: u32,
    new_size: vec3<f32>, guides: u32,
    is_shaded: u32,                   // whether `shades` holds something
    unused_a: u32, unused_b: u32, unused_c: u32,
}
/// How a point of a guide got to where it is. The rotation is a quaternion.
struct GpuTurn { rotation: vec4<f32>, shift: vec3<f32>, unused: f32 }

@group(0) @binding(0) var<uniform> given: GpuFollow;
/// The groom as it is in the file, see `Groom::words`.
@group(0) @binding(1) var<storage, read> in_file: array<u32>;
/// Three words for each strand, see `follow_words`, and then three for each guide, see `mark_words`.
@group(0) @binding(2) var<storage, read> follows: array<u32>;
/// For each point of each guide.
@group(0) @binding(3) var<storage, read> turns: array<GpuTurn>;
@group(0) @binding(4) var<storage, read_write> changed: array<u32>;
/// For each point its normal and the light that arrives there, as in the third word of `in_file`, after an earlier change.
@group(0) @binding(5) var<storage, read> shades: array<u32>;

/// From the root on, the share of a strand on which its root is brought back to the skin.
const ROOTED = 0.4;

fn fold(n: vec3<f32>) -> vec2<f32> {
    let p = n.xy / max(abs(n.x) + abs(n.y) + abs(n.z), 1.0e-9);
    return select((1.0 - abs(p.yx)) * select(vec2<f32>(-1.0), vec2<f32>(1.0), p >= vec2<f32>(0.0)), p, n.z >= 0.0);
}
fn unfold(p: vec2<f32>) -> vec3<f32> {
    var n = vec3<f32>(p, 1.0 - abs(p.x) - abs(p.y));
    n -= vec3<f32>(select(vec2<f32>(-1.0), vec2<f32>(1.0), n.xy >= vec2<f32>(0.0)) * max(-n.z, 0.0), 0.0);
    return normalize(n);
}

fn place_at(word: u32) -> vec3<f32> {
    let xy = in_file[word];
    return given.low + given.size * vec3<f32>(f32(xy & 0xffffu), f32(xy >> 16u), f32(in_file[word + 1u] & 0xffffu)) / 65535.0;
}

/// The guides of a strand and their shares, and where along them it begins and ends, from 0 to 1.
struct Strand { guides: vec3<u32>, shares: vec3<f32>, ends: vec2<f32> }
fn strand_of(number: u32) -> Strand {
    let a = follows[number * 3u];
    let b = follows[number * 3u + 1u];
    let shares = unpack4x8unorm(b).zw;
    return Strand(vec3<u32>(a & 0xffffu, a >> 16u, b & 0xffffu), vec3<f32>(1.0 - shares.x - shares.y, shares), unpack4x8unorm(follows[number * 3u + 2u]).xy);
}

/// What a rotation adds to `v`: exactly nothing if it is none.
fn turned(by: vec4<f32>, v: vec3<f32>) -> vec3<f32> {
    return 2.0 * cross(by.xyz, cross(by.xyz, v) + by.w * v);
}

/// How far a place on a strand goes along with its guides, and what is added to its normal. `share` is its place on the strand.
struct Gone { off: vec3<f32>, normal: vec3<f32> }
fn gone(own: Strand, share: f32, p: vec3<f32>, normal: vec3<f32>) -> Gone {
    let along = mix(own.ends.x, own.ends.y, share) * f32(given.points - 1u);
    let k = min(u32(along), given.points - 2u);
    let r = min(along - f32(k), 1.0);
    var all = Gone(vec3<f32>(0.0), vec3<f32>(0.0));
    for (var i = 0u; i < 6u; i++) {
        let weight = own.shares[i >> 1u] * select(1.0 - r, r, (i & 1u) != 0u);
        if weight <= 0.0 { continue; }
        let point = own.guides[i >> 1u] * given.points + k + (i & 1u);
        let turn = turns[point];
        all.off += weight * (turned(turn.rotation, p - place_at(given.guide_words + point * 2u)) + turn.shift);
        all.normal += weight * turned(turn.rotation, normal);
    }
    return all;
}

/// A strand for each group.
@compute @workgroup_size(32)
fn cs_follow(@builtin(workgroup_id) group: vec3<u32>, @builtin(local_invocation_index) point: u32) {
    if point >= given.points { return; }
    let own = strand_of(group.x);
    let first = group.x * given.points * 3u;
    let at = first + point * 3u;
    let p = place_at(at);
    let last = in_file[at + 2u];
    let normal = unfold(unpack4x8unorm(last).xy * 2.0 - 1.0);
    let share = f32(point) / f32(given.points - 1u);
    let now = gone(own, share, p, normal);
    // A strand stands beside its guide, so a turn of that would pull its root out of the skin or push it in.
    let root = gone(own, 0.0, place_at(first), normal).off;
    let place = p + now.off - root * (1.0 - smoothstep(0.0, ROOTED, share));
    let shares = vec3<u32>(round(clamp((place - given.new_low) / given.new_size, vec3<f32>(0.0), vec3<f32>(1.0)) * 65535.0));
    changed[at] = shares.x | (shares.y << 16u);
    changed[at + 1u] = shares.z | (in_file[at + 1u] & 0xffff0000u);
    var word = last;
    if given.is_shaded != 0u {
        word = (last & 0xff000000u) | (shades[group.x * given.points + point] & 0x00ffffffu);
    } else if any(now.normal != vec3<f32>(0.0)) {
        let flat = fold(normalize(normal + now.normal + vec3<f32>(0.0, 1.0e-9, 0.0))) * 0.5 + 0.5;
        word = (last & 0xffff0000u) | pack4x8unorm(vec4<f32>(flat, 0.0, 0.0));
    }
    changed[at + 2u] = word;
    if point > 0u { return; }

    // What its guides say about the whole strand.
    var long = 0.0;
    var uneven = 0.0;
    var maps = vec4<f32>(0.0);
    // As many strands as there are, with three words each.
    let marks = given.strand_words / given.points;
    for (var i = 0u; i < 3u; i++) {
        let mark = marks + own.guides[i] * 3u;
        long += own.shares[i] * bitcast<f32>(follows[mark]);
        maps += own.shares[i] * unpack4x8unorm(follows[mark + 1u]);
        uneven += own.shares[i] * f32(follows[mark + 2u]) / 255.0;
    }
    let reach = max(own.ends.y - own.ends.x, 1.0 / 255.0);
    // A cut goes through all strands around a guide at the same place, and those that end before it stay as they are.
    var left = select(clamp((long - own.ends.x) / reach, 0.0, 1.0), 1.0 + (long - 1.0) / max(reach, 0.1), long > 1.0);
    let record = given.strand_words + group.x * 4u;
    if uneven > 0.0 && left > 0.0 && left < 1.0 {
        let seed = (group.x + 19881u) * 0x9e3779b9u;
        let hash = (seed ^ (seed >> 15u)) * 0xc2b2ae35u;
        let fraction = f32((hash ^ (hash >> 13u)) & 0xffffu) / 65536.0;
        let length = max(0.001, bitcast<f32>(in_file[record + 1u]));
        left = max(0.0, left - 0.012 * uneven * fraction / length);
    }
    let density = select(maps.x * 255.0 / 128.0, 0.0, left <= 0.0);
    changed[record] = in_file[record];
    changed[record + 1u] = in_file[record + 1u];
    changed[record + 2u] = pack2x16float(vec2<f32>(left, density));
    changed[record + 3u] = pack4x8unorm(vec4<f32>(maps.yzw, 0.0));
}
