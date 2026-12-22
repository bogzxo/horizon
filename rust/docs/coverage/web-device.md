# Web Device Request & Options Coverage

Status: verified source inspection, pure-helper extraction, non-GPU native unit tests, and `wasm32-unknown-unknown` check on 2026-12-20. No GPU, desktop, or browser run was performed in this pass (real browser verification belongs to the waiting browser owner).

## Power Preference Warning on Windows Edge

### Shipped `wgpu-31.0.1` route (inspected locally in Cargo registry)

- `wgpu-31.0.1/src/backend/webgpu.rs:1698-1711`: `ContextWebGpu::request_adapter` allocates `webgpu_sys::GpuRequestAdapterOptions::new()` and maps `options.power_preference`:
  - `PowerPreference::None` → does not call `set_power_preference` (`navigator.gpu.requestAdapter({})`).
  - `PowerPreference::LowPower` → calls `set_power_preference(GpuPowerPreference::LowPower)`.
  - `PowerPreference::HighPerformance` → calls `set_power_preference(GpuPowerPreference::HighPerformance)`.
  - `compatible_surface` and `force_fallback_adapter` are not forwarded to JS in this backend method.
- `wgpu-core-31.0.1/src/instance.rs:532-540`: on native backends, `PowerPreference::HighPerformance` sorts discrete GPUs first, `LowPower` sorts integrated GPUs first, and `None` skips sorting.
- `crates/horizon-graphics/Cargo.toml:7-21`: `horizon-graphics` has no `web-sys` or `wasm-bindgen` dependency, so it cannot inspect browser OS/platform without adding a dependency or fragile user-agent sniffing.

### Classification and recommendation

- The Edge-on-Windows warning that `powerPreference` is ignored is an **external browser/Dawn diagnostic**, not a Horizon API defect, WebGPU validation error, or fallback adapter (the 2026-12-20 run documented in `web/README.md:92` selected the real NVIDIA Ampere hardware adapter with empty error arrays).
- `GraphicsDevice::request_with_timestamps` intentionally **keeps `wgpu::PowerPreference::HighPerformance`** and `force_fallback_adapter: false`. Changing it unconditionally to `PowerPreference::None` on `wasm32` would drop explicit high-performance intent on dual-GPU browsers (e.g. macOS) that honor `powerPreference`, while `wgpu-31.0.1` offers no platform-conditional omission hook.
- **Defect outside this assignment's ownership (report to browser owner)**: `web/verify-browser.cjs:612` fails on **any** browser console warning (`if (result.warnings.length) fail('Browser warnings: '+result.warnings.join(' | '));`). Both Edge's `powerPreference`-ignored-on-Windows notice and `ScriptProcessorNode` deprecation notice are external browser warnings. The harness should classify/record expected external browser warnings separately from errors while keeping WebGPU errors, fatal errors, frame checks, and adapter checks (`adapter[2] === false`, rejecting software adapter names) strict.

## Features, Limits, Adaptive Probes, Loss Recovery, and Fallback Reporting

- **Source change**: `crates/horizon-graphics/src/device.rs:325-355` extracts three private pure helpers used by `GraphicsDevice::request_with_timestamps` (`device.rs:91-122`), with zero public API or dependency change:
  - `adapter_options(surface, power_preference)`: preserves explicit `PowerPreference` and always sets `force_fallback_adapter: false`.
  - `requested_features(supported, timestamps)`: returns `supported & wgpu::Features::TIMESTAMP_QUERY` when `timestamps` is `true`, else `wgpu::Features::empty()`. On `wasm32`, `wgpu-31.0.1/src/backend/webgpu.rs:1872-1874` masks adapter features with `wgt::Features::ALLOWED_ON_WEB_BACKEND`.
  - `required_limits(supported)`: `wgpu::Limits::default().or_worse_values_from(supported).using_resolution(supported.clone())`, clamping non-resolution limits down for weak adapters, keeping default caps on strong adapters, and preserving exact texture dimension limits above and below 8192. On `wasm32`, `map_js_sys_limits` (`wgpu-31.0.1/src/backend/webgpu.rs:891-952`) forwards all 36 WebGPU limits as `f64` JS properties.
