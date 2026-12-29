# 3D: models, bodies and sound

## `Mesh3D`

A mesh from a `.glb`, `.gltf` or `.obj` file.

| | Type | Without it | |
| --- | --- | --- | --- |
| `enabled` | bool | `true` | Whether it is active. |
| `asset` | asset | `""` | The mesh file. |
| `cast_shadows` | on, off, only | `on` | Whether it casts shadows. `only` casts shadows without drawing the mesh in cameras, reflections, or light probes. |
| `visible` | bool | `true` | Whether it is visible. |
| `lod_bias` | float | `0` | LOD bias in powers of two. 1 allows twice the error, -1 half of it. |
| `tint` | color | `0xffffff` | Color multiplied with its materials. |
| `wind` | none, grass, bush, tree | `none` | Movement in the `wind` of the `Environment3D`: like grass, a bush, or a tree with a stiff trunk. Its y axis must point up. No movement at a wind `strength` of 0. |
| `sway` | float | `1` | Strength of the movement in the `wind`, from 0 to 4. 1 is normal. |

## `PrototypeBlock3D`

A simple shape for prototypes. Fields that a shape doesn't use are ignored.

| | Type | Without it | |
| --- | --- | --- | --- |
| `enabled` | bool | `true` | Whether it is active. |
| `shape` | box, sphere, cylinder, capsule, wedge, linear_stairs, curved_stairs, archway, doorway_wall, window_wall, hollow_room, corridor, pillar | `box` |  |
| `size` | vec3 | `(1, 1, 1)` | Size along X, Y and Z in meters. |
| `material` | text | `"putty"` | `slate`, `putty`, `orange`, `red`, `blue` or `glass`. |
| `collision` | bool | `true` | Whether it has a static collider. |
| `surface` | auto, stone, brick, gravel, sand, earth, mud, grass, wood, metal, glass, clay, cloth, ice, snow, flesh, plastic | `auto` | Surface type for footstep sounds and the look in rain. `auto` uses words in the names of its material, tag and entity. |
| `steps` | int | `8` | Number of steps for stairs. |
| `open_below` | bool | `false` | Stairs with free space below, for stacked flights. If off, they are solid down to the ground. |
| `sides` | int | `32` | Number of segments for round shapes. |
| `thickness` | float | `0.3` | Wall thickness of an archway, room or corridor, and height of the base and capital of a pillar. |
| `opening` | vec4 | `(0, 0, 1, 2)` | x, y, width and height of an opening, from the center of the wall's bottom edge. |
| `opening_back` | vec4 | `(0, 0, 0, 0)` | The opening in the back wall of a room. None if the width is 0. |
| `opening_left` | vec4 | `(0, 0, 0, 0)` | The opening in the left wall. |
| `opening_right` | vec4 | `(0, 0, 0, 0)` | The opening in the right wall. |
| `opening_floor` | vec4 | `(0, 0, 0, 0)` | The opening in the floor. x is measured from the center, y from the front wall to the back. |
| `opening_ceiling` | vec4 | `(0, 0, 0, 0)` | The opening in the ceiling, measured like in the floor. |
| `angle` | angle | `90deg` | Angle of curved stairs. |
| `radius` | float | `1` | Inner radius of curved stairs. |
| `csg` | none, subtract, union | `none` | How it is combined with overlapping blocks. |

## `Material3D`

Replaces a material of the mesh on the same entity.

