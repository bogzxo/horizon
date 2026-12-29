# 3D: terrain, water, plants and particles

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
| `under(place: vec3): GroundUnder?` |  | | The layer at a world position, for example for footstep sounds at `hit.point`. `null` until the mask is loaded. |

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
| `scatter` | bool | `true` | Offsets the texture in patches to hide repeats. Turn it off for regular patterns, for example cobbles or planks. |
| `variants` | int | `1` | Number of images in each texture, 1 or 4. With 4, each texture holds 2 x 2 variants of the ground, which are mixed in patches. The top left one covers about half of the ground. Each variant needs a border of 1/64 of its width that continues its opposite edge. Projected from above, so not suitable for steep rock. |
| `base_color_map` | asset | `""` | Color texture. |
| `normal_map` | asset | `""` | Normal map. |
| `orm_map` | asset | `""` | Occlusion in red, roughness in green and metallic in blue. |
| `height_map` | asset | `""` | Height texture, white is highest. Without one, the layer is flat. |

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

A curve through the scene, for example for a river, a patrol or a moving platform. Only one per entity.

| | Type | Without it | |
| --- | --- | --- | --- |
| `enabled` | bool | `true` | Whether it is active. |
| `points` | list<vec3> | `[(-10, 0, 0), (10, 0, 0)]` | The points of the path relative to the entity, from start to end, connected by a smooth curve. |
| `widths` | list<float> | `[]` | Width at each of the `points` in meters, for example `[4, 2.5]`. Points without a value use `width`. |
| `width` | float | `4` | Width in meters where `widths` has no value. |
| `closed` | bool | `false` | Connects the last point to the first. Requires three points. |
| `length` | float | | Only to read. Length of the curve in meters. 0 if the points don't form a curve. |
| `position_at(distance: float): vec3?` |  | | World position at a distance from the start in meters, for example `me.path.position_at(this.moved)`. Limited to the ends, or repeating for a `closed` path. `null` if the points don't form a curve. |
| `distance_at(position: vec3): float?` |  | | Distance from the start to the point of the curve nearest to a world position, in meters. `null` if the points don't form a curve. |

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

## `PlantField3D`

Grass inside its box, plus the plants of every `PlantKind3D` on the same entity. Grows on static colliders.

| | Type | Without it | |
| --- | --- | --- | --- |
| `enabled` | bool | `true` | Whether it is active. |
| `size` | vec3 | `(20, 10, 20)` | Size of the box around the entity. The ground is searched from top to bottom. |
| `spacing` | float | `0.5` | Distance between two ground samples in meters. |
| `slope_limit` | angle | `40deg` | Maximum slope for growth. |
| `layer` | layers | `all` | Collision layers of the ground. |
| `grows_on` | any, base, red, green, blue | `any` | The `Terrain3D` layer it grows on, thinner at the border to another one. `any` includes ground without layers. |
| `density` | float | `1` | Density where nothing is painted, from 0 to 1. |
| `blades` | float | `600` | Blades per square meter at full density. `0` for a field with only `PlantKind3D` plants. |
| `leaf_share` | float | `0.375` | Fraction of broad leaves near the ground, from 0 to 1, for example clover. They cover the ground. |
| `blade_height` | float | `0.35` | Average height in meters. Individual blades have 0.5 to 1.5 times this height. |
| `blade_width` | float | `0.010` | Width of a blade in meters. |
| `full_density_distance` | float | `8` | Distance up to which all blades are drawn, in meters. |
| `draw_distance` | float | `80` | Distance of the last blades in meters. |
| `root_color` | color | `0x30421f` | Color of a blade at the ground. By default, the color of a `Terrain3D` or textured ground. |
| `tip_color` | color | `0x597335` | Color of a blade at the tip. By default, `ground_color` mixes in the color of a `Terrain3D` or texture. |
| `ground_color` | float | `0.7` | How far the ground color reaches up the blade, from 0 to 1. If changed, plain-colored ground is used too. |
| `patch_size` | float | `0` | Distance between patches of the meadow in meters, for example `12`. Grass is tall and green in patches, shorter and drier between them. `0` for uniform grass. |
| `patch_height` | float | `0.5` | How much shorter the grass is between patches, from 0 to 1. |
| `patch_color` | float | `0.5` | Color variation between patches, from 0 to 1. |
| `painted` | text | `""` | The painted density. Edit it by painting in Hex. |