- **Adaptive probes**: `src/platform.rs:433` calls `GraphicsDevice::request_with_timestamps(&instance, Some(&surface), true)`. `src/platform/gpu_probe.rs:107-111` checks `gpu.device.features().contains(wgpu::Features::TIMESTAMP_QUERY)` before allocating `Timer`, and `gpu_probe.rs:62-63` guards `gpu.device.poll(wgpu::PollType::Poll)` with `#[cfg(not(target_arch = "wasm32"))]`.
- **Device loss recovery**: `src/platform.rs:436-449` registers `gpu.device.set_device_lost_callback(...)`. On `wasm32`, `wgpu-31.0.1/src/backend/webgpu.rs:2827-2844` attaches it to `device.lost.then(...)` mapping `GpuDeviceLostReason::{Destroyed, Unknown}`.
- **Fallback adapter reporting**: On native with `HORIZON_GPU_TEST=1`, `announce_adapter` (`device.rs:59-68`) prints `HORIZON_GPU_DEVICE name=... backend=... type=...`. On `wasm32`, `wgpu-31.0.1/src/backend/webgpu.rs:875-879` maps `adapter_info.is_fallback_adapter() == true` to `DeviceType::Cpu` and otherwise `DeviceType::Other` (`Backend::BrowserWebGpu`). `web/verify-browser.cjs:395` reads `adapter.info?.isFallbackAdapter` directly from JS.

## Verification Executed

Environment: `CARGO_TARGET_DIR=C:\Users\bogdan\AppData\Local\HorizonNativePhase1`, `CARGO_BUILD_JOBS=2`, `CARGO_INCREMENTAL=0`. Logs live under `C:\Users\bogdan\AppData\Local\HorizonNativePhase1\manual-next\webDevice\`.

| Command | Result | Log |
| :--- | :--- | :--- |
| `cargo test --locked -p horizon-graphics --lib device::` | `15 passed; 0 failed; 1 ignored; 70 filtered out` (`gpu_device_formats_and_readback` ignored — requires a WebGPU adapter), exit `0` | `manual-next/webDevice/lib-device-native.log` |
| `cargo check --locked -p horizon-graphics --lib --tests --target wasm32-unknown-unknown` | passed, exit `0` | `manual-next/webDevice/wasm-check.log` |
| `rustfmt --check --edition 2024 --config skip_children=true crates/horizon-graphics/src/device.rs` | passed, exit `0` | `manual-next/webDevice/rustfmt-check.log` |

New unit tests added in `crates/horizon-graphics/src/device.rs:357-430` (`#[cfg(test)] mod request_tests`, non-GPU, Rust/WebGPU-specific — no C# xUnit counterpart):

- `device::request_tests::adapter_options_preserve_power_preference_and_reject_forced_fallback`
- `device::request_tests::requested_features_stay_webgpu_portable_and_opt_into_timestamps_only`
- `device::request_tests::required_limits_clamp_weak_adapters_and_keep_adapter_resolution`

Mapping CSV: `C:\Users\bogdan\AppData\Local\HorizonNativePhase1\manual-next\webDevice.csv` (3 `read+executed` rows mapping `HdrPipelineTests.Convert*` methods in `Horizon.Tests/Graphics/HdrPipelineTests.cs:210-293` to existing `device::tests::*` tests in `crates/horizon-graphics/src/device/tests.rs:114-246`).

## Remaining Gaps

- No GPU adapter, desktop window, or live browser test was executed in this pass; `device::tests::gpu::gpu_device_formats_and_readback` remains `#[ignore]` and real Edge/Chrome verification remains with the browser owner.
- `GraphicsDevice` does not expose an API for `PowerPreference::LowPower` or `PowerPreference::None` because no current caller requests one.
- `wgpu-31.0.1` on `wasm32` ignores `RequestAdapterOptions::{compatible_surface, force_fallback_adapter}` and leaves a `Closure::once(...).forget()` in `set_device_lost_callback` (`webgpu.rs:2841-2843`).
- `web/verify-browser.cjs:612` still fails on all browser warnings (outside this ownership).
