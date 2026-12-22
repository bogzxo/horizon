# SnapshotClock coverage (C# reference -> Rust)

Reference: `horizon/Horizon/Core/Threading/SnapshotClock.cs` and `Horizon.Tests/Core/SnapshotClockTests.cs` behavior/intent.

Rust test: `crates/horizon-core/tests/snapshot_clock_reference.rs` (13 cases, one per C# method name).

| C# method | Rust test |
|---|---|
| `Before_the_first_publish_a_frame_has_nothing_to_draw` | same |
| `A_frame_holds_the_newest_snapshot_and_the_one_before_it` | same |
| `Latest_shows_the_newest_snapshot_as_it_is` | same |
| `The_slots_a_frame_holds_are_never_written_to` | same |
| `Steady_ticks_are_shown_at_a_steady_pace` | same |
| `Uncapped_frames_are_paced_evenly_however_late_the_ticks_come` | same |
| `Frames_at_a_refresh_rate_are_paced_evenly_however_late_the_ticks_come` | same (60/144/240 Hz) |
| `A_tick_that_is_very_late_is_waited_for_and_never_jumped_to` | same |
| `A_break_is_not_blended_across` | same |
| `Something_that_is_new_is_shown_as_it_is` | same |
| `Something_that_was_not_published_is_not_there` | same |
| `Publishing_outside_of_a_capture_keeps_nothing` | same (null-clock case has no Rust form; no-capture/end-capture covered) |
| `Drawing_and_simulating_at_once_never_sees_half_a_snapshot` | same (native-only, two real threads) |

Notes:
- Deterministic injected clock ticks (10 MHz, 120 Hz tick); no sleeps.
- Settle: pacing/error judgements skip first ~120 ticks (1s).
- Threaded case: bounded sample/60s timeout, joins threads, asserts no torn/backward/sequence-mismatch and stable re-read.
- Hot-path allocation counting not automated (workspace forbids unsafe global allocator); verified by inspection.
