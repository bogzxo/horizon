# Physics 2D C# Reference / Disposition (horizon-physics2d)

Scope: `crates/horizon-physics2d/**` only. No C# edits, no GPU execution/tests, no benches.

## Reviewed C# contracts
- `Horizon/Physics/2D/CharacterController2D.cs` + `Horizon.Tests/Physics/CharacterControllerTests.cs` (jump/coyote/buffer/landing/flush landing/grounded semantics).
- `Horizon.Tests/Physics/Pass1PhysicsImprovementsTests.cs` (fluid poured into thin-walled basin: count retained, no leaks, level in basin).
- `Horizon.Tests/Physics/Pass6PhysicsAndCoreTests.cs` (fluid dense-grid/hash pair-search determinism/boundedness).
- `Horizon/Physics/2D/Simulation/PhysicsParticleFeed.cs` + `PhysicsParticleSimulator2D.cs` (feed snapshot + particle sim bridge role).

## Dispositions / tests added
- `crates/horizon-physics2d/tests/physics2d_contracts.rs::jump_gives_upward_speed_coyote_and_buffer_match_csharp_contract`
  - Intended C# invariant: jump gives upward arc (`v^2/2g`) and lands flush on floor with jump/land events.
  - Old-behavior failure mode this guards: jump impulse/timing or grounded landing flush regression causing wrong apex/landing height or missing events.
  - Result: PASS (`cargo test --locked -p horizon-physics2d --all-features --no-fail-fast`, Dec 20 2026).
- `Horizon.Tests/Physics/Pass1PhysicsImprovementsTests.cs:18-81` and `crates/horizon-physics2d/tests/physics2d_gaps/fluid.rs` use six 100-drop grids starting at (470, -260) with 5 px spacing, 48 ticks between pours and 300 final ticks at 120 Hz. Both require at least 588 live and inside, a lowest center above -302 px and total height below 120 px. Dense-grid and pair-count assertions remain intact.
- `tests/physics2d_contracts.rs` adds a separate high-pour stress case. It releases ten drops every fourth tick from y = 180..219 then allows 600 more ticks after the 280-tick pour window. The retired assertion compared mean heights of the top and bottom fifths of the entire volume. Its 54.110718 px result measured depth. It also required the bottom fifth to hover over 20 px above the floor. Neither assertion came from Pass1.
- The high pour now compares the mean of the three highest centers in each of ten 23 px strips, about four diameters wide. Every strip must contain a floor layer within one diameter of the floor. Crest variation must stay below 10 px (under two layers), with over 20 px depth. The 588 threshold comes from the lower Pass1 fixture. Applying it to an emitter 320 px above the open rim incorrectly counts airborne misses as wall leaks. The open case retains its original minimum of 500 live and 450 in the central region. The full-height case requires all 600. Per-drop tags use low bits of the age multiplier (lifetimes above 999 seconds), which leave motion unchanged. Every emitted tag must appear, every entrant must stay inside and only a nonentrant beyond the floor edge and below the map removal boundary may disappear. A second test mirrors x about 525 px and limits common centroid drift to one radius. These are additional Rust stress criteria.
- Reviewed `Horizon/Physics/2D/Simulation/PhysicsFluidParticleGroup.cs` against `src/fluid.rs`. Both use f32 pixel coordinates, gravity in px/s squared, diameter-limited prediction, spread out to 1.5 diameters, close pairs below 1.15 diameters, six alternating projection passes, solid contacts every other pass including the last, and tangential friction scaled by dt. No separate viscosity term is applied in this path. C# uses reciprocal distance multiplication where Rust divides by the distance. The tests check aggregate physical behavior without assuming bit-identical trajectories. No bias or solver tuning was applied.
- `tests/physics2d_gaps/kinematic.rs` adds a leftward thin-wall sweep at negative coordinates to complement the rightward case. Side pushing extends the C# rider behavior.

## Code changes (production)
- `src/particle.rs`: added CPU `PhysicsParticleFeed2D` + `PhysicsParticleSimulator2D` (C# feed/sim role) with deterministic substep collision against static/dynamic shapes, radial impulses, and `horizon_particles::{ParticleState,ParticleInstance}` emission/draw bridge.
- `src/particle.rs`: kept/aligned opt-in `GpuPhysicsParticleBridge` to real `horizon-particles` GPU types (`GpuParticleSimulator`, `ParticleRenderer2D`, `ParticleBatchItem`) and world snapshot transform path (`render_to_view`/`render_batch`); GPU compute path uses simulator buffers directly with no per-frame CPU readback.
- `Cargo.toml`: `gpu-particles` feature enables `horizon-particles/graphics` + `horizon-graphics` (opt-in); default remains portable (`scene` default, no GPU required). No other crates changed.

## Historical runs before correcting the high-pour measurement
Env per-process: `$env:CARGO_TARGET_DIR='C:\Users\bogdan\AppData\Local\HorizonNativePhase1'; $env:CARGO_BUILD_JOBS='3'; $env:CARGO_INCREMENTAL='0'; $env:Path="$env:USERPROFILE\.cargo\bin;$env:Path"`, cwd `D:\Dev\bogdan\repos\bogzxo\horizon\horizon\rust`.
- `cargo test --locked -p horizon-physics2d --all-features --no-fail-fast` (CPU only): lib 49 passed/0 failed/0 ignored; `tests/reference_2d.rs` 41 passed/0 failed/0 ignored; `tests/physics2d_contracts.rs` 1 passed/1 failed (`fluid_poured_into_basin_keeps_count_and_level_csharp_contract`, spread 54.110718). Doc-tests 0.
- `cargo check --locked -p horizon-physics2d --tests --all-features --target wasm32-unknown-unknown`: PASS (`Finished dev profile`, exit 0). Warning only: unused `round` in `src/workloads.rs` (pre-existing/concurrent; not modified).

## Focused verification on 20 December 2026

The native all-features run with the revised geometry passed 7 library, 50 gap and 41 reference tests, including the unchanged Pass1 cases and the new leftward sweep. Eight opt-in cases remained ignored. The open pour failed the supplemental 588 threshold. Its first observed rightward miss crossed x = 640 at y = 16.37, well above the -140 rim. After adding per-drop accounting, the focused rerun of `cargo test --locked -p horizon-physics2d --all-features --test physics2d_contracts` passed all four cases. The locked all-features Wasm test-source check passed without warnings. The workload diagnostic now includes the round number.

| Pour | Live | Inside | Crest range (px) | Centroid offset (px) |
| --- | ---: | ---: | ---: | ---: |
| Open | 554 | 486 | 4.176 | -0.188 |
| Open mirrored | 549 | 487 | 7.549 | +0.329 |
| Enclosed | 600 | 600 | 5.947 | -0.744 |
| Enclosed mirrored | 600 | 600 | 7.409 | +0.247 |

The original untagged and tracked open measurements agree. The diagnostic run is in `host-lifecycle/physics-tracked2.log` under the C target. The final run additionally checks every spawn and the exact removal boundary. See `physics-final-contracts.log`, `physics-freeze-native.log` and `physics-final-wasm.log` in that directory.

## Remaining gaps / blockers
- GPU bridge signatures additive-only (`render_to_view`/`render_batch` added); existing signatures preserved for gameplay2d compatibility. No GPU execution.
- No C# edits; no perf/timing.
