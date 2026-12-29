# 3D: animation, figures and finding a way

## `Animator3D`

Plays animations of the model in the mesh of the same entity.

| | Type | Without it | |
| --- | --- | --- | --- |
| `enabled` | bool | `true` | Whether it is active. |
| `clip` | text | `""` | Name of the animation in the model file. An unknown name shows the rest pose. Setting it changes the animation immediately. |
| `speed` | float | `1` | 1 is the original speed, 2 is twice as fast, negative values play backwards. |
| `loop` | bool | `true` | Repeats the animation. If off, it keeps the last pose and calls `on_finished`. |
| `playing` | bool | `true` | If off, the current pose is held. |
| `time` | float | | Time since the start of the animation in seconds. Set it to seek, `0` to restart. |
| `play(clip: text, fade?: duration, sync?: bool)` |  | | Changes the animation. Has no effect if it is already playing, so it can be called in every tick. Blends within `fade`, or changes immediately without it. With `sync`, the new animation continues at the same point of the cycle, for example from walking to running. |
| `stop()` |  | | Pauses at the current pose. Resume with `playing = true`. |
| `animation_event(name: text): Task<bool>` |  | | Waits for an event of an animation, for example `await guard.animator.animation_event("arm_up")`. Events are named times of a clip, listed in `figure.clips.hor` for `figure.glb`. Returns `false` if the event can no longer occur because another animation started or the entity was removed. |
| `blend` | text | `""` | A second animation blended with the first and kept in step with it, for example running with walking. Both should start with the same foot. `play` clears it. |
| `blend_weight` | float | `0` | Weight of `blend`, from 0 to 1. |
| `root_motion` | bool | `false` | For animations that move away from their start: keeps the model at its entity and reports the movement in `root_motion_delta`. |
| `root_motion_delta` | vec3 | | Only to read. Ground movement of the animation in the last tick in meters, relative to its entity. Requires `root_motion`. |
| `play_layer(bone: text, clip: text, fade?: duration, loop?: bool)` |  | | Plays an animation on a bone and its children over the main animation, for example waving while walking. Without `loop`, it ends automatically and calls `on_finished`. |
| `stop_layer(bone: text, fade?: duration)` |  | | Ends the animation started by `play_layer` within `fade`. |
| `rotate_bone(bone: text, by: quat)` |  | | Rotates a bone in addition to the animation, around the axes of the model: X to its right, Y up. Stays until the next `rotate_bone` or `release_bone`. |
| `look_at(bone: text, place: vec3, weight?: float)` |  | | Rotates a bone, for example the head, towards a world position within natural limits. `weight` is 0 to 1. Call it again when the position changes. |
| `ik_to(bone: text, place: vec3, ik_weight?: float)` |  | | Holds a bone, for example a hand, at a world position. The two bones above it bend accordingly. Call it again when the position changes. |
| `release_bone(bone: text)` |  | | Ends `rotate_bone`, `look_at` and `ik_to` of a bone, with a short blend. |

## `SoftMotion3D`

Adjusts the secondary motion of a character: follow-through of trunk, head and arms, landing, breathing, soft tissue, hair and skirts. Every `Mesh3D` with an `Animator3D` and a known skeleton has it by default, so add this only to change it. Feet and aim stay exact.

