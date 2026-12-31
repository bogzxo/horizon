# 3D: terrain, water, roads, buildings and large scenes

## `Terrain3D`

Terrain with up to four materials, each a `TerrainLayer3D` on the same entity. Layers blend by height, so sand and grass fill the joints between stones first. Covers the mesh of the entity, or is a sculpted terrain of its own, see `heights`.

| | Type | Without it | |
| --- | --- | --- | --- |
| `enabled` | bool | `true` | Whether it is active. |
| `slot` | text | `""` | Name of the material slot that shows the terrain. Empty for the first one. |
| `mask` | asset | `""` | Texture with the layer weights: red, green and blue for the layers with these names, black for the base. X is right, Z is down. |
| `size` | vec2 | `(20, 20)` | Size of the mask along x and z of the entity, in meters. Rotates with the entity, but isn't scaled with it. With `heights`, also the size of the terrain. |
| `center` | vec2 | `(0, 0)` | Offset of the mask's center from the entity along x and z, in meters. Allows several pieces to share one mask. |
| `sharpness` | float | `0.7` | Sharpness of the edge between two layers, from 0 (soft) to 1. |
| `vertex_colors` | bool | `false` | Uses vertex colors instead of the mask, for models painted in another program. |
| `heights` | asset | `""` | Folder with the heights of a sculpted terrain, for example `terrain/Island`. The terrain has its own collisions and requires no mesh. It is flat if the folder has no file. |
| `cell` | float | `0.5` | Distance between two heights in meters. Smaller values show more detail and are slower. |
| `base_locked` | bool | `false` | Prevents sculpting the base in Hex. A layer can still be sculpted. |
| `under(place: vec3): GroundUnder?` |  | | The layer at a world position, for example for footstep sounds at `hit.point`. `null` until the mask is loaded. |

## `TerrainEditLayer3D`

`TerrainEditLayer3D` holds height differences for the sculpted `Terrain3D` on the same entity. `TerrainLayer3D` holds a surface material. Up to eight edit layers are summed before rivers, roads and holes are applied.

| | Type | Without it | |
| --- | --- | --- | --- |
| `enabled` | bool | `true` | Whether it is active. |
| `heights` | asset | `""` | Folder with height differences in meters at the terrain's grid spacing. |
| `strength` | float | `1` | How much of the height difference to add, from 0 to 1. Set the strength before publishing a web build, which uses terrain geometry cooked at publish time. |
| `locked` | bool | `false` | Prevents sculpting the layer in Hex. |

## `TerrainLayer3D`

A layer of the `Terrain3D` on the same entity. An entity can have several.

| | Type | Without it | |
| --- | --- | --- | --- |
| `enabled` | bool | `true` | Whether it is active. |
| `paint` | base, red, green, blue | `base` | Where the layer is used: the base where nothing is painted, the others where the mask has their color. If two layers use the same one, the first applies. |
| `surface` | auto, stone, brick, gravel, sand, earth, mud, grass, wood, metal, glass, clay, cloth, ice, snow, flesh, plastic | `auto` | Surface type for footstep sounds and the look in rain. `auto` uses words in its name, for example `gravel`. |
| `base_color` | color | `0xffffff` | Factor for its texture. |
| `roughness` | float | `1` | 0 is smooth, 1 is rough. |
| `normal_strength` | float | `1` | Strength of the normal map. |
| `tile_size` | float | `2` | Size of one texture repeat in meters. |
| `height` | float | `1` | Influence of its height where it meets another layer. 0 is flat. |
| `variation` | float | `1` | Large-scale variation of brightness and hue that hides texture repeats. 0 is off. |
| `slope_min` | angle | `0deg` | Also uses the layer on base ground steeper than this angle, for example `35deg` for rock. `0deg` only uses it where it is painted. |
| `altitude_min` | float | `0` | Also uses the layer on base ground above this height of the world in meters, for example `80` for snow. With `slope_min`, both must apply. `0` for both altitudes turns the rule off. |
| `altitude_max` | float | `0` | Highest ground for the rule of `altitude_min` in meters, for example `2` for a beach. There is no upper limit if it is below `altitude_min`. |
| `scatter` | bool | `true` | Offsets the texture in patches to hide repeats. Turn it off for regular patterns, for example cobbles or planks. |
| `variants` | int | `1` | Number of images in each texture, 1 or 4. With 4, each texture holds 2 x 2 variants of the ground, which are mixed in patches. The top left one covers about half of the ground. Each variant needs a border of 1/64 of its width that continues its opposite edge. Projected from above, so not suitable for steep rock. |
| `base_color_map` | asset | `""` | Color texture. |
| `normal_map` | asset | `""` | Normal map. |
| `orm_map` | asset | `""` | Occlusion in red, roughness in green and metallic in blue. |
| `height_map` | asset | `""` | Height texture, white is highest. Without one, the layer is flat. |

