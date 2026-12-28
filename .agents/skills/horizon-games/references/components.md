# Components

What an entity can have, with the page of its fields. A component of your own is a `component` or a `behaviour`.

## [2D: images, bodies, camera and maps](api-2d-components.md)

| Component | |
| --- | --- |
| `Sprite2D` | An image. Its size is the `size` of the entity. |
| `Animator2D` | Plays the animations of the sheet or the Aseprite file that the `Sprite2D` beside it shows. |
| `Text2D` | A text in the world. |
| `CharacterBody2D` | A body that a script moves and that stops at walls and floors. |
| `RigidBody2D` | A body that the physics move. |
| `Collider2D` | What others run into, or a sensor that notices them. |
| `Hitbox2D` | Hurts what it touches: the blade, the fist, the spikes. |
| `Hurtbox2D` | Where something can be hurt by a `Hitbox2D`. |
| `Camera2D` | What the player sees. |
| `Tilemap2D` | A map made in Tiled. |
| `SpawnPoint2D` | Where somebody starts. |

## [2D: light, particles and sound](api-2d-effects.md)

| Component | |
| --- | --- |
| `RenderPipeline2D` | How the scene is lit and drawn. The first enabled one counts. |
| `Light2D` | A lamp. |
| `ParticleEmitter2D` | Sparks, smoke, rain: many small things that are born here and fade. |
| `AudioSource2D` | A sound with a place. |
| `AudioListener2D` | The ears of the player. |

## [3D: models, bodies and sound](api-3d-physics.md)

| Component | |
| --- | --- |
| `Mesh3D` | A mesh from a `.glb`, `.gltf` or `.obj`. |
| `PrototypeBlock3D` | A block of the prototype kit. A shape ignores the fields it has no use for. |
| `Material3D` | Replaces a material of the mesh beside it. |
| `Collider3D` | Static, unless a `RigidBody3D` or `CharacterBody3D` stands beside it. |
| `RigidBody3D` | Moved by physics. |
| `CharacterBody3D` | Walks: slopes, steps, platforms and walls. |
| `Joint3D` | Holds the body beside it to another one, or to the world, as the two stand in the scene. |
| `Breakable3D` | Lets the model or the block beside it break into chunks when something hits it hard enough. What it is made of says how: stone and brick into lumps, wood into boards and splinters, glass, clay and ice into shards. |
| `AudioSource3D` | A sound with a place. |
| `Footsteps3D` | The sounds of steps, beside a `CharacterBody3D` or on anything else that moves over the ground. With an `Animator3D` below it a step is heard when a foot of the model comes down, and without one by the way it goes. The `FootstepSound3D` beside it say what each ground sounds like. |
| `FootstepSound3D` | The sound of `Footsteps3D` for one kind of ground. Several for the same ground take turns, so that not every step is the same. |
| `AudioListener3D` | The ears of the player. |

## [3D: animation, figures and finding a way](api-3d-characters.md)

| Component | |
| --- | --- |
| `Animator3D` | Plays the animations of the model in the mesh beside it. |
| `Locomotion3D` | Walks a figure: it picks the clips that go with how fast its `CharacterBody3D` really moves and where, turns the model, keeps it on its feet when something pushes it, and carries out orders such as `walk_to`. It stands beside the `CharacterBody3D`, with the model on the same entity or below it. A script that sets the `velocity` of the body needs nothing else. |
| `FootPlacement3D` | Puts the feet of the animated model beside it on the ground that is there: each on its own step of a stair, and flat on a slope. It also takes the jerk out of the steps of a `CharacterBody3D` above it. |
| `Ragdoll3D` | Lets the model beside it go limp and fall, with the bones it has. It goes on from the pose and the speed of the `Animator3D`. A `CharacterBody3D` on it or above it goes along on the ground. |
| `BoneAttachment3D` | Lets its entity follow a bone of the model on an entity above it, as a hat follows the head. |
| `NavMesh3D` | The ground on which each `NavMeshAgent3D` in this box finds its path. The entity is the middle of the box, which doesn't turn with it. The ground is every collider that stands still, and a body at rest is an obstacle. When a wall breaks, a door opens or water rises, the paths change with it. Somebody larger than `radius` and `height` needs a `NavMesh3D` of their own. |
| `NavMeshAgent3D` | Lets a figure move by itself to where a script sends it, by a path of the `NavMesh3D` it is in. It belongs beside the `CharacterBody3D`, sets its `velocity` while it moves and lets it fall. Without a body it is moved over the ground, which costs less, runs into nothing and never falls. |

## [3D: camera, light and environment](api-3d-light.md)

| Component | |
| --- | --- |
| `Camera3D` | Looks along the entity's -Z. |
| `SpringArm3D` | Holds a camera behind its pivot and pulls it in when something is in between. |
| `DirectionalLight3D` | Shines along the entity's -Z, like the sun. |
| `OmniLight3D` | Shines in every direction. |
| `SpotLight3D` | Shines in a cone along the entity's -Z. |
| `Environment3D` | Sky, light from everywhere, fog, wind, weather, and how the camera shows it all, for the whole scene. What belongs together stands in a block, as in `fog: { density: 0.02 }`. A scene has one: of several that are switched on, the first counts. |
| `EnvironmentVolume3D` | A place with fog, exposure, bloom and color grading of its own. Its shape is that of the `Collider3D` beside it: a box, a sphere, a capsule or a cylinder. |
| `LightProbeVolume3D` | Bounced light for everything inside its box, also the walls at its edge. |
| `ReflectionProbe3D` | Reflections for everything inside its box. |

## [3D: terrain, water, plants and particles](api-3d-world.md)

| Component | |
| --- | --- |
| `Terrain3D` | Ground of up to four materials, each a `TerrainLayer3D` of the same entity. Where two meet the higher one wins, so that sand and grass fill the joints between stones first. It lies over the mesh beside it, or it is terrain of its own that is sculpted, see `heights`. |
| `TerrainLayer3D` | One layer of the `Terrain3D` beside it. There can be several on an entity. |
| `Water3D` | A lake, a pool or a pond with the waves the wind makes. The entity stands in the middle of its surface. |
| `Path3D` | A curve through a scene, for a river, a patrol or a platform that moves. An entity has only one. |
| `River3D` | A river or a brook. It flows along the `Path3D` beside it, from its first point to its last one, and takes along what floats in it. |
| `PlantField3D` | Grass on the ground inside its box, and what every `PlantKind3D` beside it adds. It grows on colliders that stand still. |
| `PlantKind3D` | Ferns, flowers, bushes or stones that grow in the `PlantField3D` beside it. An entity can have several, each with a model of its own. Nothing collides with them. |
| `ParticleEmitter3D` | Smoke, sparks, dust, rain: many small things that are born here and fade. |
