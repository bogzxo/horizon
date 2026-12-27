// gi.wgsl: light probes, for every pass that asks them for light (plan section 7.3). Positions are relative to the camera.
// Put it after common.wgsl and volumes.wgsl. It takes group 1.
//
// A probe keeps the light that arrives at its place from everywhere, and the share of the sky in it. For each eighth of a
// cell it is known which of the 8 probes around it see that place, so a wall ends their light however thin it is.
@group(1) @binding(0) var<uniform> probe_volumes: ProbeVolumes;
@group(1) @binding(1) var probe_light: texture_2d<f32>;              // 8 x 8 texels a probe
@group(1) @binding(2) var probe_sampler: sampler;
// How far each probe was moved. The last number is 1 for one that counts and 0 for one that never will. While its first light
// comes in it is that light's share, with the lux that were guessed for it before in front of the point. Without any light yet it
// is below 0, and that much below -1 are those lux. They begin at IN_ROOM where the place is known to be in a room, and at UNTOLD
// if no probe near it has light. From IN_DOUBT on it counts like 1, but something near it moves or has just gone away, and what it is
// known to see may be from before.
@group(1) @binding(3) var<storage, read> probe_places: array<vec4<f32>>;
@group(1) @binding(4) var<storage, read> probe_sight: array<u32>;    // twice 128 words a cell, 8 bits a place

/// Light is kept as a part of its lux, so that a sunlit place fits into half floats.
const PROBE_SCALE = 16.0;
const IN_DOUBT = 1.0e6;
const UNTOLD = 524288.0;
const IN_ROOM = 65536.0;
/// The share of a probe's first light up to which only what is brighter than the estimate comes in. A probe whose light still lacks much
/// of what the walls send back stays there, see `Probe::holds` in work.rs.
const HALF_IN = 0.5;
/// Places along each side of a cell.
const SIGHT = 8;
/// Whether some probes may have no light yet, or not all of it. A shader that is only there for the time after that is made without.
override SOME_DARK: bool = true;

/// Whether probes behind a surface lose their say in what it gets, `probe_front` in trial.rs. A place in the corner of two walls may be
/// seen by nobody but probes behind them, and with those in charge of the choice the corner had the light of the other side.
const TRIAL_PROBE_FRONT = 0u;
/// Whether the place before a surface is looked for along its most open way, `probe_open` in trial.rs. Along the normal it can lie so close
/// to a second wall that the places behind that wall weigh the most. Then those behind it choose, and a bright line runs along the edge.
/// 1 goes by GTAO, and where there is none by the walls beside a surface. 2 goes by these in every view. With both the faces of probes go
/// towards their probe. What they find stays in the room as light.
const TRIAL_PROBE_OPEN = 1u;
/// Where `volume_light` was last asked for light, and the way the surface there faces without its bumps. That is 0 in the air, and
/// wherever it doesn't matter who stands behind.
struct Asked { at: vec3<f32>, way: vec3<f32> }
var<private> asked: Asked;
/// The cosine from which on a probe counts in full with `TRIAL_PROBE_FRONT`. From there to the plane of the surface it fades, so no line
/// shows where one goes behind it.
const IN_FRONT = 0.125;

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
/// The colour of light that is only thought to be there, as bright as white.
fn thought_tint() -> vec3<f32> {
    if probe_volumes.tint == 0u { return vec3<f32>(1.0); }
    let shares = unpack2x16unorm(probe_volumes.tint);
    let color = vec3<f32>(shares.x, max(1.0 - shares.x - shares.y, 0.0), shares.y);
    return color / max(dot(color, vec3<f32>(0.2126, 0.7152, 0.0722)), 0.1);
}

