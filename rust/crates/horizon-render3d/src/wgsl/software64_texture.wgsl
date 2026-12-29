// software64_texture.wgsl: S64T, the words of software64.wgsl on an R64Uint texture, for adapters with 64-bit
// atomics on images and not on buffers (plan section 5.5).
@group(2) @binding(0) var sw_image: texture_storage_2d<r64uint, atomic>;

const COUNT_BRICK_TESTS = false;
fn plot(pixel: vec2<u32>, depth: u32, payload: u32) {
    let word = (u64((raster.epoch << 25u) | (depth >> 5u)) << 32u) | u64((depth << 27u) | payload);
    textureAtomicMax(sw_image, pixel, word);
}

/// Before the epochs start again at 1. Clearing such a texture by command takes an optional feature.
@compute @workgroup_size(8, 8)
fn cs_forget(@builtin(global_invocation_id) id: vec3<u32>) {
    if any(id.xy >= textureDimensions(sw_image)) { return; }
    textureStore(sw_image, id.xy, vec4<u64>(0lu, 0lu, 0lu, 0lu));
}
