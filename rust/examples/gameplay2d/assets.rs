//! The files of the example, packed into the binary and served through the engine's content store, so the
//! same example runs from a desktop folder and in a browser, where there is no folder to read from.
//!
//! The map, its tileset, the sprite sheets and the blob are the C# `Horizon.Testing` assets of the dungeon
//! example, read from where they live in the repository. The HUD comes from the same assets. The scene is authored here in the
//! C# scene format.

use std::sync::Arc;

use horizon::assets2d::Assets2D;
use horizon::content::{ContentStore, MemorySource};

pub const MAP: &str = "Assets/examples/dungeon/dungeon.tmx";
pub const SPRITES: &str = "Assets/examples/dungeon/sprites.png";
pub const SCENE: &str = "Assets/examples/gameplay2d/dungeon.scene.hor";
pub const HUD: &str = "Assets/examples/ui/dungeon_hud.layout.hor";

/// Where a path of the map or a document is in the repository, and so what is packed under its name.
const FILES: &[(&str, &[u8])] = &[
    (
        MAP,
        include_bytes!("../../../Horizon.Testing/Assets/examples/dungeon/dungeon.tmx"),
    ),
    (
        "Assets/examples/dungeon/tiles.tsx",
        include_bytes!("../../../Horizon.Testing/Assets/examples/dungeon/tiles.tsx"),
    ),
    (
        "Assets/examples/dungeon/tiles_albedo.png",
        include_bytes!("../../../Horizon.Testing/Assets/examples/dungeon/tiles_albedo.png"),
    ),
    (
        SPRITES,
        include_bytes!("../../../Horizon.Testing/Assets/examples/dungeon/sprites.png"),
    ),
    (
        "Assets/examples/sprites/blob.png",
        include_bytes!("../../../Horizon.Testing/Assets/examples/sprites/blob.png"),
    ),
    (SCENE, include_bytes!("dungeon.scene.hor")),
    (
        HUD,
        include_bytes!("../../../Horizon.Testing/Assets/examples/ui/dungeon_hud.layout.hor"),
    ),
];

/// The assets of the example, a content store over the packed files.
pub fn assets() -> Result<Assets2D, String> {
    let mut source = MemorySource::new();
    for (path, bytes) in FILES {
        source
            .insert(path, bytes.to_vec())
            .map_err(|error| format!("{path}: {error}"))?;
    }
    Ok(Assets2D::new(Arc::new(ContentStore::new(Arc::new(source)))))
}
