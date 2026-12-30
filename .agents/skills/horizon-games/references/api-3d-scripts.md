# 3D: settings, entities and names in a script

## 3D: scenes and prefabs

### The `settings` of a scene

| | Type | Without it | |
| --- | --- | --- | --- |
| `gravity` | vec3 | `(0, -9.81, 0)` | Gravity in m/s². |
| `clear` | color | `0x000000` | The background color. |
| `tick_rate` | int | `60` | Number of fixed updates per second, independent of the frame rate. |

### Entity fields

| | Type | Without it | |
| --- | --- | --- | --- |
| `position` | vec3 | `(0, 0, 0)` | Position relative to its parent, in meters. Y points up, -Z is forward. |
| `rotation` | vec3 | `(0, 0, 0)` | Pitch, yaw and roll in degrees, as numbers without a unit. |
| `scale` | vec3 | `(1, 1, 1)` | Scale of the entity and its children. |
| `loading` | auto, always, near | `auto` | When it is in memory in a scene larger than 1 km. `auto` loads static objects near the camera, and always keeps objects that move, run a script or are named by one. `always` keeps it everywhere. `near` loads it near the camera even if it moves. |
| `layer` | layer | `default` | One of the `layers` from `project.hor`. Determines draw order and collisions. |
| `tags` | tags | `[]` | `tags` from `project.hor`, used by scripts to identify entities. |
| `enabled` | bool | `true` | Whether the entity and its children are active in the game. |
| `locked` | bool | `false` | Prevents changes in the viewport of the editor. |
| `spatial` | none | `none` | `none` for an entity without a position, for example one that only runs a script. |

## 3D: names in a script

### `me`

The entity of this behaviour.

| | Type | |
| --- | --- | --- |
| `position` | vec3 | Position relative to its parent. Short for `transform.position`. |
| `world_position` | vec3 | World position. |
| `rotation` | vec3 | Pitch, yaw and roll in degrees, as numbers. Short for `transform.rotation`. To rotate by an angle, use `transform.orientation`. |
| `scale` | vec3 | Short for `transform.scale`. |
| `transform` | Transform3D | Position, rotation and scale relative to its parent. |
| `pose` | Pose3D | The transform with the names used by 2D scripts. |
| `enabled` | bool | Whether the entity and its children are active in the game. |
| `name` | text | Only to read.  |
| `tags` | tags | Only to read. The tags of the entity. Use `player in other.tags` to check for one. |
| `id` | int | Only to read.  |

### `nodes`

The entities below `me`, if their name is unique. Use a path for nested ones: `me.Hand.Hat`.

### `scene`

The top-level entities of the scene, by name.

### `world`

Everything in the scene.

| | Type | |
| --- | --- | --- |
| `query(tag: tag): list<Entity>` |  | All entities with this tag. |
| `all(kind: component): list` |  | All components of a type declared in a script, for example `world.all(SpawnPoint)`. The `entity` of each is its owner. |
| `load_around(place: vec3): Task<bool>` |  | Loads the part of a large scene around a place before something goes there, for example `await world.load_around(scene.Gate.position);`. `await` returns `true` when it is loaded, or `false` if it couldn't be. Returns immediately in a scene that is loaded as a whole. |

### `prefabs`

The prefabs of the project, by name.

### `environments`

The environment presets of the project, by name, for `environment.blend_to`.

### `materials`

The material files of the project, by name, for `Material3D.material`.

### `garments`

The garments of the project, by name, for `Outfit3D.wear`.

### `scenes`

The scenes of the project, by name, for `change_scene`.

### `layers`

The project's layers.

### `tags`

The project's tags.

### `actions`

The project's input actions.

### `input`

The player's input.

| | Type | |
| --- | --- | --- |
| `axis(action: action): float` |  | From -1 to 1. `look_x` and `look_y` are the mouse movement since the last tick in pixels. |
| `held(action: action): bool` |  | Whether the action is held. |
| `pressed(action: action): bool` |  | Whether the action was pressed in this tick. |
| `rumble(strength: float, time: duration)` |  | Vibrates the player's gamepad, for example `input.rumble(0.5, time: 200ms)`. `strength` is 0 to 1. |
| `next_button(): text?` |  | Waits for the next key or button, for example `let button = await input.next_button();`. Returns its name as used in `actions` of `project.hor`, or `null` for Escape. The game ignores this key press. Use `try await input.next_button() within 5s else null` for a timeout. |
| `rebind(action: action, button: text?, way?: choice)` |  | Assigns another key to an action, or another gamepad button if `button` names one. It is removed from the action that used it before. `null` changes nothing. `way` selects the direction for an action with two, for example `zoom`. The default is `plus`. |
| `reset(action: action)` |  | Resets the keys of an action to the project defaults. |
| `buttons_of(action: action, way?: choice): list<text>` |  | The current keys and buttons of an action, with names as in `project.hor`. |
| `press(action: action, value?: float)` |  | Presses an action from the next tick until `input.release`, like a player. For an axis, `value` is the amount, for example `input.press(move_x, -1)`. The default is 1. Only available in tests with a scene. |
| `release(action: action)` |  | Releases an action pressed with `input.press`. Only available in tests with a scene. |
| `pointer(): vec2` |  | Pointer position in the viewport. `(0, 0)` is the center, Y 1 is the top edge, X uses the same unit. The center while the mouse is captured. |
| `capture_mouse(on: bool)` |  | Captures and hides the pointer. |