## `TerrainHole3D`

Cuts an opening into every `Terrain3D` above and below it, for example for a cellar or a tunnel entrance. The terrain isn't rendered there and has no collisions. The sculpted terrain itself isn't changed.

| | Type | Without it | |
| --- | --- | --- | --- |
| `enabled` | bool | `true` | Whether it is active. |
| `shape` | rectangle, disc | `rectangle` | Shape of the opening. |
| `size` | vec2 | `(4, 4)` | Size along x and z of the entity, in meters. The edge follows the cells of the terrain, see its `cell`. |

## `Water3D`

A lake, pool or pond with waves created by the wind. The entity is at the center of its surface.

| | Type | Without it | |
| --- | --- | --- | --- |
| `enabled` | bool | `true` | Whether it is active. |
| `size` | vec3 | `(10, 2, 10)` | Width along x, depth, and length along z, in meters. |
| `shape` | box, disc | `box` | Shape from above. `disc` fills the rectangle of `size` with an ellipse. |
| `waves` | float | `1` | Height of the waves. 1 is natural for the wind and the size of the water, 0 is flat. |
| `visibility` | float | `1.25` | Visibility in the water in meters. |
| `color` | color | `(0.063, 0.103, 0.089, 1)` | Color of deep water. |
| `foam` | float | `1` | Amount of foam at the shore and around objects, from 0 to 1. |

## `Path3D`

A path through the scene, for example for a river, a patrol or a moving platform. One per entity.

| | Type | Without it | |
| --- | --- | --- | --- |
| `enabled` | bool | `true` | Whether it is active. |
| `points` | list<vec3> | `[(-10, 0, 0), (10, 0, 0)]` | Control points in local coordinates, from start to end. |
| `widths` | list<float> | `[]` | Width at each of the `points` in meters, for example `[4, 2.5]`. Points without a value use `width`. |
| `width` | float | `4` | Width in meters where `widths` has no value. |
| `closed` | bool | `false` | Connects the last point to the first. Requires three points. |
| `corners` | smooth, sharp | `smooth` | Smooth interpolates a curve. Sharp connects points with straight segments. |
| `length` | float | | Only to read. Path length in meters. 0 if the points don't form a path. |
| `position_at(distance: float): vec3?` |  | | World position at a distance from the start in meters, for example `me.path.position_at(this.moved)`. Limited to the ends, or repeating for a `closed` path. `null` if the points don't form a path. |
| `distance_at(position: vec3): float?` |  | | Distance from the start to the nearest point on the path, in meters. `null` if the points don't form a path. |

## `River3D`

A river or stream along the `Path3D` of the same entity, from its first to its last point. Carries floating objects.

| | Type | Without it | |
| --- | --- | --- | --- |
| `enabled` | bool | `true` | Whether it is active. |
| `depth` | float | `1` | Depth in meters. |
| `speed` | float | `1` | Speed at the center in m/s, where it is as wide as the `width` of its `Path3D`. It flows faster where it is narrower. |
| `turbulence` | float | `1` | Turbulence of the water. 0 is smooth, 1 a normal stream, 3 white water. |
| `rise` | float | `0` | Rise of the water level after minutes of maximum rain, in meters. |
| `visibility` | float | `1.25` | Visibility in the water in meters. |
| `color` | color | `(0.063, 0.103, 0.089, 1)` | Color of deep water. |
| `foam` | float | `1` | Amount of foam in fast water and around objects, from 0 to 1. |
| `carves_terrain` | bool | `true` | Carves a river bed into every `Terrain3D` it flows through. The sculpted terrain itself isn't changed, so the bed moves with the river and disappears without it. |
| `bank_width` | float | `2` | Width of the transition from the river bed to the terrain, in meters. |

## `Road3D`

A road along the `Path3D` of the same entity, as wide as the path. Levels and paints every `Terrain3D` below it. The sculpted and painted terrain itself isn't changed, so the ground follows the path and is as before without it.

