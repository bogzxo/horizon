# The DirectX shader compiler

`x64/dxcompiler.dll` compiles the shaders of the 3D renderer on DX12. Without it wgpu uses FXC, which
stops at Shader Model 5.1 and so has neither mesh shaders nor 64-bit atomics. Programs still run
without the file: 3D then falls back to vertex pulling, and 2D never asks for it.

| | |
|---|---|
| File version | 1.9.2602.17 (commit `21d28f727`), signed by Microsoft Corporation |
| Size | 14,261,192 bytes |
| SHA-256 | in `x64/dxcompiler.dll.sha256`, check with `sha256sum -c` |
| Taken from | Windows SDK 10.0.26100.0, `Windows Kits\10\Redist\D3D\x64\dxcompiler.dll`, on 22 December 2026 |
| Licence | `x64/LICENSE.rtf`: the licence of that SDK, "Distributable Code" in section 2a |
| Notices | `x64/ThirdPartyNotices.rtf`: the SDK's notices, with a part for Microsoft/DirectXShaderCompiler |

wgpu 31 needs version 1.8.2502 or newer. `dxil.dll` is not needed.

The SDK licence allows shipping the files that Microsoft's online REDIST list names, on Windows only and
under its conditions. That list has not been checked. Do so before the first public release that
contains the file.

`src/dxc.rs` looks for the file beside the program, then at `HORIZON_DXC` (a file or its folder), and in
debug builds here.
