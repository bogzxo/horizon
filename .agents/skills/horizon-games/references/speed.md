# Frame time

A game at 60 frames a second has 16.6 ms for a frame, of which the engine should need 10. Measure first: the cause is rarely where it seems.

## What fits

Whole frames of release builds, measured on an NVIDIA RTX 3060 with DirectX 12 at 1920x1080 and `quality: balanced`:

| Scene | Mean | 99 % of the frames below |
| --- | --- | --- |
| Meadow in the wind | 7.2 ms | 8.8 ms |
| Street in the evening with many lamps | 10.5 ms | 11.0 ms |
| Wood in the wind | 11.0 ms | 13.2 ms |
| Restaurant in the evening | 11.6 ms | 12.2 ms |
| Storm over plants and water, `quality: quality` | 14 to 37 ms | |

In the storm lighting took a third of the GPU time, shadows 14 %, grass 12 %, reflections 6 % and fog 4 %. So a scene with all of it at once needs
`balanced` or `performance`, fewer lamps with shadows, or thinner plants. A GPU without a fan of its own is several times slower than this one.

## Measure

Run the game with a window, full screen or at a fixed size, and set variables of the environment before the start:

| Variable | Result |
| --- | --- |
| `HORIZON_FRAME_LOG=frames.csv` | A line for each frame, written at the end: time between frames, CPU, waiting, triangles |
| `HORIZON_TIME_STEPS=on` | With it: GPU time in the table, and per pass in `frames.passes.csv` |
| `HORIZON_LOG_SLOW=20` | Names the slow part of each frame over 20 ms in the log |
| `HORIZON_WINDOW_SIZE=1920x1080`, `HORIZON_VSYNC=off`, `HORIZON_QUIT_AFTER=20` | The same conditions for each run |

Leave out the first seconds, in which models load. Compare the median and the slowest 1 %, not the mean alone. Change one thing at a time.
Runs without a window (`--headless-ticks`, `--render`) say nothing about the frame time.

If the CPU time is as long as the frame, the scripts, the physics or the number of entities are the cause. If the GPU time is, look at the passes.

`pipeline3d.debug_view = overdraw;` (also `triangles`, `lod`, `culling`, `lighting`) shows where the GPU works.

## 3D scenes

- `quality` of the `Environment3D`: leave it at `auto`, or offer the four values in the settings of the game. `performance` renders at two thirds of the
  resolution. `cinematic` is for screenshots only.
- Triangles of models cost little: the engine chooses the detail by itself. Never make levels of detail by hand. Many materials on one screen and
  transparent surfaces over each other cost more.
- Lamps with shadows that move, or in whose light something moves, cost each frame. Set `cast_shadows: false` for small ones, and keep `range` short.
- `ParticleEmitter3D`: few large ones that fill the screen cost more than thousands of small ones.
- Mark what never moves with `@fixed` in front of a component. The check then reports a script that moves it.
- Cut walls and floors into `Breakable3D` only where the player can break them, and `destroy` old chunks.

## Scripts

- `hidl check --perf-report .` names functions that don't become machine code, and the types that are missing.
- Ask `world.query(…)` once in a tick and pass the list on. Don't ask it from each entity of a crowd.
- Something that needn't happen in each tick waits: `while true { this.look_around(); await 200ms; }`.
- Reuse lists. `spawn` for each bullet is fine, a thousand in one tick isn't.
- `thread func` takes files, servers and hashing off the frame. For a loop of your own measure first, it is often slower there. More in the skill `hidl`.

`on fixed_tick` runs 60 times a second whatever the frame rate is. If a tick takes longer than 16 ms the game runs in slow motion, so
measure on the slowest computer that has to play it.
