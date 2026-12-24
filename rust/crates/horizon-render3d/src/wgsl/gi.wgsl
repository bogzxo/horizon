// gi.wgsl: light probes, for every pass that asks them for light (plan section 7.3). Positions are relative to the camera.
// Put it after common.wgsl. It takes group 1.
//
// A probe keeps the light that arrives at its place from everywhere, and the share of the sky in it. For each eighth of a
// cell it is known which of the 8 probes around it see that place, so a wall ends their light however thin it is.
struct ProbeVolume {                  // 144 bytes
    to_grid: mat3x4<f32>,             // rows; a probe stands wherever all three numbers are whole
    to_world: mat3x4<f32>,            // and back
    counts: vec3<u32>, first: u32,    // probes along each axis, and the number of the first
    spacing: vec3<f32>, blend: f32,   // metres between two, and over which the volume fades at its edge
    share: f32, pad0: f32, pad1: f32, pad2: f32,   // 0 while its probes have no light yet
}
struct ProbeVolumes {                 // 32 + 16 * 144 bytes, uniform. The first one that has a point wins
    count: u32, columns: u32, rows: u32, pad: u32,   // tiles of `probe_light`
    // Lux that stand for what surfaces send back wherever no volume is. Inside of them the probes know it.
    ambient: vec3<f32>, pad1: f32,
    volumes: array<ProbeVolume, 16>,
}
@group(1) @binding(0) var<uniform> probe_volumes: ProbeVolumes;
@group(1) @binding(1) var probe_light: texture_2d<f32>;              // 8 x 8 texels a probe
@group(1) @binding(2) var probe_sampler: sampler;
@group(1) @binding(3) var<storage, read> probe_places: array<vec4<f32>>;   // how far it was moved, and 1 for one that counts
@group(1) @binding(4) var<storage, read> probe_sight: array<u32>;    // twice 128 words a cell, 8 bits a place

/// Light is kept as a part of its lux, so that a sunlit place fits into half floats.
const PROBE_SCALE = 16.0;
/// Places along each side of a cell.
const SIGHT = 8;

fn to_square(d: vec3<f32>) -> vec2<f32> {
    let p = d.xy / (abs(d.x) + abs(d.y) + abs(d.z));
    let folded = (1.0 - abs(p.yx)) * select(vec2<f32>(-1.0), vec2<f32>(1.0), p >= vec2<f32>(0.0));
    return select(folded, p, d.z >= 0.0);
}
/// Lux that arrive at a probe across a direction, and the share of the sky around that direction.
fn probe_lux(index: u32, normal: vec3<f32>) -> vec4<f32> {
    let tile = vec2<f32>(vec2<u32>(index % probe_volumes.columns, index / probe_volumes.columns) * 8u);
    let place = (tile + 1.0 + (to_square(normal) * 0.5 + 0.5) * 6.0) / (vec2<f32>(vec2<u32>(probe_volumes.columns, probe_volumes.rows)) * 8.0);
    return textureSampleLevel(probe_light, probe_sampler, place, 0.0) * vec4<f32>(vec3<f32>(PROBE_SCALE), 1.0);
}

/// Which probes of a cell see a place, and of which ones that is known. The place may lie in the next cell, which shares
/// only some of its probes with this one. With `through` at 1 they also see it through window panes.
fn sight_of(v: ProbeVolume, cell: vec3<i32>, place: vec3<i32>, through: u32) -> vec2<u32> {
    let step = vec3<i32>(place >= vec3<i32>(SIGHT)) - vec3<i32>(place < vec3<i32>(0));
    let there = cell + step;
    if any(there < vec3<i32>(0)) || any(there >= vec3<i32>(v.counts) - 1) { return vec2<u32>(0u); }
    let at = vec3<u32>(place - step * SIGHT);
    let c = vec3<u32>(there);
    let index = v.first + c.x + v.counts.x * (c.y + v.counts.y * c.z);
    var bits = (probe_sight[index * 256u + through * 128u + at.z * 16u + at.y * 2u + (at.x >> 2u)] >> ((at.x & 3u) * 8u)) & 255u;
    var known = 255u;
    if step.x > 0 { bits = (bits & 0x55u) << 1u; known &= 0xaau; } else if step.x < 0 { bits = (bits & 0xaau) >> 1u; known &= 0x55u; }
    if step.y > 0 { bits = (bits & 0x33u) << 2u; known &= 0xccu; } else if step.y < 0 { bits = (bits & 0xccu) >> 2u; known &= 0x33u; }
    if step.z > 0 { bits = (bits & 0x0fu) << 4u; known &= 0xf0u; } else if step.z < 0 { bits = (bits & 0xf0u) >> 4u; known &= 0x0fu; }
    return vec2<u32>(bits & known, known);
}

