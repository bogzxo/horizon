# 3D: models and materials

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
| `material` | asset | `""` | Material file, for example `materials/brick.material.hor`. Fields that are set here override those of the file. |
| `surface` | auto, stone, brick, gravel, sand, earth, mud, grass, wood, metal, glass, clay, cloth, ice, snow, flesh, plastic | `auto` | Surface type for mass, friction, footstep sounds and the look in rain. `auto` uses words in names. |
| `base_color` | color | `0xffffff` | Base color, or the reflection color of a metal. |
| `metallic` | float | `0` | 0 for paint, wood or stone, 1 for bare metal. |
| `roughness` | float | `0.6` | 0 is smooth, 1 is rough. |
| `normal_strength` | float | `1` | Strength of `maps.normal`. 0 is flat. |
| `occlusion` | float | `1` | Strength of the occlusion texture. 0 is off. |
| `translucency` | float | `0` | Light that shines through thin material, for example leaves, paper or cloth. |
| `alpha_cutout` | float | `0` | Alpha threshold. 0 turns the alpha test off. |
| `two_sided` | bool | `false` | Whether back faces are visible. |
| `unlit` | bool | `false` | Shows the color without light or shadow. |
| `uv_scale` | vec2 | `(1, 1)` | Tiling of the textures over the UVs of the mesh. |
| `tile_size` | float | `0` | Size of one texture repeat in meters. Projects the textures from three sides, so the mesh doesn't need UVs. 0 uses the UVs. |
| `model_maps` | bool | `false` | Keeps the textures of the model where none are set here. All other values are taken from here, so leaves still require `alpha_cutout` and `two_sided`. |
| `maps` | [a group](#material3dmaps) | | Textures. |
| `displacement` | [a group](#material3ddisplacement) | | Depth from the height map. |
| `emission` | [a group](#material3demission) | | Emitted light. |
| `coat` | [a group](#material3dcoat) | | Clear coat, for example on car paint. |
| `glass` | [a group](#material3dglass) | | Transparency and refraction. |
| `detail` | [a group](#material3ddetail) | | Fine textures that are visible up close. |
| `layer` | [a group](#material3dlayer) | | A second material on top, for example snow, mud or worn edges. |
| `fabric` | [a group](#material3dfabric) | | Threads and fuzz of cloth. |
| `sheer` | [a group](#material3dsheer) | | Transparency of thin fabric. Applies where the material is a `layer` on another one, for example tights on skin. |
| `skin` | [a group](#material3dskin) | | Subsurface scattering and oil of skin. |
| `brushed` | [a group](#material3dbrushed) | | Stretched highlights of brushed metal. |
| `weather` | [a group](#material3dweather) | | Behavior in rain. |
| `wear` | [a group](#material3dwear) | | Scratches, rust, cracks and other wear. |

### `Material3D.maps`

Textures.

| | Type | Without it | |
| --- | --- | --- | --- |
| `base_color` | asset | `""` | Color texture, multiplied with `base_color`. |
| `normal` | asset | `""` | Normal map. By default, normals are derived from `height`. |
| `roughness` | asset | `""` | Roughness texture, multiplied with `roughness`. |
| `metallic` | asset | `""` | Metallic texture, multiplied with `metallic`. |
| `occlusion` | asset | `""` | Ambient occlusion texture. |
| `height` | asset | `""` | Height map. White is the highest point. |
| `emissive` | asset | `""` | Texture of the emitted light, multiplied with `emission.color`. |
| `orm` | asset | `""` | Occlusion in red, roughness in green, metallic in blue, instead of the three separate textures. |

### `Material3D.displacement`

Depth from the height map.

| | Type | Without it | |
| --- | --- | --- | --- |
| `mode` | auto, bump, parallax | `auto` | `bump` only changes the lighting. `parallax` also shifts the textures. `auto` uses parallax near the camera and `bump` at a distance. |
| `depth` | float | `0` | Distance in meters between the lowest and the highest point of the height map. 0 is off. |

### `Material3D.emission`

Emitted light.

| | Type | Without it | |
| --- | --- | --- | --- |
| `color` | color | `0x000000` | Color of the emitted light. |
| `strength` | float | `1` | Brightness of the emitted light. Within 30 cm of a light, it counts as its lampshade: it looks bright, but only the light illuminates the room. |

### `Material3D.coat`

Clear coat, for example on car paint.

| | Type | Without it | |
| --- | --- | --- | --- |
| `strength` | float | `0` | Strength of the clear coat, from 0 to 1. |
| `roughness` | float | `0` | Roughness of the clear coat. |

### `Material3D.glass`

Transparency and refraction.

| | Type | Without it | |
| --- | --- | --- | --- |
| `opacity` | float | `1` | 0 is transparent, 1 is opaque. |
| `ior` | float | `1.5` | Index of refraction. |

### `Material3D.detail`

Fine textures that are visible up close.

| | Type | Without it | |
| --- | --- | --- | --- |
| `normal` | asset | `""` | Detail normal map. |
| `roughness` | asset | `""` | Detail roughness texture. |
| `tile_size` | float | `0.1` | Size of one texture repeat in meters. |
| `strength` | float | `1` | Strength of both textures, from 0 to 1. |

### `Material3D.layer`

A second material on top, for example snow, mud or worn edges.

| | Type | Without it | |
| --- | --- | --- | --- |
| `material` | asset | `""` | Material file of the layer. Its own `layer`, `detail` and `displacement` aren't used. |
| `from` | above, below, edges, mask | `above` | Where the layer is: `above` on surfaces that face up, `below` from the bottom of the object, `edges` on convex edges, `mask` everywhere or where `mask` is white. |
| `amount` | float | `0.5` | Coverage, from 0 to 1. |
| `sharpness` | float | `0.5` | Sharpness of the transition, from 0 (soft) to 1. |
| `mask` | asset | `""` | Mask texture. The layer is only visible where it is white. |
| `reach` | float | `0` | Height in meters for `below`, or largest edge radius for `edges`. 0 uses 0.5 m and 0.02 m. |

### `Material3D.fabric`

Threads and fuzz of cloth.

| | Type | Without it | |
| --- | --- | --- | --- |
| `weave` | none, plain, twill, satin, knit, rib, net | `none` | Weave pattern. |
| `thread` | float | `0.0005` | Distance between two threads in meters. |
| `uneven` | float | `0` | Lighter and darker stretches of yarn, from 0 to 1. Needs a `weave`. |
| `fuzz` | float | `0` | Amount of fuzz, which is visible at the silhouette, from 0 to 1. |
| `fuzz_tint` | float | `0` | 0 for fuzz in the color of the fabric, 1 for white fuzz. |

### `Material3D.sheer`

Transparency of thin fabric. Applies where the material is a `layer` on another one, for example tights on skin.

| | Type | Without it | |
| --- | --- | --- | --- |
| `denier` | float | `0` | Thread weight, for example 15 for sheer tights, 40 for semi-opaque and 100 for opaque ones. 0 uses `coverage`. |
| `coverage` | float | `1` | Share of the surface that is covered by threads, from 0 to 1. |

### `Material3D.skin`

Subsurface scattering and oil of skin.

| | Type | Without it | |
| --- | --- | --- | --- |
| `depth` | float | `0` | Scattering distance of light in meters, for example 0.002 for a face. 0 is off. |
| `oil` | float | `0` | Strength of the oily highlight, from 0 to 1. |

### `Material3D.brushed`

Stretched highlights of brushed metal.

| | Type | Without it | |
| --- | --- | --- | --- |
| `angle` | angle | `0deg` | Angle between the scratches and the U direction of the UVs. |
| `strength` | float | `0` | Strength of the anisotropy, from 0 to 1. |

### `Material3D.weather`

Behavior in rain.

| | Type | Without it | |
| --- | --- | --- | --- |
| `soaks` | float? | `null` | Water absorption, from 0 for steel to 1 for wool. By default, depends on `surface`. |

### `Material3D.wear`

Scratches, rust, cracks and other wear.

| | Type | Without it | |
| --- | --- | --- | --- |
| `amount` | float | `1` | How worn the material is, from 0 (new) to 1. Doesn't rebuild any texture when a script changes it. |
| `tile_size` | float | `0.5` | Size of one repeat of the wear textures in meters. |
| `effects` | list<WearEffect3D> | `[]` | The effects, bottom first. All of them cost as much as one. |
