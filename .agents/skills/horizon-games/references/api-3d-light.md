# 3D: camera, light and environment

## `Camera3D`

Looks along the entity's -Z.

| | Type | Without it | |
| --- | --- | --- | --- |
| `enabled` | bool | `true` | Whether it takes part in the game. |
| `fov` | angle | `70deg` | Vertical, for a perspective camera. |
| `near` | float | `0.05` | Metres. What is closer is not drawn. |
| `active` | bool | `true` | Whether the game is seen through it. |
| `projection` | perspective, orthographic | `perspective` |  |
| `height` | float | `10` | From the bottom of the view to its top, for an orthographic camera. |
| `focal_length` | float? | `null` | Millimetres, as on a camera for 35 mm film: 24 for a wide view, 50 as the eye sees, 85 for a face. It stands in for `fov`, so a camera has one of the two. |
| `aperture` | float? | `null` | The f-number: 1.4 blurs much of what is out of focus and 16 hardly any. Left out, everything is sharp. |
| `focus_distance` | float | `10` | Metres to what is sharp, for a camera with an `aperture`. |
| `bokeh_blades` | int | `0` | The blades of the aperture, which give lamps out of focus their shape: 5 to 12, or 0 for a round one. |
| `motion_blur` | float | `0` | The share of a frame for which the shutter is open, from 0 to 1. What moves is blurred along its way. Film has 0.5. |
| `vignette` | float | `0` | How much darker the corners are, from 0 to 1. |
| `chromatic_aberration` | float | `0` | How far red and blue lie apart towards the edge of the image, from 0 to 1. |
| `lens_dirt_intensity` | float | `0` | How much dirt on the glass catches of what glows, from 0 to 1. It needs the `bloom` of the `Environment3D`. |
| `lens_dirt_texture` | asset | `""` | An image that is bright where the lens is dirty. Without one there is dust, and spots that dried. |
| `show(fade?: duration, ease?: choice): Task<bool>` |  | | Shows the game through this camera, and switches off the one that was `active`. With a `fade` the view goes over from there within that time, as in `scene.Door.eye.show(fade: 800ms)`, and without one it is a cut. `await` gives `true` once it is there, or `false` if another camera was shown before that. |
| `look_at(place?: place)` |  | | Keeps it turned to a place in the world or to an entity from now on, as the head of a `Locomotion3D`. Without one it stays as it is. |
| `screen_to_ray(point: vec2): Ray3D?` |  | | Where a point of the viewport looks from, and which way, as for `physics3d.raycast`. `(0, 0)` is the middle and 1 up is the upper edge, as `input.pointer()` has it. |
| `world_to_screen(place: vec3): vec2?` |  | | Where a place in the world is in the viewport, in the same numbers. `null` behind the camera. |

## `SpringArm3D`

Holds a camera behind its pivot and pulls it in when something is in between.

| | Type | Without it | |
| --- | --- | --- | --- |
| `enabled` | bool | `true` | Whether it takes part in the game. |
| `length` | float | `4` | Metres from the pivot to the camera, when nothing is in between. |
| `radius` | float | `0.2` | Metres of room the camera keeps to walls. |
| `layer` | layers | `all` | The layers that stop it. |
| `return_speed` | float | `8` | Metres a second at which it gets longer again. |

## `DirectionalLight3D`

Shines along the entity's -Z, like the sun.

| | Type | Without it | |
| --- | --- | --- | --- |
| `enabled` | bool | `true` | Whether it takes part in the game. |
| `color` | color | `0xffffff` | The color of its light. |
| `illuminance` | float | `90000` | Lux. |
| `angular_size` | angle | `0.53deg` | How large it looks in the sky, which softens its shadows. |
| `cast_shadows` | bool | `true` | Whether it casts shadows. |

## `OmniLight3D`

Shines in every direction.

