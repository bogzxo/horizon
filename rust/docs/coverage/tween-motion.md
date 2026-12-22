# Tween motion coverage (C# FluidMotion/AppleSprings -> Rust)

Scope: `horizon-tween` public API only (`UISpring`, `UISpring2D`, `UISpringPreset`, `UICorners`, `UIRubberBand`, `UIDockMagnifier`). Source audit + focused tests only; no production changes; no app/GPU runs.

## Added (real public API, this turn)
- `crates/horizon-tween/tests/fluid_springs.rs`
  - `spring_presets_match_calibrated_profiles`: C# `FluidMotionTests.UISpringPreset_profiles_and_pixel_epsilon_settling_behave_as_calibrated` profile mapping via public presets (`SMOOTH` no-overshoot, `SNAPPY` settles faster, `INTERACTIVE` earlier response, `BOUNCY` overshoot then settles). Tolerances fixed from C# assertions (`1.0001` overshoot cap, `1.015` bounce threshold, exact target epsilon `0.0001`).
  - `spring_pixel_epsilon_settles_without_changing_target`: larger position epsilon settles earlier than default epsilon while landing on exact target (C# pixel-epsilon case). No output-tuned step count; only ordering + exact target.
  - `spring_lifecycle_uninitialized_and_reduced_motion`: Rust lifecycle on real API (`Default` uninitialized, `set_target_value` initializes without snapping value, `set_target` on uninitialized snaps, `speed_scale==0` snaps with zero velocity / no motion). C# direct-field-init case not directly representable because Rust fields are private; mapped to equivalent public lifecycle.
  - `spring_retarget_preserves_velocity_and_continuity`: C# `AppleSpringsAndSheetsTests.UISpring_preserves_velocity_across_mid_flight_retarget` (value/velocity preserved on retarget, tiny-step continuity carries momentum, settles to new target). Tolerances from C# (`0.0001` preserve, `0.001/0.01` settle).
  - `spring2d_converges_and_corners_concentric`: C# 2D convergence + `UICorners` concentric formula (including negative/zero/min-radius cases).
  - `rubber_band_clamp_unclamp_symmetry_and_round_trip`: C# clamp/unclamp asymptote, decreasing marginal give, odd symmetry, round-trip (`0.01` round-trip epsilon as in C#).
  - `dock_magnifier_bounds_peak_and_symmetry`: C# dock magnifier bounds/peak/edge/beyond/symmetry plus monotonic falloff and disabled degenerate radius/boost cases.

## Existing coverage (already present)
- `crates/horizon-tween/tests/behavior.rs` already covered: fixed-step clock/timers/coroutines/easing/tween context basics; spring convergence across damping ratios, retarget velocity preservation, speed-scale-0 snap; spring2D convergence + corners formula; basic rubber-band clamp/unclamp round-trip; dock magnifier sample values/degenerate cases.

## Gaps / not mapped
- No C# `UIDockMagnifier` widget/UI integration tests in Rust (tween primitive only).
- No UI-level spring consumers (dialog/button/tab/list/menu/window) validated here; those belong to `horizon-ui` coverage.
- Rust API naming/lifecycle differs from C# struct-field direct assignment (`set_target_value`/private fields); tests use public Rust contract, not invented API.
- Standard-vs-reduced-motion decision is represented by `speed_scale==0` snap contract (and UI callers gate with `Appearance::motion_speed()` elsewhere); no global motion-policy object in `horizon-tween`.

## Validation (scoped)
- `cargo test -p horizon-tween --locked --test fluid_springs` (CARGO_TARGET_DIR=`C:\Users\bogdan\AppData\Local\HorizonNativePhase1`, jobs=3, incremental=0): PASS (7 passed).
- `cargo test -p horizon-tween --locked`: PASS (includes existing `behavior.rs`; 0 failures).
- `cargo check -p horizon-tween --target wasm32-unknown-unknown --locked`: PASS.