| | Type | Without it | |
| --- | --- | --- | --- |
| `enabled` | bool | `true` | Whether it is active. |
| `slot` | text | `""` | Name of the material slot to replace. Empty for the first one. |
| `surface` | auto, stone, brick, gravel, sand, earth, mud, grass, wood, metal, glass, clay, cloth, ice, snow, flesh, plastic | `auto` | Surface type for mass, friction, footstep sounds and the look in rain. `auto` uses words in names. |
| `base_color` | color | `0xffffff` | Base color, or the reflection color of a metal. |
| `metallic` | float | `0` | 0 for paint, wood or stone, 1 for bare metal. |
| `roughness` | float | `0.6` | 0 is smooth, 1 is rough. |
| `emissive` | color | `0x000000` | Color of the emitted light. |
| `emissive_strength` | float | `1` | Brightness of the emitted light. Within 30 cm of a light, it counts as its lampshade: it looks bright, but only the light illuminates the room. |
| `normal_strength` | float | `1` | Strength of `normal_map`. 0 is flat. |
| `occlusion` | float | `1` | Strength of the occlusion in `orm_map`. 0 is off. |
| `clearcoat` | float | `0` | Clear coat, for example on car paint, from 0 to 1. |
| `clearcoat_roughness` | float | `0` | Roughness of the clear coat. |
| `opacity` | float | `1` | 0 is transparent, 1 is opaque. |
| `ior` | float | `1.5` | Index of refraction. |
| `translucency` | float | `0` | Light that shines through thin material, for example leaves, paper or cloth. |
| `alpha_cutout` | float | `0` | Alpha threshold. 0 turns the alpha test off. |
| `two_sided` | bool | `false` | Whether back faces are visible. |
| `unlit` | bool | `false` | Shows the color without light or shadow. |
| `uv_scale` | vec2 | `(1, 1)` | Tiling of the textures. |
| `triplanar` | bool | `false` | Projects the textures from three sides, so the mesh doesn't need UVs. |
| `model_maps` | bool | `false` | Keeps the textures of the model where none are set here. All other values are taken from here, so leaves still require `alpha_cutout` and `two_sided`. |
| `base_color_map` | asset | `""` | Color texture, multiplied with `base_color`. |
| `normal_map` | asset | `""` | Normal map. |
| `orm_map` | asset | `""` | Occlusion in red, roughness in green, metallic in blue. |
| `emissive_map` | asset | `""` | Texture of the emitted light, multiplied with `emissive`. |

## `Collider3D`

Static, unless the same entity has a `RigidBody3D` or `CharacterBody3D`.

| | Type | Without it | |
| --- | --- | --- | --- |
| `enabled` | bool | `true` | Whether it is active. |
| `shape` | box, sphere, capsule, cylinder, convex, mesh | `box` | `convex` and `mesh` use the mesh of the same entity. |
| `size` | vec3 | `(1, 1, 1)` | Size of a box. |
| `radius` | float | `0.5` | Radius of a sphere or capsule in meters. |
| `height` | float | `2` | Total height of a capsule or cylinder. |
| `offset` | vec3 | `(0, 0, 0)` | Offset of its center from the entity. |
| `sensor` | bool | `false` | Reports contacts without blocking. |
| `surface` | auto, stone, brick, gravel, sand, earth, mud, grass, wood, metal, glass, clay, cloth, ice, snow, flesh, plastic | `auto` | Surface type for mass, friction, footstep sounds and the look in rain. `auto` uses the painted ground, the material or words in a name. |
| `layer` | layers | `[1]` | The layers this collider is in. |
| `mask` | layers | `all` | The layers it collides with. |

## `RigidBody3D`

A body moved by physics.

| | Type | Without it | |
| --- | --- | --- | --- |
| `enabled` | bool | `true` | Whether it is active. |
| `kind` | dynamic, kinematic | `dynamic` | A kinematic body is moved by its transform and pushes others. |
| `mass` | float? | `null` | Mass in kilograms. By default, calculated from the size of the colliders, their `surface` and `hollow`. |
| `total_mass` | float | | Only to read. Actual mass in kilograms, whether set or calculated. |
| `hollow` | float | `0` | Fraction of air, from 0 to 1, for example for a crate or barrel. Only applies without `mass`. |
| `wind` | float | `1` | Influence of the `wind` of the `Environment3D`. With 0, wind has no effect. |
| `velocity` | vec3 | `(0, 0, 0)` | Speed in m/s. |
| `angular_velocity` | vec3 | `(0, 0, 0)` | In radians per second. |
| `friction` | float? | `null` | Friction. 0 slides. By default, taken from the `surface` of the collider, or 0.5 if unknown. |
| `restitution` | float | `0` | Bounciness. |
| `linear_damping` | float | `0` | Damping of the speed. |
| `angular_damping` | float | `0` | Damping of the rotation. |
| `gravity_scale` | float | `1` | Factor for gravity. 0 floats. |
| `lock_rotation` | bool | `false` | Prevents rotation. |
| `continuous` | bool | `false` | Continuous collision detection, for small, fast bodies. |
| `apply_impulse(impulse: vec3, at?: vec3)` |  | | Applies an impulse to a dynamic body, at its center or at a world position. |

