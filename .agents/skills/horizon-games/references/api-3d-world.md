# 3D: terrain, water, plants and particles

## `Terrain3D`

Ground of up to four materials, each a `TerrainLayer3D` of the same entity. Where two meet the higher one wins, so that sand and grass fill the joints between stones first. It lies over the mesh beside it, or it is terrain of its own that is sculpted, see `heights`.

| | Type | Without it | |
| --- | --- | --- | --- |
| `enabled` | bool | `true` | Whether it takes part in the game. |
| `slot` | text | `""` | Name of the slot of the model that gets the ground. Empty for the first one. |
| `mask` | asset | `""` | Texture that says where each layer lies: red, green and blue for the layers of these names, and black for the base. To the right is along x, and down is along z. |
| `size` | vec2 | `(20, 20)` | Metres that the mask covers along x and z of the entity. It turns with the entity, but doesn't grow with its scale. With `heights` it is also how large the terrain is. |
| `center` | vec2 | `(0, 0)` | Where the middle of the mask is, in metres from the entity along its x and z. So several pieces can share one mask. |
| `sharpness` | float | `0.7` | How hard the edge between two layers is, from 0 for soft to 1. |
| `vertex_colors` | bool | `false` | Takes the colors of the vertices in place of the mask, for a model that was painted in another program. |
| `heights` | asset | `""` | Folder with the heights of terrain that is sculpted, such as `terrain/Island`. Then it is a surface of its own that things collide with, and needs no mesh beside it. Without a file in there it is flat. |
| `cell` | float | `0.5` | Metres from one height to the next. Smaller ones show more and cost more. |
| `under(place: vec3): GroundUnder?` |  | | Which layer lies at a place in the world, as for the sound of a step at `hit.point`. `null` until the mask is read. |

## `TerrainLayer3D`

One layer of the `Terrain3D` beside it. There can be several on an entity.

| | Type | Without it | |
| --- | --- | --- | --- |
| `enabled` | bool | `true` | Whether it takes part in the game. |
| `paint` | base, red, green, blue | `base` | Where it lies: the base wherever nothing is painted, the others where the mask has their color. Of two layers with the same one the first counts. |
| `surface` | auto, stone, brick, gravel, sand, earth, mud, grass, wood, metal, glass, clay, cloth, ice, snow, flesh, plastic | `auto` | What it is: how a step on it sounds, and how it looks in the rain. `auto` goes by a word in its name, such as `gravel`. |
| `base_color` | color | `0xffffff` | Multiplied with its map. |
| `roughness` | float | `1` | 0 mirrors, 1 is dull. |
| `normal_strength` | float | `1` | How deep the bumps of the normal map look. |
| `tile_size` | float | `2` | That one repeat of the textures covers. |
| `height` | float | `1` | How much its height counts where it meets another layer. At 0 it is flat. |
| `variation` | float | `1` | How much its brightness and hue change over many metres, so that nobody sees the textures repeat. 0 for not at all. |
| `slope_min` | angle | `0deg` | It also lies on ground of the base that is steeper than this, such as `35deg` for rock, without anybody painting it there. `0deg` for only where it is painted. |
| `scatter` | bool | `true` | Moves the textures about in patches, so that nobody sees them repeat. Off for what lies in rows, such as cobbles or planks. |
| `base_color_map` | asset | `""` | Its color. |
| `normal_map` | asset | `""` | Its bumps. |
| `orm_map` | asset | `""` | Occlusion in red, roughness in green and metallic in blue. |
| `height_map` | asset | `""` | How high each spot is, white for the highest. Without one the layer is flat. |

## `Water3D`

A lake, a pool or a pond with the waves the wind makes. The entity stands in the middle of its surface.

