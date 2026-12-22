# Adapter path pixel tests: what `tests/adapter_paths.rs` draws and what it checks

Question answered: which of the GPU gaps listed in `shaders.md` (gaps 1 to 4, and the particle half of 3) are now drawn on a real adapter through the public engine API, with what oracle, and which paths stay out of reach of a root-crate test.

Target: `cargo test -p horizon --all-features --test adapter_paths -- --ignored --nocapture --test-threads=1`, with `HORIZON_GPU_TEST=1`.

## Rules every case follows

* `#[ignore = "requires a WebGPU adapter"]`, the attribute the other GPU tests use.
* `support::gpu()` fails the case (it does not skip it) when `HORIZON_GPU_TEST` is not `1`, when no adapter can be opened, or when the adapter is a software rasteriser (`DeviceType::Cpu`; `HORIZON_GPU_ALLOW_SOFTWARE=1` allows one, for a machine that has no other). A case that cannot draw cannot pass.
* Each case draws through public API only (`horizon::graphics`, `horizon::pipeline2d`, `horizon::particles`, `horizon::presentation`), reads the pixels back, first asserts that something was drawn (`assert_drawn`, a count of pixels that differ from the blank), then compares against an oracle.
* Oracles are written out on the CPU from the shader source or a blend equation, or are invariants that a wrong shader would break. Tolerances are 1 to 3 byte values, and 0 where the result must be exact (untouched pixels).

## Cases (28)

| Case | Shader entry points reached | Oracle |
| --- | --- | --- |
| `canvas::fs_premult_quads_blend_premultiplied_and_fade_their_edges_as_a_whole` | `fs_premult` | `src + dst * (1 - a)` for a colour quad and a premultiplied texel; on a rounded rect red equals `255 - blue` at every pixel, so the edge fades as a whole and never brightens (a shader that scaled only alpha fails this) |
| `canvas::mesh_fs_draws_vertex_colours_texels_and_tints_with_straight_alpha` | `mesh_fs` | straight alpha over blue, texel times tint, per-vertex colour interpolated across a quad (red to blue, every column) |
| `canvas::mesh_fs_premult_multiplies_texels_by_tints_without_a_second_alpha` | `mesh_fs_premult` | colour and texel times tint give the same premultiplied result; a zero-alpha premultiplied tint only adds |
| `canvas::mesh_fs_multiply_matches_the_quad_multiply_pipeline` | `mesh_fs_multiply` (and `fs_multiply` as the control) | `dst * (1 - a + a * rgb)`, and the mesh and the quad agree |
| `canvas::mesh_fs_mask_discards_transparent_texels_from_the_stencil` | `mesh_fs_mask` | a textured mesh with a clear left texel masks a red fill to the right half only, every pixel |
| `canvas::fs_fade_premult_scales_the_whole_premultiplied_colour_by_the_ramp` | `fs_fade_premult` | white over blue, `(255 c, 255 c, 255)` for the ramp coverage `c` of each row, quad and image |
| `canvas::fs_fade_multiply_darkens_the_destination_by_the_ramp` | `fs_fade_multiply` | `dst * (1 - c * (1 - rgb))` for black and grey |
| `canvas::mesh_fs_fade_scales_straight_alpha_meshes_by_the_ramp` | `mesh_fs_fade` | `255 c` on black, vertex-coloured and textured-and-tinted meshes |
| `canvas::mesh_fs_fade_multiply_darkens_the_destination_by_the_ramp` | `mesh_fs_fade_multiply` | as the quad case |
| `effects::fxaa_leaves_flat_pictures_alone_and_softens_a_hard_edge_symmetrically` | `fxaa.wgsl` `vs_main`, `fs_main` (both branches of `across_y`) | flat picture byte for byte unchanged; vertical edge moves each side by `0.5 * smoothstep(1/3)^2` of a texel (8.6 of 255), far pixels exactly untouched, light conserved, and the horizontal edge is the transpose |
| `effects::tint_saturation_brightness_and_overlay_work_in_linear_light` | `tint_vignette.wgsl` | the shader's linear-light path written on the CPU, five parameter sets on two source colours; identity is byte exact |
| `effects::vignette_darkens_from_the_radius_out_and_follows_roundness_and_centre` | `tint_vignette.wgsl` | every pixel of a 32 x 32 picture against the smoothstep formula, mirror symmetry, 2:1 picture at roundness 0 and 1, moved centre |
| `particles::particles_draw_circles_at_their_instances_with_life_blended_colour` | `PARTICLE_RENDER_WGSL` `vs`, `fs` | circle mask (full inside 0.8, smooth rim, clear at the quad corner), colour `mix(end, start, life)`, alpha `life`, dead particles not drawn, no motion at time offset 0 |
| `particles::particle_blend_modes_follow_their_blend_equations` | all five particle pipelines | alpha, premultiplied, additive, multiply (premultiplied colour, so `dst * (1 - a + a rgb)`) and replace, over blue |
| `particles::particle_transform_scales_and_moves_the_instances` | `vs` matrix | an `Affine2` scale and translate moves every instance and shrinks its quad |
| `particles::pipeline_draws_registered_gpu_particle_sources_over_the_world` | `Pipeline2D` particle stage | a registered source is drawn over the world, and gone after unregistering |
| `pipeline::fade_pass_mixes_the_picture_toward_its_colour_by_opacity` | `FADE_WGSL` | `mix(base, colour, opacity)`, opacity 0 leaves the picture |
| `pipeline::grade_pass_applies_exposure_contrast_saturation_and_vignette` | `GRADE_WGSL` | all 1024 pixels against the shader formula |
| `pipeline::exposure_draw_pass_applies_exposure_knee_and_gamma` | `EXPOSURE_DRAW_WGSL` | exposure, gamma, highlight knee roll-off against the CPU copy of the draw shader |
| `pipeline::exposure_measure_pass_adapts_flat_pictures_toward_the_key` | `EXPOSURE_MEASURE_WGSL` (compute, 16 x 16 workgroup) | on a flat grey the measured average is the grey, so the picture lands on `clamp(key / grey, least, most) * grey` (the key, 89 of 255, in range, the bound out of range) |
| `pipeline::fade_transition_mixes_toward_its_colour_by_the_cover` | `TRANSITION_FADE_WGSL` | `mix(base, colour, cover)` at cover 0, 0.4, 1 |
| `pipeline::crossfade_transition_mixes_the_outgoing_picture_in_by_the_cover` | `COPY_WGSL`, `MIX_WGSL` | a quarter and three quarters of the grabbed old picture |
| `pipeline::blur_transition_smears_light_without_losing_it` | `BLUR_WGSL`, `MIX_WGSL` | light leaks past the edge, the middle softens, the corner stays dark, light is kept within 3 %, a lower cover leaks less |
| `pipeline::rot_transition_eats_the_picture_in_a_front_that_only_grows` | `ROT_WGSL` | no cover leaves the picture, covers 0 to 1 never recede, full cover is the rot colour everywhere, same seed same picture, another seed another one |
| `pipeline::pipeline_fxaa_softens_a_hard_edge_the_way_the_scaler_does` | `fxaa.wgsl` through `Pipeline2DConfig::{scaler_mode, fxaa}` | the same edge oracle through both config routes |
| `srgb::canvas_straight_colours_are_linearised_for_an_srgb_target` | `canvas.wgsl` `encode` (straight) on an `Rgba8UnormSrgb` view | opaque grey 0.5 is stored as 128 (not the brightened 188); half alpha blends in linear light to `encode(linear(0.5) * 0.5)` (about 92) |
| `srgb::canvas_premultiplied_colours_are_unpremultiplied_before_linearising` | `canvas.wgsl` `encode` (premult) | premultiplied grey 0.25 at alpha 0.5 stores the same 92; opaque 0.5 stores 128 |
| `srgb::particles_linearise_their_colours_for_an_srgb_target` | particle shader `linear_rgb` | a fresh opaque grey 0.5 particle is stored as 128 |

