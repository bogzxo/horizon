# Render scale environment and frame scaler policy

`src/presentation/scaling.rs` now registers and re-exports both private submodules under `horizon::presentation::scaling`:

- `src/presentation/scaling/environment.rs`: `RenderScaleEnvironment`, `RenderScaleChoice`, `CUSTOM_UNAVAILABLE`, `CUSTOM_UNAVAILABLE_BEYOND_LIMIT`
- `src/presentation/scaling/stepper.rs`: `RenderScaleStepper`, `RenderScaleFrame`, `RenderScaleStep`, `resolve_available_plan`

Both submodules are declared with `#[path = "scaling/environment.rs"]` and `#[path = "scaling/stepper.rs"]` because `src/presentation.rs` includes `scaling.rs` via `#[path = "presentation/scaling.rs"]`.

## Changes made in owned files

- `src/presentation/scaling.rs`: registered and publicly re-exported `environment` and `stepper`.
- `src/presentation/scaling/environment.rs`: preserved the custom-upscaler fallback reason when CAS also exceeds its 4x area reach with `UpscaleLimit::Bilinear` via `CUSTOM_UNAVAILABLE_BEYOND_LIMIT` (static `&'static str`, no allocation, no API signature break).
- `src/presentation/scaling/stepper.rs`:
  - Fixed `RenderScaleStepper::default()` to initialize `adaptive_state` with `AdaptiveRenderScaleState::INACTIVE` (`scale: 1.0`) instead of `AdaptiveRenderScaleState::default()` (`scale: 0.0`).
  - Added `RenderScaleStepper::adaptive_scale(&self) -> Option<f32>` so `&self` layout queries (`Pipeline2D::compute_target_layout`) can read the live adaptive scale without mutating state.
  - Added `RenderScaleStepper::update_adaptive_scale(&mut self, gpu_frame_ms: f64) -> AdaptiveScaleUpdate` so callers keep one backing `AdaptiveRenderScaleController` inside `RenderScaleStepper` and refresh `adaptive_state` when active.
- `tests/render_scale_policy.rs`: 31 CPU-only, Wasm-compatible tests covering C# `AdaptiveRenderScaleTests`, `RenderScale720pTests`, `AutomaticRenderScaleTests`, `UpscalerFallbackTests`, environment precedence and notifications, invalid inputs, density, short-edge floor/default/ceiling, custom upscaler availability and fallback, clamping, signed EMA error, hysteresis, and CAS/FSR 1/GSR 1 reach limits.

## Current CAS / FSR 1 / GSR 1 APIs

Verified in `crates/horizon-graphics/src/effects/frame_scaler.rs`:

