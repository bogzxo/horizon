# Change log

What a game or a program has to change when it takes a new version of the engine.

## Release 13.1, 26 December 2026

A repair of `Water3D`. A game has nothing to change.

### Better

- Foam no longer covers boots, posts and walls in shallow water.
- A character no longer leaves a lighter outline of themselves in the water behind them.
- Foam no longer stands behind the top edge of a wall in deep water.

### Known faults

- A block just below the surface shows a second edge above itself.

## Release 13, 26 December 2026

### What a game has to change

- **The wind belongs to the weather.** `wind_strength` and `wind_direction` are gone from the environment of a world. Add a `Weather` to the scene and set `wind`, `wind_direction` and `gusts` there. Plants, particles and bodies all take their wind from it, and without it nothing moves.
- **A body weighs what its size and its material make it.** Until now a body without a mass weighed one kilogram, however large it was. Its mass and its friction now come from its shape, from `made_of` and from how hollow it is. A `mass` or a `friction` in the scene still counts first. Give `null` to go back to what the engine works out.
- **The `ground` of a `StepSound3D` is one of the names that `made_of` knows**, such as `gravel` or `wood`, or `any` for all others. Any other word is refused.
- **A new player character pushes with 600 newtons** in place of 40, so that it can move things that weigh what they should. Set `push_force` if a game counts on the weaker push.
- **0 is refused for the numbers that the quality preset decides** for finer or coarser meshes. Leave them out, or give `null`.
- **The terminal has no plugins of its own any more.** An extension of Hex can do what they did.
- **A file of settings or keys is data.** Calls and sums in it no longer run. An entry with a mistake is left out, with its line in the message, and all others count.
- **Recordings and snapshots of a running game** from older builds may take another course or can't be read. Scene files are not affected.

At the first start of each project the models are read again once. Plants that sway in the wind are cooked again too, because far trees now sway like near ones. With large trees that takes several minutes. The loading screen waits for it and says that models are being prepared.

### New

- **Weather:** the component `Weather` has wind with gusts, rain, snow, mist, clouds, thunder and lightning. A storm comes with a shelf cloud and rain shafts. Rain makes a wetness layer and puddles, roofs keep it off, and everything dries again. Wind and rain are heard, and rain sounds like what it falls on.
- **Water:** `Water3D` is a pool, a lake or the sea, with waves that follow the wind, rings and splashes. `River3D` is a river along a spline, and what floats goes with its current. Bodies float by their weight and shape. Under water everything sounds dull.
- **Materials for physics and sound:** `made_of` on colliders, materials, blocks and painted layers decides weight, friction, how much rain soaks in and the sound of steps.
- **Tracks:** steps press down grass and snow.
- Bodies feel the wind, and wet floors are slippery.
- `pipeline3d.soft_flashes` softens lightning for players whom flashes harm.
- `@design` in a layout says for which screen it is made and how it fits another one.

### Better

- Light probes give light on DirectX 12 again.
- Water is rendered in a scene without weather too.
- Avatars from VRM files are lit. They were black by day.
- Far trees sway in the wind, and trees stay bent between two gusts of a gale.
- Auto exposure follows a clearing sky without steps, and small warm highlights keep their color while the camera moves.
- Hands stay on the ground while a character gets up from a ragdoll.
- A mirrored mesh collider has its outside on the outside.
- A mistake in one entry of a settings file no longer costs all others.

### Known faults

- Foam colors things that stand upright in shallow water white. Release 13.1 repairs that.

## Before release 13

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