| | Type | Without it | |
| --- | --- | --- | --- |
| `enabled` | bool | `true` | Whether it is active. |
| `amount` | float | `1` | Strength of all of it, from 0 to 2. With 0 only the clips move the model. |
| `follow` | float | `1` | How far head, trunk and arms lag behind, how far the trunk leans when starting, stopping and turning, and how far the knees bend on landing. From 0 to 2. |
| `breathing` | float | `1` | Depth of breathing, from 0 to 2. |
| `breaths` | float | `15` | Breaths per minute at rest. Up to 2.4 times as many after running. |
| `weight_shift` | float | `1` | How far a standing character shifts its weight between its legs, from 0 to 2. |
| `tension` | float | `0.5` | How much muscles tighten while running and jumping, from 0 to 1. |
| `build` | auto, slim, muscular, heavy, older | `auto` | Body type. Sets how far soft tissue moves and how fast it oscillates. `auto` uses the waist of the model to tell `slim` from `heavy`. |
| `chest` | [a group](#softmotion3dchest) | | Soft tissue of the chest. |
| `belly` | [a group](#softmotion3dbelly) | | Soft tissue of the belly. |
| `buttocks` | [a group](#softmotion3dbelly) | | Soft tissue of the buttocks. |
| `thighs` | [a group](#softmotion3dbelly) | | Soft tissue of the thighs. |
| `calves` | [a group](#softmotion3dbelly) | | Soft tissue of the calves. |
| `arms` | [a group](#softmotion3dbelly) | | Soft tissue of the upper arms. |
| `cheeks` | [a group](#softmotion3dbelly) | | Soft tissue of the cheeks. |
| `neck` | [a group](#softmotion3dbelly) | | Skin below the neck of an animal. |

### `SoftMotion3D.chest`

Soft tissue of the chest.

| | Type | Without it | |
| --- | --- | --- | --- |
| `amount` | float | `1` | Strength of this part, from 0 (firm) to 3. Multiplied by the `amount` of the component. |
| `stiffness` | float? | `null` | Oscillation frequency in hertz, 1 to 20. Higher values are stiffer. If not set, `build` decides. |
| `damping` | float? | `null` | Damping ratio, 0.05 to 1. With 1 it doesn't overshoot. If not set, the measured value is used. |
| `limit` | float? | `null` | Maximum displacement in meters. If not set, `build` and the size of the model decide. |
| `mass` | float? | `null` | Mass in kilograms. More mass oscillates slower and further. If not set, it is computed from the mesh. |
| `gravity` | float | `1` | How far it sags to another side when the body bends or lies down, from 0 to 2. |
| `cover` | float | `0.5` | Support by clothes, from 0 (none) to 1 (doesn't move). 0.5 is an everyday bra, 0.63 a sports bra. |
| `left` | float | `1` | Strength on the left side, from 0 to 2. |
| `right` | float | `1` | Strength on the right side, from 0 to 2. |

### `SoftMotion3D.belly`

Soft tissue of the belly. The same fields apply to `buttocks`, `thighs`, `calves`, `arms`, `cheeks`, `neck`.

| | Type | Without it | |
| --- | --- | --- | --- |
| `amount` | float | `1` | Strength of this part, from 0 (firm) to 3. Multiplied by the `amount` of the component. |
| `stiffness` | float? | `null` | Oscillation frequency in hertz, 1 to 20. Higher values are stiffer. If not set, `build` decides. |
| `damping` | float? | `null` | Damping ratio, 0.05 to 1. With 1 it doesn't overshoot. If not set, the measured value is used. |
| `limit` | float? | `null` | Maximum displacement in meters. If not set, `build` and the size of the model decide. |
| `mass` | float? | `null` | Mass in kilograms. More mass oscillates slower and further. If not set, it is computed from the mesh. |
| `gravity` | float | `1` | How far it sags to another side when the body bends or lies down, from 0 to 2. |
| `cover` | float | `0` | How firmly clothes or armor hold it, from 0 to 1. With 1 it doesn't move. |
| `left` | float | `1` | Strength on the left side, from 0 to 2. |
| `right` | float | `1` | Strength on the right side, from 0 to 2. |

## `Locomotion3D`

Controls a walking figure: selects clips for the actual movement of its `CharacterBody3D`, rotates the model, keeps balance when pushed and runs orders, for example `walk_to`. Belongs on the entity of the `CharacterBody3D`, with the model on the same entity or below it. A script only has to set the `velocity` of the body.

| | Type | Without it | |
| --- | --- | --- | --- |
| `enabled` | bool | `true` | Whether it is active. |
| `idle_clip` | text | `""` | The clip for standing. If this or another clip field is empty, common names are searched, for example `Idle` or `Idle_Loop`. Speed and direction are read from the foot movement. |
| `walk_clip` | text | `""` | The clip for walking forward. |
| `run_clip` | text | `""` | The clip for running. |
| `sprint_clip` | text | `""` | The clip for sprinting. |
| `walk_back_clip` | text | `""` | The clip for walking backward. By default, the clip for walking forward is played in reverse. |
| `step_left_clip` | text | `""` | The clip for walking left while facing forward. By default, only the legs turn into the direction of movement. |
| `step_right_clip` | text | `""` | The clip for walking right while facing forward. |
| `crouch_clip` | text | `""` | The clip for standing crouched. |
| `crouch_walk_clip` | text | `""` | The clip for walking crouched. |
| `jump_clip` | text | `""` | The clip for jumping up. |
| `fall_clip` | text | `""` | The clip for falling. |
| `walk_speed` | float | `1.5` | Speed of `walk_to` in m/s. |
| `run_speed` | float | `4.5` | Speed of `run_to` in m/s. |
| `acceleration` | float | `10` | Acceleration and deceleration in m/s². |
| `turn_speed` | angle | `540deg` | Maximum turning speed towards its direction or target. With `0deg`, a script controls the rotation. |
| `balance` | float | `0.5` | Balance when pushed, from 0 (falls when a step would be needed) to 1. |
| `can_trip` | bool | `false` | Whether it can trip over loose objects. It steps over the edges of curbs, except when sprinting, or when running after a turn or while looking elsewhere. Never on stairs and slopes. |
| `crouching` | bool | `false` | Whether it is crouched. |
| `state` | standing, moving, stumbling, down | | Only to read. The current state. `standing` includes turning in place. `moving` includes jumps and movement by orders, scripts or pushes. `stumbling` takes steps to keep its balance. `down` is lying or getting up, see `state` of its `Ragdoll3D`. Use `running` of its task to check whether an order is still active. |
| `walk_to(place: place, facing?: place, within?: float): Task<bool>` |  | | Moves in a straight line to a world position or an entity, following it if it moves, until it is at most `within` meters away. The default is 0.1, or 1 for an entity with a `CharacterBody3D`. Looks at `facing`, or in the direction of movement. `await` returns `true` on arrival, or `false` if it is blocked for a second, falls, the target is removed or another order starts. |
| `run_to(place: place, facing?: place, within?: float): Task<bool>` |  | | Same as `walk_to`, at `run_speed`. |
| `turn_to(place: place, time?: duration): Task<bool>` |  | | Turns in place towards a world position or an entity. `time` is the duration. |
| `play(clip: text, fade?: duration): Task<bool>` |  | | Plays a clip of the model once, blending within `fade`. `await` waits for its end. |
| `animation_event(name: text): Task<bool>` |  | | Waits for an event of the current animation, for example `await guard.animation_event("arm_up")` after `guard.play("Shout")`. Same as `animation_event` of the `Animator3D`, including when it returns `false`. |
| `stumble(toward: place, strength?: float): Task<bool>` |  | | Loses its balance towards a position and catches itself with a few steps. Only the direction matters. `strength` is 0 to 1, where 1 is just before falling. The default is 0.5. |
| `trip(toward?: place): Task<bool>` |  | | Trips without an obstacle. A walking figure catches itself with a few steps, a running one continues bent over, and a standing one stumbles towards a position or forward. |
| `fall(): Task<bool>` |  | | Falls over if its model has a `Ragdoll3D`. `await` waits until it is lying. |
| `get_up(): Task<bool>` |  | | Gets up. `await` waits until it is standing. |
| `stop()` |  | | Cancels the current order and stands still. |
| `face(place?: place)` |  | | Keeps the body turned towards a position or an entity, also while moving. Without an argument, it faces its direction of movement again. |
| `look_at(place?: place)` |  | | Same as `face`, but only for the head, within natural limits. Looks at the face of an entity with a head. |
| `apply_impulse(impulse: vec3, at?: vec3)` |  | | Applies an impulse in newton seconds at a world position or at the chest. The figure sways, takes a few steps, or falls if its model has a `Ragdoll3D`, depending on `balance` and the `mass` of the `Ragdoll3D`. |

## `FootPlacement3D`

Places the feet of the animated model on the ground, for example on stairs and slopes. Also smooths the steps of the `CharacterBody3D` above it.

| | Type | Without it | |
| --- | --- | --- | --- |
| `enabled` | bool | `true` | Whether it is active. |
| `left` | text | `""` | Name of the left ankle bone in the model file. By default, common names are searched, for example `LeftFoot` or `foot_l`. |
| `right` | text | `""` | Name of the right ankle bone. |
| `max_offset` | float | `0.4` | Search distance for the ground above and below its own height, in meters. |
| `speed` | float | `15` | Speed at which a foot adapts to the ground. Half the value takes twice as long. |
| `slope_weight` | float | `1` | How much a foot is aligned with slopes, from 0 to 1. |
| `layer` | layers | `all` | Collision layers of the ground. |

## `Ragdoll3D`

Turns the model into a ragdoll that falls, starting with the pose and speed of the `Animator3D`. A `CharacterBody3D` on the entity or above it follows on the ground.

| | Type | Without it | |
| --- | --- | --- | --- |
| `enabled` | bool | `true` | Whether it is active. |
| `active` | bool | `false` | Whether the ragdoll is active. If off, the animation takes over from the current pose. |
| `fade` | float | `0.4` | Blend time to the animation in seconds. |
| `up_from_back` | text | `""` | The clip for getting up from the back. Its first frame must show the figure on its back. Without a clip, the animation takes over immediately. |
| `up_from_front` | text | `""` | The clip for getting up from the front. |
| `mass` | float | `70` | Total mass in kilograms. |
| `motor_strength` | float | `0` | How strongly it keeps the pose of its animation while falling, from 0 (limp) to 1 (stiff). |
| `settle_strength` | float | `0.25` | How strongly it holds its last pose at the start, from 0 to 1. Fades within `settle_time` seconds, so the figure collapses at the knees and hips. |
| `settle_time` | float | `0.5` | Time in seconds until its muscles have relaxed. |
| `brace_strength` | float | `0.2` | How strongly it reaches for the ground with its arms while falling, from 0 to 1. |
| `buckle_strength` | float | `0.2` | How strongly knees and hips bend when it collapses while standing. With 0 it falls stiffly, with 1 the legs fold so fast that the feet leave the ground. |
| `damping` | float | `8` | Damping of the joints. Lower values make arms and legs swing more. |
| `max_angular_velocity` | float | `10` | Maximum angular speed of a limb at the start, in radians per second. The clip may have been faster. |
| `friction` | float | `0.6` | Friction with the ground. 0 is like ice. |
| `layer` | layers | `[1]` | Collision layers of its parts while the ragdoll is active. |
| `mask` | layers | `all` | The layers its parts collide with. |
| `state` | up, falling, lying, rising | | Only to read. The current state. `up` is animated, `falling` is active, `lying` is active and at rest, `rising` plays one of the clips for getting up. The character moves with that clip. |
| `face_up` | bool | | Only to read. Whether it lies on its back, to select the clip for getting up. |
| `apply_impulse(impulse: vec3, at?: vec3)` |  | | Applies an impulse at a world position, for example of a shot, or at its center. Parts near that position are affected most. Only has an effect while the ragdoll is active. |

## `Hair3D`

Hair as strands on the head of a figure, on the entity with its `Mesh3D` and `Animator3D`. Replaces the hair cards of the model up to about 30 m from the camera. With the quality `performance` and in browsers, the hair cards are drawn.

| | Type | Without it | |
| --- | --- | --- | --- |
| `enabled` | bool | `true` | Whether it is active. |
| `groom` | asset | `""` | The `.groom` file made for the model, for example `models/figure.groom`. It names the bones that the strands follow. |
| `color` | color | `0x3c2e25` | Color at the roots. |
| `tip_color` | color | `0x544032` | Color at the tips. |
| `thickness` | float | `0.12` | Thickness of a strand in millimeters. |
| `density` | float | `1` | Fraction of the strands in the file that are drawn, from 0 to 1. |
| `gloss` | float | `0.5` | Gloss, from 0 (dull) to 1 (narrow, bright highlights). |

## `BoneAttachment3D`

Attaches its entity to a bone of the model on a parent entity, for example a hat to the head.

| | Type | Without it | |
| --- | --- | --- | --- |
| `enabled` | bool | `true` | Whether it is active. |
| `bone` | text | `""` | Name of the bone in the model file. If it isn't found, the entity doesn't move. |

## `NavMesh3D`

The walkable area for every `NavMeshAgent3D` in this box. The entity is the center of the box, which doesn't rotate with it. Static colliders are ground, and bodies at rest are obstacles. Paths update when walls break, doors open or water rises. Agents larger than `radius` and `height` require their own `NavMesh3D`.

| | Type | Without it | |
| --- | --- | --- | --- |
| `enabled` | bool | `true` | Whether it is active. |
| `size` | vec3 | `(60, 12, 60)` | Size in meters. Must be high enough to include every floor. |
| `radius` | float | `0.4` | Radius of an agent in meters. Agents keep this distance from walls. |
| `height` | float | `1.8` | Height of an agent in meters. |
| `step_height` | float | `0.35` | Maximum step height in meters. Should match the `CharacterBody3D` of the agents. |
| `slope_limit` | angle | `46deg` | Maximum slope. Should match the `CharacterBody3D` of the agents. |
| `wade_depth` | float | `0.6` | Maximum water depth for walking, in meters. Agents avoid deeper water. With 0, they avoid all water. |
| `layer` | layers | `all` | Collision layers of ground and obstacles. |
| `path(from: vec3, to: vec3): Task<list<vec3>?>` |  | | Finds the shortest path between two world positions, for example `await scene.Ground.nav_mesh.path(me.world_position, to: goal)`. The list includes the goal, but not the start. `null` if there is no path. After a scene starts, it waits until the navigation mesh is ready. |
| `nearest(position: vec3, within: float): vec3?` |  | | The nearest walkable position, at most `within` meters away. `null` if there is none, or if the navigation mesh isn't ready yet after a scene starts. |

## `NavMeshAgent3D`

Moves a figure to a target along a path of its `NavMesh3D`. Belongs on the entity of the `CharacterBody3D`, whose `velocity` it sets while moving. Without a body, it is moved over the ground directly, which is faster but has no collisions or falling.

| | Type | Without it | |
| --- | --- | --- | --- |
| `enabled` | bool | `true` | Whether it is active. |
| `speed` | float | `3.5` | Speed in m/s. |
| `acceleration` | float | `12` | Acceleration and deceleration in m/s². |
| `turn_speed` | angle | `540deg` | Maximum turning speed towards its direction. With 0, it doesn't turn automatically, for example to keep facing an enemy. |
| `avoidance` | bool | `true` | Whether it avoids other `NavMeshAgent3D`. |
| `state` | standing, moving, stuck | | Only to read. The current state. `standing` has no goal or has reached it. `stuck` has no path or makes no progress, until the next `move_to` or `stop`. |
| `goal` | vec3? | | Only to read. The current goal, or `null` if it isn't moving. |
| `move_to(position: vec3, within?: float): Task<bool>` |  | | Moves to a world position, for example `await me.agent.move_to(scene.Player.world_position, within: 1.5)`. `await` returns `true` when it is at most `within` meters away, or `false` if it can't get there, is stopped or gets another goal. Without `within`, it moves as close as possible. Can be called in every tick for a moving goal. |
| `follow(path: Path3D, repeat?: bool): Task<bool>` |  | | Moves along a `Path3D` of the scene, for example `me.agent.follow(scene.Round.path, repeat: true)`. Starts at the nearest point. `await` returns `true` at the end. With `repeat`, it loops on a `closed` path, turns around at the ends of an open one, and never returns `true`. |
| `stop()` |  | | Stops. A waiting `move_to` or `follow` returns `false`. |
