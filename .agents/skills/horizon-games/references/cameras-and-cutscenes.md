# Cameras and cutscenes in 3D

The examples belong to the game in [SKILL.md](../SKILL.md). Third-person player camera setup is in [characters.md](characters.md).

## Follow camera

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

- Attach to an entity with `Camera3D` and update in `on tick(dt)` after physics to avoid jitter.
- Keep exactly one `Camera3D` with `active: true`, transition cameras with `me.camera.show(fade: 800ms)`, and track targets with `me.camera.look_at(scene.Hero)`.

## Screen-to-world raycasts and lens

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

- `input.pointer()` is centered at `(0, 0)` with `+1` at the top edge, and `me.camera.world_to_screen(place)` projects back (`null` if behind the camera).
- Set either `fov: 60deg` or `focal_length: 85` in mm (never both), plus optional `aperture: 1.8`, `focus_distance`, `motion_blur`, `vignette`, `chromatic_aberration`, and `lens_dirt_intensity`—all scriptable and tweenable.
- Exposure, bloom, and color grading live on `Environment3D` (see [light-and-weather.md](light-and-weather.md)).

## Cutscenes

A cutscene is a top-to-bottom `async func` passed to `cutscene.play`, which takes over player controls.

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

- Controls, the prior active camera, and `letterbox` bars restore automatically on finish, skip, stop, or error—do not restore them manually.
- `skip: jump` fast-forwards the remaining sequence behind a black screen so end state matches without writing separate skip logic.
- Sequence steps with `await` and parallelize with `await all(…)`.
- `await cutscene.play(…)` returns `true` if unskipped, `cutscene.playing` reports active state, and `save` throws while a cutscene is playing.
- In `@scene` tests, wait for a skip to finish with `input.press(jump); while cutscene.playing { await 1fr; }` and assert identical final state for skipped and full playback.
- Put subtitles on their own `CanvasLayer` so they render above the letterbox bars (~1/8 screen height each).
- Preview cutscenes headlessly with `--render shots --frames 100 --fps 5`.
- Sync beats to clips with `await scene.Guard.walk.animation_event("arm_up")` and drive characters with `Locomotion3D` orders (`await scene.Guard.walk.walk_to(scene.Door, facing: scene.Hero)`).