| | Type | Without it | |
| --- | --- | --- | --- |
| `enabled` | bool | `true` | Whether it takes part in the game. |
| `size` | vec3 | `(10, 2, 10)` | Metres along x, down to its bottom, and along z. |
| `shape` | box, disc | `box` | Seen from above. A `disc` fills the rectangle of `size`, so it is an oval where the sides differ. |
| `waves` | float | `1` | How high the waves are. 1 is as the wind makes them on a water of this size, 0 is flat. |
| `visibility` | float | `5` | Metres that one can see into it. |
| `color` | color | `(0.19, 0.44, 0.41, 1)` | The color of deep water. |
| `foam` | float | `1` | How much foam there is at the shore and around what lies in it, from 0 to 1. |

## `Path3D`

A curve through a scene, for a river, a patrol or a platform that moves. An entity has only one.

| | Type | Without it | |
| --- | --- | --- | --- |
| `enabled` | bool | `true` | Whether it takes part in the game. |
| `points` | list<vec3> | `[(-10, 0, 0), (10, 0, 0)]` | The places it goes through, seen from the entity, from its start to its end. A smooth curve connects them. |
| `widths` | list<float> | `[]` | Metres from side to side at each of the `points`, as in `[4, 2.5]`. `width` counts where nothing stands. |
| `width` | float | `4` | Metres from side to side where `widths` says nothing. |
| `closed` | bool | `false` | Whether it goes on from its last point to its first one. It needs three points then. |
| `length` | float | | Only to read. Metres from its start to its end along the curve, in the world. 0 if its points don't make a curve. |
| `position_at(distance: float): vec3?` |  | | The place in the world that is this many metres from the start, as in `me.path.position_at(this.moved)`. It stops at the ends, and a `closed` one goes round and round. `null` if its points don't make a curve. |
| `distance_at(position: vec3): float?` |  | | How many metres from the start the point of the curve is that is nearest to this place in the world. `null` if its points don't make a curve. |

## `River3D`

A river or a brook. It flows along the `Path3D` beside it, from its first point to its last one, and takes along what floats in it.

| | Type | Without it | |
| --- | --- | --- | --- |
| `enabled` | bool | `true` | Whether it takes part in the game. |
| `depth` | float | `1` | Metres down to its ground. |
| `speed` | float | `1` | Metres a second in the middle, where it is as wide as the `width` of its `Path3D`. Where it is narrower it flows faster. |
| `turbulence` | float | `1` | How wild its water is. 1 is a usual brook, 0 a smooth sheet without ripples, and 3 white water that breaks where it hardly goes down. |
| `rise` | float | `0` | Metres by which it is higher after minutes of the strongest rain. |
| `visibility` | float | `3` | Metres that one can see into it. |
| `color` | color | `(0.19, 0.44, 0.41, 1)` | The color of deep water. |
| `foam` | float | `1` | How much foam there is where it is fast and around what lies in it, from 0 to 1. |
| `carves_terrain` | bool | `true` | Whether it digs its bed into every `Terrain3D` it flows through. What you have sculpted stays as it is, so the bed goes along when the river moves, and is gone without it. |
| `bank_width` | float | `2` | Metres beside the water over which the ground goes from the edge of the bed to where it was. |

## `PlantField3D`

Grass on the ground inside its box, and what every `PlantKind3D` beside it adds. It grows on colliders that stand still.

