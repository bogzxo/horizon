// rings.wgsl (water): a step of the rings on the water, around whatever falls or swims in it. A square of cells around the camera
// holds how high the surface is over its waves, and how fast it rises. Goes after waves.wgsl, whose waters say where a ring has to
// turn back.
//
// A cell keeps its texel while the square goes along with the camera: the world is laid over the texture again and again, and what
// comes into the square begins flat.
struct Step {
    origin: vec2<i32>, before: vec2<i32>,     // the lowest cell of the square, now and in the last step, in cells of the world
    corner: vec2<f32>,                        // that cell from the camera, in metres
    count: u32, fresh: u32,                   // how many fall in, and whether nothing of the last step counts
    fallen: array<vec4<f32>, 32>,             // from the lowest cell in cells, along x and z, how wide, and metres
}
@group(0) @binding(0) var<uniform> now: Step;
@group(0) @binding(1) var last_rings: texture_2d<f32>;
@group(0) @binding(2) var next_rings: texture_storage_2d<rgba16float, write>;

const CELLS = 256;
const CELL = 0.125;
const SECONDS = 1.0 / 60.0;
/// Metres a second. Real rings of this size go between 0.7 and 1.6.
const FAST = 1.4;
/// What a step leaves of them. After two seconds a third is left.
const KEPT = 0.992;

fn known(cell: vec2<i32>) -> vec2<f32> {
    let at = cell - now.before;
    if now.fresh != 0u || any(at < vec2<i32>(0)) || any(at >= vec2<i32>(CELLS)) { return vec2<f32>(0.0); }
    return textureLoad(last_rings, vec2<u32>(cell & vec2<i32>(CELLS - 1)), 0).xy;
}

fn has_water(cell: vec2<i32>) -> bool {
    let p = (vec2<f32>(cell - now.origin) + 0.5) * CELL + now.corner;
    for (var i = 0u; i < min(waters.count, MOST_WATERS); i++) {
        let w = waters.all[i];
        let q = into_water(w, vec3<f32>(p.x - w.place.x, 0.0, p.y - w.place.z)).xz;
        if all(inside(w, q) == q) { return true; }
    }
    return false;
}

/// A wall sends a ring back, which is so when the surface doesn't lean there.
fn beside(cell: vec2<i32>, own: f32) -> f32 {
    if has_water(cell) { return known(cell).x; }
    return own;
}

@compute @workgroup_size(8, 8)
fn cs_water_rings(@builtin(global_invocation_id) id: vec3<u32>) {
    let place = (vec2<i32>(id.xy) - now.origin) & vec2<i32>(CELLS - 1);
    let cell = now.origin + place;
    if !has_water(cell) {
        textureStore(next_rings, id.xy, vec4<f32>(0.0));
        return;
    }
    let own = known(cell);
    let left = beside(cell - vec2<i32>(1, 0), own.x);
    let right = beside(cell + vec2<i32>(1, 0), own.x);
    let back = beside(cell - vec2<i32>(0, 1), own.x);
    let front = beside(cell + vec2<i32>(0, 1), own.x);
    let bends = (left + right + back + front - 4.0 * own.x) / (CELL * CELL);
    // Towards the border of the square they go out, so that nothing comes back from there.
    let middle = abs(vec2<f32>(place) - 0.5 * f32(CELLS)) / (0.5 * f32(CELLS));
    let border = smoothstep(0.85, 1.0, max(middle.x, middle.y));
    var rises = (own.y + bends * FAST * FAST * SECONDS) * KEPT * (1.0 - 0.2 * border);
    var height = own.x * KEPT * (1.0 - 0.2 * border) + rises * SECONDS;
    for (var i = 0u; i < min(now.count, 32u); i++) {
        let one = now.fallen[i];
        let away = distance(vec2<f32>(place) + 0.5, one.xy) / one.z;
        // A hollow with the water that was in it as a wall around it, together as much as there was.
        if away < 3.0 { height -= one.w * (1.0 - away * away) * exp(-away * away); }
    }
    height = clamp(height, -0.5, 0.5);
    rises = clamp(rises, -5.0, 5.0);
    textureStore(next_rings, id.xy, vec4<f32>(height, rises, vec2<f32>(right - left, front - back) / (2.0 * CELL)));
}
