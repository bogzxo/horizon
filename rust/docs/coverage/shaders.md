# Shader static validation: what the frozen pass covers and what it does not

Question answered: does the frozen static pass (`target/astra-integration/frozen-verify`, 2026-12-20 13:39, `RESULT: PASS`) leave any graphics, effects, inline shader strings, includes, dynamic modules or pipeline entry points out of the static shader check, and which GPU tests or samples reach each shader?

Method: read the logs (`verify/static-wgsl-check.log`, `verify/static-wgsl-build.log`, `results.txt`, `verify/static-diagnostics.txt`), the checker source (`tools/wgsl-check/src/main.rs`) and the Rust sources. Nothing was built, run or modified, no GPU was touched, and nothing was staged or committed. All GPU tests named here are `#[ignore]`d and none ran in the frozen pass. The static check is Naga 31.0.1 parse, type check and validation with baseline capabilities. It is not GPU or driver validation.

## Result in one line

No shader source, include, inline string, dynamic module or entry point is omitted from the static check. The two warnings were false and the checker no longer emits them (see below). The real gaps are all on the GPU side: five shaders and nine canvas fragment entry points that no test draws, and two tests that pass without a GPU unless an environment variable is set.

## Coverage of the 33 sources (verified, not taken from the log)

| Count | What | How it was checked |
| --- | --- | --- |
| 18 | `.wgsl` files: `canvas.wgsl` and 17 under `horizon-graphics/src/effects/` | `find` over `rust/` (target excluded) returns exactly these 18. Every one is reached by an `include_str!` or `wgpu::include_wgsl!` (no "unreferenced" warning in the log). |
| 15 | Inline `const … : &str = r#"…"#` shaders | `lighting` `SHADER`; `particles` `SHADER`, `ALIVE_COUNT_WGSL`, `PARTICLE_RENDER_WGSL`; `physics2d` `PHYSICS_PARTICLE_WGSL`; `pipeline2d` `RESOLVE_WGSL`, `EXPOSURE_MEASURE_WGSL`, `EXPOSURE_DRAW_WGSL`, `COPY/BLUR/MIX/FADE/GRADE_WGSL`, `TRANSITION_FADE_WGSL`, `ROT_WGSL`. A search for `@vertex`, `@fragment`, `@compute`, `@group(`, `var<uniform>`, `var<storage` and `textureSample` over every `.rs` finds no other shader text. |
| 33 | Total | 18 + 15, equal to "sources discovered: 33". |

`create_shader_module` appears at 17 sites. The 14 `ShaderSource::Wgsl` sites match the log ("sites: 14"). The other 3 are `include_wgsl!` for `glass_blur.wgsl`, `glass.wgsl` (both in `glass.rs`) and `canvas.wgsl` (`renderer.rs`).

Five of the 14 `ShaderSource::Wgsl` sites take a `&str` parameter (`FullscreenPass::new_with`, `crt.rs` `FullscreenPass::new`, `ScalePass::new`, `SingleInputShader::new`, `DualInputShader::new`). I read every caller (`bloom.rs`, `blur.rs`, `crt.rs`, `frame_scaler.rs`, `gaussian.rs`, `effects.rs`, `post.rs`, `transitions.rs`). Each passes an `include_str!("….wgsl")` or one of the consts above. None passes `format!`, `concat!`, `replace`, `push_str`, `join` or `+`, and the log has no "assembled at runtime" warning. So there are no dynamic shader modules and no shader text built at run time.

Not shader sources, so correctly out of scope: `horizon-syntax/src/lib.rs` lines 3658, 3663 and 3664 hold WGSL-looking test strings. They are the "ignored literals: 3" in the summary.

## Entry points

The log shows 80 entry points, 30 `entry_point` literals resolved and 34 vertex to fragment interface pairs consistent, with 0 errors.

The checker resolves a literal name exactly. A variable is now traced (see "Variable entry points, now checked per call"). Three sites use variables: `renderer.rs` lines 434 and 440 (canvas) and `glass.rs` line 352. The names were also compared by hand:

* Canvas: the 16 names in `renderer.rs` (`vs`, `fs`, `fs_premult`, `fs_multiply`, `fs_mask`, `fs_fade`, `fs_fade_premult`, `fs_fade_multiply`, `mesh_vs`, `mesh_fs`, `mesh_fs_premult`, `mesh_fs_multiply`, `mesh_fs_mask`, `mesh_fs_fade`, `mesh_fs_fade_premult`, `mesh_fs_fade_multiply`) are exactly the 16 entry points the log lists for `canvas.wgsl`.
* Glass: `fs_down`, `fs_blur`, `fs_copy`, `fs_glass`, `fs_replace` all exist in `glass_blur.wgsl` and `glass.wgsl`.

## The two warnings: fixed in the checker, with evidence rules

The frozen log had two warnings, `crates/horizon-ui/tests/scripted_assets.rs:9` and `sonnet_scripted_properties.rs:15`. Both are the body of a local `macro_rules! asset` that expands to `include_str!(concat!("../../../../", $path))`. They are not shaders: they read `.hor` layout scripts.

`tools/wgsl-check` now decides this from evidence, with no allowlist and no count:

* It evaluates the `concat!` through the macro arm and every call site of the macro in the same file, giving the set of real paths the include can read.
* A path ending `.wgsl`, or an `include_wgsl!`, is a shader: it is assembled, validated and a missing file is a FAIL.
* Any other path is read. If the text holds no WGSL stage attribute (`@vertex`, `@fragment`, `@compute`) it is recorded as a non-shader include (extension and content are the evidence, shown with `--verbose`). A stage attribute in a non-`.wgsl` file makes it a shader that is checked. A missing non-`.wgsl` file, an unreadable file, a macro never called, a non-literal argument, or an argument that is not a macro parameter stays a warning, which `--strict` rejects.

Strict run on the real workspace after the change (`cargo run -- ..\.. --strict`, exit 0): 33 sources, 33 clean, 0 failed, 0 cross-check errors, **0 warnings**, 164 non-shader includes recorded. The two former warnings are among those 164, each proved by extension (`.hor`) and content.

## Variable entry points, now checked per call

For `entry_point: Some(x)` or a bare variable, the checker now follows the value through function parameters, `let` bindings (tuple patterns too), `match` arms and `if` branches to its string literals, and pairs each name with the `module` of the **same descriptor** (shorthand or `module: &x`), traced to a shader by `include_str!`/`include_wgsl!`/const. Every name must exist in every shader of that module's set, at the stage the descriptor uses (`vertex` or `fragment`). Results on the real workspace: 30 `entry_point` sites traced, 65 names verified against their shader and stage, none untraced. A value that cannot be traced to literals is a warning (strict rejects it); a module that cannot be traced is checked against any shader in the file, not silently passed.

Regression tests (`tools/wgsl-check/tests/cli.rs`, 16, run against the real binary on temp fixtures, all pass): a name valid in the other module of the same file is rejected; a misspelling among otherwise valid names is rejected; a fragment name used as the vertex stage is rejected; one wrong arm of a builder is found; tuple/`let`/conditional resolution passes when right; untraceable values warn; the macro cases above in both directions; BOM, invalid and missing shaders and a shader without entry points still FAIL.

Real ambiguities left, stated as such: (1) a value built at run time from non-literals cannot be proved and is a warning by design; (2) the macro evaluation is per file, so a macro defined elsewhere and invoked here is unresolved (warning); (3) the module-to-shader link is by name and static inclusion, not data flow through collections. None occurs in the workspace today.

## What static validation cannot say, and which test or sample reaches each shader

Naga proves the module parses, types and validates, and that the Rust entry names exist. It does not prove that the bind group layout, uniform size, texture sample type, vertex attributes, colour formats and workgroup limits that Rust declares fit the shader. Wgpu checks that when the pipeline is created, so only a run on an adapter shows it. Pipelines made lazily are only checked when they are first used.

How each shader is reached by a GPU test (all `#[ignore = "requires a WebGPU adapter"]`, none run in the frozen pass). "Sample" means `examples/gallery2d`, which needs a person or a driver to run it.