/// How well each of the 8 probes of a cell sees a point, from the 8 places around it. Places behind a wall don't count: those
/// that no probe sees, and those that share no probe with the place that matters most.
fn sight_around(v: ProbeVolume, cell: vec3<i32>, in_cell: vec3<f32>, through: u32) -> array<f32, 8> {
    let at = in_cell * f32(SIGHT) - 0.5;
    let first = floor(at);
    let part = at - first;
    var bits: array<vec2<u32>, 8>;
    var weights: array<f32, 8>;
    var own = 0u;
    var most = 0.0;
    for (var i = 0u; i < 8u; i++) {
        let corner = vec3<u32>(i, i >> 1u, i >> 2u) & vec3<u32>(1u);
        let w = mix(1.0 - part, part, vec3<f32>(corner));
        weights[i] = w.x * w.y * w.z;
        bits[i] = sight_of(v, cell, vec3<i32>(first) + vec3<i32>(corner), through);
        if bits[i].x != 0u && weights[i] > most { most = weights[i]; own = bits[i].x; }
    }
    var seen: array<f32, 8>;
    var known: array<f32, 8>;
    for (var i = 0u; i < 8u; i++) {
        if (bits[i].x & own) == 0u { continue; }
        for (var probe = 0u; probe < 8u; probe++) {
            known[probe] += weights[i] * f32((bits[i].y >> probe) & 1u);
            seen[probe] += weights[i] * f32((bits[i].x >> probe) & 1u);
        }
    }
    for (var probe = 0u; probe < 8u; probe++) { seen[probe] /= max(known[probe], 1.0e-4); }
    return seen;
}

/// The light outside of all volumes, with these lux from the sky, and the share of the sky in it.
fn light_outside(sky: vec3<f32>) -> vec4<f32> {
    let luma = vec3<f32>(0.2126, 0.7152, 0.0722);
    let all = sky + probe_volumes.ambient;
    return vec4<f32>(all, clamp(dot(sky, luma) / max(dot(all, luma), 1.0e-6), 0.0, 1.0));
}

/// How well each of the 8 probes of a cell sees the way from a point to itself, a place and a half before the surface. For
/// points in a corner: at the foot of a kerb every place in front of it lies half in the ground, and none of them is seen.
fn sight_towards(v: ProbeVolume, cell: vec3<f32>, p: vec3<f32>, normal: vec3<f32>, far: f32, through: u32) -> array<f32, 8> {
    var seen: array<f32, 8>;
    for (var i = 0u; i < 8u; i++) {
        let c = cell + vec3<f32>(vec3<u32>(i, i >> 1u, i >> 2u) & vec3<u32>(1u));
        let index = v.first + u32(c.x) + v.counts.x * (u32(c.y) + v.counts.y * u32(c.z));
        let way = to_world(v.to_world, c) + probe_places[index].xyz - p;
        // Whoever stands behind the surface knows another room.
        if dot(way, normal) <= 0.0 { continue; }
        let before = to_world(v.to_grid, p + way * min(far / max(length(way), 1.0e-4), 1.0)) - cell;
        seen[i] = f32((sight_of(v, vec3<i32>(cell), vec3<i32>(floor(before * f32(SIGHT))), through).x >> i) & 1u);
    }
    return seen;
}