- `FrameScalerMode` supports `Point`, `Linear`, `Cas`, `Fxaa`, `Fsr1`, and `Gsr1`.
- `FrameScalerMode::has_reach_limit(self)` returns `true` only for `Cas` and `Fsr1` (4x area limit via `CasConstants::AREA_LIMIT = 4.0`, `CasConstants::supports_scaling`, and `CasConstants::cas_reach`). `Gsr1` has no 4x reach limit and runs directly (tested with Qualcomm's `1240x576 -> 2400x1600`, ~5.38x area).
- `UpscaleLimit::{Prepass, Bilinear}` controls over-limit behavior for `Cas` and `Fsr1`.
- No custom spatial upscaler trait/pass exists in Rust yet. Asking for `HORIZON_UPSCALER=custom` keeps `FrameScalerMode::Cas` with `RenderScaleChoice::custom_upscaler = true`, round-trips as `HORIZON_UPSCALER=custom`, and sets `RenderScalePlan2D::fallback` honestly (`CUSTOM_UNAVAILABLE`, or `CUSTOM_UNAVAILABLE_BEYOND_LIMIT` when combined with `UpscaleLimit::Bilinear` beyond 4x reach).

## Verification

No GPU runs were performed. Environment per process: `CARGO_TARGET_DIR=C:\Users\bogdan\AppData\Local\HorizonNativePhase1`, `CARGO_BUILD_JOBS=2`, `CARGO_INCREMENTAL=0`.

| Check | Command | Free mem (phys / virt) | Result | Log |
| --- | --- | --- | --- | --- |
| Native default features (attempt 1) | `cargo test -p horizon --locked --test render_scale_policy` | 11.96 / 9.37 GiB | Exit 101: missing `#[path]` on submodules (fixed) | `manual-next/owner6/native-render_scale_policy.log` |
| Native default features (attempt 2) | `cargo test -p horizon --locked --test render_scale_policy` | 11.38 / 8.44 GiB | Exit 101: external error in `crates/horizon-atlas/src/definition.rs:625` (`impl Iterator::is_empty`, untouched) | `manual-next/owner6/native-render_scale_policy.log` |
| Native no-default-features | `cargo test -p horizon --locked --no-default-features --test render_scale_policy` | 11.60 / 9.21 GiB | **Exit 0: 31 passed, 0 failed, 0 ignored (0.00s)** | `manual-next/owner6/native-render_scale_policy-nodefault.log` |
| Wasm check (no-default-features) | `cargo check -p horizon --target wasm32-unknown-unknown --locked --no-default-features --test render_scale_policy` | 12.29 / 10.88 GiB | **Exit 0** | `manual-next/owner6/wasm-render_scale_policy.log` |

Crosswalk rows written to `C:\Users\bogdan\AppData\Local\HorizonNativePhase1\manual-next\owner6.csv` using the header of `docs/coverage/crosswalk/manual-mappings.csv` (44 C# test method rows across `AdaptiveRenderScaleTests`, `RenderScale720pTests`, `AutomaticRenderScaleTests`, and `UpscalerFallbackTests`).

## Integration status (updated)

- **`src/graphics_menu/prefs.rs` (`Adaptive` lossy save fixed)**: `RenderScalePolicy2D::Adaptive` now saves/loads as `"Adaptive"` and round-trips C#-compatible `adaptiveTargetGpuMs` plus all Rust `AdaptiveRenderScale` fields. Unknown keys in valid files survive saves, malformed files are refused on save without clobbering, and no-op saves retain comments verbatim.
- **`src/graphics_menu/rows.rs` (`Adaptive` integrated at index 4)**: `POLICIES` now lists `["Native", "Automatic", "Manual", "By density", "Adaptive"]`, preserving existing indices `0..=3` (`By density` stays `3`, `Adaptive` is `4`) and preserving full `AdaptiveRenderScale` bounds through `rows::wanted`. `launch.rs` accepts `"adaptive"` (case-insensitive) via `rows::POLICIES`.
- **Root / pipeline hooks** (`src/presentation.rs`, `src/platform.rs`, `src/pipeline2d.rs`) are handled by the root owner. See `docs/coverage/graphics-menu-contract.md` for menu contract test evidence and remaining gaps.

## Remaining gaps and intentional differences

- **Pure lookup instead of process env**: `RenderScaleEnvironment` accepts `impl Fn(&str) -> Option<String>` and `impl FnMut(String)` rather than reading/writing `std::env` (edition 2024 makes `set_var` unsafe, and lookup works on Wasm).
- **No C# `ISpatialUpscaler` runtime pass**: Rust has no custom spatial upscaler trait/shader pass; `custom_upscaler` preserves the preference and reports honest CAS/bilinear fallback messages.
- **No C# `FrameScaler` event callbacks**: `RenderScaleStepper::step` returns `RenderScaleStep { plan, changed }` instead of raising `PlanChanged` / `SettingsChanged` / `AvailabilityChanged` events.
- **Unsigned cooldowns**: `AdaptiveRenderScale::scale_down_cooldown_frames` and `scale_up_cooldown_frames` are `u32`, so negative values are unrepresentable and `0` is a valid immediate cooldown.
- **`effective_scale` formula**: `RenderScalePlan2D::compute` computes `min(scene_w / out_w, scene_h / out_h)`, whereas C# `RenderScalePlan.EffectiveScale` uses `SceneWidth / (float)OutputWidth` (may differ slightly on odd aspect rounding such as `1000x999 -> 721x720`).
- **Default-features native check**: re-run `cargo test -p horizon --locked --test render_scale_policy` once concurrent crate owners finish their compile fixes (atlas default compile was fixed by the root owner).