## `PlantKind3D`

Plants or stones that grow in the `PlantField3D` of the same entity, for example ferns, flowers or bushes. An entity can have several, each with its own model. They have no collisions.

| | Type | Without it | |
| --- | --- | --- | --- |
| `enabled` | bool | `true` | Whether it is active. |
| `asset` | asset | `""` | The model file. |
| `density` | float | `1` | Density where nothing is painted, from 0 to 1. |
| `spacing` | float | `0.6` | Distance between two possible positions in meters. |
| `weight` | float | `0.5` | Fraction of positions that are used at full density, from 0 to 1. |
| `scale` | float | `1` | Scale of the model. |
| `scale_spread` | float | `0.25` | Random variation of the scale, from 0 to 1. |
| `slope_limit` | angle | `40deg` | Maximum slope of the ground. |
| `slope_min` | angle | `0deg` | Minimum slope of the ground, for example for stones and dry grass on hillsides. |
| `random_tilt` | angle | `8deg` | Maximum random tilt. |
| `ground_offset` | float | `0` | Height above the ground in meters. Negative values sink it in, for example `-0.2` for a stone. |
| `patch_size` | float | `0` | Distance between groups in meters, for example `8` for flowers. `0` distributes them evenly. Each kind has its own groups. |
| `patch_cover` | float | `0.4` | Fraction of the ground covered by groups, from 0 to 1. `weight` applies inside of them. |
| `draw_distance` | float | `60` | Maximum distance from the camera in meters. Some disappear earlier to avoid a visible line. |
| `wind` | none, grass, bush, tree | `none` | Movement in the `wind` of the `Environment3D`, as for a `Mesh3D`. |
| `cast_shadows` | bool | `true` | Whether it casts shadows. |
| `scales_with_quality` | bool | `true` | Whether lower quality settings show fewer of them. Turn it off for bushes that hide players, so they are visible at every quality, distance and `foliage_amount`. |
| `painted` | text | `""` | The painted density. Edit it by painting in Hex. |

## `ParticleEmitter3D`

Emits particles, for example smoke, sparks, dust or rain.

