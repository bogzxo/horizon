# 2D: images, bodies, camera and maps

## `Sprite2D`

An image. Its size is the `size` of the entity.

| | Type | Without it | |
| --- | --- | --- | --- |
| `enabled` | bool | `true` | Whether it takes part in the game. |
| `asset` | asset | `""` | The image, a file such as `assets/sprites/coin.png`. |
| `sprite_name` | text | `""` | Which image of a sprite sheet it shows. |
| `smooth` | bool | `false` | Whether it is smoothed when it is drawn bigger. Pixel art wants `false`. |
| `tint` | color | `0xffffff` | Multiplied into the image. |
| `sorting_layer` | layer | `0` | Layers are drawn from the lowest to the highest. A name from `layers` of `project.hor` or its number. |
| `order_in_layer` | int | `0` | Which is drawn first within a layer, the lowest. |
| `y_sort` | bool | `false` | Within a layer and order, what stands lower on the screen is drawn later. |
| `flip_x` | bool | `false` | Mirrors it left to right. |
| `flip_y` | bool | `false` | Mirrors it top to bottom. |
| `visible` | bool | `true` | Whether it is drawn. |
| `tiled` | bool | `false` | Repeats the image at its own size over the size of the entity, which would stretch it otherwise. |
| `blend_mode` | alpha, additive, multiply, premultiplied, replace | `alpha` | How it is put over what is behind it. |
| `nine_slice_border` | vec4 | `(0, 0, 0, 0)` | Left, top, right and bottom in pixels of the image. The corners keep their size when it is stretched. |
| `cast_shadows` | bool | `false` | Whether it stops light. |
| `shadow_footprint` | float | `1` | How much of it stops light, from its bottom edge up. `1` is all of it. |
| `flash_lights` | bool | `false` | Whether a flash of the sprite gives off light too. |
| `normal_map` | asset | `""` | A normal map, green up. |
| `orm_map` | asset | `""` | A map with occlusion in red, roughness in green and metal in blue. |
| `emissive_map` | asset | `""` | A map of the light the image gives off. |
| `roughness` | float | `1` | `0` is a mirror and `1` is chalk. Multiplied with the green of the ORM map. |
| `metallic` | float | `0` | How much of it is bare metal. Multiplied with the blue of the ORM map. |
| `normal_strength` | float | `1` | How far the normals of the normal map lean. `1` is as they were drawn. |
| `emissive` | color | `0x000000` | The color of the light the whole sprite gives off. `0xffffff` is its own colors. |
| `emissive_strength` | float | `1` | How bright that light is, up to `1`, and the one of `emissive_map`, up to `4`. |

## `Animator2D`

Plays the animations of the sheet or the Aseprite file that the `Sprite2D` beside it shows.

| | Type | Without it | |
| --- | --- | --- | --- |
| `enabled` | bool | `true` | Whether it takes part in the game. |
| `clip` | text | `""` | The animation, by its name in the file. Without one it is that of the image the sprite shows, if it has several frames. Setting it changes the animation at once. |
| `speed` | float | `1` | `2` plays twice as fast. |
| `loop` | bool | `true` | Begins again at its end. Off, it keeps the last frame and `on_finished` is called. |
| `playing` | bool | `true` | Off, it holds the frame it is at. |
| `time` | float | | Seconds since the animation began. Setting it jumps there, and `0` begins again. |
| `play(clip: text)` |  | | Changes to an animation. The one it has already goes on, so a script may say this in each tick. |
| `stop()` |  | | Holds the frame it is at. `playing = true` goes on from there. |

## `Text2D`

A text in the world.

| | Type | Without it | |
| --- | --- | --- | --- |
| `enabled` | bool | `true` | Whether it takes part in the game. |
| `text` | text | `""` | What it says. |
| `font` | asset | `""` | The file of a font. Without one it is the font of the engine. |
| `scale` | float | `1` | The size as a multiple of 16 units. `size` says the same directly. |
| `size` | float | `16` | Height of the letters in world units. |
| `color` | color | `0xffffff` | Red, green and blue, such as `0xff8a30`. |
| `alignment` | left, center, right | `center` | Which part of the text is at the entity. |
| `sorting_layer` | layer | `0` | Layers are drawn from the lowest to the highest. A name from `layers` of `project.hor` or its number. |
| `order_in_layer` | int | `0` | Which is drawn first within a layer, the lowest. |
| `offset` | vec2 | `(0, 0)` | Moves the text along the axes of the entity. Y goes up. |

## `CharacterBody2D`

A body that a script moves and that stops at walls and floors.

