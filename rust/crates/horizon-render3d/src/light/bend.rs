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
mod tests {
    use super::*;
    use crate::raster::hardware::rig::Rig;
    use horizon_gpu as gpu;

    #[test]
    fn dispatch_regions_match_the_bend_reference() {
        // Offset and tile counts from BuildDispatchList with the full
        // viewport as bounds and a 64-lane workgroup.
        let cases: &[([u32; 2], [f32; 4], &[[i32; 4]])] = &[
            (
                [1280, 720],
                [0., 0., 0., 1.],
                &[
                    [-640, 0, 10, 7],
                    [0, 64, 6, 6],
                    [384, 64, 5, 7],
                    [-320, -384, 6, 6],
                    [-640, -448, 5, 7],
                    [64, -384, 10, 7],
                ],
            ),
            ([1919, 1079], [1.24, -2.31, 0., -1.], &[[192, 768, 26, 17], [1856, 768, 6, 18]]),
            (
                [127, 129],
                [-0.72, 0.735, 0., 1.],
                &[[-64, 0, 1, 1], [-128, 64, 2, 2], [0, 64, 3, 2], [0, -64, 1, 1], [-64, -128, 1, 2], [64, -64, 2, 2]],
            ),
            ([4096, 2160], [-0.51, -0.22, 0., -0.2], &[[-7296, 64, 65, 36]]),
        ];
        for &(size, clip, reference) in cases {
            let sweep = Sweep::bounded(Vec4::from_array(clip), size, [0, 0]).unwrap();
            let mut previous = 0;
            let actual: Vec<_> = sweep
                .ranges
                .iter()
                .take_while(|r| r.end > 0)
                .map(|r| {
                    let height = (r.end - previous) / r.width;
                    previous = r.end;
                    [r.offset[0], r.offset[1], r.width, height]
                })
                .collect();
            assert_eq!(actual, reference);
            assert_eq!(sweep.grid[3], previous as u32);
        }
    }

    #[test]
    fn large_and_parallel_projections_stay_finite_and_dispatchable() {
        for size in [[1, 1], [1, 2047], [257, 1], [16384, 16384], [32768, 21845]] {
            for w in [-1.0, -1e-9, 0., 1e-9, 1.0] {
                let sweep = Sweep::projected(Vec4::new(0.3, 1., 0., w), size).unwrap();
                assert!(sweep.light.iter().all(|v| v.is_finite()));
                assert!(sweep.groups().iter().all(|&n| (1..=65535).contains(&n)));
                assert!(sweep.grid[3] <= (size[0].div_ceil(64) + 6) * (size[1].div_ceil(64) + 6));
            }
        }
        assert!(Sweep::projected(Vec4::ZERO, [100, 100]).is_none());
        assert!(Sweep::projected(Vec4::NAN, [1280, 720]).is_none());
        assert!(Sweep::projected(Vec4::X, [0, 1]).is_none());
    }

    /// Supply a physical depth attachment with a thin occluder on a plane.
    /// A scissored rectangle writes the second depth. The test uses the same
    /// attachment type and sampling path as a normal frame.
    fn fill(rig: &Rig, enc: &mut gpu::CommandEncoder, depth: &Target, block: bool) {
        let device = &rig.gpu.device;
        let shader = device.create_shader_module(gpu::ShaderModuleDescriptor {
            label: Some("contact test occluder"),
            source: gpu::ShaderSource::Wgsl(
                r#"
                @vertex fn triangle(@builtin(vertex_index) i: u32) -> @builtin(position) vec4<f32> {
                    let p = vec2<f32>(f32((i << 1u) & 2u), f32(i & 2u));
                    return vec4<f32>(p * 2.0 - 1.0, 0.409, 1.0);
                }
            "#
                .into(),
            ),
        });
        let pipeline = device.create_render_pipeline(&gpu::RenderPipelineDescriptor {
            label: None,
            layout: None,
            vertex: gpu::VertexState {
                module: &shader,
                entry_point: None,
                compilation_options: Default::default(),
                buffers: &[],
            },
            depth_stencil: Some(gpu::DepthStencilState {
                format: crate::resources::DEPTH_FORMAT,
                depth_write_enabled: Some(true),
                depth_compare: Some(gpu::CompareFunction::Always),
                stencil: Default::default(),
                bias: Default::default(),
            }),
            fragment: None,
            primitive: Default::default(),
            multisample: Default::default(),
            multiview_mask: None,
            cache: None,
        });
        let mut pass = enc.begin_render_pass(&gpu::RenderPassDescriptor {
            depth_stencil_attachment: Some(gpu::RenderPassDepthStencilAttachment {
                view: &depth.view,
                depth_ops: Some(gpu::Operations { load: gpu::LoadOp::Clear(0.4), store: gpu::StoreOp::Store }),
                stencil_ops: None,
            }),
            ..Default::default()
        });
        if block {
            pass.set_pipeline(&pipeline);
            pass.set_scissor_rect(112, 0, 4, depth.texture.height());
            pass.draw(0..3, 0..1);
        }
    }

