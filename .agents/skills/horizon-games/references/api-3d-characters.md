# 3D: animation, figures and finding a way

## `Animator3D`

Plays the animations of the model in the mesh beside it.

| | Type | Without it | |
| --- | --- | --- | --- |
| `enabled` | bool | `true` | Whether it takes part in the game. |
| `clip` | text | `""` | The animation, by its name in the file of the model. One that isn't there leaves the model at rest. Setting it changes the animation at once. |
| `speed` | float | `1` | 1 is as it was made, 2 is twice as fast, below 0 goes backwards. |
| `loop` | bool | `true` | Begins again at its end. Off, it keeps the last pose and `on_finished` is called. |
| `playing` | bool | `true` | Off, it holds the pose it has. |
| `time` | float | | Seconds since the animation began. Setting it jumps there, and `0` begins again. |
| `play(clip: text, fade?: duration, sync?: bool)` |  | | Changes to an animation. The one it has already goes on, so a script may say this in each tick. Another one takes over within `fade`, or at once without it. With `sync` it goes on where the one before is in its round, as from a walk to a run. |
| `stop()` |  | | Holds the pose it has. `playing = true` goes on from there. |
| `animation_event(name: text): Task<bool>` |  | | Waits until an animation comes past an event of this name, as in `await guard.animator.animation_event("arm_up")`. An event is a moment of a clip that has a name in the list beside the model, `figure.clips.hor` for `figure.glb`. `await` gives `false` if none can come any more, because another animation has taken over or the entity is gone. |
| `blend` | text | `""` | A second animation that is mixed into the first and keeps step with it, such as a run into a walk. Both should begin with the same foot. `play` empties it. |
| `blend_weight` | float | `0` | How much of `blend` there is, from 0 to 1. |
| `root_motion` | bool | `false` | For an animation that walks away from where it began: keeps the model at its entity, and `root_motion_delta` says how far it went. |
| `root_motion_delta` | vec3 | | Only to read. Metres that the animation went over the ground in the last tick, seen from its entity. Only with `root_motion`. |
| `play_layer(bone: text, clip: text, fade?: duration, loop?: bool)` |  | | Plays an animation on one bone and everything that hangs on it, over what the rest does, such as a wave while walking. One that doesn't `loop` ends by itself, and `on_finished` is called. |
| `stop_layer(bone: text, fade?: duration)` |  | | Ends within `fade` what `play_layer` began. |
| `rotate_bone(bone: text, by: quat)` |  | | Turns a bone beside what the animation does, about the axes of the model: X to its right, Y up. It stays so until another `rotate_bone` or `release_bone`. |
| `look_at(bone: text, place: vec3, weight?: float)` |  | | Turns a bone, such as a head, to a place in the world, as far as a neck goes. `weight` is how much, up to 1. Call it again when the place moves. |
| `ik_to(bone: text, place: vec3, ik_weight?: float)` |  | | Holds a bone, such as a hand, at a place in the world. The two bones above it bend for that. Call it again when the place moves. |
| `release_bone(bone: text)` |  | | Ends `rotate_bone`, `look_at` and `ik_to` of a bone, within a moment. |

## `Locomotion3D`

Walks a figure: it picks the clips that go with how fast its `CharacterBody3D` really moves and where, turns the model, keeps it on its feet when something pushes it, and carries out orders such as `walk_to`. It stands beside the `CharacterBody3D`, with the model on the same entity or below it. A script that sets the `velocity` of the body needs nothing else.

