// blur.wgsl (glass): the next smaller level of the image behind the glass, for glass that isn't smooth.
@group(0) @binding(0) var larger: texture_2d<f32>;
@group(0) @binding(1) var smaller: texture_storage_2d<rgba16float, write>;
@group(0) @binding(2) var linear: sampler;

@compute @workgroup_size(8, 8)
fn cs_glass_blur(@builtin(global_invocation_id) id: vec3<u32>) {
    let size = textureDimensions(smaller);
    if any(id.xy >= size) { return; }
    let texel = 1.0 / vec2<f32>(size);
    let at = (vec2<f32>(id.xy) + 0.5) * texel;
    var sum = textureSampleLevel(larger, linear, at, 0.0) * 4.0;
    for (var i = 0u; i < 4u; i++) {
        let way = vec2<f32>(select(-0.5, 0.5, (i & 1u) != 0u), select(-0.5, 0.5, i > 1u));
        sum += textureSampleLevel(larger, linear, at + way * texel, 0.0);
    }
    textureStore(smaller, id.xy, sum / 8.0);
}
