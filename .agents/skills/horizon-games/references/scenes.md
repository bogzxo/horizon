# Scenes, prefabs and values

The examples belong to the game in [SKILL.md](../SKILL.md).

## Entities

An entity has values, components, behaviours and child entities, separated by commas. Children move, turn, switch off and leave with
their parent.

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

- A component is its type, a name of your own and its values. Scripts use the name, so an entity can have two of a type.
- A component or behaviour without values still has braces: `Chest chest {}`.
- Two children, or a child and a component, can't share a name under one parent. A name that isn't a word has quotes: `entity "Left Arm" {}`.
- Values are plain: numbers, `true`, `"text"`, vectors `(1, 2, 3)`, colors `0xff8800`, lists `[(1, 2), (3, 4)]`, maps `{ bread: 2 }`,
  angles `90deg`, times `0.5s`, and names of enum cases, layers, tags and actions without quotes. No structs and no expressions.
- What isn't written has its default. An unknown field is error T003, a wrong type T010, a missing file T019.
- Rotate a child about its edge by giving it a parent at the hinge, as `Lid` does.

## Instances

`entity Name: prefabs.chest { … }` is the prefab with changes. `prefabs.chest` finds `chest.prefab.hor` in any folder.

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

- `loot.gold` changes a value of a component, `Lid.rotation` a value of a child, `environment.fog.density` one value of a group.
- A new component or child is added as usual. `remove` takes one out. `tags` replaces the whole list of the prefab.
- A group such as `fog` is a block inside of its component. Only an instance may write `environment.fog.density: 0.4`.
- A prefab can be an instance of another prefab: `prefab 3d` and `entity Safe: prefabs.chest { loot.gold: 900 }`.

## Data on entities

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

- A `component` holds data for others to read. A `behaviour` has code. Both take parameters that a scene sets.
- `expects` names the components that have to be on the same entity. A scene without one is an error.
- `for prefabs.chest` tells the checker what `me` has, and lets `spawn(prefabs.chest, …)` pass the parameters.
- `world.query(chest)` finds entities by tag, `world.all(TeamStart)` by a `component` from a script, not by a behaviour. Its `entity` is what it is on.
- `@fixed` before a component states that its entity never moves. The checker then reports whatever moves it (T024).

Add `chest` to the `tags` of the project before you use it:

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
