---
name: horizon-games
description: Load when making or changing a game with the Horizon engine, in 2D or 3D. Covers scenes, prefabs, behaviours, physics, characters, cameras, light, weather, sound, HUD, scene tests, screenshots and frame time.
---

# Games with Horizon

A game is a folder of text files in HIDL. This skill covers scenes, components and the engine. The skill `hidl` covers the language: load it before you write a script. Every example here is checked and run with this version of the engine.

## Workflow

1. `hidl check .` after each change. It checks scripts, scenes, prefabs, layouts, file paths and the names between them.
2. `hidl test .` runs every `test`. One with `@scene(scenes.Main)` plays that scene without a window, faster than real time.
3. `hidl run . -- --headless-ticks 600` plays ten seconds without a window and prints the output and the errors of scripts.
4. `horizon-player --project . --render shots --frames 1 --after 2s` writes an image without a window. The program is beside `hidl`. Look at one after each visible change: no check notices a camera that faces a wall.
5. `hidl fmt .` formats all files. `hidl run .` opens the game and reloads saved scripts, images and models while it runs.

## A game

| File | Content |
| --- | --- |
| `project.hor` | Name, first scene, and the project's `layers`, `tags` and `actions` |
| `scenes/*.scene.hor` | The entities of a scene, `scene 3d` or `scene 2d` |
| `prefabs/*.prefab.hor` | One entity and its children, to place or spawn many times. A part that stands three times in a scene or prefab is one too |
| `scripts/*.hor` | `behaviour` (logic), `component` (data), functions, tests |
| `layouts/*.layout.hor` | HUD and menus, shown by a `CanvasLayer` |

This one is complete and needs no assets, as `PrototypeBlock3D` stands in for models. A 2D one is in [game-2d.md](references/game-2d.md).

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

## Rules

- `me` is the entity, `this` the behaviour. `me.body` is a component by its name, `nodes.Look` an entity below `me`, `scene.Hero` one at the top of the scene, `world.query(coin)` all with a tag. Names of tags, layers, actions, prefabs and scenes have no quotes.
- What moves belongs in `on fixed_tick(dt)`, 60 times a second. `on tick(dt)` runs after the physics, for a camera that follows.
- Everything that is seen in 3D needs a light and a `Camera3D`. An entity looks along its -Z, y is up, one unit is a meter.
- `rotation` in 3D is a `vec3` of plain degrees, in 2D an angle such as `90deg`. All other angles have a unit, `fov: 60deg`.
- A `CharacterBody3D` doesn't fall by itself: the script adds gravity, as above. In 2D the `gravity` of the scene does it.
- `spawn(prefabs.coin, at: place, worth: 5)` passes parameters of the prefab's behaviour and returns nothing. It takes effect at the end of the tick, and so does `destroy(me)`.
- A sequence is one function with `await 2s`, `await tween(…)` or `await all(…)`, not a counter in `fixed_tick`. Never call a function that waits from `fixed_tick` without a condition: each tick starts another one. Use `once`, `when` or a `Task?`.
- A layout reads the scene and changes nothing. Put rules into functions that take only values, so that a test needs no scene. Show the keys on the screen, those for walking too.
- Values in scenes are plain: numbers, vectors, text, colors `0xff8800`, lists, names of enum cases. A script builds everything else.

## References

| Read | When you work on |
| --- | --- |
| [scenes.md](references/scenes.md) | Scenes, prefabs, instances, units, layers, tags, markers |
| [scripts.md](references/scripts.md) | Behaviours, the order of a tick, waiting, `once`, `when`, tweens, what a script reaches |
| [game-2d.md](references/game-2d.md) | Any 2D game: a complete one, bodies, hits, images, maps, camera |
| [input-and-menus.md](references/input-and-menus.md) | Actions, keys, rebinding, HUD, menus, settings, layouts |
| [levels-and-saving.md](references/levels-and-saving.md) | Changing scenes, progress, saved games, connections |
| [physics.md](references/physics.md) | Bodies, contacts, rays, forces, joints, things that break, explosions |
| [characters.md](references/characters.md) | Models, animation, walking figures, ragdolls, finding a way |
| [cameras-and-cutscenes.md](references/cameras-and-cutscenes.md) | Following cameras, blends, cutscenes |
| [light-and-weather.md](references/light-and-weather.md) | Sun, lamps, rooms, sky, fog, day and night, rain, the look of the image |
| [landscape.md](references/landscape.md) | Terrain, plants, lakes, rivers |
| [effects-and-sound.md](references/effects-and-sound.md) | Particles, sound, footsteps |
| [test-and-look.md](references/test-and-look.md) | Scene tests, screenshots, finding errors |
| [mistakes.md](references/mistakes.md) | Something is refused, or runs and shows nothing |
| [speed.md](references/speed.md) | Frame time: what fits, how to measure, what to change |
| [publish.md](references/publish.md) | Giving the finished game to others |
| [components.md](references/components.md) | Which component there is for something, with the page of its fields |

The pages `references/api-*.md` list every field with its type, default and meaning: `api-2d-scripts`, `api-2d-components`, `api-2d-effects`, `api-3d-scripts`, `api-3d-physics`, `api-3d-characters`, `api-3d-light`, `api-3d-world`, `api-layouts`, `api-layouts-more`, `api-layouts-tools`, `api-actions`. Search them for a name instead of reading them whole. In Hex the tool `docs` finds a component or a function by its name.
