// back.wgsl (glass): brings the pixels with glass back into the picture. They are found from the whole picture without glass, so they
// can't be written into it before all of them are there. Goes after tiles.wgsl and on_tiles.wgsl.
@group(0) @binding(0) var glass_depth: texture_depth_2d;
@group(0) @binding(1) var with_glass: texture_2d<f32>;
@group(0) @binding(2) var lit_image: texture_storage_2d<rgba16float, write>;

@compute @workgroup_size(8, 8)
fn cs_glass_back(@builtin(workgroup_id) group: vec3<u32>, @builtin(local_invocation_id) local: vec3<u32>) {
    let pixel = pixel_of(group, local);
    if any(pixel >= textureDimensions(glass_depth)) || textureLoad(glass_depth, pixel, 0) == 0.0 { return; }
    textureStore(lit_image, pixel, textureLoad(with_glass, pixel, 0));
}
