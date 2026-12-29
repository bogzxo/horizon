# 2D: light, particles and sound

## `RenderPipeline2D`

Lighting and rendering settings of the scene. The first enabled one is used.

| | Type | Without it | |
| --- | --- | --- | --- |
| `enabled` | bool | `true` | Whether it is active. |
| `preset` | unlit, direct, pbr, pathtraced, cinematic | `pbr` | Sets lighting, shadows, rays, bloom and tone mapping together. Fields set after it override it. |
| `lighting_mode` | unlit, direct, pbr, pathtraced | `pbr` | `unlit` draws sprites without lighting, `direct` adds lights and shadows, `pbr` uses sprite material maps, and `pathtraced` adds bounced light. |
| `ambient` | color | `0xffffff` | The color of the ambient light. |
| `ambient_intensity` | float | `0.25` | Brightness of `ambient`. |
| `shadows` | bool | `true` | Whether shadows are cast. |
| `shadow_softness` | float | `0` | Increases the size of every light for softer shadows, in units. |
| `gi_rays` | int | `4` | Rays per point for path tracing: 4, 16 or 64. |
| `gi_bounces` | int | `4` | Number of light bounces for path tracing. |
| `gi_intensity` | float | `1` | Strength of path-traced light. |
| `gi_scale` | float | `0.5` | Resolution of path-traced light as a fraction of the viewport, from `0.1` to `1`. Lower is faster. |
| `bloom` | bool | `false` | Adds a glow to bright areas. |
| `bloom_intensity` | float | `0.35` | Strength of the bloom. |
| `bloom_threshold` | float | `0.8` | Minimum brightness for bloom. |
| `tonemap` | none, reinhard, aces, agx | `none` | The tone mapping curve. |
| `exposure` | float | `1` | Factor for the overall brightness. |
| `set_preset(name: choice): bool` |  | | Sets lighting, shadows, rays, bloom and tone mapping together. Returns `false` for an unknown name. |
| `is_preset(name: choice): bool` |  | | Whether this preset was set last. |
| `set_lighting_mode(mode: choice)` |  | | Same as setting `lighting_mode`. |
| `set_pathtracing(enabled: bool, rays: int, bounces: int)` |  | | Switches between `pathtraced` and `pbr`, and sets `gi_rays` and `gi_bounces`. |
| `set_shadows(enabled: bool, softness: float)` |  | | Sets `shadows` and `shadow_softness`. |
| `set_ambient(color: color, intensity: float)` |  | | Sets `ambient` and `ambient_intensity`. |
| `set_bloom(enabled: bool, intensity: float, threshold: float)` |  | | Sets `bloom`, `bloom_intensity` and `bloom_threshold`. |
| `set_tonemap(name: choice)` |  | | Same as setting `tonemap`. |
| `set_exposure(exposure: float)` |  | | Same as setting `exposure`. |

## `Light2D`

A light.

| | Type | Without it | |
| --- | --- | --- | --- |
| `type` | point, spot, directional | `point` | `point` shines in all directions, `spot` in a cone, and `directional` everywhere from one side, like the sun. |
| `offset` | vec2 | `(0, 0)` | Offset of the light from the entity. |
| `range` | float | `128` | Range in units. |
| `intensity` | float | `1` | Brightness. |
| `direction` | angle | `-90deg` | Direction of a spot or directional light. `0deg` is right, `-90deg` is down. |
| `outer_angle` | angle | `45deg` | Half angle of the cone, as for a `SpotLight3D`. `45deg` creates a cone of `90deg`. |
| `cone_softness` | float | `0.5` | Softness of the cone's edge, from `0` to `1`. |
| `shadow_distance` | float | `400` | Maximum shadow length of a directional light, in units. |
| `height` | float | `48` | Height above the scene. Low lights make normal maps more visible. |
| `softness` | float | `0` | Size of the light source. Larger sources have softer shadows. |
| `bounce` | float | `1` | Strength of its bounced light with path tracing. |
| `glow` | float | `0` | Light scattered in the air around it. |
| `flicker` | float | `0` | Strength of flickering, like a flame. |
| `falloff` | float | `2` | Falloff towards its range. |
| `sprite_shadow` | float | `1` | Darkness of sprite shadows, from `0` to `1`. |
| `enabled` | bool | `true` | Whether the light is on. |
| `cast_shadows` | bool | `true` | Whether it casts shadows. |
| `color` | color | `0xffffff` | The color, for example `0xff8a30`. |

