// past_bits.wgsl: the bits of lamps that a place had in the frame before, for tiles of 8 x 8 pixels that take turns to ask for them,
// `shadow_turns` in trial.rs. Goes after tile_work.wgsl and kept.wgsl.
//
// One tile of four asks for all its lamps in a frame. In the others a lamp waits if every pixel of the tile lies on a surface that was
// there in the frame before and stands still, if the lamp has the same shadow as then, and if no bit is too old. So what
// moves and what comes out from behind something is as sharp as ever. What is older by some frames are places of the filter: the jitter
// of TAA has moved on by a part of a pixel.
//
// With 1 a lamp whose shadow has an edge in the tile doesn't wait, and nothing does where leaves are. With 2 they do while the picture
// stands still. Each pixel of an edge has its own place of the filter, and 4 x 4 of them together know how much light there is. What
// comes from a pixel with another place would count that one twice.
const TRIAL_SHADOW_TURNS = 0u;
/// `light_turns` in trial.rs: one tile of two goes on with the light that the frame before has found for the same places. 1 only where
/// all of the tile looks the same, so that half a pixel more or less makes no difference, 2 also everywhere while the picture stands still.
const TRIAL_LIGHT_TURNS = 0u;
const TAKES_TURNS = TRIAL_SHADOW_TURNS != 0u || TRIAL_LIGHT_TURNS != 0u;
/// In the second word of the bits: lighting.wgsl goes on with older light in this tile.
const TILE_IS_OLD = 0x20000000u;
/// How far colours and roughness may differ in a tile that looks the same everywhere, and from which roughness on what it mirrors of a
/// lamp doesn't move while the camera does.
const LOOKS_SAME = 2.5 / 255.0;
const DULL = 0.35;
@group(0) @binding(8) var motion: texture_2d<u32>;
/// What cs_sorted_bits has written in the frame before.
@group(0) @binding(9) var bits_before: texture_2d<u32>;
/// `packed` of kept.wgsl, with the frame in which the bits of the pixel were asked for.
@group(0) @binding(10) var surface_before: texture_2d<u32>;

/// Of how many tiles one has its turn, and the frames after which bits are too old, at most 15.
const TURN_PARTS = 4u;
const TURN_AGE = 8u;
/// How far off something may be, in pixels, and as a part of the way it went on the screen, and still count as standing. The way is
/// kept in 16 bits.
const STANDS = 0.1;
const STANDS_FAR = 0.002;

/// The pixel where a place was in the frame before, or one far outside if it came from off the screen.
fn pixel_before(pixel: vec2<u32>) -> vec2<u32> {
    let came = (vec2<f32>(pixel) + 0.5) * view.viewport.zw - unpack2x16float(textureLoad(motion, pixel, 0).x);
    if any(came < vec2<f32>(0.0)) || any(came >= vec2<f32>(1.0)) { return vec2<u32>(0xffffffffu); }
    return vec2<u32>(came * view.viewport.xy);
}
/// Whether a place hasn't moved in the world: it came the same way over the screen as the camera alone would have it.
fn stands_still(pixel: vec2<u32>, ndc: vec2<f32>, position: vec3<f32>) -> bool {
    let before = view.prev_view_proj * vec4<f32>(position + (view.camera_pos - view.prev_camera_pos), 1.0);
    if before.w <= 0.0 { return false; }
    let alone = ((ndc - view.jitter.xy) - (before.xy / before.w - view.jitter.zw)) * vec2<f32>(0.5, -0.5);
    let moved = unpack2x16float(textureLoad(motion, pixel, 0).x);
    return all(abs(moved - alone) * view.viewport.xy <= STANDS + STANDS_FAR * abs(alone) * view.viewport.xy);
}
