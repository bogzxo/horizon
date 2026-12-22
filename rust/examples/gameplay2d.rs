//! A small game, played: the dungeon of C# `Horizon.Testing/Examples/Showcase/DungeonExample.cs` as a Rust example.
//!
//! The blob is down in the dark with a lantern. Three crystals are somewhere in five rooms and the way out is behind
//! a gate that wants all three. He throws sparks, which light braziers, send slimes on their way and shove the
//! crates about.
//!
//! | Key | What |
//! |-----|------|
//! | W A S D, arrows | walk |
//! | Space, left click | throw a spark, a click throws it at the pointer |
//! | L | the lantern |
//! | F, V | toggle direct lighting and bloom |
//! | Stick or d-pad, X or A | walk and throw a spark |
//! | Esc | quit |
//!
//! What it covers, and where it is done by the engine:
//!
//! * the **tile map** (`Assets/examples/dungeon/dungeon.tmx` of the C# test assets) is loaded, animated and drawn by
//!   `TileMap`, which also makes its collidable layers solid (`build_colliders`), says what blocks light
//!   (`apply_shadow_casters_to_lighting`) and where things are (`dispatch_objects`);
//! * the **scene** is a `.scene.hor` in the C# format ([`dungeon.scene.hor`](gameplay2d/dungeon.scene.hor)), parsed by
//!   `Assets2D::scene_spec` and spawned by `SceneSpec::apply` through a `Registry` of the example's types;
//! * **colliders** and **physics**: one `PhysicsWorld2D` with no gravity, stepped by `PhysicsStep2D`, with static
//!   braziers and gate, dynamic crates (they get going when somebody leans on them, `bodies_push`) and slimes, and
//!   the blob a top down `CharacterControllerComponent2D`;
//! * **contacts**: a slime that gets into the blob's bite reach (a trigger on his body) is told by the physics, as a
//!   `ContactEvent` message to its entity;
//! * a **spark** going off is `apply_radial_impulse`, and a spark flying into the map is `overlaps_static`;
//! * **particles** (embers, goo, motes) are physics particle groups, stopped by the walls and the bodies;
//! * the **camera** is a `Camera2DController` following the blob, smoothed and kept inside the map;
//! * **sprites and animation** are `SpriteRenderer` and `SpriteAnimator` components off the C# sprite sheets;
//! * **2D lights**: the lantern, the braziers and the sparks are `Light2D` components, the lava, the crystals and the
//!   embers shine through `EmissiveSource2D`, all of it gathered into a `Lighting2D` over the map's shadow casters;
//! * the **HUD** is a layout script (`Assets/examples/ui/dungeon_hud.hor`) run into a `UiCompositor` module.
//!
//! # Differences from the C# example
//!
//! * The C# example lights the dungeon by path tracing what glows and has a bloom. The Rust pipeline has direct 2D
//!   lighting and bloom. Glowing surfaces use `EmissiveSource2D`.
//! * Embers, goo and motes are the physics world's `ParticleGroup`s, drawn as dots by the example. They do not glow
//!   by themselves, the C# ones are lamps the size of a pixel.
//! * A slime bites when it gets into a trigger of the blob (the C# example measures a distance), so the bite is
//!   what the physics reports and not a number the example computes.
//! * The sprites use a flash or tint for hit feedback.
//! * The original dungeon HUD is embedded directly. Script coordinates are converted by the UI loader.

#[path = "gameplay2d/assets.rs"]
mod assets;
#[path = "gameplay2d/game.rs"]
mod game;
#[path = "gameplay2d/hud.rs"]
mod hud;
#[path = "gameplay2d/scene.rs"]
mod scene;

use horizon::prelude::*;

fn main() -> Result<(), horizon::RunError> {
    let mut config = EngineConfig::new("Horizon gameplay2d, down in the dark", 1600, 900);
    config.physics_hz = 120;
    config.clear_color = Color::rgba(0.01, 0.01, 0.02, 1.0);

    let game = game::Dungeon::new().unwrap_or_else(|problem| {
        eprintln!("gameplay2d: {problem}");
        std::process::exit(1)
    });
    let scene = Scene2D::new(game, &config);
    GameEngine::new(config).run(scene)
}