| | Type | Without it | |
| --- | --- | --- | --- |
| `enabled` | bool | `true` | Whether it takes part in the game. |
| `color` | color | `0xffffff` | The color of its light. |
| `intensity` | float | `800` | Candela. |
| `range` | float | `10` | Metres its light reaches. |
| `source_radius` | float | `0.05` | Metres. A larger lamp has softer shadows and a larger highlight. What glows within 30 cm of it counts as its shade and lights nothing itself. |
| `cast_shadows` | bool | `false` | Whether it casts shadows. |

## `SpotLight3D`

Shines in a cone along the entity's -Z.

| | Type | Without it | |
| --- | --- | --- | --- |
| `enabled` | bool | `true` | Whether it takes part in the game. |
| `color` | color | `0xffffff` | The color of its light. |
| `intensity` | float | `800` | Candela. |
| `range` | float | `10` | Metres its light reaches. |
| `source_radius` | float | `0.05` | Metres. A larger lamp has softer shadows and a larger highlight. What glows within 30 cm of it counts as its shade and lights nothing itself. |
| `cast_shadows` | bool | `false` | Whether it casts shadows. |
| `inner_angle` | angle | `20deg` | The angle from the axis to where the light starts to fall off. |
| `outer_angle` | angle | `35deg` | The angle from the axis to where it ends. |

## `Environment3D`

Sky, light from everywhere, fog, wind, weather, and how the camera shows it all, for the whole scene. What belongs together stands in a block, as in `fog: { density: 0.02 }`. A scene has one: of several that are switched on, the first counts.