/// The light of a volume's probes at a point of a surface: lux in rgb, and the share of the sky. 0 where no probe sees it.
/// Those in the street see into a room through its window. They count only where nobody else sees a place, as on the back of a
/// curtain, for they don't know what the wall around the window keeps out.
fn volume_light(v: ProbeVolume, p: vec3<f32>, normal: vec3<f32>, towards: vec3<f32>) -> vec4<f32> {
    let last = vec3<f32>(v.counts) - 1.0;
    let grid = clamp(to_world(v.to_grid, p), vec3<f32>(0.0), last);
    // One place, in metres. That far before a wall all of the places around a point are on its side of it.
    let place = max(v.spacing.x, max(v.spacing.y, v.spacing.z)) / f32(SIGHT);
    var sum = vec4<f32>(0.0);
    var weight = 0.0;
    for (var attempt = 0u; attempt < 6u && weight <= 0.0; attempt++) {
        let through = attempt / 3u;
        let out = f32(attempt % 3u) + 1.0;
        let before = clamp(to_world(v.to_grid, p + normal * place * min(out, 2.0)), vec3<f32>(0.0), last);
        let cell = clamp(floor(before), vec3<f32>(0.0), last - 1.0);
        var seen: array<f32, 8>;
        if out < 2.5 { seen = sight_around(v, vec3<i32>(cell), before - cell, through); } else { seen = sight_towards(v, cell, p, normal, place * 1.5, through); }
        let part = clamp(grid - cell, vec3<f32>(0.0), vec3<f32>(1.0));
        for (var i = 0u; i < 8u; i++) {
            if seen[i] <= 0.0 { continue; }
            let corner = vec3<u32>(i, i >> 1u, i >> 2u) & vec3<u32>(1u);
            let c = vec3<u32>(cell) + corner;
            let index = v.first + c.x + v.counts.x * (c.y + v.counts.y * c.z);
            let moved = probe_places[index];
            if moved.w <= 0.0 { continue; }
            let shares = mix(1.0 - part, part, vec3<f32>(corner));
            let way = to_world(v.to_world, vec3<f32>(c)) + moved.xyz - p;
            let facing = dot(way, normal) / max(length(way), 1.0e-4) * 0.5 + 0.5;
            let counts = (shares.x * shares.y * shares.z + 1.0e-4) * (facing * facing + 0.1) * seen[i];
            sum += probe_lux(index, towards) * counts;
            weight += counts;
        }
    }
    return sum / max(weight, 1.0e-9);
}

/// Lux at a point in the air, the mean over all ways a surface could face there, and the share of the sky. The four corners of a
/// tetrahedron give the mean of everything a probe's tile can hold but its finest detail.
fn volume_air(v: ProbeVolume, p: vec3<f32>) -> vec4<f32> {
    var ways = array<vec3<f32>, 4>(vec3<f32>(0.57735), vec3<f32>(0.57735, -0.57735, -0.57735),
        vec3<f32>(-0.57735, 0.57735, -0.57735), vec3<f32>(-0.57735, -0.57735, 0.57735));
    let last = vec3<f32>(v.counts) - 1.0;
    let grid = clamp(to_world(v.to_grid, p), vec3<f32>(0.0), last);
    let cell = clamp(floor(grid), vec3<f32>(0.0), last - 1.0);
    let part = grid - cell;
    var sum = vec4<f32>(0.0);
    var weight = 0.0;
    var seen = sight_around(v, vec3<i32>(cell), part, 0u);
    for (var i = 0u; i < 16u; i++) {
        // Nobody has seen it without looking through a window.
        if i == 8u {
            if weight > 0.0 { break; }
            seen = sight_around(v, vec3<i32>(cell), part, 1u);
        }
        if seen[i & 7u] <= 0.0 { continue; }
        let corner = vec3<u32>(i, i >> 1u, i >> 2u) & vec3<u32>(1u);
        let c = vec3<u32>(cell) + corner;
        let index = v.first + c.x + v.counts.x * (c.y + v.counts.y * c.z);
        if probe_places[index].w <= 0.0 { continue; }
        let shares = mix(1.0 - part, part, vec3<f32>(corner));
        let counts = (shares.x * shares.y * shares.z + 1.0e-4) * seen[i & 7u];
        for (var way = 0u; way < 4u; way++) { sum += probe_lux(index, ways[way]) * counts * 0.25; }
        weight += counts;
    }
    return sum / max(weight, 1.0e-9);
}

/// How much a volume counts at a point, from 0 outside to 1.
fn volume_share(v: ProbeVolume, p: vec3<f32>) -> f32 {
    let at = to_world(v.to_grid, p);
    let inside = min(at, vec3<f32>(v.counts) - 1.0 - at) * v.spacing;
    let edge = min(inside.x, min(inside.y, inside.z));
    if edge < 0.0 { return 0.0; }
    return v.share * clamp(edge / max(v.blend, 1.0e-3), 0.0, 1.0);
}
