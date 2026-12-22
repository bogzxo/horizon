# 2D physics: C# to Rust coverage note

Scope: C# `Horizon/Physics/2D/` (`PhysicsWorld.cs`, `PhysicsQueries2D.cs`, `PhysicsBodyComponent2D.cs`, `CharacterController2D.cs`, `Joints2D.cs`, `Fixtures/*`, `Simulation/*`) and `Horizon.Tests` (`Physics2DUpgradeTests`, `Physics/*`, the physics cases of `Pass7CoreStartupPhysicsTests` and `Pass12HidlTileMapPhysicsTests`) against `crates/horizon-physics2d`. Excluded: 3D, ray tracing, Hex, HIDL v1.

Updated 2026-12-20 (second pass: kinematic push and riders, sensors, workloads). Source reading and Cargo type checks only. **No test, build, application, GPU run or benchmark was executed.** Nothing below is `verified`. No speed-up is claimed for any change. Performance changes are listed as changes of cost shape, not measured.

## Map

| C# | Rust | State |
| --- | --- | --- |
| `PhysicsWorld.UpdatePhysics` stages (radial forces, kinematic carry, dynamic X then Y with swept substeps, triggers, joints, dispatch, particles) | `src/world.rs` `PhysicsWorld::step` | implemented, same stage order and the same once-per-world step |
| `PhysicsQueries2D` `RecordContact`, `DispatchContactLifecycleEvents` | `world.rs` `ContactSet`, `mark_contact_pair`, `dispatch_contact_events` | implemented, order now defined (see below) |
| Raycast, overlaps, `OverlapsStatic` | `world.rs` `raycast*`, `overlap_*`, `overlaps_static` | implemented |
| `PhysicsStaticGrid` | `world.rs` `StaticGrid` (bodies), `src/map_index.rs` `MapIndex` (particles) | implemented |
| `CharacterController2D` | `src/character.rs` | implemented, one fix and `leave` |
| `Joints2D` | `src/joint.rs` | implemented, rest while a body is off |
| `PhysicsParticleGroup`, `PhysicsParticleSimulator2D`, `PhysicsParticleFeed` | `src/particle.rs` | implemented, map index |
| `PhysicsFluidParticleGroup` | `src/fluid.rs` | rewritten from the C# algorithm, see below |
| `PhysicsBodyComponent2D` as a scene component | `src/scene_integration.rs` `RigidBody2D`, `CharacterControllerComponent2D`, `PhysicsStep2D` | implemented, `active_changed` added |

## Changes in this pass

