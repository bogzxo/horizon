//! Documents in the exact form the C# engine reads and writes, kept here as the reference the
//! Rust parser, spawner and serializer are held to. Both come from the C# test suite
//! (`Horizon.Tests/Gameplay2D`), indentation removed.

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
pub const SPAWN_SCENE: &str = r#"#define scene
let scene = {
  name: "Arena",
  scene_type: "Tests.Arena",
  entities: [
    { name: "Spawns", type: "Horizon.Engine.SceneNode2D",
      transform_2d: { pos: vec(100, 10) },
      children: [
        { name: "Two", type: "Horizon.Engine.SceneNode2D",
          transform_2d: { pos: vec(80, 0) },
          components: [ { type: "Horizon.Engine.SpawnPoint2D", properties: { Slot: 1, Facing: -5 } } ] },
        { name: "One", type: "Horizon.Engine.SceneNode2D",
          transform_2d: { pos: vec(-80, 0) },
          components: [ { type: "Horizon.Engine.SpawnPoint2D", properties: { Slot: 0, Facing: 1 } } ] }
      ] }
  ]
};
"#;
