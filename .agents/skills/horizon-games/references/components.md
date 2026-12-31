# Components

What an entity can have, with the page of its fields. A component of your own is a `component` or a `behaviour`.

## [2D: images, bodies, camera and maps](api-2d-components.md)

| Component | |
| --- | --- |
| `Sprite2D` | An image. Its size is the `size` of the entity. |
| `Animator2D` | Plays animations of the sprite sheet or Aseprite file of the `Sprite2D` on the same entity. |
| `Text2D` | Text in the world. |
| `CharacterBody2D` | A body moved by a script. It collides with walls and floors. |
| `RigidBody2D` | A body moved by physics. |
| `Collider2D` | A shape for collisions, or a sensor that detects contacts. |
| `Hitbox2D` | Damages what it touches, for example a blade, a fist or spikes. |
| `Hurtbox2D` | An area that can be damaged by a `Hitbox2D`. |
| `Camera2D` | The camera of the player. |
| `Tilemap2D` | A map created in Tiled. |
| `SpawnPoint2D` | A start position. |

## [2D: light, particles and sound](api-2d-effects.md)

| Component | |
| --- | --- |
| `RenderPipeline2D` | Lighting and rendering settings of the scene. The first enabled one is used. |
| `Light2D` | A light. |
| `ParticleEmitter2D` | Emits particles, for example sparks, smoke or rain. |
| `AudioSource2D` | A sound with a position. |
| `AudioListener2D` | The position from which sounds are heard. |

## [3D: models and materials](api-3d-models.md)

| Component | |
| --- | --- |
| `Mesh3D` | A mesh from a `.glb`, `.gltf` or `.obj` file. |
| `PrototypeBlock3D` | A simple shape for prototypes. Fields that a shape doesn't use are ignored. |
| `Material3D` | Replaces a material of the mesh on the same entity. |

## [3D: bodies and sound](api-3d-physics.md)

| Component | |
| --- | --- |
| `Collider3D` | Static, unless the same entity has a `RigidBody3D` or `CharacterBody3D`. |
| `RigidBody3D` | A body moved by physics. |
| `CharacterBody3D` | A character that handles slopes, steps, platforms and walls. |
| `Joint3D` | Connects the body to another one or to the world, in their current position. |
| `Breakable3D` | Breaks the model or block of the same entity into chunks on a strong impact. The shape of the chunks depends on the surface type: lumps for stone and brick, splinters for wood, shards for glass, clay and ice. |
| `Cut3D` | Removes a part of the model or block of the same entity, for example a corner of a wall. Hex applies the cut and stores the result in a file, so it has no cost in the game. An entity can have several. |
| `Ruin3D` | A recipe for turning the model or block beside it into a ruin. Hex applies the recipe and stores the result in a file. |
| `AudioSource3D` | A sound with a position. |
| `Footsteps3D` | Footstep sounds for a `CharacterBody3D` or anything else that moves on the ground. With an `Animator3D` below it, steps follow the feet of the model, otherwise the distance moved. Add a `FootstepSound3D` for each surface type. |
| `FootstepSound3D` | The sound of `Footsteps3D` for a surface type. Several for the same type alternate. |
| `AudioListener3D` | The position from which sounds are heard. |
| `AudioArea3D` | Plays a sound where the listener is inside an area. The sound and room reverb fade outside the area. |

## [3D: animation, figures and finding a way](api-3d-characters.md)

| Component | |
| --- | --- |
| `Animator3D` | Plays animations of the model in the mesh of the same entity. |
| `Locomotion3D` | Controls a walking figure: selects clips for the actual movement of its `CharacterBody3D`, rotates the model, keeps balance when pushed and runs orders, for example `walk_to`. Belongs on the entity of the `CharacterBody3D`, with the model on the same entity or below it. A script only has to set the `velocity` of the body. |
| `FootPlacement3D` | Places the feet of the animated model on the ground, for example on stairs and slopes. Also smooths the steps of the `CharacterBody3D` above it. |
| `Ragdoll3D` | Turns the model into a ragdoll that falls, starting with the pose and speed of the `Animator3D`. A `CharacterBody3D` on the entity or above it follows on the ground. |
| `BoneAttachment3D` | Attaches its entity to a bone of the model on a parent entity, for example a hat to the head. |
| `NavMesh3D` | The walkable area for every `NavMeshAgent3D` in this box. The entity is the center of the box, which doesn't rotate with it. Static colliders are ground, and bodies at rest are obstacles. Paths update when walls break, doors open or water rises. Agents larger than `radius` and `height` require their own `NavMesh3D`. |
| `NavMeshAgent3D` | Moves a figure to a target along a path of its `NavMesh3D`. Belongs on the entity of the `CharacterBody3D`, whose `velocity` it sets while moving. Without a body, it is moved over the ground directly, which is faster but has no collisions or falling. |

## [3D: hair, clothes and secondary motion](api-3d-hair.md)

