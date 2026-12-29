# Frame time

At 60 FPS a frame has `16.6 ms` total (~`10 ms` engine target). Measure before optimizing because bottlenecks are rarely where intuition predicts.

## Reference 3D frame times

Release builds on NVIDIA RTX 3060 (DX12, `1920x1080`, `quality: balanced`):

| Scene | Mean | 99th percentile |
| --- | --- | --- |
| Meadow in the wind | 7.2 ms | 8.8 ms |
| Street in the evening with many lamps | 10.5 ms | 11.0 ms |
| Wood in the wind | 11.0 ms | 13.2 ms |
| Restaurant in the evening | 11.6 ms | 12.2 ms |
| Storm over plants and water (`quality: quality`) | 14 to 37 ms | |

- In the storm benchmark, lighting took ~33% of GPU time, shadows 14%, grass 12%, reflections 6%, and fog 4%—combine heavy features with `balanced`/`performance`, fewer shadow-casting lights, or sparser plants.
- Integrated GPUs without dedicated cooling are several times slower than the reference card.

## Profiling environment variables

Run in a real window at fixed size or fullscreen (never `--headless-ticks` or `--render`, which do not measure frame time):

| Variable | Effect |
| --- | --- |
| `HORIZON_FRAME_LOG=frames.csv` | Logs per-frame total, CPU, wait times, and triangles on exit |
| `HORIZON_TIME_STEPS=on` | Adds GPU time to `frames.csv` and per-pass timings to `frames.passes.csv` |
| `HORIZON_LOG_SLOW=20` | Logs the slowest pass for every frame over 20 ms |
| `HORIZON_WINDOW_SIZE=1920x1080`, `HORIZON_VSYNC=off`, `HORIZON_QUIT_AFTER=20` | Reproducible benchmark harness |

- Discard initial model-loading seconds, compare median and p99 rather than mean alone, and change one variable at a time.
- CPU time matching frame time points to scripts, physics, or entity count.
- GPU time matching frame time points to render passes (`pipeline3d.debug_view = overdraw`, `triangles`, `lod`, `culling`, or `lighting`).

## 3D scene optimization

- Leave `Environment3D` `quality` at `auto` or expose all four tiers in settings (`performance` renders at 2/3 resolution, and `cinematic` is for screenshots only).
- Rely on automatic mesh detail instead of authoring manual LODs, and minimize distinct on-screen materials and stacked transparency.
- Disable `cast_shadows` on minor lights and tighten `range` because moving lights or moving objects in shadow frustums re-render every frame.
- Avoid large screen-filling `ParticleEmitter3D` sprites (fill rate dominates over small-particle count).
- Annotate static components with `@fixed` so `hidl check` catches accidental movement.
- Limit `Breakable3D` to destructible surfaces and `destroy` old debris chunks.

## Script optimization

- Run `hidl check --perf-report .` to eliminate VM fallbacks and missing types.
- Query `world.query(…)` once per tick and pass results down rather than querying inside every crowd entity.
- Throttle non-frame-critical AI or scans with `while true { this.look_around(); await 200ms; }`.
- Reuse lists and avoid spawning thousands of entities in a single tick.
- Offload multi-frame CPU work such as path batching or large reads to `thread func` (see `hidl` skill).
- `on fixed_tick` always steps at 60 Hz—if one tick exceeds `16 ms` the game enters slow motion, so benchmark on your slowest target machine.