| | Type | Without it | |
| --- | --- | --- | --- |
| `enabled` | bool | `true` | Whether it takes part in the game. |
| `idle_clip` | text | `""` | The clip for standing. Empty takes one with a usual name, such as `Idle` or `Idle_Loop`, as for all of these. How fast and which way a clip goes is seen from its feet. |
| `walk_clip` | text | `""` | The clip for walking ahead. |
| `run_clip` | text | `""` | The clip for running. |
| `sprint_clip` | text | `""` | The clip for running as fast as it can. |
| `walk_back_clip` | text | `""` | The clip for walking backwards. Without one the clip for walking ahead is played backwards. |
| `step_left_clip` | text | `""` | The clip for walking to the left while looking ahead. Without one the legs turn into the way and the trunk stays. |
| `step_right_clip` | text | `""` | The clip for walking to the right while looking ahead. |
| `crouch_clip` | text | `""` | The clip for standing crouched. |
| `crouch_walk_clip` | text | `""` | The clip for walking crouched. |
| `jump_clip` | text | `""` | The clip for going up in the air. |
| `fall_clip` | text | `""` | The clip for coming down again. |
| `walk_speed` | float | `1.5` | Metres a second at which `walk_to` goes. |
| `run_speed` | float | `4.5` | Metres a second at which `run_to` goes. |
| `acceleration` | float | `10` | How quickly it gets faster and slower on such a way, in metres a second for each second. |
| `turn_speed` | angle | `540deg` | How far it turns in a second at most to where it goes or looks. With `0deg` a script turns it. |
| `balance` | float | `0.5` | How sure-footed it is when something pushes it, from 0 for somebody who falls as soon as a step is needed, to 1. |
| `can_trip` | bool | `false` | Whether it trips over loose things in its way. It sees the edge of a kerb and steps over it, unless it sprints, or runs and has just turned or looks elsewhere. Never on stairs and slopes. |
| `crouching` | bool | `false` | Whether it stands and walks crouched. |
| `state` | standing, moving, stumbling, down | | Only to read. What it does. `standing` may turn on the spot. `moving` is on its way or in the air, whether an order, a script or a push does that. `stumbling` takes steps against falling over, or runs on bent over after it has tripped. `down` lies or gets up, and the `state` of its `Ragdoll3D` says which. Whether an order still goes on is told by `running` of its task. |
| `walk_to(place: place, facing?: place, within?: float): Task<bool>` |  | | Goes straight to a place in the world or to an entity, also to one that moves, until it is at most `within` metres away. Without that it is 0.1, or 1 from somebody with a `CharacterBody3D`. It looks at `facing` on its way, or where it goes, also when that entity has left the game. `await` gives `true` once it is there, or `false` if something is in the way for a second, it falls, the entity that it goes to leaves the game, or another order takes over. |
| `run_to(place: place, facing?: place, within?: float): Task<bool>` |  | | The same at `run_speed`. |
| `turn_to(place: place, time?: duration): Task<bool>` |  | | Turns on the spot to a place in the world or to an entity, with steps. `time` says how long it takes. |
| `play(clip: text, fade?: duration): Task<bool>` |  | | Plays a clip of the model once, and changes to it within `fade`. `await` waits for its end. |
| `animation_event(name: text): Task<bool>` |  | | Waits until the model it walks with comes past an event of this name, as in `await guard.animation_event("arm_up")` after `guard.play("Shout")`. It is the `animation_event` of the `Animator3D` there, which also says when it gives `false`. |
| `stumble(toward: place, strength?: float): Task<bool>` |  | | Loses its balance toward a place and catches itself with a few steps. Only the direction to the place counts. With a `strength` of 1 it only just does, and with 0 it hardly has to step. 0.5 without it. |
| `trip(toward?: place): Task<bool>` |  | | Catches a foot on nothing. Somebody who walks catches themselves with a few steps, one who runs goes on bent over, and one who stands does it toward a place, or ahead. |
| `fall(): Task<bool>` |  | | Falls over, if its model has a `Ragdoll3D`. `await` waits until it lies there. |
| `get_up(): Task<bool>` |  | | Gets up again. `await` waits until it stands. |
| `stop()` |  | | Ends the order it has, and stands. |
| `face(place?: place)` |  | | Keeps the body turned to a place or an entity from now on, also while it goes somewhere else. Without one it looks where it goes again. |
| `look_at(place?: place)` |  | | The same with the head alone, as far as a neck can. At an entity that has a head it looks into the face. |
| `apply_impulse(impulse: vec3, at?: vec3)` |  | | Pushes it, in newton seconds, at a place in the world or at its chest. The limbs there give way, and it sways, takes a few steps, or falls if its model has a `Ragdoll3D`. How much it bears goes by `balance` and the `mass` of the `Ragdoll3D`. |

