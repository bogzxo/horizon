# Changed copies of other people's crates

`wgpu-hal` is version 31.0.1 from crates.io without its examples. Its first change is that it asks `SHADER_STORE` for a
shader before it compiles one for DX12, because wgpu has no cache for them there, and with a store it doesn't keep the
texts of the last shaders in memory. When wgpu goes
up, take the new version and make the same change again, in `src/dx12/mod.rs`, `src/dx12/device.rs` and
`src/dx12/shader_compilation.rs`, or leave the copy out if wgpu can do it by itself by then.
`horizon-graphics/src/shader_store.rs` is the other half.

The second change is about devices that Vulkan gives up, in `src/vulkan/mod.rs`, `src/vulkan/adapter.rs` and
`src/vulkan/swapchain/native.rs`. A window's picture that the display doesn't give back within a second is waited for again
in the next frame, where wgpu takes the end of that second for an unknown error and loses the whole device. An unknown
result of acquiring or presenting costs only the surface. And each such result is kept with its number and the line that
called, for `vulkan_refusals` in `horizon-graphics/src/card.rs`, which is why every `map_err` in `src/vulkan` has a closure.

The third change is for even frames. `src/made.rs` counts what is made while a program draws, with a line each in
`create_buffer`, `create_texture` and their opposites in `src/dx12/device.rs` and `src/vulkan/device.rs`. And
`src/dx12/suballocation.rs` has an allocator of its own for uploads, as `src/vulkan/memory.rs` has from the start, because the
memory for them was made and destroyed whenever something loaded.

Each place says "Horizon", except those closures.
