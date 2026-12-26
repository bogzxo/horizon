//! Documents the parser, the spawner and the serializer are held to.

/// `GameSceneCatalogTests.CATALOG`: a `scenes.hor` with the standard fields and the game's own
/// (`scene`, `rounds`, `online`, `tags`).
pub const CATALOG: &str = r#"let scenes = [
  { "id": "main-menu", "title": "Main menu", "kind": "menu" },
  { "id": "practice-japan", "title": "Practice in Japan", "description": "Against a dummy.",
    "kind": "fight", "scene": "Assets/scenes/practice-japan.scene.hor", "rounds": 3, "online": false,
    "tags": ["practice", "japan"] }
];
"#;

/// `SpawnPoint2DTests.SCENE`: a `.scene.hor` with a parent that has two spawn points, written
/// out of slot order. Applied to an empty world, `SpawnPoint2D::collect` gives slot 0 at
/// (20, 10) facing 1, then slot 1 at (180, 10) facing -1.
pub const SPAWN_SCENE: &str = r#"scene 2d
namespace Arena;
entity Spawns {
    position: (100, 10),
    entity Two {
        position: (80, 0),
        SpawnPoint2D spawn { slot: 1, facing: -5 },
    },
    entity One {
        position: (-80, 0),
        SpawnPoint2D spawn { slot: 0, facing: 1 },
    },
}
"#;
