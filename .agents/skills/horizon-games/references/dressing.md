# Dressing a scene

How to place rocks, plants, props and light so that a place looks built by nature or by people, and not by a random generator. In Hex use `scene_read`, `scene_measure`, `scene_edit`, `terrain`, `assets` and `screenshot`.

## Order of work

1. **Read the place.** `scene_read` for what is there and what it is called, `scene_measure` for sizes and heights, one `screenshot` from the height of the player and one from above. Never move or replace what the person has built.
2. **Ground first.** Sculpt, flatten and paint before placing anything. Objects follow the ground, not the other way around.
3. **Large before small.** Place two or three large landmarks by hand, then medium groups around them, then small objects at their feet.
4. **Light and weather last**, once the shapes are right.
5. **Look again** from the same two places and correct. Two rounds are normal.

## Many objects: `do: scatter`

Use `scatter` in `scene_edit` for everything that appears more than a few times. It puts objects on the ground, leans them with it, and keeps clear of water, roads named in `avoid`, and everything that already stands there.

```json
{"steps": [
  {"do": "scatter", "name": "Brook Boulders", "fields": {"models": ["boulder"], "target": "Brook", "count": 7,
    "min_distance": -0.4, "max_distance": 2.5, "max_water_depth": 0.4, "scale": 1.3, "scale_spread": 0.4, "ground_offset": -0.25, "spacing": 3, "avoid": ["Road"]}},
  {"do": "scatter", "name": "Brook Stones", "fields": {"models": {"rock_a": 3, "rock_b": 2, "pebbles": 5}, "target": "Brook", "count": 60,
    "min_distance": 0, "max_distance": 3, "scale": 0.5, "scale_spread": 0.5, "clumping": 0.8, "ground_offset": -0.05, "avoid": ["Road"]}}
]}
```

- With a lake as `target` the distances count from the shore, where the water meets the ground. Reeds stand from -2 to 0 with `max_water_depth` 0.5, stones from 0 to 4.
- The project has no plants or stones? `terrain` with `do: add_models` copies CC0 trees, bushes, reeds, trunks and rocks from the Forest Sample into `models/forest`.
- The answer says how many were placed, how many were left out and why. Many left out means that the area is too small, too steep or too full: lower `count` instead of `spacing`.
- To change a group, name it as `entity` with only the fields that change. Don't add a second group on top of it.
- A few objects with a meaning, such as a fallen tree across the shore, a tent or a sign, are placed one by one with `add` and `on_ground`.

## What looks natural

- **Three sizes.** About 1 large to 5 medium to 20 small objects. One size only looks like a pattern.
- **Clusters and gaps.** `clumping` from 0.6 to 0.9 for stones and bushes, 0.2 to 0.4 for trees. Empty ground between the groups matters as much as the groups.
- **Sunk in.** Stones lie 10 to 30 % of their height in the ground (`ground_offset` below 0). An object that only touches the ground looks dropped.
- **Upright or lying.** Trees, reeds, posts and tents stand upright (`follow_slope: 0`, `random_tilt` up to 4). Stones and logs lie with the ground (`follow_slope: 1`, `random_tilt` 5 to 20).
- **Reasons.** Reeds grow in shallow water at the shore, stones lie in the bends of a river and below cliffs, moss and mushrooms on the shady side, dead branches below trees.
- **Edges.** A forest ends with bushes, then tall grass, then the meadow. A path has short grass and small stones at its sides.
- **Few kinds.** Three or four models that match in color and style are better than ten.

## What helps the player

- Keep roads, doors, spawn points and markers free: name them in `avoid`.
- Lead with shapes. Objects beside a path point along it, a landmark or a lamp stands where it goes next.
- Leave the important view open: no tree between the player start and the first goal.
- Objects that a player walks against need a collider, small ones don't. `collision: auto` adds one above 0.5 m.

## A place where people live

Start with the purpose: who lives here, and what do they do every day? A camp has a fire in the center, tents with their openings toward it, wood beside it, and a worn path to the water and to the road. Turn objects a few degrees away from right angles, and place them in groups that belong together, such as a table with two seats and a lamp.

## Mood

- **Gloomy:** `weather.clouds` 0.9, `fog.density` 0.05 with `fog.height` at the floor of the hollows and `fog.falloff` 0.3 so that the hills rise out of it, dead trees, few warm lights.
- **Morning fog:** `time_of_day` from 6 to 7, `fog.density` 0.03, a low `fog.height`, little cloud so that the sun shines through it.
- **Friendly:** sun at 30 to 50°, some clouds, flowers beside the paths.

Change one of them at a time and compare frames.

## Before you say it is done

- Nothing floats, stands in deep water, on a road or inside a building.
- Frames from the player's height and from above both look right.
- The group names say what they are, so that the person can select, change or delete each of them.
- Say in two sentences what you placed and which group to change for more or less of it.
