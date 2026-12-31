# 3D: bodies and sound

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

## `Cut3D`

Removes a part of the model or block of the same entity, for example a corner of a wall. Hex applies the cut and stores the result in a file, so it has no cost in the game. An entity can have several.

| | Type | Without it | |
| --- | --- | --- | --- |
| `enabled` | bool | `true` | Whether it is active. |
| `shape` | sphere, box, stroke | `sphere` | Shape of the region. `stroke` follows `points`. |
| `center` | vec3 | `(0, 0, 0)` | Center of the region in the space of the model. |
| `size` | vec3 | `(1, 1, 1)` | Size of the region in meters. A stroke only uses x, its width. |
| `rotation` | vec3 | `(0, 0, 0)` | Pitch, yaw and roll of the region in degrees. |
| `points` | list<vec3> | `[]` | Points of a stroke in the space of the model. |
| `jaggedness` | float | `0.5` | Roughness of the fracture surface, from 0 (smooth) to 1. |
| `interior` | asset | `""` | Texture of the fracture surface, repeated every meter. A file with the same name and the ending `_normal` adds relief. By default, the look of the model. |
| `thickness` | float | `0.2` | Thickness in meters of walls that are modeled as flat surfaces. |
| `support_width` | float | `0.25` | Minimum width in meters of a connection at the cut. Zero leaves any piece that is still connected. |
| `masonry` | vec3 | `(0, 0, 0)` | Repeating joint spacing in world meters along x, y (course height), and z, each between 0.025 and 0.6 m. For an upright sphere or box, this follows a running bond aligned with the region's rotation, with alternate courses offset by half a unit. With masonry on, `chunks` shifts how many bricks stay joined per rubble piece (up to 256 pieces). Zero uses the rough fracture. |
| `masonry_origin` | vec3 | `(0, 0, 0)` | The starting joint of an even course in model space. Match it to the brick or stone pattern on the wall. |
| `removed` | vanish, rubble | `vanish` | What happens to the removed part. `rubble` leaves it on the ground in pieces. |
| `chunks` | int | `24` | Approximate number of pieces with `removed: rubble`. |
| `seed` | int | `0` | Random seed for the fracture surface and the pieces. |
| `model` | asset | `""` | The model before the first cut. Set by Hex. |
| `baked` | asset | `""` | The model after all cuts (`.glb`). Set by Hex. |

## `Ruin3D`

A recipe for turning the model or block beside it into a ruin. Hex applies the recipe and stores the result in a file.

| | Type | Without it | |
| --- | --- | --- | --- |
| `enabled` | bool | `true` | Whether it is active. |
| `amount` | float | `0.5` | Overall degree of damage, from 0 to 1. |
| `missing` | float | `0.5` | Amount of large missing parts, from 0 to 1. |
| `chips` | float | `0.5` | Amount of chipped edges, from 0 to 1. |
| `cracks` | float | `0.3` | Amount of cracks across the surface, from 0 to 1. |
| `lean` | float | `0` | How far a broken section leans, from 0 to 1. |
| `rubble` | float | `0.5` | Amount of settled rubble, from 0 to 1. |
| `growth` | float | `0.4` | Amount of growth where a preset is chosen in Hex, from 0 to 1. |
| `seed` | int | `1` | Random seed of the ruin. |
| `model` | asset | `""` | The original model. Set by Hex. |
| `baked` | asset | `""` | The model after the ruin is applied (`.glb`). Set by Hex. |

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

## `AudioArea3D`

Plays a sound where the listener is inside an area. The sound and room reverb fade outside the area.

| | Type | Without it | |
| --- | --- | --- | --- |
| `enabled` | bool | `true` | Whether it is active. |
| `shape` | box, sphere | `box` | Shape of the area. A sphere with different dimensions is an ellipsoid. |
| `size` | vec3 | `(6, 6, 6)` | Full dimensions of the area in meters, before entity scale. |
| `sound` | asset | `""` | Sound file for the area. May be empty for a reverb-only area. |
| `volume` | float | `1` | Volume inside the area, from 0 to 2. |
| `fade` | float | `1` | Meters outside the area over which the sound and reverb fade to silence. |
| `loop` | bool | `true` | Repeat the sound while the listener is inside. |
| `bus` | music, effects, interface | `effects` | The audio bus that controls the volume. |
| `reverb` | [a group](#audioarea3dreverb) | | Reverb of the area. |

### `AudioArea3D.reverb`

Reverb of the area.

| | Type | Without it | |
| --- | --- | --- | --- |
| `preset` | off, room, hall, cave, valley | `off` | The decay used when the value below is zero. |
| `wet` | float | `0.25` | Amount of reverb applied to sounds heard inside. |
| `decay` | float | `0` | Seconds for the reverb to decay by 60 dB. Zero uses the preset. |
