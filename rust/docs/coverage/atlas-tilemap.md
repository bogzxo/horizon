# Atlas and tilemap coverage

Scope: `crates/horizon-atlas` and `crates/horizon-tilemap`, compared with the C# sprite, atlas and
tile map code. Nothing in this note was run: no test, benchmark, app or GPU work has been done
for it. The only measurements are the `cargo check` results below. There are no speedup claims.

## C# references

| Topic | C# source |
| --- | --- |
| Sprite sheets, themes, states, inheritance | `Horizon/Rendering/2D/Spriting/SpriteSheetDefinition.cs`, `Spritesheet.cs` |
| Atlas packing, part keys, recolour | `Horizon/Rendering/2D/Spriting/TextureAtlas.cs` |
| Shrunk file parts and their cache | `Horizon/Rendering/2D/Spriting/ShrunkCache.cs` |
| Grid sheet loader and animation manager | `Spritesheet.cs` (`LoadSpriteSheetFromDirectory`, `FromTexture`), `SpritesheetAnimationManager.cs`, `SpriteAnimationDefinition.cs`, `SpriteDefinition.cs`; the sprite that draws them in `Sprite.cs`; the user `Horizon.Testing/Examples/FirstSteps/SpritesExample.cs` |
| Tile map, layers, objects, colliders | `Horizon/Rendering/2D/Tiling/TileMap.cs`, `TileMapLayer.cs`, `TileMapObject.cs` |
| Geometry occlusion | `Horizon/Rendering/2D/Tiling/TileMapGeometryOcclusion.cs` |
| Map checks and fixtures | `Horizon.Testing/Checks/TileMapChecks.cs`, `Horizon.Testing/Assets/examples/checks/tilemap/{town,endless,slanted}.tmx`, `tiles.tsx`, `objects/light.tx` |
| Content decoding and retention | `Horizon.Tests/Content/ContentDecodeTests.cs`, `ContentRetentionTests.cs` |
| Image range and coalesced runs | `Horizon.Tests/Rendering/Pass2Rendering2DTests.cs` |
| Smear | `Horizon.Tests/Core/Pass12HidlTileMapPhysicsTests.cs` (`SmearVertical`) |
| Real sheets | `Horizon.Testing/Assets/examples/skins/{blocks,patches,glass}/sprites.hor` |

## Rust paths

Atlas (`crates/horizon-atlas`):

- `src/definition.rs`: `SpriteSheetDefinition` (read, `resolve`, themes, states, inheritance).
- `src/atlas.rs`: `AtlasBuilder` (skyline packer, `recolour`), `key_for`, `AtlasRecolour`.
- `src/shrunk.rs`: `RgbaImage::shrink_to_fit`, `AtlasImage::from_file_part` and its cache (native only).
- `src/aseprite.rs`: Aseprite parser, external tileset resolution, `TilesetSheetCache`.
- `src/spritesheet.rs`: `SpriteSheet`, `PagedSpriteSheet` and the shared per-document tileset cache.
- `src/grid_sheet.rs`: grid sheets and their animation clocks, see below.
- `src/source.rs` (feature `content`): `*_from_source` constructors over a `ContentSource`, and `GridSpriteSheet::load_directory_from_source`.
- `tests/reference_sheets.rs`, `tests/reference_grid_sheet.rs`, `tests/reference_aseprite_tileset.rs`, `tests/support/mod.rs` (writers for a PNG and for Aseprite files, so no binary fixture is kept): reference tests.

Tilemap (`crates/horizon-tilemap`):

- `src/map.rs`: TMX and TSX loading, templates, flips, colliders, solid merge, shadow casters.
- `src/occlusion.rs`: `GeometryOcclusion`, `smear`, `smear_vertical`, `TileMap::geometry_occlusion`.
- `src/image_range.rs`: `ImageRange`, `TileMap::compute_image_range`, `can_keep_image_bounds`.
- `src/render.rs`: canvas rendering, now using `compute_image_range` for image layers.
- `tests/reference_town.rs`, `reference_occlusion.rs`, `reference_content.rs` (feature `content`): reference tests.
- `tests/resolve_paths_workload.rs`: opt-in owned against borrowed resolution workload.
- `src/map.rs`: `TileMapTileRef`, `TileMapCellRef`, `TileMap::tile_ref`, `tile_ref_at_time`, `TileMapLayer::get_cell_ref` (borrowed tile route).

