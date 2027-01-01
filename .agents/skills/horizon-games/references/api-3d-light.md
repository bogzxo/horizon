# 3D: camera, light and environment

## `Camera3D`

Looks along the entity's -Z.

| | Type | Without it | |
| --- | --- | --- | --- |
| `enabled` | bool | `true` | Whether it is active. |
| `fov` | angle | `70deg` | Vertical field of view of a perspective camera. |
| `near` | float | `0.05` | Near plane in meters. Anything closer isn't drawn. |
| `active` | bool | `true` | Whether this is the active camera. |
| `projection` | perspective, orthographic | `perspective` |  |
| `height` | float | `10` | Height of the view of an orthographic camera. |
| `focal_length` | float? | `null` | Focal length in millimeters for 35 mm film: 24 for wide angle, 50 for normal, 85 for portraits. An alternative to `fov`, so only one of the two can be set. |
| `aperture` | float? | `null` | The f-number. 1.4 blurs strongly out of focus, 16 hardly. If not set, everything is in focus. |
| `focus_distance` | float | `10` | Focus distance in meters. Requires `aperture`. |
| `bokeh_blades` | int | `0` | Number of aperture blades, which shape blurred lights: 5 to 12, or 0 for a round aperture. |
| `motion_blur` | float | `0` | Motion blur as the fraction of a frame the shutter is open, from 0 to 1. Film uses 0.5. |
| `vignette` | float | `0` | Strength of darker corners, from 0 to 1. |
| `chromatic_aberration` | float | `0` | Offset of red and blue towards the edge of the image, from 0 to 1. |
| `lens_dirt_intensity` | float | `0` | Strength of lens dirt in glowing areas, from 0 to 1. Requires `bloom` of the `Environment3D`. |
| `lens_dirt_texture` | asset | `""` | Texture of the lens dirt, bright where the lens is dirty. By default, dust and dried spots. |
| `show(fade?: duration, ease?: choice): Task<bool>` |  | | Makes this camera active and deactivates the previous one. With `fade`, the view blends within that time, for example `scene.Door.eye.show(fade: 800ms)`. Without it, the view cuts. `await` returns `true` when finished, or `false` if another camera was shown first. |
| `look_at(place?: place)` |  | | Keeps the camera turned towards a world position or an entity, like the head of a `Locomotion3D`. Without an argument, it stops following. |
| `screen_to_ray(point: vec2): Ray3D?` |  | | Converts viewport coordinates to a ray for `physics3d.raycast`. `(0, 0)` is the center and Y 1 the top edge, as in `input.pointer()`. |
| `world_to_screen(place: vec3): vec2?` |  | | Converts a world position to viewport coordinates. Returns `null` behind the camera. |

## `SpringArm3D`

Keeps a camera at a distance behind its pivot and moves it closer if something is in between.

| | Type | Without it | |
| --- | --- | --- | --- |
| `enabled` | bool | `true` | Whether it is active. |
| `length` | float | `4` | Maximum distance from the pivot to the camera in meters. |
| `radius` | float | `0.2` | Minimum distance to walls in meters. |
| `layer` | layers | `all` | The layers that block it. |
| `return_speed` | float | `8` | Speed at which it returns to its full length, in m/s. |

## `DirectionalLight3D`

Directional light along the entity's -Z, like the sun.

| | Type | Without it | |
| --- | --- | --- | --- |
| `enabled` | bool | `true` | Whether it is active. |
| `color` | color | `0xffffff` | Light color. |
| `illuminance` | float | `90000` | Lux. |
| `angular_size` | angle | `0.53deg` | Apparent size in the sky. Larger values have softer shadows. |
| `cast_shadows` | bool | `true` | Whether it casts shadows. |

## `OmniLight3D`

Light in all directions.

| | Type | Without it | |
| --- | --- | --- | --- |
| `enabled` | bool | `true` | Whether it is active. |
| `color` | color | `0xffffff` | Light color. |
| `intensity` | float | `800` | Candela. |
| `range` | float | `10` | Range in meters. |
| `source_radius` | float | `0.05` | Size in meters. Larger lights have softer shadows and larger highlights. Glowing objects within 30 cm count as its lampshade and emit no light of their own. |
| `cast_shadows` | bool | `false` | Whether it casts shadows. |

## `SpotLight3D`

Light in a cone along the entity's -Z.

| | Type | Without it | |
| --- | --- | --- | --- |
| `enabled` | bool | `true` | Whether it is active. |
| `color` | color | `0xffffff` | Light color. |
| `intensity` | float | `800` | Candela. |
| `range` | float | `10` | Range in meters. |
| `source_radius` | float | `0.05` | Size in meters. Larger lights have softer shadows and larger highlights. Glowing objects within 30 cm count as its lampshade and emit no light of their own. |
| `cast_shadows` | bool | `false` | Whether it casts shadows. |
| `inner_angle` | angle | `20deg` | Angle from the axis at which the light starts to fall off. |
| `outer_angle` | angle | `35deg` | Angle from the axis at which the light ends. |