/// The light of a place whose probe has none yet, from the lux that were guessed for it and from what it would have `outside` of
/// all volumes. It keeps the light of the sky, as if there were no probes, so nothing gets darker before its own light is there.
/// Only where the probes around it have next to nothing of the sky's light it is a room, and has what was guessed. Nor does it
/// get brighter than what the probes around the camera found, or the far end of a closed room would shine.
fn light_until_then(guess: f32, outside: vec4<f32>) -> vec4<f32> {
    // Probes that are drawn themselves must not take a guess for light, for it would stay among them.
    if !SOME_DARK || probe_volumes.guesses != 1u { return vec4<f32>(0.0); }
    let untold = guess >= UNTOLD;
    let in_room = !untold && guess >= IN_ROOM;
    let told = guess - select(select(0.0, IN_ROOM, in_room), UNTOLD, untold);
    // Whoever is told of much more than there is around the camera stands in the street before its room, or in the hall above its cellar.
    let lux = mix(told, min(told, probe_volumes.most), probe_volumes.most_known);
    let open = dot(outside.rgb, vec3<f32>(0.2126, 0.7152, 0.0722));
    // Its colour is that of the light around the camera, and no part of it is the sky's.
    let grey = vec4<f32>(lux * thought_tint(), 0.0);
    if in_room || lux >= open { return grey; }
    let sky = mix(outside, at_most(outside, probe_volumes.most), probe_volumes.most_known);
    return mix(grey, sky, select(smoothstep(0.02, 0.1, lux / open), 1.0, untold));
}

/// The first light of a probe on its way in, from the estimate of before. Where it is brighter than that it comes first, and where it is
/// darker the estimate stays until the other half of the way. So a place in the sun or beside a window is right at once, and no wall goes
/// dark for the time until the light has gone to and fro.
fn comes_in(until: vec4<f32>, own: vec4<f32>, share: f32) -> vec4<f32> {
    let is_brighter = smoothstep(0.8, 1.25, brightness(own) / max(brightness(until), 1.0e-6));
    let first = min(share / HALF_IN, 1.0);
    let last = max((share - HALF_IN) / (1.0 - HALF_IN), 0.0);
    return mix(until, own, mix(last, first, is_brighter));
}

/// The same while its first light comes in, from what its place had before. `is` is the last number of its place, above 0.
fn probe_lux_now(index: u32, normal: vec3<f32>, is: f32, outside: vec4<f32>) -> vec4<f32> {
    if !SOME_DARK || is == 1.0 || is >= IN_DOUBT || probe_volumes.guesses != 1u { return probe_lux(index, normal); }
    return comes_in(light_until_then(floor(is), outside), probe_lux(index, normal), fract(is));
}

/// Whether some probes of a cell have no light yet. Nobody knows what those see.
fn is_dark_in(v: ProbeVolume, cell: vec3<f32>) -> bool {
    if !SOME_DARK || probe_volumes.guesses % 3u == 0u { return false; }
    for (var i = 0u; i < 8u; i++) {
        let c = vec3<u32>(cell) + (vec3<u32>(i, i >> 1u, i >> 2u) & vec3<u32>(1u));
        if probe_places[v.first + c.x + v.counts.x * (c.y + v.counts.y * c.z)].w < 0.0 { return true; }
    }
    return false;
}

fn brightness(light: vec4<f32>) -> f32 { return dot(light.rgb, vec3<f32>(0.2126, 0.7152, 0.0722)); }

