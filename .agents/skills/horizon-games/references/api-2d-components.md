# 2D: images, bodies, camera and maps

## `Sprite2D`

An image. Its size is the `size` of the entity.

| | Type | Without it | |
| --- | --- | --- | --- |
| `enabled` | bool | `true` | Whether it is active. |
| `asset` | asset | `""` | The image file, for example `assets/sprites/coin.png`. |
| `sprite_name` | text | `""` | The frame of a sprite sheet to show. |
| `smooth` | bool | `false` | Whether the image is filtered when scaled. Use `false` for pixel art. |
| `tint` | color | `0xffffff` | Color multiplied with the image. |
| `sorting_layer` | layer | `0` | The draw layer, from lowest to highest. A name from `layers` in `project.hor` or a number. |
| `order_in_layer` | int | `0` | Draw order within a layer. The lowest is drawn first. |
| `y_sort` | bool | `false` | Within a layer and order, draws sprites lower on the screen later. |
| `flip_x` | bool | `false` | Flips the tile horizontally |
| `flip_y` | bool | `false` | Flips the tile vertically |
| `visible` | bool | `true` | Whether it is visible. |
| `tiled` | bool | `false` | Repeats the image at its own size instead of stretching it. |
| `blend_mode` | alpha, additive, multiply, premultiplied, replace | `alpha` | Blend mode. |
| `nine_slice_border` | vec4 | `(0, 0, 0, 0)` | Left, top, right and bottom margins in image pixels. Corners aren't scaled. |
| `cast_shadows` | bool | `false` | Whether it casts shadows. |
| `shadow_footprint` | float | `1` | Fraction of its height that casts shadows, from the bottom. `1` is the full height. |
| `flash_lights` | bool | `false` | Whether a flash of the sprite also emits light. |
| `normal_map` | asset | `""` | A normal map, green up. |
| `orm_map` | asset | `""` | A texture with occlusion in red, roughness in green and metallic in blue. |
| `emissive_map` | asset | `""` | A texture of the emitted light. |
| `roughness` | float | `1` | `0` is smooth, `1` is rough. Multiplied with green of the ORM map. |
| `metallic` | float | `0` | `0` is non-metal, `1` is metal. Multiplied with blue of the ORM map. |
| `normal_strength` | float | `1` | Strength of the normal map. `1` is unchanged. |
| `emissive` | color | `0x000000` | Color of the light the whole sprite emits. `0xffffff` uses its own colors. |
| `emissive_strength` | float | `1` | Brightness of the emitted light: up to `1` for `emissive`, up to `4` for `emissive_map`. |

## `Animator2D`

Plays animations of the sprite sheet or Aseprite file of the `Sprite2D` on the same entity.

| | Type | Without it | |
| --- | --- | --- | --- |
| `enabled` | bool | `true` | Whether it is active. |
| `clip` | text | `""` | Name of the animation. By default, the animation of the sprite's image, if it has several frames. Setting it changes the animation immediately. |
| `speed` | float | `1` | `2` plays twice as fast. |
| `loop` | bool | `true` | Repeats the animation. If off, it keeps the last frame and calls `on_finished`. |
| `playing` | bool | `true` | If off, the current frame is held. |
| `time` | float | | Time since the start of the animation in seconds. Set it to seek, `0` to restart. |
| `play(clip: text)` |  | | Changes the animation. Has no effect if it is already playing, so it can be called in every tick. |
| `stop()` |  | | Pauses at the current frame. Resume with `playing = true`. |

## `Text2D`

Text in the world.

| | Type | Without it | |
| --- | --- | --- | --- |
| `enabled` | bool | `true` | Whether it is active. |
| `text` | text | `""` | The text to show. |
| `font` | asset | `""` | The font file. By default, the engine font. |
| `scale` | float | `1` | Font size as a multiple of 16 units. Use `size` for units. |
| `size` | float | `16` | Font size in world units. |
| `color` | color | `0xffffff` | The color, for example `0xff8a30`. |
| `alignment` | left, center, right | `center` | The alignment of the text relative to the entity. |
| `sorting_layer` | layer | `0` | The draw layer, from lowest to highest. A name from `layers` in `project.hor` or a number. |
| `order_in_layer` | int | `0` | Draw order within a layer. The lowest is drawn first. |
| `offset` | vec2 | `(0, 0)` | Offset along the axes of the entity. Y points up. |

## `CharacterBody2D`

A body moved by a script. It collides with walls and floors.

