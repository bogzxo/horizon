# 2D: light, particles and sound

## `RenderPipeline2D`

How the scene is lit and drawn. The first enabled one counts.

| | Type | Without it | |
| --- | --- | --- | --- |
| `enabled` | bool | `true` | Whether it takes part in the game. |
| `preset` | unlit, direct, pbr, pathtraced, cinematic | `pbr` | Sets the lighting, the shadows, the rays, the bloom and the film curve in one. What is written after it wins. |
| `lighting_mode` | unlit, direct, pbr, pathtraced | `pbr` | `unlit` draws sprites as they are, `direct` adds lamps and shadows, `pbr` the maps of the sprites and `pathtraced` light that bounces. |
| `ambient` | color | `0xffffff` | The light that is everywhere. |
| `ambient_intensity` | float | `0.25` | How bright `ambient` is. |
| `shadows` | bool | `true` | Whether anything casts shadows. |
| `shadow_softness` | float | `0` | Makes every lamp bigger for its shadows, in units. |
| `gi_rays` | int | `4` | Rays that leave a point when it is path traced: 4, 16 or 64. |
| `gi_bounces` | int | `4` | How often traced light is thrown back. |
| `gi_intensity` | float | `1` | How much the traced light counts. |
| `gi_scale` | float | `0.5` | The resolution of the traced light, as a share of the viewport, from `0.1` to `1`. Smaller is quicker. |
| `bloom` | bool | `false` | Lets bright things glow. |
| `bloom_intensity` | float | `0.35` | How strong the glow is. |
| `bloom_threshold` | float | `0.8` | How bright something has to be to glow. |
| `tonemap` | none, reinhard, aces, agx | `none` | The film curve that brings bright light onto the screen. |
| `exposure` | float | `1` | What all light is multiplied by. |
| `set_preset(name: choice): bool` |  | | Sets the lighting, the shadows, the rays, the bloom and the film curve in one. `false` for a name nobody knows. |
| `is_preset(name: choice): bool` |  | | Whether this preset is the one that was set last. |
| `set_lighting_mode(mode: choice)` |  | | The same as setting `lighting_mode`. |
| `set_pathtracing(enabled: bool, rays: int, bounces: int)` |  | | Switches between `pathtraced` and `pbr`, and sets `gi_rays` and `gi_bounces`. |
| `set_shadows(enabled: bool, softness: float)` |  | | Sets `shadows` and `shadow_softness`. |
| `set_ambient(color: color, intensity: float)` |  | | Sets `ambient` and `ambient_intensity`. |
| `set_bloom(enabled: bool, intensity: float, threshold: float)` |  | | Sets `bloom`, `bloom_intensity` and `bloom_threshold`. |
| `set_tonemap(name: choice)` |  | | The same as setting `tonemap`. |
| `set_exposure(exposure: float)` |  | | The same as setting `exposure`. |

## `Light2D`

A lamp.

| | Type | Without it | |
| --- | --- | --- | --- |
| `type` | point, spot, directional | `point` | `point` shines in all directions, `spot` in a cone and `directional` everywhere from one side, like the sun. |
| `offset` | vec2 | `(0, 0)` | Where the lamp is, seen from the entity. |
| `range` | float | `128` | How far it shines, in units. |
| `intensity` | float | `1` | How bright it is. |
| `direction` | angle | `-90deg` | Where a spot or a sun shines. `0deg` is to the right and `-90deg` down. |
| `outer_angle` | angle | `45deg` | From the axis of the cone of a spot to its edge, as with a `SpotLight3D`. With `45deg` the cone is `90deg` wide. |
| `cone_softness` | float | `0.5` | How much of the edge of the cone fades, from `0` to `1`. |
| `shadow_distance` | float | `400` | How long the shadows of a sun are at most, in units. |
| `height` | float | `48` | How high it hangs over the scene. Low lamps bring out a normal map. |
| `softness` | float | `0` | How big the lamp itself is. The edges of its shadows get softer with it. |
| `bounce` | float | `1` | How much of its light goes on from what it falls on, when the scene is path traced. |
| `glow` | float | `0` | Light in the air around it. |
| `flicker` | float | `0` | How much it flickers, like a flame. |
| `falloff` | float | `2` | How steeply it gets darker towards its range. |
| `sprite_shadow` | float | `1` | How dark the shadows of sprites are, from `0` to `1`. |
| `enabled` | bool | `true` | Whether it is lit. |
| `cast_shadows` | bool | `true` | Whether things throw shadows in its light. |
| `color` | color | `0xffffff` | Red, green and blue, such as `0xff8a30`. |

