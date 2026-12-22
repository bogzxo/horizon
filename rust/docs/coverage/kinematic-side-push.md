# Kinematic side-push / rider / one-way / trigger (C# reference mapping)

Scope: documentation only. No production/test/script/manifest changes.

## Sources (C#)
- `Horizon/Physics/2D/PhysicsWorld.cs`
  - kinematic move carries riders detected by `IsStandingOnBody` (probe 1.5 units down; requires no overlap at current position and overlap at probed position).
  - X-axis resolution skips one-way fixtures (`if (otherFixture.OneWay) continue;`) for static/kinematic collision resolution.
  - Y-axis one-way landing uses `LandsOn(...)` (rejects `PassesOneWay` / upward velocity cases as applicable).
  - sensor/trigger checks are run for dynamic-body sensor fixtures; static/kinematic bodies are not trigger zones.
- `Horizon.Tests/Physics/OneWayPlatformTests.cs` (one-way platform behavior: land from above, jump through upward, side pass-through, drop-through).

## Rust evidence (scoped)
- See `docs/coverage/physics-reference.md` (latest scoped run): `cargo test --locked -p horizon-physics2d --all-features --no-fail-fast` passed for lib 49/49 and `tests/reference_2d.rs` 41/41 (CPU only); `tests/physics2d_gaps/kinematic.rs` is part of the crate test suite pass context (negative-direction sweep test present). Wasm32 all-features test-source check passed (`--target wasm32-unknown-unknown`, exit 0).
- Negative direction covered by Rust extension test: `a_thin_wall_sweeps_left_through_negative_coordinates` (`crates/horizon-physics2d/tests/physics2d_gaps/kinematic.rs`).

## Mapping (C# contract vs Rust coverage)

| C#-derived contract / behavior | C# reference | Rust test coverage | Notes |
|---|---|---|---|
| Rider carried when standing on moving kinematic/platform (standing probe) | `PhysicsWorld.IsStandingOnBody` + kinematic carry path | `a_box_standing_on_a_solid_platform_is_carried`, `a_box_standing_on_a_one_way_platform_is_carried` | Covered. |
| Flush/exact-contact rider carry (touching but not overlapping counts as standing by probe) | `IsStandingOnBody` uses strict overlap test | `a_box_placed_exactly_flush_on_a_platform_is_carried`, `a_box_placed_exactly_flush_on_a_one_way_platform_is_carried` | Covered. |
| Jumping up through one-way platform is not carried/landed | OneWay/`LandsOn` + one-way tests | `a_box_jumping_up_through_a_one_way_platform_is_not_carried` | Covered. |
| Intentional drop-through (`PassesOneWay`) not carried | `LandsOn` rejects `PassesOneWay` | `a_box_dropping_through_a_one_way_platform_is_not_carried` | Covered. |
| One-way platform sides do not block/push from side | X resolve skips `OneWay` | `a_one_way_platform_does_not_push_from_the_side` | Covered. |
| Sensor on dynamic body can fire; static/kinematic sensor bodies do not act as trigger zones | dynamic-sensor trigger path only | `a_sensor_on_a_moving_body_fires_against_a_solid_wall`, `a_sensor_on_a_static_body_never_fires`, `a_sensor_on_a_kinematic_body_never_fires` | Covered. |
| Disabled/filter-ignored bodies do not participate in carry/push | physics body enabled/filter semantics | `a_disabled_platform_neither_moves_nor_pushes`, `a_disabled_box_is_neither_pushed_nor_carried`, `a_box_that_ignores_the_platform_layer_is_neither_pushed_nor_carried` | Covered. |

## Rust extension (not C# side-push contract)
C# kinematic movement carries standing riders but does not implement dynamic-body side pushing. The following Rust tests cover a Rust extension/safety behavior and must not be conflated with C# side-push contract:
- `a_platform_moving_sideways_pushes_a_box_and_keeps_it_touching`
- `a_platform_faster_than_the_box_is_wide_still_pushes_it`
- `a_thin_wall_sweeps_left_through_negative_coordinates` (negative-x swept contact; extension case)
- `a_fast_platform_moving_down_pushes_a_box_below_it`
- `a_pushed_box_never_ends_inside_scenery`
- `a_pushed_box_is_not_carried_through_thin_scenery`
- gravity-direction rider carry decisions (`gravity_pulling_sideways...`, `gravity_pulling_up...`, `without_gravity...`, flipped gravity-scale case)

## Caveats / gaps
- No uncovered C#-derived scenario identified for this set; no new test added.
- Narrow kinematic side-push remains a Rust-extension area (not C# contract); no extra C# reference claim made.
- Fluid basin-level failure documented in `physics-reference.md` is unrelated and owned by fluid-solver scope.