## `Environment3D`

Sky, ambient light, fog, wind, weather and camera settings of the scene. Related values are grouped, for example `fog: { density: 0.02 }`. If several are enabled, the first is used.

| | Type | Without it | |
| --- | --- | --- | --- |
| `enabled` | bool | `true` | Whether it is active. |
| `time_of_day` | float? | `null` | Time of day in hours, 0 to 24. Controls position and brightness of sun, moon and stars. If not set, the `DirectionalLight3D` of the scene is the sun. |
| `day_length` | float | `0` | Length of a day in seconds. With 0, `time_of_day` doesn't change. |
| `day_phase` | night, dawn, day, dusk | | Only to read. The current phase of the day, or `null` without `time_of_day`. `on_day_phase` is called on each change. |
| `blend_to(preset: asset, time?: duration): Task<bool>` |  | | Blends to a preset of the project, for example `environment.blend_to(environments.storm, time: 20s)` for the file `storm.environment.hor`. Values that aren't in the preset stay unchanged. Without `time`, the change is immediate. `await` returns `true` when finished. Values set during the blend are kept. |
| `sky` | [a group](#environment3dsky) | | The sky and its light. |
| `gi` | [a group](#environment3dgi) | | Global illumination: bounced and ambient light. |
| `fog` | [a group](#environment3dfog) | | Volumetric fog in the whole scene. |
| `wind` | [a group](#environment3dwind) | | Wind for plants, smoke, light bodies, water and rain. |
| `weather` | [a group](#environment3dweather) | | Clouds, rain, snow, mist and thunder. Makes surfaces wet and adds drops to the camera. |
| `exposure` | [a group](#environment3dexposure) | | Exposure of the camera. |
| `bloom` | [a group](#environment3dbloom) | | Glow around bright areas. |
| `grading` | [a group](#environment3dgrading) | | Color grading of the final image. |
| `quality` | auto, performance, balanced, quality, cinematic | `auto` | Rendering quality. `auto` selects it for the GPU. The other fields override it, and `pipeline3d.set_preset` overrides all of them. |
| `shadows` | auto, performance, balanced, quality, cinematic | `auto` | Shadow quality. `auto` uses the quality of the scene. |
| `textures` | auto, performance, balanced, quality, cinematic | `auto` | Texture quality. `auto` uses the quality of the scene. |
| `foliage` | auto, performance, balanced, quality, cinematic | `auto` | Plant density for grass and painted plants. `auto` uses the quality of the scene. Plants of a lower quality have the same positions in a higher one. |
| `foliage_amount` | float | `1` | Factor for the plant density. `0.5` is half, `0` only keeps kinds with `scales_with_quality: false`. |
| `ambient_occlusion` | auto, on, off | `auto` | Ambient occlusion: darkens corners and gaps. `auto` uses `quality`. |
| `reflections` | auto, on, off | `auto` | Reflections on smooth surfaces. If off, only probes and the sky are reflected. `auto` uses `quality`. |
| `contact_shadows` | auto, on, off | `auto` | Short screen-space shadows from visible surfaces and leaves. |
| `ray_shadows` | auto, on, off | `auto` | Trace sunlight against nearby opaque meshes on supported devices. |
| `ray_local_shadows` | auto, on, off | `auto` | Trace soft shadows for nearby point and spot lights with shadows enabled. |
| `ray_occlusion` | auto, on, off | `auto` | Trace nearby opaque surfaces for ambient occlusion, falling back to screen depth. |
| `ray_reflections` | auto, on, off | `auto` | Trace reflected rays outside the image. Requires reflections. |
| `rtxgi` | auto, on, off | `auto` | Cache diffuse bounce light with NVIDIA RTXGI where available. |
| `upscaling` | auto, native, dlaa, dlss_quality, dlss_balanced, dlss_performance, dlss_ultra_performance, nis_sharpen, nis_quality, nis_performance, metalfx_quality, metalfx_performance, metalfx_denoised, metalfx_denoised_performance, metalfx_spatial, metalfx_spatial_performance | `auto` | How to reconstruct the output image. DLAA runs at native resolution. |
| `ray_reconstruction` | auto, on, off | `auto` | Use the neural ray reconstruction model in place of ordinary DLSS. |
| `dlss_model` | auto, j, k, l, m | `auto` | Model for Super Resolution and DLAA. |
| `ray_model` | auto, d, e, f | `auto` | Model for Ray Reconstruction. |
| `nis_sharpness` | float? | `null` | NVIDIA Image Scaling sharpening, from zero to one. |
| `dynamic_vibrance` | float? | `null` | RTX Dynamic Vibrance intensity after tone mapping. Zero disables it. |
| `saturation_boost` | float? | `null` | Extra saturation from Dynamic Vibrance, from zero to one. |
| `ray_distance` | float? | `null` | Radius of the ray scene in meters. |
| `ray_geometry_mib` | int? | `null` | Budget for ray geometry in MiB. |
| `ray_cache_mib` | int? | `null` | Radiance cache budget in MiB. |
| `ray_history` | int? | `null` | Number of frames to keep indirect light. |
| `ray_scene_scale` | float? | `null` | Spatial resolution of the radiance cache. |
| `antialiasing` | bool | `true` | Antialiasing. |
| `lod_error` | float? | `null` | Maximum LOD error of meshes in pixels. If not set, `quality` decides. |
| `triangle_budget` | int? | `null` | Maximum number of triangles. If not set, `quality` decides. |
| `lod_distance` | float? | `null` | Distance in meters from which the mesh LOD is reduced. If not set, `quality` decides. |

### `Environment3D.sky`

The sky and its light.

| | Type | Without it | |
| --- | --- | --- | --- |
| `mode` | atmosphere, color, none | `atmosphere` | `atmosphere` depends on the sun, `color` is a single color. |
| `color` | color | `(0.4, 0.6, 0.9, 1)` | Sky color for `mode: color`. |
| `intensity` | float | `1` | Brightness of the sky. |
| `sun_color` | color | `0xffffff` | Color of the sun controlled by `time_of_day`. The atmosphere adds red automatically when it is low. |
| `sun_intensity` | float | `90000` | Brightness of that sun in lux. 90000 at noon, a few thousand on an overcast day. |

### `Environment3D.gi`

Global illumination: bounced and ambient light.

| | Type | Without it | |
| --- | --- | --- | --- |
| `mode` | auto, off, sky, probes | `auto` | Method for bounced light. `auto` uses `quality`. |
| `intensity` | float | `1` | Strength of bounced light. |
| `ambient_color` | color | `0x000000` | Ambient light color for scenes without bounced light. |
| `ambient_intensity` | float | `10000` | Ambient light in lux. The sun has 90000. |

### `Environment3D.fog`

Volumetric fog in the whole scene.

| | Type | Without it | |
| --- | --- | --- | --- |
| `density` | float | `0` | Density of the constant haze of the scene. 0 is off, 0.02 is light haze, 0.2 hides everything beyond 20 meters. `weather.fog` adds the mist of the weather. |
| `height` | float | `0` | Height up to which the fog has its full `density`. |
| `falloff` | float | `0.1` | Falloff of the fog above `height`. |
| `anisotropy` | float | `0.3` | Scattering direction of light in fog, from -1 (back to the light) to 1 (forward). |
| `color` | color | `0xffffff` | Color of the fog. |
| `shafts` | float | `1` | Strength of light shafts, from 0 (none) to 2. 1 is physically correct for the density of the air. |

### `Environment3D.wind`

Wind for plants, smoke, light bodies, water and rain.

| | Type | Without it | |
| --- | --- | --- | --- |
| `strength` | float | `0` | Wind strength, from 0 (none) to 1 (gale, 17 m/s). |
| `direction` | angle | `0deg` | Wind direction around the y axis. `0deg` is along x, `90deg` along z. |
| `gusts` | float | `1` | Current strength of gusts, from 0 (steady wind) to 1. |

### `Environment3D.weather`

Clouds, rain, snow, mist and thunder. Makes surfaces wet and adds drops to the camera.

| | Type | Without it | |
| --- | --- | --- | --- |
| `clouds` | float | `0` | Cloud cover, from 0 to 1. Clouds darken the scene and slow down drying. Rain doesn't add clouds automatically. |
| `rain` | float | `0` | Rain, from 0 (none) to 1 (cloudburst). Makes surfaces under the open sky wet. |
| `snow` | float | `0` | Snowfall, from 0 to 1. |
| `fog` | float | `0` | Mist that the weather adds to the haze of `fog.density`, from 0 (none) to 1 (nothing visible beyond 40 meters). Scripts can change it. |
| `thunder` | float | `0` | Frequency of automatic lightning, from 0 (none) to 1 (about every 5 seconds around the camera). |
| `temperature` | float | `15` | Temperature in °C. Warm air dries surfaces faster, and snow melts above 0. |
| `dry_time` | float | `180` | Time in seconds until soaked ground is dry, at 20 °C in the sun without wind. |
| `volume` | float | `1` | Volume of wind, rain and thunder, from 0 to 1. |

### `Environment3D.exposure`

Exposure of the camera.

| | Type | Without it | |
| --- | --- | --- | --- |
| `mode` | auto, manual | `auto` | `auto` adapts to the brightness of the view, `manual` uses `ev100`. |
| `ev100` | float | `15` | Exposure value at ISO 100 for `manual`: 15 for full sun, 5 to 8 for a lit room. |
| `bias` | float | `0` | Exposure compensation in stops. 1 is twice as bright, -1 half as bright. |
| `speed_up` | float | `3` | Adaptation speed of `auto` when the view gets brighter. 3 reaches most of the change within a second. |
| `speed_down` | float | `1` | Adaptation speed when the view gets darker. Eyes adapt more slowly in this case. |
| `histogram_clip` | float | `0.05` | Fraction of the darkest and brightest pixels that `auto` ignores, from 0 to 0.45. |

### `Environment3D.bloom`

Glow around bright areas.

| | Type | Without it | |
| --- | --- | --- | --- |
| `intensity` | float | `0.3` | Strength of the glow around bright areas. 0 is off. |
| `threshold` | float | `1` | Minimum brightness for bloom. |

### `Environment3D.grading`

Color grading of the final image.

| | Type | Without it | |
| --- | --- | --- | --- |
| `tonemap` | none, aces, agx, reinhard | `aces` | The tone mapping curve. `reinhard` only compresses highlights, for manual grading. |
| `white_temperature` | float | `6500` | White balance in kelvin. |
| `white_tint` | float | `0` | Green tint of the white balance, from -1 to 1. |
| `lift` | vec3 | `(0, 0, 0)` | Offset for dark tones in red, green and blue. White stays unchanged. |
| `gamma` | vec3 | `(1, 1, 1)` | Midtones in red, green and blue. Values above 1 are brighter. |
| `gain` | vec3 | `(1, 1, 1)` | Factor for red, green and blue, applied before `tonemap`. |
| `saturation` | float | `1` | 0 is grayscale, 1 is unchanged. |
| `contrast` | float | `1` | 1 is unchanged. Higher values increase the difference between dark and bright. |
| `lut` | asset | `""` | A color lookup table for the final image, as a `.cube` file. |
| `lut_intensity` | float | `1` | Strength of the lookup table, from 0 to 1. |
| `storm_response` | float | `0.5` | How much clouds and rain desaturate and cool the colors, from 0 to 1. |

## `EnvironmentVolume3D`

An area with its own fog, exposure, bloom and color grading. Uses the shape of the `Collider3D` on the same entity: box, sphere, capsule or cylinder.

| | Type | Without it | |
| --- | --- | --- | --- |
| `enabled` | bool | `true` | Whether it is active. |
| `preset` | asset | `""` | The preset for this area, for example `environments/cave.environment.hor`. Only its fog, exposure, bloom and color grading are used. |
| `blend` | float | `2` | Fade distance outside the shape in meters. |
| `priority` | int | `0` | Higher priorities override lower ones. Areas with the same priority are blended where they overlap. |
| `intensity` | float | `1` | Weight of the preset, from 0 to 1. |

## `FogVolume3D`

Fog in one place, for example mist over a pond or dust in a beam of light. Adds to the `fog` of the `Environment3D` and is lit by the sun and all lights.

| | Type | Without it | |
| --- | --- | --- | --- |
| `enabled` | bool | `true` | Whether it is active. |
| `shape` | box, sphere | `box` | Outline of the fog. `sphere` fills `size`, so three different sizes give an ellipsoid. |
| `size` | vec3 | `(10, 4, 10)` | Size around the entity in meters. Rotates and scales with the entity. |
| `density` | float | `0.1` | Density, as for `fog.density` of the `Environment3D`. 0 is off. |
| `color` | color | `0xffffff` | Color of the fog. |
| `edge_fade` | float | `0.25` | Part of the volume over which the fog thins out toward the edge, from 0 (hard edge) to 1 (from the center on). |

## `LightProbeVolume3D`

Bounced light for everything inside its box, including walls at its edge.

| | Type | Without it | |
| --- | --- | --- | --- |
| `enabled` | bool | `true` | Whether it is active. |
| `size` | vec3 | `(10, 4, 10)` | Size of the box around the entity. |
| `spacing` | float | `1` | Distance between two probes in meters. |
| `blend` | float | `0.5` | Fade distance outside the box. |
| `priority` | int | `0` | The highest priority applies where boxes overlap. |

## `ReflectionProbe3D`

Reflections for everything inside its box.

| | Type | Without it | |
| --- | --- | --- | --- |
| `enabled` | bool | `true` | Whether it is active. |
| `size` | vec3 | `(10, 10, 10)` | Size of the box around the entity. |
| `blend` | float | `1` | Fade distance inside the edge of the box. |
| `refresh` | once, always | `once` | `once` updates it when it is placed or moved. |
| `priority` | int | `0` | The highest priority applies where boxes overlap. |
