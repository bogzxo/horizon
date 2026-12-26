// river.wgsl (water): the way of a river, cut from bank to bank every metre or so. Goes after waves.wgsl. The mesh of a river and the
// pass that lights it both ask here.
struct Cut {
    middle: vec3<f32>, half: f32,                   // from the middle of its box, and metres to a bank
    along: vec2<f32>, speed: f32, slope: f32,       // where it flows, metres a second in the middle, metres up on each
    gone: f32, own: f32, white: f32, shown: f32,    // metres from the beginning, less than 1 where it becomes a lake, foam, less than 1 at its ends
}
@group(0) @binding(34) var<storage, read> river_cuts: array<Cut>;

/// A place of a river. `aside` is from its middle to the right of whoever goes with the water, in metres.
struct Reach {
    along: vec2<f32>, speed: f32, fast: f32,        // metres a second here, and in the middle
    slope: f32, gone: f32, aside: f32, bank: f32,   // `bank` goes from 0 in the middle to 1
    own: f32, white: f32, shown: f32,
}

/// The place of a point over the piece between a cut and the next one. A piece is no rectangle in a bend, so its two sides say together how
/// far on the point is. In this way the pieces fit together.
fn reach_of(w: Water, cut: u32, p: vec3<f32>) -> Reach {
    let a = river_cuts[w.first + cut];
    let b = river_cuts[w.first + cut + 1u];
    let q = p.xz - w.place.xz;
    let whole = dot(q - a.middle.xz, a.along) + dot(b.middle.xz - q, b.along);
    let part = clamp(dot(q - a.middle.xz, a.along) / max(whole, 1.0e-4), -0.5, 1.5);
    var r: Reach;
    r.along = normalize(mix(a.along, b.along, part));
    r.aside = dot(q - mix(a.middle.xz, b.middle.xz, part), vec2<f32>(-r.along.y, r.along.x));
    r.bank = clamp(abs(r.aside) / mix(a.half, b.half, part), 0.0, 1.0);
    r.fast = mix(a.speed, b.speed, part);
    r.speed = r.fast * (1.0 - r.bank * r.bank);
    r.slope = mix(a.slope, b.slope, part);
    r.gone = mix(a.gone, b.gone, part);
    r.own = mix(a.own, b.own, part);
    r.white = mix(a.white, b.white, part);
    r.shown = mix(a.shown, b.shown, part);
    return r;
}

/// Where the shape of the water stands still though the water flows, as behind each stone of the ground.
fn standing_place(gone: f32, aside: f32) -> vec2<f32> { return vec2<f32>(gone / 2.3, aside / 1.9) + 0.37; }
/// Metres that foaming water rises over its level and sinks below it.
const ROUGH = 0.09;
