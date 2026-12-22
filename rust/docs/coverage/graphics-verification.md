# horizon-graphics verification ledger

Scope: `effects.rs`, `effects/**`, `font.rs`, `bitmap_font.rs`, `distance_field.rs`, `wrap_shape.rs`, `glyph_outline.rs`, `emoji.rs`, `tests/effects_reference.rs`, `tests/typography_reference.rs`.
Baseline: `target/astra-integration/native-baseline/all-failures.tsv` (3 rows in this scope).

## Fixed

| Test | Cause | Change | Evidence |
|---|---|---|---|
| `effects_reference::blur_plan_follows_gaussian_blur_cs` | Stale expectation. The test said a 64x64 picture at radius 400 stops halving at depth 1 / level 8x8. `GaussianBlur.BlurAtQuarter` (and `Margin`) halve while `at.Size.X >= 8 && at.Size.Y >= 8` *before* the halving, so a level of exactly 8 is halved again. The Rust `deeper_plan` already matched C#: 64 -> 16 -> 8 -> 4, depth 2, factor 16. | Test expects depth 2, factor 16, level 4x4, and now also pins the gate: 32x32 gives depth 1 / 4x4, 28x28 gives depth 0 / 7x7. No code change, no assertion removed or loosened. | `Horizon/Rendering/Common/PostProcessing/GaussianBlur.cs` lines 74-77 and 188-196. |
| `typography_reference::nothing_or_a_nonsense_size_lays_out_to_nothing` | Defect. `Font::measure("")` returned the height of the one empty line (`(0, 19.36)`). | `Font::measure` returns `Vec2::ZERO` for an empty text, as `UIFont.Measure` does (`if (text.IsEmpty) return Vector2.Zero`). `layout("")` still has its one line, which a caret in an empty text needs, so only `measure` changed. | `Horizon.UI/Drawing/UIFont.cs:368-371`. |
| `typography_reference::what_no_face_has_is_reported_once_and_joiners_are_not_missing` | Faulty fixture. The shipped `inter.ttf` has a glyph for U+E000 (gid 1863, read from its cmap, formats 4 and 12), so it is not a missing character. U+E001 and U+E05F are skipped by the cmap. | Fixture uses U+E001 (twice, for the once-only rule) and U+E05F, and asserts `has_glyph(U+E000)`. Coverage of once-only, order and joiner/selector skipping is kept, and the new assertion pins the fixture's premise. | cmap read of `Horizon/Assets/fonts/inter/inter.ttf`. |

## Reproduce

```
set CARGO_BUILD_JOBS=2
cargo test -p horizon-graphics --test effects_reference --test typography_reference
cargo check -p horizon-graphics --lib --target wasm32-unknown-unknown
```

## Results

- `effects_reference`: 14 passed, 0 failed, 11 ignored (the existing GPU tests, untouched).
- `typography_reference`: 45 passed, 0 failed.
- wasm32-unknown-unknown `horizon-graphics` lib: check passes.
- Remaining failures in this scope: none. Ignored GPU tests were not run.

## CAS 50% render scale: brightness is not a shader defect

Edge failures at seed 24301 (`target/web-evidence/world-c/checks-report.json`, check-render-scale): "CAS 50%", "sharp CAS", "whole 50%", "resize world brightness within 15 percent". Later evidence (`target/web-evidence/culling-c`): CAS 50% world 150 vs native 127.5 (sharp 149), bilinear and nearest 127.5, CAS 75% 110.5.

Cause: fixture and measurement, not `cas.wgsl`, `frame_scaler.rs` or the world transform.

* `cas.wgsl` equals C# `Horizon/shaders/post/cas.slang` line for line: gamma-2 `c*c` load, the ffx_a.h bit-trick rcp/sqrt, `1/32` thin bias, peak, `sqrt` out. Only addition: `max(mx, 1e-6)` before the reciprocal. `CasConstants::{supports_scaling, for_sizes, cas_reach}` match C#. Exactly 50% is the single direct pass (area ratio 4); 40% takes the bilinear prepass and passes.
* The gallery fixture (`examples/gallery2d/pictures.rs`, `CheckScale`) is `0.15` grey with `0.85` bars two physical pixels wide every four. At 50% that is one scene pixel on, one off: the Nyquist pattern, encoded 38/217, mean 127.5.
* CAS weights blend in squared space and keep the mean of `c*c` (0.3732 in, 0.3729 out). The encoded mean of a two-level pattern then rises toward `sqrt(mean c^2) * 255 = 155.8`.
* Independent model of `cas.slang` (Python, same bit tricks, true `sqrt` at the end, not fitted to the captures): output levels 108.1 and 191.9, mean **149.97** at sharpness 0 and **149.16** at 1 (exact maths 150.10 and 149.30). Edge measured 150 and 149. Bilinear and nearest keep 127.5.
* Mean over native by bar period (scene pixels), sharpness 0: 2 -> 1.176; 4 -> 1.054; 8 -> 1.041; 16 -> 1.020. So a fixture with a period of 4 scene pixels or wider stays within the 15% rule.
* A one-pixel alternating pattern at 50% therefore cannot meet "within 15 percent of native" with a faithful CAS. The C# `RenderScaleCheck` has no mean-brightness assertion; the 15% rule comes from a different C# fixture (`RenderScaleQualityCheck`).