| | Type | Without it | |
| --- | --- | --- | --- |
| `enabled` | bool | `true` | Whether it takes part in the game. |
| `time_of_day` | float? | `null` | Hours from 0 to 24, which say where sun, moon and stars are and how bright they are. Left out, the `DirectionalLight3D` of the scene is the sun. |
| `day_length` | float | `0` | Seconds that a whole day takes. With 0 it stays the `time_of_day` that it is. |
| `day_phase` | night, dawn, day, dusk | | Only to read. What part of the day it is, or `null` without a `time_of_day`. `on_day_phase` is told of each new one. |
| `blend_to(preset: asset, time?: duration): Task<bool>` |  | | Goes over to a preset of the project, as in `environment.blend_to(environments.storm, time: 20s)`, which is the file `storm.environment.hor`. What the preset doesn't name stays as it is. Without `time` it is there at once. `await` waits for it and gives `true` when all of it is there. Whoever sets one of its values on the way keeps that value. |
| `sky` | [a group](#environment3dsky) | | What is behind everything, and the light that comes from there. |
| `gi` | [a group](#environment3dgi) | | Global illumination: light that bounced off something, or comes from everywhere. |
| `fog` | [a group](#environment3dfog) | | Fog over the whole scene, which light shines through. |
| `wind` | [a group](#environment3dwind) | | The wind. Plants, smoke, light bodies, water and rain go by it. |
| `weather` | [a group](#environment3dweather) | | Clouds, rain, snow and thunder. They make the ground wet and fall as drops on the camera. |
| `exposure` | [a group](#environment3dexposure) | | How bright the camera shows what it sees. |
| `bloom` | [a group](#environment3dbloom) | | The glow around bright things. |
| `grading` | [a group](#environment3dgrading) | | The look of the finished colors. |
| `quality` | auto, performance, balanced, quality, cinematic | `auto` | How much of the GPU the scene may use. `auto` takes what suits the GPU. The other fields go before it, and `pipeline3d.set_preset` before all of them. |
| `shadows` | auto, performance, balanced, quality, cinematic | `auto` | Shadows as this quality has them. `auto` for that of the scene. |
| `textures` | auto, performance, balanced, quality, cinematic | `auto` | How sharp textures are, in the same way. |
| `foliage` | auto, performance, balanced, quality, cinematic | `auto` | How many plants there are, in the same way: blades of grass and what is painted among them. Those of a lower quality stand at the same places in a higher one. |
| `foliage_amount` | float | `1` | More or fewer plants than the quality has. `0.5` is half of them, and `0` leaves only the kinds with `scales_with_quality: false`. |
| `ambient_occlusion` | auto, on, off | `auto` | Whether corners and gaps are darker. `auto` leaves it to `quality`. |
| `reflections` | auto, on, off | `auto` | Whether smooth surfaces mirror what the screen shows. Without it only probes and the sky. `auto` leaves it to `quality`. |
| `antialiasing` | bool | `true` | Whether edges are smoothed. |
| `lod_error` | float? | `null` | How far, in pixels, the drawn meshes may be from the finest ones. Left out, `quality` decides. |
| `triangle_budget` | int? | `null` | The triangles to draw at most. Left out, `quality` decides. |
| `lod_distance` | float? | `null` | Metres from which on meshes get coarser with the distance. Left out, `quality` decides. |

### `Environment3D.sky`

What is behind everything, and the light that comes from there.

| | Type | Without it | |
| --- | --- | --- | --- |
| `mode` | atmosphere, color, none | `atmosphere` | `atmosphere` goes by the sun, and `color` is the same everywhere. |
| `color` | color | `(0.4, 0.6, 0.9, 1)` | The color of a sky with the `mode: color`. |
| `intensity` | float | `1` | How bright the sky is. |
| `sun_color` | color | `0xffffff` | The color of the sun that a `time_of_day` moves. The air makes it red by itself when it is low. |
| `sun_intensity` | float | `90000` | How bright that sun is, in lux. At noon it has 90000, and an overcast day a few thousand. |

### `Environment3D.gi`

Global illumination: light that bounced off something, or comes from everywhere.

| | Type | Without it | |
| --- | --- | --- | --- |
| `mode` | auto, off, sky, probes | `auto` | How light that bounced is worked out. `auto` leaves it to `quality`. |
| `intensity` | float | `1` | How strong bounced light is. |
| `ambient_color` | color | `0x000000` | The color of light from everywhere, for a scene without bounced light. |
| `ambient_intensity` | float | `10000` | How strong that light is, in lux. The sun has 90000. |

### `Environment3D.fog`

Fog over the whole scene, which light shines through.

| | Type | Without it | |
| --- | --- | --- | --- |
| `density` | float | `0` | How thick it is. 0 is no fog, 0.02 a haze over the land, and 0.2 hides what is 20 metres away. |
| `height` | float | `0` | Up to here the fog is as thick as `density` says. |
| `falloff` | float | `0.1` | How fast the fog gets thinner above `height`. |
| `anisotropy` | float | `0.3` | Where fog sends the light that falls into it, from -1, back towards the light, to 1, straight on. |
| `color` | color | `0xffffff` | The color of the fog. |

### `Environment3D.wind`

The wind. Plants, smoke, light bodies, water and rain go by it.

| | Type | Without it | |
| --- | --- | --- | --- |
| `strength` | float | `0` | How strong the wind is, from 0 for none to 1 for a gale of 17 metres a second. |
| `direction` | angle | `0deg` | Where the wind blows to, around the y axis. `0deg` is along x, `90deg` along z. |
| `gusts` | float | `1` | How much the wind comes and goes, from 0 for a steady one to 1. |

### `Environment3D.weather`

Clouds, rain, snow and thunder. They make the ground wet and fall as drops on the camera.

| | Type | Without it | |
| --- | --- | --- | --- |
| `clouds` | float | `0` | How much of the sky clouds cover, from 0 to 1. Under them it is darker, and everything dries more slowly. Rain doesn't bring any by itself. |
| `rain` | float | `0` | How much it rains, from 0 for not at all to 1 for a cloudburst. What lies under the open sky gets wet. |
| `snow` | float | `0` | How much it snows, from 0 for not at all to 1. |
| `thunder` | float | `0` | How much lightning comes by itself, from 0 for none to 1, where it strikes about every 5 seconds somewhere around the camera. |
| `temperature` | float | `15` | Degrees Celsius. Warm air dries faster, and snow melts above 0. |
| `dry_time` | float | `180` | Seconds after which soaked ground is dry again, at 20 degrees in the sun and without wind. |
| `volume` | float | `1` | How loud wind, rain and thunder are heard, from 0 for not at all to 1. |

### `Environment3D.exposure`

How bright the camera shows what it sees.

| | Type | Without it | |
| --- | --- | --- | --- |
| `mode` | auto, manual | `auto` | `auto` goes by how bright the view is, as eyes do, and `manual` by `ev100`. |
| `ev100` | float | `15` | Of a `manual` exposure, as a camera has it at ISO 100: 15 for full sun, 5 to 8 for a lit room. |
| `bias` | float | `0` | Makes the view brighter above 0 and darker below. 1 is twice as bright. |
| `speed_up` | float | `3` | How fast an `auto` exposure follows when it gets brighter. With 3 it is most of the way there in a second. |
| `speed_down` | float | `1` | How fast it follows when it gets darker. Eyes take longer for that. |
| `histogram_clip` | float | `0.05` | The share of the darkest and of the brightest pixels that doesn't count for an `auto` exposure, from 0 to 0.45. |

### `Environment3D.bloom`

The glow around bright things.

| | Type | Without it | |
| --- | --- | --- | --- |
| `intensity` | float | `0.3` | How strong the glow around bright things is. 0 is none. |
| `threshold` | float | `1` | How bright something has to be to glow. |

### `Environment3D.grading`

The look of the finished colors.

| | Type | Without it | |
| --- | --- | --- | --- |
| `tonemap` | none, aces, agx, reinhard | `aces` | How bright light is brought into what a screen can show. `reinhard` only softens the brightest, for a look that is graded by hand. |
| `white_temperature` | float | `6500` | The color of light that looks white, in kelvin. |
| `white_tint` | float | `0` | How much greener that light is, from -1 to 1. |
| `lift` | vec3 | `(0, 0, 0)` | What black becomes in red, green and blue. White stays as it is. |
| `gamma` | vec3 | `(1, 1, 1)` | Above 1, what lies between black and white gets brighter, in red, green and blue. |
| `gain` | vec3 | `(1, 1, 1)` | Times the light in red, green and blue, before `tonemap`. |
| `saturation` | float | `1` | 0 is grey, and 1 leaves colors as they are. |
| `contrast` | float | `1` | How much further apart dark and bright get. 1 leaves them. |
| `lut` | asset | `""` | A `.cube` file with a table for the finished colors, from any program for grading. |
| `lut_intensity` | float | `1` | How much of that table counts, from 0 to 1. |
| `storm_response` | float | `0.5` | How much clouds and rain make the colors duller and cooler, from 0 for not at all to 1. |

## `EnvironmentVolume3D`

A place with fog, exposure, bloom and color grading of its own. Its shape is that of the `Collider3D` beside it: a box, a sphere, a capsule or a cylinder.

| | Type | Without it | |
| --- | --- | --- | --- |
| `enabled` | bool | `true` | Whether it takes part in the game. |
| `preset` | asset | `""` | The preset that counts in there, as in `environments/cave.environment.hor`: what it says about fog, exposure, bloom and color grading. |
| `blend` | float | `2` | Metres outside of the shape over which it fades in. |
| `priority` | int | `0` | One with a higher number lies over the others. Those with the same number share the place where they overlap. |
| `intensity` | float | `1` | How much of the preset counts, from 0 to 1. |

## `LightProbeVolume3D`

Bounced light for everything inside its box, also the walls at its edge.

| | Type | Without it | |
| --- | --- | --- | --- |
| `enabled` | bool | `true` | Whether it takes part in the game. |
| `size` | vec3 | `(10, 4, 10)` | Of its box, around the entity. |
| `spacing` | float | `1` | Metres from one probe to the next. |
| `blend` | float | `0.5` | How far outside the box it fades. |
| `priority` | int | `0` | The higher one wins where boxes overlap. |

## `ReflectionProbe3D`

Reflections for everything inside its box.

| | Type | Without it | |
| --- | --- | --- | --- |
| `enabled` | bool | `true` | Whether it takes part in the game. |
| `size` | vec3 | `(10, 10, 10)` | Of its box, around the entity. |
| `blend` | float | `1` | How far inside the box's edge it fades. |
| `refresh` | once, always | `once` | `once` is when it is placed or moved. |
| `priority` | int | `0` | The higher one wins where boxes overlap. |
