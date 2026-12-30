# 3D: plants, scattered models, landscapes and particles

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

## `Scatter3D`

Places many models or prefabs at random, for example rocks along a river. Hex and agents place them as ordinary entities below this one, so the game has nothing to do.

| | Type | Without it | |
| --- | --- | --- | --- |
| `enabled` | bool | `true` | Whether it is active. |
| `models` | list<text> | `[]` | Model files and prefabs, for example `["assets/models/rock.glb"]`. |
| `weights` | list<float> | `[]` | How often each of the `models` is used compared to the others, for example `[1, 4]`. Models without a value use 1. |
| `shape` | area, along, around | `area` | Where they are placed: in `area`, along the `Path3D` of `target`, or around `target`. If `target` is a lake, distances start at its shore. |
| `target` | text | `""` | Path of the entity for `along` and `around`, for example `"Valley/Brook"`. If empty, `around` uses this entity. |
| `area` | list<vec3> | `[]` | Discs as `(x, z, radius)` relative to the entity. A negative radius removes the area below. Edit it by painting in Hex. |
| `side` | both, left, right | `both` | Sides of the path, in the direction of its points. |
| `from_edge` | bool | `true` | Whether distances start at the edge of the path or `target` instead of its center. |
| `min_distance` | float | `0.3` | Minimum distance in meters. Negative values allow positions inside of a river, lake or road. |
| `max_distance` | float | `5` | Maximum distance in meters. |
| `count` | int | `20` | Number of objects. Those without a free position are left out. |
| `spacing` | float | `0.2` | Minimum free distance between objects, and to everything that already exists, in meters. |
| `clumping` | float | `0.5` | Fraction of objects placed in clusters, from 0 to 1. |
| `scale` | float | `1` | Scale of the models. |
| `scale_spread` | float | `0.3` | Random variation of the scale, from 0 to 1. |
| `random_rotation` | angle | `360deg` | Range of the random rotation around the vertical axis. |
| `random_tilt` | angle | `5deg` | Maximum random tilt. |
| `follow_slope` | float | `1` | How far objects lean with the ground, from 0 to 1. `0` for trees and posts. |
| `slope_limit` | angle | `40deg` | Maximum slope of the ground. |
| `ground_offset` | float | `0` | Height above the ground in meters. Negative values sink objects in. |
| `max_water_depth` | float | `0` | Maximum depth of water to place objects in, in meters. |
| `avoid` | list<text> | `[]` | Paths of entities to keep clear, for example a road or a spawn point. Existing models and blocks are always avoided. |
| `collision` | auto, none, all | `auto` | Which models get a `Collider3D`. `auto` adds one above a height of 0.5 m. Prefabs keep their own. |
| `seed` | int | `1` | Seed for the random positions. |
| `placed` | text | `""` | Checksums of the placed objects, to keep the ones you have changed. Written by Hex. |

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

## `Growth3D`

Moss, lichen or ivy on the `Mesh3D` of the same entity, on walls and undersides too. An entity can have several, one for each kind of growth. The model file isn't changed.

| | Type | Without it | |
| --- | --- | --- | --- |
| `enabled` | bool | `true` | Whether it is active. |
| `material` | asset | `""` | Material file of the cover, for example `materials/moss.material.hor`. |
| `plants` | list<text> | `[]` | Model files of plants that stand on the surface where the cover is dense, for example `["assets/models/tuft.glb"]`. They have no collisions. |
| `weights` | list<float> | `[]` | How often each of the `plants` is used compared to the others, for example `[1, 4]`. Plants without a value use 1. |
| `plant_density` | float | `0.5` | Fraction of positions with a plant where the cover is complete, from 0 to 1. |
| `plant_scale` | float | `1` | Scale of the plants. |
| `amount` | float | `0` | Fraction of the surface that is covered, from 0 to 1. With 0, only painted places are covered. |
| `max_height` | float | `2` | Maximum height above the lowest point of the model in meters. The upper edge is uneven. `0` for no limit. |
| `joints` | float | `0.6` | Preference for joints and other low places of the material below, from 0 to 1. |
| `top_faces` | float | `0.5` | Growth on surfaces that face up, at every height, from 0 to 1. |
| `damp_side` | float | `0.5` | How much less grows on the south side, from 0 to 1. |
| `patch_size` | float | `0.8` | Distance between patches in meters. `0` for a uniform cover. |
| `climbs` | bool | `false` | Whether the plants grow upward along the surface from `roots`, for example ivy. |
| `roots` | list<vec3> | `[]` | Positions where climbing plants start, relative to the model. If empty, they start at its lowest point. |
| `length` | float | `4` | Maximum length of climbing plants in meters. |
| `draw_distance` | float | `40` | Maximum distance of the plants from the camera in meters. The cover is always drawn. |
| `seed` | int | `1` | Seed for the patches and plants. |
| `painted` | text | `""` | File with the painted growth and the name of this kind in it, for example `growth/Yard_House.growth#moss`. Edit it by painting in Hex. |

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
