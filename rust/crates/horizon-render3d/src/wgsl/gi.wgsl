// gi.wgsl: light probes, for every pass that asks them for light (plan section 7.3). Positions are relative to the camera.
// Put it after common.wgsl and volumes.wgsl. It takes group 1.
//
// A probe keeps the light that arrives at its place from everywhere, and the share of the sky in it. For each eighth of a
// cell it is known which of the 8 probes around it see that place, so a wall ends their light however thin it is.
@group(1) @binding(0) var<uniform> probe_volumes: ProbeVolumes;
@group(1) @binding(1) var probe_light: texture_2d<f32>;              // 8 x 8 texels a probe, twice
@group(1) @binding(2) var probe_sampler: sampler;
// How far each probe was moved. The last number is 1 for one that counts and 0 for one that never will. While its first light
// comes in it is that light's share, with the lux that were guessed for it before in front of the point. Without any light yet it
// is below 0, and that much below -1 are those lux. From IN_DOUBT on it counts like 1, but something near it moves or has just
// gone away, and what it is known to see may be from before.
@group(1) @binding(3) var<storage, read> probe_places: array<vec4<f32>>;
@group(1) @binding(4) var<storage, read> probe_sight: array<u32>;    // twice 128 words a cell, 8 bits a place

/// Light is kept as a part of its lux, so that a sunlit place fits into half floats.
const PROBE_SCALE = 16.0;
const IN_DOUBT = 1.0e6;
/// Places along each side of a cell.
const SIGHT = 8;
/// How a pixel finds the probes that see it, `sight` in trial.rs.
const TRIAL_SIGHT = 0u;

fn to_square(d: vec3<f32>) -> vec2<f32> {
    let p = d.xy / (abs(d.x) + abs(d.y) + abs(d.z));
    let folded = (1.0 - abs(p.yx)) * select(vec2<f32>(-1.0), vec2<f32>(1.0), p >= vec2<f32>(0.0));
    return select(folded, p, d.z >= 0.0);
}
/// Lux that arrive at a probe across a direction, and the share of the sky around that direction.
fn probe_lux(index: u32, normal: vec3<f32>) -> vec4<f32> {
    let tile = vec2<f32>(vec2<u32>(index % probe_volumes.columns, index / probe_volumes.columns) * 8u);
    let place = (tile + 1.0 + (to_square(normal) * 0.5 + 0.5) * 6.0) / (vec2<f32>(vec2<u32>(probe_volumes.columns * 2u, probe_volumes.rows)) * 8.0);
    return textureSampleLevel(probe_light, probe_sampler, place, 0.0) * vec4<f32>(vec3<f32>(PROBE_SCALE), 1.0);
}
/// Lux of the fixed lamps on a surface with this normal at a probe.
fn probe_lamps(index: u32, normal: vec3<f32>) -> vec3<f32> {
    let tile = vec2<f32>(vec2<u32>(index % probe_volumes.columns + probe_volumes.columns, index / probe_volumes.columns) * 8u);
    let place = (tile + 1.0 + (to_square(normal) * 0.5 + 0.5) * 6.0) / (vec2<f32>(vec2<u32>(probe_volumes.columns * 2u, probe_volumes.rows)) * 8.0);
    return textureSampleLevel(probe_light, probe_sampler, place, 0.0).rgb * PROBE_SCALE;
}
/// How much of those `volume_light` adds. Whoever wants any sets it before.
var<private> lamps_part: f32 = 0.0;

/// The same while its first light comes in, from what was guessed before. `is` is the last number of its place, above 0.
fn probe_lux_now(index: u32, normal: vec3<f32>, is: f32) -> vec4<f32> {
    if is == 1.0 || is >= IN_DOUBT || probe_volumes.guesses != 1u { return probe_lux(index, normal); }
    // Nobody knew a colour, and no part of it was the sky's.
    return mix(vec4<f32>(vec3<f32>(floor(is)), 0.0), probe_lux(index, normal), fract(is));
}

/// What a probe gives to a surface, of which `towards` is the most open way.
fn probe_gives(index: u32, normal: vec3<f32>, towards: vec3<f32>, is: f32) -> vec4<f32> {
    let light = probe_lux_now(index, towards, is);
    if lamps_part <= 0.0 { return light; }
    return light + vec4<f32>(probe_lamps(index, normal) * lamps_part, 0.0);
}

