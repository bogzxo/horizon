# Scene + SnapshotClock crosswalk (items 3,6) - DRAFT (do not apply without release)

Source review: `docs/coverage/crosswalk-review.md` items 3 and 6; C# tests under `horizon/Horizon.Tests/Core` (`Entity*.cs`, `SnapshotClockTests.cs`); Rust tests in `crates/horizon-scene/src/tests.rs`, `crates/horizon-scene/src/lifecycle_tests.rs`, `crates/horizon-core/tests/snapshot_clock_reference.rs`, and `crates/horizon-core/src/threading.rs`. No builds/run in this audit.

## Counts (actual source)
- Lifecycle C# `[Fact|Theory]`: 94 methods across 8 classes (BatchAdd 8, ChildReplacement 3, ComponentQuery 6, ComponentRemovalDuringUpdate 21, HierarchyLifecycleEdge 22, ParentOwnership 18, TickCapture 6, TickSafety 10). Crosswalk-review item 3 called out 71 methods in 4 classes; the full Entity* set is 94.
- SnapshotClock C# `[Fact]`: 13 methods.

CSV: `docs/coverage/crosswalk/scene-clock.csv` (one row per C# method).

## Correction (item 6, SnapshotClock)
The previous ledger incorrectly said "4 of 13 / pacing cases have no Rust test". Actual paired-body comparison shows all 13 C# `SnapshotClockTests` methods have name-matched Rust tests in `crates/horizon-core/tests/snapshot_clock_reference.rs` (deterministic injected 10 MHz ticks, no sleeps). The coverage doc `docs/coverage/snapshot-clock.md` already points to them.

Paired-body differences (assertions preserved where applicable):
- Steady/uncapped/refresh-rate/very-late-tick pacing: same assertion bounds (0.9..1.1 step window, <2% uncapped off, <0.1% still, <1% refresh off, 0 still at 60/144/240, late-tick step in `[0, real_delta*1.06]`). RNG differs (Rust SplitMix64 with same seeds 7/11/3 vs C# System.Random) but ranges/bounds unchanged.
- `Publishing_outside_of_a_capture_keeps_nothing`: C# also checks `Publish(null, 5)` (no Rust form because `&SnapshotClock` is required). Rust checks no-capture-open and post-end-capture publish rejected and value unchanged.
- `Drawing_and_simulating_at_once_never_sees_half_a_snapshot`: C# uses Stopwatch ticks/SpinWait/2000 frames+60s timeout; Rust uses Instant-nanos/`spin_loop`/2000 frames+60s timeout. Same assertions: no torn pair, no backwards/sequence mismatch, stable re-read after spin. Native-only in Rust (`#[cfg(not(target_arch = "wasm32"))]`).
- Latest/break/new/not-published cases: equivalent semantics via Rust `PresentationMode`/`Snapshot` API.

## High-signal lifecycle coverage
- Covered/partially covered in Rust scene tests: hierarchy enable/disable/init, old-handle recycling, queued add/remove order, nested setup before first update, cycle refusal, reparent/move/reorder semantics, destroy/detach cleanup, component add/remove/move, initialize ordering, active_changed pairing, panic cleanup, command flush order, after_fixed dedupe, draw order/counts, transform capture/blend/snap/reuse, require/get by world, subtree queries, warm buffer reuse.
- New Rust coverage (source present): `Context::get/require/sibling_component_infos()` during initialize (self excluded), sibling order, missing diagnostic, disabled sibling visibility, panic cleanup.

## Genuine missing / divergent production behavior (lifecycle)
1. **Context self-access during initialize**: Rust excludes currently executing component to avoid aliasing (`&mut self` active). C# `RequireComponent` can resolve attached siblings during Initialize; Rust provides safe sibling lookup but not self/world-wide component access from Context.
2. **Held render-frame object semantics**: C# held `RenderFrame` preserves children/components/poses across mutations (removed-after-capture-still-drawn etc.). Rust has transform snapshot capture/blend and draw_interpolated, but no equivalent held-frame component/entity visibility object. (Needs design; do not conflate with threading.)
3. **Subtree capability flags**: no Rust `HasSubtreePhysics/Capture` propagation API/tests.
4. **Threaded removal during initialization**: C# cross-thread removal test not portable; Rust World is single-threaded by design.
5. **C#-style per-case allocation assertions**: partial only (buffer-reuse test + entity_allocations.rs). 
6. **C# API-shape differences**: non-owning parent refs, AddEntities overloads, component ownership/move model, explicit interface dispatch/mixed C# interface cases, concurrent structural churn.

## Scoped existing verification (reported by runner, not run by this audit)
- `cargo test --locked -p horizon --all-features --test entity_allocations --test ui_allocations --test document_tabs --test sound_scene_integration --test content_workflows --test editor_tools_workflows --test runtime --test scene_replacement --no-fail-fast` passed **90 combined**.
- Log: `C:\Users\bogdan\AppData\Local\HorizonNativePhase1\phase1_combined_native2.log`.
- Treated as scoped integration evidence only (not SnapshotClock/entity-lifecycle proof).

## Proposed safe Rust follow-up (no implementation this assignment)
- **Held render-frame visibility snapshot (real unmet 2D capability):** add a small frame-capture handle in `horizon-scene` that freezes a draw-visible component list/transform snapshot for one acquired frame (or records per-entity/component draw eligibility for that frame) without exposing mutable aliasing. Nearest caller: `World::draw_interpolated` / engine render submission path that already captures transforms. Interface sketch: `World::capture_frame(alpha) -> FrameSnapshot` (opaque, read-only) and `World::draw_captured(frame, &mut T)` or equivalent; keep existing `capture_transforms/draw_interpolated` for compatibility.
- **Cross-owner needs:** renderer/engine owner must confirm where frame snapshot is stored (World-owned vs render thread local) and lifetime across `Scene::render`; no threading change required. Do not add multi-threaded world mutation.
- **Tests to run after implementation (scoped):** new targeted scene lifecycle tests for removed-after-capture-still-drawn / moved-after-capture-old-pose cases; then `cargo test --locked -p horizon-scene --lib`; `cargo check --locked -p horizon-scene --tests --target wasm32-unknown-unknown`; existing entity_allocations integration only if scene API affects it.