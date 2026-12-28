# 3D: models, bodies and sound

## `Mesh3D`

A mesh from a `.glb`, `.gltf` or `.obj`.

| | Type | Without it | |
| --- | --- | --- | --- |
| `enabled` | bool | `true` | Whether it takes part in the game. |
| `asset` | asset | `""` | The file of the mesh. |
| `cast_shadows` | bool | `true` | Whether it casts shadows. |
| `visible` | bool | `true` | Whether it is drawn. |
| `lod_bias` | float | `0` | In powers of two: 1 allows twice the error, -1 half of it. |
| `tint` | color | `0xffffff` | Multiplied into the color of its materials. |
| `wind` | none, grass, bush, tree | `none` | How it moves in the `wind` of the `Environment3D`: like blades from the ground up, like a bush, or like a tree with a stiff trunk. Its y axis has to point up. Nothing moves while the wind has a `strength` of 0. |
| `sway` | float | `1` | How far `wind` moves it, from 0 for not at all to 4. 1 is usual, 2 twice as far. |

## `PrototypeBlock3D`

A block of the prototype kit. A shape ignores the fields it has no use for.

| | Type | Without it | |
| --- | --- | --- | --- |
| `enabled` | bool | `true` | Whether it takes part in the game. |
| `shape` | box, sphere, cylinder, capsule, wedge, linear_stairs, curved_stairs, archway, doorway_wall, window_wall, hollow_room, corridor, pillar | `box` |  |
| `size` | vec3 | `(1, 1, 1)` | Metres along X, Y and Z. |
| `material` | text | `"putty"` | `slate`, `putty`, `orange`, `red`, `blue` or `glass`. |
| `collision` | bool | `true` | Whether it gets a static collider. |
| `surface` | auto, stone, brick, gravel, sand, earth, mud, grass, wood, metal, glass, clay, cloth, ice, snow, flesh, plastic | `auto` | What it is made of: how a step on it sounds, how it looks in the rain. `auto` goes by a word in the names of its material, its tag and its entity. |
| `steps` | int | `8` | Of stairs. |
| `open_below` | bool | `false` | Stairs with room below, so a flight can stand over another. Without it they are solid to the ground. |
| `sides` | int | `32` | Of everything round. |
| `thickness` | float | `0.3` | Of the walls of an archway, room or corridor, and the height of a pillar's base and capital. |
| `opening` | vec4 | `(0, 0, 1, 2)` | x, y, width and height of a hole, from the middle of the wall's bottom edge. |
| `opening_back` | vec4 | `(0, 0, 0, 0)` | The same in the back wall of a room. None without a width. |
| `opening_left` | vec4 | `(0, 0, 0, 0)` | In its left wall. |
| `opening_right` | vec4 | `(0, 0, 0, 0)` | In its right wall. |
| `opening_floor` | vec4 | `(0, 0, 0, 0)` | In its floor. x counts from the middle, and y from the front wall to the back. |
| `opening_ceiling` | vec4 | `(0, 0, 0, 0)` | In its ceiling, measured as in the floor. |
| `angle` | angle | `90deg` | How far curved stairs turn. |
| `radius` | float | `1` | Inner radius of curved stairs. |
| `csg` | none, subtract, union | `none` | What it does to the blocks it overlaps. |

## `Material3D`

Replaces a material of the mesh beside it.

