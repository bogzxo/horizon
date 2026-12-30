// move.wgsl: cs_particles_move bears particles and moves them by a frame. Goes after common.wgsl, gusts.wgsl and shared.wgsl.
//
// A chunk is 64 places of one emitter. The CPU only lists those of emitters that have something alive, and tells how many
// are born. Everything else about them is known here alone.
@group(0) @binding(0) var<uniform> emitters: array<Emitter, 128>;
@group(0) @binding(1) var<storage, read_write> particles: array<Particle>;
/// The emitter, and the first of its places that belongs to the chunk.
@group(0) @binding(2) var<storage, read> chunks: array<vec2<u32>>;
@group(0) @binding(3) var<storage, read> floors: array<f32>;
/// Of the first view, whose wind blows everywhere.
@group(0) @binding(4) var<uniform> view: GpuView;

/// Seconds. What takes longer is done in several steps, or it would fly through the ground.
const STEP = 0.034;
const MOST_STEPS = 24u;
/// Metres below the ground at which something counts as under it from the start, such as what is below a roof.
const UNDER = 0.35;

fn turned(m: mat3x4<f32>, v: vec3<f32>) -> vec3<f32> { return vec4<f32>(v, 0.0) * m; }

/// Air that turns in itself and never piles up, as each part doesn't depend on its own axis (after Arnold, Beltrami, Childress).
fn swirl(p: vec3<f32>, t: f32) -> vec3<f32> {
    let a = p + vec3<f32>(0.31, 0.17, 0.23) * t;
    let b = p * 2.13 + vec3<f32>(-0.37, 0.29, 0.41) * t + 5.7;
    let large = sin(a.yzx) + cos(a.zxy * 1.31);
    let small = sin(b.zxy) + cos(b.yzx * 1.17);
    return large * 0.5 + small * 0.25;
}

/// The wind where a particle is, as strong as the emitter lets it feel it. It comes in the gusts that the plants there sway in.
fn blown(e: u32, p: vec3<f32>) -> vec3<f32> {
    let wind = emitters[e].wind;
    if all(wind == vec3<f32>(0.0)) { return wind; }
    if (emitters[e].flags & EMITTER_LOCAL) != 0u {
        // They stay together, so all of them have the gust at their emitter, and it only gets stronger and weaker.
        return wind * air_at(vec2<f32>(emitters[e].place[0].w, emitters[e].place[2].w)).x;
    }
    let air = air_at(p.xz);
    return vec3<f32>(wind.x * air.y - wind.z * air.z, 0.0, wind.x * air.z + wind.z * air.y) * air.x;
}

/// How high the ground below a place is.
fn floor_at(e: u32, p: vec3<f32>) -> f32 {
    let side = emitters[e].floor_side;
    if side == 0u { return NO_FLOOR; }
    let cell = vec2<i32>(floor(p.xz / emitters[e].floor_cell));
    let inside = cell - emitters[e].floor_low;
    if any(inside < vec2<i32>(0)) || any(inside >= vec2<i32>(i32(side))) { return NO_FLOOR; }
    // The square goes along with the emitter, and each cell keeps its place in the list meanwhile.
    let at = vec2<u32>(((cell % i32(side)) + i32(side)) % i32(side));
    return floors[emitters[e].floor_first + at.y * side + at.x];
}

/// A direction no further off `way` than the cosine `narrow` says.
fn within(way: vec3<f32>, narrow: f32, chance: vec2<f32>) -> vec3<f32> {
    let z = mix(narrow, 1.0, chance.x);
    let r = sqrt(max(1.0 - z * z, 0.0));
    let turn = chance.y * 6.2831853;
    let side = select(vec3<f32>(1.0, 0.0, 0.0), vec3<f32>(0.0, 1.0, 0.0), abs(way.y) < 0.9);
    let u = normalize(cross(side, way));
    return u * (r * cos(turn)) + cross(way, u) * (r * sin(turn)) + way * z;
}

fn spot(e: u32, chance: vec4<f32>) -> vec3<f32> {
    let half = emitters[e].size * 0.5;
    switch emitters[e].shape {
        case SHAPE_BOX: { return (chance.xyz * 2.0 - 1.0) * half; }
        case SHAPE_BALL: { return within(vec3<f32>(0.0, 1.0, 0.0), -1.0, chance.xy) * pow(chance.z, 1.0 / 3.0) * half; }
        case SHAPE_DISC: {
            let turn = chance.x * 6.2831853;
            return vec3<f32>(cos(turn), 0.0, sin(turn)) * sqrt(chance.y) * half;
        }
        default: { return vec3<f32>(0.0); }
    }
}