## `FootPlacement3D`

Puts the feet of the animated model beside it on the ground that is there: each on its own step of a stair, and flat on a slope. It also takes the jerk out of the steps of a `CharacterBody3D` above it.

| | Type | Without it | |
| --- | --- | --- | --- |
| `enabled` | bool | `true` | Whether it takes part in the game. |
| `left` | text | `""` | The bone of the left ankle, by its name in the file of the model. Without one it is looked for by the usual names, such as `LeftFoot` or `foot_l`. |
| `right` | text | `""` | The bone of the right ankle. |
| `max_offset` | float | `0.4` | Metres above and below its own height in which it looks for the ground. |
| `speed` | float | `15` | How fast a foot finds its height. Half of it takes twice as long. |
| `slope_weight` | float | `1` | How much a foot is laid on a slope, from 0 to 1. |
| `layer` | layers | `all` | The layers of the colliders it stands on. |

## `Ragdoll3D`

Lets the model beside it go limp and fall, with the bones it has. It goes on from the pose and the speed of the `Animator3D`. A `CharacterBody3D` on it or above it goes along on the ground.

| | Type | Without it | |
| --- | --- | --- | --- |
| `enabled` | bool | `true` | Whether it takes part in the game. |
| `active` | bool | `false` | Whether it falls or lies. Off, the animation takes over again from the way it lies. |
| `fade` | float | `0.4` | Seconds in which the animation takes over. |
| `up_from_back` | text | `""` | The clip with which it gets up after it lay on its back. In its first frame the figure lies on its back, and it is planted where the figure lies. Without one the animation takes over at once. |
| `up_from_front` | text | `""` | The same for one that lay on its belly. |
| `mass` | float | `70` | Kilograms of all of it. |
| `motor_strength` | float | `0` | How hard it tries to keep the pose of its animation while it falls, from 0 for limp to 1 for stiff. |
| `settle_strength` | float | `0.25` | How hard it holds the pose it had when it went limp, from 0 to 1. Its muscles give way within `settle_time` seconds, so that it goes down at its knees and hips instead of dropping like a sack. |
| `settle_time` | float | `0.5` | Seconds in which its muscles give way. |
| `brace_strength` | float | `0.2` | How hard it reaches for the ground with its arms while it falls, from 0 for not at all to 1. |
| `buckle_strength` | float | `0.2` | How hard its knees and hips bend when it goes limp while it stands. With 0 somebody who is pushed over falls stiffly like a board, and with 1 their legs fold up so fast that the feet leave the ground. |
| `damping` | float | `8` | How quickly its joints stop turning. With less of it the arms and legs fly about. |
| `max_angular_velocity` | float | `10` | How fast a limb turns at most when it goes limp, in radians a second. The clip may have moved it faster. |
| `friction` | float | `0.6` | How much it holds on to what it lies on. 0 slides like on ice. |
| `layer` | layers | `[1]` | The layers its parts are on while it is limp. |
| `mask` | layers | `all` | The layers its parts touch. |
| `state` | up, falling, lying, rising | | Only to read. What it does. `up` moves by its animation. `falling` is limp, and `lying` once it has been still for a moment. `rising` gets up with one of its two clips, and the character goes along with that clip and takes no steps of its own. |
| `face_up` | bool | | Only to read. Whether it is limp with its front to the sky, for the animation with which it gets up. |
| `apply_impulse(impulse: vec3, at?: vec3)` |  | | Gives it an impulse, at a point in the world such as where a shot hit, or in its middle. All of it goes along, and the parts near that point most. It counts only while it is limp. |

## `BoneAttachment3D`

Lets its entity follow a bone of the model on an entity above it, as a hat follows the head.

