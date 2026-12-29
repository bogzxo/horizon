# Characters and animation in 3D

The examples belong to the game in [SKILL.md](../SKILL.md).

## Third-person player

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

- Keep only one `Camera3D` with `active: true` in the scene (remove `View` when using the player's camera).
- For a first-person player, set `length: 0` on `SpringArm3D` (or place `Camera3D` at eye height) and set `cast_shadows: only` on the body `Mesh3D` so the camera never sees its own body while its shadow still falls on the ground:

```hor fragment
entity Body {
    Mesh3D mesh { asset: "assets/models/hero.glb", cast_shadows: only },
    Animator3D animator {},
}
```
- `look_x` and `look_y` report per-tick mouse delta directly, so do not multiply by `dt`.
- `CharacterBody3D` climbs steps up to `step_height`, slopes up to `slope_limit`, and rides kinematic bodies.
- When mouse capture is active, `Escape` releases the cursor first, and menus must call `input.capture_mouse(false)`.

## Animated characters and navigation

| Need | Component |
| --- | --- |
| Play/blend clips, layer arms, look/IK | `Animator3D` beside `Mesh3D` |
| Speed-matched walk/run/turn/balance | `Locomotion3D` beside `CharacterBody3D` |
| Pathfinding around obstacles | `NavMeshAgent3D` beside `CharacterBody3D`, plus `NavMesh3D` in the scene |
| Ragdoll fall and recovery | `Ragdoll3D` beside `Animator3D` |
| Foot IK on stairs/slopes without `Locomotion3D` | `FootPlacement3D` beside `Animator3D` |
| More or less secondary motion (on by default: lean, landing, breathing, soft tissue, hair) | `SoftMotion3D` beside `Animator3D` |
| Strands of hair | `Hair3D` with a `.groom` file beside `Mesh3D` and `Animator3D`. `density`, `length`, `clumping`, `wave`, `frizz` for the whole head, `density` and `length` for `fringe`, `crown`, `sides`, `nape`, `tail`. `color` and `tip_color` are the finished colors in white light, `root_darkness` and `variation` keep blonde hair from looking flat |
| Held item or hat on a bone | Child entity with `BoneAttachment3D` |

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

- Character orders (`move_to`, `walk_to`, `turn_to`, `play`) return `Task<bool>`, yielding `true` on completion or `false` if blocked or superseded.
- Calling `move_to` every tick is valid for moving targets.
- Do not add gravity or assign `velocity` in a script while `NavMeshAgent3D` controls the `CharacterBody3D`.
- `Locomotion3D` auto-matches standard clip names (`Idle`, `Walk`, `Run`, `Walk_Loop`), and `walk_clip` plus sibling fields override nonstandard names.
- `Locomotion3D` methods: `walk_to`, `run_to`, `turn_to`, `face`, `look_at`, `play`, `stumble`, `fall`, `get_up`, `apply_impulse`, `stop`.
- Character hooks: `on_navigation(state)`, `on_locomotion(state)`, `on_ragdoll(state)`, `on_finished(clip)`, `on_animation_event(name)`.

## Animation events and bone IK

Define clip timestamps in seconds in a sidecar file (`guard.clips.hor` beside `guard.glb`):

```hor file=assets/models/guard.clips.hor
let clips = {
    events: [{ clip: "Wave", name: "arm_up", time: 0.6 }],
};
```

- Sync sounds or projectile releases to clips via `await me.animator.animation_event("arm_up")` or `func on_animation_event(name)` instead of hard-coded timers.
- Layer partial-body animations with `me.animator.play_layer("LeftArm", "Wave", 200ms)`.
- Aim bones with `look_at("Head", place, 1)` and `ik_to("RightHand", place, weight)` (call again when `place` moves, animate custom gestures by tweening `weight` in `on tick`, and clear with `release_bone("Head")`).
- All fields: [api-3d-characters.md](api-3d-characters.md), and [api-3d-hair.md](api-3d-hair.md) for `Hair3D` and `SoftMotion3D`.
