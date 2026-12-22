# Portable 2D scaling and graphics menu

The 2D menu translates GraphicsSettings, GraphicsMenu and RenderScalePreferences. The menu stages a request, then accepts the host's reported state or rejection. Display changes require confirmation. Gallery2D exposes the scene options on F2 in its interactive selector. It loads render_scale.hor on first use and keeps direct check scenes isolated. The selector does not change the desktop display. HIDL persists Fsr1 and Gsr1 alongside Cas, Nearest and Bilinear. Custom script scalers load as Cas with a warning.

RenderScalePlan.cs limits CAS and FSR 1 to four times the source area. The WGSL ports of Horizon/shaders/post/fsr1_easu.slang, fsr1_rcas.slang and gsr1.slang use the existing screen-color convention. FSR uses clamped integer taps and an RGBA8 intermediate for RCAS, with direct EASU on intermediate allocation failure. GSR uses the mobile green-channel path with a linear fallback for a degenerate weight sum. Alpha follows bilinear sampling through scaling and passes through RCAS. The pipeline releases intermediate targets on reset or size changes. No additional gamma transfer is applied by these passes.

## Verification on Windows

The graphics_menu suite passed 43 cases. The gallery_graphics_sheet test exercised F2, staged Apply, Escape and selector resume. The scale_reference suite passed 49 CPU cases. The spatial_wgsl test validated the shaders with Naga. A Wasm check covered the library, gallery and menu before the final selector notification drain.

With HORIZON_GPU_TEST=1, spatial_offscreen_readback passed separately on Vulkan, DX12 and GL on the NVIDIA GeForce RTX 3060. It exercises textured alpha, differences from linear scaling, sharpness and correction, EASU fallback, resize, reset, whole-frame and native overlay composition. Logs are in %LOCALAPPDATA%/HorizonNativePhase1/host-lifecycle under gpu-ready-*. These runs establish offscreen behavior only. Browser pixels, OS display switching and performance remain separate checks.

## Distribution notices


```text
Copyright (c) 2021 Advanced Micro Devices, Inc. All rights reserved.
Permission is hereby granted, free of charge, to any person obtaining a copy
of this software and associated documentation files(the "Software"), to deal
in the Software without restriction, including without limitation the rights
to use, copy, modify, merge, publish, distribute, sublicense, and / or sell
copies of the Software, and to permit persons to whom the Software is
furnished to do so, subject to the following conditions :
The above copyright notice and this permission notice shall be included in
all copies or substantial portions of the Software.
THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT.IN NO EVENT SHALL THE
AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN
THE SOFTWARE.
```

```text
Copyright (c) 2025, Qualcomm Innovation Center, Inc. All rights reserved.

Redistribution and use in source and binary forms, with or without
modification, are permitted provided that the following conditions are met:

1. Redistributions of source code must retain the above copyright notice,
   this list of conditions and the following disclaimer.

2. Redistributions in binary form must reproduce the above copyright notice,
   this list of conditions and the following disclaimer in the documentation
   and/or other materials provided with the distribution.

3. Neither the name of the copyright holder nor the names of its contributors
   may be used to endorse or promote products derived from this software
   without specific prior written permission.

THIS SOFTWARE IS PROVIDED BY THE COPYRIGHT HOLDERS AND CONTRIBUTORS "AS IS"
AND ANY EXPRESS OR IMPLIED WARRANTIES, INCLUDING, BUT NOT LIMITED TO, THE
IMPLIED WARRANTIES OF MERCHANTABILITY AND FITNESS FOR A PARTICULAR PURPOSE
ARE DISCLAIMED. IN NO EVENT SHALL THE COPYRIGHT HOLDER OR CONTRIBUTORS BE
LIABLE FOR ANY DIRECT, INDIRECT, INCIDENTAL, SPECIAL, EXEMPLARY, OR
CONSEQUENTIAL DAMAGES (INCLUDING, BUT NOT LIMITED TO, PROCUREMENT OF
SUBSTITUTE GOODS OR SERVICES; LOSS OF USE, DATA, OR PROFITS; OR BUSINESS
INTERRUPTION) HOWEVER CAUSED AND ON ANY THEORY OF LIABILITY, WHETHER IN
CONTRACT, STRICT LIABILITY, OR TORT (INCLUDING NEGLIGENCE OR OTHERWISE)
ARISING IN ANY WAY OUT OF THE USE OF THIS SOFTWARE, EVEN IF ADVISED OF THE
POSSIBILITY OF SUCH DAMAGE.

SPDX-License-Identifier: BSD-3-Clause
```

## Quad diagnostics

Canvas::quad_geometry yields process-local fingerprints and logical bounds for recorded paint quads. The iterator skips stencil writers and fully scissored quads. It reports transformed bounds before partial scissor clipping. It cannot determine final fragment coverage or occlusion. Image identity is valid only while the same atlas is alive. UV, material flags and local size contribute to the hash. Color and world position do not.

Use Canvas::with_quad_key for each document run with a stable line and first-column seed. Emit selection decorations outside the scope. Identical glyphs are distinguished by their position within the run, including quads rejected by Canvas scissoring. A caller that skips an earlier prefix itself must adjust its run boundaries. Nested scopes restore the parent on return or unwind. Canvas::append preserves inner keys and assigns outer occurrences to unkeyed ranges. CPU run storage grows on demand and is retained on clear. Canvas::reserve_quad_runs permits up-front reservation. The GPU stream remains 96 bytes per instance. Two native geometry tests passed, and the Wasm graphics library check passed.
