// turns.wgsl of light: how pixels take turns with the light of the sun and the lamps, for `light_turns` in trial.rs. Goes after
// kept.wgsl, behind kind.wgsl and in front of bits_turns.wgsl and direct_turns.wgsl.
//
// Both of them go over 16 x 16 pixels at a time. A part of the pixels works in each frame, one after the other in a list, so
// that all invocations are busy. The others take over what the same place had in the frame before. Where nothing moves that is
// exactly what they would find, because each pixel always reads the same places of a shadow's edge. If those that work find
// something else than a frame ago, a shadow or a light has changed there, and then all pixels of the group work at once.

/// As `LightingInputs` in lighting.wgsl. `goes_on` says that the frame before was one of the same view.
struct TurnInputs { gi: u32, capture: u32, tile_lamps: u32, lights: u32, goes_on: u32, unused_0: u32, unused_1: u32, unused_2: u32 }

/// Pixels that work, from the start on, and those that go on, from the end on: their place in the group, and where they were.
var<workgroup> places_in_group: array<u32, 256>;
var<workgroup> places_before: array<u32, 256>;
var<workgroup> working: atomic<u32>;
var<workgroup> going_on: atomic<u32>;
/// Of those that work, how many knew their place before, and for how many of these it isn't as it was.
var<workgroup> known: atomic<u32>;
var<workgroup> changed: atomic<u32>;
/// `working` and `going_on`, and whether all have to work, for the control flow.
var<workgroup> counts: vec2<u32>;
var<workgroup> all_work: u32;
/// No place before.
const NOWHERE = 0xffffffffu;

fn put_working(place: vec2<u32>, was: u32) {
    let at = atomicAdd(&working, 1u);
    places_in_group[at] = place.x | (place.y << 8u);
    places_before[at] = was;
}
fn put_going_on(place: vec2<u32>, was: u32) -> u32 {
    let at = 255u - atomicAdd(&going_on, 1u);
    places_in_group[at] = place.x | (place.y << 8u);
    places_before[at] = was;
    return at;
}
fn place_of(at: u32) -> vec2<u32> { return vec2<u32>(places_in_group[at] & 255u, places_in_group[at] >> 8u); }

/// Where a pixel was in the frame before, or `NOWHERE`.
fn place_before(pixel: vec2<u32>, moved: vec2<f32>) -> u32 {
    let came = (vec2<f32>(pixel) + 0.5) * view.viewport.zw - moved;
    if any(came < vec2<f32>(0.0)) || any(came >= vec2<f32>(1.0)) { return NOWHERE; }
    let was = vec2<u32>(came * view.viewport.xy);
    return was.x | (was.y << 16u);
}
fn pixel_before(was: u32) -> vec2<u32> { return vec2<u32>(was & 0xffffu, was >> 16u); }

/// How old something kept is: 0 for a place that nobody knew, 1 for one that was known and has worked in this frame.
const AGE_NEW = 0u;
const AGE_KNOWN = 1u;
fn oldest() -> u32 { return select(8u, 15u, TRIAL_LIGHT_TURNS >= 8u); }
