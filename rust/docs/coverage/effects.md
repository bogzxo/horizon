# 2D post effects: C# to Rust coverage ledger

Scope: `Horizon/Rendering/Common/PostProcessing/*`, `Horizon/Rendering/Scaling/*` (the frame scaler, its spatial passes and the CAS constants), `Horizon.UI/Drawing/UIGlassPass.cs` and `shaders/post/*.slang`, against `horizon/rust/crates/horizon-graphics/src/effects*`. Excluded: 3D, ray tracing, vendor upscalers (FSR 1 EASU/RCAS, GSR1, DLSS, XeSS, MetalFX), the HDR bloom paths of the voxel renderer, the render-scale plan and adaptive controller (`src/presentation/scaling.rs`, not this ledger), exposure (`src/pipeline2d/exposure.rs`).

Updated 2026-12-20. **Source translation and type checks only. No test, sample, GPU, browser or benchmark was executed.** Nothing here is `verified`.

## Check evidence

Run from `horizon/rust` with `%USERPROFILE%\.cargo\bin` first on PATH.

| Check | Result |
| --- | --- |
| `cargo check -p horizon-graphics --tests --message-format short` (native) | PASS, no warnings from the effects files or the new test |
| `cargo check -p horizon-graphics --tests --target wasm32-unknown-unknown` | PASS (the test file is native only by `cfg`) |
| `cargo check -p horizon --lib --all-features` | PASS, callers unchanged (two existing warnings in `pipeline2d`) |
| `rustfmt --edition 2024 --config skip_children=true` on each touched Rust file | clean |
| `wgsl-check` (Naga 31.0.1, baseline caps) over `rust/` | 33 of 33 sources clean, 73 entry points, 0 cross-check errors, including the new `downsample.wgsl`, `mix.wgsl` and the rewritten `bloom_threshold.wgsl` |

## Findings, what changed and why

