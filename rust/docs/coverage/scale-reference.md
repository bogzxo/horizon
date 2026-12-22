# Render scale reference

`tests/scale_reference.rs` holds the render scale policy in `src/presentation/scaling.rs` against the C# tests it was
written from. It is CPU only: `RenderScalePlan2D::compute` and `AdaptiveRenderScaleController` are the code
`Pipeline2d::compute_target_layout` and `Pipeline2d::update_adaptive_scale` run, so no device is needed.

```text
cargo test -p horizon --test scale_reference
```

48 tests, about 0.1 s. Nothing is ignored, nothing is timed.

This closes the gap in `crosswalk-review.md` that `Pipeline2d::update_adaptive_scale` and the scale plan had no test
by name.

## What is ported

| C# test class | Cases | Rust tests |
| --- | --- | --- |
| `AutomaticRenderScaleTests` | density table (8 rows), density change, rotation, non-finite density (4), floor and ceiling, manual and native | `the_scale_follows_the_surfaces_pixels_and_the_density` and the five that follow it |
| `RenderScale720pTests` | 720p table (9 rows), short edge at or under 720 (6), empty window, density has no say (4), tablet 0.45, CAS past reach, within reach (2), stretch bounds (3), bilinear beyond reach, other short edge, manual and native win | one Rust test per C# test, the same expected values |
| `RenderScalePlanTests` | default is native, manual rounding (6), nonsense scales (9), sharpness, empty window, GPU limit, CAS 4x (4), linear and point, `SupportsScaling`, `CasConstants` | same names |
| `AdaptiveRenderScaleTests` | sanitize, `for_frame_rate`, hysteresis and deadband, cooldown, step bounds, bounds and `configure`, invalid samples (6), missing timestamps, convergence, plan follows the controller, plan clamps to bounds | same names |

The expected numbers are the C# ones, unchanged: 1152x720 for 2560x1600, 721x720 for 1000x999, 0.7 / 0.65 / 0.55 for
the density rows, 1280x800 prepass, 0.90 / 0.85 / 0.95 for the controller steps, the 0.70 to 0.80 convergence band.
Tolerances are as tight as the C# ones or tighter (the C# density table is to 3 decimals, here 5e-4; the tablet's 0.45
is to 4 decimals, here 5e-5).

## What goes past the C#

- Every policy (native, five manual scales, auto, two short edges, density, adaptive, and two variants that do not end in CAS)
  across 18 sizes on each axis from 1 to 5000, four densities and five GPU limits (1, 2, 100, 4096, 16384): the scene
  is whole, at least 1, no bigger than the window or the limit, `active()` is exactly "scene differs from output",
  `effective_scale` is in (0, 1].
- CAS reach on the same sweep: a stretch exists only with CAS, is never smaller than the scene or bigger than the
  window, always brings CAS within `AREA_LIMIT`, and is never made when CAS could go straight from the scene. Without a
  stretch, CAS goes straight only when `supports_scaling` says it can. A fallback is always Linear after a requested
  CAS.
- The short edge is exactly `min(edge, window short edge)` and the long edge keeps the window's shape to half a pixel.
- Malformed settings: NaN, both infinities, negative, zero and 1e30 in every float of `RenderScale2D`, the density
  policy, the adaptive policy, the fixed resolution and the frame time; sanitizing is idempotent and the plan is usable
  for 1x1, 1920x1080 and a 0x5 window.
- Density is non-increasing as the window grows and as the screen gets denser, always in `[minimum, 1]`, quantized to
  its step.
- A controller fed 20 000 random frames, 4% of them invalid: scale stays in bounds, `previous_scale` is the scale
  before, `changed()` is exactly a scale action, over and under streaks never both run, a step never exceeds
  `max_step_down` or `max_step_up`, no change comes inside the settle window after a change, and the invalid count is
  exact. `reset`, `set_scale` and the inactive state are covered too.

## C# cases with no Rust counterpart

These are not left out for being hard. The Rust code has no such thing to test.

- **`RenderScaleEnvironment`** (`SCALE`, `UPSCALER`, `SHARPNESS`, `COMPOSITION` strings, `"720p"`, `"75%"`,
  `"adaptive:12ms"`, `Startup`, `Format`/`Parse` round trip). Rust has no environment parser. Saved preferences are read
  in `src/graphics_menu/prefs.rs`, a settings menu file and outside this scope. The plans those strings produce are
  covered: `density`, `auto`/720p, 1080p, manual and adaptive each have their plan asserted here.
- **Other upscalers** (FSR 1, GSR 1, Bilinear as an `Upscaler`, Custom `ISpatialUpscaler`, "fake" fallback reasons).
  Rust has `FrameScalerMode::{Point, Linear, Cas, Fxaa}` only. The Bilinear-versus-CAS cases are ported to `Linear`.
- **Invalid enum values** (`(RenderScalePolicy)42`). Not constructible in Rust.
- **Negative cooldowns and sample counts** in the sanitize test. The fields are `u32`. Zero samples settle to the
  defaults, as the C# does for its zero.
- **`FrameScaler.StepForTesting`** frame numbering (a duplicate frame number or a missing surface does not advance the
  controller) and **`ResolveAvailablePlan`**. Rust feeds the controller once per `apply_presentation` and its scaler has
  its own fallback in `frame_scaler.rs`. The adaptive flow itself (hold, drop to 0.90, 1728x972, steady frames,
  recover to 1920x1080) is ported with the controller and the plan.

## Findings

No defect in `src/presentation/scaling.rs`: all 48 pass on the first run with the C# values, so nothing there was
changed. Two things outside it, for their owners:

1. `src/graphics_menu/prefs.rs` `policy_name` writes `Adaptive` as `"Density"`. A saved adaptive setting reads back as
   density and loses its budget and bounds. A settings menu file, not touched here.
2. `Pipeline2d::apply_presentation` (`src/pipeline2d.rs:871`) feeds `render_scale.gpu_frame_ms` to the controller every
   time it is applied. C# counts a frame once by frame number and only with a surface. Today there is one caller per
   frame (`src/platform.rs:539`), so it is right; a second caller, or an unchanged `Presentation2D` re-applied, would
   count the same sample twice. `src/pipeline2d.rs` has another owner, so no change was made.
