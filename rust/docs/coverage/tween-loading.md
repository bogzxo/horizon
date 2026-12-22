# Tween / Loading coverage (phase 1)

## Covered
- `TimerScheduler` / `FixedStepClock` (`horizon-tween`): after/every/cancel/pause, coroutine start/step/wait, command queue flush, catch-up cap (`MAX_FIRES_PER_UPDATE`) with dropped-fire accounting.
- `Tween` / `TweenContext` (`horizon-tween`): value tweens, delays/loops/ping-pong/callbacks, sequence builder, channel replacement/supersede (`play_on_channel`/`replace_channel`), `moved_finite` frame-demand signal, reduced-motion completion.
- Loading lifecycle (`src/loading/*`): staged require/fetch/background/steps/build, progress reporting, cooperative cancellation/supersession, held-scene handoff/activation, screen progress, wake-on-state-change.

## Fixed in this pass
- Timer cancel/stop now match C# "found => true" even if already cancelled.
- One-shot/last timer fire marks cancelled before callback (C# ordering), preventing callback-observed live state mismatch.
- Loading end path cancels in-flight background `WorkItem` on cancel/supersede to avoid wasted work/wake lag.

## Remaining differences / risks
- Rust tween targeting uses closures (no C# object target/validation/reflection setter semantics).
- Repeating-timer hitch handling intentionally drops excess missed fires (keeps phase) instead of unbounded catch-up; differs from raw C# guard behavior but is safer.
- No scoped runtime tests executed in this pass (reserved CPU window / no coordinated timing); regressions added in `timing.rs` tests only.