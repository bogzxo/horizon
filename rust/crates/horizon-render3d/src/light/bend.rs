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

//! The eight possible rectangles of Bend's radial sweep are concatenated
//! into one grid. Each tile launches 64 lines of 64 threads, with the exact
//! same per-line offset and quadrant decisions as separate dispatches.

use super::*;
use crate::resources::Target;
use glam::{Vec3, Vec4};

const LINE: i32 = 64;
const FORMAT: horizon_gpu::TextureFormat = horizon_gpu::TextureFormat::R32Float;

#[derive(Clone, Copy, Default, Pod, Zeroable, Debug, PartialEq)]
#[repr(C)]
struct TileRange {
    offset: [i32; 2],
    width: i32,
    end: i32,
}

#[derive(Clone, Copy, Default, Pod, Zeroable, Debug)]
#[repr(C)]
struct Sweep {
    light: [f32; 4],
    // Viewport width/height, tile row stride and number of tiles.
    grid: [u32; 4],
    ranges: [TileRange; 8],
}

#[derive(Clone, Copy)]
struct Rect {
    offset: [i32; 2],
    size: [i32; 2],
}

impl Sweep {
    fn projected(clip: Vec4, size: [u32; 2]) -> Option<Self> {
        // The CPU rounds the pole while the shader floors it. Include a
        // one-pixel guard so boundary receivers have a complete set of lines.
        Self::bounded(clip, size, [-1, 1])
    }

    fn bounded(clip: Vec4, size: [u32; 2], [low, extra]: [i32; 2]) -> Option<Self> {
        if !clip.is_finite() || size.contains(&0) || size.iter().any(|&v| v > 65536) {
            return None;
        }
        let [w, h] = size.map(|v| v as f32);
        // At a light parallel to the image plane, a pole many millions of
        // pixels away loses the half-pixel reference in a 32-bit float.
        // Keep the projected pole finite while preserving the line slope.
        let extent = (clip.x.abs() * w).max(clip.y.abs() * h);
        if extent == 0. && clip.w == 0. {
            return None;
        }
        let floor = (0.000002 * LINE as f32).max(extent / 2_097_152.);
        let sign = if clip.w < 0. { -1. } else { 1. };
        let divisor = clip.w.abs().max(floor) * sign;
        let light = [(clip.x / divisor * 0.5 + 0.5) * w, (clip.y / divisor * -0.5 + 0.5) * h, clip.z / divisor, sign];
        if !light.iter().all(|x| x.is_finite()) {
            return None;
        }
        let mut sweep = Self { light, ..Default::default() };
        let [x, y] = [(light[0] + 0.5) as i32, (light[1] + 0.5) as i32];
        let [left, bottom, right, top] = [low - x, y - size[1] as i32 - extra, size[0] as i32 + extra - x, y - low];
        let mut ranges = sweep.ranges.iter_mut();
        let mut tiles = 0;
        let mut add = |r: Rect| {
            let [width, height] = r.size;
            if width < 1 || height < 1 {
                return;
            }
            tiles += width * height;
            *ranges.next().expect("at most two ranges per quadrant") =
                TileRange { offset: r.offset.map(|x| x * LINE), width, end: tiles };
        };
        let ceil = |d: i32| (d + LINE - 1).max(0) / LINE;
        for quadrant in 0..4 {
            let east = quadrant & 1 != 0;
            let north = quadrant & 2 != 0;
            let vertical = east == north;
            let x0 = (if east { left } else { -right }).max(0) / LINE;
            let y0 = (if north { bottom } else { -top }).max(0) / LINE;
            let x1 = ceil((if east { right } else { -left }) + if vertical { 0 } else { LINE });
            let y1 = ceil((if north { top } else { -bottom }) + if vertical { LINE } else { 0 });
            if x1 <= x0 || y1 <= y0 {
                continue;
            }
            let mut first = Rect {
                offset: [
                    (if east { x0 } else { -x1 }) + i32::from(north),
                    (if north { -y1 } else { y0 }) + i32::from(east),
                ],
                size: [x1 - x0, y1 - y0],
            };
            let extra = ceil([left - bottom, right + bottom, -left - top, -right + top][quadrant]);
            if extra > 0 {
                let mut last = first;
                let axis = usize::from(vertical);
                last.size[axis] = first.size[axis].min(extra);
                first.size[axis] -= last.size[axis];
                if north {
                    first.offset[axis] += last.size[axis];
                } else {
                    last.offset[axis] += first.size[axis];
                }
                last.size[1 - axis] += 1;
                if !east {
                    last.offset[1 - axis] -= 1;
                }
                add(first);
                add(last);
            } else {
                add(first);
            }
        }
        if tiles == 0 {
            return None;
        }
        let tiles = tiles as u32;
        sweep.grid = [size[0], size[1], tiles.min(65535), tiles];
        Some(sweep)
    }

    fn groups(&self) -> [u32; 3] {
        [LINE as u32, self.grid[2], self.grid[3].div_ceil(self.grid[2])]
    }
}

pub(super) const PASS: PassDesc = PassDesc {
    entry: "cs_bend_contact",
    also: &[],
    kind: PassKind::Compute,
    max_storage: 0,
    shader: &[include_str!("bend.wgsl")],
    groups: &[&[
        uniform::<Sweep>(0, C),
        texture_depth(1, C),
        storage_texture(2, C, StorageTextureAccess::WriteOnly, FORMAT),
    ]],
};

pub(super) struct Contacts {
    pub visibility: Target,
    sweep: Input,
    group: horizon_gpu::BindGroup,
}

impl Contacts {
    pub(super) fn new(ctx: &FrameContext<'_>, layout: &horizon_gpu::BindGroupLayout) -> Self {
        let gpu = ctx.gpu;
        let visibility = Target::new(
            gpu,
            "Bend sun visibility",
            ctx.targets.size,
            1,
            FORMAT,
            horizon_gpu::TextureUsages::STORAGE_BINDING,
        );
        let sweep = Input::of::<Sweep>(gpu);
        let group = bind(
            gpu,
            "Bend contact shadows",
            layout,
            &[
                (0, sweep.binding()),
                (1, BindingResource::TextureView(&ctx.targets.depth.view)),
                (2, BindingResource::TextureView(&visibility.view)),
            ],
        );
        Self { visibility, sweep, group }
    }

    pub(super) fn record(&self, ctx: &mut FrameContext<'_>, pipeline: &horizon_gpu::ComputePipeline) -> bool {
        let light = -Vec3::from_array(ctx.seen_environment().sun_direction);
        let clip = ctx.targets.view_projection * light.extend(0.);
        let Some(sweep) = Sweep::projected(clip, ctx.targets.size) else { return false };
        ctx.give(&self.sweep, bytemuck::bytes_of(&sweep));
        let [x, y, z] = sweep.groups();
        let pass = ctx.encoder.compute("Bend contact shadows");
        pass.set_pipeline(pipeline);
        pass.set_bind_group(0, &self.group, &[]);
        pass.dispatch_workgroups(x, y, z);
        ctx.part("contact shadows");
        true
    }
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests;
