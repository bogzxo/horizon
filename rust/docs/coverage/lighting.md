# 2D lighting: pixel-art light cells, C# to Rust coverage ledger

Scope: the non-ray 2D lighting of `Horizon/Rendering/2D/{DeferredRenderer2D.cs, Lighting/{LightCells,LightTiles,AmbientOcclusion2D,Light2D}.cs}` and `Horizon/shaders/{lighting/{light_cells,direct,light_tiles}.slang, renderer2d/deferred.slang}`, against `horizon/rust/crates/horizon-lighting` (`src/lib.rs`, `src/cells.rs`, `src/material.rs`, `src/tone.rs`, `tests/light_cells_reference.rs`, `tests/light_reach_reference.rs`, `tests/material_reference.rs`). Excluded: the path traced lighting (`PathTracedLighting2D`, `gi_*.slang`), the sprite shadow field build (`SpriteShadows`), everything 3D, ray queries.

Updated 2026-12-20 (interrupted verification takeover). Scoped CPU native tests and wasm test-source checks were run (real outcomes below). The 14 ignored offscreen lighting GPU tests were also run on real Vulkan/RTX hardware with `HORIZON_GPU_TEST=1`, `WGPU_BACKEND=vulkan`, `--test-threads=1`, serialized by Windows mutex `Local\HorizonPhase1LiveDesktop` (bounded acquire; abandoned treated as acquired; released in finally). No OS input/user window. No broad rebuild/matrix/timing/app launch.

## Check evidence

Run from `horizon/rust` (scoped to `horizon-lighting`) with per-call env: `$env:Path="$env:USERPROFILE\.cargo\bin;$env:Path"; $env:CARGO_TARGET_DIR='C:\Users\bogdan\AppData\Local\HorizonNativePhase1'; $env:CARGO_INCREMENTAL='0'; $env:CARGO_BUILD_JOBS='3';` and `cargo --locked`. Logs on `C:\Users\bogdan\AppData\Local\Temp\horizon-lighting-*.log`.

| Check | Result |
| --- | --- |
| `cargo check -p horizon-lighting --tests --target wasm32-unknown-unknown --locked` (wasm test-source) | PASS (`horizon-lighting-wasm-check.log`, `Finished dev profile`) |
| `cargo check -p horizon-lighting --tests --locked` (native) | PASS (`horizon-lighting-native-check.log`, `Finished dev profile`) |
| `cargo test -p horizon-lighting --locked` (CPU native, default/no GPU) | PASS. `48 passed; 0 failed; 14 ignored`. Breakdown: `src/lib.rs` unit tests 15 passed; `light_cells_reference.rs` 13 passed + 7 ignored; `light_reach_reference.rs` 7 passed; `material_reference.rs` 13 passed + 7 ignored; doc-tests 0. (`horizon-lighting-cpu-test.log`) |
| Scoped offscreen ignored GPU lighting tests (`HORIZON_GPU_TEST=1`, `WGPU_BACKEND=vulkan`, `--test-threads=1`, mutex `Local\HorizonPhase1LiveDesktop`) | PASS. `14 passed; 0 failed; 0 ignored` (GPU-only filtered runs): `light_cells_reference.rs` 7 passed; `material_reference.rs` 7 passed; `light_reach_reference.rs` 0 ignored GPU tests. (`horizon-lighting-gpu-test.log`, finished 6.39s + 3.62s) |

## What the C# does and what Rust did

C# with `LightingPixelSize > 0` (`ShouldBuildLightCells`: a pixel size, cells not switched off, and a light or ambient occlusion to work out):

1. `LightCells.Build` makes a grid pinned to the world over the camera's bounds, a cell either side of it (`origin = (floor(min / size) - 1) * size`, `ceil(extent / size) + 3` cells), two `Rgba16F` textures that only ever grow.
2. A compute pass (`light_cells.slang`) lights the middle of every cell: the direct light of the tile's lights into `rgb` of the first texture, the glow (and highlights) into `rgb` of the second, the two ambient occlusions (with and without sprites, `ambientOcclusionPair`) into their alphas.
3. `deferred.slang` snaps its position to the cell middle, `Load`s the cell, picks the occlusion by what the receiving pixel is (`material.g <= 0.5` a floor, above that a sprite that blocks light), takes `light *= lerp(1, occlusion, aoDirect)` and `ambient * occlusion`.