| | Type | Without it | |
| --- | --- | --- | --- |
| `enabled` | bool | `true` | Whether it takes part in the game. |
| `slot` | text | `""` | Name of the slot to replace. Empty for the first. |
| `surface` | auto, stone, brick, gravel, sand, earth, mud, grass, wood, metal, glass, clay, cloth, ice, snow, flesh, plastic | `auto` | What it stands for: weight, grip, the sound of a step on it and how it looks in the rain go by that. `auto` goes by a word in a name. |
| `base_color` | color | `0xffffff` | The color of the surface, of a metal the color of its reflections. |
| `metallic` | float | `0` | 0 for paint, wood or stone, 1 for bare metal. |
| `roughness` | float | `0.6` | 0 is a mirror, 1 is chalk. |
| `emissive` | color | `0x000000` | The color of the light it gives off by itself. |
| `emissive_strength` | float | `1` | How bright that light is. Within 30 cm of a lit lamp it counts as the lamp's shade: it looks bright, but only the lamp lights the room. |
| `normal_strength` | float | `1` | How deep the bumps of `normal_map` look. 0 is flat. |
| `occlusion` | float | `1` | How much the occlusion of `orm_map` darkens. 0 is not at all. |
| `clearcoat` | float | `0` | A clear layer on top, as on the paint of a car, from 0 to 1. |
| `clearcoat_roughness` | float | `0` | How rough that layer is. |
| `opacity` | float | `1` | 0 can not be seen, 1 is solid. |
| `ior` | float | `1.5` | Index of refraction. |
| `translucency` | float | `0` | Of leaves, paper and cloth: how much of the light behind comes through. |
| `alpha_cutout` | float | `0` | 0 for no alpha test. |
| `two_sided` | bool | `false` | Whether it is seen from behind as well. |
| `unlit` | bool | `false` | Whether it shows its color without light or shadow. |
| `uv_scale` | vec2 | `(1, 1)` | How often the textures repeat across it. |
| `triplanar` | bool | `false` | Whether the textures are laid on from three sides, so that a mesh needs no UVs. |
| `model_maps` | bool | `false` | Whether the textures of the model stay where this has none of its own. Only the textures: all numbers are the ones here, so leaves still need their `alpha_cutout` and `two_sided`. |
| `base_color_map` | asset | `""` | A texture with the color, multiplied with `base_color`. |
| `normal_map` | asset | `""` | A texture with the bumps of the surface. |
| `orm_map` | asset | `""` | Occlusion in red, roughness in green, metallic in blue. |
| `emissive_map` | asset | `""` | A texture with the light it gives off, multiplied with `emissive`. |

## `Collider3D`

Static, unless a `RigidBody3D` or `CharacterBody3D` stands beside it.

| | Type | Without it | |
| --- | --- | --- | --- |
| `enabled` | bool | `true` | Whether it takes part in the game. |
| `shape` | box, sphere, capsule, cylinder, convex, mesh | `box` | `convex` and `mesh` take the shape of the mesh beside it. |
| `size` | vec3 | `(1, 1, 1)` | Of a box. |
| `radius` | float | `0.5` | Metres, of a sphere or a capsule. |
| `height` | float | `2` | Whole height of a capsule or cylinder. |
| `offset` | vec3 | `(0, 0, 0)` | Where its middle is, from the entity. |
| `sensor` | bool | `false` | Reports what touches it, and stops nothing. |
| `surface` | auto, stone, brick, gravel, sand, earth, mud, grass, wood, metal, glass, clay, cloth, ice, snow, flesh, plastic | `auto` | What it is made of: weight, grip, the sound of a step on it and how it looks in the rain go by that. `auto` goes by the painted ground, the material or a word in a name. |
| `layer` | layers | `[1]` | The layers this collider is on. |
| `mask` | layers | `all` | The layers it touches. |

## `RigidBody3D`

Moved by physics.

| | Type | Without it | |
| --- | --- | --- | --- |
| `enabled` | bool | `true` | Whether it takes part in the game. |
| `kind` | dynamic, kinematic | `dynamic` | A kinematic body is moved by its pose, and pushes others. |
| `mass` | float? | `null` | Kilograms. Left out, it comes from the size of the colliders, from what they are `surface` and from `hollow`. |
| `total_mass` | float | | Only to read. Kilograms it really has, whether `mass` says them or they were worked out. |
| `hollow` | float | `0` | How much of it is air, from 0 to 1, for a crate or a barrel. It counts only without a `mass`. |
| `wind` | float | `1` | How much of the `wind` of the `Environment3D` it feels. With 0 it stays where it is in a storm. |
| `velocity` | vec3 | `(0, 0, 0)` | Metres a second. |
| `angular_velocity` | vec3 | `(0, 0, 0)` | Radians a second. |
| `friction` | float? | `null` | How much it holds on to what it touches. 0 slides. Left out, it comes from what the collider is `surface`, and is 0.5 where nothing tells that. |
| `restitution` | float | `0` | How much it bounces. |
| `linear_damping` | float | `0` | How fast it loses speed by itself. |
| `angular_damping` | float | `0` | How fast it stops turning by itself. |
| `gravity_scale` | float | `1` | How much gravity pulls it. 0 floats. |
| `lock_rotation` | bool | `false` | Whether it can not be turned over. |
| `continuous` | bool | `false` | Continuous collision detection, for small fast bodies. |
| `apply_impulse(impulse: vec3, at?: vec3)` |  | | Gives a dynamic body an impulse, in its middle or at a point in the world. |

