// software32.wgsl: S32, two dispatches over the same clusters with 32-bit atomics (plan section 5.5). Phase 0
// settles the depth of each pixel, and phase 1 writes the triangle where its depth is the one that won. The
// phase is a uniform and not an override: one compiled shader gives the same depth bits in both.
//
// A depth word has 2 bits of epoch over 30 of depth, a triangle word 5 bits of epoch over 27. Every pass has an
// epoch of its own. Within one, a triangle left from pass 1 would beat a nearer one with a smaller number.
@group(2) @binding(0) var<storage, read_write> sw_pixels: array<atomic<u32>>;   // a pixel's depth, then its triangle

const COUNT_BRICK_TESTS = false;
fn plot(pixel: vec2<u32>, depth: u32, payload: u32) {
    let at = (pixel.y * u32(view.viewport.x) + pixel.x) * 2u;
    let word = (raster.epoch << 30u) | depth;
    if raster.phase == 0u { atomicMax(&sw_pixels[at], word); return; }
    if atomicLoad(&sw_pixels[at]) == word { atomicMax(&sw_pixels[at + 1u], (raster.epoch << 27u) | payload); }
}