| Shader | GPU test | Sample | Verdict |
| --- | --- | --- | --- |
| `canvas.wgsl` quad `fs`, `fs_multiply`, `fs_mask`, `fs_fade` | `horizon-graphics/tests/gpu.rs` (3 tests); `src/pipeline2d.rs::nested_mask_restore_multiply_and_composite_pixels` | many | covered |
| `canvas.wgsl` `mesh_vs`, `mesh_fs_fade_premult` | `gpu.rs::vertical_fade_pixels_cover_retained_quads_and_meshes` | | covered |
| `canvas.wgsl` `fs_premult`, `mesh_fs`, `mesh_fs_premult`, `mesh_fs_multiply` | none draws them. They are built when a `Renderer2D` is created (`renderer.rs` lines 524 and 525), so a pipeline-creation error shows on any GPU test, but no pixel is checked. | | gap 1 |
| `canvas.wgsl` `mesh_fs_mask`, `fs_fade_premult`, `fs_fade_multiply`, `mesh_fs_fade`, `mesh_fs_fade_multiply` | none. These pipelines are created on first use (`pipeline(…, mask, faded)`), so even creation is never exercised. | | gap 1 |
| `effects/bloom_*.wgsl` | `effects_reference.rs::bloom_glows_round_bright_pixels_only`, `bloom_levels_follow_the_mapping_end_to_end` | town, village, gameplay2d | covered |
| `effects/blur_h`, `blur_v`, `mix`, `downsample`, `blur_downsample` | `blur_matches_gaussian_blur_semantics`, `region_blur_matches_the_full_blur_…`, `minimum_rounds_keep_the_reach_and_the_light`, `chain_skips_inactive_effects_…` | worlds | covered |
| `effects/crt.wgsl`, `crt_shrink.wgsl` | `crt_keeps_a_flat_picture_as_bright_as_it_was` | pictures, town, worlds | covered |
| `effects/scale_nearest`, `scale_linear`, `cas` | `scaler_modes_scale_as_the_c_sharp_upscalers_do` (Point, Linear, Cas) | pictures | covered |
| `effects/fxaa.wgsl` | none. `FrameScalerMode::Fxaa` is never built in a test. | `pictures.rs` line 244 lists Cas, Point and Linear only; Fxaa is picked by the pipeline when the config asks for it (`src/pipeline2d.rs` lines 1241 and 1616) and no example sets it | gap 2 |
| `effects/glass.wgsl`, `glass_blur.wgsl` | `a_pane_over_a_pane_sees_the_pane_behind_it`, `glass_blur_reuse_follows_the_callers_version_…` | acrylic_bank | covered |
| `effects/tint_vignette.wgsl` | none. `TintVignetteEffect` appears only in `src/pipeline2d.rs` as a type. | none found (`with_tint` in the examples is the glass tint) | gap 3 |
| lighting `SHADER` (`vs_main`, `fs_cells`, `fs_main`) | `light_cells_reference.rs` (7 tests), `material_reference.rs` (6 tests) | village, town | covered |
| `pipeline2d` `RESOLVE_WGSL` | `nested_mask_restore_…`, `scene_light_cells_rebuild_after_minimize` and the two deferred-material tests in `src/pipeline2d.rs` | all | covered |
| `pipeline2d` `EXPOSURE_MEASURE_WGSL` (compute), `EXPOSURE_DRAW_WGSL` | none | `village.rs` line 613 `with_exposure` only | gap 4 |
| `pipeline2d` `COPY_WGSL`, `BLUR_WGSL`, `MIX_WGSL`, `FADE_WGSL`, `GRADE_WGSL`, `TRANSITION_FADE_WGSL`, `ROT_WGSL` | none builds a `SingleInputShader` or `DualInputShader`. The `legacy_effect_tests` in `src/pipeline2d.rs` are CPU only. | `worlds.rs` line 282 `with_blur` reaches `BLUR_WGSL` (through `BlurPass2D`); whether it also reaches this module's copy and mix shaders through the blur kernel was not traced. No example starts a transition (`catalog.rs` line 383 only names `Transition2D`) or builds a grade or fade pass. | gap 4 |
| `particles` `SHADER`, `ALIVE_COUNT_WGSL` (compute) | `horizon-particles/src/gpu.rs::gpu_simulation_produces_expected_instances`, with the env gate below | `gallery2d/gpu.rs` | covered, with gap 5 |
| `particles` `PARTICLE_RENDER_WGSL` (`vs`, `fs`) | none. The crate has no `tests/` folder. | `gallery2d/gpu.rs`, `weather.rs` | gap 3 |
| `physics2d` `PHYSICS_PARTICLE_WGSL` | `horizon-physics2d/tests/gpu_shared_simulator.rs` (3 tests), with the env gate below | | covered, with gap 5 |

