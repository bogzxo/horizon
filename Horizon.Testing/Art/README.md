# Example art generators

Source scripts generating textures and maps under `Assets/examples` (not shipped). Run scripts from the `Horizon.Testing` directory; every run overwrites existing generated files.

- `make_world.py`: generates the shared map tileset (`world/tiles_albedo.png`, `_normal`, `_specular`, `_ao`), clouds, `town.tmx`, `cellar.tmx`, tileset metadata, and object templates. Remove a map from the script before hand-editing it in Tiled or the next run will overwrite those edits.
- `make_small_art.py`: generates the white ring, disc, and glow sprites tinted by keyboard and scene examples.
- `make_dungeon.py`: generates dungeon tiles (`_normal`, `_specular`, `_ao`), sprites, and `dungeon/dungeon.tmx`, with emissive elements on the glow layer.
- `make_test_skins.py`: generates the three UI test skins in `skins/` (updating each skin's `sprites.hor`) and bitmap font `fonts/blocks`, requiring standard Python only.
- Hand-edited assets under `sprites/`, `camera/`, and `checks/` are edited directly as image files (keep `checks/tilemap` coordinates in sync with `Checks/TileMapChecks.cs`).
- All scripts except `make_test_skins.py` require Python with Pillow and NumPy.
