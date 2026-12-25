// turns.wgsl: what the passes know with which the tiles take turns to ask for the shadows of lamps, `shadow_turns` in trial.rs.
struct Turns {
    /// 1 for a frame that follows the one before it, so that its bits can be used.
    goes_on: u32,
    /// How many lamps there are.
    lamps: u32,
    /// 1 when the bits of drawn pages are those of this frame, and 0 when no page was drawn since the frame before.
    pages_new: u32,
    /// 1 when plants sway in the wind. Their shadows move without a page that is drawn.
    plants: u32,
    /// A bit for each lamp that isn't what it was in the frame before, as the processor knows it.
    marked: array<vec4<u32>, 8>,
    /// 0 and 1 in turns.
    now: u32,
    /// 1 when the light of the frame before can be used too: the sun, the sky and all materials are as they were.
    light_goes_on: u32,
    pad0: u32, pad1: u32,
    /// A bit for each lamp that differs in anything, in its colour too.
    relit: array<vec4<u32>, 8>,
}
fn is_marked(lamp: u32) -> bool { return ((turns.marked[lamp >> 7u][(lamp >> 5u) & 3u] >> (lamp & 31u)) & 1u) != 0u; }