/// What the dark probes of a cell are thought to have at a point, mixed as the light of probes is, so that no cell shows its
/// edge. Those behind the surface stand in another room or outside and hardly count. `part` is how much of the point is theirs.
/// What the others have says nothing here: the darkest of them may stand in the cellar below the floor.
struct Thought { light: vec4<f32>, part: f32 }
fn thought_at(v: ProbeVolume, cell: vec3<f32>, grid: vec3<f32>, p: vec3<f32>, normal: vec3<f32>, outside: vec4<f32>) -> Thought {
    let part = clamp(grid - cell, vec3<f32>(0.0), vec3<f32>(1.0));
    var sum = vec4<f32>(0.0);
    var dark = 0.0;
    var all = 0.0;
    for (var i = 0u; i < 8u; i++) {
        let corner = vec3<u32>(i, i >> 1u, i >> 2u) & vec3<u32>(1u);
        let c = vec3<u32>(cell) + corner;
        let index = v.first + c.x + v.counts.x * (c.y + v.counts.y * c.z);
        let place = probe_places[index];
        if place.w == 0.0 { continue; }
        let shares = mix(1.0 - part, part, vec3<f32>(corner));
        let way = to_world(v.to_world, vec3<f32>(c)) + place.xyz - p;
        // In the air there is no surface, and all of them count.
        let front = select(clamp(dot(way, normal) / max(length(way), 1.0e-4) * 4.0, 0.0, 1.0), 1.0, all_zero(normal));
        let counts = shares.x * shares.y * shares.z * front + 1.0e-5;
        all += counts;
        if place.w >= 0.0 { continue; }
        sum += light_until_then(-1.0 - place.w, outside) * counts;
        dark += counts;
    }
    return Thought(sum / max(dark, 1.0e-9), dark / max(all, 1.0e-9));
}
fn all_zero(v: vec3<f32>) -> bool { return all(v == vec3<f32>(0.0)); }

/// Light that is at most this bright. Its share of the sky is dimmed with it: surfaces mirror the sky by that share, and with all
/// of it a dark room would have a bright one in its walls.
fn at_most(light: vec4<f32>, most: f32) -> vec4<f32> {
    return light * min(most / max(brightness(light), 1.0e-6), 1.0);
}

