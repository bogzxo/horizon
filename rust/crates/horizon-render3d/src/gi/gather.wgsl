// gather.wgsl: from the six faces around a probe to what is kept of it (plan section 7.3). `faces` is what face.wgsl wrote.
struct Gather {                       // 176 bytes, uniform
    to_world: mat3x4<f32>,            // from the grid, as in gi.wgsl
    moved: vec3<f32>, first: u32,     // how far the probe is from its place in the grid; the first of its volume
    counts: vec3<u32>, index: u32,    // probes along each axis; its own number
    cell: vec3<u32>, slot: u32,       // where it is in the grid; where its answer goes
    // A bit for each part of the light that there is, see shares.rs, and how much each of them counts now, a byte for each.
    held: u32, counts_now: u32, pad0: u32, pad1: u32,
    eyes: array<vec4<f32>, 4>,        // from the probe to the cameras, with a 1 behind those that there are
}
struct Answer {                       // 208 bytes
    // Share of directions with backs; distance of the nearest back and front.
    // Red, green and blue are the colour of all light, as if what shines were white. The largest of them is the part of the light
    // that is sent back by what it sees, the sky among it.
    backs: f32, back: f32, front: f32, red: f32,
    to_back: vec3<f32>, green: f32,
    to_front: vec3<f32>, blue: f32,
    light: vec4<f32>,                 // of each part, the mean from everywhere, any unit
    // How far it sees at most in each of 16 pieces of each face, four to a word. See `code_of`.
    far: array<u32, 24>,
    // A bit for each place up to `TELLS` away along each axis: whether nothing stands between the probe and that place, no pane either.
    // After those one for each camera.
    sees: array<u32, 12>,
}
@group(0) @binding(0) var<uniform> gather: Gather;
@group(0) @binding(1) var<storage, read> faces: array<f32>;
@group(0) @binding(2) var light: texture_storage_2d_array<rgba16float, write>;
@group(0) @binding(3) var<storage, read_write> sight: array<u32>;
@group(0) @binding(4) var<storage, read_write> answers: array<Answer>;

const SIDE = 64u;
const BLOCKS = 24576u;
const PANES = 36864u;
const MORE = 61440u;                  // see face.wgsl
const PARTS = 4u;
const NOWHERE = 1.0e9;
const HALF_TURN = 3.14159265;
const PROBE_SCALE = 16.0;
const COLUMNS = 64u;                  // tiles in a row of `light`

/// The light of a block in one of the parts.
fn block_light(block: u32, part: u32) -> vec3<f32> {
    let at = select(MORE + (part - 1u) * 4608u + block * 3u, BLOCKS + block * 8u, part == 0u);
    return vec3<f32>(faces[at], faces[at + 1u], faces[at + 2u]);
}
fn is_held(part: u32) -> bool { return ((gather.held >> part) & 1u) != 0u; }

/// Also for places up to a texel beyond the edge, which are those on the other half of the same edge.
fn from_square(place: vec2<f32>) -> vec3<f32> {
    var p = place;
    if abs(p.x) > 1.0 { p = vec2<f32>(sign(p.x) * 2.0 - p.x, -p.y); }
    if abs(p.y) > 1.0 { p = vec2<f32>(-p.x, sign(p.y) * 2.0 - p.y); }
    var d = vec3<f32>(p, 1.0 - abs(p.x) - abs(p.y));
    let fold = max(-d.z, 0.0);
    d.x -= select(-fold, fold, d.x >= 0.0);
    d.y -= select(-fold, fold, d.y >= 0.0);
    return normalize(d);
}
/// Faces look along +x, -x, +y, -y, +z and -z, as `face_rotation` in capture/mod.rs turns them.
fn forward_of(face: u32) -> vec3<f32> {
    // FXC, which DX12 has without dxcompiler.dll, can't write to a part of a vector that a number picks.
    return vec3<f32>(vec3<u32>(face >> 1u) == vec3<u32>(0u, 1u, 2u)) * select(1.0, -1.0, (face & 1u) == 1u);
}
fn up_of(face: u32) -> vec3<f32> { return select(vec3<f32>(0.0, 1.0, 0.0), vec3<f32>(0.0, 0.0, 1.0), (face >> 1u) == 1u); }

/// Where the ray through a pixel meets something, from the probe.
fn seen_at(face: u32, x: u32, y: u32) -> vec3<f32> {
    let pixel = face * SIDE * SIDE + y * SIDE + x;
    return normalize(way_of(pixel)) * abs(faces[pixel]);
}

