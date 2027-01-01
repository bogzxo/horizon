@group(0) @binding(0) var scene: texture_2d<f32>;
@group(0) @binding(1) var hud: texture_2d<f32>;

@vertex
fn screen(@builtin(vertex_index) i: u32) -> @builtin(position) vec4f {
    return vec4f(f32(i & 1u) * 4.0 - 1.0, f32(i >> 1u) * 4.0 - 1.0, 0.0, 1.0);
}

@fragment
fn compose(@builtin(position) at: vec4f) -> @location(0) vec4f {
    let p = vec2u(at.xy);
    let overlay = textureLoad(hud, p, 0);
    return overlay + (1.0 - overlay.a) * textureLoad(scene, p, 0);
}
