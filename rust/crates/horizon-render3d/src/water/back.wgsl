// back.wgsl (water): brings the pixels with water back into the picture. They are found from the whole picture without water, so
// they can't be written into it before all of them are there. Goes after the glass's tiles.wgsl and on_tiles.wgsl.
@group(0) @binding(0) var water_depth: texture_depth_2d;
@group(0) @binding(1) var with_water: texture_2d<f32>;
@group(0) @binding(2) var lit_image: texture_storage_2d<rgba16float, write>;
@group(0) @binding(3) var depth: texture_depth_2d;

/// The first words of `Waters`: where the eye may be below the surface every pixel is part of it.
struct WatersHead { count: u32, below: u32, over: f32, pad: u32 }
@group(0) @binding(27) var<uniform> waters: WatersHead;

@compute @workgroup_size(8, 8)
fn cs_water_back(@builtin(workgroup_id) group: vec3<u32>, @builtin(local_invocation_id) local: vec3<u32>) {
    let pixel = pixel_of(group, local);
    if any(pixel >= textureDimensions(depth)) { return; }
    if waters.below == 0u && textureLoad(water_depth, pixel, 0) <= textureLoad(depth, pixel, 0) { return; }
    textureStore(lit_image, pixel, textureLoad(with_water, pixel, 0));
}
