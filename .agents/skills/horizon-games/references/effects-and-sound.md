# Particles and sound

The examples belong to the game in [SKILL.md](../SKILL.md).

## 3D GPU particles

`ParticleEmitter3D` runs on the GPU so thousands of particles add zero script cost.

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

- Glowing particles use `lit: 0` with emissive strength in the thousands, while smoke and dust keep `lit: 1`.
- `drag > 0` is required for `wind` and `turbulence` to take effect, and `prewarm: true` fills continuous emitters at startup.
- `burst(count)` works even with `emitting: false`, and `burst_at_start: 40` with `duration: 0.1` handles spawned one-shot impacts.
- `max_particles` (default `1024`) caps `rate * lifetime`—raise it for dense rain or snow, or use `Environment3D` `rain`/`snow` for scene weather.

## Sound

- `play_sound("assets/audio/coin.wav", at: me.position, volume: 0.8, pitch: 1.2, bus: effects)` plays one-shot audio independently of the calling entity (omit `at` for non-positional audio).
- `AudioSource3D` attaches positional sound (`play()`, `stop()`, `loop`, `autoplay`) to an entity with wall `occlusion` and room `reverb`.
- 3D audio requires one `AudioListener3D` beside the active camera.
- `bus` is `music`, `effects`, or `interface`—scripts cannot set bus volume directly, so store user volume in settings and pass it via `volume`.
- Attach `Footsteps3D` plus one or more `FootstepSound3D { surface: gravel, audio: … }` beside `CharacterBody3D` to trigger surface-matched steps.
- Write full literal asset paths so `hidl check` verifies them and publishing bundles them (for dynamically constructed paths, list files under `keep` in `project.hor` to avoid `W005`).
- References: [api-3d-plants.md](api-3d-plants.md) for particles and [api-3d-physics.md](api-3d-physics.md) for audio.