The fade ramp oracle is the C# `Canvas.WithVerticalFade` one: coverage at a row centre `y` in bounds of height `H` is `min(sat(y / top), sat((H - y) / bottom))`.

## Differences found while writing the oracles

None of these is a defect. They are the places where the first guess at an oracle was wrong and the shader is right.

* Particle multiply premultiplies the colour on purpose (`premult` is set for `Multiply` as well as `Premultiplied` in `render_batch`), so the result is the canvas multiply equation `dst * (1 - a + a * rgb)` and not `src * dst + dst * (1 - a)` with straight `rgb`.
* The particle transform scales the quad as well as the centre, so a half-scale transform halves the circle.

### The two corrected expected values, from the shader and the blend state

* `particle_blend_modes`, Multiply, half-dead particle over blue. The blend state in `render.rs`
  (`blend_state`) is `src_factor Dst`, `dst_factor OneMinusSrcAlpha`, so the result is
  `src.rgb * dst + dst * (1 - src.a)`. The fragment shader outputs `rgb * alpha` when `premult != 0`,
  and `render_batch` sets `premult` for `Multiply` (line 688, deliberately, together with
  `Premultiplied`). Half-dead is rgb (0.5, 0, 0.5), alpha 0.5, at the circle centre where the mask is
  1: shader output (0.25, 0, 0.25, 0.5); blue channel `0.25 * 1 + 1 * (1 - 0.5) = 0.75` = 191.25, red
  and green stay 0. The first oracle (255) took the unmultiplied rgb, which is not "weighted by source
  alpha" as `Canvas::blended(Multiply)` documents (`canvas.rs`, `dst * (1 - a + a * rgb)`, the same
  equation). Independent of the shader's own output: the canvas multiply case in `canvas.rs` of these
  tests uses the same equation and passes on the quad pipeline.
