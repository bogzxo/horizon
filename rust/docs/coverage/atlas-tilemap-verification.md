# Atlas and tilemap verification, Phase 1 (2026-12-20)

Owner of this note: the atlas, tilemap and lighting work (`horizon-atlas`, `horizon-tilemap`, `horizon-lighting`). The C# to Rust ledger of the two crates is `atlas-tilemap.md`, the lighting ledger `lighting.md`.

Nothing here ran on a GPU. Everything below is CPU tests and type checks, on the shared target `C:\Users\bogdan\AppData\Local\HorizonNativePhase1` with `CARGO_BUILD_JOBS=3` and `CARGO_INCREMENTAL=0`. Logs are in `C:\Users\bogdan\AppData\Local\HorizonNativePhase1\phase1-logs` (`cpu-first-run.txt`, `cpu-rerun-tilemap-atlas-wasm.txt`).

## Baseline failures

From `target/astra-integration/native-baseline/all-failures.tsv` (`cargo test --workspace --all-features --no-fail-fast`), the rows of these crates:

| Test | Baseline | Cause | Fix |
| --- | --- | --- | --- |
| `horizon-atlas` `reference_grid_sheet::every_required_field_missing_is_an_error_that_names_it` | failed at `starts_with("definition.hor: ")` | Every `Error::Io` of the crate displays as `i/o error: {message}` (`Error`'s `Display`, `src/lib.rs`), so the error of a definition starts with `i/o error: definition.hor: `. The loader's own test (`the_loader_names_the_file_of_a_definition_that_is_wrong`) already used `contains`. The code is consistent, the assertion forgot the prefix. | Test only: now `starts_with("i/o error: definition.hor: sprite.")`, which is stricter (the exact prefix, and that the path is followed by the field). |
| `horizon-tilemap` `reference_town::solid_tiles_next_to_each_other_are_one_box_and_a_tile_can_be_solid_in_part` (6 boxes, 5 expected) | failed | `build_colliders` made the objects of a layer solid when the object had a `collidable` property, and a tile object carries the properties of its tile: the sign (`gid` 6, tile set property `collidable`) became a box of 32 by 32 on the `things` layer. C# `TileMap.BuildColliders` takes the objects of a layer that `IsCollidable` and nothing else; the sign is solid where its tile is put on a tile layer (the 16 by 16 box the test expects). | `src/map.rs`: `build_colliders` and `build_colliders_detailed` skip the objects of a layer that is not collidable. No test change. |
| `reference_town::whoever_asks_decides_what_is_solid_instead` (2 boxes, 1 expected) | failed | The same box (the sign is the other of the 2). | The same fix. |

Evidence for both collider rows: a scratch test printed the boxes of `build_colliders(None)`, which were the five expected and `(200, 32) 32x32`, the sign object; `Horizon.Testing/Checks/TileMapChecks.cs` (`solid tiles next to each other are one box...`, `whoever asks decides what is solid instead`) and `Horizon/Rendering/2D/Tiling/TileMap.cs` `BuildColliders` give the expectation. The scratch test is deleted.

Open divergence, not changed: C# gives a collidable object layer's boxes `oneWay = false` always. Rust sets `one_way` from the layer or an object property `OneWay`. No test or fixture covers it.

The same two checks fail in the browser report (`target/web-evidence/verified/checks-report.json`, `check-tilemap`: `Tile maps: merged ground, half step and sign` and `Tile maps: override solid layers`), which is the same cause.

## Tile layer culling (found from the cellar picture)

`horizon-tilemap/src/render.rs` `draw_tile_layer` took the rows of the view from `world_to_tile(view.min)` for the first row and `world_to_tile(view.max)` for the last. The map's rows count down from the top while the world goes up, so the lower corner of the view is the last row: `min_row > max_row`, an empty loop, no tiles of any layer drawn with a view (cellar picture dark, `centre red` 16.73 an unlit clear colour). Fixed by `visible_cells` (both corners ordered, two tiles of slack, saturating arithmetic, works with a non-zero `left`/`top` and a view past the map).

Regression, in `src/render.rs`:

- `a_view_of_the_whole_map_sees_every_cell`
- `a_view_over_part_of_the_map_sees_those_cells_and_a_little_more` (columns 6 to 14, rows 0 to 6 for a view round cell (10, 3), and rows 7 to 11 at the bottom)
- `a_view_beside_the_map_sees_nothing_and_a_moved_layer_is_seen_where_it_is`
- `a_view_far_out_or_not_a_number_does_not_overflow`
- `drawing_with_a_view_draws_the_visible_tiles_only_and_all_of_them` (the real town map through `draw_to_canvas`: ground view, sky view, off the map: quads drawn `all > ground > sky > 0`, and 0 off the map)

The first version of two of them had wrong hand-worked expectations (the view of 4 tiles round the middle of cell 10 reaches columns 8 to 12, not 8 to 11; a layer moved 160 clamps at column 0), corrected before the numbers below. The expectation was recomputed, not copied from the output: 8 - 2 and 12 + 2.

## Results on record

| Command | Result |
| --- | --- |
| `cargo test -p horizon-atlas --test reference_grid_sheet` (default features) | 23 passed. The `content::` tests need the `content` feature. |
| `cargo test -p horizon-atlas --all-features --test reference_grid_sheet` | **26 passed**, 0 failed (the baseline ran all features: 25 passed, 1 failed) |
| `cargo test -p horizon-tilemap --test reference_town` | **23 passed**, 0 failed (baseline: 21 passed, 2 failed) |
| `cargo test -p horizon-tilemap --lib` | 5 passed (the culling tests) |
| `cargo check -p horizon-lighting -p horizon-tilemap -p horizon-atlas --tests --target wasm32-unknown-unknown` | finished, no errors |

Not run: the rest of the two crates' tests after the cull and collider changes (`reference_content`, `reference_occlusion`, `rooms`, `resolve_paths_workload`), any other crate that calls `draw_to_canvas` or `build_colliders` (the root `horizon` crate's `TileMapComponent`, the gallery, `gameplay2d`), and any GPU or browser run. The browser owner reports real hardware Edge passing the quality (109) and CRT (243) assertions after the cull fix (`target/web-evidence/bricks-c`), which this note did not produce.