| | Type | Without it | |
| --- | --- | --- | --- |
| `enabled` | bool | `true` | Whether it is active. |
| `shoulder` | float | `1.5` | Width of the transition from the road to the terrain on each side, in meters. |
| `terrain_layer` | text | `""` | Name of the `TerrainLayer3D` that the road is painted with, for example `"earth"`. If empty, the road isn't painted. |
| `shapes_terrain` | bool | `true` | Levels the terrain below the road. It stays as it is below lakes and rivers. |
| `follows_terrain` | bool | `true` | Whether the road is at the smoothed height of the terrain. If `false`, it is at the height of the path, for example for an embankment. |
| `slope_limit` | angle | `10deg` | Maximum slope along the road, if it follows the terrain. |
| `surface` | asset | `""` | Material for the generated road surface. Empty leaves terrain grading and paint. |
| `surface_length` | float | `1` | Length of one surface repeat in meters. |
| `junction_surface` | asset | `""` | Material for junctions. Empty uses the road surface material. |
| `corner_radius` | float | `2` | Junction corner radius in meters. |

## `PathMesh3D`

Places models along the `Path3D` of the same entity. Add several path meshes for curbs, walls or posts.

| | Type | Without it | |
| --- | --- | --- | --- |
| `enabled` | bool | `true` | Whether it is active. |
| `model` | asset | `""` | The model of one section or post. Its longer side points along the path. |
| `side` | center, left, right, both | `center` | Position: on the path, or beside it in the direction of its points. |
| `edge_distance` | float | `0.5` | Distance to the edge of the path in meters. No effect with `side: center`. |
| `spacing` | float | `0` | Distance between the models in meters. With 0, sections are joined without gaps. |
| `ground_offset` | float | `0` | Height above the ground in meters. Negative values sink the models into it. |
| `follow_slope` | bool | `true` | Whether the models tilt with the ground. If `false`, they stay upright. |
| `collision` | bool | `true` | Whether objects collide with the models. |
| `fit` | repeat, bend | `repeat` | Repeat places instances. Bend deforms a static model along the path. |
| `start_model` | asset | `""` | Optional model at the start of an open path. |
| `end_model` | asset | `""` | Optional model at the end of an open path. |
| `at_points` | asset | `""` | Optional model at each control point. |

## `Tube3D`

Sweeps cables, ropes or pipes along the `Path3D` of the same entity.

| | Type | Without it | |
| --- | --- | --- | --- |
| `enabled` | bool | `true` | Whether it is active. |
| `radius` | float | `0.05` | Tube radius in meters. |
| `sag` | float | `0` | Sag as a fraction of the distance between supports. |
| `count` | int | `1` | Number of parallel tubes. |
| `spacing` | float | `0.3` | Center-to-center spacing in meters. |
| `height` | float | `0` | Height offset in meters. |
| `follows_terrain` | bool | `false` | Measures the height offset from the terrain at each support. |
| `bend_radius` | float | `0` | Bend radius at sharp corners in meters. |
| `sides` | int | `12` | Number of sides around the tube. |
| `material` | asset | `""` | Tube surface material. |
| `collision` | bool | `true` | Generates a triangle collider. |

## Floor plans and openings

A floor plan uses the `Path3D` of the same entity with `closed: true` and `corners: sharp`. Draw the outline in its local XZ plane. `inner_walls` is a list of `(x1, z1, x2, z2)` wall segments. `height` is the distance between floors and `thickness` is the wall thickness in meters.

Add `Opening3D` to a child of the plan. `wall` counts from zero and follows the outline before the inner walls. `along` is the distance from the start of that wall to the middle of the opening. `size` is width and height, `sill` is the height above the floor, and `floor: 0` means the ground floor. The optional `model` is fitted to the opening as fixed trim. The opening entity is placed in the wall whenever the plan updates. For a moving door, leave `model` empty and attach the door as your own child of the opening. An opening with a missing wall stays in the scene and shows a warning.

`roof` can be `none`, `flat`, `gable` or `hip`. `roof_overhang` sets how far it extends beyond the walls. `roof_thickness` sets the height of its edge, 0.18 m by default. Gable and hip roofs also use `roof_pitch`. An outline that lacks right angles uses a flat roof. A stair block on a child opens the slab above when the stairs reach it.

`outer_material`, `inner_material`, `floor_material` and `roof_material` name material files. The gable walls use the exterior wall material. `roof_trim_material` can give the underside and fascia a different material. On the roof surface, a material's `tile_size` gives the repeat in meters along the eaves and up the slope.

## Edited blocks and kit pieces

