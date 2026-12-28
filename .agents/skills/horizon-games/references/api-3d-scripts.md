# 3D: settings, entities and names in a script

## 3D: scenes and prefabs

### The `settings` of a scene

| | Type | Without it | |
| --- | --- | --- | --- |
| `gravity` | vec3 | `(0, -9.81, 0)` | What pulls bodies, in metres a second in every second. |
| `clear` | color | `0x000000` | The color behind everything, as red, green and blue. |
| `tick_rate` | int | `60` | How often the game is worked out in a second, whatever the screen does. |

### What an entity has besides its components

| | Type | Without it | |
| --- | --- | --- | --- |
| `position` | vec3 | `(0, 0, 0)` | Where it is, relative to its parent, in metres. Y goes up and -Z is forward. |
| `rotation` | vec3 | `(0, 0, 0)` | Three plain numbers: pitch, yaw and roll in degrees. |
| `scale` | vec3 | `(1, 1, 1)` | Makes it and everything below it bigger or smaller. |
| `layer` | layer | `default` | One of the `layers` of `project.hor`. It decides what is drawn first and what collides. |
| `tags` | tags | `[]` | Some of the `tags` of `project.hor`, by which scripts tell what it is. |
| `enabled` | bool | `true` | Whether it and everything below it takes part in the game. |
| `locked` | bool | `false` | Whether it is kept from being changed in the editor's view. |
| `spatial` | none | `none` | `none` for an entity without a place in the world, such as one that only runs a script. |

## 3D: names in a script

### `me`

The entity this behaviour is on.

| | Type | |
| --- | --- | --- |
| `position` | vec3 | Where it is, relative to its parent. Short for `transform.position`. |
| `world_position` | vec3 | Where it is in the world. |
| `rotation` | vec3 | Three numbers: pitch, yaw and roll in degrees. Short for `transform.rotation`. To turn it by an angle, use `transform.orientation`. |
| `scale` | vec3 | Short for `transform.scale`. |
| `transform` | Transform3D | Its pose, relative to its parent. |
| `pose` | Pose3D | The pose under the names that 2D scripts use. |
| `enabled` | bool | Whether it and everything below it takes part in the game. |
| `name` | text | Only to read.  |
| `tags` | tags | Only to read. Its tags. `player in other.tags` asks for one. |
| `id` | int | Only to read.  |

### `nodes`

The entities below `me`, by names that are there once. `me.Hand.Hat` is the way to one.

### `scene`

The entities at the top of the scene, by name.

### `world`

Everything in the scene.

| | Type | |
| --- | --- | --- |
| `query(tag: tag): list<Entity>` |  | Every entity with this tag. |
| `all(kind: component): list` |  | Every component of this kind that a script declares, as in `world.all(SpawnPoint)`. The `entity` of each is what it is on. |

### `prefabs`

The project's prefabs, by name.

### `environments`

The project's presets for the environment, by name, for `environment.blend_to`.

### `scenes`

The project's scenes, by name, for `change_scene`.

### `layers`

The project's layers.

### `tags`

The project's tags.

### `actions`

The project's input actions.

### `input`

What the player presses.

| | Type | |
| --- | --- | --- |
| `axis(action: action): float` |  | From -1 to 1. `look_x` and `look_y` are the mouse's way since the last tick, in pixels. |
| `held(action: action): bool` |  | Whether it is held. |
| `pressed(action: action): bool` |  | Whether it went down in this tick. |
| `rumble(strength: float, time: duration)` |  | Shakes the gamepad of the player, as in `input.rumble(0.5, time: 200ms)`. `strength` goes from 0 to 1. |
| `next_button(): text?` |  | Waits for the next key or button, as in `let button = await input.next_button();`. It is spelled as in `actions` of `project.hor`, and `null` if the player pressed Escape. The game doesn't take notice of it otherwise. With `try await input.next_button() within 5s else null` it waits no longer than that. |
| `rebind(action: action, button: text?, way?: choice)` |  | Gives an action another key, or another button of the gamepad if that is what `button` names. Another action that had it loses it. `null` changes nothing. `way` is for an action with two, such as `zoom`, and is `plus` without it. |
| `reset(action: action)` |  | Gives an action the keys back that the project says. |
| `buttons_of(action: action, way?: choice): list<text>` |  | The keys and buttons an action has now, spelled as in `project.hor`. |
| `press(action: action, value?: float)` |  | Holds an action from the next tick on, as a player would, until `input.release` lets go of it. Of an axis `value` says how far, as in `input.press(move_x, -1)`, and without it that is 1. Only a test in a scene can do that. |
| `release(action: action)` |  | Lets go of an action that `input.press` holds. Only a test in a scene can do that. |
| `pointer(): vec2` |  | Where the pointer is in the viewport: `(0, 0)` is the middle, 1 up is the upper edge, and to the right counts in the same unit. The middle while the game holds the mouse. |
| `capture_mouse(on: bool)` |  | Locks and hides the pointer. |

