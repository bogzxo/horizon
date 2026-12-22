// WGSL port of Horizon/shaders/post/fsr1_rcas.slang.
// Copyright (c) 2021 Advanced Micro Devices, Inc. All rights reserved.
// Permission is hereby granted, free of charge, to any person obtaining a copy
// of this software and associated documentation files(the "Software"), to deal
// in the Software without restriction, including without limitation the rights
// to use, copy, modify, merge, publish, distribute, sublicense, and / or sell
// copies of the Software, and to permit persons to whom the Software is
// furnished to do so, subject to the following conditions :
// The above copyright notice and this permission notice shall be included in
// all copies or substantial portions of the Software.
// THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
// IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
// FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT.IN NO EVENT SHALL THE
// AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
// LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
// OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN
// THE SOFTWARE.

struct SpatialUniforms {
    scale_offset: vec4<f32>,
    settings: vec4<f32>,
};

@group(0) @binding(0) var source_tex: texture_2d<f32>;
@group(0) @binding(1) var source_samp: sampler;
@group(0) @binding(2) var<uniform> uniforms: SpatialUniforms;

struct VsOut {
    @builtin(position) pos: vec4<f32>,
    @location(0) uv: vec2<f32>,
};

@vertex
fn vs_main(@builtin(vertex_index) vid: u32) -> VsOut {
    var p = array<vec2<f32>, 3>(
        vec2<f32>(-1.0, -3.0),
        vec2<f32>(3.0, 1.0),
        vec2<f32>(-1.0, 1.0)
    );
    let xy = p[vid];
    var out: VsOut;
    out.pos = vec4<f32>(xy, 0.0, 1.0);
    out.uv = vec2<f32>(xy.x * 0.5 + 0.5, 1.0 - (xy.y * 0.5 + 0.5));
    return out;
}

fn sample_at(p: vec2i) -> vec4f {
    return textureLoad(source_tex, clamp(p, vec2i(0), vec2i(textureDimensions(source_tex))-vec2i(1)), 0);
}
@fragment
fn fs_main(input: VsOut) -> @location(0) vec4f {
    let p = vec2i(input.pos.xy);
    let b = sample_at(p + vec2i(0,-1)).rgb;
    let d = sample_at(p + vec2i(-1,0)).rgb;
    let e = sample_at(p);
    let f = sample_at(p + vec2i(1,0)).rgb;
    let h = sample_at(p + vec2i(0,1)).rgb;
    let mn = min(min(b,d),min(f,h));
    let mx = max(max(b,d),max(f,h));
    let hit_min = min(mn,e.rgb) / max(4.0*mx,vec3f(1e-6));
    let hit_max = (vec3f(1.0)-max(mx,e.rgb)) / min(4.0*mn-vec3f(4.0),vec3f(-1e-6));
    let lobes = max(-hit_min,hit_max);
    let lobe = clamp(max(lobes.x,max(lobes.y,lobes.z)), -0.1875, 0.0) * uniforms.settings.x;
    let a = 4.0*lobe+1.0;
    let r = bitcast<f32>(0x7ef19fffu - bitcast<u32>(a));
    let inv = r*(2.0-r*a);
    return vec4f((lobe*b+lobe*d+lobe*h+lobe*f+e.rgb)*inv,e.a);
}