| | Type | Without it | |
| --- | --- | --- | --- |
| `enabled` | bool | `true` | Whether it takes part in the game. |
| `size` | vec3 | `(20, 10, 20)` | Size of the box around the entity. The ground is looked for from its top to its bottom. |
| `spacing` | float | `0.5` | Metres between the places where the ground is looked for. |
| `slope_limit` | angle | `40deg` | Nothing grows on ground that is steeper. |
| `layer` | layers | `all` | The layers of the colliders it grows on. |
| `grows_on` | any, base, red, green, blue | `any` | The layer of a `Terrain3D` it grows on, thinner where another one begins. With `any` it grows on all ground, also on what has no layers. |
| `density` | float | `1` | How much there is where nothing was painted, from 0 to 1. |
| `blades` | float | `600` | Blades on a square metre where it is densest. `0` for a field with nothing but a `PlantKind3D`. |
| `leaf_share` | float | `0.375` | How many of the blades are broad leaves close to the ground, from 0 to 1: clover, plantain and old blades. They hide the floor. |
| `blade_height` | float | `0.35` | Metres. Each blade is half to one and a half times as tall. |
| `blade_width` | float | `0.010` | Width of a blade in metres. |
| `full_density_distance` | float | `8` | Metres up to which every blade is there. |
| `draw_distance` | float | `80` | Metres to the last blade. |
| `root_color` | color | `0x30421f` | The color of a blade at the ground. Without it a blade has the color of the ground there if that is a `Terrain3D` or has a texture. |
| `tip_color` | color | `0x597335` | The color of a blade at its tip. Without it `ground_color` mixes that of a `Terrain3D` or of a texture into it. |
| `ground_color` | float | `0.7` | How much of the ground's color goes up to the tips, from 0 to 1. Once it is another number, blocks and plain colors give theirs too. |
| `patch_size` | float | `0` | Metres from one patch of the meadow to the next, such as `12`. In them the grass is tall and green, and between them shorter and drier. `0` for the same grass everywhere. |
| `patch_height` | float | `0.5` | How much shorter the grass between the patches is, from 0 to 1. |
| `patch_color` | float | `0.5` | How much the color changes from one patch to the next, from 0 to 1. |
| `painted` | text | `""` | Where it was painted in Hex. Paint it there instead of writing it. |

## `PlantKind3D`

Ferns, flowers, bushes or stones that grow in the `PlantField3D` beside it. An entity can have several, each with a model of its own. Nothing collides with them.

| | Type | Without it | |
| --- | --- | --- | --- |
| `enabled` | bool | `true` | Whether it takes part in the game. |
| `asset` | asset | `""` | The file of the model. |
| `density` | float | `1` | How much there is where nothing was painted, from 0 to 1. |
| `spacing` | float | `0.6` | Metres from one place where one can stand to the next. |
| `weight` | float | `0.5` | How many of these places have one where the density is full, from 0 to 1. |
| `scale` | float | `1` | A multiple of the size of the model. |
| `scale_spread` | float | `0.25` | How much smaller or larger than that some are, from 0 to 1. |
| `slope_limit` | angle | `40deg` | None grow on ground that is steeper. |
| `slope_min` | angle | `0deg` | None grow on ground that is flatter. For stones and dry grass on a slope. |
| `random_tilt` | angle | `8deg` | How far they lean at most, each to a side of its own. |
| `ground_offset` | float | `0` | Metres that they stand above the ground. Below 0 they are in it, such as `-0.2` for a stone. |
| `patch_size` | float | `0` | Metres from one group of them to the next, such as `8` for flowers. `0` spreads them evenly. Each kind has its groups in other places. |
| `patch_cover` | float | `0.4` | How much of the ground lies in these groups, from 0 to 1. `weight` counts inside of them. |
| `draw_distance` | float | `60` | Metres from the camera after which none are left. Some end before that, so there is no line. |
| `wind` | none, grass, bush, tree | `none` | How they move in the `wind` of the `Environment3D`, as on a `Mesh3D`. |
| `cast_shadows` | bool | `true` | Whether it casts shadows. |
| `scales_with_quality` | bool | `true` | Whether a lower quality leaves some of them out. Turn it off for bushes that hide a player: they stand at every quality, distance and `foliage_amount` then. |
| `painted` | text | `""` | Where it was painted in Hex. Paint it there instead of writing it. |

## `ParticleEmitter3D`

Smoke, sparks, dust, rain: many small things that are born here and fade.

