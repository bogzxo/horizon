# Simulation workloads: release paired CPU checks

Owner of the workloads and the script: the physics2d pass. Updated 2026-12-20.

**Status: built, not run.** Both test executables are built in release on the shared C target and recorded in a manifest. No workload has been run since this protocol was written, so this note has no timing and claims no speed-up. The numbers a later run prints are what that run measured on that machine and nothing more.

## What is compared

There are six paired timings. Five are in `horizon-physics2d` and one is in `horizon-tilemap`. A pair is one scene run through two code paths that have to give the same answer. The timing only counts when the answers are equal, and that is checked on every round, timed or not.

| Workload | First side | Second side | Scene | Equivalence check (every round) |
| --- | --- | --- | --- | --- |
| `fluid_dense_grid_against_hash` | `PairSearch::DenseGrid` | `PairSearch::Hash` | about 2000 particles poured into a basin with a moving disc, 180 steps | FNV-1a of every position, velocity, life and flow, plus live count, pair and close-pair totals. The dense run must have used the grid on every step, the hash run on none |
| `map_index_against_every_shape` | `MapIndex::contains` and `segment_hit` | every shape through `shape_contains_point` and `raycast_shape` | 800 shapes, 20000 points, 8000 segments | FNV-1a of every answer (the hit distance, not the face) |
| `static_grid_against_every_static_body` | `PhysicsWorld::overlaps_static` (grid) | `overlaps_static_linear` (scan, test builds only) | 600 static bodies, every seventh switched off, 30000 box queries | FNV-1a of every answer |
| `body_statistics_are_the_same_in_two_worlds` | world a | world b, the same code | 150 bodies, a sweeping platform, 300 steps | checksum, contact count and event totals equal across worlds and rounds |
| `fluid_pair_statistics_are_the_same_in_two_groups` | group a | group b, `Auto` | as the first | pair totals and checksum. Not timed |
| `owned_against_borrowed_resolution_of_the_town` (tilemap) | owned: `get_tile_resolved` and `resolve_tile_at_time` | borrowed: `get_cell_ref` and `tile_ref_at_time` | the real `Horizon.Testing/Assets/examples/checks/tilemap/town.tmx`, every cell of every tile layer, 2000 passes a round, the clock moving so animated tiles change frame | FNV-1a of gid, flips, image path, source rectangle, size and offset of every cell. The ordinary test `the_two_ways_see_the_same_tiles` also checks this over 120 passes and was run once, it passed |

`body_statistics_are_the_same_in_two_worlds` is not a comparison of two paths. Both sides are the same code, so its per-round ratio is the noise floor of a pair on that machine. The other ratios are read against it: a ratio inside the spread seen there says nothing.

`fluid_pair_statistics_are_the_same_in_two_groups` prints counts and a checksum and takes no part in the timing statistics.

## Protocol, declared before any run

The parameters are fixed here and passed by the script through environment variables, so the tests do not choose them at run time. The defaults in the test sources are the same numbers.

- **Warmups:** 2 untimed runs of each side, in the order first then second, before the first timed round. At most 10. For the tilemap workload a warmup is a full 2000-pass run, so what is warm is what is timed.
- **Rounds:** 9 timed rounds of each pair, 1 to 99.
- **Order:** balanced by alternation. The first side goes first in even rounds (0, 2, 4, 6, 8), the second side in odd rounds. With 9 rounds the first side leads 5 times and the second 4, and the report prints those counts. Nine is odd on purpose: a tie in the median is impossible.
- **Equivalence:** the two sides must produce equal checksums on every warmup (tilemap) and every round. A mismatch fails the test and its times are not reported.
- **Statistics reported, per workload:** the minimum, median and maximum of each side in milliseconds, and the minimum, median and maximum of the per-round ratio second over first. A ratio above 1 means the first side was quicker in that round. For the tilemap pair the first side is `owned`, so the ratio is owned over borrowed. No mean, and no outlier is dropped. The headline is the median of the ratio, and the min and max next to it are what says whether it can be trusted.
- **Reading a result:** the median ratio is only meaningful when it is outside the min to max spread of the noise-floor row (`bodies, one scene twice`). A ratio of a pair that overlaps that spread is reported as no measured difference.
- **Output lines:** every statistic line starts with `stat `, so the script keeps them in the summary.
- **Process:** one test executable at a time, `--test-threads=1`, no other workload alongside, nothing else of this task started during the run. Each executable is bounded by a timeout and is killed at the limit, and only the process the script started.

