# 2D: settings, entities and names in a script

## 2D: scenes and prefabs

### The `settings` of a scene

| | Type | Without it | |
| --- | --- | --- | --- |
| `gravity` | vec2 | `(0, -980)` | Gravity in units/s². `(0, 0)` for a top-down game. |
| `clear` | color | `0x000000` | The background color. |
| `tick_rate` | int | `60` | Number of fixed updates per second, independent of the frame rate. |

### Entity fields

| | Type | Without it | |
| --- | --- | --- | --- |
| `position` | vec2 | `(0, 0)` | Position relative to its parent. X points right, Y points up. |
| `size` | vec2 | `(1, 1)` | Width and height in world units. The size of a sprite. |
| `rotation` | angle | `0deg` | Counterclockwise rotation, for example `90deg`. |
| `scale` | vec2 | `(1, 1)` | Scale of the entity and its children. |
| `origin` | center, bottom, top, left, right, bottom_left, bottom_right, top_left, top_right | `center` | The point of the entity that is at its `position`. |
| `z_offset` | float | `0` | Draw order within a layer and order. Higher values are drawn later. |
| `inherit_parent` | bool | `true` | Whether it moves with its parent entity. |
| `layer` | layer | `default` | One of the `layers` from `project.hor`. Determines draw order and collisions. |
| `tags` | tags | `[]` | `tags` from `project.hor`, used by scripts to identify entities. |
| `enabled` | bool | `true` | Whether the entity and its children are active in the game. |
| `locked` | bool | `false` | Prevents changes in the viewport of the editor. |
| `spatial` | none | `none` | `none` for an entity without a position, for example one that only runs a script. |

## 2D: names in a script

### `me`

The entity of this behaviour.

| | Type | |
| --- | --- | --- |
| `position` | vec2 | Position relative to its parent. Y points up. |
| `world_position` | vec2 | World position. |
| `rotation` | angle | Counterclockwise rotation, for example `90deg`. |
| `scale` | vec2 | Scale of the entity and its children. |
| `enabled` | bool | Whether the entity and its children are active in the game. |
| `name` | text | The name of the entity. |
| `tags` | tags | Only to read. The `tags` of the entity. Use `player in other.tags` to check for one. |
| `id` | int | Only to read. A unique number of the entity. |
| `pose` | Pose | Position, rotation and scale combined. |

### `nodes`

The entities below `me`, if their name is unique. Use a path for nested ones: `me.Hand.Hat`.

### `scene`

The top-level entities of the scene, by name.

### `world`

All entities in the scene, for searches by tag.

| | Type | |
| --- | --- | --- |
| `query(tag: tag): list<Entity>` |  | All entities with this tag. |
| `all(kind: component): list` |  | All components of a type declared in a script, for example `world.all(SpawnPoint)`. The `entity` of each is its owner. |

### `prefabs`

The prefabs of the project, by name.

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
| `axis(action: action): float` |  | From -1 to 1. |
| `held(action: action): bool` |  | Whether the action is held. |
| `pressed(action: action): bool` |  | Whether the action was pressed in this tick. |
| `rumble(strength: float, time: duration)` |  | Vibrates the player's gamepad, for example `input.rumble(0.5, time: 200ms)`. `strength` is 0 to 1. |
| `next_button(): text?` |  | Waits for the next key or button, for example `let button = await input.next_button();`. Returns its name as used in `actions` of `project.hor`, or `null` for Escape. The game ignores this key press. Use `try await input.next_button() within 5s else null` for a timeout. |
| `rebind(action: action, button: text?, way?: choice)` |  | Assigns another key to an action, or another gamepad button if `button` names one. It is removed from the action that used it before. `null` changes nothing. `way` selects the direction for an action with two, for example `zoom`. The default is `plus`. |
| `reset(action: action)` |  | Resets the keys of an action to the project defaults. |
| `buttons_of(action: action, way?: choice): list<text>` |  | The current keys and buttons of an action, with names as in `project.hor`. |
| `press(action: action, value?: float)` |  | Presses an action from the next tick until `input.release`, like a player. For an axis, `value` is the amount, for example `input.press(move_x, -1)`. The default is 1. Only available in tests with a scene. |
| `release(action: action)` |  | Releases an action pressed with `input.press`. Only available in tests with a scene. |
| `pointer(): vec2` |  | Pointer position in the viewport. `(0, 0)` is the center, Y 1 is the top edge, X uses the same unit. Use `screen_to_world` of a `Camera2D` for the world position. |