/// Number `n` of those that are born in this frame, as it was at its birth. Its age is the time that has gone by since.
fn born(e: u32, n: u32) -> Particle {
    let serial = emitters[e].serial + n;
    let seed = emitters[e].seed;
    let a = chances(seed, serial, 1u);
    let b = chances(seed, serial, 2u);
    var p: Particle;
    p.chance = (serial * 2654435769u) ^ seed;
    p.life = max(emitters[e].life * (1.0 + emitters[e].life_spread * (b.z * 2.0 - 1.0)), 0.01);
    p.age = emitters[e].span * (1.0 - (f32(n) + a.w) / f32(emitters[e].born));
    let speed = emitters[e].speed * (1.0 + emitters[e].speed_spread * (b.w * 2.0 - 1.0));
    let way = within(emitters[e].direction, emitters[e].narrow, b.xy);
    p.position = spot(e, a);
    if (emitters[e].flags & EMITTER_LOCAL) != 0u {
        p.velocity = way * speed;
        return p;
    }
    // One that moves leaves them where it was, not all at the same place.
    let past = clamp(p.age / max(emitters[e].seconds, 1.0e-6), 0.0, 1.0);
    let now = to_world(emitters[e].place, p.position);
    p.position = mix(now, to_world(emitters[e].before, p.position), past);
    let turned_way = turned(emitters[e].place, way);
    p.velocity = turned_way * (speed / max(length(turned_way), 1.0e-6));
    return p;
}

fn land(e: u32, p: ptr<function, Particle>, ground: f32) {
    let bounce = emitters[e].bounce;
    (*p).position.y = ground;
    switch emitters[e].lands {
        case LANDS_ENDS: { (*p).life = 0.0; }
        case LANDS_BOUNCES: {
            let up = abs((*p).velocity.y) * bounce;
            (*p).velocity = vec3<f32>((*p).velocity.x, 0.0, (*p).velocity.z) * (0.5 + 0.5 * bounce) + vec3<f32>(0.0, up, 0.0);
            // What hardly hops any more lies still, or it would tremble.
            if up < 0.25 { (*p).velocity = vec3<f32>(0.0); (*p).state = LYING; }
        }
        case LANDS_STAYS: { (*p).velocity = vec3<f32>(0.0); (*p).state = LYING; }
        default: {
            (*p).velocity = vec3<f32>(0.0);
            (*p).state = SPLASHING;
            (*p).age = 0.0;
            (*p).life = SPLASH;
        }
    }
}

@compute @workgroup_size(64)
fn cs_particles_move(@builtin(workgroup_id) group: vec3<u32>, @builtin(local_invocation_index) index: u32) {
    let e = chunks[group.x].x;
    let count = emitters[e].count;
    let slot = chunks[group.x].y + index;
    if slot >= count { return; }
    let at = emitters[e].first + slot;
    let number = (slot + count - emitters[e].start) % count;
    var p: Particle;
    var left = emitters[e].seconds;
    let outside = (emitters[e].flags & EMITTER_OUTSIDE) != 0u;
    if number < emitters[e].born {
        p = born(e, number);
        left = p.age;
        p.age = 0.0;
        if outside && p.position.y < floor_at(e, p.position) { p.life = 0.0; left = 0.0; }
    } else {
        p = particles[at];
        if p.life <= 0.0 { return; }
    }
    let steps = clamp(u32(ceil(left / STEP)), 1u, MOST_STEPS);
    let dt = left / f32(steps);
    let drag = emitters[e].drag;
    let slowed = exp(-drag * dt);
    let lands = emitters[e].lands != LANDS_NOT && (emitters[e].flags & EMITTER_LOCAL) == 0u;
    // A gust is many metres wide, so one is enough for all steps.
    let wind = blown(e, p.position);
    for (var i = 0u; i < steps; i++) {
        p.age += dt;
        if p.age >= p.life { p.life = 0.0; break; }
        if p.state != FLYING { continue; }
        var air = wind;
        if emitters[e].turbulence > 0.0 {
            air += swirl(p.position * emitters[e].swirls, emitters[e].time) * emitters[e].turbulence;
        }
        p.velocity = air + (p.velocity - air) * slowed + emitters[e].pull * dt;
        let was = p.position.y;
        p.position += p.velocity * dt;
        if lands && p.velocity.y < 0.0 {
            let ground = floor_at(e, p.position);
            if p.position.y <= ground && was > ground - UNDER { land(e, &p, ground); }
            // The wind has carried it below a roof or an awning from the side. The floor knows only how high things are, not where
            // walls stand, so rain ends below everything.
            else if outside && p.position.y < ground - UNDER { p.life = 0.0; }
        }
        if p.life <= 0.0 { break; }
    }
    particles[at] = p;
}