| | Type | Without it | |
| --- | --- | --- | --- |
| `enabled` | bool | `true` | Whether it is active. |
| `velocity` | vec2 | | In units per second. |
| `size` | vec2 | `(1, 1)` | Width and height of the body. |
| `top_down` | bool | `false` | For top-down games: moves in all directions without gravity. |
| `mass` | float | `1` | Mass relative to other bodies. |
| `max_speed` | float | `90` | Running speed in units per second. |
| `acceleration` | float | `620` | Acceleration. |
| `deceleration` | float | `760` | Deceleration. |
| `jump_speed` | float | `215` | Initial speed of a jump. |
| `gravity_scale` | float | `1` | Factor for the gravity of the scene. |
| `on_floor(): bool` |  | | Whether it stands on something. |
| `on_wall(): bool` |  | | Whether it touches something at its side. |

## `RigidBody2D`

A body moved by physics.

| | Type | Without it | |
| --- | --- | --- | --- |
| `enabled` | bool | `true` | Whether it is active. |
| `mass` | float | `1` | Forces have no effect on a body without mass. |
| `restitution` | float | `0.3` | Bounciness. `1` keeps the full speed. |
| `linear_damping` | float | `0` | Air resistance. |
| `gravity_scale` | float | `1` | Factor for the gravity of the scene. |
| `max_fall_speed` | float | `0` | Maximum falling speed. `0` is unlimited. |
| `friction` | float | `0` | Friction on contact. |
| `kind` | static, dynamic, kinematic | `dynamic` | `static` never moves, `dynamic` is moved by physics and `kinematic` by a script. |
| `box_size` | vec2 | `(0, 0)` | Width and height of a collision box. Use `(0, 0)` if the body has its own colliders. |
| `offset` | vec2 | `(0, 0)` | Offset from the entity. |
| `character_contacts` | bool | `false` | Stops exactly at obstacles, like a character. |
| `continuous` | bool | `false` | For small, fast objects that could otherwise pass through a wall between two steps. |
| `ignore_one_way` | bool | `false` | Whether it can pass through one-way platforms. |
| `collision_group` | int | `0` | Bodies in the same group don't collide. `0` is no group. |
| `layer` | layers | `[1]` | The layers it is in: a name from `layers`, a list of names, or a bit mask. |
| `mask` | layers | `all` | The layers it collides with: a name from `layers`, a list of names, or a bit mask. |
| `fixtures` | list | | Only to read. Its colliders. |
| `apply_impulse(impulse: vec2)` |  | | Applies an impulse to a dynamic body. With twice the `mass`, it gains half the speed. |

## `Collider2D`

A shape for collisions, or a sensor that detects contacts.

| | Type | Without it | |
| --- | --- | --- | --- |
| `shape` | box, circle | `box` | Prevents a box from rotating. |
| `offset` | vec2 | `(0, 0)` | Offset of its center from the entity. |
| `size` | vec2 | `(1, 1)` | Width and height. |
| `sensor` | bool | `false` | Detects contacts without blocking. |
| `one_way` | bool | `false` | A platform that can be passed from below and stood on from above. |
| `tag` | text | `""` | A name to identify the collider. |
| `enabled` | bool | `true` | Whether it is active. |

## `Hitbox2D`

Damages what it touches, for example a blade, a fist or spikes.

| | Type | Without it | |
| --- | --- | --- | --- |
| `shape` | box, circle | `box` | Prevents a box from rotating. |
| `rect` | vec4 | `(-0.5, -0.5, 1, 1)` | x, y, width and height, instead of `offset` and `size`. |
| `offset` | vec2 | `(0, 0)` | Offset of its center from the entity. |
| `size` | vec2 | `(1, 1)` | Width and height. A circle uses the smaller value. |
| `layer` | layers | `[1]` | The layers it is in: a name from `layers`, a list of names, or a bit mask. |
| `mask` | layers | `all` | The layers it hits: a name from `layers`, a list of names, or a bit mask. |
| `active` | bool | `true` | Whether it is active. |
| `enabled` | bool | `true` | Whether it is active. |
| `damage` | int | `0` | Damage of a hit. |
| `knockback` | vec2 | `(0, 0)` | Knockback of a hit. |
| `one_shot` | bool | `false` | Whether it is disabled after the first hit. |
| `on_hit` | event | |  |

## `Hurtbox2D`

An area that can be damaged by a `Hitbox2D`.

