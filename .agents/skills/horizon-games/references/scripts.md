# Behaviours, the tick and waiting

The examples belong to the game in [SKILL.md](../SKILL.md).

## Tick order

Ticks run at 60 Hz unless overridden by `settings { tick_rate: … }` (a rendered frame may run zero or multiple ticks):

1. Queued events since the previous tick: `on ready` for newly spawned behaviours, then `on_contact`, `on_hit`, `on_pressed`, `on_break`, and similar callbacks.
2. Resumed functions whose `await` completed.
3. `on enable` and `on disable`.
4. `on fixed_tick(dt)` for input, velocities, and simulation movement.
5. Deferred `spawn` (runs `on ready`) and `destroy` (runs `on destroy`).
6. Physics and animation stepping.
7. `on tick(dt)` after physics, for follow cameras and world-space labels.

- Because `spawn` commits in step 5, `await 1fr` before `world.query` finds newly spawned entities.
- Behaviours initialize in scene order (parent before child), so `await 1fr` in `on ready` before accessing entities declared later in the scene.
- Additional hooks are `on quit` for up to 1 s before exit, `on reload(old)` after hot reload, and `on change health(old)` on reassignment to a new value.

## Waiting and tasks

Any behaviour function can `await` without blocking the game, and its suspension cancels automatically if the owning entity is destroyed.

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

- `async func` runs concurrently and returns a `Task` with `running`, `paused`, and `stop()` (store it in a `var` when it must be stopped or deduplicated).
- A plain `func` containing `await` suspends its caller until completion.
- Combine tasks with `await all(a(), b())`, `await race(a(), b())`, and `try await a() within 2s else null` (`within` always requires `else`).
- Accumulate pausable elapsed game time via `this.played += dt * 1s` in `on fixed_tick(dt)` (`var played: duration = 0s`).
- Poll custom conditions across ticks with `while !this.is_ready { await 1fr; }`.

## One-shot and edge triggers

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

- `once cond { … }` fires the first time `cond` is true, and `when cond { … }` fires on every false-to-true edge—use them to trigger async functions safely from `fixed_tick`.

## Tweens

- `tween(field, to: value, time: 300ms, ease: out_back)` animates a numeric, vector, angle, color, or duration field on an entity, component, or `this` and returns a `Task`.
- Starting a second tween on the same field cancels the first.
- Easing options are `linear`, or `in_`, `out_`, `in_out_` combined with `sine`, `quad`, `cubic`, `quart`, `quint`, `expo`, `circ`, `back`, `elastic`, or `bounce`.

## Member visibility and entity access

- Behaviour parameters, fields, and functions are public by default (`public:` is documentary only).
- Prefix behaviour members with `this.` inside the behaviour, and omit `this.` in `component` and `struct`.

| Expression | Accesses |
| --- | --- |
| `me.position`, `me.world_position` | Local and world position (`me.position.x += 1` mutates; copying to `let at = me.position` does not) |
| `me.transform.forward`, `.right`, `.up` | Entity basis vectors in 3D |
| `me.body`, `me.Lid`, `me.Lid.Panel` | Component or direct/nested child by name |
| `nodes.Panel` | Unique descendant entity under `me` |
| `scene.Hero` | Root entity in the active scene |
| `other.hero?.coins` | Component on an entity from a contact, raycast, or query (`?.` if optional) |
| `me.enabled = false` | Disables the entity and all descendants |

- Only behaviours and `@scene` tests have `me`, `nodes`, `scene`, `world`, `prefabs`, and `input` in scope (pass entities as parameters to standalone functions).
- `destroy`, `change_scene(scenes.Main)`, `tween`, `play_sound`, `save`, `load`, `physics3d`, `weather`, and `environment` work from any function.
- A destroyed entity reference reports `enabled == false` and ignores writes, while `scene.Hero` becomes `null` (guard with `if scene.Hero != null` or `scene.Hero?.hero.coins ?? 0`).
- Prefix enum variants when comparing against another behaviour's field (`scene.Game.night.phase == Phase.caught`), while bare `caught` works on `this.phase`.
- Script API references: [api-3d-scripts.md](api-3d-scripts.md) and [api-2d-scripts.md](api-2d-scripts.md).