## Mounted Aseprite content, 20 December 2026

The frozen default and all-features runs failed before decoding. The test mount stored bare keys but its resolver, existence checks and reads used canonical keys under `bundle/`. Both original and resolved spellings reached the same absent entry. The fixture now applies the same idempotent path mapping on insertion. The new round-trip regression loads both spellings with both authored forms, checks rendered tile colours in both frames, rejects a doubled mount and requires exactly one read per document and external tileset per render. The original sheet and paged sheet assertions remain intact.

C# Horizon/Rendering/2D/Spriting/AsepriteDocument.cs explicitly excludes tilemap layers and external files. The Rust external tileset support is an extension. The normal source loader still tries the resolved then authored spelling within the same content source. Browser fetch primes a separate content source. This fix changes neither physical file lookup nor web packaging.

- `cargo test --locked -p horizon-atlas --test reference_aseprite_tileset` passed 8 of 8 without optional content.
- Adding `--all-features` passed 13 of 13, including both previously failing cases.
- `cargo check --locked -p horizon-atlas --test reference_aseprite_tileset --all-features --target wasm32-unknown-unknown` passed. No browser execution in this rerun.

## Object layer `OneWay`, 20 December 2026

Read: C# `TileMap.BuildColliders` (`TileMap.cs:726-731`) gives every object of a collidable object layer a box with `OneWay = false` and reads `OneWay` only for tiles (`layer.IsOneWay`, `TileMapLayer.cs:118`). Neither C# (`TileMap.cs:340`) nor Rust (`map.rs:1496`) inherits `OneWay` or `IsCollidable` from a parent `<group>`. Property reading is `TileMapProperties.GetBool` (bool, non-zero int including negative, `bool.TryParse` string, case-insensitive `OrdinalIgnoreCase`, `object > template > tile`). Rust `build_colliders` (`map.rs:2141`) and `build_colliders_detailed` (`map.rs:825`) give an object `layer.is_one_way || obj.properties.get_bool("OneWay", false)`. The `OR` is kept as an intentional extension (no shipped map sets `OneWay` on an object layer or object). `OneWayPlatform` is not a property of either side. One real port gap remains in `crates/horizon-tilemap/src/properties.rs:34-60`: `with_fallback` inserts exact-case keys and `get` checks exact-case first, so a differently cased object override (e.g. `oneway=false`) cannot shadow a template/tile `OneWay=true`. Details are in `tilemap-one-way.md`.

Verified `horizon-tilemap` tests and Wasm checks (2026-12-20, `CARGO_BUILD_JOBS=2`, `CARGO_INCREMENTAL=0`, `--locked`, logs in `C:\Users\bogdan\AppData\Local\HorizonNativePhase1\manual-next\owner3\`):
- `one_way_objects`: **5 passed; 0 failed** (expanded to 24 rectangle/tile objects covering default false, bool/int/string/float conversion including `-1` and `"False"`, `OneWayPlatform` ignored, `OR` layer precedence, `<group>` non-propagation, 3-level `object > template > tile` overrides, non-collidable refusal, turned rectangle AABB and detailed shapes, tile platform merge separation, and `town.tmx` zero platforms).
- `reference_town`: **23 passed; 0 failed** (`reference_town.log`).
- `reference_content` (`--all-features`): **2 passed; 0 failed** (`reference_content.log`) — confirms cross-folder tileset/template/image path resolution and missing-tileset error.
- `reference_occlusion`: **4 passed; 0 failed** (`reference_occlusion.log`).
- `rooms`: **5 passed; 0 failed** (`rooms.log`).
- `lib`: **5 passed; 0 failed** (`lib.log`, tile layer culling).
- `cargo check --locked -p horizon-tilemap --tests --target wasm32-unknown-unknown`: clean (`wasm_check_tilemap_tests.log`).
- `cargo check --locked -p horizon-lighting --tests --target wasm32-unknown-unknown`: clean (`wasm_check_lighting_tests.log`, verifying prior `lightReach` Wasm check with no lighting edits).
- No production code was changed in `horizon-tilemap` or `horizon-lighting`. Crosswalk rows for real C# `TileMapChecks` assertions are in `manual-next/owner3.csv`.
