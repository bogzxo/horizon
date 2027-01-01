# Native platform sources

Horizon drivers began with local modifications to `wgpu-hal` `31.0.1` (from crates.io, examples stripped). The changes below predate the native runtime. See [horizon-drivers](horizon-drivers/README.md).

## DX12 shader cache

- Checks `SHADER_STORE` before compiling DX12 shaders and avoids retaining compiled shader source in memory (`src/dx12/mod.rs`, `src/dx12/device.rs`, `src/dx12/shader_compilation.rs`).
- Pairs with `horizon-graphics/src/shader_store.rs` on the engine side.

## Vulkan swapchain resilience and diagnostics

- Retries swapchain acquires that exceed 1 second on the next frame instead of treating timeouts as device loss.
- Limits unknown acquire and present errors to surface loss rather than device loss.
- Records error codes and call sites via `map_err` closures for `vulkan_refusals` (`src/vulkan/mod.rs`, `src/vulkan/adapter.rs`, `src/vulkan/swapchain/native.rs`, paired with `horizon-graphics/src/card.rs`).

## Frame allocation tracking and DX12 upload suballocation

- `src/made.rs` tracks buffer and texture creation and destruction in `src/dx12/device.rs` and `src/vulkan/device.rs`.
- `src/dx12/suballocation.rs` adds a dedicated upload allocator matching `src/vulkan/memory.rs`.
