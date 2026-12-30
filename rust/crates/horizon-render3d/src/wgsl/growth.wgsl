// growth.wgsl: how much moss, lichen or ivy a place of a model has. Goes after resolve.wgsl.
//
// growth_table   one record for each model that something grows on, six texels long, and behind the records the bricks of each kind,
//                four to a texel. A brick has the number of its place in growth_cells, plus one. 0 is a brick with nothing.
//   record 0     the first corner in meters of the model, and cells to a meter
//   record 1     bricks along each axis, and how many kinds there are
//   record 2..6  of a kind: its material, the texel where its bricks begin, and how much it prefers low places
// growth_cells   bricks of 8 x 8 x 8 cells with one more on each side, so that the sampler never looks into another brick
@group(2) @binding(4) var growth_cells: texture_3d<f32>;
@group(2) @binding(5) var growth_table: texture_2d<u32>;

const GROWTH_RECORD = 6u;
const GROWTH_KINDS = 4u;
/// Texels of a brick, bricks in a row of the atlas and texels in a row of the table. See growth/mod.rs.
const GROWTH_WIDE = 10.0;
const GROWTH_ROW = 32u;
const GROWTH_TABLE_ROW = 1024u;

/// What grows the most at a place: how much of the place it takes, from 0 to 1, and the number of its material.
struct Growth { material: u32, amount: f32 }

fn growth_word(at: u32) -> vec4<u32> {
    return textureLoad(growth_table, vec2<u32>(at % GROWTH_TABLE_ROW, at / GROWTH_TABLE_ROW), 0);
}

fn growth_random(cell: vec3<i32>) -> f32 {
    var n = (u32(cell.x) * 0x9e3779b1u) ^ (u32(cell.y) * 0x85ebca77u) ^ (u32(cell.z) * 0xc2b2ae3du);
    n = (n ^ (n >> 15u)) * 0x2c1b3c6du;
    n = (n ^ (n >> 12u)) * 0x297a2d39u;
    return f32((n ^ (n >> 15u)) >> 8u) / 16777216.0;
}

fn growth_noise(at: vec3<f32>) -> f32 {
    let low = vec3<i32>(floor(at));
    var part = fract(at);
    part = part * part * (3.0 - 2.0 * part);
    var sum = 0.0;
    for (var i = 0; i < 8; i++) {
        let up = vec3<i32>(i & 1, (i >> 1u) & 1, i >> 2u);
        let share = select(1.0 - part, part, up == vec3<i32>(1));
        sum += growth_random(low + up) * share.x * share.y * share.z;
    }
    return sum;
}

/// What grows on the model with record `growth`, counted from 1, at a place in meters of the resting model, before bones and wind. `height` is how high the material
/// below is there, from 0 to 1, and 0.5 for one without a height map. `wide` is how many meters of the model a pixel covers.
fn growth_at(growth: u32, place: vec3<f32>, height: f32, wide: f32) -> Growth {
    var most = Growth(0u, 0.0);
    if growth == 0u { return most; }
    let first = (growth - 1u) * GROWTH_RECORD;
    let corner = growth_word(first);
    let size = growth_word(first + 1u);
    let cells = (place - bitcast<vec3<f32>>(corner.xyz)) * bitcast<f32>(corner.w);
    let brick = vec3<i32>(floor(cells * 0.125));
    if any(brick < vec3<i32>(0)) || any(brick >= vec3<i32>(size.xyz)) { return most; }
    let inside = cells - vec3<f32>(brick * 8);
    let number = u32(brick.x) + size.x * (u32(brick.y) + size.y * u32(brick.z));
    // Tufts and gaps smaller than a cell. Far away they are as large as a pixel, and only their mean is left.
    var fine = -1.0;
    for (var i = 0u; i < min(size.w, GROWTH_KINDS); i++) {
        let kind = growth_word(first + 2u + i);
        let entry = growth_word(kind.y + (number >> 2u))[number & 3u];
        if entry == 0u { continue; }
        let slot = entry - 1u;
        let at = vec3<f32>(f32(slot % GROWTH_ROW), f32(slot / GROWTH_ROW % GROWTH_ROW), f32(slot / (GROWTH_ROW * GROWTH_ROW))) * GROWTH_WIDE;
        let amount = textureSampleLevel(growth_cells, map_sampler, (at + 1.0 + inside) / vec3<f32>(textureDimensions(growth_cells)), 0.0).r;
        if amount <= 0.002 { continue; }
        if fine < 0.0 {
            let seen = 1.0 - smoothstep(0.01, 0.04, wide);
            fine = 0.5;
            if seen > 0.0 { fine += seen * (0.65 * growth_noise(place * 28.0) + 0.35 * growth_noise(place * 73.0) - 0.5); }
        }
        // Low places are taken first, and between two that are as low the tufts decide.
        let joints = bitcast<f32>(kind.z);
        let wants = clamp(0.5 + (0.5 - height) * joints + (fine - 0.5) * (1.0 - 0.5 * joints), 0.0, 1.0);
        // Nothing at 0 and everything at 1.
        let begins = mix(1.12, -0.12, amount);
        let share = smoothstep(begins - 0.12, begins + 0.12, wants);
        if share > most.amount { most = Growth(kind.x, share); }
    }
    return most;
}
