# Metal check on a hosted Mac

The shipping 5.2.2 player and the native player from 7e25fe0f with the timer test fix were built or downloaded for arm64. Both used exactly the same sample files from the 5.2.2 release. The third run changed only the directional contact shadow switch. The guest advertised an Apple Paravirtual device, Mac family 2, a unified memory working set of 9.33 GiB and support for tile shaders, rasterization rate maps and MetalFX spatial scaling. It did not expose mesh shaders, 64-bit atomics, encoder timestamps, MetalFX temporal scaling or hardware rays.

## Rainy Bistro at 1280 × 720

Each cell is the median CPU render time for 60 frames, in milliseconds. The rightmost column is the median of the three batch p99s. The camera used the same scripted start and the scene streamed throughout.

| Player | First | Second | Third | p99 |
| --- | ---: | ---: | ---: | ---: |
| Release | 2.094 | 1.949 | 2.249 | 3.441 |
| Native Metal | 1.024 | 1.117 | 0.946 | 1.423 |
| Native Metal with Bend | 0.899 | 1.015 | 0.936 | 1.260 |

Native reduced median CPU time by 1.07 ms in this run. The guest did not return GPU times. Round trips for the second and third batches took 4.49 and 8.64 seconds in the release player, 3.95 and 10.18 seconds in native and 3.89 and 7.87 seconds with contacts. They include waits. The last batch had 388,101 triangles for release, 379,814 for native and 369,867 with Bend. These different workloads and unstable waits preclude inferring an improvement in displayed frame rate, the cost of contacts or the experience on an M-series laptop.

Across twelve fixed-step captures the mean absolute difference between release and native was 0.164 per RGB channel on a 0–255 scale. Contacts changed 0.205 on average from native. Each pair used independent scene loads. The change between frames two and three was also present in release. This does not cover a long traversal, refresh pacing or fog on physical hardware. Solstice Dungeon and Storm each rendered successfully.

## Test results

All seven native command tests passed. The ray test recorded unsupported hardware. Four of eighteen renderer checks passed. The other fourteen stopped before drawing because the test harness required mesh shaders even when the player used vertex pulling. The check now belongs only to tests of the mesh path. Fog and Bend accept the device capabilities selected by the renderer. Set `HORIZON_TEST_VERTEX_ONLY=1` for those tests to exercise vertex pulling without either 64-bit raster path or GPU times. All eighteen passed with that restriction on DX12 and Vulkan. Metal needs a repeat with the corrected test harness on its next run.
