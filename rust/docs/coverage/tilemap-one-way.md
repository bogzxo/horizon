# Tile map one-way colliders, C# and Rust

Scope: which colliders of a tile map are platforms (landed on from above, passed through every other way). C# `Horizon/Rendering/2D/Tiling/TileMap.cs` `BuildColliders`, `TileMapLayer.cs`, and `TileMapProperties.cs` against `crates/horizon-tilemap/src/map.rs` `build_colliders`, `build_colliders_detailed`, and `crates/horizon-tilemap/src/properties.rs`. The physics side of one-way platforms (landing, jumping through, dropping through) is `horizon-physics2d` and is not covered here.

## What C# does

- `TileMapLayer.IsOneWay = properties.GetBool("OneWay")` (`TileMapLayer.cs:118`), documented as meaning something only on a collidable tile layer. Neither `OneWay` nor `IsCollidable` is inherited from a parent `<group>` (`TileMap.cs:340`).
- A collidable object layer gives `new TileMapBox(found.Min, found.Size)` for every `Rectangle` or `Tile` object with a positive size (`TileMap.cs:726-731`). **`OneWay` is false, always.** Neither the layer's nor the object's property is read.
- A tile layer's solid tiles (the layer is collidable, or the tile says `collidable`, or it has collision shapes) take `oneWay = layer.IsOneWay`. Tiles of a layer that is one way and sit on the grid are marked in a second array and merged apart from the walls, so a platform is never joined to a wall. Tiles with their own collision shapes or a layer offset become one box each with the flag.
- `TileMapProperties` uses `new Dictionary<string, IProperty>(StringComparer.OrdinalIgnoreCase)` (`TileMapProperties.cs:24`). `GetBool` reads a bool, an int (non-zero, including negative), or a string `bool.TryParse` accepts; anything else returns the default. An object's properties are its own, then its template's, then its tile's.
- There is no property called `OneWayPlatform` anywhere in the C# or Rust tilemap code. `OneWayPlatformTests` in `Horizon.Tests/Physics` is the physics test class and only uses the fixture flag.
- No C# test or check asserts `OneWay` of a tile map. `TileMapChecks` asserts the merged boxes of `town.tmx` without looking at the flag.

## What Rust does

Tile layers: the same as C# (`map.rs` around the `platforms` array and `merge_solid(.., true, ..)`), covered by `the_tiles_of_a_one_way_layer_are_platforms_merged_among_themselves_and_never_with_a_wall`.

Object layers (collidable only, `if !layer.is_collidable { continue }`, `map.rs:822,2132`): a `Rectangle` or `Tile` object gets `one_way = layer.is_one_way || obj.properties.get_bool("OneWay", false)` (`map.rs:825,2141`). `build_colliders_detailed` applies the same `OR` rule to ellipses, polygons, polylines, and rotated rectangles.

Neither C# (`TileMap.cs:340`) nor Rust (`map.rs:1496`) inherits `OneWay` or `IsCollidable` from a parent `<group>`.

## Precedence and the difference

**The rule is `OR`: the layer's flag or the object's.**

