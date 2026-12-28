# Physics in 3D

The examples belong to the game in [SKILL.md](../SKILL.md). For 2D see [game-2d.md](game-2d.md).

## Which body

| The entity | Components |
| --- | --- |
| Stands still: floor, wall, tree | `Collider3D` alone. `PrototypeBlock3D` has one of its own unless `collision: false` |
| Is moved by the physics: crate, ball | `RigidBody3D` and `Collider3D` |
| Is moved by a script or a tween and pushes others: lift, door | `RigidBody3D body { kind: kinematic }` and `Collider3D` |
| Walks | `CharacterBody3D` and a capsule as `Collider3D` |
| Only notices others: pickup, trigger | `Collider3D touch { sensor: true }` |

A block that gets a body or a collider beside it needs `collision: false`, or it has two.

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

## Mass, grip, material

- Leave `mass` out. It follows from the size of the collider and from `surface`: a solid cube of stone of 1 m weighs 2.5 t. `hollow: 0.8`
  is a crate or a barrel that can be pushed.
- `surface` of a collider, block, material or terrain layer also sets friction, the sound of steps, how it breaks and how it looks in
  the rain. `auto` goes by a word in a name, so a layer `wet_gravel` is gravel.
- `apply_impulse(vec3(0, 50, 0))` is in newton seconds: divide by the mass for the change of speed. `velocity` sets the speed at once.
- `continuous: true` for small bodies that are fast. `lock_rotation: true` for one that may not fall over.

## Contacts

`func on_contact(contact)` is called on the behaviours of both entities when they touch and when they let go. Test `contact.began` first.
`contact.entity` is the other one, and `null` if it left the game while they touched. `contact.sensor`, `point`, `normal` and `surface` say more.

`layer` is what a collider is on, `mask` what it touches: `mask: [world, actors]`. A collider without a
`layer`, and each block, is on the first of the `layers` of `project.hor`. The `layer` of the entity doesn't change that, so give a block that
belongs on another layer `collision: false` and a `Collider3D` beside it.

## Questions to the world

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

- `raycast(from, direction, distance, layer)` returns the first `Hit3D` or `null`. Its `direction` has length 1. The entity that asks is
  never in the answer. `layer: world` or `layer: [world, actors]` limits the search.
- `sweep_sphere` and `sweep_capsule` are rays with a width. `overlap(at, radius)` returns all entities that a sphere touches.
- The answers describe the world after the last physics step. A ray costs little, but ask `world.query` once per tick, not once per entity.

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

`kind` is `hinge`, `ball`, `slider` or `fixed`. `to: "Post"` names the other body, and without it the joint holds to the next body above
or to the world. `min`, `max` and `motor_speed` are plain numbers: degrees for a hinge, meters for a slider.

## Breaking things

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

A body that is thrown and explodes when it hits something hard. All that a body needs stands beside it:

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

- A `Breakable3D` beside such a body lets it break by itself when it hits something hard, by its `surface`. It needs no `on_contact`.
- A velocity or an impulse that `on ready` gives to a spawned body is lost: `await 1fr` first.
- Throw it with `spawn(prefabs.bomb, at: from, velocity: way * 15)`. `scene.Camera.camera.screen_to_ray(input.pointer())` gives `from` and `direction`.
- Bodies in a stack may touch exactly. A stack falls asleep and stands still.
- `Breakable3D` breaks the block or model beside it where it is hit, by its `surface`: lumps, boards or shards. More `chunks` cost more.
- `on_break(impact)` comes each time that chunks come loose. `me.breaks.shatter()` breaks all of it. `me.breaks.broken` goes from 0 to 1:
  test for `> 0.4`, since the largest part of a body stays, and with few `chunks` that part is large.
- The chunks stay until `destroy(me)`. As a guide for `impulse`: glass gives way at a few hundred, brick at about 1000, stone above that.
  The `impulse` of `physics3d.explode` is newton seconds for each square meter: 1000 topples a tower of blocks, 3000 throws it about.

All fields: [api-3d-physics.md](api-3d-physics.md).
