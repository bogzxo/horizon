# Physics in 3D

The examples belong to the game in [SKILL.md](../SKILL.md). For 2D physics see [game-2d.md](game-2d.md).

## Choosing a body

| Behavior | Components |
| --- | --- |
| Static floor, wall, tree | `Collider3D` alone (`PrototypeBlock3D` includes one unless `collision: false`) |
| Dynamic crate, ball | `RigidBody3D` + `Collider3D` |
| Script/tween-driven lift or door | `RigidBody3D body { kind: kinematic }` + `Collider3D` |
| Walking character | `CharacterBody3D` + capsule `Collider3D` |
| Trigger or pickup | `Collider3D touch { sensor: true }` |

Always set `collision: false` on a `PrototypeBlock3D` when adding a sibling `Collider3D` or body to avoid duplicate colliders.

```hor file=prefabs/crate.prefab.hor
prefab 3d
entity Crate {
    PrototypeBlock3D block { collision: false },
    RigidBody3D body { hollow: 0.8 },
    Collider3D hull { surface: wood },
}
```

```hor file=prefabs/lift.prefab.hor
prefab 3d
entity Lift {
    layer: world,
    PrototypeBlock3D block {
        size: (2, 0.2, 2),
        material: "blue",
        collision: false,
    },
    RigidBody3D body { kind: kinematic },
    Collider3D hull {
        size: (2, 0.2, 2),
        layer: world,
    },
    Lift lift {},
}
```

```hor file=scripts/Lift.hor
namespace Coins;

/// Goes up and down for ever and takes along whoever stands on it.
behaviour Lift(height: f32 in 0.5 to 20 = 3, time: duration = 2s) for prefabs.lift {
    on ready {
        let home = me.position;
        while true {
            await tween(me.position, to: home + vec3(0, this.height, 0), time: this.time, ease: in_out_sine);
            await 1s;
            await tween(me.position, to: home, time: this.time, ease: in_out_sine);
            await 1s;
        }
    }
}
```

## Mass, surface and contacts

- Omit `mass` to derive realistic mass from collider volume and `surface` (a 1 m stone cube weighs 2.5 t).
- Set `hollow: 0.8` for pushable crates or barrels.
- `surface` on a collider, block, material, or terrain layer also controls friction, footstep audio, fracture shape, and rain wetness (`auto` infers from names like `wet_gravel`).
- `apply_impulse(vec3(0, 50, 0))` takes newton-seconds (divide by mass for velocity change), while `velocity` sets speed directly.
- Set `continuous: true` on small fast bodies and `lock_rotation: true` on bodies that must stay upright.
- `func on_contact(contact)` fires on both entities for contact start and end—check `contact.began` first and note `contact.entity` can be `null` if the other entity was destroyed (`sensor`, `point`, `normal`, and `surface` are also available).
- `layer` sets a collider's layer and `mask` filters collisions (`mask: [world, actors]`), and colliders or blocks without an explicit `layer` default to the first entry in `project.hor` `layers` regardless of the entity's `layer`.

## World queries

```hor file=scripts/Hands.hor
namespace Coins;

/// Pushes what the hero looks at with E, and says what is near.
behaviour Hands(reach: f32 = 2.5, force: f32 = 120) {
    on fixed_tick(dt) {
        if !input.pressed(interact) { return; }
        let from = me.world_position + vec3(0, 1, 0);
        let ahead = me.transform.forward;
        let hit = physics3d.raycast(from, ahead, this.reach);
        if hit == null { return; }
        hit.entity.body?.apply_impulse(ahead * this.force, hit.point);
        for near in physics3d.overlap(hit.point, 1) { println(near.name); }
    }
}
```

- `physics3d.raycast(from, direction, distance, layer)` requires a unit `direction`, excludes the calling entity, accepts `layer: world` or `layer: [world, actors]`, and returns `Hit3D?`.
- `sweep_sphere` and `sweep_capsule` cast shaped rays, and `overlap(at, radius)` returns all entities intersecting a sphere.
- Queries reflect the world after the previous physics step (run `world.query` once per tick rather than once per entity).

## Joints

```hor file=scenes/Gate.scene.hor
scene 3d
entity Post {
    position: (0, 1, 0),
    layer: world,
    PrototypeBlock3D block { size: (0.2, 2, 0.2) },
}
entity Wing {
    position: (0.75, 1, 0),
    PrototypeBlock3D block {
        size: (1.2, 1.8, 0.1),
        collision: false,
    },
    RigidBody3D body {},
    Collider3D hull {
        size: (1.2, 1.8, 0.1),
        surface: wood,
    },
    Joint3D hinge {
        anchor: (-0.75, 0, 0),
        limited: true,
        min: -100,
        max: 100,
        damping: 5,
    },
}
```