| | Type | Without it | |
| --- | --- | --- | --- |
| `enabled` | bool | `true` | Whether it takes part in the game. |
| `velocity` | vec2 | | In units a second. |
| `size` | vec2 | `(1, 1)` | Width and height of the body. |
| `top_down` | bool | `false` | Seen from above: it moves in all directions and nothing pulls it down. |
| `mass` | float | `1` | How heavy it is, next to other bodies. |
| `max_speed` | float | `90` | How fast it runs, in units a second. |
| `acceleration` | float | `620` | How quickly it gets to its speed. |
| `deceleration` | float | `760` | How quickly it stops. |
| `jump_speed` | float | `215` | How fast it leaves the floor. |
| `gravity_scale` | float | `1` | How much of the gravity of the scene pulls it. |
| `on_floor(): bool` |  | | Whether it stands on something. |
| `on_wall(): bool` |  | | Whether it touches something beside it. |

## `RigidBody2D`

A body that the physics move.

| | Type | Without it | |
| --- | --- | --- | --- |
| `enabled` | bool | `true` | Whether it takes part in the game. |
| `mass` | float | `1` | Nothing can push a body without a mass. |
| `restitution` | float | `0.3` | How much it bounces. `1` keeps all of its speed. |
| `linear_damping` | float | `0` | How much the air slows it down. |
| `gravity_scale` | float | `1` | How much of the gravity of the scene pulls it. |
| `max_fall_speed` | float | `0` | It never falls faster than this. `0` is no limit. |
| `friction` | float | `0` | How much it slows down along what it touches. |
| `kind` | static, dynamic, kinematic | `dynamic` | `static` never moves, `dynamic` is moved by the physics and `kinematic` by a script. |
| `box_size` | vec2 | `(0, 0)` | Width and height of a box it collides with. `(0, 0)` is none, for a body with colliders of its own. |
| `offset` | vec2 | `(0, 0)` | Where the body is, seen from the entity. |
| `character_contacts` | bool | `false` | Stops exactly at what it meets, as characters do. |
| `continuous` | bool | `false` | For small fast things, which would pass through a wall between two steps. |
| `ignore_one_way` | bool | `false` | Whether one way platforms let it through. |
| `collision_group` | int | `0` | Bodies with the same number do not collide. `0` is no group. |
| `layer` | layers | `[1]` | The layers it is in. A name from `layers`, a list of names, or a number whose bits are the layers. |
| `mask` | layers | `all` | The layers it collides with. A name from `layers`, a list of names, or a number whose bits are the layers. |
| `fixtures` | list | | Only to read. The shapes it collides with. |
| `apply_impulse(impulse: vec2)` |  | | Gives a dynamic body an impulse. One with twice the `mass` gets half the speed from it. |

## `Collider2D`

What others run into, or a sensor that notices them.

| | Type | Without it | |
| --- | --- | --- | --- |
| `shape` | box, circle | `box` | A box stays upright. |
| `offset` | vec2 | `(0, 0)` | Where its middle is, seen from the entity. |
| `size` | vec2 | `(1, 1)` | Width and height. |
| `sensor` | bool | `false` | Notices what touches it and lets it through. |
| `one_way` | bool | `false` | Can be passed from below and stood on from above. |
| `tag` | text | `""` | A name of its own, to tell the colliders of an entity apart. |
| `enabled` | bool | `true` | Whether it takes part in the game. |

## `Hitbox2D`

Hurts what it touches: the blade, the fist, the spikes.

| | Type | Without it | |
| --- | --- | --- | --- |
| `shape` | box, circle | `box` | A box stays upright. |
| `rect` | vec4 | `(-0.5, -0.5, 1, 1)` | x, y, width and height, in place of `offset` and `size`. |
| `offset` | vec2 | `(0, 0)` | Where its middle is, seen from the entity. |
| `size` | vec2 | `(1, 1)` | Width and height. A circle takes the smaller of the two. |
| `layer` | layers | `[1]` | The layers it is in. A name from `layers`, a list of names, or a number whose bits are the layers. |
| `mask` | layers | `all` | The layers it hits. A name from `layers`, a list of names, or a number whose bits are the layers. |
| `active` | bool | `true` | Whether it is armed right now. |
| `enabled` | bool | `true` | Whether it takes part in the game. |
| `damage` | int | `0` | What a hit costs. |
| `knockback` | vec2 | `(0, 0)` | How a hit pushes the other away. |
| `one_shot` | bool | `false` | Whether it is over after the first hit. |
| `on_hit` | event | |  |

## `Hurtbox2D`

Where something can be hurt by a `Hitbox2D`.