### `cutscene`

Plays cutscenes.

| | Type | |
| --- | --- | --- |
| `play(task: Task, skip?: action, letterbox?: bool, controls?: bool): Task<bool>` |  | Takes control from the player while the task of an `async func` runs, for example `cutscene.play(this.crossing(), skip: confirm)`. Controls, camera and `letterbox` bars are restored when it ends for any reason. With `controls: true`, the player keeps control. The `skip` action and `stop()` run the rest immediately behind a black screen, so everything ends in its final position. `await` returns `true` if it played to the end, or `false` if it was skipped or its `task` failed. |
| `playing` | bool | Only to read. Whether a cutscene is playing. Calling `play` or `save` during that time is an error. |

### `physics3d`

Queries of the physics world, and explosions.

| | Type | |
| --- | --- | --- |
| `raycast(from: vec3, direction: vec3, distance: float, layer?: layers): Hit3D?` |  | Returns the first hit of a ray, based on the last physics step. |
| `sweep_capsule(from: vec3, direction: vec3, distance: float, radius: float, height: float, layer?: layers): Hit3D?` |  | Returns the first hit of an upright capsule moved along a path. |
| `sweep_sphere(from: vec3, direction: vec3, distance: float, radius: float, layer?: layers): Hit3D?` |  | Returns the first hit of a sphere moved along a path. |
| `overlap(at: vec3, radius: float, layer?: layers): list<Entity>` |  | Returns everything that overlaps a sphere. |
| `explode(at: vec3, radius: float, impulse: float)` |  | Creates an explosion that pushes all bodies within the radius and breaks entities with a `Breakable3D`. `impulse` is the impulse per square meter at the center, in newton seconds. It decreases with the distance, so larger surfaces get more of it. |

### `pipeline3d`

How the scene is rendered.

| | Type | |
| --- | --- | --- |
| `soft_body_motion` | bool | Whether animated characters use soft motion. Switching off blends back to the plain skinned pose. The initial value comes from the project and defaults to true. |
| `soft_flashes` | bool | Fades lightning in and out instead of flashing. Fast flashes can trigger seizures in people with photosensitive epilepsy, so offer this as an option to players. |
| `debug_view` | lit, clusters, culling, triangles, lod, overdraw, normals, roughness_metallic, lighting | What is rendered. |
| `set_preset(name: choice): bool` |  |  |

### `environment`

The `Environment3D` of the scene: sky, light, fog, wind, weather and camera settings, for example `environment.fog.density = 0.02;`.

