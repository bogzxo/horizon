# 2D: settings, entities and names in a script

## 2D: scenes and prefabs

### The `settings` of a scene

| | Type | Without it | |
| --- | --- | --- | --- |
| `gravity` | vec2 | `(0, -980)` | What pulls bodies, in units a second in every second. `(0, 0)` for a game seen from above. |
| `clear` | color | `0x000000` | The color behind everything, as red, green and blue. |
| `tick_rate` | int | `60` | How often the game is worked out in a second, whatever the screen does. |

### What an entity has besides its components

| | Type | Without it | |
| --- | --- | --- | --- |
| `position` | vec2 | `(0, 0)` | Where it is, relative to its parent. X goes to the right and Y goes up. |
| `size` | vec2 | `(1, 1)` | Width and height, in world units. A sprite is this big. |
| `rotation` | angle | `0deg` | Counter-clockwise, such as `90deg`. |
| `scale` | vec2 | `(1, 1)` | Makes it and everything below it bigger or smaller. |
| `origin` | center, bottom, top, left, right, bottom_left, bottom_right, top_left, top_right | `center` | Which point of it is at its `position`. |
| `z_offset` | float | `0` | Draws it later than others of its layer and order the higher it is. |
| `inherit_parent` | bool | `true` | Whether it moves along with the entity it is in. |
| `layer` | layer | `default` | One of the `layers` of `project.hor`. It decides what is drawn first and what collides. |
| `tags` | tags | `[]` | Some of the `tags` of `project.hor`, by which scripts tell what it is. |
| `enabled` | bool | `true` | Whether it and everything below it takes part in the game. |
| `locked` | bool | `false` | Whether it is kept from being changed in the editor's view. |
| `spatial` | none | `none` | `none` for an entity without a place in the world, such as one that only runs a script. |

## 2D: names in a script

### `me`

The entity this behaviour is on.

| | Type | |
| --- | --- | --- |
| `position` | vec2 | Where it is, relative to its parent. Y goes up. |
| `world_position` | vec2 | Where it is in the world. |
| `rotation` | angle | Counter-clockwise, such as `90deg`. |
| `scale` | vec2 | Makes it and everything below it bigger or smaller. |
| `enabled` | bool | Whether it and everything below it takes part in the game. |
| `name` | text | What the document calls it. |
| `tags` | tags | Only to read. Its `tags` of `project.hor`. `player in other.tags` asks for one. |
| `id` | int | Only to read. A number no other entity has. |
| `pose` | Pose | Its place, rotation and scale in one. |

### `nodes`

The entities below `me`, by names that are there once. `me.Hand.Hat` is the way to one.

### `scene`

The entities at the top of the scene, by name.

### `world`

Everything that is there, to look for entities by their tag.

| | Type | |
| --- | --- | --- |
| `query(tag: tag): list<Entity>` |  | Every entity with this tag. |
| `all(kind: component): list` |  | Every component of this kind that a script declares, as in `world.all(SpawnPoint)`. The `entity` of each is what it is on. |

### `prefabs`

The project's prefabs, by name.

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
| `axis(action: action): float` |  | From -1 to 1. |
| `held(action: action): bool` |  | Whether it is held. |
| `pressed(action: action): bool` |  | Whether it went down in this tick. |
| `rumble(strength: float, time: duration)` |  | Shakes the gamepad of the player, as in `input.rumble(0.5, time: 200ms)`. `strength` goes from 0 to 1. |
| `next_button(): text?` |  | Waits for the next key or button, as in `let button = await input.next_button();`. It is spelled as in `actions` of `project.hor`, and `null` if the player pressed Escape. The game doesn't take notice of it otherwise. With `try await input.next_button() within 5s else null` it waits no longer than that. |
| `rebind(action: action, button: text?, way?: choice)` |  | Gives an action another key, or another button of the gamepad if that is what `button` names. Another action that had it loses it. `null` changes nothing. `way` is for an action with two, such as `zoom`, and is `plus` without it. |
| `reset(action: action)` |  | Gives an action the keys back that the project says. |
| `buttons_of(action: action, way?: choice): list<text>` |  | The keys and buttons an action has now, spelled as in `project.hor`. |
| `press(action: action, value?: float)` |  | Holds an action from the next tick on, as a player would, until `input.release` lets go of it. Of an axis `value` says how far, as in `input.press(move_x, -1)`, and without it that is 1. Only a test in a scene can do that. |
| `release(action: action)` |  | Lets go of an action that `input.press` holds. Only a test in a scene can do that. |
| `pointer(): vec2` |  | Where the pointer is in the viewport: `(0, 0)` is the middle, 1 up is the upper edge, and to the right counts in the same unit. `screen_to_world` of a `Camera2D` says where that is in the world. |

