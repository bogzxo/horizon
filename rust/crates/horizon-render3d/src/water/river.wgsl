// river.wgsl (water): the way of a river, cut from bank to bank every metre or so. Goes after waves.wgsl. The mesh of a river and the
// pass that lights it both ask here.
struct Cut {
    middle: vec3<f32>, half: f32,                   // from the middle of its box, and metres to a bank
    along: vec2<f32>, speed: f32, slope: f32,       // where it flows, metres a second in the middle along the surface, metres up on each
    gone: f32, own: f32, white: f32, shown: f32,    // metres from the beginning, less than 1 where it becomes a lake, foam, less than 1 at its ends
    since: f32, bend: f32, wake: f32, pad: f32,    // travel time and signed turns here and upstream
}
@group(0) @binding(34) var<storage, read> river_cuts: array<Cut>;

/// A place of a river. `aside` is from its middle to the right of whoever goes with the water, in metres.
struct Reach {
    along: vec2<f32>, speed: f32, fast: f32,        // metres a second here, and in the middle
    slope: f32, gone: f32, aside: f32, bank: f32,   // `bank` goes from 0 in the middle to 1
    own: f32, white: f32, shown: f32,
    since: f32, rest: f32,                          // `rest` are the metres to the bank
    fall: f32,                                      // 1 where it falls, and 0 where it flows
    bend: f32, wake: f32,
}
/// Metres down on each along the ground from which on a river begins to be a fall, and from which on it is nothing else.
const FALL = vec2<f32>(0.35, 0.9);

/// The place of a point over the piece between a cut and the next one. A piece is no rectangle in a bend, so its two sides say together how
/// far on the point is. In this way the pieces fit together. In a fall two cuts are nearly over each other, so the height counts too.
fn reach_of(w: Water, cut: u32, p: vec3<f32>) -> Reach {
    let a = river_cuts[w.first + cut];
    let b = river_cuts[w.first + cut + 1u];
    let q = p - w.place;
    let past = dot(q - a.middle, normalize(vec3<f32>(a.along.x, a.slope, a.along.y)));
    let left = dot(b.middle - q, normalize(vec3<f32>(b.along.x, b.slope, b.along.y)));
    let part = clamp(past / max(past + left, 1.0e-4), -0.5, 1.5);
    var r: Reach;
    r.along = normalize(mix(a.along, b.along, part));
    r.aside = dot(q.xz - mix(a.middle.xz, b.middle.xz, part), vec2<f32>(-r.along.y, r.along.x));
    let half = mix(a.half, b.half, part);
    r.bank = clamp(abs(r.aside) / half, 0.0, 1.0);
    r.rest = max(half - abs(r.aside), 0.0);
    r.fast = mix(a.speed, b.speed, part);
    r.slope = mix(a.slope, b.slope, part);
    // Nothing holds the water of a fall back at its sides.
    r.fall = smoothstep(FALL.x, FALL.y, -r.slope);
    r.speed = r.fast * (1.0 - r.bank * r.bank * (1.0 - r.fall));
    r.gone = mix(a.gone, b.gone, part);
    r.own = mix(a.own, b.own, part);
    r.white = mix(a.white, b.white, part);
    r.shown = mix(a.shown, b.shown, part);
    r.since = mix(a.since, b.since, part);
    r.bend = mix(a.bend, b.bend, part);
    r.wake = mix(a.wake, b.wake, part);
    return r;
}

/// Where the shape of the water stands still though the water flows, as behind each stone of the ground.
fn standing_place(gone: f32, aside: f32) -> vec2<f32> { return vec2<f32>(gone / 2.3, aside / 1.9) + 0.37; }
/// Metres that foaming water rises over its level and sinks below it.
const ROUGH = 0.09;
/// How much higher that is where the water is wild, for each 1 of `turbulence` over that of a usual brook.
const ROUGHER = 0.4;
