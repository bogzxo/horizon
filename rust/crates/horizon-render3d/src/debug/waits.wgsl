// waits.wgsl: a map of what goes on with older answers, drawn over the finished picture, `show_turns` in trial.rs. Goes after common.wgsl.
//
// Everything becomes grey, and what waits is green on top. The green is 0.45 more than the red for all of it and in between for a part
// of a tile's lamps, so a program can count it from the picture too.
@group(0) @binding(0) var<uniform> view: GpuView;
@group(0) @binding(1) var picture: texture_2d<f32>;
/// Behind its head of 32 words it has one for each tile of 8 x 8 pixels, see light/tile_work.wgsl.
@group(0) @binding(2) var<storage, read> tile_work: array<u32>;
/// `packed` of kept.wgsl, with the frame in which the ray of a pixel was followed. One that has none to follow says this frame.
@group(0) @binding(3) var followed: texture_2d<u32>;

const TRIAL_SHOW_TURNS = 0u;
const WORK_HEAD = 32u;

@vertex
fn vs_waits(@builtin(vertex_index) i: u32) -> @builtin(position) vec4<f32> {
    return vec4<f32>(vec2<f32>(vec2<u32>(i & 1u, i >> 1u)) * 4.0 - 1.0, 0.0, 1.0);
}

/// Of 2 x 2 pixels some follow their ray in each frame, wherever they are, so all of them count as waiting if one does.
fn ray_waits(pixel: vec2<u32>) -> bool {
    for (var i = 0u; i < 4u; i++) {
        let at = (pixel & vec2<u32>(0xfffffffeu)) + vec2<u32>(i & 1u, i >> 1u);
        if any(vec2<f32>(at) >= view.viewport.xy) { continue; }
        let word = textureLoad(followed, at, 0).x;
        if word != 0u && (word >> 28u) != (view.frame & 15u) { return true; }
    }
    return false;
}

@fragment
fn fs_waits(@builtin(position) position: vec4<f32>) -> @location(0) vec4<f32> {
    let pixel = vec2<u32>(position.xy);
    var part = 0.0;
    if TRIAL_SHOW_TURNS == 3u {
        part = select(0.0, 1.0, ray_waits(pixel));
    } else {
        let across = (u32(view.viewport.x) + 7u) / 8u;
        let word = tile_work[WORK_HEAD + (pixel.y >> 3u) * across + (pixel.x >> 3u)];
        let lamps = (word >> 8u) & 255u;
        part = f32(word & 255u) / f32(max(lamps, 1u));
        if TRIAL_SHOW_TURNS == 2u { part = f32((word >> 16u) & 1u); }
    }
    let grey = dot(textureLoad(picture, pixel, 0).rgb, vec3<f32>(0.2126, 0.7152, 0.0722)) * 0.55;
    return vec4<f32>(grey, grey + 0.45 * part, grey, 1.0);
}