/// The light that arrives across each of the 64 directions of a tile, its border included.
///
/// Who asks for a direction is a surface that faces it, and that stands behind the probe, up to the distance of two probes. A
/// probe in front of a wall is nearer to the window than the wall is, and in a room all of them are nearer to something
/// bright than the walls are. So rooms had a quarter too much light. What a direction holds is therefore the light on the
/// surface behind the probe, worked out from where each thing it sees stands.
@compute @workgroup_size(8, 8)
fn cs_probe_light(@builtin(local_invocation_id) texel: vec3<u32>) {
    let normal = from_square((vec2<f32>(texel.xy) - 0.5) / 6.0 * 2.0 - 1.0);
    let apart = max(length(vec3<f32>(gather.to_world[0].x, gather.to_world[1].x, gather.to_world[2].x)),
        max(length(vec3<f32>(gather.to_world[0].y, gather.to_world[1].y, gather.to_world[2].y)),
            length(vec3<f32>(gather.to_world[0].z, gather.to_world[1].z, gather.to_world[2].z))));
    var behind = reach(-normal, 0u);
    // Farther away it is nearer to another probe.
    behind *= 1.0 - smoothstep(1.0, 1.5, behind / apart);
    var sums: array<vec3<f32>, PARTS>;
    var sky = 0.0;
    var all = 0.0;
    for (var block = 0u; block < 1536u; block++) {
        let at = BLOCKS + block * 8u;
        let way = vec3<f32>(faces[at + 4u], faces[at + 5u], faces[at + 6u]);
        var share = dot(normal, way);
        let face = block / 256u;
        let x = block % 16u * 4u;
        let y = block / 16u % 16u * 4u;
        let place = seen_at(face, x + 1u, y + 1u);
        let far = length(place);
        if behind > 0.0 && far < NOWHERE * 0.5 {
            // The same patch from the surface behind: another way, another distance, and seen from another side.
            let there = place + normal * behind;
            let long = max(length(there), 1.0e-4);
            let across = cross(seen_at(face, x + 2u, y + 1u) - place, seen_at(face, x + 1u, y + 2u) - place);
            let was = abs(dot(across, place)) / far;
            // Where the three pixels don't lie on one thing they say nothing about how it is turned.
            var slant = 1.0;
            if was > 0.1 * length(across) { slant = abs(dot(across, there)) / long / was; }
            share = dot(normal, there) / long * length(way) * far * far / (long * long) * slant;
        }
        if share <= 0.0 { continue; }
        for (var part = 0u; part < PARTS; part++) {
            if is_held(part) { sums[part] += block_light(block, part) * share; }
        }
        sky += faces[at + 3u] * share;
        all += share;
    }
    let tile = vec2<u32>(gather.index % COLUMNS, gather.index / COLUMNS) * 8u;
    // Only the parts that are held have a layer.
    var layer = 0u;
    for (var part = 0u; part < PARTS; part++) {
        if !is_held(part) { continue; }
        let mean = min(sums[part] / all * (HALF_TURN / PROBE_SCALE), vec3<f32>(60000.0));
        textureStore(light, tile + texel.xy, layer, vec4<f32>(mean, sky / all));
        layer++;
    }
}

/// How far one can see from the probe along a way. Across a plane one over the depth is linear in the picture, so between
/// four pixels it is exact there, and at the edge of a face it goes on past the last one. From `PANES` on it is the way to the
/// nearest window pane.
fn reach(way: vec3<f32>, first: u32) -> f32 {
    let size = abs(way);
    var axis = 2u;
    if size.x >= size.y && size.x >= size.z { axis = 0u; } else if size.y >= size.z { axis = 1u; }
    let face = axis * 2u + select(0u, 1u, way[axis] < 0.0);
    let ahead = forward_of(face);
    let up = up_of(face);
    let flat_ = vec2<f32>(dot(way, cross(ahead, up)), -dot(way, up)) / dot(way, ahead);
    let at = (flat_ * 0.5 + 0.5) * f32(SIDE) - 0.5;
    let corner = clamp(floor(at), vec2<f32>(0.0), vec2<f32>(f32(SIDE) - 2.0));
    let part = at - corner;
    var near: array<f32, 4>;
    for (var i = 0u; i < 4u; i++) {
        let pixel = vec2<u32>(corner) + vec2<u32>(i & 1u, i >> 1u);
        let place = (vec2<f32>(pixel) + 0.5) / f32(SIDE) * 2.0 - 1.0;
        near[i] = sqrt(1.0 + dot(place, place)) / abs(faces[first + face * SIDE * SIDE + pixel.y * SIDE + pixel.x]);
    }
    let one_over = mix(mix(near[0], near[1], part.x), mix(near[2], near[3], part.x), part.y);
    return sqrt(1.0 + dot(flat_, flat_)) / max(one_over, 1.0e-9);
}

