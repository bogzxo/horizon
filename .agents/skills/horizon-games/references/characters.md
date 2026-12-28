# Characters and animation in 3D

The examples belong to the game in [SKILL.md](../SKILL.md).

## Third-person player

The prefab has the capsule, the model and a camera on an arm. The script turns the arm with the mouse or the right stick.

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
        layer: actors,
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
    entity Pivot {
        position: (0, 1.6, 0),
        SpringArm3D arm {
            length: 4,
            layer: world,
        },
        entity Eye {
            Camera3D camera {},
            AudioListener3D ears {},
        },
    },
}
```

```hor file=scripts/Hero.hor
namespace Coins;

/// Walks where the camera looks. Shift runs, Space jumps, Escape quits.
behaviour Hero(
    speed: f32 in 1 to 12 = 4.5,
    jump_height: f32 in 0 to 4 = 1.2,
    turn_rate: f32 in 0.01 to 1 = 0.12,
) for prefabs.hero {
    expects { body: CharacterBody3D }

    const GRAVITY: f32 = 20;
    var coins: int = 0;
    var yaw: f32 = 0;
    var pitch: f32 = -12;

    on ready { input.capture_mouse(true); }

    on fixed_tick(dt) {
        this.look();
        var way = quat.from_euler(0deg, this.yaw * 1deg, 0deg) * vec3(input.axis(move_x), 0, -input.axis(move_y));
        if length(way) > 1 { way = normalize(way); }
        let speed = input.held(sprint) ? this.speed * 1.6 : this.speed;

        var up = me.body.velocity.y - GRAVITY * dt;
        if me.body.on_floor() {
            up = 0;
            if input.pressed(jump) {
                up = sqrt(2 * GRAVITY * this.jump_height);
                me.body.leave_floor();
            }
        }
        me.body.velocity = vec3(way.x * speed, up, way.z * speed);
        if input.pressed(quit) { quit(); }
    }

    func look() {
        this.yaw -= input.axis(look_x) * this.turn_rate;
        this.pitch = clamp(this.pitch - input.axis(look_y) * this.turn_rate, -80, 80);
        nodes.Pivot.rotation = vec3(this.pitch, this.yaw, 0);
    }
}
```

- The scene must not have a second camera with `active: true`, or it isn't clear which one shows the game. Remove `View` from the scene.
- For first person set `length: 0` and leave `Look` out. `look_x` and `look_y` are the way of the mouse since the last tick, so no `dt`.
- `CharacterBody3D` climbs steps up to `step_height` and slopes up to `slope_limit`, and rides on kinematic bodies.
- While the game holds the mouse, Escape first gives it back. A menu needs `input.capture_mouse(false)`.

## Animated models

Which component fits:

| Need | Component |
| --- | --- |
| Play clips of a model, blend two, wave with one arm, look at something | `Animator3D` beside the `Mesh3D` |
| Walk, run, turn, stumble with clips that match the real speed | `Locomotion3D` beside the `CharacterBody3D` |
| Find a way around walls | `NavMeshAgent3D` beside the `CharacterBody3D`, and one `NavMesh3D` in the scene |
| Go limp and get up | `Ragdoll3D` beside the `Animator3D` |
| Feet on stairs and slopes, without `Locomotion3D` | `FootPlacement3D` beside the `Animator3D` |
| Something in a hand or on a head | A child entity with `BoneAttachment3D` |

```hor file=prefabs/guard.prefab.hor
prefab 3d
entity Guard {
    layer: actors,
    CharacterBody3D body {},
    Collider3D hull {
        shape: capsule,
        radius: 0.35,
        height: 1.8,
        offset: (0, 0.9, 0),
        layer: actors,
    },
    NavMeshAgent3D agent { speed: 3 },
    Mesh3D mesh { asset: "assets/models/guard.glb" },
    Animator3D animator {},
    Ragdoll3D ragdoll {},
    Locomotion3D walk { balance: 0.7 },
    Guard guard {},
    entity Torch {
        BoneAttachment3D hand { bone: "RightHand" },
        OmniLight3D light {
            color: 0xffb060,
            range: 8,
        },
    },
}
```

```hor file=scripts/Guard.hor
namespace Coins;