* `particle_transform`, the number of drawn pixels. Half-size 3 gives a quad 6 across, a filled core
  of radius 0.8 * 3 = 2.4 and a smoothstep rim to 3 (`mask = 1 - smoothstep(0.8, 1, d)`, `d` the
  distance over the half size). The transform scales by 0.5: core 1.2, rim edge 1.5. Each live
  particle sits on a pixel corner, so four pixel centres lie 0.71 away (inside the core, full cover)
  and the next ring 1.58 away (outside the rim). Four pixels times three live particles (the dead one
  draws nothing) is exactly 12. The first oracle (at least 20) was the unscaled core. The test now
  asserts exactly 12, plus the colours at specific pixels.

## sRGB branches: reachable after all

An earlier version of this file called the particle `srgb` branch and the canvas `encode` branch
unreachable. That was wrong. `Renderer2D::new(gpu, format)` and `ParticleRenderer2D::new(gpu, format)`
take any format, `Renderer2D::draw` and `render_batch` take a plain `wgpu::TextureView`, and `wgpu`
is re-exported, so a test can own an `Rgba8UnormSrgb` texture and read it back itself (`srgb.rs`).
Only `RenderTarget` and `GraphicsDevice::target` are fixed to `Rgba8Unorm`. The 2D consumer is the
window: `Pipeline2D` passes its `output_format` (the swapchain format, `Bgra8UnormSrgb` on many
adapters) to `Renderer2D::new` (`pipeline2d.rs` output renderer) and `ParticleRenderer2D::new`.
No renderer change is needed. The three cases above were written but not yet run when this was
written; see the run list below.

## Not reachable from a root-crate test

* `fs_mask`, `mesh_fs_mask` with a vertex colour of alpha 0 under `Alpha` blending: the canvas skips such triangles before the shader (`invisible_skippable`), so only a texel-alpha mask reaches the fragment discard. Covered by texel alpha.
* Glass blur and the CRT, bloom and Gaussian paths are covered by `effects_reference.rs` and were left alone.
* Downlevel (WebGL) behaviour of any of these: native only, `#![cfg(not(target_arch = "wasm32"))]`.

## Last hardware run, and the driver crash

Adapter: NVIDIA GeForce RTX 3060, Vulkan and Dx12, DiscreteGpu, driver 32.0.16.2114 (wgpu reports
"NVIDIA" "621.14"), vendor 0x10de device 0x2504, device features: core WebGPU only. Build: `dev`
profile, `debug = 0`, wgpu 31.0.1, `cargo test -p horizon --all-features --test adapter_paths`.
`HORIZON_GPU_TEST=1`, `--test-threads=1`.

Run in one process, 25 cases: 25 passed (Vulkan, 26.6 s; five more runs on Vulkan, five on Dx12,
ten with `--shuffle-seed 1..10`; no failure). Each of the 25 in its own process, on Vulkan and Dx12:
no failure.

The crash: `STATUS_ACCESS_VIOLATION` (0xc0000005), reproduced only with four test processes at the
same time on the same adapter (and once in the first single run, under other load), each making and dropping one device per case:

| Device per case (the default) | Result |
| --- | --- |
| Vulkan, 4 processes at once (3 and 4 full runs each) | 7 violations and 1 hang (killed at 150 s) out of 28 runs |
| Dx12, 4 processes at once, 3 full runs each | 1 violation out of 12 |
| One process at a time, quiet machine | 0 in 70 runs (40 Vulkan, 30 Dx12); 1 in the first run (14:32), when other agents were using the machine |

| `HORIZON_GPU_SHARE=1` (one device per process, never dropped) | Result |
| --- | --- |
| Vulkan, 4 processes at once, 4 full runs each | 0 violations out of 16 |

Windows' Application log names the faulting module: `nvoglv64.dll` (the Vulkan driver, offsets
0x260efd0 and 0x107fcb7), `nvwgf2umx.dll` (the D3D driver, 0x8048a6) and twice an unknown module
(jumps to 0x32 and 0x16b4fd00, a call through a freed pointer). Crashes happened after a readback
completed (teardown of the previous case's device), in the middle of device creation (`gpu #17:
requesting adapter and device` was the last line) and inside a case body; no uncaptured wgpu error
or panic preceded any of them. Every readback in these tests waits for its submission, so no work is
pending when a device is dropped.

Reading: a user-mode driver crash under repeated device creation and destruction while other
processes use the same GPU. The faulting modules are the NVIDIA drivers on both APIs, and the same
engine code runs without a crash in the shared-device runs, so there is no evidence of an engine
defect; a minimal engine case was not found. `HORIZON_GPU_SHARE=1` is the opt-in
mitigation for runs next to other GPU work, and `HORIZON_GPU_TRACE=1` prints numbered breadcrumbs
(`gpu #n` requests, readbacks, adapter, driver and features) for locating a crash. Neither changes
an assertion.

Logs and the Application log events are kept in
`C:\Users\bogdan\AppData\Local\HorizonNativePhase1-evidence\adapter-paths`.