Has the same members as [`Environment3D`](api-3d-light.md#environment3d).

### `weather`

The current weather of the scene. The groups `weather` and `wind` of the `Environment3D` contain the target values.

| | Type | |
| --- | --- | --- |
| `wind` | float | Current wind strength, from 0 (none) to 1 (gale). Like all values here, changes apply immediately when set. |
| `wind_direction` | angle | Current wind direction around the y axis. |
| `gusts` | float | Current strength of gusts, from 0 (steady wind) to 1. |
| `rain` | float | Current rain, from 0 to 1. |
| `snow` | float | Current snowfall, from 0 to 1. |
| `clouds` | float | Current cloud cover, from 0 to 1. |
| `temperature` | float | Temperature in °C. |
| `fog` | float | Current density of ground mist, from 0 to 1. |
| `thunder` | float | Current frequency of automatic lightning, from 0 to 1. |
| `dry_time` | float | Time in seconds until soaked ground is dry. |
| `wetness` | float | Only to read. Wetness of the ground under the open sky, from 0 (dry) to 1 (soaked). |
| `puddles` | float | Only to read. Fill level of puddles, from 0 to 1. Changes more slowly than the wetness of the ground. |
| `snow_depth` | float | Only to read. Snow depth on the ground in meters. |
| `change(wind?: float, wind_direction?: angle, gusts?: float, rain?: float, snow?: float, clouds?: float, temperature?: float, fog?: float, thunder?: float, time?: duration): Task<bool>` |  | Changes the weather, for example `weather.change(rain: 0.8, clouds: 1, time: 20s)`. Values that aren't given stay unchanged. Without `time`, the change is immediate. `await` returns `true` when finished, or `false` if something else changed one of the values. |
| `lightning(at?: vec3)` |  | Triggers lightning at a position, or at a random position around the camera. At cloud height (about 1000 meters), it stays inside the clouds. Thunder follows with a delay of one second per 343 meters. See `pipeline3d.soft_flashes` for players who are sensitive to flashes. |
| `wind_at(place: vec3): vec3` |  | Wind at a world position in m/s, including gusts. Walls aren't taken into account. |
| `reaches(place: vec3): bool` |  | Whether a position is under the open sky, so rain and snow reach it. Moving objects don't count as a roof. Costs one ray cast. |

### `water3d`

Queries of the lakes, pools and rivers of the scene.

| | Type | |
| --- | --- | --- |
| `at(place: vec3): WaterAt?` |  | The water at a world position, or `null`. Positions above a lake don't count. |
| `surface_height(place: vec3): float?` |  | Height of the water surface at a position, including waves, as world `y`. Uses the water at the position or the next one below. `null` if there is none. |

### `Transform3D`

| | Type | |
| --- | --- | --- |
| `position` | vec3 | Position relative to its parent. |
| `rotation` | vec3 | Pitch, yaw and roll in degrees, as numbers. To rotate by an angle, use `orientation`. |
| `orientation` | quat | The rotation as a quaternion, for use with angles, for example `quat.axis_angle(vec3(0, 1, 0), 90deg)`. |
| `scale` | vec3 |  |
| `forward` | vec3 | Only to read. The -Z direction, with length 1. |
| `right` | vec3 | Only to read. The X direction, with length 1. |
| `up` | vec3 | Only to read. The Y direction, with length 1. |
| `matrix` | mat4 | Only to read. Position, rotation and scale combined. |

### `WearEffect3D`

One effect in `wear.effects` of a `Material3D`.

| | Type | Without it | |
| --- | --- | --- | --- |
| `effect` | scratches, scuffs, worn_edges, creases, cracks, stains, dust, rust, peeling_paint | `scratches` | Kind of wear. |
| `preset` | light, used, old | `used` | Strength of the effect. Sets every field that isn't written. |
| `enabled` | bool | `true` | Whether the effect is visible. |
| `place` | everywhere, edges, joints, low, high, paint | `null` | Where the effect is: `edges` on convex edges, `joints` between two bones, `low` near the bottom of the object, `high` on surfaces that face up, `paint` only where wear is painted. By default, depends on `effect`. |
| `amount` | float? | `null` | Coverage at full wear, from 0 to 1. |
| `size` | float? | `null` | Width of a scratch, or distance between two cracks, creases or spots, in meters. |
| `length` | float? | `null` | Length of scratches and creases in meters. |
| `direction` | angle? | `null` | Direction of scratches and creases from the U direction of the UVs. |
| `spread` | float? | `null` | Random deviation from `direction`, from 0 to 1 (any direction). |
| `depth` | float? | `null` | Depth in meters. |
| `color` | color? | `null` | Color of the exposed surface. By default, depends on `effect` and the `surface` of the material. |
| `roughness` | float? | `null` | Roughness of the exposed surface, from 0 to 1. |
| `metallic` | float? | `null` | 1 if the exposed surface is metal, otherwise 0. By default, 1 for materials with `surface: metal`. |
| `opacity` | float? | `null` | Opacity, from 0 to 1. Metal is always opaque. |
| `seed` | int | `0` | Selects another random pattern. |
| `mask` | asset | `""` | Grayscale texture that covers one repeat. The effect is only visible where it is white. |

### `Pose3D`

| | Type | |
| --- | --- | --- |
| `position` | vec3 |  |
| `rotation` | vec3 |  |
| `scale` | vec3 |  |

### `Hit3D`

The hit of a ray or sweep.

| | Type | |
| --- | --- | --- |
| `point` | vec3 | Only to read. World position of the hit. |
| `normal` | vec3 | Only to read. Surface normal, with length 1. |
| `distance` | float | Only to read. Distance from the start in meters. |
| `entity` | Entity | Only to read. The entity that was hit. |
| `surface` | stone, brick, gravel, sand, earth, mud, grass, wood, metal, glass, clay, cloth, ice, snow, flesh, plastic | Only to read. Surface type at that point, for example `metal`, or `null` if unknown. |

### `Ray3D`

The result of `screen_to_ray` of a `Camera3D`.

| | Type | |
| --- | --- | --- |
| `from` | vec3 | Only to read. The start in the world. |
| `direction` | vec3 | Only to read. The direction, with length 1. |

### `GroundUnder`

The ground at a position.

| | Type | |
| --- | --- | --- |
| `name` | text | Only to read. Name of the dominant `TerrainLayer3D`. Empty where the base layer has no name. |
| `paint` | base, red, green, blue | Only to read. The `paint` of that layer. |
| `weight` | float | Only to read. Weight of the layer, up to 1. |
| `surface` | stone, brick, gravel, sand, earth, mud, grass, wood, metal, glass, clay, cloth, ice, snow, flesh, plastic | Only to read. Surface type of the layer, for example `gravel`, or `null` if unknown. |

### `Contact3D`

The argument of `on_contact`.

| | Type | |
| --- | --- | --- |
| `entity` | Entity | Only to read. The other entity, or `null` if the contact ended because it no longer exists. |
| `began` | bool | Only to read. Whether the contact begins. Off when it ends. |
| `sensor` | bool | Only to read. Whether one of the two is a sensor. |
| `point` | vec3 | Only to read. World position of the contact. |
| `normal` | vec3 | Only to read. Contact normal, away from the other entity, with length 1. |
| `surface` | stone, brick, gravel, sand, earth, mud, grass, wood, metal, glass, clay, cloth, ice, snow, flesh, plastic | Only to read. Surface type of the other entity at that point, for example `metal`, or `null` if unknown. |

### `WaterAt`

The result of `at` of `water3d`.

| | Type | |
| --- | --- | --- |
| `depth` | float | Only to read. Distance from the position up to the surface, in meters. |
| `entity` | Entity | Only to read. The entity with the `Water3D` or `River3D`. |

### `WaterTouch3D`

The argument of `on_water`.

| | Type | |
| --- | --- | --- |
| `entity` | Entity | Only to read. The entity with the `Water3D` or `River3D`, or `null` if it no longer exists. |
| `began` | bool | Only to read. Whether it entered the water. Off when it left the water. |
| `point` | vec3 | Only to read. The world position. |
| `speed` | float | Only to read. Vertical speed at the surface in m/s, before the water slowed it down. |

### `Impact3D`

The argument of `on_break`.

| | Type | |
| --- | --- | --- |
| `entity` | Entity | Only to read. The entity that hit it, or `null` for an explosion or `shatter`. |
| `point` | vec3 | Only to read. The world position. |
| `impulse` | float | Only to read. Impulse in newton seconds. 0 for parts that fall later because they lost their support. |
| `chunks` | int | Only to read. Number of chunks that broke off. |

### Event functions of a behaviour

| | Type | |
| --- | --- | --- |
| `on_contact(contact: Contact3D)` |  | Called when a contact with the entity begins or ends. The contact has `entity` (the other one), `began`, `sensor`, `point`, `normal` and `surface`. |
| `on_water(touch: WaterTouch3D)` |  | Called when the entity enters or leaves water, not for each wave. The touch has `entity` (the water), `began`, `point` and `speed`. |
| `on_break(impact: Impact3D)` |  | Called when a part of a `Breakable3D` breaks off. Can be called several times. The impact has `entity` (the one that hit it), `point`, `impulse` and `chunks`. |
| `on_finished(clip: text)` |  | Called when an animation with `loop` off ends, with its name. The `Animator3D` is on this entity or one below it. |
| `on_animation_event(name: text)` |  | Called for each named event of an animation, listed in `events` of `figure.clips.hor`. The `Animator3D` is on this entity or one below it. |
| `on_ragdoll(state: choice)` |  | Called when the `state` of a `Ragdoll3D` changes: `falling`, `lying`, `rising` or `up`. It is on this entity or one below it. Without a clip for getting up, `up` follows immediately. |
| `on_navigation(state: choice)` |  | Called when the `state` of a `NavMeshAgent3D` changes: `standing`, `moving` or `stuck`. It is on this entity or one below it. |
| `on_locomotion(state: choice)` |  | Called when the `state` of a `Locomotion3D` changes: `standing`, `moving`, `stumbling` or `down`. It is on this entity or one below it. |
| `on_day_phase(phase: choice)` |  | Called on every entity when the phase of the day changes in an environment with `time_of_day`: `night`, `dawn`, `day` or `dusk`. `environment.day_phase` is the current one. |
| `on_pressed(name: text)` |  | Called when a button of a layout over the scene is pressed. `name` is the value of its `on_pressed`. Called in all behaviours of the scene that have this function. |
| `on_changed(name: text, value: dynamic)` |  | Called when a control of a layout over the scene changes, for example a slider, a switch or a list. `name` is the value of its `on_changed`, `value` the new number, text or bool. |
