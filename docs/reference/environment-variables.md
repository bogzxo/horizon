# Environment Variables Reference

Horizon reads these optional `HORIZON_*` environment variables at startup or runtime for debugging, CI automation, and platform overrides.

## Rendering, Windowing & Shaders

| Variable | Values | Effect |
|---|---|---|
| `HORIZON_WINDOWING` | `glfw`, `sdl` | Overrides the desktop windowing backend (defaults to GLFW on Windows, SDL2 on macOS and Linux). |
| `HORIZON_VSYNC` | `on`, `off` | Overrides `WindowManagerConfiguration.VSync`. |
| `HORIZON_PACING` | `legacy` | Switches `RunMode.Application` from display-paced `FramePacer` to legacy fixed frame pacing. |
| `HORIZON_HDR` | `on`, `off` | Overrides `WindowManager.PreferHdr` (HDR/EDR swapchain selection). |
| `HORIZON_VULKAN14` | `off` | Disables opt-in Vulkan 1.4 features (`PushDescriptor`, `HostImageCopy`, `Maintenance5/6`). |
| `HORIZON_VULKAN_VALIDATION` | `on`, `off` | Enables or disables Vulkan validation layers (default `on` in Debug, `off` in Release). |
| `HORIZON_SHADERS` | `packed`, `compile` | `packed` forces loading only from precompiled `.hzshaders` packs (no Slang). `compile` forces runtime compilation. |
| `HORIZON_SHADER_CACHE` | `off`, `<dir>` | Disables the on-disk SPIR-V shader cache or redirects it to `<dir>`. |
| `HORIZON_SHADER_MANIFEST` | `<file>` | Records every shader permutation loaded during a run into `<file>` for `horizon-shaders build`. |

## UI & Audio

| Variable | Values | Effect |
|---|---|---|
| `HORIZON_UI_SKIN` | `<skin>` (e.g. `flat`, `dead_revolver`) | Overrides the default UIX skin at startup. |
| `HORIZON_AUDIO` | `off` | Disables opening the OS audio device (`AudioMixer` remains callable as a no-op). |

## Profiling, Testing & Automation

| Variable | Values | Effect |
|---|---|---|
| `HORIZON_LOG_LOOPS` | `<seconds>` (e.g. `5`) | Logs Platform, Render, and Simulation loop rates and tick durations every `<seconds>`. |
| `HORIZON_LOG_ALLOCATIONS` | `<seconds>` (e.g. `5`) | Logs per-thread managed allocations grouped by type every `<seconds>`. |
| `HORIZON_INPUT_SCRIPT` | `<file>` | Plays a scripted gamepad file (e.g. `2.0 tap A`, `8 quit`) for automated runs. |
| `HORIZON_SCREENSHOT` | `<file>@<t>[+NxS]` | Captures a screenshot `<t>` seconds after startup (optionally repeated `N` times every `S` seconds). |
| `HORIZON_CHECK_PACE` | `<float>` | Pacing multiplier for `UISelfTest` steps in `Horizon.Testing`. |
| `HORIZON_TESTING_SCENE` | `selector`, `checks`, `all-checks`, `<id>` | Startup target for `Horizon.Testing.Android` and `Horizon.Testing.iOS`. |