- `Joint3D` supports `hinge`, `ball`, `slider`, and `fixed`, binding to `to: "Post"` or the nearest ancestor body or world if omitted.
- `Joint3D` takes plain numbers for `min`, `max`, and `motor_speed` (degrees for hinges, meters for sliders).

## Breakables and explosions

```hor file=prefabs/barrel.prefab.hor
prefab 3d
entity Barrel {
    PrototypeBlock3D block {
        shape: cylinder,
        size: (0.7, 1, 0.7),
        material: "red",
        surface: wood,
    },
    Breakable3D breaks { chunks: 20 },
    Barrel barrel {},
}
```

```hor file=scripts/Barrel.hor
namespace Coins;

/// Explodes when something hits it hard enough, and sets off its neighbors.
behaviour Barrel(power: f32 in 500 to 20000 = 6000) for prefabs.barrel {
    func on_break(impact) {
        physics3d.explode(me.world_position, radius: 6, impulse: this.power);
        destroy(me);
    }
}
```

```hor file=prefabs/bomb.prefab.hor
prefab 3d
entity Bomb {
    layer: actors,
    PrototypeBlock3D block {
        shape: sphere,
        size: (0.4, 0.4, 0.4),
        collision: false,
    },
    RigidBody3D body {},
    Collider3D hull {
        shape: sphere,
        radius: 0.2,
        layer: actors,
        surface: metal,
    },
    Bomb bomb {},
}
```

```hor file=scripts/Bomb.hor
namespace Coins;

/// Flies off with `velocity` and explodes when a contact changes its velocity by more than `strength` meters a second.
behaviour Bomb(velocity: vec3 = (0, 0, 0), strength: f32 in 0 to 50 = 4) for prefabs.bomb {
    /// The velocity before the physics of the last tick, to see how hard a contact was.
    var before: vec3 = vec3(0, 0, 0);

    on ready {
        await 1fr;
        me.body.velocity = this.velocity;
    }
    on fixed_tick(dt) { this.before = me.body.velocity; }

    func on_contact(contact) {
        if !contact.began || distance(me.body.velocity, this.before) < this.strength { return; }
        physics3d.explode(me.world_position, radius: 4, impulse: 2000);
        destroy(me);
    }
}
```

- `Breakable3D` fractures sibling blocks or meshes automatically on strong impact based on `surface` without requiring `on_contact` (higher `chunks` costs more).
- Always `await 1fr` in `on ready` before setting `velocity` or applying an impulse on a freshly spawned body.
- Throw projectiles via `spawn(prefabs.bomb, at: from, velocity: way * 15)` using `scene.Camera.camera.screen_to_ray(input.pointer())`.
- Stacked bodies may touch cleanly and sleep at rest.
- `on_break(impact)` runs each time chunks detach, `me.breaks.shatter()` breaks the whole object, and `me.breaks.broken` runs from `0` to `1` (test `> 0.4` because the largest piece remains).
- Chunks persist until `destroy(me)`, or for `lifetime` seconds.
- An imported model has to be closed. For `the model isn't closed: N open edges`, set `repair: true`; it closes holes and gives flat parts a `thickness` without changing the file.
- `pattern` is `auto` (by `surface`), `even`, `point` (smallest chunks at `center`), `grain` or `slabs`. `anchored: [(0, 0, 0)]` keeps chunks in place; those on a static collider hold anyway.
- In Hex, one `scene_edit` step cuts, tests and bakes a model: `{"do": "break", "entity": "Wall", "fields": {"chunks": 40, "repair": true}, "simulate": {"cause": "hit", "impulse": 3000}, "bake": "chunks"}`. The answer has the number of chunks and how much broke. `baked` then names the file that the game loads. `"bake": "rubble"` adds the result of the simulation as a static mesh.
- To remove a corner in Hex, use `{"do": "cut_region", "entity": "Wall", "fields": {"shape": "sphere", "center": [1.4, 0.9, 0], "size": [1, 1, 1], "removed": "rubble"}}`. The center is in model space and the size is in world meters. A stroke takes `points` in model space and uses the first size component as its width. Hex writes a new GLB under `ruins/`. `support_width` defaults to `0.25` meters. Set it to `0` to drop only pieces that have fully detached.
- For a level masonry cut, set `masonry: (0.2, 0.08, 0.2)` to the joint spacing in meters along the two walls and between courses. Align `masonry_origin` to a joint in an even course of the imported wall. The cut edge and rubble follow that grid, and the new faces use the chosen `interior`.
- Reference fracture impulses: glass breaks at a few hundred, brick around `1000`, and stone higher.
- `physics3d.explode` takes `impulse` in newton-seconds per square meter (`1000` topples a stack, `3000` scatters it).
- All fields: [api-3d-physics.md](api-3d-physics.md).
