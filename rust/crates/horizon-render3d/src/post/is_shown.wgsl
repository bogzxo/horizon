// is_shown.wgsl: where a surface is that no light falls on and whose colour goes to the screen as it is, as shade.wgsl marks it.
@group(0) @binding(3) var gb_params: texture_2d<f32>;
@group(0) @binding(4) var depth: texture_depth_2d;
/// The class of unlit surfaces, and 1 for the roughness of a coat that they don't have.
const SHOWN = 3u | (1u << 4u);
fn is_shown(pixel: vec2<u32>) -> bool {
    // What the sky covers has the marks of an earlier frame.
    return u32(textureLoad(gb_params, pixel, 0).a * 255.0 + 0.5) == SHOWN && textureLoad(depth, pixel, 0) > 0.0;
}
