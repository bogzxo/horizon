// merge.wgsl: one triangle over the whole view that brings the pixels of the compute rasteriser into the
// visibility buffer, with the depth test on (plan section 5.5). `pixel_at` comes from merge.rs, one for each
// way the pixels are kept.
struct MergeParams { bin: u32, second_pass: u32, phase: u32, epoch: u32 }
@group(0) @binding(0) var<uniform> view: GpuView;
@group(0) @binding(1) var<uniform> raster: MergeParams;
@group(0) @binding(2) var<storage, read> counters: array<u32, 64>;

struct Pixel { depth: u32, payload: u32, epoch: u32 }
struct MergeOut { @location(0) visibility: vec2<u32>, @builtin(frag_depth) depth: f32 }

@vertex
fn vs_fullscreen(@builtin(vertex_index) i: u32) -> @builtin(position) vec4<f32> {
    // Nothing was drawn in this pass: three equal corners, and no pixel is looked at.
    let latched = counters[C_RASTER_P1 + BIN_SOFTWARE];
    let first = select(0u, latched, raster.second_pass == 1u && counters[C_BRICK_SPLIT] == 0u);
    let end = select(latched, counters[C_RASTER + BIN_SOFTWARE], raster.second_pass == 1u);
    if first >= end { return vec4<f32>(2.0, 2.0, 0.0, 1.0); }
    return vec4<f32>(f32((i << 1u) & 2u) * 2.0 - 1.0, f32(i & 2u) * 2.0 - 1.0, 0.0, 1.0);
}

@fragment
fn fs_merge(@builtin(position) at: vec4<f32>) -> MergeOut {
    let pixel = pixel_at(vec2<u32>(at.xy));
    if pixel.epoch != raster.epoch { discard; }
    return MergeOut(vec2<u32>(pixel.payload >> 7u, pixel.payload & 127u), bitcast<f32>(pixel.depth));
}
