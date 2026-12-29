// software64.wgsl: S64, one 64-bit atomic a pixel on a buffer (plan section 5.5). From the top: epoch in 7 bits,
// depth in 30, triangle in 27. The largest word is the nearest surface of the newest epoch and says which
// triangle it is, so depth and triangle can't come from different surfaces.
@group(2) @binding(0) var<storage, read_write> sw_pixels: array<atomic<u64>>;

const COUNT_BRICK_TESTS = false;
fn plot(pixel: vec2<u32>, depth: u32, payload: u32) {
    let word = (u64((raster.epoch << 25u) | (depth >> 5u)) << 32u) | u64((depth << 27u) | payload);
    atomicMax(&sw_pixels[pixel.y * u32(view.viewport.x) + pixel.x], word);
}