| | Type | Without it | |
| --- | --- | --- | --- |
| `enabled` | bool | `true` | Whether it is active. |
| `emitting` | bool | `true` | Whether it emits particles at its rate. Doesn't affect `burst`. |
| `rate` | float | `20` | Particles per second. |
| `burst_at_start` | int | `0` | Number of particles emitted when the entity appears. |
| `duration` | float | `0` | Duration of emission in seconds. `0` is unlimited. |
| `lifetime` | float | `2` | Lifetime of a particle in seconds. |
| `lifetime_spread` | float | `0.2` | Random variation of the lifetime, from 0 to 1. |
| `prewarm` | bool | `false` | Starts with all particles already in the air. |
| `shape` | point, box, ball, disc | `point` | Where particles are emitted: at the entity or in a shape around it. `disc` is horizontal. |
| `size` | vec3 | `(1, 1, 1)` | Size of the shape in meters. |
| `direction` | vec3 | `(0, 1, 0)` | Direction of movement relative to the entity. |
| `spread` | angle | `30deg` | Spread around `direction`. `360deg` is all directions. |
| `speed` | float | `1` | Speed in m/s. |
| `speed_spread` | float | `0.3` | Random variation of the speed, from 0 to 1. |
| `gravity` | vec3 | `(0, 0, 0)` | Gravity in m/s². `(0, -9.81, 0)` is natural, a small positive y suits warm smoke. |
| `drag` | float | `0` | Air resistance. `1` reduces the speed by about two thirds per second. |
| `wind` | float | `0` | Influence of the `wind` of the `Environment3D`, from 0 to 1. Requires `drag`. |
| `turbulence` | float | `0` | Speed of turbulence in m/s. Requires `drag`. |
| `turbulence_size` | float | `1` | Size of the turbulence in meters. |
| `sprite` | dot, smoke, spark, drop | `dot` | Shape of a particle without an image. |
| `asset` | asset | `""` | The particle image. |
| `start_size` | float | `0.1` | Size at the start of the lifetime in meters. |
| `end_size` | float | `0.1` | Size at the end of the lifetime in meters. |
| `size_spread` | float | `0.2` | Random variation of the size, from 0 to 1. |
| `stretch` | float | `0` | Stretches particles by their speed, as seconds of movement. Smoke then looks like flames. |
| `max_spin_speed` | angle | `0deg` | Maximum rotation speed, in both directions. |
| `start_color` | color | `0xffffff` | Color at the start of their lifetime. |
| `end_color` | color | `0xffffff` | Color at the end of their lifetime. |
| `start_emissive_strength` | float | `0` | Emitted light at the start of the lifetime. Flames visible in daylight require several thousand. |
| `end_emissive_strength` | float | `0` | Emitted light at the end of their lifetime. |
| `fade_in` | float | `0.05` | Fraction of the lifetime for fading in, from 0 to 1. |
| `fade_out` | float | `0.3` | Fraction of the lifetime for fading out, from 0 to 1. |
| `lit` | float | `1` | How much surrounding light affects them, from 0 to 1. Use `0` for fire and sparks. |
| `blend_mode` | alpha, additive | `alpha` | Blend mode. Use `additive` for fire and sparks. |
| `softness` | float | `0.2` | Distance to a surface in meters at which they fade, to avoid hard edges. |
| `collision` | passes, ends, bounces, stays, splashes | `passes` | What happens when a particle reaches the ground. Only static colliders count, seen from above. With `space: local`, particles fall through. |
| `bounce` | float | `0.4` | Bounce height with `collision: bounces`, from 0 to 1. |
| `layer` | layers | `all` | Collision layers of the ground. |
| `space` | world, local | `world` | `world` keeps particles in place when the entity moves, `local` moves them with it. |
| `follows_camera` | bool | `false` | Moves the shape with the camera, for rain and dust that are everywhere. The position of the entity is then relative to the camera. |
| `max_particles` | int | `1024` | Maximum number of particles. |
| `seed` | int | `1` | Random seed. The same number creates the same particles. |
| `burst(count: int)` |  | | Emits a number of particles at once, independent of `rate` and `emitting`. |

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

## `Landscape3D`

A generated landscape around the origin with hills, rivers, forest and meadows, loaded in cells around the camera. Its plants and ground come from a `biome` prefab. One per scene.

| | Type | Without it | |
| --- | --- | --- | --- |
| `enabled` | bool | `true` | Whether it is active. |
| `biome` | asset | `""` | The prefab with the plants and the ground: an entity with a `TreeStand3D` for each group of trees, one with a `GroundCover3D` for each plant on the ground, and one with a `Terrain3D` and its layers. |
| `seed` | int | `1` | Random seed. The same number creates the same landscape. |
| `size` | float | `4096` | Length of a side in meters. Rounded to a multiple of 256. |
| `tree_density` | float | `480` | Trees per hectare, averaged over the landscape including water and meadows. |
| `bush_density` | float | `48` | Bushes per hectare, averaged over the landscape including water and meadows. |
| `edits` | asset | `""` | Folder with the changes made by hand in Hex: painted ground, and removed or added plants. |

## `TreeStand3D`

A group of trees in the biome of a `Landscape3D`, repeated all over the landscape. Every entity below it with a `Mesh3D` is a tree.

| | Type | Without it | |
| --- | --- | --- | --- |
| `enabled` | bool | `true` | Whether it is active. |
| `habitat` | mixed, bank, edge, snag | `mixed` | Where it grows: in the forest, on banks, at the edge of meadows, or rarely in the forest for a stand with dead trees. A biome needs a `mixed` one. |

## `GroundCover3D`

A plant or stone on the ground of a `Landscape3D`, with the model of the `Mesh3D` on the same entity. Belongs in the biome.

| | Type | Without it | |
| --- | --- | --- | --- |
| `enabled` | bool | `true` | Whether it is active. |
| `kind` | grass, flower, fern, small_fern, scrub, bush, sapling, roots, debris, branch, deadwood, rock, gravel, reed, cattail, sedge | `grass` | What it is, which decides where and how densely it is placed. A biome can have several of `flower`, `bush`, `debris` and `rock`, and one of each other kind. |
| `moisture` | float | `0.5` | Preferred moisture of the ground for a `bush`, from 0 to 1. The other kinds ignore it. |