/// The bits of this probe in the 8 cells around it. An invocation has a word of its own, which holds four places in a row. The
/// second half of a cell has what the probe sees through glass too.
@compute @workgroup_size(64)
fn cs_probe_sight(@builtin(global_invocation_id) id: vec3<u32>) {
    let probe = id.x >> 7u;
    let word = id.x & 127u;
    let corner = vec3<u32>(probe, probe >> 1u, probe >> 2u) & vec3<u32>(1u);
    if any(gather.cell < corner) { return; }
    let cell = gather.cell - corner;
    if any(cell + 1u >= gather.counts) { return; }
    let index = gather.first + cell.x + gather.counts.x * (cell.y + gather.counts.y * cell.z);
    let at = index * 256u + word;
    var bits = vec2<u32>(sight[at], sight[at + 128u]) & vec2<u32>(~(0x01010101u << probe));
    for (var i = 0u; i < 4u; i++) {
        let place = (vec3<f32>(vec3<u32>((word & 1u) * 4u + i, (word >> 1u) & 7u, word >> 4u)) + 0.5) / 8.0;
        let way = vec4<f32>(place - vec3<f32>(corner), 0.0) * gather.to_world - gather.moved;
        let far = length(way) * 1.005 + 0.005;
        if far > reach(way, 0u) { continue; }
        let bit = 1u << (i * 8u + probe);
        bits |= vec2<u32>(select(0u, bit, far <= reach(way, PANES)), bit);
    }
    sight[at] = bits.x;
    sight[at + 128u] = bits.y;
}

var<workgroup> found: array<vec3<f32>, 64>;      // backs, nearest back, nearest front
var<workgroup> pixels: array<vec2<u32>, 64>;
var<workgroup> nearest: vec3<f32>;               // the same of all
var<workgroup> farthest: array<atomic<u32>, 96>; // of each piece of the faces
var<workgroup> seen: array<atomic<u32>, 12>;     // `Answer::sees`

/// A distance in a byte, which grows by 4.4 % from one to the next. It is rounded up. 255 is 3 km and everything beyond.
fn code_of(distance: f32) -> u32 {
    return u32(clamp(ceil(log2(max(distance, 0.05) / 0.05) * 16.0), 0.0, 255.0));
}

fn way_of(pixel: u32) -> vec3<f32> {
    let face = pixel / (SIDE * SIDE);
    let at = vec2<u32>(pixel % SIDE, pixel / SIDE % SIDE);
    let flat_ = (vec2<f32>(at) + 0.5) / f32(SIDE) * 2.0 - 1.0;
    return forward_of(face) + cross(forward_of(face), up_of(face)) * flat_.x - up_of(face) * flat_.y;
}

/// `TELLS` in work.rs, and the places along each side of the cube around the probe.
const TELLS = 3u;
const AROUND = TELLS * 2u + 1u;
/// The bit of the first camera. All four are in the last word that is used.
const EYES = AROUND * AROUND * AROUND;
/// Whether the probe sees the place of another one, which is where that stands before it is moved.
fn sees_place(number: u32) -> bool {
    let to = vec3<f32>(vec3<u32>(number, number / AROUND, number / (AROUND * AROUND)) % vec3<u32>(AROUND)) - f32(TELLS);
    return is_open(vec4<f32>(to, 0.0) * gather.to_world - gather.moved);
}
/// Whether nothing stands between the probe and what lies this way from it, no pane either.
fn is_open(way: vec3<f32>) -> bool {
    let far = length(way) * 1.005 + 0.005;
    return far <= reach(way, 0u) && far <= reach(way, PANES);
}
fn sees_eye(number: u32) -> bool {
    let eye = gather.eyes[number];
    return eye.w > 0.0 && (length(eye.xyz) < 0.01 || is_open(eye.xyz));
}

/// Between two walls a probe is as far from one as from the other, and rounding would say which of them is the nearest. So of
/// all that are this much farther than the nearest one, the first counts.
const AS_NEAR = 1.02;

