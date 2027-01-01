# Variable rate shading

## Where the renderer can save work

The frame already separates visibility, material evaluation, lighting and post effects. Inspecting the entry points is important here. The `Shade` step is compute on 8 by 8 tiles. Material fetches, Bend visibility, cache updates, ray queries and reconstruction consume no fragment shader invocations. Changing the raster shading rate leaves that work untouched. Visibility also writes exact triangle IDs and depth. Coarsening it would corrupt later material reconstruction.

The main candidate for hardware variable rate shading is `fs_lighting`. It shades a screen triangle, reads the G-buffer and the filtered shadow masks, then evaluates local lights, indirect light and reflections. Because it draws a screen triangle, hardware sees no geometric edge where a chair crosses the street. Horizon must identify and protect that edge itself. The plain and shadowed draws use different coverage tests. The rate must be the same in both, or a pixel can be lost or added twice.

For a quick upper bound, if a pass takes 2 ms and only one quarter of its pixels are safe at 2 by 2, the most it can save from shading invocation count alone is 0.375 ms. This assumes all 2 ms scale with invocations. Texture traffic, blend, depth and rate classification reduce the gain. Measure the complete frame and the classification pass. Count real simulation frames separately from generated frames.

## Proposed policy and tests

1. Query actual per-device features and tile sizes. Keep full rate as the default. [Direct3D 12 Tier 1](https://learn.microsoft.com/en-us/windows/win32/direct3d12/vrs) supports the per-draw trial. Tier 2 adds a screen-space rate image. [Vulkan fragment shading rate](https://docs.vulkan.org/samples/latest/samples/extensions/fragment_shading_rate/README.html) exposes independent pipeline, primitive and attachment features. Check supported rates at the sample count of the target. [Metal rasterization rate maps](https://developer.apple.com/documentation/metal/rendering-at-different-rasterization-rates) change physical sample placement, so an Apple view needs its own coordinate conversion before sharing depth and motion.
2. Measure forced coarse lighting as a ceiling with an unchanged scene. Do not use it as a shipping preset. At camera cuts, in captures and in debug, use full rate. Protect UI, text, glass, hair, foliage, particles, water, specular highlights, thin geometry, motion discontinuities and silhouettes. In the rainy street include dark doorways, bright hanging lamps, the painted awning, railings, tiny ripples and moving rain in the assessment.
3. For adaptive rate selection, share current G-buffer reads with shadow classification where possible. Combine a depth range test in linear space, a normal cone, roughness, material class, motion and local luminance variation. A single dangerous sample promotes the tile to fine rate immediately. Delay demotion to avoid flicker. Test directional 1 by 2 and 2 by 1 where detail has a strong orientation. Keep the rate image in GPU memory, scoped to this view and this pass. Restore the default before transparent geometry or UI.
4. Measure variable work in compute separately. RTXGI already amortizes one update over 16 primary pixels and one query over four. Reprojection can skip more diffuse samples on smooth stable surfaces. Reject stale history with depth and normal tests and send denser samples to disocclusions. Never substitute one material's normal, albedo or motion for another's. Compare lower sampling against the full-quality temporal reference.
5. Qualify with stable exposures, rotating cameras, split views, interrupted motion and temporal differences. Report GPU median and tail time, eligible pixels and corrected errors at the protected edges. Disable a choice automatically on missing support. A quality loss or a slower whole frame is grounds to keep it experimental.

## Initial native comparison

The player accepts `HORIZON_TRIAL=lighting_rate=1` (2 by 1), `2` (1 by 2), `3` (2 by 2) or `0` (full). This is a diagnostic upper bound. The native device checks the supported rate, and the renderer restores full rate before subsequent draws. Hardware visibility, motion, glass, hair, text and captures retain their existing shading. The full-screen light draw still crosses surface boundaries, so these fixed rates remain disabled by default.

`HORIZON_TRIAL=fragment_material=1` switches only standard surfaces from compute to a full-screen triangle with four render targets. The same hit reconstruction, derivatives, material maps, weather and packing are used for both implementations. Other classes still consume their tile lists. The flag defaults to zero. This tests a change of execution stage. It does not measure the full benefit of fusing multiple stages in Apple tile memory.

A January 2027 preview on a GeForce RTX 3060, driver 621.14, used the rainy Bistro at 1920 by 1080 with the three new lighting features on. Each mode ran three 96-frame samples in the headless player. The numbers below are medians across those samples, with averaged subpass times and medians for the entire GPU frame. They are preliminary measurements on a shared development machine.

| API | Trial | Lighting draw, ms | Standard material, ms | Frame, ms |
| --- | --- | ---: | ---: | ---: |
| DX12 | Full rate | 1.455 | 1.096 | 13.928 |
| DX12 | 2 by 1 lighting | 0.815 | 1.107 | 13.515 |
| DX12 | 2 by 2 lighting | 0.434 | 1.104 | 12.972 |
| DX12 | Compute material | 1.053 | 1.100 | 14.031 |
| DX12 | Fragment material | 1.463 | 1.635 | 14.573 |
| Vulkan | Compute material | 1.228 | 1.155 | 13.033 |
| Vulkan | Fragment material | 0.932 | 1.177 | 13.096 |

Retain compute as the default. On this GPU forcing all standard material work through fragments made DX12 slower. The Vulkan difference is small compared with timing variation. VRS saved about one millisecond in the most aggressive case, before any adaptive classification overhead or edge protection. The shadow mask still took about three milliseconds. Measure tile rejection and sharing there separately. Pixel comparisons of the compute and fragment renders are close initially but diverge during later rain and temporal accumulation. Check frozen state and shape edges before drawing conclusions about a quality change.