### `cutscene`

Scenes that play by themselves, while the player looks on.

| | Type | |
| --- | --- | --- |
| `play(task: Task, skip?: action, letterbox?: bool, controls?: bool): Task<bool>` |  | Takes the controls from the player while the task of an `async func` goes on, as in `cutscene.play(this.crossing(), skip: confirm)`. The controls, the camera and the bars of a `letterbox` go back when it ends, however it ends. With `controls: true` the player keeps them. The action of `skip` runs the rest at once behind a black screen, so that everybody stands where it would have left them, and so does `stop()`. `await` gives `true` when it played to its end, and `false` when it was skipped or its `task` broke off. |
| `playing` | bool | Only to read. Whether one plays now. A second `play` is a mistake as long as it does, and so is `save`. |

### `physics3d`

Questions to the physics world, and explosions.

| | Type | |
| --- | --- | --- |
| `raycast(from: vec3, direction: vec3, distance: float, layer?: layers): Hit3D?` |  | The first thing a ray hits. The answer is the world as the last physics step left it. |
| `sweep_capsule(from: vec3, direction: vec3, distance: float, radius: float, height: float, layer?: layers): Hit3D?` |  | The first thing an upright capsule hits on its way. |
| `sweep_sphere(from: vec3, direction: vec3, distance: float, radius: float, layer?: layers): Hit3D?` |  | The first thing a sphere hits on its way. |
| `overlap(at: vec3, radius: float, layer?: layers): list<Entity>` |  | Everything a sphere touches. |
| `explode(at: vec3, radius: float, impulse: float)` |  | An explosion. It pushes every body within the radius and breaks what has a `Breakable3D`. `impulse` is what a square metre right beside it gets, in newton seconds, and it gets less with the distance. So a wall gets more than a can. |

### `pipeline3d`

How the scene is rendered.

| | Type | |
| --- | --- | --- |
| `soft_flashes` | bool | Whether lightning swells and fades softly instead of flashing. Quick flashes can harm people with epilepsy, so let the player choose it. |
| `debug_view` | lit, clusters, culling, triangles, lod, overdraw, normals, roughness_metallic, lighting | What is rendered. |
| `set_preset(name: choice): bool` |  |  |

### `environment`

The `Environment3D` of the scene: sky, light, fog, wind, weather and how the camera shows it all, as in `environment.fog.density = 0.02;`.