enum Mood { calm, hunting, down }

/// Walks between two places, and hunts a player that it sees.
behaviour Guard(route: vec3 = (6, 0, 0), sight: f32 in 1 to 40 = 9) for prefabs.guard {
    var mood: Mood = calm;
    var patrol: Task? = null;

    on ready { this.patrol = this.walk_route(me.world_position); }

    on fixed_tick(dt) {
        if this.mood == down { return; }
        let prey = this.prey();
        if prey != null {
            this.patrol?.stop();
            this.mood = hunting;
            me.agent.move_to(prey.world_position, within: 1.2);
            me.walk.look_at(prey);
        } else if this.mood == hunting {
            this.mood = calm;
            me.walk.look_at();
            this.patrol = this.walk_route(me.world_position);
        }
    }

    async func walk_route(home: vec3) {
        while true {
            await me.agent.move_to(home + this.route, within: 0.5);
            await 2s;
            await me.agent.move_to(home, within: 0.5);
            await 2s;
        }
    }

    /// The first player in sight, with no wall in between.
    func prey(): Entity? {
        let eyes = me.world_position + vec3(0, 1.6, 0);
        for hero in world.query(player) {
            let way = hero.world_position + vec3(0, 1, 0) - eyes;
            let wall = physics3d.raycast(eyes, normalize(way), length(way), world);
            if length(way) < this.sight && wall == null { return hero; }
        }
        null
    }

public:
    /// Falls over and gets up after three seconds.
    async func strike(impulse: vec3) {
        if this.mood == down { return; }
        this.patrol?.stop();
        me.agent.stop();
        this.mood = down;
        await me.walk.fall();
        me.ragdoll.apply_impulse(impulse);
        await 3s;
        await me.walk.get_up();
        this.mood = calm;
        this.patrol = this.walk_route(me.world_position);
    }
}
```

```hor file=scenes/Hall.scene.hor
scene 3d
entity Ground {
    position: (0, -0.5, 0),
    layer: world,
    PrototypeBlock3D block { size: (40, 1, 40) },
    NavMesh3D nav_mesh {
        size: (40, 8, 40),
        layer: [world],
    },
}
entity View {
    position: (0, 6, 14),
    rotation: (-20, 0, 0),
    Camera3D camera {},
}
entity Guard: prefabs.guard { guard.route: (0, 0, 8) }
```

- Orders such as `move_to`, `walk_to`, `turn_to` and `play` return a `Task<bool>`: `true` once done, `false` if something was in the way or
  another order took over. Calling `move_to` in each tick is fine for a moving goal.
- `NavMeshAgent3D` and a script must not both add gravity. The agent does it. Neither may both set `velocity`.
- `Locomotion3D` finds clips by common names (`Idle`, `Walk`, `Run`, `Walk_Loop`). Set `walk_clip` and the others where a model has different ones.
- `me.walk` has `walk_to`, `run_to`, `turn_to`, `face`, `look_at`, `play`, `stumble`, `fall`, `get_up`, `apply_impulse`, `stop`.
- Hooks: `on_navigation(state)`, `on_locomotion(state)`, `on_ragdoll(state)`, `on_finished(clip)`, `on_animation_event(name)`.

## Moments of a clip

A file beside the model names them, for `guard.glb` it is `guard.clips.hor`. The time is in seconds from the start of the clip.

```hor file=assets/models/guard.clips.hor
let clips = {
    events: [{ clip: "Wave", name: "arm_up", time: 0.6 }],
};
```

`await me.animator.animation_event("arm_up")` waits for it, and `func on_animation_event(name)` is called each time. Use them for the
sound of a hit or the release of a throw instead of counting seconds.

## One arm, a head, a hand

`me.animator.play_layer("LeftArm", "Wave", 200ms)` plays a clip on a bone and what hangs on it. `look_at("Head", place, 1)` turns a head,
`ik_to("RightHand", place, weight)` holds a hand at a place, `release_bone("Head")` ends both. A gesture that no clip has is made
this way too: `tween` a field from 0 to 1 and pass it as `weight` in `on tick`. It works beside a clip of `Locomotion3D`. Call the first two again whenever the place moves.

All fields: [api-3d-characters.md](api-3d-characters.md).