| Component | |
| --- | --- |
| `Hair3D` | Hair as strands on the head of a figure, on the entity with its `Mesh3D` and `Animator3D`. Replaces the hair cards of the model up to about 30 m from the camera. With the quality `performance` and in browsers, the hair cards are drawn. |
| `Garment3D` | A garment on a figure, on the entity with its `Mesh3D` and `Animator3D`. A figure has one for each garment. If two use the same slot and layer, the last one is worn. |
| `Outfit3D` | Lets scripts change the clothes of a figure, on the entity with its `Mesh3D` and `Animator3D`. |
| `SoftMotion3D` | Adjusts the secondary motion of a character: follow-through of trunk, head and arms, landing, breathing, soft tissue, hair and skirts. Every `Mesh3D` with an `Animator3D` and a known skeleton has it by default, so add this only to change it. Feet and aim stay exact. |

## [3D: camera, light and environment](api-3d-light.md)

| Component | |
| --- | --- |
| `Camera3D` | Looks along the entity's -Z. |
| `SpringArm3D` | Keeps a camera at a distance behind its pivot and moves it closer if something is in between. |
| `DirectionalLight3D` | Directional light along the entity's -Z, like the sun. |
| `OmniLight3D` | Light in all directions. |
| `SpotLight3D` | Light in a cone along the entity's -Z. |
| `Environment3D` | Sky, ambient light, fog, wind, weather and camera settings of the scene. Related values are grouped, for example `fog: { density: 0.02 }`. If several are enabled, the first is used. |
| `EnvironmentVolume3D` | An area with its own fog, exposure, bloom and color grading. Uses the shape of the `Collider3D` on the same entity: box, sphere, capsule or cylinder. |
| `FogVolume3D` | Fog in one place, for example mist over a pond or dust in a beam of light. Adds to the `fog` of the `Environment3D` and is lit by the sun and all lights. |
| `LightProbeVolume3D` | Bounced light for everything inside its box, including walls at its edge. |
| `ReflectionProbe3D` | Reflections for everything inside its box. |

## [3D: terrain, water, roads, buildings and large scenes](api-3d-world.md)

| Component | |
| --- | --- |
| `Terrain3D` | Terrain with up to four materials, each a `TerrainLayer3D` on the same entity. Layers blend by height, so sand and grass fill the joints between stones first. Covers the mesh of the entity, or is a sculpted terrain of its own, see `heights`. |
| `TerrainEditLayer3D` | `TerrainEditLayer3D` holds height differences for the sculpted `Terrain3D` on the same entity. `TerrainLayer3D` holds a surface material. Up to eight edit layers are summed before rivers, roads and holes are applied. |
| `TerrainLayer3D` | A layer of the `Terrain3D` on the same entity. An entity can have several. |
| `TerrainHole3D` | Cuts an opening into every `Terrain3D` above and below it, for example for a cellar or a tunnel entrance. The terrain isn't rendered there and has no collisions. The sculpted terrain itself isn't changed. |
| `Water3D` | A lake, pool or pond with waves created by the wind. The entity is at the center of its surface. |
| `Path3D` | A path through the scene, for example for a river, a patrol or a moving platform. One per entity. |
| `River3D` | A river or stream along the `Path3D` of the same entity, from its first to its last point. Carries floating objects. |
| `Road3D` | A road along the `Path3D` of the same entity, as wide as the path. Levels and paints every `Terrain3D` below it. The sculpted and painted terrain itself isn't changed, so the ground follows the path and is as before without it. |
| `PathMesh3D` | Places models along the `Path3D` of the same entity. Add several path meshes for curbs, walls or posts. |
| `Tube3D` | Sweeps cables, ropes or pipes along the `Path3D` of the same entity. |
| `FloorPlan3D` | Builds a house from the closed, sharp-cornered Path3D on the same entity. |
| `Opening3D` | Cuts a door or window through a wall of the parent floor plan. |
| `BlockMesh3D` | Draws an edited block from polygon faces stored in a shape file. |
| `KitPiece3D` | Names the connections on a prefab so Hex can snap kit pieces together. |
| `Streaming3D` | How much of a scene larger than 1 km is loaded around the camera. The scene is loaded in cells even without it. One per scene is enough. |
| `Area3D` | A part of the scene in its own scene file, which can also be opened alone. The entities of the file are children of this entity. Only an entity at the root of the scene can have an area. |

## [3D: plants, scattered models, landscapes and particles](api-3d-plants.md)

| Component | |
| --- | --- |
| `PlantField3D` | Grass inside its box, plus the plants of every `PlantKind3D` on the same entity. Grows on static colliders. |
| `PlantKind3D` | Plants or stones that grow in the `PlantField3D` of the same entity, for example ferns, flowers or bushes. An entity can have several, each with its own model. They have no collisions. |
| `Scatter3D` | Places many models or prefabs at random, for example rocks along a river. Hex and agents place them as ordinary entities below this one, so the game has nothing to do. |
| `Landscape3D` | A generated landscape around the origin with hills, rivers, forest and meadows, loaded in cells around the camera. Its plants and ground come from a `biome` prefab. One per scene. |
| `TreeStand3D` | A group of trees in the biome of a `Landscape3D`, repeated all over the landscape. Every entity below it with a `Mesh3D` is a tree. |
| `GroundCover3D` | A plant or stone on the ground of a `Landscape3D`, with the model of the `Mesh3D` on the same entity. Belongs in the biome. |
| `Growth3D` | Moss, lichen or ivy on the `Mesh3D` of the same entity, on walls and undersides too. An entity can have several, one for each kind of growth. The model file isn't changed. |
| `ParticleEmitter3D` | Emits particles, for example smoke, sparks, dust or rain. |
