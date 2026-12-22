# Threading coverage (Horizon 2D phase 1, core)

## Scope
- Owned files only: `crates/horizon-core/src/threading.rs`, `crates/horizon-core/tests/snapshot_clock_reference.rs`, this note.
- Focus: `SnapshotClock` / snapshot publication + simulation timing tests (C# reference: `horizon/Horizon/Core/Threading/*` and `SnapshotClock` behavior).

## C#-aligned SnapshotClock cases (Rust)
`crates/horizon-core/tests/snapshot_clock_reference.rs` maps 1:1 to the 13 C# `SnapshotClockTests` methods:
- `before_the_first_publish_a_frame_has_nothing_to_draw`
- `a_frame_holds_the_newest_snapshot_and_the_one_before_it`
- `latest_shows_the_newest_snapshot_as_it_is`
- `the_slots_a_frame_holds_are_never_written_to`
- `steady_ticks_are_shown_at_a_steady_pace`
- `uncapped_frames_are_paced_evenly_however_late_the_ticks_come`
- `frames_at_a_refresh_rate_are_paced_evenly_however_late_the_ticks_come` (120/144/240 Hz)
- `a_tick_that_is_very_late_is_waited_for_and_never_jumped_to`
- `a_break_is_not_blended_across`
- `something_that_is_new_is_shown_as_it_is`
- `something_that_was_not_published_is_not_there`
- `publishing_outside_of_a_capture_keeps_nothing`
- `drawing_and_simulating_at_once_never_sees_half_a_snapshot` (native-threaded)

## Protocol / constraints reflected
- Deterministic pacing tests use injected stopwatch ticks/frequency (`10_000_000` Hz, 120 Hz tick = same whole-number tick count as C#), no wall-clock sleeps.
- Random lateness/jitter uses deterministic local SplitMix64 generator (seeds 7/11/3) with same ranges/bounds as C# intent; no `System.Random` stream dependency.
- 120 Hz simulation + 144 fps frame case covered; refresh-rate case covers 60/144/240 Hz.
- Settle time honored: pacing/error checks skip first ~1s (120 ticks) before judging.
- No spurious exact frame-count pass threshold added for pacing quality; checks validate actual sampling bounds/consistency (step error, no jump/stall invariants). Threaded test uses bounded sample target plus sanity minimum and hard consistency assertions.
- Threaded consistency test validates: no torn pair (`a == -b`), no backwards publication/order, sequence matches slot, re-read stability while held; bounded by sample count and 60s timeout; both threads joined (resources freed on exit).

## Results (real scoped checks)
Env (per process): `CARGO_TARGET_DIR=C:\Users\bogdan\AppData\Local\HorizonNativePhase1`, `CARGO_BUILD_JOBS=3`, `CARGO_INCREMENTAL=0`, `PATH` prefixed with `%USERPROFILE%\.cargo\bin`. No large evidence on `D:`.

- Native: `cargo test -p horizon-core --test snapshot_clock_reference -- --nocapture` (from `horizon/rust`) — **PASS**. `13 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.01s` (includes uncapped pacing print: `uncapped: off 0.057%, still 0.0000%`).
- wasm32: `cargo check -p horizon-core --test snapshot_clock_reference --target wasm32-unknown-unknown` — **PASS** (`Finished dev profile`). Threaded consistency test is `#[cfg(not(target_arch = "wasm32"))]` by design; other 12 cases compile/check for wasm32.

## Gaps / risks
- `cargo test -p horizon-core --lib` (inline threading unit tests) not run in this pass; only the requested `snapshot_clock_reference` integration test + wasm32 check were executed.
- Allocation-on-hot-path not measured (workspace forbids unsafe/global allocator); inspection only.
- PowerShell surfaced cargo stderr "Blocking waiting for file lock..." as native-command error text, but cargo completed successfully (exit code artifact of PS stderr handling).

## Simulation pacing and work lifecycle (2026-12-20)

The earlier snapshot results describe a separate run. This batch covers `crates/horizon-core/src/threading.rs` and `crates/horizon-core/tests/simulation_contracts.rs`. Reference sources are `Horizon/Core/Threading/{SimulationLoop,SimulationContext,WorkScheduler}.cs` and `Horizon.Tests/Core/{SimulationLoopTests,WorkSchedulerTests}.cs`. The root fixed-step and lifecycle tests exercise adjacent behavior. The new tests drive the core loop directly.

- The injected clock drives the 50 ms default idle cap and earliest valid relative request. As in C# MakeTick, every tick clears old deadlines before BeginTick, even on an early wake. Host callbacks can schedule the next deadline with `SimulationContext::request_tick_at` in absolute clock seconds. The end callback can discard pending catch-up via `request_resynchronize` without borrowing the loop recursively. Tests check callback ordering, mixed rates, scheduled stamps, a four-tick catch-up limit, stalls, stretching and resuming. For rates below 4 Hz the stretch ceiling rises to one nominal period to avoid an inverted clamp.
- Posts enqueue before signaling the host. The owner drains just the current batch. Native `send` waits for a live owner, runs inline on that thread and relays panics to the sender on unwind builds. The wake test uses a real thread with a ten-second channel wait and a one-second completion limit. It covers the core wake signal only. The host owns threading, start/stop, layout and calm waits, timer precision and platform wake wiring. No automatic synchronization-context installation or tween continuation was verified.
- `WorkScheduler::set_listener` subscribes one listener to future events. Added is queued before launch to prevent a fast completion overtaking it. Ended follows the item's callbacks. Notifications retain the listener present at enqueue time and run on the pump thread. Completion signals the host even without callbacks. A worker can coalesce wakeups for cancelled queue entries it drains. Cancelled waiting work finishes when dequeued without running its closure. Tests gate six jobs in pairs and cover duplicate keys, order, progress, cancellation and failure. Rust reports a work error and terminal state. The C# generic default result has no direct counterpart.
- Wasm keeps cooperative work on the pump and omits blocking send. Browser execution and live host timing remain unverified. The Wasm-only case checks cancellation before the first cooperative pump.

Focused evidence uses the shared C target with two build jobs and incremental compilation disabled. Logs are under `manual-next/scheduler` there.

- `cargo test --locked -p horizon-core --test simulation_contracts` passed 25 native cases (`native.log`). The matching `manual-next/scheduler.csv` contains 20 exact and two partial mappings.
- `cargo check --locked -p horizon-core --target wasm32-unknown-unknown --test simulation_contracts` passed (`wasm.log`). This was a compile check only.

## Application host wake and completion

`src/engine.rs` uses a single `SimulationContext` per engine. Obtain it through `GameEngine::simulation_context()` or the scene resource `Arc<SimulationContext>`. The frame drains one batch after input and before work pumps, loading, timers, tweens and scene updates. A post from a callback or a tween completion waits until the next tick. Registered schedulers use the existing budgeted pump. Duplicate registrations of the same Arc have no effect. A detached scheduler retains ownership of its queued work.

The C# references are `Horizon/Core/Windowing/WindowManager.cs` (StartSimulation and SimulationHost), `WindowManager.Sleep.cs` (RequestMemoryTrim), `Horizon/Core/Threading/{SimulationContext,SimulationLoop,WorkScheduler}.cs` and `Horizon.UI/Components/Display/UIWorkCards.cs`. Rust runs application callbacks on the existing event-loop owner. Starting another simulation thread would split scene ownership. The deterministic core loop still owns its injected-clock deadlines and resynchronization.

Native winit installs a weak, coalesced work signal on resume and clears it on suspend and exit. A detached pump cannot reactivate its old registration. A signal already in transit only wakes the event loop. The pacer checks current pending work in sync_policy before requesting a frame, preserving existing retry, hidden-window and pacing rules. Worker completion can change visible status even without a callback. An embedded host can set or clear `GameEngine::set_work_waker` and should recheck `pumps_pending` before ticking. Wasm uses cooperative pumping and the existing pending-work check. No browser-specific code changed.

`Horizon/Core/Tweening/Tween.cs` returns an already completed task for finished tweens and shares a completion source across remaining waiters. Rust supports explicit `on_complete` and `on_kill` callbacks. The test posts from completion and checks owner-thread resumption on the next engine tick. Automatic async continuation would require a shared completion future for finish and kill plus an executor scheduling the continuation on the simulation queue.

Focused verification under `manual-next/hostWake` on the C target used two jobs and disabled incremental compilation. The initial `native.log` retains the UI dependency E0282. After the owner fixed it, `cargo test --locked -p horizon --test host_scheduler` passed all eight native cases (`native-retry.log`). `cargo check --locked -p horizon --target wasm32-unknown-unknown --test host_scheduler` passed (`wasm-final.log`). The public engine tests exercise wake coalescing, in-flight suspension, resume, detached and cancelled workers, callback-free completion and tween posting. They use deterministic channel coordination with a manual engine tick. No live OS sleep or browser run is claimed. The matching `manual-next/hostWake.csv` has two exact and two partial mappings.
