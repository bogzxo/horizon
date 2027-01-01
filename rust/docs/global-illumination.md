# Global illumination in Horizon

Investigation and rollout, January 2027

## What a frame does today

The `Gi` step in `horizon-render3d/src/frame.rs` runs between material shading and direct lighting. Probe work also happens **outside** that step. `gi/work.rs` renders faces of cubes before the main view, `gi/gather.wgsl` filters them, and `gi/pace.rs` budgets that work against recent frame timings. `gi/keep.rs` can restore a field from disk. The lookup in `gi/mod.rs` interpolates the volumes, optionally spreading screen updates across frames. Fog and particles borrow the resulting volumes. Their consumers can be outside the screen.

A view without a probe grid can have a nearly empty GI timer. The Forest sample, for instance, spends under 0.001 ms in that step in the initial DX12 trial. Its indirect light still costs work inside `ambient` in `wgsl/lighting.wgsl`. With no volume it uses sky irradiance, canopy transmission and an ambient term. A field supplies **incident diffuse irradiance** in RGB and **sky visibility** in alpha. The shader applies the receiver's diffuse reflectance, divides by pi, mixes specular reflections and applies occlusion. Sun shadow maps, ray visibility and Bend contacts affect direct sunlight separately.

This rules out measuring a change from just the GI timestamp, adding a ray-traced color after tone mapping or replacing all volume data with a screen history. Each would either misstate cost or lose an existing use of the light.

## Recommended change

Keep the incident-light contract. Select a provider per view. Sky remains inexpensive outdoors. Probes remain a stable persistent source for interiors, secondary captures, fog and particles, and the fallback during streaming. A traced view uses the same material resolve as a probe view. It can therefore be compared with probes at fixed camera, material, exposure and time of day. Trace from the front surface, including offscreen blockers in the native ray scene. Do not use screen contact visibility as visibility at an unrelated bounce.

Use NVIDIA [RTXGI](https://github.com/NVIDIA-RTX/RTXGI) with [SHaRC](https://github.com/NVIDIA-RTX/SHARC) for the dynamic provider. A spatial cache fits streamed levels without hand-drawing new grids. It does require a ray-capable backend, 64-bit buffer atomics, native half precision and matching compiled shaders. Keep the SDK optional at build time. A missing provider must report why and cost no acceleration-structure builds on its own.

1. Share the opaque geometry and instance transforms already prepared for sunlight. Keep a compact primitive normal and material slot per triangle. Reference the scene's current material and instance tables so that an edit to color or emission can take effect without rebuilding geometry.
2. Trace a rotating subset of pixels for cache updates. Evaluate direct illumination and emission on secondary surfaces. Follow a diffuse segment to propagate light from the sky or a further surface. Resolve active entries and expire stale ones once per real view frame. Trace shorter paths for display and use the cache only at eligible secondary hits. Include a finite fallback on misses and cold entries.
3. Reconstruct irradiance before lighting. Reject cross-edge samples by geometric normal and depth, reject stale history on disocclusion and cuts, and reset history on resolution or provider changes. Keep alpha as sky visibility. Apply material response once. Leave probe volumes available to the other consumers.
4. Give artists independent preview toggles, scene settings, the effective provider, fallback reason, working set, per-pass cost, coverage and an indirect-only inspection mode. Keep generated display frames out of all accumulation and feedback.
5. Qualify using a sunlit enclosure, an emissive object moved across a wall, a high-contrast doorway, a streamed forest and open sky. Measure complete frame time, cache maintenance, convergence after a cut, temporal variance, leakage through thin walls and the cost of moving instances. Compare fixed-exposure captures with the same light transport settings. Retain the existing defaults while native runs and motion evidence are incomplete.

## Follow-up experiments

* Capture a compact, conservative proxy for deforming or alpha-tested casters. Compare holes in canopy light and cost against alpha-tested ray queries. Keep real-time foliage contacts separate from the world-space diffuse cache.
* Prioritize dynamic or newly exposed cells within the probe face budget. Track validity per cell and per light change instead of rebuilding an entire room. Avoid invalidating the cache when only display exposure changes.
* Record query hit rate, screen history rejection and actual bytes in a delayed readback. Use that to choose cache sizes and update density. Profile on different architectures before raising the default tier. On Metal, keep the same incident-light contract for a Metal-native implementation and expose only providers that are actually available.

## Building and testing the optional provider

Use an authorized copy of NVIDIA SHaRC 1.8.3 (the `Libraries/Sharc` submodule of RTXGI, revision `4e21b585`) and a [DXC release with SPIR-V support](https://github.com/microsoft/DirectXShaderCompiler/releases/tag/v1.10.2611). The compiler in some Windows SDKs accepts the SPIR-V switch but cannot generate that format. Set `HORIZON_SHARC_SDK` to the submodule root, and `HORIZON_DXC_EXE` to the full path to the compiler. Build the game and Hex with those same environment variables. The build generates the three DXIL and SPIR-V kernels into Cargo's output directory. There are no runtime file searches for shaders or SDK headers. Check the SDK license before distributing a build. The repository includes neither NVIDIA headers nor compiled NVIDIA shader code.

On a machine with native ray queries, run `cargo test -p horizon-graphics --test ray_queries -- --ignored --nocapture` with `WGPU_BACKEND` set to `dx12` and then `vulkan`. The emissive fixture launches update, resolve and query over four frames. It requires red irradiance near pi from unit radiance and verifies that resolved cache entries terminate actual secondary rays. With the SDK omitted it checks the explicit refusal. The two-instance case verifies transforms, hit masks and refit independently.

## Using the traced provider

In Hex, open the viewport lighting menu to preview ray shadows, contacts or RTXGI independently. **Use Scene Effects** returns to the authored settings. To keep a choice, set `ray_shadows`, `contact_shadows` and `rtxgi` on the scene's Environment3D. The engine equivalents are `Settings3D.rays` and `Settings3D.contact_shadows`. The editor and the player use the same renderer. Check `Stats3D.rays` for the active paths, exclusions and the reason for falling back. The SDK is optional. Turning on an unavailable provider leaves sky and probe lighting in place.

The current integration shares an opaque static mesh acceleration structure with the sun. It samples the actual material response from the coarsest available texture mip at secondary hits. A reservoir chooses a local light from a bounded sample of the clustered scene lights, with one visibility ray per selected light. This reduces the noise from bright lamps in scenes like the rainy Bistro. It does not trace through translucent materials or animated foliage. Sun shadow maps and contact occlusion remain useful alongside traced visibility.

`ray_geometry_mib` sets the scene budget. Each active view has its own cache limited by `ray_cache_mib` (40 MiB by default), plus its reconstruction textures and metadata. The cache expires old entries using `ray_history` (16 frames) and chooses the spatial cell size using `ray_scene_scale` (32 by default). A zero cache budget disables that provider. The renderer updates one path per 4 by 4 block, queries one per 2 by 2, and uses a reprojected history plus a pair of depth and normal weighted filters. The `gi: RTXGI` subpass times in `Stats3D.gpu_parts` separate updating, resolving, tracing and reconstruction. They are included in the GI total.

For a repeatable comparison in the Bistro, duplicate the project, enable the three environment switches on the existing Sky entity, retain the same weather, camera, exposure and light intensities, and wait for geometry and shadow pages to settle. Compare moving frames as well as stills. Check direct lamp visibility, contact around tables, dark areas behind the awnings, and temporal noise on the pale walls and wet paving. Reflections still come from the reflection pass. A difference in their brightness alone is not evidence that a reflection ray was traced.
