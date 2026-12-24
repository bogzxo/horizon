# Changed copies of other people's crates

`wgpu-hal` is version 31.0.1 from crates.io without its examples. The one change is that it asks `SHADER_STORE` for a
shader before it compiles one for DX12, because wgpu has no cache for them there, and with a store it doesn't keep the
texts of the last shaders in memory. Each place says "Horizon". When wgpu goes
up, take the new version and make the same change again, in `src/dx12/mod.rs`, `src/dx12/device.rs` and
`src/dx12/shader_compilation.rs`, or leave the copy out if wgpu can do it by itself by then.
`horizon-graphics/src/shader_store.rs` is the other half.
