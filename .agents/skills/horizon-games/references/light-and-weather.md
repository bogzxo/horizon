# Light, sky, weather and image

The examples belong to the game in [SKILL.md](../SKILL.md).

## Scene lighting and probes

Every 3D scene needs a light source and an `Environment3D`; interiors also need lamps and a `LightProbeVolume3D`.

| Component | Engine behavior |
| --- | --- |
| `DirectionalLight3D` (or `Environment3D` `time_of_day`) | Shadows, sky, sky ambient, auto-exposure |
| `OmniLight3D`, `SpotLight3D` | Physical falloff and soft shadows when `cast_shadows: true` |
| `LightProbeVolume3D` | Bakes and caches GI bounced light on first start (required indoors so sky light does not leak through walls) |
| `ReflectionProbe3D` | Captures local specular reflections inside its box |
| `quality: auto` (default) | Scales shadows, textures, plants, and reflections to the GPU |

```hor file=scenes/House.scene.hor
scene 3d
entity Sky {
    rotation: (-35, 40, 0),
    DirectionalLight3D sun {},
    Environment3D environment {
        fog: { density: 0.004 },
        bloom: { intensity: 0.2 },
    },
}
entity Room {
    position: (0, 1.5, 0),
    layer: world,
    PrototypeBlock3D walls {
        shape: hollow_room,
        size: (8, 3, 6),
        opening: (0, 0, 1.2, 2.2),
    },
    LightProbeVolume3D probes {
        size: (8, 3, 6),
        spacing: 1,
    },
    entity Lamp {
        position: (0, 1, 0),
        OmniLight3D light {
            color: 0xffd0a0,
            intensity: 120,
            range: 8,
            cast_shadows: true,
        },
    },
}
entity View {
    position: (0, 1.7, 2.4),
    Camera3D camera {},
}
```

- Sun `illuminance` uses lux (`90000` noon, `10000` overcast/evening, `0.3` full moon).
- Lamp `intensity` uses candela (`1` candle, `60` to `150` room lamp), and auto-exposure balances indoor/outdoor contrast.
- Lamps with `cast_shadows: false` leak through walls—enable shadows on key lights and keep `range` tight because cost scales with overlapping lights per pixel.
- Give glowing fixtures a `Material3D` with `emission: { color: 0xffd9a0, strength: 4 }`, and place shadow-casting bulbs `20 cm` below solid shades so the mesh does not shadow its own lamp.
- Night street recipe: `time_of_day: 23`, `exposure: { bias: -0.4 }`, and lamps at `intensity: 120`, `range: 12`.

## Presets, time of day and weather

`*.environment.hor` files define and inherit `sky`, `gi`, `fog`, `wind`, `weather`, `exposure`, `bloom`, and `grading` groups:

```hor file=environments/rain.environment.hor
environment Rain {
    fog: { density: 0.02 },
    wind: { strength: 0.4 },
    weather: {
        rain: 0.6,
        clouds: 0.9,
    },
}
```

```hor file=environments/storm.environment.hor
environment Storm: environments.rain {
    wind: { strength: 0.9 },
    weather: {
        rain: 1,
        clouds: 1,
        thunder: 1,
    },
    exposure: { bias: -0.5 },
}
```

```hor file=scripts/Weather.hor
namespace Coins;

/// A storm comes up and goes again. Lamps with the tag `lamp` burn while it is dark.
behaviour Weather(calm: duration = 60s, lasts: duration = 40s) {
    on ready {
        while true {
            await this.calm;
            await environment.blend_to(environments.storm, time: 20s);
            await this.lasts;
            await weather.change(rain: 0, thunder: 0, clouds: 0.2, wind: 0.2, time: 15s);
        }
    }

    func on_day_phase(phase) {
        let is_dark = phase == dusk || phase == night;
        for one in world.query(lamp) { one.enabled = is_dark; }
    }
}
```

- Mutate or `tween` individual `environment` fields (`environment.fog.density = 0.4;`)—assigning an entire group object is not supported.
- Read live weather state via `weather.rain`, `weather.wetness`, `weather.puddles`, `weather.wind_at(place)`, `weather.reaches(place)` (unroofed check), and trigger bolts with `weather.lightning(at: place)`.
- Rain requires `clouds` as well, and `wind` (`0` to `1`) automatically drives plants, smoke, water, light bodies, and rain.
- Setting `time_of_day` on `Environment3D` creates its own sun, moon, and stars (omit `DirectionalLight3D`, which does not shine beside it).
- `day_length: 1200` runs a full day in 20 minutes and fires `on_day_phase(phase)` with `night`, `dawn`, `day`, or `dusk`.
- **Photosensitivity warning:** whenever lightning is used, expose `pipeline3d.soft_flashes = true` in game settings because rapid flashes can harm players with epilepsy.
- Place `FogVolume3D mist { shape: sphere, size: (14, 2, 10), density: 0.15 }` for mist in one place, and set `fog.shafts` (0 to 2) for the strength of light shafts.
- Pair `EnvironmentVolume3D` with a sensor `Collider3D` for localized fog, exposure, bloom, and grading presets.

Declare `lamp` in `project.hor` `tags` before querying it:

```hor file=project.hor
project {
    name: "Coins",
    namespace: Coins,
    version: 0.1.0,
    typing: checked,
    entry_scene: "scenes/Main.scene.hor",
    layers: [world, actors],
    tags: [player, coin, lamp],
}
```

All fields: [api-3d-light.md](api-3d-light.md).