### `cutscene`

Plays cutscenes.

| | Type | |
| --- | --- | --- |
| `play(task: Task, skip?: action, letterbox?: bool, controls?: bool): Task<bool>` |  | Takes control from the player while the task of an `async func` runs, for example `cutscene.play(this.crossing(), skip: confirm)`. Controls, camera and `letterbox` bars are restored when it ends for any reason. With `controls: true`, the player keeps control. The `skip` action and `stop()` run the rest immediately behind a black screen, so everything ends in its final position. `await` returns `true` if it played to the end, or `false` if it was skipped or its `task` failed. |
| `playing` | bool | Only to read. Whether a cutscene is playing. Calling `play` or `save` during that time is an error. |

### `debug`

Draws over the game during development, for one tick or for `time`. Not included in published games.

| | Type | |
| --- | --- | --- |
| `line(from: vec2, to: vec2, color?: color, time?: duration)` |  | Draws a line between two world positions. |
| `arrow(from: vec2, to: vec2, color?: color, time?: duration)` |  | Draws an arrow, for example `debug.arrow(me.position, me.position + me.body.velocity)`. |
| `circle(at: vec2, radius: float, color?: color, time?: duration)` |  | Draws the outline of a circle. |
| `box(at: vec2, size: vec2, color?: color, time?: duration)` |  | Draws the outline of a box. `at` is its center. |
| `text(at: vec2, text: dynamic, color?: color, time?: duration)` |  | Draws a value as text, for example `debug.text(me.position, this.speed)`. |

### `physics2d`

Queries of the physics world.

| | Type | |
| --- | --- | --- |
| `raycast(from: vec2, direction: vec2, distance: float, layer?: layers): Hit2D?` |  | Returns the first hit of a ray, based on the last physics step. |
| `overlap(at: vec2, radius: float, layer?: layers): list<Entity>` |  | Returns everything that overlaps a circle. |

### `pipeline`

Lighting and rendering settings of the scene, its `RenderPipeline2D`.

### `Pose`

| | Type | |
| --- | --- | --- |
| `position` | vec2 | Position relative to its parent. Y points up. |
| `rotation` | angle | Counterclockwise rotation, for example `90deg`. |
| `scale` | vec2 | Scale of the entity and its children. |

### `Hit2D`

The hit of a ray.

| | Type | |
| --- | --- | --- |
| `point` | vec2 | Only to read. World position of the hit. |
| `normal` | vec2 | Only to read. Surface normal, with length 1. |
| `distance` | float | Only to read. Distance from the start in units. |
| `entity` | Entity | Only to read. The entity that was hit. |

### `HitInfo2D`

The argument of `on_hit`.

| | Type | |
| --- | --- | --- |
| `damage` | int | Only to read. The `damage` of the `Hitbox2D`. |
| `knockback` | vec2 | Only to read. Direction and strength of the knockback. |
| `source` | Entity? | Only to read. The attacking entity, or `null` if it no longer exists. |

### Event functions of a behaviour

| | Type | |
| --- | --- | --- |
| `on_hit(hit: HitInfo2D)` |  | Called for each hit on the entity. The hit has `damage`, `knockback` and `source`. |
| `on_finished(clip: text)` |  | Called when an animation with `loop` off ends, with its name. The `Animator2D` is on this entity or one below it. |
| `on_pressed(name: text)` |  | Called when a button of a layout over the scene is pressed. `name` is the value of its `on_pressed`. Called in all behaviours of the scene that have this function. |
| `on_changed(name: text, value: dynamic)` |  | Called when a control of a layout over the scene changes, for example a slider, a switch or a list. `name` is the value of its `on_changed`, `value` the new number, text or bool. |
