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

The file is byte for byte the one of the SDK, checked on 26 December 2026 against an installed SDK 10.0.26100.0. The
builds that Microsoft offers for the same version on GitHub are other files under other terms, so don't put one of them here
without its own licence.

Microsoft's list of files that may be passed on names it as `Redist\D3D\x64\dxcompiler.dll`
(https://learn.microsoft.com/en-us/legal/windows-sdk/redist, read on 26 December 2026), for classic Windows applications
and not for Universal Windows apps. Whoever passes it on with a program does so under section 2a of `x64/LICENSE.rtf`. Among
other things the program has to add functions of its own to it, run on Windows, show its own copyright notice, and protect
the file by its terms at least as much as the SDK licence does. The licence of Horizon doesn't cover this file.

`src/dxc.rs` looks for the file beside the program, then at `HORIZON_DXC` (a file or its folder), and in
debug builds here.