## `ParticleEmitter2D`

Sparks, smoke, rain: many small things that are born here and fade.

| | Type | Without it | |
| --- | --- | --- | --- |
| `enabled` | bool | `true` | Whether it takes part in the game. |
| `emitting` | bool | `true` | Whether it makes particles by its rate. `burst` does not depend on it. |
| `rate` | float | `0` | How many are born in a second. With `0` it only makes what `burst` asks for. |
| `burst_at_start` | int | `0` | How many it makes at once when its entity appears. |
| `lifetime` | float | `2.5` | How many seconds each lives. |
| `speed` | float | `32` | In units a second. |
| `spread` | angle | `360deg` | How wide they spread around `direction`. `360deg` is all around. |
| `direction` | vec2 | `(0, 1)` | Where they fly. |
| `gravity` | vec2 | `(0, 0)` | What pulls them, in units a second in every second. |
| `particle_size` | float | `1` | Half the width of each, in units. |
| `max_particles` | int | `1024` | How many there can be at once. |
| `asset` | asset | `""` | An image for each. Without one they are dots. |
| `visible` | bool | `true` | Whether they are drawn. |
| `steady` | bool | `false` | Gives all of them the same speed. |
| `space` | world, local | `world` | In `world` they stay behind when the entity moves, in `local` they come along. |
| `stretch` | float | `0` | Draws them longer the faster they are, by this many seconds of their way. |
| `max_stretch` | float | `32` | How long `stretch` makes them at most, in units. |
| `start_color` | color | `0xffffff` | When they are born. |
| `end_color` | color | `0xffffff` | When they fade. |
| `start_emissive_strength` | float | `0` | How much light they give off when they are born. |
| `end_emissive_strength` | float | `0` | How much light they give off when they fade. |
| `lights` | bool | `true` | Whether particles that give off light shine on what is around them. |
| `sorting_layer` | layer | `0` | Layers are drawn from the lowest to the highest. A name from `layers` of `project.hor` or its number. |
| `order_in_layer` | int | `0` | Which is drawn first within a layer, the lowest. |
| `blend_mode` | alpha, additive, multiply, premultiplied, replace | `alpha` | How they are put over what is behind them. `additive` is good for fire and sparks. |
| `seed` | int | `24301` | The same number gives the same particles. |
| `burst(count: int)` |  | | Makes so many particles at once, whatever the `rate` is and also while `emitting` is off. |

## `AudioSource2D`

A sound with a place.

| | Type | Without it | |
| --- | --- | --- | --- |
| `enabled` | bool | `true` | Whether it takes part in the game. |
| `audio` | asset | `""` | The sound, a file such as `assets/audio/jump.wav`. |
| `bus` | music, effects, interface | `effects` | Which of the volume settings of the player it follows. |
| `volume` | float | `1` | `0` is silent. |
| `pitch` | float | `1` | `2` is an octave higher and twice as fast. |
| `loop` | bool | `false` | Starts again when it is over. |
| `autoplay` | bool | `false` | Starts with the scene. |
| `spatialize` | bool | `true` | Gets quieter with the distance and comes from its side. Music wants `false`. |
| `min_distance` | float | `64` | Closer than this it is as loud as it gets, in units. |
| `max_distance` | float | `800` | Farther than this it is silent. |
| `pan_spread` | float | `400` | How far beside the listener it comes from one side only. |
| `rolloff` | linear, logarithmic | `linear` | How it gets quieter between the two distances. |
| `play()` |  | | Starts the sound. |
| `stop()` |  | | Stops the sound. |

## `AudioListener2D`

The ears of the player.

| | Type | Without it | |
| --- | --- | --- | --- |
| `enabled` | bool | `true` | Whether it takes part in the game. |
