---
name: horizon-games
description: Load when building or editing 2D or 3D games in the Horizon engine: scenes, prefabs, behaviours, physics, characters, cameras, lighting, weather, audio, HUD, scene tests, headless screenshots, and frame time.
---

# Games with Horizon

Horizon games are folders of HIDL text files. Load the `hidl` skill first for language syntax and types—this skill covers scenes, components, and the engine. Every example is checked and played against this engine version.

## Load only what you need

| Read | For |
| --- | --- |
| [scenes.md](references/scenes.md) | Scenes, prefabs, instances, overrides, components, markers, `@fixed` |
| [scripts.md](references/scripts.md) | Tick order, behaviours, `await`, `once`/`when`, tweens, entity access |
| [game-2d.md](references/game-2d.md) | Complete 2D game, 2D physics, hitboxes, sprites, tilemaps, `Camera2D` |
| [input-and-menus.md](references/input-and-menus.md) | Actions, rebinding, HUD, menus, pausing, layouts |
| [levels-and-saving.md](references/levels-and-saving.md) | Scene transitions, cross-scene state, saves, WebSockets |
| [physics.md](references/physics.md) | 3D bodies, contacts, raycasts, joints, breakables, explosions |
| [characters.md](references/characters.md) | Third-person player, animated models, `Locomotion3D`, ragdolls, navmesh |
| [cameras-and-cutscenes.md](references/cameras-and-cutscenes.md) | Follow cameras, screen raycasts, lens, cutscenes |
| [light-and-weather.md](references/light-and-weather.md) | Sun, lamps, probes, environment presets, day/night, weather |
| [landscape.md](references/landscape.md) | Terrain, grass/plants, lakes, rivers, `Path3D` |
| [dressing.md](references/dressing.md) | Placing rocks, plants, props and light so that a level looks natural, `scatter` |
| [effects-and-sound.md](references/effects-and-sound.md) | 3D GPU particles, audio, footsteps, asset paths |
| [test-and-look.md](references/test-and-look.md) | `@scene` tests, headless `--render` screenshots, debugging |
| [mistakes.md](references/mistakes.md) | Compile diagnostics and silent runtime traps in games |
| [speed.md](references/speed.md) | Frame budget, profiling env vars, 3D and script optimization |
| [publish.md](references/publish.md) | Publishing checklist, `@if` cheats, logs, browser caveats |
| [components.md](references/components.md) | Component index mapped to each `api-*.md` reference |

Generated API references (`references/api-*.md`, search by symbol or use Hex `docs`): `api-2d-scripts`, `api-2d-components`, `api-2d-effects`, `api-3d-scripts`, `api-3d-models`, `api-3d-physics`, `api-3d-characters`, `api-3d-hair`, `api-3d-light`, `api-3d-world`, `api-3d-plants`, `api-layouts`, `api-layouts-more`, `api-layouts-tools`, `api-actions`.

## Workflow & project layout

- `hidl check .` validates scripts, scenes, prefabs, layouts, paths, and cross-references.
- `hidl test .` runs unit and headless `@scene(...)` tests faster than real time.
- `hidl run . -- --headless-ticks 600` simulates 10 s headlessly and prints logs and script errors.
- `horizon-player --project . --render shots --frames 1 --after 2s` captures a screenshot without a window (inspect after visible changes).
- `hidl fmt .` formats all files, and `hidl run .` launches the window with hot reload on save.
- Project layout: `project.hor` holds manifest/layers/tags/actions, `scenes/*.scene.hor` holds `scene 3d` or `scene 2d`, `prefabs/*.prefab.hor` holds reusable entity trees, `scripts/*.hor` holds `behaviour`/`component`/tests, and `layouts/*.layout.hor` holds HUD/menus via `CanvasLayer`.

## Complete 3D game (asset-free via `PrototypeBlock3D`; 2D in [game-2d.md](references/game-2d.md))

```hor file=project.hor
project {
    name: "Coins",
    namespace: Coins,
    version: 0.1.0,
    typing: checked,
    entry_scene: "scenes/Main.scene.hor",
    layers: [world, actors],
    tags: [player, coin],
}
```