| Layer | Object says | Box |
| --- | --- | --- |
| not one way | nothing, `false`, or a value that is not a bool, int, or `"true"`/`"false"` string | wall |
| not one way | `true`, non-zero int (`1`, `-1`), `"true"`/`"True"` | platform |
| one way | nothing | platform |
| one way | `false` | platform (the object cannot clear the layer's flag) |

The object's own property is read through `object > template > tile` (`map.rs:2002-2019`): an object property overrides its template, and a template property overrides its tile. `OneWayPlatform` is ignored. A tile object also inherits `collidable` this way, which is why collider extraction only trusts `layer.is_collidable` to make an object solid.

This `OR` rule is a **deliberate extension and an open difference with C#**: C# makes every collidable object box solid. No shipped map sets `OneWay` on an object layer or object (`nothing_of_the_town_of_the_c_sharp_checks_is_a_platform` confirms `town.tmx` produces zero platforms). It was kept rather than removed so existing maps using Tiled object-layer `OneWay` platforms continue to work.

## Real port gap spotted (not modified here)

- **Case-insensitive override shadowing in `TileMapProperties::with_fallback`** (`crates/horizon-tilemap/src/properties.rs:34-60`): C# stores properties in a `StringComparer.OrdinalIgnoreCase` dictionary, so an object property `oneway=false` replaces a template or tile property `OneWay=true`. Rust inserts exact string keys into `HashMap<String, PropertyValue>` in `with_fallback` and checks exact-case `self.entries.get(name)` first in `get`. If a template or tile defines `OneWay=true` and the object overrides with a differently cased key `oneway=false`, `get_bool("OneWay", false)` returns the fallback's `true` instead of the object's `false`. `properties.rs` was outside this assignment's object-collision/doc scope and was left unchanged; flagged for follow-up.

## Other differences found while reading, not changed

- A turned rectangle: `build_colliders` returns its axis-aligned bounding box; C# returns the unturned `Min` and `Size`. `build_colliders_detailed` returns the four rotated corners as a `Polygon` with the same `one_way` flag.
- Ellipses, polygons, and polylines are boxes in neither C# nor `build_colliders`. `build_colliders_detailed` returns them with their `one_way` flag (a Rust addition for physics integration).

## Tests (`crates/horizon-tilemap/tests/one_way_objects.rs`)

All five tests load real Tiled XML through `TileMap::parse_xml_with` (with in-memory templates and tilesets) or `TileMap::load` for `town.tmx`:

- `an_object_is_a_platform_by_its_own_or_its_templates_or_its_tiles_one_way_or_by_its_layer`: 24 rectangle and tile objects covering default false, `bool` true/false, `int` `1`/`0`/`-1`, string `"True"`/`"False"`/`"yes"`, lower-case `oneway`, `float` `1` (ignored), `OneWayPlatform` (ignored), layer `OneWay` with and without object `false` (`OR`), parent `<group>` `OneWay` not propagated, template `OneWay` inherited and overridden both ways, tile `OneWay` inherited and overridden, and 3-level `object > template > tile` override (`tpl_tile_false`, `tpl_tile_true`).
- `only_rectangles_and_tiles_of_collidable_layers_are_boxes_and_a_turned_one_is_its_bounds`: 25 boxes total (the 24 above plus the turned rectangle), none for ellipse/polygon/polyline/point, none for a non-collidable layer even with `OneWay=true` on both layer and object, and the 90-degree turned 32x16 rectangle yields its 16x32 AABB with `one_way = true`.
- `the_detailed_colliders_say_the_same_and_keep_the_shapes_the_boxes_do_not`: same flags across all 24 rectangles through `build_colliders_detailed`, none for the non-collidable layer, and the four shapes (`Ellipse`, `Polygon(3)`, `Polyline(2)`, `Polygon(4)`) all with `one_way = true`.
- `the_tiles_of_a_one_way_layer_are_platforms_merged_among_themselves_and_never_with_a_wall`: a 3-tile wall above a 3-tile one-way ledge becomes two boxes (never merged across rows), an adjacent wall tile stays separate, and a non-collidable one-way layer emits a platform only for tiles with `collidable=true`.
- `nothing_of_the_town_of_the_c_sharp_checks_is_a_platform`: `Horizon.Testing/Assets/examples/checks/tilemap/town.tmx` through `TileMap::load` produces zero platforms in both `build_colliders` and `build_colliders_detailed`.

No crosswalk row in `manual-next/owner3.csv` maps `one_way_objects.rs` to C#, because C# has no `OneWay` tilemap assertion to map to.

## Results (2026-12-20)

Standardized environment: `CARGO_TARGET_DIR='C:\Users\bogdan\AppData\Local\HorizonNativePhase1'`, `CARGO_BUILD_JOBS='2'`, `CARGO_INCREMENTAL='0'`, `--locked`, one job at a time. Logs under `C:\Users\bogdan\AppData\Local\HorizonNativePhase1\manual-next\owner3\`.

| Command | Result | Log |
| --- | --- | --- |
| `cargo test --locked -p horizon-tilemap --test one_way_objects` | **5 passed; 0 failed** (`EXIT_CODE=0`) | `one_way_objects.log` |
| `cargo test --locked -p horizon-tilemap --test reference_town` | **23 passed; 0 failed** (`EXIT_CODE=0`) | `reference_town.log` |
| `cargo test --locked -p horizon-tilemap --all-features --test reference_content` | **2 passed; 0 failed** (`EXIT_CODE=0`) | `reference_content.log` |
| `cargo test --locked -p horizon-tilemap --test reference_occlusion` | **4 passed; 0 failed** (`EXIT_CODE=0`) | `reference_occlusion.log` |
| `cargo test --locked -p horizon-tilemap --test rooms` | **5 passed; 0 failed** (`EXIT_CODE=0`) | `rooms.log` |
| `cargo test --locked -p horizon-tilemap --lib` | **5 passed; 0 failed** (`EXIT_CODE=0`) | `lib.log` |
| `cargo check --locked -p horizon-tilemap --tests --target wasm32-unknown-unknown` | clean (`EXIT_CODE=0`) | `wasm_check_tilemap_tests.log` |
| `cargo check --locked -p horizon-lighting --tests --target wasm32-unknown-unknown` (`lightReach` Wasm verification, no lighting edits) | clean (`EXIT_CODE=0`) | `wasm_check_lighting_tests.log` |

No GPU, browser, physics, or timing checks were run in this assignment. No production code in `horizon-tilemap` or `horizon-lighting` was modified.