## `CharacterBody3D`

A character that handles slopes, steps, platforms and walls.

| | Type | Without it | |
| --- | --- | --- | --- |
| `enabled` | bool | `true` | Whether it is active. |
| `slope_limit` | angle | `46deg` | Maximum slope it can stand on. |
| `step_height` | float | `0.35` | Maximum step height without a jump, in meters. |
| `snap_distance` | float | `0.25` | Maximum distance to the floor at which it stays on the ground, in meters, for stairs and slopes. |
| `skin_width` | float | `0.02` | Minimum distance to obstacles in meters. |
| `push_force` | float | `600` | Force for pushing objects, in newtons. A wooden crate of one meter requires 520 on a stone floor. |
| `inherit_platform` | bool | `true` | Whether it moves with the platform it is on. |
| `velocity` | vec3 | `(0, 0, 0)` | Speed in m/s. |
| `floor_normal` | vec3 | | Only to read. Normal of the floor. |
| `platform_velocity` | vec3 | | Only to read. Velocity of the platform. |
| `on_floor(): bool` |  | | Whether it was on a floor after the last step. |
| `on_wall(): bool` |  | | Whether it touched a wall in the last step. |
| `on_ceiling(): bool` |  | | Whether it touched a ceiling in the last step. |
| `leave_floor()` |  | | Detaches from the floor, for a jump. |

## `Joint3D`

Connects the body to another one or to the world, in their current position.

| | Type | Without it | |
| --- | --- | --- | --- |
| `enabled` | bool | `true` | Whether it is active. |
| `kind` | hinge, ball, slider, fixed | `hinge` | `hinge` rotates around the axis, `ball` rotates freely, `slider` moves along the axis. |
| `to` | text | `""` | Name of the connected entity. By default, the next body above, otherwise the world. |
| `anchor` | vec3 | `(0, 0, 0)` | Position of the joint relative to its entity. |
| `axis` | vec3 | `(0, 1, 0)` | Rotation axis of a hinge or direction of a slider. |
| `limited` | bool | `false` | Limits the movement to min and max. |
| `min` | float | `-90` | Minimum relative to the initial position, as a number: degrees for a hinge, meters for a slider. |
| `max` | float | `90` | Maximum relative to the initial position, as a number: degrees for a hinge, meters for a slider. |
| `motor_speed` | float | `0` | Target speed as a number: degrees per second for a hinge, m/s for a slider. |
| `motor_force` | float | `0` | Maximum force of the motor. 0 turns the motor off. |
| `spring` | float | `0` | Strength of the spring towards the initial position. |
| `damping` | float | `0` | Damping of the spring. |
| `collision` | bool | `false` | Whether the two bodies can collide with each other. |

## `Breakable3D`

Breaks the model or block of the same entity into chunks on a strong impact. The shape of the chunks depends on the surface type: lumps for stone and brick, splinters for wood, shards for glass, clay and ice.

| | Type | Without it | |
| --- | --- | --- | --- |
| `enabled` | bool | `true` | Whether it is active. |
| `chunks` | int | `24` | Approximate number of chunks. |
| `strength` | float | `1` | Strength relative to the default of its surface type. 2 withstands an impact twice as strong. |
| `seed` | int | `0` | Random seed for the shape of the chunks. |
| `interior` | asset | `""` | Texture of the fracture surfaces, repeated every meter. By default, the look of the object itself. A `Material3D` with the slot `interior` overrides it. |
| `pattern` | auto, even, point, grain, slabs | `auto` | Fracture pattern. `auto` follows the surface type, `even` makes chunks of similar size, `point` makes them smaller towards `center`, `grain` cuts long splinters along the longest side, `slabs` cuts flat layers. |
| `center` | vec3 | `(0, 0, 0)` | Position of the smallest chunks with `pattern: point`, in the space of the model. |
| `repair` | bool | `false` | Closes an open or flat model before it is cut. The model itself doesn't change. Without it, an open model doesn't break and the engine reports the number of open edges. |
| `thickness` | float | `0.02` | Thickness in meters that `repair` gives to flat surfaces. |
| `anchored` | list<vec3> | `[]` | Positions in the space of the model. The chunks that contain them never come loose. Chunks that touch a static collider at the start hold without it. |
| `baked` | asset | `""` | Baked chunks (`.chunks.glb`) from Hex. The game loads them and cuts nothing, and `chunks`, `seed`, `pattern`, `center`, `repair` and `thickness` have no effect. |
| `lifetime` | float | `0` | Time in seconds after which loose chunks disappear. With 0, they stay until the limit of the scene is reached. |
| `broken` | float | | Only to read. Fraction that has broken off, from 0 (intact) to 1. The largest part of a `RigidBody3D` counts as remaining, so check for `broken > 0.5` instead of 1. |
| `shatter(at?: vec3, impulse?: float)` |  | | Breaks it. Without `impulse`, it breaks completely. With `impulse` in newton seconds, it breaks like after an impact of that strength at `at`, possibly not at all. The default for `at` is its center. |