/// The first number is 1 if some probes of a cell have no light yet, and the second one the fewest lux that were guessed for
/// one of them. Nobody knows yet which of them see a point, and in a cell with a floor in it some stand in another room. Too
/// dark is better than a cellar that shines because of the court above it.
fn guess_in(v: ProbeVolume, cell: vec3<f32>) -> vec2<f32> {
    if probe_volumes.guesses == 0u { return vec2<f32>(0.0); }
    var guess = vec2<f32>(0.0, 1.0e9);
    for (var i = 0u; i < 8u; i++) {
        let c = vec3<u32>(cell) + (vec3<u32>(i, i >> 1u, i >> 2u) & vec3<u32>(1u));
        let is = probe_places[v.first + c.x + v.counts.x * (c.y + v.counts.y * c.z)].w;
        if is < 0.0 { guess = vec2<f32>(1.0, min(guess.y, -1.0 - is)); }
    }
    if probe_volumes.guesses != 1u { guess.y = 0.0; }
    return guess;
}

/// What is guessed for a point that no probe sees yet, and at most what the probes of its cell with light have. Beside a wall
/// some of them stand outside, and when only those are still dark, their guess says nothing about the room.
fn guess_at(v: ProbeVolume, cell: vec3<f32>, guess: f32, towards: vec3<f32>) -> vec4<f32> {
    var least = guess;
    for (var i = 0u; i < 8u && least > 0.0; i++) {
        let c = vec3<u32>(cell) + (vec3<u32>(i, i >> 1u, i >> 2u) & vec3<u32>(1u));
        let index = v.first + c.x + v.counts.x * (c.y + v.counts.y * c.z);
        let is = probe_places[index].w;
        if is > 0.0 { least = min(least, dot(probe_lux_now(index, towards, is).rgb, vec3<f32>(0.2126, 0.7152, 0.0722))); }
    }
    return vec4<f32>(vec3<f32>(least), 0.0);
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
/// that no probe sees, and those that share no probe with the place that matters most. With `dark` some of the probes have not
/// said yet what they see. A place that nobody sees is then no wall, and gets nothing from those behind one.
fn sight_around(v: ProbeVolume, cell: vec3<i32>, in_cell: vec3<f32>, through: u32, dark: bool) -> array<f32, 8> {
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
        if (dark || bits[i].x != 0u) && weights[i] > most { most = weights[i]; own = bits[i].x; }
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

/// A number for each of the 8 probes of a cell, or for each of 8 places: `near` for the first four, `far` for the others.
struct Eight { near: vec4<f32>, far: vec4<f32> }

/// How much the places with this bit weigh together.
fn weigh(weights: Eight, near: vec4<u32>, far: vec4<u32>, bit: u32) -> f32 {
    let one = vec4<u32>(1u);
    return dot(weights.near, vec4<f32>((near >> vec4<u32>(bit)) & one)) + dot(weights.far, vec4<f32>((far >> vec4<u32>(bit)) & one));
}
/// The same for each of the 8 bits.
fn weigh_all(weights: Eight, near: vec4<u32>, far: vec4<u32>) -> Eight {
    return Eight(vec4<f32>(weigh(weights, near, far, 0u), weigh(weights, near, far, 1u), weigh(weights, near, far, 2u), weigh(weights, near, far, 3u)),
        vec4<f32>(weigh(weights, near, far, 4u), weigh(weights, near, far, 5u), weigh(weights, near, far, 6u), weigh(weights, near, far, 7u)));
}

/// The bits of two places in a row, which often lie in one word.
fn sight_row(first: u32, x: u32) -> vec2<u32> {
    let low = probe_sight[first + (x >> 2u)];
    var high = low;
    if (x & 3u) == 3u { high = probe_sight[first + (x >> 2u) + 1u]; }
    return vec2<u32>(low >> ((x & 3u) * 8u), high >> (((x + 1u) & 3u) * 8u)) & vec2<u32>(255u);
}

/// `sight_around` without loops and arrays. Each pixel comes here, and DirectX's compiler unrolls no loop that naga writes, so
/// arrays which a loop goes through stay in memory.
fn sight_straight(v: ProbeVolume, cell: vec3<i32>, in_cell: vec3<f32>, through: u32, dark: bool) -> Eight {
    let at = in_cell * f32(SIGHT) - 0.5;
    let first = floor(at);
    let part = at - first;
    let i = vec3<i32>(first);
    let slab = vec4<f32>(1.0 - part.x, part.x, 1.0 - part.x, part.x) * vec4<f32>(vec2<f32>(1.0 - part.y), vec2<f32>(part.y));
    var weights = Eight(slab * (1.0 - part.z), slab * part.z);
    var near: vec4<u32>;
    var far: vec4<u32>;
    var sure_near = vec4<u32>(255u);
    var sure_far = vec4<u32>(255u);
    let inside = TRIAL_SIGHT == 2u && all(i >= vec3<i32>(0)) && all(i < vec3<i32>(SIGHT - 1));
    if inside {
        let c = vec3<u32>(cell);
        let p = vec3<u32>(i);
        let row = (v.first + c.x + v.counts.x * (c.y + v.counts.y * c.z)) * 256u + through * 128u + p.z * 16u + p.y * 2u;
        near = vec4<u32>(sight_row(row, p.x), sight_row(row + 2u, p.x));
        far = vec4<u32>(sight_row(row + 16u, p.x), sight_row(row + 18u, p.x));
        // Out in the open, and in the middle of a room, all places see the same.
        if all(near == near.xxxx) && all(far == near.xxxx) {
            let one = vec4<u32>(1u);
            return Eight(vec4<f32>((near.xxxx >> vec4<u32>(0u, 1u, 2u, 3u)) & one), vec4<f32>((near.xxxx >> vec4<u32>(4u, 5u, 6u, 7u)) & one));
        }
    } else {
        let a = sight_of(v, cell, i, through);
        let b = sight_of(v, cell, i + vec3<i32>(1, 0, 0), through);
        let c = sight_of(v, cell, i + vec3<i32>(0, 1, 0), through);
        let d = sight_of(v, cell, i + vec3<i32>(1, 1, 0), through);
        let e = sight_of(v, cell, i + vec3<i32>(0, 0, 1), through);
        let f = sight_of(v, cell, i + vec3<i32>(1, 0, 1), through);
        let g = sight_of(v, cell, i + vec3<i32>(0, 1, 1), through);
        let h = sight_of(v, cell, i + vec3<i32>(1, 1, 1), through);
        near = vec4<u32>(a.x, b.x, c.x, d.x);
        far = vec4<u32>(e.x, f.x, g.x, h.x);
        sure_near = vec4<u32>(a.y, b.y, c.y, d.y);
        sure_far = vec4<u32>(e.y, f.y, g.y, h.y);
    }
    let none = vec4<u32>(0u);
    if !dark { weights = Eight(select(vec4<f32>(0.0), weights.near, near != none), select(vec4<f32>(0.0), weights.far, far != none)); }
    let longest = max(weights.near, weights.far);
    let most = max(max(longest.x, longest.y), max(longest.z, longest.w));
    if most <= 0.0 { return Eight(vec4<f32>(0.0), vec4<f32>(0.0)); }
    // The first of those that weigh the most.
    var own = select(far.w, far.z, weights.far.z == most);
    own = select(own, far.y, weights.far.y == most);
    own = select(own, far.x, weights.far.x == most);
    own = select(own, near.w, weights.near.w == most);
    own = select(own, near.z, weights.near.z == most);
    own = select(own, near.y, weights.near.y == most);
    own = select(own, near.x, weights.near.x == most);
    weights.near = select(vec4<f32>(0.0), weights.near, (near & vec4<u32>(own)) != none);
    weights.far = select(vec4<f32>(0.0), weights.far, (far & vec4<u32>(own)) != none);
    let seen = weigh_all(weights, near, far);
    if inside {
        let sum = max(dot(weights.near + weights.far, vec4<f32>(1.0)), 1.0e-4);
        return Eight(seen.near / sum, seen.far / sum);
    }
    let known = weigh_all(weights, sure_near, sure_far);
    return Eight(seen.near / max(known.near, vec4<f32>(1.0e-4)), seen.far / max(known.far, vec4<f32>(1.0e-4)));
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

/// Light and how much it counts.
struct Counted { light: vec4<f32>, weight: f32 }

/// What one of the 8 probes of a cell adds.
fn from_probe(v: ProbeVolume, cell: vec3<u32>, corner: vec3<u32>, open: f32, part: vec3<f32>, p: vec3<f32>, normal: vec3<f32>, towards: vec3<f32>) -> Counted {
    if open <= 0.0 { return Counted(vec4<f32>(0.0), 0.0); }
    let c = cell + corner;
    let index = v.first + c.x + v.counts.x * (c.y + v.counts.y * c.z);
    let moved = probe_places[index];
    if moved.w <= 0.0 { return Counted(vec4<f32>(0.0), 0.0); }
    let shares = mix(1.0 - part, part, vec3<f32>(corner));
    let way = to_world(v.to_world, vec3<f32>(c)) + moved.xyz - p;
    let facing = dot(way, normal) / max(length(way), 1.0e-4) * 0.5 + 0.5;
    let counts = (shares.x * shares.y * shares.z + 1.0e-4) * (facing * facing + 0.1) * open;
    return Counted(probe_gives(index, normal, towards, moved.w) * counts, counts);
}

/// The first attempt of `volume_light`, which nearly every pixel ends with, without loops. Its weight is 0 if it finds nothing.
fn light_straight(v: ProbeVolume, p: vec3<f32>, normal: vec3<f32>, towards: vec3<f32>) -> Counted {
    let last = vec3<f32>(v.counts) - 1.0;
    let grid = clamp(to_world(v.to_grid, p), vec3<f32>(0.0), last);
    let place = max(v.spacing.x, max(v.spacing.y, v.spacing.z)) / f32(SIGHT);
    let before = clamp(to_world(v.to_grid, p + normal * place), vec3<f32>(0.0), last);
    let cell = clamp(floor(before), vec3<f32>(0.0), last - 1.0);
    let guess = guess_in(v, cell);
    let seen = sight_straight(v, vec3<i32>(cell), before - cell, 0u, guess.x > 0.0);
    let part = clamp(grid - cell, vec3<f32>(0.0), vec3<f32>(1.0));
    let first = vec3<u32>(cell);
    let a = from_probe(v, first, vec3<u32>(0u, 0u, 0u), seen.near.x, part, p, normal, towards);
    let b = from_probe(v, first, vec3<u32>(1u, 0u, 0u), seen.near.y, part, p, normal, towards);
    let c = from_probe(v, first, vec3<u32>(0u, 1u, 0u), seen.near.z, part, p, normal, towards);
    let d = from_probe(v, first, vec3<u32>(1u, 1u, 0u), seen.near.w, part, p, normal, towards);
    let e = from_probe(v, first, vec3<u32>(0u, 0u, 1u), seen.far.x, part, p, normal, towards);
    let f = from_probe(v, first, vec3<u32>(1u, 0u, 1u), seen.far.y, part, p, normal, towards);
    let g = from_probe(v, first, vec3<u32>(0u, 1u, 1u), seen.far.z, part, p, normal, towards);
    let h = from_probe(v, first, vec3<u32>(1u, 1u, 1u), seen.far.w, part, p, normal, towards);
    return Counted(a.light + b.light + c.light + d.light + e.light + f.light + g.light + h.light,
        a.weight + b.weight + c.weight + d.weight + e.weight + f.weight + g.weight + h.weight);
}

/// What a place gets that no probe is known to see, from those around it whose sight is in doubt. It may have been hidden by
/// what has moved on since. Whoever stands behind the surface knows another room. Its weight is 0 if none of them is in doubt.
fn light_in_doubt(v: ProbeVolume, p: vec3<f32>, normal: vec3<f32>, towards: vec3<f32>) -> Counted {
    let last = vec3<f32>(v.counts) - 1.0;
    let grid = clamp(to_world(v.to_grid, p), vec3<f32>(0.0), last);
    let place = max(v.spacing.x, max(v.spacing.y, v.spacing.z)) / f32(SIGHT);
    let before = clamp(to_world(v.to_grid, p + normal * place), vec3<f32>(0.0), last);
    let cell = clamp(floor(before), vec3<f32>(0.0), last - 1.0);
    let part = clamp(grid - cell, vec3<f32>(0.0), vec3<f32>(1.0));
    var sum = Counted(vec4<f32>(0.0), 0.0);
    for (var i = 0u; i < 8u; i++) {
        let corner = vec3<u32>(i, i >> 1u, i >> 2u) & vec3<u32>(1u);
        let c = vec3<u32>(cell) + corner;
        let moved = probe_places[v.first + c.x + v.counts.x * (c.y + v.counts.y * c.z)];
        if moved.w < IN_DOUBT || dot(to_world(v.to_world, vec3<f32>(c)) + moved.xyz - p, normal) <= 0.0 { continue; }
        let one = from_probe(v, vec3<u32>(cell), corner, 1.0, part, p, normal, towards);
        sum.light += one.light;
        sum.weight += one.weight;
    }
    return sum;
}

/// The light of a volume's probes at a point of a surface: lux in rgb, and the share of the sky. 0 where no probe sees it.
/// Those in the street see into a room through its window. They count only where nobody else sees a place, as on the back of a
/// curtain, for they don't know what the wall around the window keeps out.
fn volume_light(v: ProbeVolume, p: vec3<f32>, normal: vec3<f32>, towards: vec3<f32>) -> vec4<f32> {
    if TRIAL_SIGHT != 0u {
        let found = light_straight(v, p, normal, towards);
        if found.weight > 0.0 { return found.light / found.weight; }
    }
    let last = vec3<f32>(v.counts) - 1.0;
    let grid = clamp(to_world(v.to_grid, p), vec3<f32>(0.0), last);
    // One place, in metres. That far before a wall all of the places around a point are on its side of it.
    let place = max(v.spacing.x, max(v.spacing.y, v.spacing.z)) / f32(SIGHT);
    var sum = vec4<f32>(0.0);
    var weight = 0.0;
    var guessed = vec4<f32>(0.0);
    for (var attempt = 0u; attempt < 6u && weight <= 0.0; attempt++) {
        let through = attempt / 3u;
        let out = f32(attempt % 3u) + 1.0;
        let before = clamp(to_world(v.to_grid, p + normal * place * min(out, 2.0)), vec3<f32>(0.0), last);
        let cell = clamp(floor(before), vec3<f32>(0.0), last - 1.0);
        let guess = guess_in(v, cell);
        var seen: array<f32, 8>;
        // Those that see it without a window may only be dark still.
        if through > 0u && guess.x > 0.0 { break; }
        if out < 2.5 {
            seen = sight_around(v, vec3<i32>(cell), before - cell, through, guess.x > 0.0);
        } else {
            seen = sight_towards(v, cell, p, normal, place * 1.5, through);
        }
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
            sum += probe_gives(index, normal, towards, moved.w) * counts;
            weight += counts;
        }
        if weight <= 0.0 && guess.x > 0.0 && attempt == 0u { guessed = guess_at(v, cell, guess.y, towards); }
    }
    if weight > 0.0 { return sum / weight; }
    let doubted = light_in_doubt(v, p, normal, towards);
    if doubted.weight > 0.0 { return doubted.light / doubted.weight; }
    return guessed;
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
    let guess = guess_in(v, cell);
    var sum = vec4<f32>(0.0);
    var weight = 0.0;
    var seen = sight_around(v, vec3<i32>(cell), part, 0u, guess.x > 0.0);
    for (var i = 0u; i < 16u; i++) {
        // Nobody has seen it without looking through a window.
        if i == 8u {
            if weight > 0.0 || guess.x > 0.0 { break; }
            seen = sight_around(v, vec3<i32>(cell), part, 1u, false);
        }
        if seen[i & 7u] <= 0.0 { continue; }
        let corner = vec3<u32>(i, i >> 1u, i >> 2u) & vec3<u32>(1u);
        let c = vec3<u32>(cell) + corner;
        let index = v.first + c.x + v.counts.x * (c.y + v.counts.y * c.z);
        let is = probe_places[index].w;
        if is <= 0.0 { continue; }
        let shares = mix(1.0 - part, part, vec3<f32>(corner));
        let counts = (shares.x * shares.y * shares.z + 1.0e-4) * seen[i & 7u];
        for (var way = 0u; way < 4u; way++) { sum += probe_lux_now(index, ways[way], is) * counts * 0.25; }
        weight += counts;
    }
    if weight <= 0.0 {
        for (var i = 0u; i < 8u; i++) {
            let corner = vec3<u32>(i, i >> 1u, i >> 2u) & vec3<u32>(1u);
            let c = vec3<u32>(cell) + corner;
            let index = v.first + c.x + v.counts.x * (c.y + v.counts.y * c.z);
            if probe_places[index].w < IN_DOUBT { continue; }
            let shares = mix(1.0 - part, part, vec3<f32>(corner));
            let counts = shares.x * shares.y * shares.z + 1.0e-4;
            for (var way = 0u; way < 4u; way++) { sum += probe_lux(index, ways[way]) * counts * 0.25; }
            weight += counts;
        }
        if weight <= 0.0 && guess.x > 0.0 { return guess_at(v, cell, guess.y, ways[0]); }
    }
    return sum / max(weight, 1.0e-9);
}