## `CharacterBody3D`

Walks: slopes, steps, platforms and walls.

| | Type | Without it | |
| --- | --- | --- | --- |
| `enabled` | bool | `true` | Whether it takes part in the game. |
| `slope_limit` | angle | `46deg` | The steepest floor it can stand on. |
| `step_height` | float | `0.35` | Metres. The highest step it walks up without a jump. |
| `snap_distance` | float | `0.25` | Metres. How far below its feet the floor may be for it to stay on it, on stairs and slopes. |
| `skin_width` | float | `0.02` | Metres of room it keeps to what it runs into. |
| `push_force` | float | `600` | Newtons. How hard it pushes what stands in its way. A wooden crate of one metre needs 520 on a stone floor. |
| `inherit_platform` | bool | `true` | Whether it moves with the platform it stands on. |
| `velocity` | vec3 | `(0, 0, 0)` | Metres a second. |
| `floor_normal` | vec3 | | Only to read. Of the floor it stands on. |
| `platform_velocity` | vec3 | | Only to read. Of the platform it stands on. |
| `on_floor(): bool` |  | | Whether it stood on a floor after the last step. |
| `on_wall(): bool` |  | | Whether it touched a wall in the last step. |
| `on_ceiling(): bool` |  | | Whether it touched a ceiling in the last step. |
| `leave_floor()` |  | | Lets go of the floor, for a jump. |

## `Joint3D`

Holds the body beside it to another one, or to the world, as the two stand in the scene.

| | Type | Without it | |
| --- | --- | --- | --- |
| `enabled` | bool | `true` | Whether it takes part in the game. |
| `kind` | hinge, ball, slider, fixed | `hinge` | A hinge turns about the axis, a ball turns any way, a slider goes along the axis. |
| `to` | text | `""` | The name of the entity it is held to. Without one it is the next body above, or else the world. |
| `anchor` | vec3 | `(0, 0, 0)` | Where the joint is, seen from its own entity. |
| `axis` | vec3 | `(0, 1, 0)` | What a hinge turns about and a slider goes along. |
| `limited` | bool | `false` | Stops at min and max. |
| `min` | float | `-90` | A plain number from where it stood at first: degrees for a hinge, metres for a slider. |
| `max` | float | `90` | The other end, in the same unit: degrees for a hinge, metres for a slider. |
| `motor_speed` | float | `0` | A plain number: degrees a second for a hinge, metres a second for a slider. |
| `motor_force` | float | `0` | The most the motor pushes with. Without any there is no motor. |
| `spring` | float | `0` | How strongly it goes back to where it stood at first. |
| `damping` | float | `0` | How strongly that is slowed down. |
| `collision` | bool | `false` | Whether the two bodies can hit each other. |

## `Breakable3D`

Lets the model or the block beside it break into chunks when something hits it hard enough. What it is made of says how: stone and brick into lumps, wood into boards and splinters, glass, clay and ice into shards.