| | Type | Without it | |
| --- | --- | --- | --- |
| `shape` | box, circle | `box` | Prevents a box from rotating. |
| `rect` | vec4 | `(-0.5, -0.5, 1, 1)` | x, y, width and height, instead of `offset` and `size`. |
| `offset` | vec2 | `(0, 0)` | Offset of its center from the entity. |
| `size` | vec2 | `(1, 1)` | Width and height. A circle uses the smaller value. |
| `layer` | layers | `[1]` | The layers it is in: a name from `layers`, a list of names, or a bit mask. |
| `mask` | layers | `all` | The layers that can damage it: a name from `layers`, a list of names, or a bit mask. |
| `active` | bool | `true` | Whether it can be hit. |
| `enabled` | bool | `true` | Whether it is active. |
| `on_hurt` | event | |  |

## `Camera2D`

The camera of the player.

| | Type | Without it | |
| --- | --- | --- | --- |
| `enabled` | bool | `true` | Whether it is active. |
| `active` | bool | `true` | Whether this is the active camera. |
| `position` | vec2 | `(0, 0)` | Center of the viewport in the world. By default, the camera starts at its entity. |
| `follow` | text | `""` | Name of the entity to follow. Empty to move the camera with a script or not at all. |
| `offset` | vec2 | `(0, 0)` | Offset from the followed entity. |
| `zoom` | float | `1` | Visible fraction of the view. `0.5` shows half of it at twice the size. |
| `rotation` | angle | `0deg` | Counterclockwise rotation, for example `90deg`. |
| `viewport` | vec2 | `(1280, 720)` | Visible world size at a zoom of 1, in units. |
| `world_bounds` | vec4 | `(0, 0, 0, 0)` | x, y, width and height of the area the camera stays in. `(0, 0, 0, 0)` is unlimited. |
| `pixel_snap` | float | `0` | Rounds the position to multiples of this many units. `0` is off. |
| `damping` | float | `8` | Speed of following. `0` is immediate, otherwise higher is faster. |
| `deadzone` | vec2 | `(0, 0)` | Distance the target can move before the camera follows. |
| `pixel_snap_anchor` | vec2 | `(0, 0)` | Origin of the `pixel_snap` grid. |
| `lookahead` | vec2 | `(0, 0)` | Distance the camera looks ahead of a moving target. |
| `shake_frequency` | float | `28` | Frequency of a shake. |
| `shake(strength: float, time: duration)` |  | | Shakes the view by up to `strength` units, fading out over `time`, for example `me.view.shake(4, time: 300ms)`. |
| `show(fade?: duration, ease?: choice): Task<bool>` |  | | Makes this camera active and deactivates the previous one. With `fade`, the view blends within that time, for example `scene.Door.eye.show(fade: 800ms)`. Without it, the view cuts. `await` returns `true` when finished, or `false` if another camera was shown first. |
| `world_to_screen(place: vec2): vec2?` |  | | Converts a world position to viewport coordinates. `(0, 0)` is the center and Y 1 the top edge, as in `input.pointer()`. Returns `null` if this camera isn't in use. |
| `screen_to_world(point: vec2): vec2?` |  | | Converts viewport coordinates to a world position, for example `me.view.screen_to_world(input.pointer())`. |

## `Tilemap2D`

A map created in Tiled.

| | Type | Without it | |
| --- | --- | --- | --- |
| `enabled` | bool | `true` | Whether it is active. |
| `asset` | asset | `""` | The `.tmx` file. |
| `origin` | vec2 | `(0, 0)` | Offset from the entity. |
| `opacity` | float | `1` | `0` is transparent. |
| `snap_parallax` | bool | `false` | Moves parallax layers in whole units only. |
| `parallax_origin` | vec2 | | Only to read.  |
| `sorting_layer` | layer | `-1` | The draw layer, from lowest to highest. A name from `layers` in `project.hor` or a number. |
| `order_in_layer` | int | `0` | Draw order within a layer. The lowest is drawn first. |
| `foreground_layer` | layer | `1` | The sorting layer of foreground tiles. |
| `collision` | bool | `false` | Whether the tiles have colliders. |
| `cast_shadows` | bool | `true` | Whether the tiles cast shadows. |
| `silhouette_shadows` | bool | `true` | Shadows use the shape of the tile image instead of its square. |
| `emit_lights` | bool | `true` | Whether the lights of the map are on. |
| `animation_speed` | float | `1` | `2` plays animated tiles twice as fast. |
| `geometry_occlusion` | bool | | Only to read.  |
| `geometry_occlusion_reach` | float | | Only to read.  |
| `geometry_occlusion_strength` | float | | Only to read.  |

## `SpawnPoint2D`

A start position.

| | Type | Without it | |
| --- | --- | --- | --- |
| `enabled` | bool | `true` | Whether it is active. |
| `slot` | int | `0` | The player that starts here. `0` is player one. |
| `facing` | int | `0` | `1` is right, `-1` is left, `0` is decided by the game. |
| `active` | bool | `true` | Whether it is used. |
