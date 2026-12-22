# Tilemap verification (phase 1)

## Scope
- Owned files only: `crates/horizon-tilemap/**`, `docs/coverage/tilemap-verification.md`.
- No atlas/gameplay example/graphics/lighting edits.
- C# reference: `horizon/Horizon.Testing/Checks/TileMapChecks.cs` + `Horizon.Testing/Assets/examples/checks/tilemap` (town.tmx, tiles.tsx, objects/light.tx, endless.tmx).

## Reference parity / existing corrections inspected
- Inspected existing tilemap crate APIs/tests before editing (`reference_town.rs` already covers TC town import, y-up/world-tile mapping, group/layer inheritance, flips, animation, external template object, tile-object rotation, properties, dispatch, collider merge/override, shadow casters, object relocation, infinite map, borrowed tile/cell views).
- Native `reference_town` is fully passing (23/23), so the two earlier reference_town failures are not reproducing in this workspace state (treated as corrected by existing changes; no tilemap code edits required).

## Real scoped checks (env: CARGO_TARGET_DIR=C:\Users\bogdan\AppData\Local\HorizonNativePhase1, CARGO_BUILD_JOBS=3, CARGO_INCREMENTAL=0)
- Native: `cargo test -p horizon-tilemap --test reference_town` ✅ 23 passed, 0 failed.
- Native: `cargo test -p horizon-tilemap` ✅ all test targets passed; `resolve_paths_workload` had 1 ignored timing case (`--ignored`), 1 passed.
- wasm32: `cargo check -p horizon-tilemap --target wasm32-unknown-unknown` ✅ (dev profile finished).

## Coverage exercised
- TC town import: real TMX/TSX/TX assets loaded (`town.tmx`, `tiles.tsx`, `objects/light.tx`) and endless map.
- Y-up/culling-relevant coords: `tiled_to_world`/`world_to_tiled`/`tile_to_world`/`world_to_tile`/bounds assertions.
- Rotation/flip: 8 flip combinations + rotated tile object (`-90°`) parity.
- External tile sprite resolution: tile image paths resolved (tiles.png) and template-resolved object tile.
- Animation/collision: frame durations/GIDs, collision rect, collider merge/partial tile collider.
- Lighting integration (CPU-side tilemap contract): `shadow_casters` includes shadow-casting tiles + blocking object cells.
- Rooms/door/path resolution: existing rooms tests passing.

## Remaining limitations / blockers
- No C# regression tests added (ownership restricted to tilemap crate + docs).
- Wasm was validated by scoped `cargo check --locked -p horizon-tilemap --tests --target wasm32-unknown-unknown` and `cargo check --locked -p horizon-lighting --tests --target wasm32-unknown-unknown` only (no wasm runtime test execution in this pass).
- Ignored timing workload (`resolve_paths_workload` owned-vs-borrowed timing) not run.
- No GPU/browser/application launch checks; no workspace rebuild.
- Case-insensitive override shadowing gap identified in `crates/horizon-tilemap/src/properties.rs:34-60` (`with_fallback` inserts exact-case keys; `get` checks exact-case first before case-insensitive fallback), not modified in this scope.

## Follow-up run (2026-12-20, `CARGO_BUILD_JOBS=2`, `CARGO_INCREMENTAL=0`, `--locked`)
Logs in `C:\Users\bogdan\AppData\Local\HorizonNativePhase1\manual-next\owner3\`, crosswalk rows in `manual-next/owner3.csv`:
- `one_way_objects`: 5 passed, 0 failed (`one_way_objects.log`; 24 object cases including default false, type conversion, `OneWayPlatform` ignored, `OR` layer precedence, `<group>` non-propagation, 3-level `object > template > tile` override, non-collidable refusal, rotation/shapes, tile platform merging, and `town.tmx`).
- `reference_town`: 23 passed, 0 failed (`reference_town.log`).
- `reference_content` (`--all-features`): 2 passed, 0 failed (`reference_content.log`; cross-folder tileset/template/image path resolution and missing tileset refusal).
- `reference_occlusion`: 4 passed, 0 failed (`reference_occlusion.log`).
- `rooms`: 5 passed, 0 failed (`rooms.log`).
- `lib`: 5 passed, 0 failed (`lib.log`; tile layer culling).
- `horizon-tilemap --tests --target wasm32-unknown-unknown`: clean (`wasm_check_tilemap_tests.log`).
- `horizon-lighting --tests --target wasm32-unknown-unknown`: clean (`wasm_check_lighting_tests.log`; `lightReach` Wasm verification only, no lighting edits).