| | Type | Without it | |
| --- | --- | --- | --- |
| `enabled` | bool | `true` | Whether it takes part in the game. |
| `chunks` | int | `24` | About how many it breaks into. |
| `strength` | float | `1` | How much it bears, as a multiple of what is usual for what it is made of. With 2 it takes an impact twice as hard. |
| `seed` | int | `0` | Another number gives other chunks. |
| `interior` | asset | `""` | The texture on the fracture surfaces, one repeat to a metre. Without one they look like the thing itself. A `Material3D` with the slot `interior` can say more, and goes before it. |
| `broken` | float | | Only to read. How much of it has come loose, from 0 for whole to 1 for nothing left standing. Of something with a `RigidBody3D` the largest part counts as what is left, so ask for `broken > 0.5` and not for 1. |
| `shatter(at?: vec3, impulse?: float)` |  | | Breaks it. Without `impulse` all of it falls apart. With one, in newton seconds, as much breaks as an impact of that size breaks at that place, which can be nothing. Without `at` that is its middle. |

## `AudioSource3D`

A sound with a place.

| | Type | Without it | |
| --- | --- | --- | --- |
| `enabled` | bool | `true` | Whether it takes part in the game. |
| `audio` | asset | `""` | The file of the sound. |
| `bus` | music, effects, interface | `effects` | The bus whose volume it follows. |
| `volume` | float | `1` | From 0, which is silent, to 1. |
| `pitch` | float | `1` | How fast it plays. 2 is an octave higher. |
| `loop` | bool | `false` | Begins again at its end. |
| `autoplay` | bool | `false` | Starts with the scene. |
| `spatialize` | bool | `true` | Heard from where the entity is. Without it, the same everywhere. |
| `min_distance` | float | `1` | Full volume up to here. |
| `max_distance` | float | `40` | Silent from here on. |
| `rolloff` | linear, logarithmic | `linear` | How it fades between min_distance and max_distance. |
| `fade_in` | float | `0` | Seconds a started sound takes to come up from silence. |
| `cone_angle` | angle | `360deg` | Whole angle of the cone along -Z it is heard in. |
| `occlusion` | float | `1` | How much walls between it and whoever listens muffle it, from 0 to 1. |
| `reverb` | float | `1` | How much the room around whoever listens sends it back, from 0 to 1. |
| `play()` |  | | Starts the sound. |
| `stop()` |  | | Stops the sound. |

## `Footsteps3D`

The sounds of steps, beside a `CharacterBody3D` or on anything else that moves over the ground. With an `Animator3D` below it a step is heard when a foot of the model comes down, and without one by the way it goes. The `FootstepSound3D` beside it say what each ground sounds like.

| | Type | Without it | |
| --- | --- | --- | --- |
| `enabled` | bool | `true` | Whether it takes part in the game. |
| `audio` | asset | `""` | The sound of a step wherever no `FootstepSound3D` beside it fits. |
| `volume` | float | `0.6` | How loud a step at full speed is, from 0 for silent to 1. |
| `full_speed` | float | `6` | Metres a second from which on steps are as loud as they get. Slower ones are quieter. |
| `variation` | float | `0.08` | How much higher or lower each step sounds than the one before, from 0 to 0.5. |
| `stride` | float | `1` | How long a step is where no model shows its feet, against what is usual at that speed. |
| `landing` | float | `1.3` | How loud a landing after a jump or a fall is, against a step at full speed. 0 for none. |
| `max_distance` | float | `25` | Silent from here on. |
| `layer` | layers | `all` | The layers of the colliders it walks on. |

## `FootstepSound3D`

The sound of `Footsteps3D` for one kind of ground. Several for the same ground take turns, so that not every step is the same.

| | Type | Without it | |
| --- | --- | --- | --- |
| `enabled` | bool | `true` | Whether it takes part in the game. |
| `surface` | any, stone, brick, gravel, sand, earth, mud, grass, wood, metal, glass, clay, cloth, ice, snow, flesh, plastic | `any` | What it is that is walked on, and `any` for whatever no other sound is for. A ground says it with its `surface`, or with a word in the name of the painted layer, the material or the entity, such as `gravel`. Where nobody has a sound for brick, that for stone is heard. |
| `audio` | asset | `""` | The sound of a step on it. |

## `AudioListener3D`

The ears of the player.

| | Type | Without it | |
| --- | --- | --- | --- |
| `enabled` | bool | `true` | Whether it takes part in the game. |
| `active` | bool | `true` | Whether the game is heard from here. |