## What was compared and the result

- ShrunkCache: the shrink (area average weighted by alpha, banker's rounding) is equivalent to the C#.
  Differences are listed under intentional changes.
- Linked and paged sprites: `PagedSpriteSheet` and `AtlasPage` placement order match; placements
  now come back in input order.
- State and layer inheritance: changed to the C# rule (see below). Real sheets checked against
  `blocks` (layers, `fallback: "blue"`, four states one 128 px block apart) and `patches`
  (`inherit` with `scale: 3`).
- TSX and object templates, rotation, UV flips, animated tile and collider alignment, solid merge:
  read against the C#. Flip order (diagonal, horizontal, vertical), `merge_solid`, `build_colliders*`,
  `build_quads`, `resolve_tile` and `parse_tileset` match. Tile object rotation is covered by the
  `town.tmx` test.
- Silhouette and occlusion generation: `TileMapGeometryOcclusion.Work` is ported
  (`occlusion.rs`). Cell size is `shadow_cells_per_tile`; solid texels come from
  `shadow_caster_texels_with`; two box passes; `round_ties_even` for banker's rounding.
- Parallax and image layers: the image range maths is the C# `ComputeImageRange` and
  `CanKeepImageBounds`, now public and used by the renderer. Behaviour of `draw_image_layer` is unchanged.
- Content source and reload: tilemap loads maps, TSX files and templates from any `ContentSource`
  with paths resolved relative to the loading file (`reference_content.rs`). Atlas loads sheets,
  Aseprite files and inherited sheets through a byte resolver with no disk access on `wasm32`.

## Grid sheets and the animation manager (`horizon-atlas/src/grid_sheet.rs`)

Port of `SpriteSheet.LoadSpriteSheetFromDirectory`, `SpriteSheetAnimationManager`,
`SpriteAnimationDefinition` and `SpriteDefinition`. It uses the atlas crate's own types
(`RgbaImage`, `AtlasRegion`, `Error`, the HIDL runtime) and does not add a component system: the
engine animator (`src/components2d/animator.rs`, not in this scope) can take the clock or the
frames it wants.

Signatures for the gallery and the engine:

```rust
// definition.hor on its own, nothing read but the text
GridSheetDefinition::parse(source: &str) -> Result<GridSheetDefinition, Error>
GridSheetDefinition { sprite_file, names_sprite_file, sprite_size: Vec2, grid_size: Vec2, animations: Vec<GridAnimationDefinition> }
GridSheetDefinition::animation_manager(&self, seed: Option<u64>) -> GridAnimationManager

// the loader: the folder `dir` holds `def_file` and the picture it names
load_grid_sheet(dir: &str, def_file: &str, seed: Option<u64>,
                read_bytes: impl FnMut(&str) -> Result<Vec<u8>, String>)
    -> Result<(GridSpriteSheet, GridAnimationManager), Error>
// feature `content`
GridSpriteSheet::load_directory_from_source(source: &dyn ContentSource, dir: &str, def_file: &str,
                                            seed: Option<u64>) -> Result<(GridSpriteSheet, GridAnimationManager), Error>
decode_grid_image(path: &str, bytes: Vec<u8>) -> Result<RgbaImage, Error>   // png, jpeg or first frame of .aseprite

GridSpriteSheet { image: RgbaImage, sprite_size: Vec2, single_sprite_size: Vec2 }
GridSpriteSheet::from_image(image, sprite_size) -> Self
GridSpriteSheet::frame_uv(&self, &GridAnimation) -> (Vec2, Vec2)
GridSpriteSheet::frame_regions(&self, &GridAnimation) -> Vec<AtlasRegion>   // frames up front, e.g. for an animator clip

GridAnimationManager::{new(sprite_size), with_seed(sprite_size, seed)}
  .add_animation(name, position, length, frame_time, size: Option<Vec2>, span) -> bool
  .add_animation_with_fuzz(.., fuzz) -> bool
  .update(dt), .increment_frame(name) -> Result<(bool, u32), MissingAnimation>
  .set_frame(name, index, invert) -> Result<bool, MissingAnimation>
  .frame(name) -> Option<(GridFrame, u32)>, .frame_or_default(name), .frame_count(name), .frame_count_or_zero(name)
  .animation(name) / .animation_mut(name) / .iter(), .note_missing(name) -> bool, .missing_names()
  pub fields: animate_frames, enabled, sprite_size
GridAnimation::advance(&mut self, dt)          // one clock, for anything that drives its own
GridAnimation::current_pixel_rect(&self) -> (Vec2, Vec2)
GridFrame::pixel_rect(&self, index) -> (Vec2, Vec2)
```

Timing is the C# one: the timer gains `dt * fuzz`, a frame change keeps whatever went over,
a long update moves `floor(timer / frame_time)` frames and wraps, a frame time of 0 or less
moves one frame per update, an animation of no frames stays on frame 0. `fuzz` is
`unit * 0.2 + 0.8`. C# draws the unit from `Random.Shared`; here it is a splitmix64 generator,
so a seed gives the same fuzz everywhere. `new` seeds from a process wide counter (different per
manager, same from run to run), `with_seed` and the `seed` of the loaders are for tests and
replays. A name asked for that is not an animation is remembered by `note_missing`, which is
`true` the first time only, so the caller logs it once as the C# does; the crate has no logger.

Validation is strict, as the C# loader is. `definition.hor` has to write `sprite_size` and
`grid_size`, each a `{ w, h }` of numbers, and an `animations` object; every animation needs
`x` and `y`, and `length` has to be a number when written. A missing one is an error (C# throws
`KeyNotFoundException` on the lookup) and so is one of the wrong kind. Explicit empties are
valid and omissions are not: `grid_size: { w: 0, h: 0 }` and `animations: {}` load, leaving them
out does not. Errors are `Error::Io` and say where and what, for example
`Assets/sprites/blob/definition.hor: sprite.animations.hop.y is missing, it needs a number`,
`...: sprite.grid_size is not an object, it needs { w: <number>, h: <number> }`. The loaders
(`load_grid_sheet`, `load_directory_from_source`) put the path of the definition in front;
`GridSheetDefinition::parse` alone uses `definition.hor`. Read errors of the script are
`<path>: malformed sprite definition: <text>`.

Where this is stricter than C#: a `grid_size` or `animations` that is written but is not an
object, which C# skips without a word (the sheet then half works). Kept as in C#: `sprite_file`
that is not a string means `spritesheet.png`, an animation that is not an object is left out, a
`time` or `span` that is not a number is its default, `length` left out is 1. A previous
version of the Rust loader accepted a missing `grid_size` or `animations`; that was removed.
There is no lenient mode: no real `definition.hor` of this layout exists in the repository
(`SpritesExample` uses the `props.hor` sheet format, which `SpriteSheetDefinition` reads), so
nothing needed one.

Other differences: the picture may also be an `.aseprite` file.

Tests: `tests/reference_grid_sheet.rs` (definition parsing, one test per required field missing, mistyped or wrong size side with the diagnostic text, explicit empties against omissions, the loader and content source naming the file, seeded fuzz, carry-over
timing, long updates, zero frame time, `set_frame`/`increment_frame`, spans, a sample of the
`SpritesExample` blob animations, content source variant).

## External Aseprite tileset fixture (`tests/reference_aseprite_tileset.rs`)

`tests/support/mod.rs` writes a valid minimal Aseprite file in memory (header, frames, external
files chunk `0x2008`, linked and embedded tileset chunks `0x2023`, tilemap layer `0x2004`,
compressed tilemap cel `0x2005`) and a PNG. Covered:

- a map whose tileset is another file, found at the path relative to the map file, and at the bare path when the map has no path;
- two frames reusing the tileset: the resolver is asked once;
- x and y flips of tiles, and empty tile 0;
- a resolver that fails: `Error::Io` naming the file, and the next attempt asks again (failure is not cached);
- bytes that are not an Aseprite file: an error;
- no resolver at all: the layer is left blank, as before;
- an embedded tileset needs no resolver;
- `content` feature: the same through a `MemorySource`, and a package without the file is an error.

## Borrowed tile route (`horizon-tilemap/src/map.rs`)

`TileMap::resolve_tile` copied the tileset name, class, properties, image path, animation and
collision of the tile on every call, and the draw loops called it for every cell of every layer
every frame (and again for animated ones). New, with the owned APIs unchanged:

- `TileMap::tile_ref(gid) -> Option<TileMapTileRef<'_>>`: the same lookup, borrowed. `resolve_tile` is now `tile_ref(..).to_owned()`, so there is one lookup.
- `TileMap::tile_ref_at_time(gid, seconds)`, `TileMapLayer::get_cell_ref(map, x, y) -> Option<TileMapCellRef<'_>>`.
- `TileMapTileRef::{properties, is_animated, animation, animation_gid_at, to_owned}`, `TileMapTile::as_ref_tile` for an owned tile (an object's tile).
- `resolve_animation_gid` no longer builds an owned tile to read its animation.
- Used by `draw_tile_layer` and the tile object loop in `render.rs`, and by `build_quads` and the shadow texel loop in `map.rs`.

Not changed: `build_colliders*` and the pathfinder snapshot take an `is_solid` closure over
`&TileMapResolvedCell`, an owned cell, so they stay on `get_tile_resolved`. They run at build
time, not per frame. No timing was taken: this removes allocations from the loops, it is not a
measured speedup.

Tests: `reference_town.rs` (`a_borrowed_*`, `an_owned_tile_can_be_looked_at_as_a_borrowed_one`).

## Owned against borrowed resolution workload (`horizon-tilemap/tests/resolve_paths_workload.rs`)

Opt-in comparison of the two ways a draw loop can look at tiles, on the real
`Horizon.Testing/Assets/examples/checks/tilemap/town.tmx`. Both walk every cell of every tile
layer per pass with the clock moving 1/60 s a pass (so the animated tile changes frame) and fold
gid, flips, image path, source, size and offset into an FNV-1a checksum:

- owned: `get_tile_resolved`, and `resolve_tile_at_time` again for an animated tile, as the draw loops did before;
- borrowed: `get_cell_ref` and `tile_ref_at_time`, as they do now.

The checksum is the result that is used, and the pass inputs and outputs go through
`std::hint::black_box`, so neither loop can be removed as dead code. The ordinary test
`the_two_ways_see_the_same_tiles` asserts that the cell counts and checksums are equal (120
passes, no timing). The timed test is `#[ignore]`d and asserts the same equality every round.

Later command, from `rust/`, not run yet:

```text
cargo test -p horizon-tilemap --release --test resolve_paths_workload -- --ignored --nocapture --test-threads=1
```

`HORIZON_WORKLOAD_PASSES` (default 2000 per round) and `HORIZON_WORKLOAD_ROUNDS` (default 7)
change its size. It prints best and median milliseconds per path, nanoseconds a cell at best
and the owned/borrowed ratio. Rounds alternate which path runs first, after an untimed warm up.

Limits of the workload, so the numbers are not read as more than they are:

- It measures the resolution of a tile only. It does not draw: no canvas, no image resolver, no
  `resolver.resolve(path)` per cell, which is the other per cell cost of the real loop. The
  win in a frame is a share of that, not the ratio.
- One small map (20 by 12 cells, a few layers, one animated tile), single thread, one machine
  and one allocator. Maps with more properties or collision per tile copy more, with fewer they copy less.
- `Instant` wall clock times, no statistics beyond best and median of the rounds.
- Native only (`cfg(not(target_arch = "wasm32"))`); it compiles in every `cargo check --tests`.
- The first numbers must be taken from a quiet machine in release; a debug run is meaningless.
- Nothing here has been run, so no figure or speedup is claimed.

## Intentional changes

1. `SpriteSheetDefinition` inheritance takes the sprites of the inherited sheet and not its
   themes, as `SpriteSheetDefinition.Load` does. An inherited sprite still resolves its own
   theme block shift or layer. `add_missing` still merges themes.
2. A `fallback` that is not one of the image's themes is always an error (C# behaviour).
3. `AtlasBuilder::recolour` and `key_for` are new, from `TextureAtlas.Recolour` and `KeyFor`.
   `AtlasRecolour` is exported.
4. Atlas placements are put back in input order by index sort, not by a name search per placement.
   Not measured.
5. `TileMap::geometry_occlusion` and `geometry_occlusion_with_masks`, `smear`, `smear_vertical`,
   `ImageRange`, `compute_image_range` and `can_keep_image_bounds` are new public API.
6. Aseprite external tilesets are parsed once per document (`TilesetSheetCache`), not once per cel.
7. The atlas crate has a new optional dependency, `horizon-content`, behind the `content`
   feature. `Cargo.lock` changes with it. Shared dependency to report: no other crate is touched.
8. `shadow_caster_texels_with` in `map.rs` emits light blocking object cells, and another agent
   has since refactored it to `layer_shadow_texels` using animated-frame tiles. That refactor was
   kept as it is.
9. New public API in atlas for grid sheets (`GridSpriteSheet`, `GridAnimationManager`, `GridAnimation`, `GridFrame`, `GridSheetDefinition`, `GridAnimationDefinition`, `MissingAnimation`, `load_grid_sheet`, `decode_grid_image`) and in tilemap for borrowed tiles (`TileMapTileRef`, `TileMapCellRef`).

## Known differences kept on purpose

- `TileMapObjectDispatcher` needs an explicit `.dispatch()`. The C# one dispatches itself.
  Existing examples call `.dispatch()`, so the API stays.
- `TileMapResolvedCell` has no layer reference, unlike the C# `TileMapCell`.
- The `ShrunkCache` key is a 64 bit `DefaultHasher` hash where the C# uses a 96 bit SHA-256
  prefix. A mismatch can only cause a cache miss. The Rust version adds a `most` check, takes the
  cache directory from the caller and is native only (`cfg(not(target_arch = "wasm32"))`).

## Check results

Run from `rust/`, `$env:USERPROFILE\.cargo\bin` first on PATH, `cargo check` only. `--tests`
includes every integration test file, the new ones among them. Last run after the final edit and
after rustfmt:

| Command | Result |
| --- | --- |
| `cargo check -p horizon-atlas -p horizon-tilemap --tests` | pass, exit 0 |
| `... --tests --no-default-features` | pass, exit 0 |
| `... --tests --all-features` | pass, exit 0 |
| `... --tests --target wasm32-unknown-unknown` | pass, exit 0 |
| `... --tests --no-default-features --target wasm32-unknown-unknown` | pass, exit 0 |
| `... --tests --all-features --target wasm32-unknown-unknown` | pass, exit 0 |

No warnings from the two crates. One dead-code warning from `horizon-graphics`
(`effects.rs`) belongs to another owner. During the run `horizon-graphics` was briefly not
compiling (its owner's edit in `effects/blur.rs` and `effects/gaussian.rs`); the checks were run
again once it compiled.

`rustfmt --edition 2024 --config skip_children=true` was run on every file changed or added
(atlas: `atlas.rs`, `definition.rs`, `lib.rs`, `aseprite.rs`, `spritesheet.rs`, `source.rs`,
`grid_sheet.rs`, `tests/reference_sheets.rs`, `tests/reference_grid_sheet.rs`,
`tests/reference_aseprite_tileset.rs`, `tests/support/mod.rs`; tilemap: `map.rs`, `occlusion.rs`,
`image_range.rs`, `render.rs`, `lib.rs`, the test files including `resolve_paths_workload.rs`) and the checks above ran after the last edit.

The root crate (`src/components2d`, examples) was not compiled: no signature it uses was changed
(`resolve_tile`, `get_tile_resolved`, `resolve_tile_at_time` keep their owned results).

## Residual gaps

- No test has been executed. The reference tests compile, nothing more is known about them.
  Expected values such as the town occlusion picture size (320 by 192, cells 16), the 60 shadow
  casters of `town.tmx` and the frame timing sequences come from reading the C# and the fixtures.
- The engine animator is not connected to `GridAnimationManager`. `GridAnimation::advance` and
  `GridSpriteSheet::frame_regions` are the pieces it can take; wiring them is the engine owner's.
- The C# `Sprite` (draw side of the grid sheet: tint, flash, flip, tween) is not in these crates.
- The C# `CasterTexels` caching and the shared geometry occlusion cache by file and signature
  (`sharedTexels`, `Prepare`) are not ported. The engine owner has that. Nothing in tilemap
  needed a helper for it.
- `build_colliders*` and the pathfinder snapshot still go through owned `TileMapResolvedCell`
  (their `is_solid` closure takes one). They are not per-frame; not changed, not measured.
  The workload above covers the draw loops only.
- C# has no direct unit tests for `SpriteSheetDefinition`; the Rust tests are written from
  the C# source and the real sheets.
- The external tileset fixture covers 32 bit colour only, and tile rotation (`ROTATE`) is not asserted.
- `tests/reference_maps/` in the tilemap crate is an empty folder.
