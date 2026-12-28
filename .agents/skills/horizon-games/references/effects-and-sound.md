# Particles and sound

The examples belong to the game in [SKILL.md](../SKILL.md).

## Particles

`ParticleEmitter3D` runs on the GPU, so thousands cost the scripts nothing.

```hor file=prefabs/fire.prefab.hor
prefab 3d
entity Fire {
    Fire fire {},
    ParticleEmitter3D flames {
        rate: 46,
        lifetime: 0.6,
        shape: disc,
        size: (0.4, 0, 0.4),
        spread: 20deg,
        speed: 0.9,
        gravity: (0, 1.3, 0),
        drag: 0.5,
        turbulence: 0.5,
        sprite: smoke,
        start_size: 0.28,
        end_size: 0.08,
        stretch: 0.18,
        start_color: (1, 0.69, 0.25, 0.8),
        end_color: (0.94, 0.25, 0.03, 0.4),
        start_emissive_strength: 30000,
        end_emissive_strength: 8000,
        fade_out: 0.5,
        lit: 0,
    },
    ParticleEmitter3D sparks {
        rate: 0,
        lifetime: 1.6,
        spread: 60deg,
        speed: 2.5,
        gravity: (0, -2, 0),
        sprite: spark,
        start_size: 0.02,
        end_size: 0.01,
        stretch: 0.04,
        start_color: 0xffc070,
        end_color: 0xff5010,
        start_emissive_strength: 20000,
        lit: 0,
        blend_mode: additive,
        collision: bounces,
    },
    OmniLight3D light {
        color: 0xff9040,
        intensity: 80,
        range: 7,
    },
    AudioSource3D crackle {
        audio: "assets/audio/fire.ogg",
        loop: true,
        autoplay: true,
        max_distance: 15,
    },
}
```

```hor file=scripts/Fire.hor
namespace Coins;

/// Flickers, and throws sparks now and then.
behaviour Fire(pause: duration = 4s) for prefabs.fire {
    on ready {
        while true {
            await this.pause * random.float(0.5, 1.5);
            me.sparks.burst(random.int(20, 40));
        }
    }
    on tick(dt) { me.light.intensity = 80 + random.float(-10, 10); }

public:
    func put_out() {
        me.flames.emitting = false;
        me.crackle.stop();
        await tween(me.light.intensity, to: 0, time: 1s);
        me.enabled = false;
    }
}
```

- What glows has `lit: 0` and an emissive strength of thousands. Smoke and dust keep `lit: 1` and are lit by sun and lamps.
- `drag` above 0 is needed for `wind` and `turbulence`. `prewarm: true` starts smoke or rain as if it had run for long.
- `burst(count)` also works while `emitting` is false. `burst_at_start: 40` with `duration: 0.1` is an impact that a script spawns.
- `max_particles` (1024) limits `rate` × `lifetime`. Raise it for rain and snow.
- Weather needs no emitter: set `rain` or `snow` in the `Environment3D`.

## Sound

- `play_sound("assets/audio/coin.wav", at: me.position, volume: 0.8, pitch: 1.2, bus: effects)` plays once and needs no entity, so the
  entity may be destroyed right away. Without `at` it is the same everywhere.
- `AudioSource3D` belongs to an entity: `play()`, `stop()`, `loop`, `autoplay`. Walls muffle it (`occlusion`), rooms echo (`reverb`).
- 3D sound needs one `AudioListener3D`, beside the camera.
- `bus` is `music`, `effects` or `interface`. Scripts can't set the volume of a bus: keep it in the settings and pass it as `volume`.
- `Footsteps3D` beside a `CharacterBody3D` plays a step each time a foot comes down. A `FootstepSound3D { surface: gravel, audio: … }` beside
  it is for one kind of ground. The ground says it by its `surface`.
- Paths of files are written out in full. The checker finds a wrong one, and publishing packs only files that it finds named. For a path
  that a script builds, list the files under `keep` in `project.hor` (warning W005).

All fields: [api-3d-light.md](api-3d-light.md) for particles, [api-3d-physics.md](api-3d-physics.md) for sound.