## `AudioSource3D`

A sound with a position.

| | Type | Without it | |
| --- | --- | --- | --- |
| `enabled` | bool | `true` | Whether it is active. |
| `audio` | asset | `""` | The sound file. |
| `bus` | music, effects, interface | `effects` | The audio bus that controls its volume. |
| `volume` | float | `1` | From 0 (silent) to 1. |
| `pitch` | float | `1` | Playback speed. 2 is one octave higher. |
| `loop` | bool | `false` | Repeats the sound. |
| `autoplay` | bool | `false` | Starts with the scene. |
| `spatialize` | bool | `true` | Plays at the position of the entity. If off, it is the same everywhere. |
| `min_distance` | float | `1` | Distance up to which it has full volume. |
| `max_distance` | float | `40` | Distance from which it is silent. |
| `rolloff` | linear, logarithmic | `linear` | Volume curve between min_distance and max_distance. |
| `fade_in` | float | `0` | Fade-in time in seconds. |
| `cone_angle` | angle | `360deg` | Full angle of the cone along -Z in which it is heard. |
| `occlusion` | float | `1` | How much walls between it and the listener muffle it, from 0 to 1. |
| `reverb` | float | `1` | Reverb of the room around the listener, from 0 to 1. |
| `play()` |  | | Starts the sound. |
| `stop()` |  | | Stops the sound. |

## `Footsteps3D`

Footstep sounds for a `CharacterBody3D` or anything else that moves on the ground. With an `Animator3D` below it, steps follow the feet of the model, otherwise the distance moved. Add a `FootstepSound3D` for each surface type.

| | Type | Without it | |
| --- | --- | --- | --- |
| `enabled` | bool | `true` | Whether it is active. |
| `audio` | asset | `""` | The step sound for ground without a matching `FootstepSound3D`. |
| `volume` | float | `0.6` | Volume of a step at full speed, from 0 to 1. |
| `full_speed` | float | `6` | Speed at which steps have full volume, in m/s. Slower steps are quieter. |
| `variation` | float | `0.08` | Random variation of the pitch, from 0 to 0.5. |
| `stride` | float | `1` | Length of a step without a visible model, relative to the default for that speed. |
| `landing` | float | `1.3` | Volume of a landing relative to a step at full speed. 0 is off. |
| `max_distance` | float | `25` | Distance from which it is silent. |
| `layer` | layers | `all` | Collision layers of the ground. |

## `FootstepSound3D`

The sound of `Footsteps3D` for a surface type. Several for the same type alternate.

| | Type | Without it | |
| --- | --- | --- | --- |
| `enabled` | bool | `true` | Whether it is active. |
| `surface` | any, stone, brick, gravel, sand, earth, mud, grass, wood, metal, glass, clay, cloth, ice, snow, flesh, plastic | `any` | The surface type, or `any` for all without a sound of their own. The ground sets it with `surface` or a word in the name of the painted layer, the material or the entity, for example `gravel`. Brick uses the sound for stone if it has none. |
| `audio` | asset | `""` | The step sound. |

## `AudioListener3D`

The position from which sounds are heard.

| | Type | Without it | |
| --- | --- | --- | --- |
| `enabled` | bool | `true` | Whether it is active. |
| `active` | bool | `true` | Whether this is the active listener. |