## Asymmetries, disclosed

1. **The two sides do different work on purpose.** Each pair compares a fast path with a plain reference that is the oracle. The result says how much the fast path saves on this scene. It does not say how the fast path compares with another implementation.
2. **`overlaps_static_linear` exists only in test builds.** The scan side of the static pair is test code, not a shipped function. It reads the same colliders the grid does.
3. **Ordering effects are balanced, not removed.** Alternating the order cancels a constant first-runner or cache-warm effect over an even number of rounds. With 9 rounds one side leads once more. A warm-cache effect that is larger than the alternation can hide is not excluded, and the min to max spread shows it.
4. **Scene state is rebuilt per run for the fluid and body pairs.** Building the scene is inside neither the timed region nor the checksum for the fluid pair, since `run_fluid` times only the step loop. `run_bodies` times its step loop only. The map-index build and the world setup are outside the timed region too.
5. **The map index and static grid sides are timed over a whole query list,** so one round is a total, not a per-query time. They include the checksum folding, which is done by both sides in the same way.
6. **One scene size each.** Sizes are fixed by the tests. A speed-up at 2000 particles or 20 by 12 tiles says nothing about 20000 or a large map. `town.tmx` is a small map (20 by 12 cells), so a pass is about a thousand cells, and a tilemap round is short compared with the others.
7. **Release builds without the graphics features.** Both executables are built with `--no-default-features`: `horizon-physics2d` without `scene` and `horizon-tilemap` without `graphics`. Neither workload touches a GPU, a window or a renderer, and the library code the workloads call is the same with or without those features. This keeps wgpu out of the build. A build with default features is a different binary and was not built.
8. **Workspace profile.** The workspace builds with `debug = 0` and whatever `[profile.release]` the workspace declares. The build environment is `CARGO_INCREMENTAL=0` and 3 jobs. The result is for that profile only.
9. **The tilemap executable reads `town.tmx` from the source tree** through a path baked into the test at compile time, so the repository must be at the same place on D: when it runs. The file is a few kilobytes and is read once, before the timed region.
10. **Machine state.** One machine, a shared desktop. The script checks that no cargo, rustc, linker or example process is running when it starts, and refuses otherwise. It cannot see browsers, antivirus or other users, so the summary names that the machine was only quiet as far as that check goes.
11. **No GPU workload here.** `GpuPhysicsParticleBridge` and the GPU simulator are not part of this pass.

## What was built, and where

All on the shared C target `C:\Users\bogdan\AppData\Local\HorizonNativePhase1`, `CARGO_BUILD_JOBS=3`, `CARGO_INCREMENTAL=0`. Nothing was built on D:. The workload source was changed in this pass only in `crates/horizon-physics2d/src/workloads.rs` and `crates/horizon-tilemap/tests/resolve_paths_workload.rs` (protocol and statistics, no production code).

| Crate | Executable | SHA-256 | Size |
| --- | --- | --- | --- |
| horizon-physics2d (lib tests) | `C:\Users\bogdan\AppData\Local\HorizonNativePhase1\release\build\horizon-physics2d\0ff4c036b78b820a\out\horizon_physics2d-0ff4c036b78b820a.exe` | `62c9a861db2a54fe43bb19fc61c71a255df7159c1c456ffbb2c8ed6b03542980` | 978944 |
| horizon-tilemap (`resolve_paths_workload`) | `C:\Users\bogdan\AppData\Local\HorizonNativePhase1\release\build\horizon-tilemap\ea802e9958f6e157\out\resolve_paths_workload-ea802e9958f6e157.exe` | `dcf1f999c063897a880c2f6b2c4cfb1f1e9e4dd1daf43542381a83007cbe26cb` | 1061888 |