/// What the processor needs to know to move a probe out of a wall.
@compute @workgroup_size(64)
fn cs_probe_place(@builtin(local_invocation_index) local: u32) {
    var mine = vec3<f32>(0.0, NOWHERE, NOWHERE);
    for (var pixel = local; pixel < BLOCKS; pixel += 64u) {
        let distance = faces[pixel];
        if distance < 0.0 {
            let long = length(way_of(pixel));
            mine.x += 4.0 / f32(SIDE * SIDE) / (long * long * long);
            mine.y = min(mine.y, -distance);
        } else {
            mine.z = min(mine.z, distance);
        }
    }
    found[local] = mine;
    workgroupBarrier();
    if local == 0u {
        for (var i = 1u; i < 64u; i++) { mine = vec3<f32>(mine.x + found[i].x, min(mine.yz, found[i].yz)); }
        nearest = mine;
    }
    mine = workgroupUniformLoad(&nearest);
    var at = vec2<u32>(BLOCKS);
    for (var pixel = local; pixel < BLOCKS; pixel += 64u) {
        let distance = faces[pixel];
        let piece = pixel / (SIDE * SIDE) * 16u + pixel / (SIDE * 16u) % 4u * 4u + pixel % SIDE / 16u;
        atomicMax(&farthest[piece], code_of(abs(distance)));
        if distance < 0.0 {
            if -distance <= mine.y * AS_NEAR { at.x = min(at.x, pixel); }
        } else if distance <= mine.z * AS_NEAR { at.y = min(at.y, pixel); }
    }
    pixels[local] = at;
    for (var number = local; number < AROUND * AROUND * AROUND; number += 64u) {
        // Its own place is no way at all.
        if number != AROUND * AROUND * AROUND / 2u && sees_place(number) { atomicOr(&seen[number >> 5u], 1u << (number & 31u)); }
    }
    if local < 4u && sees_eye(local) { atomicOr(&seen[EYES >> 5u], 1u << ((EYES & 31u) + local)); }
    workgroupBarrier();
    if local != 0u { return; }
    for (var i = 1u; i < 64u; i++) { at = min(at, pixels[i]); }
    // With nothing on that side there is no way to it either.
    at = min(at, vec2<u32>(BLOCKS - 1u));
    var light = vec4<f32>(0.0);
    var color = vec3<f32>(0.0);
    let counts_now = unpack4x8unorm(gather.counts_now);
    var all = 0.0;
    var white = 0.0;
    for (var block = 0u; block < 1536u; block++) {
        let at = BLOCKS + block * 8u;
        let share = length(vec3<f32>(faces[at + 4u], faces[at + 5u], faces[at + 6u]));
        var bright = vec4<f32>(0.0);
        for (var part = 0u; part < PARTS; part++) {
            // For FXC again, as in `forward_of`.
            let only = vec4<f32>(vec4<u32>(part) == vec4<u32>(0u, 1u, 2u, 3u));
            if is_held(part) {
                let found = block_light(block, part);
                bright += only * dot(found, vec3<f32>(0.2126, 0.7152, 0.0722));
                color += found * (dot(only, counts_now) * share);
            }
        }
        light += bright * share;
        white += faces[at + 7u];
        all += share;
    }
    let slot = gather.slot;
    answers[slot].backs = mine.x / (4.0 * HALF_TURN);
    answers[slot].back = mine.y;
    answers[slot].front = mine.z;
    answers[slot].light = light / all;
    let strongest = max(color.r, max(color.g, color.b));
    color = select(vec3<f32>(1.0), color / max(strongest, 1.0e-9), strongest > 1.0e-9) * (white / all);
    answers[slot].red = color.r;
    answers[slot].green = color.g;
    answers[slot].blue = color.b;
    answers[slot].to_back = normalize(way_of(at.x));
    answers[slot].to_front = normalize(way_of(at.y));
    for (var word = 0u; word < 24u; word++) {
        let first = word * 4u;
        answers[slot].far[word] = atomicLoad(&farthest[first]) | (atomicLoad(&farthest[first + 1u]) << 8u)
            | (atomicLoad(&farthest[first + 2u]) << 16u) | (atomicLoad(&farthest[first + 3u]) << 24u);
    }
    for (var word = 0u; word < 12u; word++) { answers[slot].sees[word] = atomicLoad(&seen[word]); }
}
