# Scenes, prefabs and values

The examples belong to the game in [SKILL.md](../SKILL.md).

## Entities

An entity holds properties, components, behaviours, and child entities separated by commas. Children inherit parent transform, enable state, and destruction.

```hor file=prefabs/chest.prefab.hor
prefab 3d
entity Chest {
    tags: [chest],
    layer: world,
    PrototypeBlock3D block {
        size: (1, 0.6, 0.6),
        material: "red",
    },
    Loot loot { gold: 20 },
    Chest chest {},
    entity Lid {
        position: (0, 0.35, -0.3),
        entity Panel {
            position: (0, 0, 0.3),
            PrototypeBlock3D block {
                size: (1, 0.1, 0.6),
                material: "orange",
                collision: false,
            },
        },
    },
}
```

- Declare each component as `Type name { ... }` so scripts reference it by `name` and an entity can hold multiple instances of the same type.
- Always include braces even with no overrides (`Chest chest {}`).
- Sibling children and components under one parent cannot share a name (quote non-identifier names like `entity "Left Arm" {}`).
- Scene and prefab values must be plain literals: numbers, booleans, text, vectors `(1, 2, 3)`, hex colors `0xff8800`, lists, maps, angles `90deg`, durations `0.5s`, and unquoted enum/layer/tag/action names (no structs or expressions).
- Omitted fields use defaults—unknown fields report `T003`, wrong types `T010`, and missing files `T019`.
- Rotate a mesh around an edge by placing an empty pivot parent at the hinge (like `Lid` above).

## Instances

`entity Name: prefabs.chest { … }` instantiates `chest.prefab.hor` from any folder with local overrides.

```hor file=scenes/Cellar.scene.hor
scene 3d
settings {
    gravity: (0, -9.81, 0),
    clear: 0x101014,
}
entity Sky {
    Environment3D environment {
        fog: { density: 0.02 },
    },
}
entity Rich: prefabs.chest {
    position: (2, 0.3, 0),
    loot.gold: 500,
    Lid.rotation: (-20, 0, 0),
}
entity Empty: prefabs.chest {
    position: (-2, 0.3, 0),
    tags: [],
    remove loot,
    remove chest,
}
```

- Override component fields like `loot.gold`, child properties like `Lid.rotation`, or grouped fields like `environment.fog.density` with dotted paths.
- Add new components or children normally, drop inherited ones with `remove`, and note that overriding `tags` replaces the entire tag list.
- Nested component groups such as `fog` are written as blocks inside component declarations and dotted paths only on instances.
- Prefabs can inherit from other prefabs (`entity Safe: prefabs.chest { loot.gold: 900 }`).

## Components, behaviours and markers

```hor file=scripts/Chest.hor
namespace Coins;

/// What somebody gets who opens this.
component Loot { gold: int in 0 to 1000 = 0 }

/// Opens for a player who is near and presses the key of `interact`.
behaviour Chest(reach: f32 = 1.8) for prefabs.chest {
    expects { loot: Loot }

    var is_open: bool = false;

    on fixed_tick(dt) {
        if this.is_open || !input.pressed(interact) { return; }
        for hero in world.query(player) {
            if distance(hero.world_position, me.world_position) < this.reach {
                this.is_open = true;
                hero.hero.coins += me.loot.gold;
                tween(me.Lid.rotation, to: vec3(-100, 0, 0), time: 400ms, ease: out_back);
            }
        }
    }
}

enum Team { red, blue }

/// Where a team begins. Other icons: `start`, `signpost`, `target`, `danger`, `chest`, `key`, `exit`.
@marker(icon: person, color: 0x5AA9E6, shape: figure)
component TeamStart { team: Team = red }

/// Places a chest at each start of a team.
behaviour Supply(team: Team = red) {
    on ready {
        for start in world.all(TeamStart) {
            if start.team == this.team { spawn(prefabs.chest, at: start.entity.world_position); }
        }
    }
}
```

- Use `component` for scene-configurable data and `behaviour` for entity logic.
- `expects` requires sibling components on the same entity and fails `hidl check` if any are missing.
- `for prefabs.chest` types `me` against that prefab and lets `spawn(prefabs.chest, …)` accept behaviour parameters.
- `world.query(chest)` queries entities by tag, whereas `world.all(TeamStart)` queries script `component` instances (not behaviours) and exposes `.entity`.
- `@fixed` on a component marks the entity immovable so `hidl check` flags any script moving it (`T024`).

Declare `chest` in `project.hor` `tags` before using it:

```hor file=project.hor
project {
    name: "Coins",
    namespace: Coins,
    version: 0.1.0,
    typing: checked,
    entry_scene: "scenes/Main.scene.hor",
    layers: [world, actors],
    tags: [player, coin, chest],
}
```
