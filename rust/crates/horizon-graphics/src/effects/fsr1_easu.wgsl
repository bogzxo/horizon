// WGSL port of Horizon/shaders/post/fsr1_easu.slang.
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

// Integer loads name the same 12 texels as FsrEasuF's four component gathers.
// This also supports backends where gather is unavailable.
fn sample_at(p: vec2i) -> vec3f {
    return textureLoad(source_tex, clamp(p, vec2i(0), vec2i(textureDimensions(source_tex))-vec2i(1)), 0).rgb;
}
fn luma(c: vec3f) -> f32 {
    return c.b * 0.5 + (c.r * 0.5 + c.g);
}
fn low_rcp(x: f32) -> f32 {
    return bitcast<f32>(0x7ef07ebbu - bitcast<u32>(x));
}
fn edge(w: f32, a: f32, b: f32, c: f32, d: f32, e: f32) -> vec3f {
    let dir = vec2f(d-b, e-a);
    let span = max(abs(vec2f(d-c, e-c)), abs(vec2f(c-b, c-a)));
    let strength = saturate(abs(dir) * vec2f(low_rcp(span.x), low_rcp(span.y)));
    return vec3f(dir * w, dot(strength, strength) * w);
}
fn tap(offset: vec2f, dir: vec2f, axes: vec2f, lob: f32, limit: f32, c: vec3f) -> vec4f {
    let v = vec2f(dot(offset,dir), dot(offset,vec2f(-dir.y,dir.x))) * axes;
    let d2 = min(dot(v,v), limit);
    let wb = 0.4 * d2 - 1.0;
    let wa = lob * d2 - 1.0;
    let weight = (1.5625 * (wb * wb) - 0.5625) * (wa * wa);
    return vec4f(c,1.0) * weight;
}
@fragment
fn fs_main(input: VsOut) -> @location(0) vec4f {
    let pixel = floor(input.pos.xy) * uniforms.scale_offset.xy + uniforms.scale_offset.zw;
    let base = vec2i(floor(pixel));
    let p = fract(pixel);
    let b = sample_at(base + vec2i(0,-1));
    let c = sample_at(base + vec2i(1,-1));
    let i = sample_at(base + vec2i(-1,1));
    let j = sample_at(base + vec2i(0,1));
    let f = sample_at(base);
    let e = sample_at(base + vec2i(-1,0));
    let k = sample_at(base + vec2i(1,1));
    let l = sample_at(base + vec2i(2,1));
    let h = sample_at(base + vec2i(2,0));
    let g = sample_at(base + vec2i(1,0));
    let o = sample_at(base + vec2i(1,2));
    let n = sample_at(base + vec2i(0,2));
    var gradient = edge((1.0-p.x)*(1.0-p.y), luma(b),luma(e),luma(f),luma(g),luma(j));
    gradient += edge(p.x*(1.0-p.y), luma(c),luma(f),luma(g),luma(h),luma(k));
    gradient += edge((1.0-p.x)*p.y, luma(f),luma(i),luma(j),luma(k),luma(n));
    gradient += edge(p.x*p.y, luma(g),luma(j),luma(k),luma(l),luma(o));
    let mag = dot(gradient.xy,gradient.xy);
    let norm = bitcast<f32>(0x5f347d74u - (bitcast<u32>(mag) >> 1u));
    let dir = select(gradient.xy * norm,vec2f(1.0,gradient.y),mag < 1.0/32768.0);
    let strength = 0.25 * gradient.z * gradient.z;
    let stretch = dot(dir,dir) * low_rcp(max(abs(dir.x),abs(dir.y)));
    let axes = vec2f(1.0 + (stretch - 1.0)*strength, 1.0 - 0.5*strength);
    let lob = 0.5 + (0.25 - 0.04 - 0.5)*strength;
    let limit = low_rcp(lob);
    var sum = tap(vec2f(0,-1)-p, dir,axes,lob,limit,b);
    sum += tap(vec2f(1,-1)-p, dir,axes,lob,limit,c);
    sum += tap(vec2f(-1,1)-p, dir,axes,lob,limit,i);
    sum += tap(vec2f(0,1)-p, dir,axes,lob,limit,j);
    sum += tap(-p, dir,axes,lob,limit,f);
    sum += tap(vec2f(-1,0)-p, dir,axes,lob,limit,e);
    sum += tap(vec2f(1,1)-p, dir,axes,lob,limit,k);
    sum += tap(vec2f(2,1)-p, dir,axes,lob,limit,l);
    sum += tap(vec2f(2,0)-p, dir,axes,lob,limit,h);
    sum += tap(vec2f(1,0)-p, dir,axes,lob,limit,g);
    sum += tap(vec2f(1,2)-p, dir,axes,lob,limit,o);
    sum += tap(vec2f(0,2)-p, dir,axes,lob,limit,n);
    let rgb = clamp(sum.rgb/sum.a, min(min(f,g),min(j,k)), max(max(f,g),max(j,k)));
    return vec4f(rgb, textureSampleLevel(source_tex,source_samp,input.uv,0.0).a);
}
