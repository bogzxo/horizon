// ground_once.wgsl: the ground under grass in one draw. Goes behind grass.wgsl with `PART` 2, for cards that can blend with two
// colours of one shader. The colour is mixed in, and what the ground is made of is either the one or the other, so that part is
// written as an image. Without it both need a draw of their own.
struct Both {
    @location(0) @blend_src(0) color: vec4<f32>,
    /// How much of what was there goes, for the colour and for how much of a metal it is.
    @location(0) @blend_src(1) goes: vec4<f32>,
}
@group(0) @binding(17) var params_out: texture_storage_2d<rgba8unorm, write>;
@fragment
fn fs_grass_ground_once(@builtin(position) at: vec4<f32>) -> Both {
    let it = fallen_at(at);
    // Its roughness is 1.
    let covers = it.params.x > 0.0;
    if covers { textureStore(params_out, vec2<u32>(at.xy), it.params); }
    return Both(vec4<f32>(it.color.rgb, 0.0), vec4<f32>(it.color.aaa, select(0.0, 1.0, covers)));
}
