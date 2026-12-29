# Components

Built-in engine components grouped by `api-*.md` reference page. Define custom data with `component` and logic with `behaviour`.

## [2D: sprites, bodies, camera and tilemaps](api-2d-components.md)

| Component | Purpose |
| --- | --- |
| `Sprite2D` | Draws an image scaled to the entity's `size` |
| `Animator2D` | Plays sprite-sheet or Aseprite animations for the sibling `Sprite2D` |
| `Text2D` | Draws world-space 2D text |
| `CharacterBody2D` | Script-driven 2D body colliding with walls and floors |
| `RigidBody2D` | Physics-driven 2D body |
| `Collider2D` | Collision shape or trigger sensor |
| `Hitbox2D` | Damage volume (blade, fist, spikes) |
| `Hurtbox2D` | Vulnerable volume damaged by `Hitbox2D` |
| `Camera2D` | 2D viewport camera |
| `Tilemap2D` | Renders and collides a Tiled `.tmx` map |
| `SpawnPoint2D` | Named 2D spawn marker |

## [2D: light, particles and sound](api-2d-effects.md)

| Component | Purpose |
| --- | --- |
| `RenderPipeline2D` | 2D lighting and rendering settings (first enabled instance applies) |
| `Light2D` | 2D point or directional light |
| `ParticleEmitter2D` | 2D particle emitter (sparks, smoke, rain) |
| `AudioSource2D` | Positional 2D sound emitter |
| `AudioListener2D` | 2D audio listener position |

## [3D: models, bodies and sound](api-3d-physics.md)

| Component | Purpose |
| --- | --- |
| `Mesh3D` | Loads a `.glb`, `.gltf`, or `.obj` mesh |
| `PrototypeBlock3D` | Primitive shape for prototyping (unused fields ignored) |
| `Material3D` | Overrides a material on the sibling `Mesh3D` |
| `Collider3D` | Static collider unless paired with `RigidBody3D` or `CharacterBody3D` |
| `RigidBody3D` | Dynamic or kinematic 3D physics body |
| `CharacterBody3D` | Character controller handling slopes, steps, platforms, and walls |
| `Joint3D` | Connects a body to another body or the world at its current pose |
| `Breakable3D` | Fractures sibling mesh/block on strong impact (lumps for stone/brick, splinters for wood, shards for glass/clay/ice) |
| `AudioSource3D` | Positional 3D sound emitter |
| `Footsteps3D` | Triggers step sounds from sibling/child `Animator3D` feet or distance moved, paired with `FootstepSound3D` |
| `FootstepSound3D` | Surface-specific step audio for `Footsteps3D` (multiple entries per surface alternate) |
| `AudioListener3D` | 3D audio listener position |

## [3D: animation, characters and navigation](api-3d-characters.md)

| Component | Purpose |
| --- | --- |
| `Animator3D` | Plays skeletal animations on the sibling `Mesh3D` |
| `Locomotion3D` | Drives character clips, turning, balance, and orders (`walk_to`) from sibling `CharacterBody3D` velocity |
| `FootPlacement3D` | Ground-aligns animated feet on stairs/slopes and smooths parent `CharacterBody3D` steps |
| `Ragdoll3D` | Switches sibling `Animator3D` into physics ragdoll using current pose/velocity while parent `CharacterBody3D` follows |
| `BoneAttachment3D` | Attaches its entity to a named bone of a parent model |
| `NavMesh3D` | Axis-aligned walkable box around the entity (static colliders = ground, resting bodies = obstacles; updates dynamically; larger agents need their own) |
| `NavMeshAgent3D` | Navigates a `NavMesh3D`, setting sibling `CharacterBody3D` velocity (or moving directly without collisions if no body) |

## [3D: camera, light and environment](api-3d-light.md)

| Component | Purpose |
| --- | --- |
| `Camera3D` | 3D camera looking along entity `-Z` |
| `SpringArm3D` | Holds a child camera behind a pivot and pulls it inward on occlusion |
| `DirectionalLight3D` | Sun-style directional light along entity `-Z` |
| `OmniLight3D` | Omnidirectional point light |
| `SpotLight3D` | Cone spotlight along entity `-Z` |
| `Environment3D` | Scene sky, GI, fog, wind, weather, exposure, bloom, and grading in grouped blocks (first enabled instance applies) |
| `EnvironmentVolume3D` | Local fog, exposure, bloom, and grading volume shaped by sibling `Collider3D` (box, sphere, capsule, cylinder) |
| `LightProbeVolume3D` | Bounced GI light for everything inside its box and boundary walls |
| `ReflectionProbe3D` | Local reflections inside its box |

## [3D: terrain, water, plants and particles](api-3d-world.md)

| Component | Purpose |
| --- | --- |
| `Terrain3D` | Height-blended terrain with up to 4 sibling `TerrainLayer3D` materials over a mesh or sculpted `heights` |
| `TerrainLayer3D` | One material layer on the sibling `Terrain3D` |
| `Water3D` | Wind-animated lake or pond centered on the entity surface |
| `Path3D` | Scene curve for rivers, patrols, or moving platforms (max one per entity) |
| `River3D` | Flowing water carrying floating bodies along sibling `Path3D` |
| `PlantField3D` | Grows grass and sibling `PlantKind3D` meshes on static colliders within its box |
| `PlantKind3D` | Model-based scatter species (ferns, flowers, bushes) inside sibling `PlantField3D`, with no collisions |
| `ParticleEmitter3D` | GPU 3D particle emitter (smoke, sparks, dust, rain) |