The same paths, hashes and build times are in `C:\Users\bogdan\AppData\Local\HorizonNativePhase1\measure-simulation\manifest.json`. The script checks the hash before it runs an executable and stops if it differs. If any source file of either crate, `Cargo.toml` or `Cargo.lock` is newer than its executable, the hashes in this table are stale and `-Mode Build` rebuilds that target. A second `-Mode Build` call on the warm target made no cargo call.

## Commands

From `D:\Dev\bogdan\repos\bogzxo\horizon\horizon\rust`, in PowerShell.

```powershell
# Print what would be done. Builds and runs nothing.
.\scripts\measure-simulation.ps1 -Mode Plan

# Build only (already done, a second call is a no-op on a warm target). Runs nothing.
.\scripts\measure-simulation.ps1 -Mode Build

# The timing run. Only inside a reserved performance window. Cargo is not used.
.\scripts\measure-simulation.ps1 -Mode Run -Window "<the reserved window>"
```

`-Mode Run` sets `HORIZON_WORKLOAD_WARMUPS=2`, `HORIZON_WORKLOAD_ROUNDS=9` and `HORIZON_WORKLOAD_PASSES=2000` (the `-Warmups`, `-Rounds` and `-Passes` parameters change them) and runs, one after the other:

```powershell
$env:HORIZON_WORKLOAD_WARMUPS='2'; $env:HORIZON_WORKLOAD_ROUNDS='9'; $env:HORIZON_WORKLOAD_PASSES='2000'
& '<physics2d exe>' 'workloads::' --ignored --nocapture --test-threads=1
& '<tilemap exe>' --ignored --nocapture --test-threads=1
```

The same without the script is the direct call above with the paths from the table. With Cargo, as the older note did, it is `cargo test -p horizon-physics2d --lib --release workloads:: -- --ignored --nocapture --test-threads=1` and `cargo test -p horizon-tilemap --release --test resolve_paths_workload -- --ignored --nocapture`, which needs the target lock and may build first, so the script is the way to run in a window.

Output goes to `C:\Users\bogdan\AppData\Local\HorizonNativePhase1\measure-simulation`: `run-<crate>-<stamp>.txt` (full output), `run-<crate>-<stamp>.err.txt` and `summary-<stamp>.txt` (the `stat ` lines, exit codes, hashes, window label and whether the machine was quiet).

## Owner requirements for a run

- A reserved performance window, named in `-Window`. The script refuses to run without it.
- No cargo, rustc, linker, rustfmt, `gallery2d` or `gameplay2d` process running at the start, and no builds, tests, GUI or diagnostics started by any agent until the script finishes. The script exits with a message if it sees one.
- The shared checkout at `D:\Dev\bogdan\repos\bogzxo\horizon\horizon\rust` unchanged in the two workload sources and the crates they use. The executables are what run, so a source edit after the build is not measured, and a rebuild during the window would change the hashes.
- `Horizon.Testing/Assets/examples/checks/tilemap/town.tmx` and `tiles.tsx` in place on D: (read once).
- Free space on C: for logs. The output is a few tens of kilobytes. Nothing goes to D:.
- No keyboard or mouse automation and no window: the script starts console processes only.

## Duration estimate (not measured)

An estimate from the sizes, to size the window and not a result. The script's timeouts are the bound.

- **Tilemap:** about a thousand cells a pass, 2000 passes, so about 2 million cell visits a side per run. At a few hundred nanoseconds for the owned side that is well under a second per side. 2 warmups and 9 rounds are 11 runs of each side, so roughly 10 to 30 seconds.
- **Physics2d:** the fluid pair steps about 2000 particles for 180 steps, the scan sides test 800 shapes against 28000 queries. Each run is expected to be a fraction of a second to a few seconds, so about 11 runs of two sides in each of three pairs, plus 11 runs of two worlds for the noise floor: roughly one to three minutes.
- **Total:** 1 to 4 minutes of run time, 5 minutes with the script's overhead, checks and hashing. A window of 5 minutes covers it. Each executable is killed after 600 seconds (`-TimeoutSec`), so the hard upper bound is 20 minutes, and a run that is still going after 5 minutes is already past the estimate and should be treated as a finding. If a window of 3 minutes is all there is, run `-Only tilemap` first (about half a minute) and `-Only physics2d` after.
