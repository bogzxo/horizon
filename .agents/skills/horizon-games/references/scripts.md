# Behaviours, the tick and waiting

The examples belong to the game in [SKILL.md](../SKILL.md).

## Order of a tick

A tick is a step of the game, 60 in a second unless `settings { tick_rate: … }` says otherwise. A frame may show several ticks or none.

1. What happened since the last tick: `on ready` of new behaviours, then `on_contact`, `on_hit`, `on_pressed`, `on_break` and the like.
2. Functions whose `await` is over continue.
3. `on enable` and `on disable`.
4. `on fixed_tick(dt)`: read the input, set velocities, move things.
5. Spawned entities appear and get `on ready`. Destroyed ones get `on destroy` and are gone.
6. Physics and animation.
7. `on tick(dt)`: everything has moved. For a camera that follows, or a name above a head.

`spawn` puts the entity into step 5, so `world.query` finds it in the next tick: `await 1fr` before you count what you spawned.

Behaviours run in the order of the scene, a parent before its children. In `on ready` those below don't exist yet: `await 1fr` before you use
one of them. More hooks: `on quit` (up to one second before the game ends),
`on reload(old)` (after the script was saved in the running game), `on change health(old)` (after each assignment of a new value).

## Waiting

Every function of a behaviour can wait. The game goes on, only this function stands still. It ends when the entity is destroyed
whose script called it.

```hor file=prefabs/turret.prefab.hor
prefab 3d
entity Turret {
    layer: world,
    PrototypeBlock3D block {
        size: (0.6, 1.2, 0.6),
        material: "blue",
    },
    Turret turret {},
}
```

```hor file=prefabs/bolt.prefab.hor
prefab 3d
entity Bolt {
    PrototypeBlock3D block {
        shape: sphere,
        size: (0.2, 0.2, 0.2),
        material: "red",
        collision: false,
    },
    Bolt bolt {},
}
```

```hor file=scripts/Turret.hor
namespace Coins;

/// Fires three bolts at a player in reach, then loads again.
behaviour Turret(reach: f32 = 12, pause: duration in 0.2s to 10s = 2s) for prefabs.turret {
    var firing: Task? = null;

    on ready { this.firing = this.fire(); }

    async func fire() {
        while true {
            let target = this.target();
            if target == null {
                await 200ms;
                continue;
            }
            for i in 0..3 {
                let from = me.world_position + vec3(0, 0.5, 0);
                let way = normalize(target.world_position + vec3(0, 1, 0) - from);
                spawn(prefabs.bolt, at: from, velocity: way * 14);
                await 150ms;
            }
            await this.pause;
        }
    }

    func target(): Entity? {
        for hero in world.query(player) {
            if distance(hero.world_position, me.world_position) < this.reach { return hero; }
        }
        null
    }

public:
    /// Stops it for good.
    func switch_off() { this.firing?.stop(); }
}

/// Flies straight ahead and is gone after two seconds.
behaviour Bolt(velocity: vec3 = (0, 0, 0)) for prefabs.bolt {
    on ready {
        await 2s;
        destroy(me);
    }
    on fixed_tick(dt) { me.position += this.velocity * dt; }
}
```

- An `async func` runs beside its caller and returns a `Task` with `running`, `paused` and `stop()`. Keep the task in a variable
  if it has to be stopped or must not run twice.
- A plain `func` that waits makes its caller wait as well.
- `await all(a(), b())` waits for both, `await race(a(), b())` for the first, `try await a() within 2s else null` for two seconds.
  `within` always needs its `else`.
- To measure how long something takes, add up `this.played += dt * 1s` in `on fixed_tick(dt)`, with `var played: duration = 0s`. It stands still with the game.
- `await 1fr` waits a tick. Write `while !this.is_ready { await 1fr; }` for a condition that nothing else reports.

## Something that happens once

```hor file=scripts/Trap.hor
namespace Coins;

/// Falls when a player is below it, and warns first.
behaviour Trap(reach: f32 = 1.5) {
    on fixed_tick(dt) {
        once this.is_somebody_below() { this.drop(); }
    }

    func is_somebody_below(): bool {
        for hero in world.query(player) {
            let way = hero.world_position - me.world_position;
            if length(vec3(way.x, 0, way.z)) < this.reach { return true; }
        }
        false
    }

    func drop() {
        await tween(me.position, to: me.position + vec3(0, 0.2, 0), time: 200ms);
        await tween(me.position, to: me.position - vec3(0, 4, 0), time: 500ms, ease: in_quad);
        destroy(me);
    }
}
```

`once condition { … }` runs the first time that the condition is true, `when condition { … }` each time that it becomes true. They
replace a `bool` that remembers it, and are the safe way to call a function that waits from `fixed_tick`.

## Moving values

`tween(field, to: value, time: 300ms, ease: out_back)` moves a field of an entity, of a component or of `this`: a number, vector,
angle, color or time. It returns a task, so `await` waits for its end. A second tween of the same field ends the first. `ease` is
`linear`, or `in_`, `out_` or `in_out_` with `sine`, `quad`, `cubic`, `quart`, `quint`, `expo`, `circ`, `back`, `elastic`, `bounce`.

## Members

Fields, functions and parameters of a behaviour are public, unlike those of a class. `public:` only marks what others are meant to use. Write `this.` in front of them,
and leave it out in a `component` or `struct`.

## What a script reaches

| Name | What it is |
| --- | --- |
| `me.position`, `me.world_position` | Relative to the parent, and in the world. `me.position.x += 1` works, a copy `let at = me.position` doesn't move it |
| `me.transform.forward`, `.right`, `.up` | Directions of the entity in 3D |
| `me.body`, `me.Lid`, `me.Lid.Panel` | A component or a direct child by its name, and the way to a deeper one |
| `nodes.Panel` | Any entity below `me` whose name is there once |
| `scene.Hero` | An entity at the top of the scene |
| `other.hero?.coins` | A component of an entity from a contact, a ray or a query. `?.` where it may not be there |
| `me.enabled = false` | Switches an entity off with everything below it |

Only behaviours and scene tests know `me`, `nodes`, `scene`, `world`, `prefabs` and `input`. Pass what a function of a file needs, as in
`func hurt(who: Entity, by: int)`. `destroy`, `change_scene(scenes.Main)`, `tween`, `play_sound`, `save`, `load`, `physics3d`, `weather`
and `environment` work everywhere.

A destroyed entity in a variable has `enabled` false and ignores changes. Its name is gone: `scene.Hero` is then an error at run time,
so keep `let hero = scene.Hero;` from `on ready` and ask `hero.enabled`.

Write the enum's name in a comparison with a value of another behaviour: `scene.Game.night.phase == Phase.caught`. `this.phase == caught` is
enough for one's own.

The component and function lists: [api-3d-scripts.md](api-3d-scripts.md), [api-2d-scripts.md](api-2d-scripts.md).