| | Type | Without it | |
| --- | --- | --- | --- |
| `enabled` | bool | `true` | Whether it takes part in the game. |
| `bone` | text | `""` | The bone, by its name in the file of the model. Without one of that name the entity stays where it is. |

## `NavMesh3D`

The ground on which each `NavMeshAgent3D` in this box finds its path. The entity is the middle of the box, which doesn't turn with it. The ground is every collider that stands still, and a body at rest is an obstacle. When a wall breaks, a door opens or water rises, the paths change with it. Somebody larger than `radius` and `height` needs a `NavMesh3D` of their own.

| | Type | Without it | |
| --- | --- | --- | --- |
| `enabled` | bool | `true` | Whether it takes part in the game. |
| `size` | vec3 | `(60, 12, 60)` | Metres from one side to the other. It has to be high enough for every floor in it. |
| `radius` | float | `0.4` | Metres from the middle of an agent to its side. They keep that far from walls. |
| `height` | float | `1.8` | Metres an agent needs above the ground. |
| `step_height` | float | `0.35` | Metres. The highest step they take. It should be the one of their `CharacterBody3D`. |
| `slope_limit` | angle | `46deg` | The steepest ground they walk on. It should be the one of their `CharacterBody3D`. |
| `wade_depth` | float | `0.6` | Metres of water in which they still walk. They go around what is deeper. With 0 they go around all water. |
| `layer` | layers | `all` | The layers of the colliders that are ground or obstacles. |
| `path(from: vec3, to: vec3): Task<list<vec3>?>` |  | | Finds the shortest path between two places in the world, as in `await scene.Ground.nav_mesh.path(me.world_position, to: goal)`. The list ends with the goal, and the place it begins at isn't in it. `null` if no path leads there. Right after a scene begins it waits until the ground is ready. |
| `nearest(position: vec3, within: float): vec3?` |  | | The place on the ground that is nearest to this one, at most `within` metres away. `null` if there is none, and also right after a scene begins, as long as the ground isn't ready. |

## `NavMeshAgent3D`

Lets a figure move by itself to where a script sends it, by a path of the `NavMesh3D` it is in. It belongs beside the `CharacterBody3D`, sets its `velocity` while it moves and lets it fall. Without a body it is moved over the ground, which costs less, runs into nothing and never falls.

| | Type | Without it | |
| --- | --- | --- | --- |
| `enabled` | bool | `true` | Whether it takes part in the game. |
| `speed` | float | `3.5` | Metres a second. |
| `acceleration` | float | `12` | How quickly it gets faster and slower, in metres a second for each second. |
| `turn_speed` | angle | `540deg` | How far it turns in a second towards where it goes. With 0 it doesn't turn by itself, for a figure that looks at its enemy while it goes around. |
| `avoidance` | bool | `true` | Whether it goes around other `NavMeshAgent3D` that move or stand in its way. |
| `state` | standing, moving, stuck | | Only to read. What it does. `standing` has no goal, or is there. `stuck` means that no path leads to its goal, or that it no longer comes nearer. It stays that until the next `move_to` or `stop`. |
| `goal` | vec3? | | Only to read. Where it is going. `null` when it isn't moving. |
| `move_to(position: vec3, within?: float): Task<bool>` |  | | Goes to a place in the world, as in `await me.agent.move_to(scene.Player.world_position, within: 1.5)`. `await` waits for it and gives `true` once it is at most `within` metres away, or `false` if it can't get there, `stop` was called or it was sent somewhere else. Without `within` it goes as near as it can stand. It can be called in every tick with a goal that moves. |
| `follow(path: Path3D, repeat?: bool): Task<bool>` |  | | Goes along a `Path3D` of the scene, as in `me.agent.follow(scene.Round.path, repeat: true)`. It begins at the point of it that is nearest. `await` gives `true` at its end. With `repeat` it goes round and round on a `closed` one, turns back at the ends of another one, and never gives `true`. |
| `stop()` |  | | Stops where it is. Who waits for its `move_to` or `follow` gets `false`. |
