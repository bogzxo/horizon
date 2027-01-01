// Copyright 2023 Sony Interactive Entertainment.
//
// Licensed under the Apache License, Version 2.0 (the "License");
// you may not use this file except in compliance with the License.
// You may obtain a copy of the License at
//
//     http://www.apache.org/licenses/LICENSE-2.0
//
// Unless required by applicable law or agreed to in writing, software
// distributed under the License is distributed on an "AS IS" BASIS,
// WITHOUT WARRANTIES OR CONDITIONS OF ANY KIND, either express or implied.
// See the License for the specific language governing permissions and
// limitations under the License.
//
// Modified for Horizon. Adapted from Bend Studio's screen space shadows.
// https://www.bendstudio.com/blog/inside-bend-screen-space-shadows/

// Reverse-Z, 64 threads, 60 taps. Each lane loads its own pixel and the
// pixel one line length farther down the projected ray. The entire ray
// search after the barrier reads shared memory.
struct BendSweep {
    light: vec4<f32>,
    grid: vec4<u32>,
    ranges: array<vec4<i32>, 8>,
}
@group(0) @binding(0) var<uniform> sweep: BendSweep;
@group(0) @binding(1) var depths: texture_depth_2d;
@group(0) @binding(2) var visibility: texture_storage_2d<r32float, write>;
var<workgroup> projected: array<f32, 128>;

fn in_view(p: vec2<i32>) -> bool {
    return all(vec2<u32>(p) < sweep.grid.xy);
}
fn read_z(p: vec2<i32>) -> f32 {
    if !in_view(p) { return 0.0; }
    return textureLoad(depths, p, 0);
}

// Bend's conservative bilinear mode. Offset the blocker away from the
// camera on continuous surfaces. Revert to point sampling at silhouettes.
fn block_z(start: vec2<i32>, position: vec2<f32>, horizontal: bool, distance: f32) -> vec2<f32> {
    let p = start + vec2<i32>(floor(position));
    let minor = select(position.x, position.y, horizontal);
    let side = select(-1, 1, fract(minor) > 0.5);
    let adjacent = p + select(vec2<i32>(side, 0), vec2<i32>(0, side), horizontal);
    let z = read_z(p);
    let delta = abs(z - read_z(adjacent));
    let blocker = select(z - delta, z, delta > z * 0.02);
    let sample = (blocker - sweep.light.z) / max(0.00001, distance);
    return vec2<f32>(z, select(1e10, sample, distance > 0.0 && z > 0.0));
}

fn four(i: u32, origin: f32, scale: f32) -> vec4<f32> {
    let group = vec4<f32>(projected[i], projected[i+1u], projected[i+2u], projected[i+3u]);
    return abs(vec4<f32>(origin) - group * scale);
}

fn put(pixel: vec2<i32>, open: f32) {
    textureStore(visibility, pixel, vec4<f32>(open));
}

@compute @workgroup_size(64)
fn cs_bend_contact(@builtin(workgroup_id) g: vec3<u32>, @builtin(local_invocation_index) lane: u32) {
    let tile = g.y + g.z * sweep.grid.z;
    if tile >= sweep.grid.w { return; }
    // At most eight ranges. One choice is shared by the entire workgroup.
    var before = 0;
    var r = sweep.ranges[0];
    for (var i = 1u; i < 8u; i++) {
        if i32(tile) < r.w { break; }
        before = r.w;
        r = sweep.ranges[i];
    }
    let index = i32(tile) - before;
    let base = r.xy + 64 * vec2<i32>(index % r.z, index / r.z);
    let s = sign(base);
    let across = abs(base.x + s.y) < abs(base.y - s.x);
    let axis = select(vec2<i32>(0, -s.x), vec2<i32>(s.y, 0), across);
    let line_px = base + axis * i32(g.x);
    let line = vec2<f32>(line_px);
    let anchor = vec2<i32>(floor(sweep.light.xy));
    let pole = vec2<f32>(anchor) + 0.5;
    let offset = sweep.light.xy - pole;
    let horizontal = abs(line.x) > abs(line.y);
    let major = select(line.y, line.x, horizontal);
    let fraction = select(offset.y, offset.x, horizontal) * select(1.0, -1.0, major > 0.0);
    let length_px = abs(major) + fraction;
    // Algebraically the reference's (start - end) / 64. This form retains
    // sub-pixel detail even when the projected sun is far off screen.
    let step = (line - offset) / max(length_px, 0.00001);
    let direction = -sweep.light.w;
    let t = f32(lane ^ select(63u, 0u, sweep.light.w > 0.0));
    let start = line_px + anchor;
    let shift = vec2<f32>(0.5) - t * step;
    let distance = length_px - t;
    let here = block_z(start, shift, horizontal, distance);
    let next = block_z(start, shift + step * (64.0 * direction), horizontal, distance + 64.0 * direction);
    projected[lane] = here.y;
    projected[64u + lane] = next.y;
    workgroupBarrier();

    // Lines converge at the pole. Give each receiver to the line nearest
    // the projection of its centre so no two lanes race a texture write.
    if all(g == vec3<u32>(0)) && lane == 0u && in_view(anchor) { put(anchor, 1.0); }
    let pixel = start + vec2<i32>(floor(shift));
    if !in_view(pixel) || all(pixel == anchor) { return; }
    let ray = vec2<f32>(pixel - anchor) - offset;
    let owner = pixel - anchor + vec2<i32>(round(ray * t / max(abs(ray.x), abs(ray.y))));
    if any(owner != line_px) { return; }
    if here.x <= 0.0 || distance + direction <= 0.0 {
        put(pixel, 1.0);
        return;
    }
    // Thickness is 0.5% of the non-linear distance to the far plane.
    let scale = min(distance + direction, 200.0) * distance / here.x;
    let origin = (here.x - sweep.light.z) / distance * scale + 1.0;
    let first = four(lane + 1u, origin, scale);
    let hard = min(min(first.x, first.y), min(first.z, first.w));
    var soft = vec4<f32>(1.0);
    for (var i = 5u; i <= 49u; i += 4u) {
        soft = min(soft, four(lane + i, origin, scale));
    }
    // Fade the final eight comparisons to avoid a hard cutoff at 60px.
    soft = min(soft, four(lane + 53u, origin, scale) + vec4<f32>(1, 2, 3, 4) * (0.75 / 9.0));
    soft = min(soft, four(lane + 57u, origin, scale) + vec4<f32>(5, 6, 7, 8) * (0.75 / 9.0));
    let average = dot(saturate(soft * 2.0 - 1.0), vec4<f32>(0.25));
    let open = min(saturate(hard * 2.0 - 1.0), average);
    put(pixel, open);
}
