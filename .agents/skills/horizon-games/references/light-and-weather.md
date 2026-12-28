# Light, sky, weather and image

The examples belong to the game in [SKILL.md](../SKILL.md).

## What to place, and what the engine does by itself

A scene needs one sun and one `Environment3D`. Rooms get lamps, and a volume of light probes.

| You place | The engine does |
| --- | --- |
| `DirectionalLight3D`, turned by the `rotation` of its entity, or `time_of_day` in the `Environment3D` | Shadows, sky, light from the sky, exposure |
| `OmniLight3D`, `SpotLight3D` where lamps are | Falloff in physical units, soft shadows if `cast_shadows: true` |
| `LightProbeVolume3D` around a room or a street | Finds the bounced light at the first start and keeps it in a file. Needed indoors: without it the sky shines through walls |
| `ReflectionProbe3D` in a room with smooth surfaces | Renders what they reflect outside of the image |
| `quality: auto` (the default) | Chooses shadows, textures, plants and reflections by the GPU |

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

- `illuminance` of the sun is in lux: 90000 for noon, 10000 for a cloudy day or a low evening sun, 0.3 for a full moon. `intensity` of lamps is in candela:
  a candle has 1, a room lamp 60 to 150. The exposure adapts, so a room is not black beside a sunny street.
- Lamps with `cast_shadows: false` shine through walls. Turn shadows on for those that matter, and keep `range` as short as it looks right:
  the cost is how many lamps reach the same pixel.
- What glows takes a `Material3D` with `emissive` and `emissive_strength`. A glowing shade within 30 cm of a lamp only looks bright.
  A lamp with `cast_shadows: true` inside a bulb is shadowed by it: put the light 20 cm below the bulb.
- A street at night: `time_of_day: 23`, `exposure: { bias: -0.4 }`, lamps with `intensity: 120` and `range: 12`.

## Presets, time of day

A file `*.environment.hor` holds the groups `sky`, `gi`, `fog`, `wind`, `weather`, `exposure`, `bloom`, `grading`, and builds on others:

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

- `environment` in a script is the `Environment3D` of the scene: `environment.fog.density = 0.4;`, `tween(environment.fog.density, …)`.
  A group as a whole can't be set.
- `weather` is how it is now: `weather.rain`, `weather.wetness`, `weather.puddles`, `weather.wind_at(place)`, `weather.reaches(place)`
  (no roof above), `weather.lightning(at: place)`.
- Rain needs clouds as well, `wind` goes from 0 to 1 for a gale. Plants, smoke, water, light bodies and rain follow the wind by themselves.
- `time_of_day: 18.5` in the `Environment3D` gives it a sun, a moon and stars of its own. Then leave the `DirectionalLight3D` out: it doesn't
  shine beside it. `day_length: 1200` lets a day pass in 20 minutes. `on_day_phase(phase)` tells of `night`, `dawn`, `day`, `dusk`.
- Offer players `pipeline3d.soft_flashes = true` in the settings if there is lightning. Quick flashes can harm people with epilepsy.
- `EnvironmentVolume3D` beside a sensor `Collider3D` gives one place its own fog, exposure, bloom and colors from a preset.

Add the tag to the project before you use it:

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
