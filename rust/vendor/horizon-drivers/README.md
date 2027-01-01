# Horizon native drivers

Derived from [gfx-rs wgpu-hal 31.0.1](https://crates.io/crates/wgpu-hal/31.0.1), copyright the gfx-rs developers, under the MIT or Apache 2.0 license. Both license files are included here. Keep the original notices when redistributing. The initial Horizon modifications are described in the parent directory.

This fork contains the D3D12, Vulkan and Metal platform implementations. It has no WebGPU device, OpenGL, no-op or browser driver. Only the engine's native graphics runtime uses its unsafe interfaces. Drive the GPU through the safe Horizon API. A raw driver object must stay on its creating device, and resource destruction must follow the last fence that uses it.

The shared dependencies wgpu-types, wgpu-sync and wgpu-naga-bridge provide descriptors, synchronization primitives and shader type conversion respectively. Naga generates HLSL, MSL and SPIR-V. None of these libraries owns a graphics device, a swap chain or the order of commands.