| | Type | Without it | |
| --- | --- | --- | --- |
| `shape` | box, circle | `box` | A box stays upright. |
| `rect` | vec4 | `(-0.5, -0.5, 1, 1)` | x, y, width and height, in place of `offset` and `size`. |
| `offset` | vec2 | `(0, 0)` | Where its middle is, seen from the entity. |
| `size` | vec2 | `(1, 1)` | Width and height. A circle takes the smaller of the two. |
| `layer` | layers | `[1]` | The layers it is in. A name from `layers`, a list of names, or a number whose bits are the layers. |
| `mask` | layers | `all` | The layers that can hurt it. A name from `layers`, a list of names, or a number whose bits are the layers. |
| `active` | bool | `true` | Whether it can be hit right now. |
| `enabled` | bool | `true` | Whether it takes part in the game. |
| `on_hurt` | event | |  |

## `Camera2D`

What the player sees.

| | Type | Without it | |
| --- | --- | --- | --- |
| `enabled` | bool | `true` | Whether it takes part in the game. |
| `active` | bool | `true` | Whether the scene is seen through it. |
| `position` | vec2 | `(0, 0)` | The middle of the viewport in the world. Without it the camera starts at its entity. |
| `follow` | text | `""` | The name of the entity it follows. Without one a script moves it, or nothing does. |
| `offset` | vec2 | `(0, 0)` | How far it stays away from what it follows. |
| `zoom` | float | `1` | Part of the view that is shown. `0.5` shows half of it, twice as big. |
| `rotation` | angle | `0deg` | Counter-clockwise, such as `90deg`. |
| `viewport` | vec2 | `(1280, 720)` | How much of the world is seen at a zoom of 1, in units. |
| `world_bounds` | vec4 | `(0, 0, 0, 0)` | x, y, width and height of the part of the world it never leaves. `(0, 0, 0, 0)` is no limit. |
| `pixel_snap` | float | `0` | Rounds the position to steps of this many units. `0` is off. |
| `damping` | float | `8` | How quickly it catches up with what it follows. `0` is at once, and else more is quicker. |
| `deadzone` | vec2 | `(0, 0)` | How far what it follows can move before it comes along. |
| `pixel_snap_anchor` | vec2 | `(0, 0)` | Where the steps of `pixel_snap` start. |
| `lookahead` | vec2 | `(0, 0)` | How far it looks ahead of something that moves. |
| `shake_frequency` | float | `28` | How quick a shake goes to and fro. |
| `shake(strength: float, time: duration)` |  | | Shakes the view by up to `strength` units, less and less until `time` is over, as in `me.view.shake(4, time: 300ms)`. |
| `show(fade?: duration, ease?: choice): Task<bool>` |  | | Shows the game through this camera, and switches off the one that was `active`. With a `fade` the view goes over from there within that time, as in `scene.Door.eye.show(fade: 800ms)`, and without one it is a cut. `await` gives `true` once it is there, or `false` if another camera was shown before that. |
| `world_to_screen(place: vec2): vec2?` |  | | Where a place in the world is in the viewport: `(0, 0)` is the middle and 1 up is the upper edge, as `input.pointer()` has it. `null` if nothing is seen through this camera. |
| `screen_to_world(point: vec2): vec2?` |  | | Where a point of the viewport is in the world, in the same numbers, as in `me.view.screen_to_world(input.pointer())`. |

## `Tilemap2D`

A map made in Tiled.

| | Type | Without it | |
| --- | --- | --- | --- |
| `enabled` | bool | `true` | Whether it takes part in the game. |
| `asset` | asset | `""` | The `.tmx` file. |
| `origin` | vec2 | `(0, 0)` | Moves the map, seen from the entity. |
| `opacity` | float | `1` | `0` is clear. |
| `snap_parallax` | bool | `false` | Moves layers with parallax by whole units only. |
| `parallax_origin` | vec2 | | Only to read.  |
| `sorting_layer` | layer | `-1` | Layers are drawn from the lowest to the highest. A name from `layers` of `project.hor` or its number. |
| `order_in_layer` | int | `0` | Which is drawn first within a layer, the lowest. |
| `foreground_layer` | layer | `1` | The sorting layer of the tiles that are in front. |
| `collision` | bool | `false` | Whether the tiles are walls and floors. |
| `cast_shadows` | bool | `true` | Whether the tiles stop light. |
| `silhouette_shadows` | bool | `true` | Shadows follow the image of a tile and not its square. |
| `emit_lights` | bool | `true` | Whether the lamps of the map are lit. |
| `animation_speed` | float | `1` | `2` plays animated tiles twice as fast. |
| `geometry_occlusion` | bool | | Only to read.  |
| `geometry_occlusion_reach` | float | | Only to read.  |
| `geometry_occlusion_strength` | float | | Only to read.  |

## `SpawnPoint2D`

Where somebody starts.

| | Type | Without it | |
| --- | --- | --- | --- |
| `enabled` | bool | `true` | Whether it takes part in the game. |
| `slot` | int | `0` | Who starts here. Player one is `0`. |
| `facing` | int | `0` | `1` is to the right, `-1` to the left and `0` is up to the game. |
| `active` | bool | `true` | Whether it is used. |