It has what an [`Environment3D`](api-3d-light.md#environment3d) has.

### `weather`

The weather of the scene as it is now. The groups `weather` and `wind` of the `Environment3D` say where it is going.

| | Type | |
| --- | --- | --- |
| `wind` | float | How strong the wind is now, from 0 for none to 1 for a gale. Set, it is there at once, as all that can be set here. |
| `wind_direction` | angle | Where the wind blows to now, around the y axis. |
| `gusts` | float | How much the wind comes and goes, from 0 for a steady one to 1. |
| `rain` | float | How much it rains now, from 0 to 1. |
| `snow` | float | How much it snows now, from 0 to 1. |
| `clouds` | float | How much of the sky clouds cover now, from 0 to 1. |
| `temperature` | float | Degrees Celsius. |
| `fog` | float | How thick the mist over the whole land is now, from 0 for none to 1. |
| `thunder` | float | How much lightning comes by itself now, from 0 for none to 1. |
| `dry_time` | float | Seconds after which soaked ground is dry again. |
| `wetness` | float | Only to read. How wet the ground under the open sky is, from 0 for dry to 1 for soaked. |
| `puddles` | float | Only to read. How full the puddles are, from 0 to 1. They fill and dry more slowly than the ground gets wet and dry. |
| `snow_depth` | float | Only to read. Metres of snow that lie on the ground. |
| `change(wind?: float, wind_direction?: angle, gusts?: float, rain?: float, snow?: float, clouds?: float, temperature?: float, fog?: float, thunder?: float, time?: duration): Task<bool>` |  | Goes over into another weather, as in `weather.change(rain: 0.8, clouds: 1, time: 20s)`. What isn't named stays as it is. It begins at once, and without `time` it is there at once. `await` waits for it and gives `true` when the weather got there, or `false` when something else changed one of its values. |
| `lightning(at?: vec3)` |  | Lightning strikes at this place, or somewhere around the camera without one. A place as high as the clouds, about 1000 metres up, has it stay in them and light them from inside. Its thunder comes later, by a second for each 343 metres. A player who wants soft flashes sees it swell and fade instead, see `pipeline3d.soft_flashes`. |
| `wind_at(place: vec3): vec3` |  | The wind at a place in the world, in metres a second, with the gust that is there. It knows no walls: in a house it is the same. |
| `reaches(place: vec3): bool` |  | Whether the open sky is right above a place, so that rain and snow reach it. What moves doesn't count as a roof. It costs a ray. |

### `water3d`

Questions to the lakes, pools and rivers of the scene.

| | Type | |
| --- | --- | --- |
| `at(place: vec3): WaterAt?` |  | The water at a place in the world, or `null` if none is there. A place above a lake isn't in it. |
| `surface_height(place: vec3): float?` |  | How high the surface stands above or below a place, waves included, as the `y` of the world. Of the water the place is in, or else of the next one below. `null` if there is none. |

### `Transform3D`

| | Type | |
| --- | --- | --- |
| `position` | vec3 | Where it is, relative to its parent. |
| `rotation` | vec3 | Three numbers: pitch, yaw and roll in degrees. To turn it by an angle, use `orientation`. |
| `orientation` | quat | The same rotation as a quaternion, which angles go into, as in `quat.axis_angle(vec3(0, 1, 0), 90deg)`. |
| `scale` | vec3 |  |
| `forward` | vec3 | Only to read. Its -Z, of length 1. |
| `right` | vec3 | Only to read. Its X, of length 1. |
| `up` | vec3 | Only to read. Its Y, of length 1. |
| `matrix` | mat4 | Only to read. Position, rotation and scale in one. |

### `Pose3D`

| | Type | |
| --- | --- | --- |
| `position` | vec3 |  |
| `rotation` | vec3 |  |
| `scale` | vec3 |  |

### `Hit3D`

What a ray or a sweep hit.

| | Type | |
| --- | --- | --- |
| `point` | vec3 | Only to read. Where it was hit, in the world. |
| `normal` | vec3 | Only to read. Away from the surface, of length 1. |
| `distance` | float | Only to read. Metres from the start. |
| `entity` | Entity | Only to read. What was hit. |
| `surface` | stone, brick, gravel, sand, earth, mud, grass, wood, metal, glass, clay, cloth, ice, snow, flesh, plastic | Only to read. What it is made of there, such as `metal`. `null` if nothing tells. |

### `Ray3D`

What `screen_to_ray` of a `Camera3D` gives.

| | Type | |
| --- | --- | --- |
| `from` | vec3 | Only to read. Where it begins, in the world. |
| `direction` | vec3 | Only to read. Which way it goes, of length 1. |

### `GroundUnder`

What lies at a place of a ground.

| | Type | |
| --- | --- | --- |
| `name` | text | Only to read. The name of the `TerrainLayer3D` that there is most of. Empty where the base has none. |
| `paint` | base, red, green, blue | Only to read. The `paint` of that layer. |
| `weight` | float | Only to read. How much of it there is, up to 1. |
| `surface` | stone, brick, gravel, sand, earth, mud, grass, wood, metal, glass, clay, cloth, ice, snow, flesh, plastic | Only to read. What that layer is made of, such as `gravel`. `null` if nothing tells. |

### `Contact3D`

What `on_contact` is told.

| | Type | |
| --- | --- | --- |
| `entity` | Entity | Only to read. The other one. `null` if they let go because it left the game. |
| `began` | bool | Only to read. Whether they touch from now on. Off when they let go. |
| `sensor` | bool | Only to read. Whether one of the two only notices the other. |
| `point` | vec3 | Only to read. Where they touch, in the world. |
| `normal` | vec3 | Only to read. Away from the other one, of length 1. |
| `surface` | stone, brick, gravel, sand, earth, mud, grass, wood, metal, glass, clay, cloth, ice, snow, flesh, plastic | Only to read. What the other one is made of there, such as `metal`. `null` if nothing tells. |

### `WaterAt`

What `at` of `water3d` gives.

| | Type | |
| --- | --- | --- |
| `depth` | float | Only to read. Metres from the place up to the surface. |
| `entity` | Entity | Only to read. The one with the `Water3D` or the `River3D`. |

### `WaterTouch3D`

What `on_water` is told.

| | Type | |
| --- | --- | --- |
| `entity` | Entity | Only to read. The one with the `Water3D` or the `River3D`. `null` if they are apart because it left the game. |
| `began` | bool | Only to read. Whether it got into the water. Off when it is out again. |
| `point` | vec3 | Only to read. Where, in the world. |
| `speed` | float | Only to read. Metres a second at which it met the surface, up or down, before the water slowed it. |

### `Impact3D`

What `on_break` is told.

| | Type | |
| --- | --- | --- |
| `entity` | Entity | Only to read. Who hit it. `null` for an explosion and for `shatter`. |
| `point` | vec3 | Only to read. Where, in the world. |
| `impulse` | float | Only to read. How hard, in newton seconds. 0 for what falls later because nothing holds it any more. |
| `chunks` | int | Only to read. How many chunks came loose. |

### Functions of a behaviour that the engine calls

| | Type | |
| --- | --- | --- |
| `on_contact(contact: Contact3D)` |  | Called when something touches the entity and when it lets go. The contact has `entity`, the other one, `began`, `sensor`, `point`, `normal` and `surface`. |
| `on_water(touch: WaterTouch3D)` |  | Called when the entity gets into water and when it is out again, not for each wave. It doesn't matter whether it falls, walks or is moved there. The touch has `entity`, the water, `began`, `point` and `speed`. |
| `on_break(impact: Impact3D)` |  | Called when a part of it came loose, for something with a `Breakable3D`. That can happen again and again until nothing is left. The impact has `entity`, who hit it, `point`, `impulse` and `chunks`. |
| `on_finished(clip: text)` |  | Called once when an animation with `loop` off reaches its end, with its name. The `Animator3D` is on this entity or on one below it. |
| `on_animation_event(name: text)` |  | Called each time an animation comes past a moment that has a name in the list beside the model, `events` of `figure.clips.hor`. The `Animator3D` is on this entity or on one below it. |
| `on_ragdoll(state: choice)` |  | Called when the figure does something else, with the new `state` of its `Ragdoll3D`: `falling`, `lying`, `rising` or `up`. That is on this entity or on one below it. Without a clip for getting up it is told `up` at once. |
| `on_navigation(state: choice)` |  | Called when a `NavMeshAgent3D` does something else, with its new `state`: `standing`, `moving` or `stuck`. That is on this entity or on one below it. |
| `on_locomotion(state: choice)` |  | Called when a `Locomotion3D` does something else, with its new `state`: `standing`, `moving`, `stumbling` or `down`. That is on this entity or on one below it. |
| `on_day_phase(phase: choice)` |  | Called on every entity when another part of the day begins in an environment with a `time_of_day`: `night`, `dawn`, `day` or `dusk`. `environment.day_phase` is the one it is now. |
| `on_pressed(name: text)` |  | Called when somebody presses a button of a layout over the scene. `name` is what the button has as its `on_pressed`. Every behaviour of the scene that has this function is told. |
| `on_changed(name: text, value: dynamic)` |  | Called when somebody changes a part of a layout over the scene, such as a slider, a switch or a list. `name` is what the part has as its `on_changed`, and `value` the number, the text, or whether it is on. |
