# Cameras and cutscenes in 3D

The examples belong to the game in [SKILL.md](../SKILL.md). The camera of a third-person player is in [characters.md](characters.md).

## A camera that follows

```hor file=scripts/Follow.hor
namespace Coins;

/// Stays at an offset from the hero, a little behind its movement.
behaviour Follow(offset: vec3 = (0, 7, 9), smoothing: f32 in 1 to 30 = 6) {
    on tick(dt) {
        let goal = scene.Hero.position + this.offset;
        me.position = lerp(me.position, goal, 1 - math.exp(-this.smoothing * dt));
    }
}
```

It goes on an entity with a `Camera3D`. `on tick` runs after the physics, so the image doesn't jitter. Exactly one camera has
`active: true`. `me.camera.show(fade: 800ms)` changes to another one, `me.camera.look_at(scene.Hero)` keeps one turned to an entity.

## From the pointer into the world

```hor file=scripts/Pointing.hor
namespace Coins;

/// Puts a coin where somebody clicks. It goes on the entity with the camera.
behaviour Pointing {
    expects { camera: Camera3D }

    on fixed_tick(dt) {
        if !input.pressed(attack) { return; }
        let ray = me.camera.screen_to_ray(input.pointer());
        if ray == null { return; }
        let hit = physics3d.raycast(ray.from, ray.direction, 100);
        if hit != null { spawn(prefabs.coin, at: hit.point + vec3(0, 1, 0)); }
    }
}
```

`input.pointer()` counts from the middle of the viewport, 1 up is its upper edge. `me.camera.world_to_screen(place)` is the way back,
such as for a name above a head, and `null` behind the camera.

## Lens

`fov: 60deg` or `focal_length: 85` (millimeters), not both. With `aperture: 1.8` only what is at `focus_distance` is sharp. Also
`motion_blur`, `vignette`, `chromatic_aberration`, `lens_dirt_intensity`. A script may change and `tween` all of them. Exposure, bloom and
the colors of the image are in the `Environment3D`, see [light-and-weather.md](light-and-weather.md).

## Cutscenes

A cutscene is an `async func` that reads from top to bottom. `cutscene.play` takes its task and the controls of the player.

```hor file=prefabs/arrival.prefab.hor
prefab 3d
entity Arrival {
    Collider3D area {
        size: (6, 3, 6),
        sensor: true,
    },
    Arrival arrival {},
    entity Eye {
        position: (0, 2, 6),
        Camera3D camera { active: false },
    },
}
```

```hor file=scripts/Arrival.hor
namespace Coins;

/// Shows the place when the player enters for the first time.
behaviour Arrival for prefabs.arrival {
    func on_contact(contact) {
        once contact.began && player in contact.entity.tags {
            cutscene.play(this.show_place(), skip: jump, letterbox: true);
        }
    }

    async func show_place() {
        await me.Eye.camera.show(fade: 800ms, ease: in_out_sine);
        await all(
            tween(me.Eye.position, to: me.Eye.position + vec3(0, 0, -2), time: 3s, ease: in_out_quad),
            this.lift_hero(),
        );
        await 500ms;
    }

    async func lift_hero() {
        await 1s;
        scene.Hero.body.velocity = vec3(0, 5, 0);
    }
}
```

- The controls, the camera that was active and the bars of `letterbox` come back however the scene ends: played, skipped, stopped or
  failed. Don't restore them yourself.
- `skip: jump` lets the player skip. The rest then runs at once behind a black screen, so everything ends up where the scene leaves it.
  Don't write a second ending.
- Put `await` before each part that has to end first, and `all(…)` around parts that run together.
- `await cutscene.play(…)` returns `true` if it was played to its end. `cutscene.playing` tells other scripts. `save` is an error meanwhile.
- In a test the rest of a skipped scene still takes its ticks: `input.press(jump); while cutscene.playing { await 1fr; }`, then `assert` how
  everything stands. Do the same without the skip, both have to end alike.
- A subtitle is a layout of its own `CanvasLayer`. It is drawn over the bars, which take about an eighth of the height each.
- To look at a whole scene: `--render shots --frames 100 --fps 5` gives 20 seconds.
- Wait for a moment of a clip with `await scene.Guard.walk.animation_event("arm_up")`, not with a time that you counted.
- Characters act with the orders of `Locomotion3D`: `await scene.Guard.walk.walk_to(scene.Door, facing: scene.Hero)`.