## `ParticleEmitter2D`

Emits particles, for example sparks, smoke or rain.

| | Type | Without it | |
| --- | --- | --- | --- |
| `enabled` | bool | `true` | Whether it is active. |
| `emitting` | bool | `true` | Whether it emits particles at its rate. Doesn't affect `burst`. |
| `rate` | float | `0` | Particles per second. With `0`, only `burst` emits particles. |
| `burst_at_start` | int | `0` | Number of particles emitted when the entity appears. |
| `lifetime` | float | `2.5` | Lifetime of a particle in seconds. |
| `speed` | float | `32` | In units per second. |
| `spread` | angle | `360deg` | Spread around `direction`. `360deg` is all directions. |
| `direction` | vec2 | `(0, 1)` | Direction of movement. |
| `gravity` | vec2 | `(0, 0)` | Gravity in units/s². |
| `particle_size` | float | `1` | Half the width of a particle, in units. |
| `max_particles` | int | `1024` | Maximum number of particles. |
| `asset` | asset | `""` | The particle image. By default, particles are dots. |
| `visible` | bool | `true` | Whether they are visible. |
| `steady` | bool | `false` | Uses the same speed for all particles. |
| `space` | world, local | `world` | `world` keeps particles in place when the entity moves, `local` moves them with it. |
| `stretch` | float | `0` | Stretches particles by their speed, as seconds of movement. |
| `max_stretch` | float | `32` | Maximum length with `stretch`, in units. |
| `start_color` | color | `0xffffff` | Color at the start of their lifetime. |
| `end_color` | color | `0xffffff` | Color at the end of their lifetime. |
| `start_emissive_strength` | float | `0` | Emitted light at the start of their lifetime. |
| `end_emissive_strength` | float | `0` | Emitted light at the end of their lifetime. |
| `lights` | bool | `true` | Whether glowing particles light their surroundings. |
| `sorting_layer` | layer | `0` | The draw layer, from lowest to highest. A name from `layers` in `project.hor` or a number. |
| `order_in_layer` | int | `0` | Draw order within a layer. The lowest is drawn first. |
| `blend_mode` | alpha, additive, multiply, premultiplied, replace | `alpha` | Blend mode. Use `additive` for fire and sparks. |
| `seed` | int | `24301` | Random seed. The same number creates the same particles. |
| `burst(count: int)` |  | | Emits a number of particles at once, independent of `rate` and `emitting`. |

## `AudioSource2D`

A sound with a position.

| | Type | Without it | |
| --- | --- | --- | --- |
| `enabled` | bool | `true` | Whether it is active. |
| `audio` | asset | `""` | The sound file, for example `assets/audio/jump.wav`. |
| `bus` | music, effects, interface | `effects` | The volume setting that controls it. |
| `volume` | float | `1` | `0` is silent. |
| `pitch` | float | `1` | `2` is one octave higher and twice as fast. |
| `loop` | bool | `false` | Repeats the sound. |
| `autoplay` | bool | `false` | Starts with the scene. |
| `spatialize` | bool | `true` | Volume and stereo position depend on the distance and direction. Use `false` for music. |
| `min_distance` | float | `64` | Distance up to which it has full volume, in units. |
| `max_distance` | float | `800` | Distance from which it is silent. |
| `pan_spread` | float | `400` | Horizontal distance at which it is only heard on one side. |
| `rolloff` | linear, logarithmic | `linear` | Volume curve between the two distances. |
| `play()` |  | | Starts the sound. |
| `stop()` |  | | Stops the sound. |

## `AudioListener2D`

The position from which sounds are heard.

| | Type | Without it | |
| --- | --- | --- | --- |
| `enabled` | bool | `true` | Whether it is active. |