### `cutscene`

Scenes that play by themselves, while the player looks on.

| | Type | |
| --- | --- | --- |
| `play(task: Task, skip?: action, letterbox?: bool, controls?: bool): Task<bool>` |  | Takes the controls from the player while the task of an `async func` goes on, as in `cutscene.play(this.crossing(), skip: confirm)`. The controls, the camera and the bars of a `letterbox` go back when it ends, however it ends. With `controls: true` the player keeps them. The action of `skip` runs the rest at once behind a black screen, so that everybody stands where it would have left them, and so does `stop()`. `await` gives `true` when it played to its end, and `false` when it was skipped or its `task` broke off. |
| `playing` | bool | Only to read. Whether one plays now. A second `play` is a mistake as long as it does, and so is `save`. |

### `debug`

Draws over the game while you work on it, for one tick or as long as `time` says. A published game leaves these lines out.

| | Type | |
| --- | --- | --- |
| `line(from: vec2, to: vec2, color?: color, time?: duration)` |  | Draws a line between two places of the world. |
| `arrow(from: vec2, to: vec2, color?: color, time?: duration)` |  | Draws an arrow, such as `debug.arrow(me.position, me.position + me.body.velocity)`. |
| `circle(at: vec2, radius: float, color?: color, time?: duration)` |  | Draws the edge of a circle. |
| `box(at: vec2, size: vec2, color?: color, time?: duration)` |  | Draws the edge of a box. `at` is its middle. |
| `text(at: vec2, text: dynamic, color?: color, time?: duration)` |  | Writes a value beside something, such as `debug.text(me.position, this.speed)`. |

### `physics2d`

Questions to the physics world.

| | Type | |
| --- | --- | --- |
| `raycast(from: vec2, direction: vec2, distance: float, layer?: layers): Hit2D?` |  | The first thing a ray hits. The answer is the world as the last physics step left it. |
| `overlap(at: vec2, radius: float, layer?: layers): list<Entity>` |  | Everything that a circle touches. |

### `pipeline`

How the scene is lit and drawn, its `RenderPipeline2D`.

### `Pose`

| | Type | |
| --- | --- | --- |
| `position` | vec2 | Where it is, relative to its parent. Y goes up. |
| `rotation` | angle | Counter-clockwise, such as `90deg`. |
| `scale` | vec2 | Makes it and everything below it bigger or smaller. |

### `Hit2D`

What a ray hit.

| | Type | |
| --- | --- | --- |
| `point` | vec2 | Only to read. Where it was hit, in the world. |
| `normal` | vec2 | Only to read. Away from the surface, of length 1. |
| `distance` | float | Only to read. Units from the start. |
| `entity` | Entity | Only to read. What was hit. |

### `HitInfo2D`

What `on_hit` is told.

| | Type | |
| --- | --- | --- |
| `damage` | int | Only to read. What the `Hitbox2D` has as its `damage`. |
| `knockback` | vec2 | Only to read. Which way and how hard it pushes. |
| `source` | Entity? | Only to read. Who hits. `null` if it has left the game. |

### Functions of a behaviour that the engine calls

| | Type | |
| --- | --- | --- |
| `on_hit(hit: HitInfo2D)` |  | Called with each hit the entity takes. The hit has `damage`, `knockback` and `source`. |
| `on_finished(clip: text)` |  | Called once when an animation with `loop` off reaches its end, with its name. The `Animator2D` is on this entity or on one below it. |
| `on_pressed(name: text)` |  | Called when somebody presses a button of a layout over the scene. `name` is what the button has as its `on_pressed`. Every behaviour of the scene that has this function is told. |
| `on_changed(name: text, value: dynamic)` |  | Called when somebody changes a part of a layout over the scene, such as a slider, a switch or a list. `name` is what the part has as its `on_changed`, and `value` the number, the text, or whether it is on. |