Changes: none to production, shader or any threshold. An independent CPU oracle for the fixture and the 40% prepass is `examples/gallery2d/checks/cas_reference.rs` (own implementation from the C# source, 9 self-tests pass: the numbers above reproduce to 0.05 level, flat input is unchanged, squared mean is kept, `supports_scaling`/`reach` for 40% and 50%). Run: `rustc --edition 2024 --test cas_reference.rs`. Not run here: the Edge retest and any GPU readback.

Cellar darkness (`CheckQuality`, "world and native UI visible" failing at native resolution) is a baseline lighting or colour-space issue that does not depend on the scale: native itself fails, and the scaled "within 15 percent" checks compare against the same dark baseline.

## Bloom and nested glass on hardware: two wrong assertions, production unchanged

`bloom_glows_round_bright_pixels_only` (`effects_reference.rs`) and `a_pane_over_a_pane_sees_the_pane_behind_it` failed on both Vulkan and DX12 of an RTX 3060 (`target/verify-gpu`). Pixel reads show production matches the C# shaders; the assertions asked for things the C# maths does not give. Production code was not changed.

**Bloom.** Old check: luma at 3 pixels from a 4 pixel dot at least +3 over the picture. Measured on hardware (row 32, picture 76): x 23..27 = 77, 28 = 78, 29 = 80, mirrored on the other side (34 = 80, 35 = 78). A CPU port of `bloom_down.slang`, `bloom_up.slang` and `bloom_mix.slang` (five levels, threshold 0.7, intensity 0.6, radius 1, bilinear clamped reads) gives +1.28 at x 27, +1.66 at 28, +4.40 at 29, so the glow is as C# makes it and +3 at x 27 is not. The test now holds every pixel and channel of the 64 by 64 output to that CPU port (`bloom_reference`, written in the test from the C# shaders, not from the Rust ones) within one level of eight bit rounding, plus falloff, left and right symmetry and the far corner unchanged. Worst difference measured: 1 on both backends.

**Glass.** Old checks: a red `GlassParams::acrylic` pane raises red by 20 over the blue picture, and a clean pane over bare picture stays within 3 of it.
* C# `glass.slang` `inAppAcrylic` ignores the tint's hue: the tint only picks light or dark, and the colour is the fixed grey 0.17255 (dark) or 0.98824 (light) mixed with the exclusion contrast of the backdrop, plus grain. For the backdrop (25, 51, 229) that is about (44, 45, 50) before grain, which is what the GPU gives ((41, 42, 47) at 80,60, grain of about -3). Red rises by 16, not 20.
* `dye` applies a 1.22 saturation boost even with a tint of alpha 0, and the clean pane averages five taps. Over the bare picture it therefore shows (18, 49, 255), not (25, 51, 229): the old "within 3 of the bare picture" check could not hold.

The test now checks the red pane at five pixels against the C# `inAppAcrylic` formula with the shader's grain (within 1), that a blue dark tint gives byte-identical pixels and a white tint the light grey, that the clean pane over the red pane equals the C# `sampleSharp5` mean of the red pane's own pixels plus the 1.22 boost (within 1, four pixels), that it is far from the bare picture's value there, and that where only the clean pane is it equals the same formula over the bare picture.

Run (both backends, 11 of 11 effects tests pass on each, logs in `C:\Users\bogdan\AppData\Local\HorizonWorkloads\gpu-effects\`):

```
$env:HORIZON_GPU_TEST='1'; $env:WGPU_BACKEND='vulkan'   # then 'dx12'
cargo test -p horizon-graphics --test effects_reference -- --ignored --test-threads=1
```