1. **Event order (bug).** The Rust world kept its contacts in a `HashMap`, so Enter, Stay and Exit events went out in an order that differed from one world to the next and from one run to the next. C# enumerates a `Dictionary` that is only ever added to within a step, which is insertion order. `ContactSet` (a `Vec` in recording order plus an index) restores that. Within a step: every Enter or Stay in the order the contact was first recorded (a pair is recorded A to B then B to A), then every Exit in the order the contact was recorded last step. `PhysicsWorld::contacts()` returns them in that order too.
2. **Switched off bodies.** C# never looked at `Enabled` in the world, a disabled component went on being simulated. New `PhysicsWorld::set_body_enabled` and `is_body_enabled`, `PhysicsBody::is_enabled`. A disabled body is not moved, is not in the static grid, collides with and triggers nothing, is not found by raycasts or overlaps, is not pushed by radial forces, is not a particle collider and rests its joints. It keeps place, speed and colliders. Its contacts end on the next step (the other side gets the Exit), and what it touches when it comes back is entered anew. This is a deliberate difference from C#.
3. **Scene lifetime.** `RigidBody2D` and `CharacterControllerComponent2D` implement `Component::active_changed` and call `set_body_enabled(active)`. An object that is disabled, or any ancestor of it (`World::hierarchy_enabled`), takes its body out of the simulation and back. `PhysicsWorld2D::sync_transforms` leaves a disabled body's object alone, so it can be moved while off. A dynamic body resumes from its own position and not from the object's moved transform. Moving it meanwhile means setting the body's position. The registered once-per-world step is untouched: components still only request it with `after_fixed::<PhysicsWorld2D>` and an explicit `PhysicsStep2D` still overrides the fallback. Note a world only steps while some enabled component requests it.
4. **Removing colliders.** New `PhysicsWorld::remove_collider` (C# fixture lists were plain lists). Removing a body or a collider leaves its contacts in last step's set, so the survivor is told Exit on the next step, once.
5. **Character.** C# `SteerFromTheSide` keeps a local `velocity` that the jump overwrites (`velocity.Y = JumpSpeed`) before the fall gravity and the fall limit read it. The Rust port read the pre-jump body velocity, so a coyote jump off a ledge, while falling, got the heavier fall gravity on its first tick. Fixed. New `CharacterController2D::leave` (C# `Leave`).
6. **Fluid.** The Rust fluid group was a short stand-in (one pass of pair separation over a `BTreeMap`, no flow, no map sweep, no body shove). `src/fluid.rs` ports the C# step: particles move no further than their size per step; close and spread-only pair lists from a flat grid (up to 65536 cells) or a hash fallback, with the five-cell half stencil; the settle pass that puts old overlaps apart a little at a time without speed; separation passes alternating direction, bodies every other pass with the 2 unit step and the shove speed, the map last; the sweep that puts a particle back at the face it came in by; the rule that the map always wins (a particle that would end inside or across a thin wall stays where it was unless it started inside); the squeeze and body-push speed limits; map friction; `flow` (speed averaged over 0.08 s); `max_life`; the lost-particle bounds. Defaults follow C# (6 iterations, spread 1, body push 0.3 limit 120). New `set_iterations`, `set_spread`, `set_body_push`, `set_body_push_limit`, `flow`, `last_step_used_dense_grid`, `last_pair_count`, `last_close_pair_count`. Differences kept on purpose: cells are sorted ascending inside a cell (C# counting sort fills descending), so pairs are listed in a different but fixed order, and the C# near mask is an exact box-distance test here.
7. **Particles against the map.** `ParticleGroup`, the fluid group and `PhysicsParticleSimulator2D` tested every particle against every static shape. `MapIndex` (32 unit cells, a shape is visited once from the first cell a query covers) gives `contains`, `is_near`, segment hit, and circle separation, and is kept between steps by the world (`particle_map`, rebuilt when `static_version` changes) and by the feed. The old path cloned every static shape each step. The public `step(statics, ...)` signatures are kept and build a map per call.
8. **Static grid query.** `StaticGrid::query` allocated and cleared a `Vec<bool>` the size of all entries per call. It now reports an entry from the first cell of the query it covers, same entries in the same order, no per-call allocation proportional to the map.

9. **Kinematic push, swept (extension, no C# original).** The live C# only carries riders. The Rust extra push tested the kinematic collider at where it began and where it ended, so a platform faster than the body is wide (or thin and quick) stepped over it and never pushed it. The push now samples the move (a sample is at most half the smaller extent of the two shapes, 16 samples at most), takes the first sample that touches, bisects the last gap eight times, and pushes the body the rest of the move from that contact (`first_sweep_contact`). A platform that starts flush against a body and moves into it counts. Two rectangles that only touch do not intersect, so that is the plain sweep. Circles and most mixed pairs count touching as intersecting, and for those the start is checked one sample back (`first_sweep_contact`). A platform that starts inside a body, or moves away from one, is no push.
10. **Kinematic push, scenery in the way (bug).** The push could end a body inside static scenery. `free_push_fraction` samples the push the same way and applies only the free part. A body already inside scenery is not moved. Scenery is the solid, not one way, enabled static colliders the body collides with by filter. The rest is a squeeze, as in C# kinematic bodies are never stopped, and is left to the dynamic step.
11. **Kinematic push, one step too far (bug).** A pushed body is given the platform's speed along the push, and the dynamic step then moved it by that speed again, so it ended about one platform step ahead of the platform (60 units at 3600 units a second). The distance of the move the dynamic step makes (speed after gravity and force, times the step) is taken off the push on the pushed axes. A squeezed body keeps its own velocity and is not compensated. Drag and the fall speed limit are not part of that compensation, so a body that has either set is left a little short of the platform, never inside it.
12. **Riders.** The carry probe looked 1.5 units straight down. It now looks 1.5 units along the pull on that body (world gravity times the body's gravity scale). Straight down gives the same probe as before. With no gravity (or a scale of 0) it still looks down, which is the C# behaviour and is not changed silently. A one way platform does not carry a body that passes through it (`passes_one_way`) or moves up (`velocity.y > 0`), the rule landing on one already follows (`LandsOn`), and before this a jumper was dragged along as it rose through the deck. A one way platform's top is still world up, whatever gravity is.
13. **Native workloads.** `src/workloads.rs`, tests that are `#[ignore]`d and print counts, checksums and times, see below. `FluidParticleGroup::set_pair_search(PairSearch::{Auto, DenseGrid, Hash})` (public, `Auto` is the old behaviour) forces a path so the two can be paired, and `PhysicsWorld::overlaps_static_linear` (test builds only) is the scan the static grid has to agree with.

14. **Shared GPU simulator.** `GpuPhysicsParticleBridge` (feature `gpu-particles`) keeps its `GpuParticleSimulator` in an `Arc`. `shared_simulator(&self) -> Arc<GpuParticleSimulator>` clones it, `simulator(&self) -> &GpuParticleSimulator` is unchanged. Everything the simulator does takes `&self` and the bridge's own mutable state (collision pipeline, shape and segment buffers, bind group, renderer) is not part of what is shared, so no mutation blocks sharing. A renderer or feed given the handle uses the bridge's own pool and instance buffers and the same `id()` (`ParticleRenderer2D` keys its bind group on that id), so there is one simulation and no readback per frame. New `device_matches(&GraphicsDevice)` and `replace_device(&mut self, GraphicsDevice) -> Result<Arc<GpuParticleSimulator>>`: a new device gives a new simulator (new `id`, buffers, collision pipeline), same capacity, no cached static shapes, no renderer, and the GPU particles are not carried over (upload them again from the CPU states). Handles taken earlier keep the old simulator and device, so a holder swaps in the returned one and can tell by `id()`. If creation fails the bridge is left as it was. `render` used to rebuild its renderer only when the format changed, it now also does when the device does. Regression source `tests/gpu_shared_simulator.rs` (feature `gpu-particles`): signatures compiled on native and wasm, and three device tests, `#[ignore]`d and gated on `HORIZON_GPU_TEST=1` like the one in `horizon-particles` (same allocation, id and buffers and owner counts, uploads and the collision pass seen through the handle, device replacement). Not run.

## Sensors on static and kinematic bodies: decision

A Sensor collider on a static or kinematic body does not fire. This is a limit of the C# contract kept as it is, not a bug. Evidence: in `PhysicsWorld.UpdatePhysics` the trigger loop sits inside the per-dynamic-body loop and tests that body's own `KinematicFixtures` against the solid fixtures of statics, kinematics and dynamics. Every use of `kinematic: true` fixtures in `Horizon`, `Horizon.Tests`, `Fighter2D` and `dusk` (character feet, hurtbox, hitbox, feet, the `Physics2DUpgradeTests` mover, `OneWayPlatformTests`) is on a dynamic body. Nothing puts one on a static or kinematic body, and `DrawBody` drawing their fixtures does not make them triggers. Making them fire would add pairs the engine ignores on purpose (every static sensor against every dynamic body), so it is not done. A zone that has to trigger is a dynamic body with `gravity_scale` 0 that is not moved. Pinned by `kinematic.rs` (a sensor on a dynamic body fires against a solid wall, a sensor on a static body and one on a kinematic body never do and are not solid).

## Gravity direction: decision

Non-down gravity is part of the C# contract (`MaxFallSpeed` and `CharacterController2D` say it points "whichever way the world has it"), so the down-only carry probe was a bug and is fixed (item 12). One way platforms keep a world-up top, as in C#, where `LandsOn` compares y.

## C# behaviour checked and found the same

Kinematic carry (probe 1.5 away, below with gravity pointing down as in C#), swept bounce and friction, `StopsFlush` and `ContinuousCollision` (halving six times, at most 8 substeps), `BodiesPush` shove, one-way tolerance 1, trigger evaluation only for a body's own Sensor colliders against solid colliders of the others, layer, mask and group filter, bounce cut-off. The Rust kinematic stage also pushes a dynamic body that a moving solid kinematic body sweeps into (the live C# carries riders only), see items 9 to 11. Kinematic Y contacts honour `one_way`, C# does not check it on that axis. Both are intentional extensions. All C# thresholds are kept (probe 1.5, one way tolerance 1, six halvings and 8 substeps of continuous collision, the close-pair and spread constants of the fluid).

## Regression sources

`tests/physics2d_gaps.rs` (entry, uses `reference_2d/common.rs`) and `tests/physics2d_gaps/`:

| File | C# reference | What it guards |
| --- | --- | --- |
| `contact_order.rs` | `PhysicsQueries2D.DispatchContactLifecycleEvents` | same events in the same order across worlds, pair order, exits after enters and stays |
| `lifetime.rs` | `RemoveBody`, fixture lists, `Enabled` | removal exits, collider removal, disabled body stays and resumes, disabled wall, queries and triggers, joints, radial force, stale handles |
| `character.rs` | `CharacterController2D.SteerFromTheSide`, `Leave` | coyote jump while falling, leaving |
| `fluid.rs` | `Pass1PhysicsImprovementsTests` (both basins), `Pass6PhysicsAndCoreTests` (dense grid, hash fallback) | containment, level surface, zero tunnelling, determinism, hash fallback, flow |
| `kinematic.rs` | none (extension), `IsStandingOnBody`, `RectanglePhysicsFixture.TestIntersection`, `LandsOn`, `Collision_and_Trigger_Enter_Stay_Exit_events_fire_accurately` | side push keeps the body touching, a platform faster than the body is wide, a platform moving down, never ends in scenery, thin scenery, one way not pushing, one way carry (standing, rising, dropping through), solid carry, exact-flush rider (solid, one way, circle parity), gravity sideways, up, none and a flipped scale, disabled platform and box, filtered pair, the sensor limit with its control |
| `tests/gpu_shared_simulator.rs` (feature `gpu-particles`) | none | shared simulator handle, ids, buffers, owner counts, uploads and collision pass through the handle, device replacement |
| `scene_lifetime.rs` (feature `scene`) | `Entity.Enabled` | disabled object and parent, one step per tick, events while off, destroy while off |
| `src/map_index.rs` unit tests | `Pass7CoreStartupPhysicsTests` (rectangle fast path, multi-cell dedupe, separate circle, segment hit), `Pass6` (near mask) | map index |

Existing sources under `tests/reference_2d/` (another agent's) cover body gravity, character, one-way, `Physics2DUpgradeTests`, fixtures, static contacts and determinism and were not edited. Not ported: `Pass1` `Crouched_3D_character...` and `CollisionWorld3D...` (3D), `Pass6` tween, snapshot clock and audio cases (not physics), `Pass7` audio, input, language server and AOT cases, `Pass12` HIDL, tile occlusion and audio cases. `PhysicsWorld_clears_touched_static_fixtures_sparsely_after_contact_ends` and the static grid refresh case are already in `reference_2d/static_contacts.rs`.

## Phase 1 runtime baseline: physics2d rows (2026-12-20)

Source: `target/astra-integration/native-baseline/all-failures.tsv` and `all.log` (`cargo test --workspace --all-features --no-fail-fast`). Three rows of `horizon-physics2d`, all in `tests/physics2d_gaps.rs`, the first real run of tests written without being run. In all three the engine behaved as the C# does and the test fixture was wrong. No solver code changed. No assertion was removed, and none was made weaker without evidence (the fluid one is replaced by stronger ones, below).

| Failure | Cause | Evidence | Fix |
| --- | --- | --- | --- |
| `contact_order::exits_follow_the_enters_and_stays_of_the_step` (`phases[..first_exit]` had no Stay) | The three boxes did not stop flush. A body that does not stop flush is held where it was while blocked and so hovers a little above the floor. It drops back a step later, which makes it touch only every other step. All three boxes exited, none stayed. Same in C# (a blocked body is put back where it was unless `StopsFlush`). Debug print of the events: warm step `[Enter x3 pairs]`, next step `[Exit x3 pairs]` | event dump | The test sets `stops_flush` on the boxes (a resting body in C# does the same, `Friction_and_Joints2D_behave_as_expected` sets `StopsFlush = true`). The order assertions are unchanged, the Stay one now has something to find |
| `kinematic::a_pushed_box_never_ends_inside_scenery` (`-203.55` not in `29..=30.01`) | The box bounced off the scenery at the default restitution 0.3 (C#: `Restitution { get; set; } = 0.3f`) at -180, was driven into the platform again, bounced off the scenery at -250 and, with no gravity or drag, kept going left. The per tick assertion (never inside scenery) held for every one of the 60 ticks. Trace: x 12, 20.0, 29.97 (v -180), 29.97 (v 834), 29.97 (v -250), 25.8, ... | per tick print of position and velocity | The box has restitution 0, as in the other push tests. The final bound is unchanged |
| `fluid::flow_is_the_averaged_speed_and_a_pool_lies_as_good_as_still` (busiest `108.47` against 30) | The 30 was written with no C# number behind it (C# has no test of `Flow` values, only the doc comment). 40 particles of diameter 6 are 240 wide in a basin 230 wide inside, so they cannot lie in one layer. Two stand on the row and are nudged up by the spread and put back down every step (the nudge is not counted as speed and being put back is, in `Settle` and the last stage, both read side by side with the C# and the same), a steady -107 with the position still. The same is seen in a 600 pour, median 22, p99 161 (C# basin of `Pass1`). The solver is not in question, the claim was | `flow`, position and velocity of every particle for 60 steps; stats of pours of 600, 300, 100, 60, 40 and 20 | Two counts. 20 (a row that fits, room to spread): busiest under 30 as before, and median under 7.5 (a tenth of a diameter over `FLOW_TIME`). 40 (squeezed): median under 7.5. Both: what falls shows, median downward flow over 60 after 0.15 s. Initial flow equals the velocity let go at (kept) |

Gallery `jump reaches peak and lands` (`target/web-evidence/verified/checks-report.json`, `check-physics`, 16 of 17): not a solver defect. The hero stands on a floor with its top at -300 and a held jump of speed 215 under gravity 1200 rises `215^2 / 2400 = 19.3` (a little over at 1/120 s), peak about -280. The check wants `-290 + 0.3 * 215^2 / 1200 = -278.4`, counted from -290 where the hero is put and not from the floor, so it cannot be met. The C# original has the same expression and passes only because its `top` starts at `0.0f`, above any y on that floor, which the gallery's `NEG_INFINITY` start does not. From the floor the 60% bar is `-300 + 0.3 * 215^2 / 1200 = -288.4`. Pinned by `character::a_held_jump_from_the_floor_rises_as_far_as_its_speed_says_and_lands` (peak between -288.4 and -278.7, lands flush at -300). The samples owner is correcting the threshold.

Runs (shared target `C:\Users\bogdan\AppData\Local\HorizonNativePhase1`, `CARGO_BUILD_JOBS=3`, `CARGO_INCREMENTAL=0`, from `horizon/rust`):

```
cargo test -p horizon-physics2d --test physics2d_gaps --test reference_2d --lib
```

| Suite | Result |
| --- | --- |
| `physics2d_gaps` | 49 passed, 0 failed (was 45 of 48, one test added) |
| `reference_2d` | 41 passed, 0 failed |
| lib unit tests | 7 passed, 5 ignored (the opt-in workloads, not run) |

Wasm: `cargo check -p horizon-physics2d --lib --tests --all-features --target wasm32-unknown-unknown` and the same with `--no-default-features`, both PASS after the test edits (shared target, no warnings in the crate). Not run: `gpu_shared_simulator` device tests (ignored, need a GPU), the workloads (ignored, asked not to). Remaining failures of this crate: none known.

## Native workloads (opt in, never run by this pass)

The release protocol (2 warmups, 9 rounds, the two sides swapping first place every round, min, median and max of each side and of the per-round ratio, the asymmetries), the built executables with their hashes and the script that runs them without Cargo are in [simulation-workloads.md](simulation-workloads.md). The three paired tests and the two-worlds test follow it now: `HORIZON_WORKLOAD_WARMUPS` (2) and `HORIZON_WORKLOAD_ROUNDS` (9, was 1). Built in release, not run.

`src/workloads.rs`, `#[cfg(test)]` in the lib, every test `#[ignore]`d. Fixed seeds and sizes, so counts and checksums are the same on every run of the same source. Each pair builds the scene twice, checks the two sides agree to the last bit, and prints a line of counts and checksums and the time of each side. The times are measurements of that run and carry no claim. `HORIZON_WORKLOAD_ROUNDS=n` repeats the timed sides (the paired tests alternate which side goes first).

| Test | Pair | Inputs | Checked |
| --- | --- | --- | --- |
| `fluid_dense_grid_against_hash` | `PairSearch::DenseGrid` against `PairSearch::Hash` | the same jittered block of about 2000 particles poured into a basin with a moving disc, 180 steps | live count, pair and close-pair totals, FNV-1a of every position, velocity, life and flow. Also that every dense step used the grid and no hash step did. Both paths list the same pairs in the same order, so they must agree exactly |
| `map_index_against_every_shape` | `MapIndex::contains` and `segment_hit` against every shape through `shape_contains_point` and `raycast_shape` | 800 rectangles and circles, 20000 points, 8000 segments | checksum of every answer (the hit distance, not the face, so an exact tie cannot differ) |
| `static_grid_against_every_static_body` | `PhysicsWorld::overlaps_static` against `overlaps_static_linear` | 600 static bodies, every seventh switched off, 30000 box queries | checksum of every answer |
| `body_statistics_are_the_same_in_two_worlds` | two worlds of one scene | 150 boxes and discs poured into a basin, a platform sweeping the floor and back, 300 steps | body count, contacts at the end, enter, stay and exit totals, FNV-1a of every position and velocity, equal across worlds and rounds |
| `fluid_pair_statistics_are_the_same_in_two_groups` | two groups of one pour with `Auto` | as the first | pair totals and checksum, printed for later runs to be compared with |

Command (from `horizon/rust`, Cargo bin first on PATH), to be run only when execution is authorised:

```
cargo test -p horizon-physics2d --lib --release workloads:: -- --ignored --nocapture --test-threads=1
```

## Checks run

(Latest pass. `horizon-graphics` was briefly broken by another owner's edit mid-pass and recovered without a change of mine. The event comparison in `determinism.rs` now also asserts the events come out in the same order, not only as the same set, as the contact order is defined.)

| Command | Result |
| --- | --- |
| `cargo check -p horizon-physics2d --lib --tests --no-default-features` (native) | PASS. `tests/reference_2d/determinism.rs` imported `PhysicsWorld2D` (feature `scene`), now only that import and the one case that uses it (`the_events_of_every_step_of_a_frame_arrive_in_step_order`) are `#[cfg(feature = "scene")]`, no test removed. The determinism, order and slot cases run everywhere |
| `cargo check -p horizon-physics2d --lib --tests --no-default-features --target wasm32-unknown-unknown` | PASS |
| `cargo check -p horizon-physics2d --lib --tests --all-features` (native and `--target wasm32-unknown-unknown`) | PASS both |
| `cargo check -p horizon-physics2d --lib --tests --features gpu-particles` (native and wasm) | PASS both |
| `cargo check -p horizon-physics2d --lib --tests --no-default-features --features gpu-particles` (native and wasm) | PASS both, after the last edit |

First pass. From `horizon/rust`, user Cargo bin directory first on PATH. rustfmt: `rustfmt --edition 2024 --config skip_children=true` on the touched files of `horizon-physics2d` only, clean.

| Command | Result |
| --- | --- |
| `cargo check -p horizon-physics2d --lib --all-features` | PASS (run after the world, character and scene edits and before the fluid rewrite, the `--tests` row below is the final state) |
| `cargo check -p horizon-physics2d --lib --tests --all-features` | PASS, no warnings in `horizon-physics2d`, includes the new test sources and unit tests |
| `cargo check -p horizon-physics2d --lib --tests --all-features --target wasm32-unknown-unknown` | PASS |
| `cargo check -p horizon-tilemap --all-features --lib` (dependent) | PASS |
| `cargo check -p horizon --all-features --lib` (dependent) | blocked by `horizon-graphics/src/font.rs:1349` and `:1375` E0063 `joined`, another owner's edit in progress, not touched |

Mid-pass `horizon-graphics` was also briefly missing `effects/gaussian.rs`. It recovered without a change of mine.

## Residual gaps

- Everything above is unrun. In particular the fluid port was written from the C# source with no run, so the basin, tunnelling and level-surface cases are the first thing to execute when verification is authorised. Their thresholds are the C# ones.
- A sensor on a static or kinematic body never fires, a decision above, not a defect.
- Exact-flush rider, reviewed against C# and found not to be a bug. `IsStandingOnBody` wants no overlap now and an overlap at the probe, and `RectanglePhysicsFixture.TestIntersection` compares strictly, so a rectangle resting exactly on a platform is carried, in C# and in Rust (`shapes_intersect` rectangle against rectangle is strict too). A circle (`<=` in both) that only touches counts as overlapping and is not carried until it has a gap, also the same in both, so it is kept. Pinned by `kinematic.rs`: flush box on a solid platform and on a one way deck are carried, a flush circle is not (parity). Unrun.
- The squeeze (a pushed body between a platform and scenery) is left to the dynamic step, which holds the body where it is while the platform overlaps it. There is no crush and no depenetration, as in C#.
- The push compensation counts gravity and force but not drag or the fall limit, see item 11.
- The kinematic tests, the sweep helpers and the workloads were written from the source and type checked only. The expected numbers in `kinematic.rs` (platform end positions, 0.05 and 0.5 gaps) come from working the sweep by hand, so a failure there is as likely to be a wrong expectation as a wrong sweep.
- Continuous collision is the C# substepping (half the smallest extent per substep, at most 8), so a body faster than that against a wall thinner than its substep can still tunnel, as in C#.
- Contact events go to the body of each pair, by body pair and not by collider pair (C# `ContactPairKey`). A second collider of the same body pair does not give its own Enter.
- `remove_body` and `set_body_enabled(false)` report the Exit on the next step, not at once, and a world that nothing steps does not report it.
- Handle slot search (`alloc_*_handle`) is a linear scan, and the step clones bodies and colliders per body. Both are cost shapes worth measuring before touching.
- `PhysicsParticleSimulator2D` rebuilds nothing per tick now but still tests dynamic shapes linearly.
- The GPU particle bridge (collision pass, shared simulator, device replacement) is only type checked, never run on a device. After `replace_device` the old simulator stays alive for as long as a holder keeps its handle.