/// The light that was found, and bit by bit what is thought where the point belongs to dark probes. It gets no brighter by that:
/// nobody knows whether they stand in the same room, and a cellar must not shine because of the court above it.
fn with_thought(found: vec4<f32>, thought: Thought) -> vec4<f32> {
    // For probes that are drawn nothing is thought, and that would make them darker.
    if !SOME_DARK || probe_volumes.guesses != 1u { return found; }
    return mix(found, at_most(thought.light, brightness(found)), thought.part);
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

/// The bit of one of the 8 probes of a cell if it stands before the surface.
fn front_bit(v: ProbeVolume, cell: vec3<i32>, i: u32) -> u32 {
    let c = vec3<u32>(cell) + (vec3<u32>(i, i >> 1u, i >> 2u) & vec3<u32>(1u));
    let place = to_world(v.to_world, vec3<f32>(c)) + probe_places[v.first + c.x + v.counts.x * (c.y + v.counts.y * c.z)].xyz;
    return select(0u, 1u << i, dot(place - asked.at, asked.way) > 0.0);
}
/// The same for all of them.
fn front_bits(v: ProbeVolume, cell: vec3<i32>) -> u32 {
    if all_zero(asked.way) { return 255u; }
    return front_bit(v, cell, 0u) | front_bit(v, cell, 1u) | front_bit(v, cell, 2u) | front_bit(v, cell, 3u)
        | front_bit(v, cell, 4u) | front_bit(v, cell, 5u) | front_bit(v, cell, 6u) | front_bit(v, cell, 7u);
}

/// How much of the point that `sight_around` was last asked for lies in places that some probe sees.
var<private> seen_share: f32 = 1.0;
/// How well each of the 8 probes of a cell sees a point, from the 8 places around it. Places behind a wall don't count: those
/// that no probe sees, and those that share no probe with the place that matters most. With `dark` some of the probes have not
/// said yet what they see. A place that nobody sees is then no wall, and gets nothing from those behind one.
///
/// It has no loops and arrays. Each pixel comes here, and DirectX's compiler unrolls no loop that naga writes, so arrays which a
/// loop goes through stay in memory.
fn sight_around(v: ProbeVolume, cell: vec3<i32>, in_cell: vec3<f32>, through: u32, dark: bool) -> Eight {
    let at = in_cell * f32(SIGHT) - 0.5;
    let first = floor(at);
    let part = at - first;
    let i = vec3<i32>(first);
    let slab = vec4<f32>(1.0 - part.x, part.x, 1.0 - part.x, part.x) * vec4<f32>(vec2<f32>(1.0 - part.y), vec2<f32>(part.y));
    var weights = Eight(slab * (1.0 - part.z), slab * part.z);
    seen_share = 1.0;
    var near: vec4<u32>;
    var far: vec4<u32>;
    var sure_near = vec4<u32>(255u);
    var sure_far = vec4<u32>(255u);
    let inside = all(i >= vec3<i32>(0)) && all(i < vec3<i32>(SIGHT - 1));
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
    if !dark {
        weights = Eight(select(vec4<f32>(0.0), weights.near, near != none), select(vec4<f32>(0.0), weights.far, far != none));
        seen_share = dot(weights.near + weights.far, vec4<f32>(1.0));
    }
    var longest = max(weights.near, weights.far);
    var most = max(max(longest.x, longest.y), max(longest.z, longest.w));
    if most <= 0.0 { return Eight(vec4<f32>(0.0), vec4<f32>(0.0)); }
    // Those that may be the one that matters most, and the probes that a place has to share with it. Most pixels never come here, so
    // only now is it worth it to look on which side the probes stand.
    var may = weights;
    var front = 255u;
    if TRIAL_PROBE_FRONT != 0u {
        let before = vec4<u32>(front_bits(v, cell));
        let ahead = Eight(select(vec4<f32>(0.0), weights.near, (near & before) != none), select(vec4<f32>(0.0), weights.far, (far & before) != none));
        longest = max(ahead.near, ahead.far);
        let most_ahead = max(max(longest.x, longest.y), max(longest.z, longest.w));
        // At a kerb all of them may stand behind. Then they choose as if there were no side.
        if most_ahead > 0.0 {
            may = ahead;
            most = most_ahead;
            front = before.x;
        }
    }
    // The first of those that weigh the most.
    var own = select(far.w, far.z, may.far.z == most);
    own = select(own, far.y, may.far.y == most);
    own = select(own, far.x, may.far.x == most);
    own = select(own, near.w, may.near.w == most);
    own = select(own, near.z, may.near.z == most);
    own = select(own, near.y, may.near.y == most);
    own = select(own, near.x, may.near.x == most);
    if TRIAL_PROBE_FRONT != 0u { own &= front; }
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

/// 1 if one of the 8 probes of a cell sees the way from a point to itself, a place and a half before the surface.
fn sees_way(v: ProbeVolume, cell: vec3<f32>, i: u32, p: vec3<f32>, normal: vec3<f32>, far: f32, through: u32) -> f32 {
    let c = cell + vec3<f32>(vec3<u32>(i, i >> 1u, i >> 2u) & vec3<u32>(1u));
    let index = v.first + u32(c.x) + v.counts.x * (u32(c.y) + v.counts.y * u32(c.z));
    let way = to_world(v.to_world, c) + probe_places[index].xyz - p;
    // Whoever stands behind the surface knows another room.
    if dot(way, normal) <= 0.0 { return 0.0; }
    let before = to_world(v.to_grid, p + way * min(far / max(length(way), 1.0e-4), 1.0)) - cell;
    return f32((sight_of(v, vec3<i32>(cell), vec3<i32>(floor(before * f32(SIGHT))), through).x >> i) & 1u);
}
/// The same for all of them. For points in a corner: at the foot of a kerb every place in front of it lies half in the ground, and
/// none of them is seen.
fn sight_towards(v: ProbeVolume, cell: vec3<f32>, p: vec3<f32>, normal: vec3<f32>, far: f32, through: u32) -> Eight {
    return Eight(
        vec4<f32>(sees_way(v, cell, 0u, p, normal, far, through), sees_way(v, cell, 1u, p, normal, far, through),
            sees_way(v, cell, 2u, p, normal, far, through), sees_way(v, cell, 3u, p, normal, far, through)),
        vec4<f32>(sees_way(v, cell, 4u, p, normal, far, through), sees_way(v, cell, 5u, p, normal, far, through),
            sees_way(v, cell, 6u, p, normal, far, through), sees_way(v, cell, 7u, p, normal, far, through)));
}

/// Light and how much it counts.
struct Counted { light: vec4<f32>, weight: f32 }

/// What one of the 8 probes of a cell adds.
fn from_probe(v: ProbeVolume, cell: vec3<u32>, corner: vec3<u32>, open: f32, part: vec3<f32>, p: vec3<f32>, normal: vec3<f32>, towards: vec3<f32>, outside: vec4<f32>) -> Counted {
    if open <= 0.0 { return Counted(vec4<f32>(0.0), 0.0); }
    let c = cell + corner;
    let index = v.first + c.x + v.counts.x * (c.y + v.counts.y * c.z);
    let moved = probe_places[index];
    if moved.w <= 0.0 { return Counted(vec4<f32>(0.0), 0.0); }
    let shares = mix(1.0 - part, part, vec3<f32>(corner));
    let way = to_world(v.to_world, vec3<f32>(c)) + moved.xyz - p;
    let facing = dot(way, normal) / max(length(way), 1.0e-4) * 0.5 + 0.5;
    var counts = (shares.x * shares.y * shares.z + 1.0e-4) * (facing * facing + 0.1) * open;
    if TRIAL_PROBE_FRONT != 0u && !all_zero(asked.way) {
        let before = dot(way, asked.way) / max(length(way), 1.0e-4);
        if before <= 0.0 { return Counted(vec4<f32>(0.0), 0.0); }
        counts *= min(before / IN_FRONT, 1.0);
    }
    return Counted(probe_lux_now(index, towards, moved.w, outside) * counts, counts);
}

/// What the 8 probes of a cell add, as well as each of them sees the point. `grid` is where it is among all probes.
fn from_cell(v: ProbeVolume, cell: vec3<f32>, grid: vec3<f32>, seen: Eight, p: vec3<f32>, normal: vec3<f32>, towards: vec3<f32>, outside: vec4<f32>) -> Counted {
    let part = clamp(grid - cell, vec3<f32>(0.0), vec3<f32>(1.0));
    let first = vec3<u32>(cell);
    let a = from_probe(v, first, vec3<u32>(0u, 0u, 0u), seen.near.x, part, p, normal, towards, outside);
    let b = from_probe(v, first, vec3<u32>(1u, 0u, 0u), seen.near.y, part, p, normal, towards, outside);
    let c = from_probe(v, first, vec3<u32>(0u, 1u, 0u), seen.near.z, part, p, normal, towards, outside);
    let d = from_probe(v, first, vec3<u32>(1u, 1u, 0u), seen.near.w, part, p, normal, towards, outside);
    let e = from_probe(v, first, vec3<u32>(0u, 0u, 1u), seen.far.x, part, p, normal, towards, outside);
    let f = from_probe(v, first, vec3<u32>(1u, 0u, 1u), seen.far.y, part, p, normal, towards, outside);
    let g = from_probe(v, first, vec3<u32>(0u, 1u, 1u), seen.far.z, part, p, normal, towards, outside);
    let h = from_probe(v, first, vec3<u32>(1u, 1u, 1u), seen.far.w, part, p, normal, towards, outside);
    return Counted(a.light + b.light + c.light + d.light + e.light + f.light + g.light + h.light,
        a.weight + b.weight + c.weight + d.weight + e.weight + f.weight + g.weight + h.weight);
}

/// For each of the 8 probes of a cell, how much it sees of what lies close to a point of a surface: two places in front of it, and from
/// there two to each side along the surface.
fn sight_close_by(v: ProbeVolume, cell: vec3<f32>, p: vec3<f32>, normal: vec3<f32>, place: f32) -> Eight {
    let along = normalize(cross(normal, select(vec3<f32>(0.0, 1.0, 0.0), vec3<f32>(1.0, 0.0, 0.0), abs(normal.y) > 0.7))) * (2.0 * place);
    let across = cross(normal, along);
    let ahead = p + normal * (2.0 * place);
    let c = vec3<i32>(cell);
    let a = sight_of(v, c, vec3<i32>(floor((to_world(v.to_grid, ahead) - cell) * f32(SIGHT))), 0u).x;
    let b = sight_of(v, c, vec3<i32>(floor((to_world(v.to_grid, ahead + along) - cell) * f32(SIGHT))), 0u).x;
    let d = sight_of(v, c, vec3<i32>(floor((to_world(v.to_grid, ahead - along) - cell) * f32(SIGHT))), 0u).x;
    let e = sight_of(v, c, vec3<i32>(floor((to_world(v.to_grid, ahead + across) - cell) * f32(SIGHT))), 0u).x;
    let f = sight_of(v, c, vec3<i32>(floor((to_world(v.to_grid, ahead - across) - cell) * f32(SIGHT))), 0u).x;
    return weigh_all(Eight(vec4<f32>(0.2), vec4<f32>(0.2, 0.0, 0.0, 0.0)), vec4<u32>(a, b, d, e), vec4<u32>(f, 0u, 0u, 0u));
}

/// What a place gets that no probe is known to see, from those around it whose sight is in doubt. It may have been hidden by
/// what has moved on since. Whoever stands behind the surface knows another room. Its weight is 0 if none of them is in doubt.
///
/// One in doubt may stand on the roof, and in the end nobody but those there is in doubt. So where anybody sees what lies close by, the
/// light is that of those who do, in doubt or not. What moves seldom hides all of it.
///
/// The faces of probes get nothing from them. A probe is drawn again until its light rests, and the daylight that got in beside a door that
/// had just shut was still there when it did. Nobody was in doubt any more then, so nobody looked again. What they don't get here they get
/// in the next round, when it is known who sees the place.
fn light_in_doubt(v: ProbeVolume, p: vec3<f32>, normal: vec3<f32>, towards: vec3<f32>, outside: vec4<f32>) -> Counted {
    if probe_volumes.guesses >= 2u { return Counted(vec4<f32>(0.0), 0.0); }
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
        let one = from_probe(v, vec3<u32>(cell), corner, 1.0, part, p, normal, towards, outside);
        sum.light += one.light;
        sum.weight += one.weight;
    }
    if sum.weight <= 0.0 { return sum; }
    let close = from_cell(v, cell, grid, sight_close_by(v, cell, p, normal, place), p, normal, towards, outside);
    if close.weight > 0.0 { return close; }
    return sum;
}

/// Below this share of places that a probe sees the light of those in doubt comes in, so that no line shows where the last one ends.
/// Along a wall half of the places lie in it, and there nothing from behind the wall may come in.
const HARDLY_SEEN = 0.25;

/// The light of a volume's probes at a point of a surface: lux in rgb, and the share of the sky. 0 where no probe sees it.
/// Those in the street see into a room through its window. They count only where nobody else sees a place, as on the back of a
/// curtain, for they don't know what the wall around the window keeps out. `outside` is what the point would have outside of all
/// volumes, and is only asked for with `probe_volumes.guesses`. `flat_way` is the normal without the bumps of a normal map, and `ahead_way` goes
/// from the surface to the place before it, in places.
fn volume_light(v: ProbeVolume, p: vec3<f32>, normal: vec3<f32>, flat_way: vec3<f32>, ahead_way: vec3<f32>, towards: vec3<f32>, outside: vec4<f32>) -> vec4<f32> {
    asked = Asked(p, select(vec3<f32>(0.0), flat_way, TRIAL_PROBE_FRONT != 0u));
    let last = vec3<f32>(v.counts) - 1.0;
    let grid = clamp(to_world(v.to_grid, p), vec3<f32>(0.0), last);
    // One place, in metres. That far before a wall all of the places around a point are on its side of it.
    let place = max(v.spacing.x, max(v.spacing.y, v.spacing.z)) / f32(SIGHT);
    let before = clamp(to_world(v.to_grid, p + ahead_way * place), vec3<f32>(0.0), last);
    let cell = clamp(floor(before), vec3<f32>(0.0), last - 1.0);
    let dark = is_dark_in(v, cell);
    let found = from_cell(v, cell, grid, sight_around(v, vec3<i32>(cell), before - cell, 0u, dark), p, normal, towards, outside);
    // Nearly every pixel ends here.
    if found.weight > 0.0 && !dark && seen_share >= HARDLY_SEEN { return found.light / found.weight; }
    var thought: Thought;
    if dark {
        thought = thought_at(v, cell, grid, p, normal, outside);
        if found.weight > 0.0 { return with_thought(found.light / found.weight, thought); }
    }
    // Those in doubt may stand on the roof. Where some have no light yet nobody could say that they don't belong here, so the place has the
    // estimate, and the faces of probes have nothing. Whatever these saw would stay in the room as light.
    if !dark {
        let doubted = light_in_doubt(v, p, normal, towards, outside);
        let in_doubt = doubted.light / max(doubted.weight, 1.0e-9);
        if found.weight > 0.0 {
            let light = found.light / found.weight;
            if doubted.weight <= 0.0 { return light; }
            return mix(in_doubt, light, smoothstep(0.0, HARDLY_SEEN, seen_share));
        }
        if doubted.weight > 0.0 { return in_doubt; }
    }
    // With `TRIAL_PROBE_FRONT` a last one takes the light of those behind the surface after all, if nobody else has any.
    for (var attempt = 1u; attempt < select(6u, 7u, TRIAL_PROBE_FRONT != 0u); attempt++) {
        let gives_in = attempt == 6u;
        if gives_in { asked.way = vec3<f32>(0.0); }
        let through = select(attempt / 3u, 0u, gives_in);
        let out = attempt % 3u;
        let ahead = clamp(to_world(v.to_grid, p + normal * place * f32(min(out + 1u, 2u))), vec3<f32>(0.0), last);
        let there = clamp(floor(ahead), vec3<f32>(0.0), last - 1.0);
        let dark_there = is_dark_in(v, there);
        // Those that see it without a window may only be dark still.
        if through > 0u && dark_there {
            if TRIAL_PROBE_FRONT != 0u { continue; }
            break;
        }
        var seen: Eight;
        if out < 2u {
            seen = sight_around(v, vec3<i32>(there), ahead - there, through, dark_there);
        } else {
            seen = sight_towards(v, there, p, normal, place * 1.5, through);
        }
        let other = from_cell(v, there, grid, seen, p, normal, towards, outside);
        if other.weight > 0.0 {
            if dark { return with_thought(other.light / other.weight, thought); }
            return other.light / other.weight;
        }
    }
    if dark { return thought.light; }
    return vec4<f32>(0.0);
}

/// The mean of `probe_lux_now` over all ways a surface could face. The four corners of a tetrahedron give the mean of everything
/// a probe's tile can hold but its finest detail.
fn probe_air_now(index: u32, is: f32, outside: vec4<f32>) -> vec4<f32> {
    let light = (probe_lux(index, vec3<f32>(0.57735)) + probe_lux(index, vec3<f32>(0.57735, -0.57735, -0.57735))
        + probe_lux(index, vec3<f32>(-0.57735, 0.57735, -0.57735)) + probe_lux(index, vec3<f32>(-0.57735, -0.57735, 0.57735))) * 0.25;
    if !SOME_DARK || is == 1.0 || is >= IN_DOUBT || probe_volumes.guesses != 1u { return light; }
    return comes_in(light_until_then(floor(is), outside), light, fract(is));
}
/// What one of the 8 probes of a cell adds to a point in the air.
fn air_from(v: ProbeVolume, cell: vec3<u32>, corner: vec3<u32>, open: f32, part: vec3<f32>, outside: vec4<f32>) -> Counted {
    if open <= 0.0 { return Counted(vec4<f32>(0.0), 0.0); }
    let c = cell + corner;
    let index = v.first + c.x + v.counts.x * (c.y + v.counts.y * c.z);
    let is = probe_places[index].w;
    if is <= 0.0 { return Counted(vec4<f32>(0.0), 0.0); }
    let shares = mix(1.0 - part, part, vec3<f32>(corner));
    let counts = (shares.x * shares.y * shares.z + 1.0e-4) * open;
    return Counted(probe_air_now(index, is, outside) * counts, counts);
}
/// The same for all 8.
fn air_in(v: ProbeVolume, cell: vec3<u32>, seen: Eight, part: vec3<f32>, outside: vec4<f32>) -> Counted {
    let a = air_from(v, cell, vec3<u32>(0u, 0u, 0u), seen.near.x, part, outside);
    let b = air_from(v, cell, vec3<u32>(1u, 0u, 0u), seen.near.y, part, outside);
    let c = air_from(v, cell, vec3<u32>(0u, 1u, 0u), seen.near.z, part, outside);
    let d = air_from(v, cell, vec3<u32>(1u, 1u, 0u), seen.near.w, part, outside);
    let e = air_from(v, cell, vec3<u32>(0u, 0u, 1u), seen.far.x, part, outside);
    let f = air_from(v, cell, vec3<u32>(1u, 0u, 1u), seen.far.y, part, outside);
    let g = air_from(v, cell, vec3<u32>(0u, 1u, 1u), seen.far.z, part, outside);
    let h = air_from(v, cell, vec3<u32>(1u, 1u, 1u), seen.far.w, part, outside);
    return Counted(a.light + b.light + c.light + d.light + e.light + f.light + g.light + h.light,
        a.weight + b.weight + c.weight + d.weight + e.weight + f.weight + g.weight + h.weight);
}

/// Lux at a point in the air from every side, and the share of the sky. `outside` is as in `volume_light`.
fn volume_air(v: ProbeVolume, p: vec3<f32>, outside: vec4<f32>) -> vec4<f32> {
    let last = vec3<f32>(v.counts) - 1.0;
    let grid = clamp(to_world(v.to_grid, p), vec3<f32>(0.0), last);
    let cell = clamp(floor(grid), vec3<f32>(0.0), last - 1.0);
    let part = grid - cell;
    let dark = is_dark_in(v, cell);
    asked.way = vec3<f32>(0.0);
    var found: Counted;
    // The second time through windows too, if nobody sees it otherwise. Written once, as the compiled shader has all of it
    // for each place where it is asked for.
    for (var through = 0u; through < 2u; through++) {
        found = air_in(v, vec3<u32>(cell), sight_around(v, vec3<i32>(cell), part, through, dark), part, outside);
        if found.weight > 0.0 || dark { break; }
    }
    if found.weight <= 0.0 {
        for (var i = 0u; i < 8u; i++) {
            let corner = vec3<u32>(i, i >> 1u, i >> 2u) & vec3<u32>(1u);
            let c = vec3<u32>(cell) + corner;
            if probe_places[v.first + c.x + v.counts.x * (c.y + v.counts.y * c.z)].w < IN_DOUBT { continue; }
            let one = air_from(v, vec3<u32>(cell), corner, 1.0, part, outside);
            found.light += one.light;
            found.weight += one.weight;
        }
    }
    let light = found.light / max(found.weight, 1.0e-9);
    if !dark { return light; }
    let thought = thought_at(v, cell, grid, p, vec3<f32>(0.0), outside);
    if found.weight <= 0.0 { return thought.light; }
    return with_thought(light, thought);
}