| | Type | Without it | |
| --- | --- | --- | --- |
| `enabled` | bool | `true` | Whether it takes part in the game. |
| `emitting` | bool | `true` | Whether it makes particles by its rate. `burst` does not depend on it. |
| `rate` | float | `20` | How many are born in a second. |
| `burst_at_start` | int | `0` | How many it makes at once when its entity appears. |
| `duration` | float | `0` | Seconds for which it makes particles by its rate. With `0` it goes on for ever. |
| `lifetime` | float | `2` | How many seconds each lives. |
| `lifetime_spread` | float | `0.2` | How much shorter or longer some of them live, from 0 to 1. |
| `prewarm` | bool | `false` | Whether it begins as if it had been there for long, with all its particles in the air. |
| `shape` | point, box, ball, disc | `point` | Where they are born: at the place of the entity, or anywhere in a shape around it. A `disc` lies flat. |
| `size` | vec3 | `(1, 1, 1)` | Metres of the shape from side to side. |
| `direction` | vec3 | `(0, 1, 0)` | Where they fly, as seen from the entity. |
| `spread` | angle | `30deg` | How wide they spread around `direction`. `360deg` is all around. |
| `speed` | float | `1` | Metres a second. |
| `speed_spread` | float | `0.3` | How much slower or faster some of them are, from 0 to 1. |
| `gravity` | vec3 | `(0, 0, 0)` | What pulls them, in metres a second in every second. `(0, -9.81, 0)` is what things fall with, and warm smoke rises by a little. |
| `drag` | float | `0` | How fast the air slows them down. `1` takes about two thirds of their speed in a second. |
| `wind` | float | `0` | How much of the `wind` of the `Environment3D` they feel, from 0 to 1. It needs some `drag`. |
| `turbulence` | float | `0` | Metres a second in which the air turns around them. It needs some `drag`. |
| `turbulence_size` | float | `1` | Metres from one turn of the air to the next. |
| `sprite` | dot, smoke, spark, drop | `dot` | How each looks as long as it has no image. |
| `asset` | asset | `""` | An image for each. |
| `start_size` | float | `0.1` | Metres from side to side when they are born. |
| `end_size` | float | `0.1` | Metres from side to side when they fade. |
| `size_spread` | float | `0.2` | How much smaller or larger some of them are, from 0 to 1. |
| `stretch` | float | `0` | Draws them longer the faster they are, by this many seconds of their way. Smoke becomes tongues then, as of a fire. |
| `max_spin_speed` | angle | `0deg` | How far they turn in a second at most, one way or the other. |
| `start_color` | color | `0xffffff` | When they are born. |
| `end_color` | color | `0xffffff` | When they fade. |
| `start_emissive_strength` | float | `0` | How much light they give off when they are born. Flames that show by day need some thousand. |
| `end_emissive_strength` | float | `0` | How much light they give off when they fade. |
| `fade_in` | float | `0.05` | The part of their life in which they come out of nothing, from 0 to 1. |
| `fade_out` | float | `0.3` | The part of their life in which they fade, from 0 to 1. |
| `lit` | float | `1` | How much of the light around them falls on them, from 0 to 1. Fire and sparks take `0`. |
| `blend_mode` | alpha, additive | `alpha` | How they are put over what is behind them. `additive` is good for fire and sparks. |
| `softness` | float | `0.2` | Metres in front of a surface in which they get thinner, so that no edge shows where they touch it. |
| `collision` | passes, ends, bounces, stays, splashes | `passes` | What becomes of one that comes down on the ground. Only colliders that stand still count, seen from above. With `space: local` they fall through. |
| `bounce` | float | `0.4` | How high they hop with `collision: bounces`, from 0 to 1. |
| `layer` | layers | `all` | The layers of the colliders they land on. |
| `space` | world, local | `world` | In `world` they stay behind when the entity moves, in `local` they come along. |
| `follows_camera` | bool | `false` | Takes the shape along with the camera, for rain and dust that are everywhere. The place of the entity is counted from the camera then. |
| `max_particles` | int | `1024` | How many there can be at once. |
| `seed` | int | `1` | The same number gives the same particles. |
| `burst(count: int)` |  | | Makes so many particles at once, whatever the `rate` is and also while `emitting` is off. |