| # | C# reference | Rust before | Change | Rationale |
| --- | --- | --- | --- | --- |
| 1 | `GaussianBlur.cs` taps: `step = radius * 0.5 / sqrt(rounds) / TAP_REACH(3.25)`, rounds `ceil(radius / 8)` capped at 3 | `step = radius * 0.5`, one fixed pass count | `effects/gaussian.rs` `GaussianBlur`, `blur_plan` | The shader reads out to 3.25 steps, so the old blur reached about 3.25 times the radius it was asked for. Also gives the C# round and step counts. |
| 2 | `GaussianBlur.QUARTER_FROM(12)`, `DEEPER_FROM(12)`, `MOST_DEEPER(3)`, `downsample.slang` | half size only | quarter path with a four tap box shrink, up to three more halvings, blown back up a level at a time | A big radius at half size has gaps between taps (the C# comment on glass showing the picture over and over). Also much less work. |
| 3 | `BlurEffect.cs` + `mix.slang`, `GaussianBlur.Share` | always the half size picture | `BlurEffect` mixes the blur over the sharp picture by `blur_share(radius)`, copies the blur alone at a share of 1, passes the picture on under 0.05 | A half size picture is soft however little it is blurred, the C# comment on the share. Blur comes on without a pop. |
| 4 | `BloomEffect.cs`, `bloom_down.slang`, `bloom_up.slang`, `bloom_mix.slang` | half size threshold, separable blur, one tent | dual filter pyramid of `levels` (default 5, max 8), 13 tap Karis weighted down pass with soft knee at `threshold * 0.5` on level 0, additive 9 tap tent up pass, mix over the picture | The same glow as the engine, a wide soft halo rather than a half size blur. |
| 5 | `PostTarget.HdrColor` (`R11G11B10F`) | RGBA8 | bloom pyramid in `Rgba16Float` (`effects/target.rs` `EffectTexture`) | The pyramid is summed, 8 bits clip and band. `rg11b10ufloat` is not renderable in core WebGPU, `rgba16float` is renderable, filterable and blendable. |
| 6 | `PostProcessor.Run`: intermediate targets are `size` (the picture), only the last effect draws at `outputSize` | ping-pong targets sized to the output | `run_chain` sizes them to the source | A CRT or scaler as the last effect is what stretches. With source and output equal nothing changes. |
| 7 | `PostEffect.Enabled`, `PostContext.Copy` (`PassedOn`) | every inactive effect copied the picture | `PostEffect::is_active` (default `true`), `run_chain` skips inactive effects | A full screen copy per disabled effect. Implemented for blur, bloom and glass. |
| 8 | `PostProcessor.Target` makes a target anew when the size changes, `Dispose` frees | `EffectTargets` kept every size it ever saw | `EffectTargets::retain_chain_size`, called by `run_chain` | A resizing window leaked a target pair per size. |
| 9 | `CrtEffect.ResolveResolution` uses `MathF.Round` (to even) | `f32::round` (away from zero) | `round_ties_even` | A logical width of 1601 at pixel size 2 gave 801 dots against C#'s 800. |
| 10 | `CasConstants.SupportsScaling`: `out * (1 / in) <= 4` | `out / in <= 4` | same float expression | The same side of the 4x border in every case, the border is a plan decision (prepass or not). |
| 11 | `UICompositor.DrawGlass` captures and composites pane by pane, a pane's capture includes earlier panes drawn before it (`madeOf` mixes earlier overlapping panes) | all panes read the source, "a pane does not show another pane of the same frame behind it" | `GlassEffect` splits panes into runs, a pane whose capture reach (scissor plus `blur_margin` plus optics padding) holds an earlier pane of the run starts a new run that reads the picture so far | Overlapping glass (a flyout over a glass window) matched C#. Non touching panes still share one backdrop and one pass, the common case costs what it did. Blur slots are now keyed by radius and picture size. |

## Mapping

| C# | Rust | State |
| --- | --- | --- |
| `GaussianBlur` | `effects/gaussian.rs` (`GaussianBlur`, `blur_plan`, `blur_share`, `blur_margin`), `effects/blur.rs` `SeparableBlur`, `blur_h.wgsl`, `blur_v.wgsl`, `downsample.wgsl` | implemented, unrun. The scissored `region` argument of C# is not ported (the glass has its own pyramid in `glass.rs`, kept). |
| `BlurEffect`, `mix.slang` | `effects/blur.rs` `BlurEffect`, `mix.wgsl` | implemented, unrun. `BlurTo` tween is the caller's (`horizon-tween`). Legacy `passes` is a minimum of rounds (see the compatibility mapping below), the new `region` field blurs a part. |
| `BloomEffect` | `effects/bloom.rs`, `bloom_threshold.wgsl` (the down pass), `bloom_upsample.wgsl`, `bloom_mix.wgsl` | implemented, unrun. Fields `levels` and `radius` are new, legacy `passes` maps to levels (see below). The HDR pyramid modes (`uFirst < 0`) belong to the 3D renderer. One submission. |
| `CrtEffect`, `crt.slang`, `crt_shrink.slang` | `effects/crt.rs`, `crt.wgsl`, `crt_shrink.wgsl` | implemented, one fix. Own sRGB `Rgba8UnormSrgb` tube target for linear light blending, as `PostTarget.LinearLight`. Output alpha is the source's, C# writes 1. |
| `FrameScaler.Passes`, `cas.slang`, `upscale_nearest.slang`, `fxaa.slang`, `CasConstants` | `effects/frame_scaler.rs`, `cas.wgsl`, `scale_nearest.wgsl`, `scale_linear.wgsl`, `fxaa.wgsl` | implemented, read line by line against the C# and found faithful (green only CAS, 4x area prepass via `cas_reach`). One float fix. |
| `PostProcessor`, `PostEffect`, `PostContext`, `PostTarget` | `effects.rs` (`run_chain`, `EffectTargets`, `PostEffect`, `PostContext`, `FullscreenPass`, `blit`) | implemented, changed as above. |
| `UIGlassPass`, `UIGlassOptics`, `glass.slang` | `effects/glass.rs`, `glass.wgsl`, `glass_blur.wgsl` | implemented. Optics and shader read as faithful. Runs added (finding 11). |
| none (C# `Fade` transition) | `effects/tint_vignette.rs` | Rust extension, not compared. |

## Intentional or accepted differences

- **Glass blur pyramid.** `glass.rs` keeps its own pyramid (2x2 box shrinks per level rather than one 4x4 shrink then bilinear halvings). Equal in footprint, not bit-identical. Not unified with `GaussianBlur` because it shares uniform slots with the panes.
- **Glass capture region and reuse.** C# captures a 128 pixel quantised region per pane and keeps the blur across frames by a content hash (`madeOf`, `KEPT = 16`, 120 frame / 5 s eviction). The Rust effect works out a region per run and blur radius (the union of the reach of the panes that read it, on the same 128 pixel grid) and can show the blur again only under an explicit `backdrop_version`. There is no content hash of the picture itself (the GPU picture cannot be hashed without a readback), so unversioned glass is never reused. C# `SameBlur` also reuses one blur for neighbouring panes of the same radius, which here is the shared backdrop of a run.
- **Glass and the UI between panes.** C# draws UI between panes, Rust sees the picture the UI is already in. Order between UI and glass is the caller's (`GlassLayer2D`).
- **Run boundary precision.** Runs are decided by rectangles with the C# margin. A pane that only the blur tail touches is treated as touching, which is conservative (one extra pass), never wrong.
- **CRT output alpha** and `to_srgb` clamp: invisible on an opaque picture.
- **Premultiplied alpha.** Bloom and blur treat alpha like the C# does (down pass alpha 1, blur carries alpha, mix keeps source alpha).
- **Pass cost.** Effects record all their passes into one command buffer (`Batch`), a bind group is still made per pass. Not measured. A pass object that is encoded several times in one batch takes one slot of a dynamically offset uniform ring per encode, so the values of the rounds and levels stay distinct although `queue.write_buffer` lands before the whole submission. The FrameScaler, the CRT (two passes in one encoder already) and TintVignette were left as they were.

## Shared interface needs (callers are not edited here)

1. **Passes mapping (agreed with the engine owner).** `apply_blur` and `apply_bloom` forward the raw `passes`, including 0, and reset `levels` to 0 when they reuse a cached effect. They must not scale the radius. See the mapping below.
2. `Pipeline2D` clears `EffectTargets` on extent change itself. `run_chain` now also prunes, so that is redundant but harmless.
3. `GraphicsDevice::target` is RGBA8 only. A caller that wants HDR intermediates for its own chain (the engine's `PostTarget.PreferHdrTargets`) needs a `target_with_format` in `device.rs`.
4. `PostEffect::is_active` is new and defaulted. `PassAsEffect` in `src/pipeline2d/post.rs` could forward its pass's `enabled()` to it.
5. **Glass invocations.** See the glass reuse rules below. A host that invokes glass more than once in a frame (canvas glass markers, runtime ordered segments) keeps one `GlassEffect` per marker and sets `backdrop_version` itself.

## Compatibility mapping of the legacy `passes` (deliberate)

`0` always means not supplied. One implementation, `effects/compat.rs` (`resolve_blur_min_rounds`, `resolve_bloom_levels`), is used by the effects and by the tests, nothing else reads the rule.

| Effect | Input | Result |
| --- | --- | --- |
| blur | `passes == 0` (default) | rounds from the radius as C# `GaussianBlur`, 1 to 3 |
| blur | `passes` 1 to 4 (more clamps to 4) | at least that many rounds. The step is divided by the root of the rounds, so the reach stays the radius and extra rounds only smooth |
| bloom | `levels` 1 to 8 | that many levels, `passes` is not looked at |
| bloom | `levels == 0`, `passes` 1 to 4 (clamped) | `3 + passes` levels, so `passes == 2` is the C# default 5 |
| bloom | `levels == 0`, `passes == 0` (default) | 5 levels |

Bloom `radius` defaults to 1.0 and has no legacy counterpart. Defaults are the C# ones: blur radius 8, bloom threshold 0.7, intensity 0.35, radius 1, 5 levels. The old Rust defaults (`passes` 2, threshold 0.8) are gone, so a direct caller that never set them now gets the C# look. A blur radius is never multiplied by anything.

## Region blur, batching and glass reuse (unmeasured)

- **Region.** `GaussianBlur::blur` takes an optional region (pixels of the source) and scissors every shrink, halving, blow-up and the vertical pass of every level to it, as `GaussianBlur.ApplyLevelScissor`. The sideways pass still covers its whole target because the vertical pass reads rows beside the region. A scissored pass loads instead of clearing, so a part of a target outside the region keeps what an earlier invocation left, it is never read inside the region when the region was grown by `blur_margin`. `BlurEffect::region` blurs only that part and passes the rest on sharp. The glass uses the same on its own pyramid, over the union of the reach of the panes that read a blur, on a 128 pixel grid.
- **Glass ordering.** Confirmed against `UICompositor.DrawGlass` and `SameBlur`: a pane whose reach holds an earlier pane of the invocation starts a run that blurs the picture with that pane drawn in it. C#'s test is against the region quantised to 128 pixels and the pane's rectangle, here it is against the pane's reach and its visible pixels, which gives the same pixels. UI drawn between panes (`Under`/`Start` ranges) is the host's: a host that needs it invokes the glass once per segment.
- **Glass reuse rules.** `GlassEffect::backdrop_version` (default `None`). With `None` every blur is worked out in every invocation. With `Some(v)` a blur is shown again only when all hold: the hash of `v`, the run's first pane index, the pane uniforms of every earlier pane of the invocation, the blur's radius key and the picture size equals what it was made with; the 128 pixel grid region it was made over holds the region the panes need now; it is at most 240 invocations old; the blur objects were not remade (resize, release, slot reassignment or idle release clear it). A pane that moves within its grid cell keeps its blur, a pane that leaves it works a new one. The caller bumps `v` whenever anything that can show behind the glass changes (scene, UI beneath, an earlier glass segment, camera, size of what is drawn). Moving content that is not versioned keeps the field `None`.
- **Batching.** `Batch` records passes into one encoder. `FullscreenPass` has a ring of uniform slots read by dynamic offset, one per encode of a batch, so `queue.write_buffer` landing before the submission cannot overwrite the values of an earlier pass of the same object. The ring grows by doubling mid batch (earlier passes keep the buffer they were bound to). Bloom is one submission, blur and the region blur one, the glass was one already.

## Runtime checks still to run (once execution is released)

`cargo test -p horizon-graphics --test effects_reference` runs the arithmetic cases. `-- --ignored --nocapture` needs an adapter.

| Case | C# counterpart | Checks |
| --- | --- | --- |
| `blur_share_blends_in_under_two_pixels`, `blur_plan_follows_gaussian_blur_cs`, `blur_margin_follows_gaussian_blur_cs`, `blur_plan_never_panics_on_bad_radii` | `GaussianBlur.cs` constants | rounds, step, depth, margin |
| `bloom_pyramid_halves_each_level` | `BloomEffect.Fit` | level sizes |
| `crt_tube_grid_rounds_halves_to_even_like_math_round` | `CrtResolutionTests` | grid and ties to even |
| `cas_setup_matches_cas_constants_cs` | `RenderScalePlanTests`, `CasReferenceTests` | 4x border, reach, peak |
| `inactive_effects_say_so` | `PostEffect.Enabled` | `is_active` |
| `glass_panes_that_touch_share_a_backdrop_only_when_apart` | `UICompositor` madeOf mixing | pane runs |
| `blur_matches_gaussian_blur_semantics` (adapter) | `BlurEffect` | passthrough, reach, light kept, share, quarter path |
| `bloom_glows_round_bright_pixels_only` (adapter) | `BloomEffect` | passthrough, glow, threshold, levels |
| `crt_keeps_a_flat_picture_as_bright_as_it_was` (adapter) | `crt.slang` header | mean brightness, bulge corners |
| `scaler_modes_scale_as_the_c_sharp_upscalers_do` (adapter) | `FrameScaler`, `CasReferenceTests` | nearest edge, linear blend, CAS flat colour past 4x |
| `chain_skips_inactive_effects_and_frees_stale_targets` (adapter) | `PostProcessor` | skip, source sized targets, prune |
| `a_pane_over_a_pane_sees_the_pane_behind_it` (adapter) | `UIGlassPass.Capture` | stacked panes |

Not covered yet: an overlapping-glass pixel comparison against a C# screenshot, bloom against the C# at HDR headroom (R11G11B10F against Rgba16Float), CRT pixel pattern against a C# capture, performance of the glass runs on a UI with many panes, behaviour on a lost device. Compare the arithmetic tolerances in the adapter cases (some are generous guesses, marked by their comments) once the first run reports.

Second pass additions to `effects_reference.rs` (all unexecuted): `legacy_blur_passes_are_a_minimum_of_rounds_and_zero_is_unspecified`, `legacy_blur_rounds_smooth_without_widening`, `legacy_bloom_passes_and_explicit_levels_resolve_in_one_place` (default, zero, nonzero and conflicting inputs), `level_scissors_are_whole_pixels_inside_the_level`, `glass_blur_is_never_shown_again_without_a_version` need no adapter. On an adapter: `region_blur_matches_the_full_blur_inside_the_region_and_leaves_the_rest_sharp`, `minimum_rounds_keep_the_reach_and_the_light`, `bloom_levels_follow_the_mapping_end_to_end`, `glass_blur_reuse_follows_the_callers_version_and_never_a_stale_picture`, `one_submission_effects_keep_distinct_uniforms_per_pass`.

Limitations of this pass: reuse is never measured for gain, the region saving depends on how far apart panes are (a union of two distant panes can be most of the screen), the glass blur of a run that follows another is worked out of the output sized picture so it cannot share a slot with the first run when the source is another size, nothing here decides when a host must bump `backdrop_version`.