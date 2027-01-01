// lens.wgsl: what depth of field and motion blur share. Goes after common.wgsl and state.wgsl, in front of focus.wgsl or
// blur.wgsl.
struct LensInputs {                   // 48 bytes, uniform
    /// Pixels of the whole picture. The blur of what is infinitely far away, as a radius, and the largest there is.
    spread: f32, widest: f32,
    /// Metres.
    focus: f32,
    /// The sides of the opening, 0 for a round one.
    blades: f32,
    /// The part of a frame for which the shutter is open, and the longest way in pixels that is drawn.
    shutter: f32, longest: f32,
    /// How many tiles away what lies in one can reach.
    reach: u32,
    frame: u32,
    /// Where the depth of a picture without perspective ends, or 0 for one with it.
    far: f32,
    pad_a: f32, pixel_size: vec2<f32>,
}
@group(0) @binding(0) var<uniform> view: GpuView;
@group(0) @binding(1) var<uniform> lens: LensInputs;
@group(0) @binding(2) var picture: texture_2d<f32>;
@group(0) @binding(3) var depth: texture_depth_2d;
@group(0) @binding(4) var linear: sampler;

fn source_pixel(pixel: vec2<u32>) -> vec2<u32> {
    return vec2<u32>((vec2<f32>(pixel) + 0.5) * view.viewport.xy * lens.pixel_size);
}

/// Metres to what a pixel shows, and very many for the sky.
fn metres_at(pixel: vec2<u32>) -> f32 {
    let deep = textureLoad(depth, source_pixel(pixel), 0);
    if lens.far > 0.0 { return (1.0 - deep) * lens.far; }
    return view.near / max(deep, 1.0e-9);
}