`BlockMesh3D.mesh` points to a `.block.json` file of vertices, polygon faces and material slots. Hex writes the file when you edit a shape. `materials` applies material files in slot order. Collision follows the cooked triangles. An edited block or a plan can be used with `Breakable3D`.

`KitPiece3D` goes on the root of a 3D prefab. `size` is the extent of the piece in meters. Its `sides` name connections for +X, -X, +Y, -Y, +Z and -Z. Matching names on facing sides snap together. Put the prefab origin at the base, centred along X and Z.

> Use **Building Kit** in the 3D Create menu to choose a kit prefab. R turns it by a quarter turn. Drag in **Row** or **Area** mode to place several pieces at once. **Replace with Art** keeps a disabled block under its art so **Restore Blocks** can bring it back.

## `FloorPlan3D`

Builds a house from the closed, sharp-cornered Path3D on the same entity.

| | Type | Without it | |
| --- | --- | --- | --- |
| `enabled` | bool | `true` | Whether it is active. |
| `height` | float | `3` | Floor-to-floor height in meters. |
| `thickness` | float | `0.25` | Wall thickness in meters. |
| `floors` | int | `1` | Number of floors. |
| `inner_walls` | list<vec4> | `[]` | Interior walls as pairs of XZ points in local coordinates. |
| `roof` | none, flat, gable, hip | `flat` | Roof shape. Pitched roofs use a flat roof when the outline has non-right angles. |
| `roof_pitch` | angle | `35deg` | Pitch of a gable or hip roof. |
| `roof_overhang` | float | `0.4` | Overhang beyond the walls in meters. |
| `roof_thickness` | float | `0.18` | Vertical depth at the eaves in meters, from 0.01 to 2. |
| `outer_material` | asset | `""` | Exterior wall material. |
| `inner_material` | asset | `""` | Interior wall material. |
| `floor_material` | asset | `""` | Floor material. |
| `roof_material` | asset | `""` | Roof surface material. Its tile size gives the repeat distance along the eaves and up the slope. |
| `roof_trim_material` | asset | `""` | Underside and fascia material. Empty uses the roof material. |
| `collision` | bool | `true` | Generates a triangle collider. |

## `Opening3D`

Cuts a door or window through a wall of the parent floor plan.

| | Type | Without it | |
| --- | --- | --- | --- |
| `enabled` | bool | `true` | Whether it is active. |
| `wall` | int | `0` | Zero-based wall index. Outline walls precede interior walls. |
| `along` | float | `1` | Distance from the wall start to the opening center in meters. |
| `size` | vec2 | `(0.9, 2.1)` | Width and height of the opening in meters. |
| `sill` | float | `0` | Height of the lower edge above the floor in meters. |
| `floor` | int | `0` | Zero-based floor index. |
| `model` | asset | `""` | Optional model placed in the opening. |

## `BlockMesh3D`

Draws an edited block from polygon faces stored in a shape file.

| | Type | Without it | |
| --- | --- | --- | --- |
| `enabled` | bool | `true` | Whether it is active. |
| `mesh` | asset | `""` | Project-relative .block.json file containing polygon vertices, faces and material slots. |
| `materials` | list<text> | `[]` | Material files in slot order. |
| `collision` | bool | `true` | Generates a triangle collider. |

## `KitPiece3D`

Names the connections on a prefab so Hex can snap kit pieces together.

| | Type | Without it | |
| --- | --- | --- | --- |
| `enabled` | bool | `true` | Whether it is active. |
| `size` | vec3 | `(2, 3, 0.25)` | Dimensions along local X, Y and Z in meters. |
| `sides` | list<text> | `[]` | Connection names for +X, -X, +Y, -Y, +Z and -Z. |

## `Streaming3D`

How much of a scene larger than 1 km is loaded around the camera. The scene is loaded in cells even without it. One per scene is enough.

| | Type | Without it | |
| --- | --- | --- | --- |
| `enabled` | bool | `true` | Whether it is active. |
| `distance` | float | `0` | Distance from the camera within which cells are loaded, in meters. Simplified meshes are displayed behind it. `0` uses the distance of the quality preset. |

## `Area3D`

A part of the scene in its own scene file, which can also be opened alone. The entities of the file are children of this entity. Only an entity at the root of the scene can have an area.

| | Type | Without it | |
| --- | --- | --- | --- |
| `enabled` | bool | `true` | Whether it is active. |
| `scene` | asset | `""` | The 3D scene file. Its `Camera3D`, `DirectionalLight3D`, `Environment3D` and `Streaming3D` at the root are used only when it is opened alone. |
