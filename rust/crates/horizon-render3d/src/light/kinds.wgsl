// kinds.wgsl: what the light of each 8 x 8 pixels needs, for `light_kinds` in trial.rs. Goes after common.wgsl.
// Most of a picture has neither leaves nor a coat, no lamp close by and no edge of a shadow. lighting.wgsl is compiled once
// for each kind and leaves out what its tiles don't have.
struct KindInputs { gi: u32, capture: u32, tile_lamps: u32, lights: u32 }       // as `LightingInputs`
@group(0) @binding(3) var<uniform> inputs: KindInputs;
@group(0) @binding(4) var depth: texture_depth_2d;
@group(0) @binding(7) var gb_params: texture_2d<f32>;
@group(0) @binding(13) var shadow_bits: texture_2d<u32>;
/// The lamps of each tile, and behind them all kinds.
@group(0) @binding(15) var<storage, read_write> tile_lamps: array<u32>;

const FOUND_LIT = 1u; const FOUND_LAMPS = 2u; const FOUND_LAYERS = 4u;
var<workgroup> found: atomic<u32>;
/// The bits that a pixel here has, and those that one hasn't, in both words of `cs_shadow_bits`.
var<workgroup> some_lit: array<atomic<u32>, 2>;
var<workgroup> some_dark: array<atomic<u32>, 2>;

@compute @workgroup_size(8, 8)
fn cs_light_kinds(@builtin(workgroup_id) group: vec3<u32>, @builtin(local_invocation_id) local: vec3<u32>, @builtin(local_invocation_index) index: u32) {
    let size = textureDimensions(depth);
    let tiles = (size + 7u) / 8u;
    let tile = group.y * tiles.x + group.x;
    // Lighting counts the bits of the pixels from one before to two behind its own, so these are 12 x 12.
    if all(local.xy < vec2<u32>(6u)) {
        let corner = vec2<i32>(group.xy * 8u + local.xy * 2u) - 1;
        for (var i = 0u; i < 4u; i++) {
            let at = corner + vec2<i32>(vec2<u32>(i & 1u, i >> 1u));
            if any(at < vec2<i32>(0)) || any(at >= vec2<i32>(size)) || textureLoad(depth, at, 0) == 0.0 { continue; }
            let bits = textureLoad(shadow_bits, at, 0).xy;
            atomicOr(&some_lit[0], bits.x);
            atomicOr(&some_lit[1], bits.y);
            atomicOr(&some_dark[0], ~bits.x);
            atomicOr(&some_dark[1], ~bits.y);
        }
    }
    let pixel = group.xy * 8u + local.xy;
    if all(pixel < size) && textureLoad(depth, pixel, 0) != 0.0 {
        let params = textureLoad(gb_params, pixel, 0);
        let shader = u32(params.a * 255.0 + 0.5) & 15u;
        // Without light, 3, there is nothing to do. `z` is the coat, and of a leaf, 5, how much light comes through.
        if shader != 3u { atomicOr(&found, FOUND_LIT | select(0u, FOUND_LAYERS, shader == 5u || params.z > 0.0)); }
    }
    let words = (inputs.lights + 31u) / 32u;
    if inputs.tile_lamps == 0u {
        if words != 0u { atomicOr(&found, FOUND_LAMPS); }
    } else if index < words && tile_lamps[tile * words + index] != 0u {
        atomicOr(&found, FOUND_LAMPS);
    }
    workgroupBarrier();
    if index != 0u { return; }
    let here = atomicLoad(&found);
    let edges = (atomicLoad(&some_lit[0]) & atomicLoad(&some_dark[0])) | (atomicLoad(&some_lit[1]) & atomicLoad(&some_dark[1]));
    var kind = KIND_SUN;
    if (here & FOUND_LIT) == 0u { kind = KIND_DARK; }
    else if (here & FOUND_LAYERS) != 0u { kind = KIND_LAYERS; }
    else if edges != 0u { kind = KIND_EDGES; }
    else if (here & FOUND_LAMPS) != 0u { kind = KIND_LAMPS; }
    tile_lamps[arrayLength(&tile_lamps) - tiles.x * tiles.y + tile] = kind;
}