    #[test]
    #[ignore = "native GPU"]
    fn every_receiver_is_written_once_and_only_the_blocker_casts_a_shadow() {
        Rig::each(module_path!(), "every_receiver_is_written_once_and_only_the_blocker_casts_a_shadow", |rig| {
            let gpu = &rig.gpu;
            let size = [259, 147];
            let pixels = size[0] * size[1];
            let depth = Target::new(
                gpu,
                "depth",
                size,
                1,
                crate::resources::DEPTH_FORMAT,
                gpu::TextureUsages::RENDER_ATTACHMENT,
            );
            let output = Target::new(gpu, "visibility", size, 1, FORMAT, gpu::TextureUsages::STORAGE_BINDING);
            let params = uniform_buffer(gpu, "sweep", size_of::<Sweep>() as u64);
            let count = storage_buffer(gpu, "writes", u64::from(pixels) * 4);
            // Count every store, including the light pole.
            let mark = "fn put(pixel: vec2<i32>, open: f32) {";
            let source = include_str!("bend.wgsl")
                .replace(mark, &format!("{mark}\n    atomicAdd(&writes[u32(pixel.y)*sweep.grid.x+u32(pixel.x)],1u);"));
            let source = format!("@group(0) @binding(3) var<storage,read_write> writes: array<atomic<u32>>;\n{source}");
            let shader = gpu.device.create_shader_module(gpu::ShaderModuleDescriptor {
                label: Some("contact coverage"),
                source: gpu::ShaderSource::Wgsl(source.into()),
            });
            let pipeline = gpu.device.create_compute_pipeline(&gpu::ComputePipelineDescriptor {
                label: Some("contact coverage"),
                module: &shader,
                entry_point: None,
                layout: None,
                compilation_options: Default::default(),
                cache: None,
            });
            let group = bind(
                gpu,
                "contact coverage",
                &pipeline.get_bind_group_layout(0),
                &[
                    (0, params.as_entire_binding()),
                    (1, BindingResource::TextureView(&depth.view)),
                    (2, BindingResource::TextureView(&output.view)),
                    (3, count.as_entire_binding()),
                ],
            );
            for (clip, block) in [
                ([0., 0., 0., 1.], false),
                ([0.962, 0.933, 0., 1.], false),
                ([-1.2, 0.78, 0., 1.], false),
                ([4., -8., 0., -1.], false),
                ([1., 0., 0., 0.], false),
                ([0., 1., 0., -1e-8], false),
                ([3., 0., 0., -1.], false),
                ([3., 0., 0., -1.], true),
            ] {
                let sweep = Sweep::projected(Vec4::from_array(clip), size).unwrap();
                gpu.queue.write_buffer(&params, 0, bytemuck::bytes_of(&sweep));
                let mut enc = rig.device.encoder("Bend receiver test");
                fill(&rig, &mut enc, &depth, block);
                enc.clear_buffer(&count, 0, None);
                {
                    let mut pass = enc.begin_compute_pass(&Default::default());
                    pass.set_pipeline(&pipeline);
                    pass.set_bind_group(0, &group, &[]);
                    let [x, y, z] = sweep.groups();
                    pass.dispatch_workgroups(x, y, z);
                }
                let view = rig.read(enc, &[(&output.texture, gpu::TextureAspect::All, 1)]);
                let counts = pollster::block_on(rig.device.read_buffer(&count, 0, u64::from(pixels) * 4)).unwrap();
                let counts = bytemuck::pod_collect_to_vec::<_, u32>(&counts);
                let missed = counts.iter().filter(|&&n| n == 0).count();
                let duplicate = counts.iter().filter(|&&n| n > 1).count();
                assert_eq!((missed, duplicate), (0, 0), "{clip:?}");
                let values = view[0].iter().copied().map(f32::from_bits).collect::<Vec<_>>();
                assert!(values.iter().all(|v| (0.0..=1.0).contains(v)), "{clip:?}");
                if clip[0] == 3.0 {
                    let row = &values[73 * 259..74 * 259];
                    if block {
                        assert!(row[97..112].iter().any(|&x| x < 0.8), "no contact {:?}", &row[97..112]);
                        assert!(row[..52].iter().chain(&row[116..]).all(|&v| v > 0.999));
                    } else {
                        assert!(values.iter().all(|&v| v > 0.999), "self-shadow on a plane");
                    }
                }
            }
        });
    }
}