## Actionable gaps

1. **Canvas variants with no pixel test.** Nine fragment entries of `canvas.wgsl` are never drawn: `fs_premult`, `mesh_fs`, `mesh_fs_premult`, `mesh_fs_multiply`, `mesh_fs_mask`, `fs_fade_premult`, `fs_fade_multiply`, `mesh_fs_fade`, `mesh_fs_fade_multiply`. Five of them are lazy, so wgpu has never been asked to build them with real layouts. Fix: one `horizon-graphics/tests/gpu.rs` test that draws a quad and a mesh under each `BlendMode` with and without a mask and a vertical fade, reading back pixels. A Multiply-in-fade mesh covers the last two.
2. **FXAA.** `effects/fxaa.wgsl` (`vs_main`, `fs_main`) has no test. Add `FrameScalerMode::Fxaa` to `scaler_modes_scale_as_the_c_sharp_upscalers_do`, with a flat picture (unchanged) and a hard edge (softened).
3. **Tint and vignette, and particle drawing.** `effects/tint_vignette.wgsl` and `PARTICLE_RENDER_WGSL` have no test and, for tint/vignette, no sample. Add one `effects_reference.rs` test that applies `TintVignetteEffect` and one `horizon-particles` test that runs `ParticleRenderer2D::render_batch` on a headless target and reads the pixels back.
4. **`pipeline2d` post and transition shaders and exposure.** `EXPOSURE_MEASURE_WGSL`, `EXPOSURE_DRAW_WGSL`, `GRADE_WGSL`, `FADE_WGSL`, `TRANSITION_FADE_WGSL` and `ROT_WGSL` are reached by no test. `COPY_WGSL`, `BLUR_WGSL` and `MIX_WGSL` of this module are reached only by a sample. Add `#[ignore]` tests next to the four in `src/pipeline2d.rs` that run the pipeline with exposure, a grade, a fade and one transition of each kind. The measure shader is a compute pass with a 16 by 16 workgroup, so it also needs an adapter that allows it.
5. **Two GPU tests pass without a GPU.** `crates/horizon-particles/src/gpu.rs` line 619 and `horizon-physics2d/tests/gpu_shared_simulator.rs` line 64 return early with a message when `HORIZON_GPU_TEST` is not `1`. With `cargo test -- --ignored` and no variable, they report `ok` and the particle and physics compute shaders have not run. The run that claims GPU evidence must set `HORIZON_GPU_TEST=1` and show the `skipping` line absent from the output.
6. **Variable entry check in the tool: closed.** Per call site, per stage, verified by 16 regression tests and the strict run above.
7. **False warning noise: closed.** Non-shader `include_str!` is proved by extension and content, no allowlist.
8. **Baseline caps only, native only.** The log is `caps=baseline`, so no shader needs an optional Naga capability, which is the stricter reading. It is not run per target. Downlevel and WebGL limits (no compute, fewer bindings) are a run-time matter for the Wasm samples and appear nowhere in the static pass. This is by design, listed so nobody reads "PASS" as "runs in the browser".

## Not changed

No production code and no log was touched. Changed: `tools/wgsl-check/**` (analysis, discovery, tests) and this file. The numbers elsewhere (`effects.md` says 73 entry points) are older snapshots; the frozen log says 80. The static check is still Naga only: it says nothing about the GPU or a driver.
