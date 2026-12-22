# Change log

What a game or a program has to change when it takes a new version of the engine.

## Not released yet

### `CharacterBody2D` moves at the speed it says, and falls

**The speed of a `CharacterBody2D` is now in units per second, and the scene's gravity pulls it.**

Until now a body with a script moved about twice as far as its `velocity` said, and it did not fall: it sank by a steady 16 units per second at a gravity of 980. Now a body with a velocity of 100 moves 100 units in a second, and gravity adds to `velocity.y` every tick.

A game made before this needs the following changes:

- **Double every horizontal speed** that a script gives to `me.body.velocity`, and with it the accelerations, frictions and thresholds that belong to it. In a top-down game, double the vertical speeds too. The game then plays at the pace it had.
- **Do not double jump speeds.** A jump of speed `v` under gravity `g` is `v * v / (2 * g)` high. 420 at 980 gives 90 units (87 in steps of a sixtieth of a second).
- **Take out gravity that a script adds by itself**, or set `gravity_scale: 0` on the body.
- **Set `gravity_scale: 0`** on a body that is meant to float in a scene with gravity.
- **Do not write `velocity.y` every tick** unless you mean to stop the fall. Read it and give it back, as in `me.body.velocity = (vx, me.body.velocity.y)`.
- **Set `sensor: true`** on colliders that are only there to be noticed, such as coins and keys. Any other collider stops the body.

Also new:

- A round collider is round for these bodies. Before, it was a box.
- The collision layers of the body and of what it meets are respected. They are set from Rust (`filter`), not yet from a scene file.
- Snapshots of a running game made before this version can't be read any more. Scene files are not affected.