```hor file=scenes/Main.scene.hor
scene 3d
entity Sky {
    rotation: (-50, 30, 0),
    DirectionalLight3D sun {},
    Environment3D environment {},
    CanvasLayer hud { layout: "layouts/hud.layout.hor" },
}
entity View {
    position: (0, 7, 9),
    rotation: (-35, 0, 0),
    Camera3D camera {},
}
entity Floor {
    position: (0, -0.5, 0),
    layer: world,
    PrototypeBlock3D block { size: (40, 1, 40) },
}
entity Hero: prefabs.hero {}
entity CoinA: prefabs.coin { position: (0, 1, -4) }
entity CoinB: prefabs.coin {
    position: (3, 1, -4),
    coin.worth: 5,
}
```

```hor file=prefabs/hero.prefab.hor
prefab 3d
entity Hero {
    tags: [player],
    layer: actors,
    CharacterBody3D body {},
    Collider3D hull {
        shape: capsule,
        radius: 0.35,
        height: 1.8,
        offset: (0, 0.9, 0),
    },
    Hero hero {},
    entity Look {
        position: (0, 0.9, 0),
        PrototypeBlock3D block {
            shape: capsule,
            size: (0.7, 1.8, 0.7),
            material: "orange",
            collision: false,
        },
    },
}
```

```hor file=prefabs/coin.prefab.hor
prefab 3d
entity Coin {
    tags: [coin],
    PrototypeBlock3D block {
        shape: sphere,
        size: (0.5, 0.5, 0.5),
        collision: false,
    },
    Collider3D touch {
        shape: sphere,
        radius: 0.6,
        sensor: true,
    },
    Coin coin {},
}
```

```hor file=scripts/Hero.hor
namespace Coins;

/// Walks with WASD or the left stick. Space jumps, Escape quits.
behaviour Hero(speed: f32 in 1 to 12 = 4.5, jump_height: f32 in 0 to 4 = 1.2) for prefabs.hero {
    expects { body: CharacterBody3D }

    const GRAVITY: f32 = 20;
    var coins: int = 0;

    on fixed_tick(dt) {
        var up = me.body.velocity.y - GRAVITY * dt;
        if me.body.on_floor() {
            up = 0;
            if input.pressed(jump) {
                up = sqrt(2 * GRAVITY * this.jump_height);
                me.body.leave_floor();
            }
        }
        me.body.velocity = vec3(input.axis(move_x) * this.speed, up, -input.axis(move_y) * this.speed);
        if input.pressed(quit) { quit(); }
    }
}
```

```hor file=scripts/Coin.hor
namespace Coins;

/// Counts for the player who touches it.
behaviour Coin(worth: int in 1 to 100 = 1) for prefabs.coin {
    func on_contact(contact) {
        if !contact.began || !(player in contact.entity.tags) { return; }
        contact.entity.hero.coins += this.worth;
        destroy(me);
    }
}

@scene(scenes.Main)
test "the hero walks into a coin" {
    input.press(move_y);
    await 1s;
    assert scene.Hero.hero.coins == 1;
    assert world.query(coin).length == 1;
}
```

```hor file=layouts/hud.layout.hor
layout
@preview { scene.Hero.hero.coins: 3 }
label coins {
    anchor: top_left,
    text: $"{scene.Hero.hero.coins} coins",
}
```

## Core rules

- `me` is the entity, `this` is the behaviour, `me.body` accesses a component, `nodes.Look` a descendant, `scene.Hero` a root entity, and `world.query(coin)` tagged entities (tags, layers, actions, prefabs, and scenes are unquoted).
- Put movement in `on fixed_tick(dt)` at 60 Hz and follow cameras in `on tick(dt)` after physics.
- 3D scenes need a light and a `Camera3D`, use meters with `+Y` up and `-Z` forward, and take plain-degree `vec3` for `rotation` (2D `rotation` and all other angles use units like `90deg` or `fov: 60deg`).
- `CharacterBody3D` requires manual gravity in scripts, while 2D uses scene `gravity`.
- `spawn(prefabs.coin, at: p, worth: 5)` returns nothing and both `spawn` and `destroy` apply at tick end.
- Write sequences with `await`, never frame counters, and guard `await` calls from `fixed_tick` with `once`, `when`, or a `Task?`.
- Layouts are read-only, pure game rules belong in value functions for unit testing, controls should be shown on screen, and scene files accept plain literals only (no expressions or structs).