Rust before this pass: `lighting_pixel_size` only snapped the world position in the per-fragment shader, every screen pixel of a cell still marched the same shadows. No grid, no cells, no pair, one signed distance field for walls and sprites together, an AO that was a ray over a combined field (`ambient_occlusion_at`) with the two C# ambient occlusions not told apart.

## Design

- **Trigger.** `Lighting2D::lighting_pixel_size > 0` and `should_build_light_cells(pixel, cells_off, lights, ao_enabled)` (C# truth table, tested). `Lighting2D` and every `RendererLight2D::render*` signature are unchanged. `pixel_size == 0` is the per-fragment path as it was, with the legacy AO and the 8 unit occlusion field.
- **Cell pass.** A render pass with two colour attachments (`Rgba16Float`, filterable, renderable and blendable in core WebGPU), not a compute pass. Same results, and it runs wherever the engine does, WebGL2 included. The vertex stage is the existing fullscreen triangle, the fragment stage `fs_cells` of the one WGSL shader. A viewport and a scissor cut it to the cells of the frame.
- **Lit pass.** `fs_main` snaps to the cell middle as it always did, and with `cells1.y` set reads `textureLoad(cells_*_tex)`. Direct light was stored without occlusion (as C#), the lit pass takes `lerp(1, occlusion, direct_strength)` of it. Emissive fill sources stay per fragment (they march nothing).
- **Receiver.** C# reads the G-buffer green (`deferred.slang`: `green <= 0.5` a floor, above that a sprite that blocks light). With a material texture Rust does the same (`material.g > 0.5`). Without one (`render_with_surface`, or `render_with_material(.., None)`) the earlier rule stays: a pixel is a sprite when the occlusion field says a sprite occluder covers its position.
- **Material texture and highlights.** See the next section.
- **Ambient occlusion pair.** A port of `ambientOcclusionPair` (`ao_pair` in the shader, `Lighting2D::ambient_occlusion_pair_reference` on the CPU): walls and sprites are separate fields, a point inside a wall is its face (exit along the slope, a second try, ridges left open, half the directions, share by depth), the angular step by double angle iteration, four marches of `max(distance, 0.5 texel)`, the pair derived from shared work. Clamps are `AmbientOcclusion2D::clamped` (C# `ClampAoParams`) as before. The distance fields are an `Rg16Float` texture (`OcclusionField2D::wall_sdf`, `sprite_sdf` from `rebuild_with_split`) built only for frames with a lighting pixel size and AO on. The field the shadows march (`sdf`) is untouched.
- **Pixel sized occlusion field.** With a lighting pixel size the field's cell is `pixel_size.clamp(1, 8)` (it is 8 without), so walls and sprites are told apart to the pixel as the C# sprite field is.
- **Fallback.** A frame whose grid is too large (more than `max_cells_per_axis` or the device's texture limit across or up, or more than `max_cells` in all), or that has cells switched off, is lit per fragment at the same pixel size, with the same reference AO (so a fallback does not change the look, which is what the contract test checks). `light_cells_status()` says which.
- **Lifetime.** The cell textures grow at once, shrink only after 120 frames that needed under a quarter of their area, and go after 120 frames of building no cells. A different size or a `release_light_cells()` makes them again on the next frame. The whole renderer belongs to the device it was made with, so a device loss is the host dropping and remaking it.

## Material texture, highlights and receiver

`RendererLight2D::render_with_material(device, queue, scene_view, output_view, lighting, viewport, pixel_width, pixel_height, use_tiles, surface, geometry, material: Option<&wgpu::TextureView>)`: the arguments of `render_with_surface` in their order and a final material view. `render_with_surface` calls it with `None` and every earlier method and the `Lighting2D` literal are unchanged.

Contract with the engine (checked against C# `gbuffer.slang` `writeFlat`, `sprites.slang` and `deferred.slang`, no conflict found):

| Channel | Meaning |
| --- | --- |
| R | Specular red, the shine of the pixel (C# `material.r`). |
| G | Receiver. Above 0.5 a sprite that blocks light. A caster writes `max(coverage, 0.4)`, anything else 0.4. Cleared to 0.4. |
| B | Reserved, not read. |
| A | Coverage, not read here. |

Linear `Rgba8Unorm` (`MATERIAL_FORMAT`), cleared to `MATERIAL_CLEAR` = (0, 0.4, 0, 1). It must be the size of the G-buffer, because the lit pass reads it with `textureLoad` at the pixel. Baked openness stays on the existing `surface` texture, not on the material.

- **Highlight.** The `directLight` formula: `shine = material.r * intensity`, `direction = normalize(toLight, light height)`, `halfway = normalize(direction + (0, 0, 1))`, `highlight = light colour * reach * shine * pow(max(dot(normal, halfway), 0), shininess)`. It joins the glow, so it is added after the albedo is multiplied and is not scaled by the ambient occlusion, as C# `extra = highlights + glow`. In the cell path it is stored in the second cell texture with the glow (material read at the cell middle, as `light_cells.slang`). In the per fragment and fallback path it is worked out per pixel.
- **Settings.** `RendererLight2D::set_specular(SpecularOptions { shininess, intensity })` and `specular_options()`. Defaults 24 and 1 (C# `Shininess`, `SpecularIntensity`). The shader gets `max(shininess, 1)` and `max(intensity, 0)` (`SpecularOptions::clamped`). They are on the renderer and not on `Lighting2D` because `Lighting2D` is built by struct literal in callers, so a new field would break them.
- **No material.** `material_flags.z = 0`: no highlight, and the receiver rule above. A clear material (0, 0.4, 0, 1) gives the same picture as none when no sprite occluder is in the scene.
- **Reach.** The highlight and the surface light both use the C# `lightReach` of `direct.slang` (see Light reach below).

## Light reach (2026-12-20)

Readiness review item: the Rust falloff was linear in the distance, `(1 - d / r)` to the power of the light's attenuation, 0.64 at a fifth of the radius where C# gives 0.9216. Now CPU and WGSL follow C# `direct.slang` `lightReach` and `directLight`:

- Point and spot: `toLight = position - point`, nothing at `d² >= r²`, else `falloff = (1 - d²/r²)^attenuation`. `Light2D.attenuation` keeps its field and portable API. **2.0, the default, is the C# curve.** Any other value is a deliberate Rust extension (1 is a gentler shoulder, 3 a tighter one), not a C# number.
- Spot: `falloff *= smoothstep(cosOuter, cosInner, dot(-toLight, direction) / d)`, nothing at 0. The cosines follow `DeferredRenderer2D.TryCollect`: `outer = clamp(aperture, 0, tau) / 2`, `inner = outer * (1 - clamp(softness, 0.01, 1))`.
- Directional: `falloff = 1`, `toLight = -direction * reach`.
- `reach = intensity * falloff * visibility`. The surface gets `color * reach * facing * directAO`, with `facing = clamp(dot(normal, direction) / max(direction.z, 0.05), 0, 2)` for a pixel whose normal has `dot(xy, xy) > 0.0025` and 1 otherwise, `direction = normalize(toLight, height)`. The old Rust `height / length` darkening of every pixel that was not flat is gone: C# does not do it.
- Glow is `color * reach * falloff * glow * glowScale`; the highlight is as before with the new reach.
- API: `Lighting2D::light_reach` and `LightReach`, `Lighting2D::sample_lit_and_glow_on(point, normal)`, `surface_facing`, `smoothstep`. `eval_light` in WGSL is the same arithmetic.

Still different from C#: the flicker amplitudes (Rust 0.28 intensity and 0.10 radius, with a deterministic phase, C# 0.5 and 0.1 with a hash phase), the shadow march and the sprite shadow model, and the Rust-only emissive source model.

Independent checks: `tests/light_reach_reference.rs` (CPU, fixed numbers worked out by hand from the C# formulas: 0.9216, 0.5625, 0.19140625, the attenuation 1 and 3 extension, spot smoothstep values, directional, facing, glow). The GPU oracles in `light_cells_reference.rs` and `material_reference.rs` no longer call the crate's `roll_off`: `tone_rgb` is a separate transliteration of C# `rollOff`, `the_roll_off_is_the_c_sharp_one_in_fixed_numbers` pins it to fixed values (0.8 to 204, 1.0 to 236, 0.9 to 224, 2.0 to 255, (1, 0.5, 0.25) to (236, 118, 59)), and the bright test expects (255, 127, 64) by hand. AO for 4, 8, 16 and 32 samples is pinned to the C# 0.692448, 0.8344898, 0.83128744 and 0.7973061 within 2e-4 in `reference_ao_matches_the_c_sharp_values_for_4_8_16_and_32_samples`.

## Mapping

| C# | Rust | State |
| --- | --- | --- |
| `LightCells.Build`, grid origin and count | `cells.rs` `LightCellGrid::for_view` | implemented, arithmetic tested |
| `LightCells.Fit` (grow only) | `cells.rs` `fit_capacity`, `CellTextures` | implemented, with the shrink rules above |
| `LightCells.ClampAoParams` | `AmbientOcclusion2D::clamped` | already there, tested (pre-existing unit test and the integration test) |
| `DeferredRenderer2D.ShouldBuildLightCells` | `should_build_light_cells` | implemented, C# truth table tested |
| `light_cells.slang` | `fs_cells` in `SHADER`, `RendererLight2D::cells_pipeline` | implemented, naga validated, not run |
| `deferred.slang` cell read, `uAoDirect`, receiver choice | `fs_main` cell branch | implemented, not run |
| `direct.slang` `ambientOcclusionPair` | `ao_pair`, `ambient_occlusion_pair_reference` | implemented twice (GPU, CPU), CPU invariants tested |
| `direct.slang` `directLight` / `shadow` | existing `eval_light`, `shadow_visibility` | the Rust march differs from C# in detail and was not rewritten here |
| `AmbientOcclusion2D.BakedStrength` | `Lighting2D::baked_strength` | pre-existing |
| `LightTiles` | `LightTiles` (CPU), used by the cell pass for the tile of the cell | pre-existing |
| `directLight` highlights, `uSpecularIntensity`, `Shininess` | `highlight` in `SHADER`, `material::highlight` (`specular_highlight`), `Lighting2D::highlights_reference`, `SpecularOptions` | implemented twice (GPU, CPU), CPU tested, GPU not run |
| `light_cells.slang` shine at the cell middle | `fs_cells` reads `material_tex` | implemented, naga validated, not run |
| `deferred.slang` `material.g > 0.5` receiver | `fs_main` `material_green`, `Lighting2D::ambient_occlusion_for_receiver`, `is_sprite_receiver` | implemented, CPU tested, GPU not run |
| `sprites.slang` / `writeFlat` material green | `sprite_green`, `OPEN_GREEN`, `MATERIAL_CLEAR` | constants and rule only. The engine writes the texture |

## Intentional differences

- Render pass instead of compute (portability).
- Shininess and intensity are renderer settings (`set_specular`), not part of `Lighting2D`, see above. The highlight needs a material texture. Without one there is none.
- Without a material the receiver flag still comes from the occlusion field, so a sprite that blocks light but has no occluder is not a sprite for the AO. With one it is the material green, as C#.
- The cell pass reads the material with the filtered sampler at the cell middle (C# samples at the cell middle too, but a bilinear blend of two shine values across a boundary is not what a point load gives). The lit pass uses `textureLoad` at the pixel.
- The Rust G-buffer keeps baked openness on `surface` and emission in `surface.b`, so material B is unused (C# keeps emission there).
- Surfaces (normals) are sampled with the filtered sampler at the cell middle, not loaded at a screen pixel. Art drawn at several times its size should not differ, a normal map with one texel per cell shifted by half a texel will.
- The AO of the cell path is the C# one, the AO of the path without a lighting pixel size stays the earlier one (it is not changed by this pass). A scene that turns the pixel size on changes its AO to the reference.
- An `Occluder2D` with `opacity >= 0.999` is a wall whatever it was called, `< 0.999` is a sprite (the field's existing flag).
- Baked occlusion (`material.b`) and the geometry occlusion texture are still read per fragment, as before.

## Limits

| Limit | Value |
| --- | --- |
| Cells across or up | `min(4096, max_texture_dimension_2d)` |
| Cells in all | 2048 x 2048 (16 bytes a cell, two textures) |
| Lights | 64, as before, 32 emissive sources |
| Occlusion field | 512 texels across at most, as before |
| AO samples | 1 to 32 (C# `ClampAoParams`) |

## Host needs

1. Cells need nothing of the root. Set `Lighting2D::lighting_pixel_size` (the engine's `LightingPixelSize`) and cells follow. Highlights and the material receiver do: **the engine must create the `Rgba8Unorm` material attachment (cleared to (0, 0.4, 0, 1), the size of the G-buffer), have sprites write R shine and G `max(coverage, 0.4)`, and call `render_with_material` with its view.** Until then everything behaves as before. This goes through the parent, nothing outside `horizon-lighting` was touched.
2. Optional: `RendererLight2D::set_light_cells(LightCellsOptions)` (C# `cellsOff`, the limits), `light_cells_status()` for a diagnostics line, `release_light_cells()` on minimize.
3. Pass the G-buffer `surface` view to `render_with_surface` when there is one, so normals reach the cells.
4. A camera that is not axis aligned is not supported by the grid (as in C#, the camera is orthographic).

## Regression sources

`tests/light_cells_reference.rs` (CPU tests passed; 7 adapter tests passed on Vulkan/RTX in this takeover), arithmetic: `cells_are_built_for_pixel_art_lights_or_ao`, `ao_parameters_clamp_like_light_cells_cs`, `grid_follows_light_cells_build`, `reference_ao_*` (open, wall, sprite, face, corner, per-quality fixed C#-derived sample targets for 4/8/16/32), `field_split_*`. `src/cells.rs`: grid, capacity, limits and half float packing. Adapter: `pixel_size_zero_is_the_per_fragment_path_the_cpu_reference_describes`, `light_cells_light_the_same_as_the_per_fragment_quantised_path`, `every_pixel_of_a_cell_is_lit_alike_and_the_grid_stays_on_the_world`, `cells_survive_resizing_and_are_rebuilt_to_the_same_picture`, `ao_is_what_the_c_sharp_pair_says_for_walls_sprites_and_their_receivers`, `cells_fall_back_to_the_same_look_when_the_grid_is_too_big_and_say_so`, `normals_of_the_surface_are_read_at_the_cell`. Run `cargo test -p horizon-lighting --test light_cells_reference` and add `-- --ignored --test-threads=1` for the adapter ones (with `HORIZON_GPU_TEST=1`, backend selection, and mutex as needed). Some tolerances (3 of 255 for half float storage) are estimates.

`tests/material_reference.rs` (CPU tests passed; 7 adapter tests passed on Vulkan/RTX in this takeover). CPU: `the_material_is_linear_rgba8_cleared_to_not_shiny_and_open`, `the_format_constant_is_rgba8_unorm`, `a_caster_writes_its_coverage_but_never_less_than_open`, `specular_options_clamp_like_the_deferred_renderer_and_default_to_it`, `a_light_straight_over_a_flat_pixel_gives_its_colour_times_reach_and_shine`, `a_pixel_that_is_not_shiny_has_none_and_a_pixel_out_of_reach_has_none`, `the_highlight_is_where_the_surface_faces_halfway_to_the_light`, `a_higher_shininess_is_a_tighter_spot`, `the_highlight_is_not_taken_by_the_ambient_occlusion_or_the_surface`, `a_wall_between_the_pixel_and_the_light_takes_the_highlight_like_the_light`, `the_free_function_is_the_one_the_scene_uses`, `the_material_green_decides_the_receiver_and_without_one_the_occluders_do`, `a_floor_is_hemmed_in_by_sprites_and_a_sprite_receiver_is_not`. `src/material.rs` has unit tests for the threshold, the caster rule, the peak and the no shine case. Adapter (`#[ignore = "requires a WebGPU adapter"]`): `no_material_renders_as_render_with_surface_did`, `a_material_that_is_not_shiny_changes_nothing`, `shiny_pixels_get_the_highlights_the_cpu_reference_says`, `light_cells_and_per_fragment_agree_on_highlights`, `shininess_option_tightens_the_highlight_on_screen`, `the_receiver_comes_from_the_material_green`, `dark_colours_are_not_compressed_and_bright_ones_keep_their_hue`. Command: `cargo test -p horizon-lighting --test material_reference -- --ignored --test-threads=1` (with `HORIZON_GPU_TEST=1`, backend selection, mutex). The adapter tests build their material as a flat colour target, so they cover a uniform material only, not a per pixel mix of floor and sprite. Expected values use independent hand-derived formulas (including `tone_rgb` for roll-off), not `roll_off()` self-calls.

## Not done, deferred

- **Performance comparison.** The reason for cells is that a pixel of the art that is three screen pixels wide is lit once instead of nine times. Nothing was measured, no number is claimed. The comparison to run: a 1920 x 1080 scene at pixel size 3 with 16 shadowed lamps, cells against the fallback (`set_light_cells(enabled: false)`), GPU time of the lit pass plus the cell pass, on an integrated and a discrete adapter and in a browser.
- The occlusion field is still rebuilt on the CPU every frame and uploaded (reference mode builds two distance fields instead of one). It is the next cost to measure at large views.
- Cross-frame reuse of cells for a static scene and camera (the C# rebuilds every frame too).
- The sprite shadow field at pixel resolution as a texture.
- Material B (emission in C#) is unused, the lit pass still takes emission from `surface.b`.
- The material texture must match the G-buffer size. It is not checked.
- Engine side: the material attachment and its writes (see Host needs).
- The path traced lighting.

## Phase 1 baseline failures and the output stage (2026-12-20)

Baseline: `cargo test --workspace --all-features --no-fail-fast`, `target/astra-integration/native-baseline/all-failures.tsv`. Three rows were in `horizon-lighting`.

| Failure | Cause | Fix | Test change |
| --- | --- | --- | --- |
| `light_cells_reference::reference_ao_treats_a_wall_face_as_open_and_a_corner_as_not` (`cornered` was 1) | The test put the wall 5 units from the point. C# `ambientOcclusionPair` marches at most 4 steps of at least half a texel, and a ray along the floor has the floor at half a texel, so it creeps and reaches under 3 units. No ray reaches a wall 5 away. `ambient_occlusion_pair_reference` is a line for line port of the shader, so the code is right. | none in code | Wall moved to 2 units from the point (`wall(7.0, ..)` for a point at x = 5), the rest of the test is as it was: flat face open, corner under 0.999, far from the corner open, deep inside left alone. |
| `light_cells_reference::reference_ao_takes_more_samples_to_smooth_not_to_darken` (4 against 8: 0.692 to 0.834) | Four rays are a coarse quadrature of the half circle (two hit at 45 degrees). The same arithmetic in C# gives 0.692, 0.834, 0.831 and 0.797 for 4, 8, 16 and 32. | none in code | The 0.1 step limit now starts at 8 (the C# default). 4 only has to be within 0.2 of 8, and 4, 8, 16, 32 must all stay between `1 - strength` and 1. This is an honest narrowing of the first step, not a loosening of 8, 16, 32. |
| `material_reference::the_highlight_is_where_the_surface_faces_halfway_to_the_light` (0.64 against 0.8) | My test took the falloff to be linear. The Rust light model (`eval_light`, `highlights_reference`) is `(1 - d / radius)` to the power of the light's `attenuation` (default 2). | none in code | The expectation is `(1 - 8/40)` to `scene.lights[0].attenuation`. (Later verification: C# `lightReach` uses squared distance `falloff = (1 - d^2/r^2)^2`; `light_reach_reference.rs` now pins `d/r=0.2 -> 0.9216` and current implementation/tests use the C# curve with attenuation default 2.0. The stale 0.64 expectation is not present.) |

Output stage. C# `deferred.slang` ends with `rollOff(color, uMaxPeak)`: the colour as it is up to 80% of the peak, over that `knee + head * (1 - exp(-(brightest - knee) / head))` on the brightest channel, the whole colour scaled by `rolled / brightest` so it keeps its hue, `MaxPeak` default 1, alpha 1. The Rust shader compressed every channel with `c / (1 + 0.18 c)`: no hue preservation, and a dark colour was bent too (a grey of 0.5 came out 0.46, C# leaves it). Now:

- `src/tone.rs`: `roll_off(color, max_peak)` (CPU reference, exported), `DEFAULT_MAX_PEAK`; WGSL `roll_off` is the same code; `RendererLight2D::set_max_peak` / `max_peak()` (renderer, not `Lighting2D`, for the same literal reason as `set_specular`), passed in `uniforms.specular.z` as `max(peak, 0.001)`.
- **Alpha:** C# returns 1. Rust keeps `scene.a`, deliberately, so a host that lights a transparent target (an overlay, an acrylic window) keeps its transparency. This is the one difference.
- CPU tests (run): `tone::tests::colours_up_to_the_knee_are_left_alone`, `what_is_over_the_knee_rolls_off_towards_the_peak_and_keeps_its_hue` (fixed values: 1.0 comes to 0.8 + 0.2 (1 - e^-1), ratios of (1, 0.5, 0.25) kept), `the_peak_moves_the_knee_and_a_bad_one_is_one`.
- GPU opt-in: `material_reference::dark_colours_are_not_compressed_and_bright_ones_keep_their_hue` PASSED on Vulkan/RTX in this takeover (`HORIZON_GPU_TEST=1`, `WGPU_BACKEND=vulkan`, `--test-threads=1`, mutex-serialized). Ambient (0.2, 0.3, 0.1) over grey 0.5 gives (26, 38, 13) +-1, and (4, 2, 1) over white gives roll-off (255, 128, 64) +-2.
- The GPU expected-value helper `tone_rgb` in `light_cells_reference.rs`/`material_reference.rs` is an independent hand-coded C#-formula copy (not a `roll_off()` self-call), so GPU assertions are not circular. `the_roll_off_is_the_c_sharp_one_in_fixed_numbers` also pins fixed C# ratios/numbers.

Cellar picture (`check-render-scale-quality-scene.png`, `check-crt-resolution`). The darkness was the tile map culling (see `atlas-tilemap-verification.md`), not lighting: the lit centre red of 5.02 against 16.73 unlit is the ambient red 0.18 plus a distant lamp times a clear background of 14, which is what the lit pass should make of it. Colour space: images upload as `Rgba8Unorm`, no sRGB decode on the way in. The one proven lighting divergence from C# was the tone curve above.

Checks run for this takeover (shared target `C:\Users\bogdan\AppData\Local\HorizonNativePhase1`, `CARGO_BUILD_JOBS=3`, `CARGO_INCREMENTAL=0`, `--locked`, logs on `C:`): wasm32 test-source check PASS; native test-source check PASS; `cargo test -p horizon-lighting --locked` PASS (48 passed, 14 ignored GPU); scoped ignored GPU lighting tests PASS on Vulkan/RTX (`HORIZON_GPU_TEST=1`, `WGPU_BACKEND=vulkan`, `--test-threads=1`, mutex `Local\HorizonPhase1LiveDesktop`) = 14 passed, 0 failed. Not run: DX12/browser/mobile matrix, C# side-by-side pixel capture, benchmark, full-app/manual visual review.

Residual: material B unused, flicker amplitudes and phase differ from C#, the shadow march and sprite shadow model differ, the emissive sources are a Rust-only model, `rollOff` alpha intentionally preserved (not forced to 1 like C# opaque G-buffer path), and old picture brightness checks in gallery (`CheckScale` world brightness) may move with shoulder and need browser rerun by sample owner. No source-only claims: this takeover has real scoped CPU+wasm-check+Vulkan GPU execution evidence only as listed above.
