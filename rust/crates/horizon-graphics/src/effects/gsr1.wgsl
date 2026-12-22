// WGSL port of Horizon/shaders/post/gsr1.slang (Snapdragon GSR 1, GLSL mobile path).
// Copyright (c) 2025, Qualcomm Innovation Center, Inc. All rights reserved.
//
// Redistribution and use in source and binary forms, with or without
// modification, are permitted provided that the following conditions are met:
//
// 1. Redistributions of source code must retain the above copyright notice,
//    this list of conditions and the following disclaimer.
//
// 2. Redistributions in binary form must reproduce the above copyright notice,
//    this list of conditions and the following disclaimer in the documentation
//    and/or other materials provided with the distribution.
//
// 3. Neither the name of the copyright holder nor the names of its contributors
//    may be used to endorse or promote products derived from this software
//    without specific prior written permission.
//
// THIS SOFTWARE IS PROVIDED BY THE COPYRIGHT HOLDERS AND CONTRIBUTORS "AS IS"
// AND ANY EXPRESS OR IMPLIED WARRANTIES, INCLUDING, BUT NOT LIMITED TO, THE
// IMPLIED WARRANTIES OF MERCHANTABILITY AND FITNESS FOR A PARTICULAR PURPOSE
// ARE DISCLAIMED. IN NO EVENT SHALL THE COPYRIGHT HOLDER OR CONTRIBUTORS BE
// LIABLE FOR ANY DIRECT, INDIRECT, INCIDENTAL, SPECIAL, EXEMPLARY, OR
// CONSEQUENTIAL DAMAGES (INCLUDING, BUT NOT LIMITED TO, PROCUREMENT OF
// SUBSTITUTE GOODS OR SERVICES; LOSS OF USE, DATA, OR PROFITS; OR BUSINESS
// INTERRUPTION) HOWEVER CAUSED AND ON ANY THEORY OF LIABILITY, WHETHER IN
// CONTRACT, STRICT LIABILITY, OR TORT (INCLUDING NEGLIGENCE OR OTHERWISE)
// ARISING IN ANY WAY OUT OF THE USE OF THIS SOFTWARE, EVEN IF ADVISED OF THE
// POSSIBILITY OF SUCH DAMAGE.
//
// SPDX-License-Identifier: BSD-3-Clause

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

fn green(p: vec2i) -> f32 {
    return textureLoad(source_tex,clamp(p,vec2i(0),vec2i(textureDimensions(source_tex))-vec2i(1)),0).g;
}
fn weight(delta: vec2f, c: f32, deviation: f32) -> vec2f {
    let x = dot(delta,delta)*0.55 + saturate(abs(c)*deviation);
    let a = x - 4.0;
    let w = (x*a-a)*(a*a);
    return vec2f(w,w*c);
}
@fragment
fn fs_main(input: VsOut) -> @location(0) vec4f {
    let sample_color = textureSampleLevel(source_tex, source_samp, input.uv, 0.0);
    let pixel = input.uv * vec2f(textureDimensions(source_tex)) - vec2f(0.5);
    let base = vec2i(floor(pixel));
    let p = fract(pixel);
    let near_left = vec2f(green(base + vec2i(0,1)),green(base));
    let vote = abs(near_left.y-near_left.x) + abs(sample_color.g-near_left.x) + abs(sample_color.g-near_left.y);
    if vote <= 8.0/255.0 { return sample_color; }

    // The gather order is lower left, lower right, upper right, upper left.
    let left = vec4f(green(base+vec2i(-1,1)),near_left,green(base+vec2i(-1,0)));
    let right = vec4f(green(base+vec2i(1,1)),green(base+vec2i(2,1)),
                      green(base+vec2i(2,0)),green(base+vec2i(1,0)));
    let vertical = vec4f(green(base+vec2i(0,-1)),green(base+vec2i(1,-1)),
                         green(base+vec2i(1,2)),green(base+vec2i(0,2)));
    let mean = (left.y+left.z+right.x+right.w)*0.25;
    let l = left - vec4f(mean);
    let r = right - vec4f(mean);
    let v = vertical - vec4f(mean);
    let sum = dot(abs(l),vec4f(1)) + dot(abs(r),vec4f(1)) + dot(abs(v),vec4f(1));
    let deviation = 2.181818/max(sum,1e-6);
    var wy = weight(p+vec2f(0,1),v.x,deviation);
    wy += weight(p+vec2f(-1,1),v.y,deviation);
    wy += weight(p+vec2f(-1,-2),v.z,deviation);
    wy += weight(p+vec2f(0,-2),v.w,deviation);
    wy += weight(p+vec2f(1,-1),l.x,deviation);
    wy += weight(p+vec2f(0,-1),l.y,deviation);
    wy += weight(p,l.z,deviation);
    wy += weight(p+vec2f(1,0),l.w,deviation);
    wy += weight(p+vec2f(-1,-1),r.x,deviation);
    wy += weight(p+vec2f(-2,-1),r.y,deviation);
    wy += weight(p+vec2f(-2,0),r.z,deviation);
    wy += weight(p+vec2f(-1,0),r.w,deviation);
    if abs(wy.x) < 1e-6 { return sample_color; }
    let lo = min(min(l.y,l.z),min(r.x,r.w));
    let hi = max(max(l.y,l.z),max(r.x,r.w));
    let y = clamp(uniforms.settings.x*(wy.y/wy.x),lo,hi);
    let correction = clamp(y-(sample_color.g-mean),-23.0/255.0,23.0/255.0);
    return vec4f(saturate(sample_color.rgb+vec3f(correction)),sample_color.a);
}
