//! Grass made on the GPU (part 7E of the plan for plants).
//!
//! Nobody stores a blade: `grass.wgsl` works it out from the number of its square metre. It is drawn after the surfaces have
//! been shaded, straight into the G-buffer, so lighting, shadows, GTAO and TAA treat it like anything else. It isn't in the
//! visibility buffer and throws no shadows. In wind the blades sway, and their motion says so.

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests;

use std::sync::Arc;

use bytemuck::{Pod, Zeroable};
use glam::Vec2;
use horizon_nanite::gpu::GpuView;
use wgpu::{BindGroupLayoutEntry, ShaderStages};

use crate::api::RenderWorld3D;
use crate::frame::FrameContext;
use crate::late::Late;
use crate::pass::*;
use crate::resources::*;
use crate::shaders::{COMMON, GEOMETRY, RESOLVE, TYPES, WIND};
use crate::sky::bind;

const C: ShaderStages = ShaderStages::COMPUTE;
const V: ShaderStages = ShaderStages::VERTEX;
const F: ShaderStages = ShaderStages::FRAGMENT;
const VF: ShaderStages = ShaderStages::VERTEX_FRAGMENT;
const SHADER: &[&str] = &[COMMON, TYPES, GEOMETRY, WIND, RESOLVE, include_str!("grass.wgsl")];

pub const PASSES: &[PassDesc] = &[
    PassDesc {
        entry: "cs_grass",
        also: &[],
        kind: PassKind::Compute,
        max_storage: 3,
        shader: SHADER,
        groups: &[&[uniform::<GpuView>(0, C), uniform::<GpuField>(1, C), storage(2, C), storage_mut(3, C), storage_mut(4, C)]],
    },
    PassDesc {
        entry: "vs_grass",
        also: &["fs_grass"],
        kind: PassKind::IndirectDraw,
        max_storage: 2,
        shader: SHADER,
        groups: &[DRAW_GROUP],
    },
    PassDesc {
        entry: "vs_grass_ground",
        also: &["fs_grass_ground"],
        kind: PassKind::Draw,
        max_storage: 1,
        shader: SHADER,
        groups: &[&[uniform::<GpuView>(0, F), uniform::<GpuField>(1, F), storage(2, F), texture_depth(6, F)]],
    },
];
const DRAW_GROUP: &[BindGroupLayoutEntry] = &[uniform::<GpuView>(0, VF), uniform::<GpuField>(1, VF), storage(2, V), storage(5, V)];

/// `BUNDLE` and `ROOM` in grass.wgsl, and the bends of a blade by its detail.
const BUNDLE: u32 = 32;
const ROOM: u64 = 32_768;
const BENDS: [u32; 3] = [4, 2, 0];
/// The furthest that grass can reach, in metres.
const MOST_REACH: f32 = 200.0;

/// A piece of land with grass on it.
#[derive(Clone, Debug)]
pub struct GrassField {
    /// Where the first sample lies, in world space. The rows go on along X, and one row follows the other along Z.
    pub origin: Vec2,
    /// Metres from one sample to the next.
    pub spacing: f32,
    /// Samples in a row, and rows.
    pub size: [u32; 2],
    /// See [`GrassField::sample`] and [`GrassField::shorter`]. A new `Arc` is uploaded, and the same one is not looked at again.
    pub samples: Arc<[u32]>,
    /// The height of the lowest sample, and from there to the highest, in metres.
    pub low: f32,
    pub range: f32,
    /// Metres. The blades are half to one and a half times as tall.
    pub blade_height: f32,
    pub blade_width: f32,
    /// On a square metre where the density is full.
    pub blades: f32,
    /// Metres up to which all of them are there, and where the last one goes.
    pub full: f32,
    pub reach: f32,
    pub root: [f32; 3],
    pub tip: [f32; 3],
}

impl Default for GrassField {
    fn default() -> Self {
        Self {
            origin: Vec2::ZERO,
            spacing: 1.0,
            size: [0; 2],
            samples: Arc::new([]),
            low: 0.0,
            range: 0.0,
            blade_height: 0.35,
            blade_width: 0.01,
            blades: 600.0,
            full: 8.0,
            reach: 80.0,
            root: [0.03, 0.055, 0.014],
            tip: [0.1, 0.17, 0.035],
        }
    }
}

impl GrassField {
    /// What a field holds of a place: how high the ground is there, as a share of `range`, and how much grows on it.
    pub fn sample(height: f32, density: f32) -> u32 {
        let part = |v: f32, most: f32| (v.clamp(0.0, 1.0) * most + 0.5) as u32;
        part(height, 65535.0) | part(density, 255.0) << 16
    }

    /// The same place with shorter blades. `by` is the share that is taken off, so 0 leaves them as they are.
    pub fn shorter(sample: u32, by: f32) -> u32 {
        sample & 0x00ff_ffff | ((by.clamp(0.0, 1.0) * 255.0 + 0.5) as u32) << 24
    }

    /// Whether there is anything to draw. A field with too few samples has nothing.
    fn grows(&self) -> bool {
        let samples = u64::from(self.size[0]) * u64::from(self.size[1]);
        samples > 0 && self.samples.len() as u64 >= samples && self.blades >= 1.0 && self.reach > 0.0 && self.spacing > 0.0
    }
}

/// `Field` in grass.wgsl.
#[repr(C)]
#[derive(Clone, Copy, Debug, Pod, Zeroable)]
struct GpuField {
    origin: [f32; 2],
    spacing: f32,
    low: f32,
    range: f32,
    blade_height: f32,
    blade_width: f32,
    blades: f32,
    size: [u32; 2],
    reach: f32,
    full: f32,
    root: [f32; 3],
    /// Metres that sunlight goes through for each metre down.
    slant: f32,
    tip: [f32; 4],
}

impl GpuField {
    fn new(field: &GrassField, sun_direction: [f32; 3]) -> Self {
        let [r, g, b] = field.tip;
        Self {
            origin: field.origin.into(),
            spacing: field.spacing,
            low: field.low,
            range: field.range,
            blade_height: field.blade_height,
            blade_width: field.blade_width,
            blades: field.blades,
            size: field.size,
            reach: field.reach.min(MOST_REACH),
            full: field.full,
            root: field.root,
            slant: 1.0 / (-sun_direction[1]).max(0.1),
            tip: [r, g, b, 1.0],
        }
    }
}

/// Made with the first grass, so a world without any pays nothing.
struct Kit {
    layouts: [wgpu::BindGroupLayout; 3],
    pick: wgpu::ComputePipeline,
    cover: [wgpu::RenderPipeline; 2],
    /// By detail.
    draw: [wgpu::RenderPipeline; 3],
}

/// A field in a view.
struct Patch {
    /// Of the view.
    made_for: u64,
    /// The samples that were uploaded, held so that no other ones can get their address.
    samples: Arc<[u32]>,
    land: wgpu::Buffer,
    uniform: wgpu::Buffer,
    /// Arguments of the three draws.
    draws: wgpu::Buffer,
    pick: wgpu::BindGroup,
    draw: wgpu::BindGroup,
    cover: wgpu::BindGroup,
}

#[derive(Default)]
pub struct Grass {
    kit: Late<Kit>,
    /// By view, and then by field.
    views: Vec<Vec<Patch>>,
}

impl Kit {
    fn new(gpu: &Gpu) -> Self {
        let layouts = [0, 1, 2].map(|at| {
            let [layout] = PASSES[at].bind_group_layouts(&gpu.device).try_into().expect("each pass has one group");
            layout
        });
        let module = gpu.device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("grass"),
            source: wgpu::ShaderSource::Wgsl(PASSES[0].source().into()),
        });
        let layout = |at: usize| PASSES[at].pipeline_layout(&gpu.device, std::slice::from_ref(&layouts[at]));
        let pick = gpu.device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
            label: Some(PASSES[0].entry),
            layout: Some(&layout(0)),
            module: &module,
            entry_point: Some(PASSES[0].entry),
            compilation_options: Default::default(),
            cache: None,
        });
        let draw = [0.0, 1.0, 2.0].map(|detail| {
            let constants = &[("DETAIL", detail)];
            let options = || wgpu::PipelineCompilationOptions { constants, ..Default::default() };
            let targets = [GB_COLOR_FORMAT, GB_NORMAL_FORMAT, GB_PARAMS_FORMAT, HDR_FORMAT, MOTION_FORMAT];
            gpu.device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some(PASSES[1].entry),
                layout: Some(&layout(1)),
                vertex: wgpu::VertexState {
                    module: &module,
                    entry_point: Some(PASSES[1].entry),
                    compilation_options: options(),
                    buffers: &[],
                },
                primitive: Default::default(),
                depth_stencil: Some(crate::raster::hardware::depth_state()),
                multisample: Default::default(),
                fragment: Some(wgpu::FragmentState {
                    module: &module,
                    entry_point: Some(PASSES[1].also[0]),
                    compilation_options: options(),
                    targets: &targets.map(|format| Some(format.into())),
                }),
                multiview_mask: None,
                cache: None,
            })
        });
        let cover = [0.0, 1.0].map(|part| {
            let constants = &[("PART", part)];
            let options = || wgpu::PipelineCompilationOptions { constants, ..Default::default() };
            let (colour, params) = match part {
                0.0 => (wgpu::ColorWrites::COLOR, wgpu::ColorWrites::empty()),
                _ => (wgpu::ColorWrites::ALPHA, wgpu::ColorWrites::ALL),
            };
            let blend = (part == 0.0).then_some(wgpu::BlendState::ALPHA_BLENDING);
            let colour = wgpu::ColorTargetState { format: GB_COLOR_FORMAT, blend, write_mask: colour };
            let params = wgpu::ColorTargetState { format: GB_PARAMS_FORMAT, blend: None, write_mask: params };
            gpu.device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some(PASSES[2].entry),
                layout: Some(&layout(2)),
                vertex: wgpu::VertexState {
                    module: &module,
                    entry_point: Some(PASSES[2].entry),
                    compilation_options: options(),
                    buffers: &[],
                },
                primitive: Default::default(),
                depth_stencil: None,
                multisample: Default::default(),
                fragment: Some(wgpu::FragmentState {
                    module: &module,
                    entry_point: Some(PASSES[2].also[0]),
                    compilation_options: options(),
                    targets: &[Some(colour), Some(params)],
                }),
                multiview_mask: None,
                cache: None,
            })
        });
        Self { layouts, pick, draw, cover }
    }

    fn patch(&self, ctx: &FrameContext<'_>, field: &GrassField) -> Patch {
        use wgpu::BufferUsages as U;
        let gpu = ctx.gpu;
        let bytes: &[u8] = bytemuck::cast_slice(&field.samples);
        let buffer = storage_buffer(gpu, "land with grass", bytes.len() as u64);
        gpu.queue.write_buffer(&buffer, 0, bytes);
        let uniform = uniform_buffer(gpu, "grass", size_of::<GpuField>() as u64);
        let draws = gpu.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("grass draws"),
            size: 48,
            usage: U::STORAGE | U::INDIRECT | U::COPY_DST | U::COPY_SRC,
            mapped_at_creation: false,
        });
        let bundles = storage_buffer(gpu, "bundles of grass", ROOM * 3 * 8);
        let view = ctx.targets.uniform.as_entire_binding();
        let (given, land) = (uniform.as_entire_binding(), buffer.as_entire_binding());
        let pick = [
            (0, view.clone()),
            (1, given.clone()),
            (2, land.clone()),
            (3, draws.as_entire_binding()),
            (4, bundles.as_entire_binding()),
        ];
        let depth = wgpu::BindingResource::TextureView(&ctx.targets.depth.view);
        let cover = [(0, view.clone()), (1, given.clone()), (2, land.clone()), (6, depth)];
        let draw = [(0, view), (1, given), (2, land), (5, bundles.as_entire_binding())];
        Patch {
            made_for: ctx.targets.generation(),
            samples: field.samples.clone(),
            land: buffer.clone(),
            pick: bind(gpu, PASSES[0].entry, &self.layouts[0], &pick),
            draw: bind(gpu, PASSES[1].entry, &self.layouts[1], &draw),
            cover: bind(gpu, PASSES[2].entry, &self.layouts[2], &cover),
            uniform,
            draws,
        }
    }
}

impl Grass {
    pub fn new(_gpu: &Gpu) -> Self {
        Self::default()
    }

    /// The pipelines, ahead of the first frame, if it has grass or `always`.
    pub fn make(&mut self, gpu: &Gpu, world: &RenderWorld3D, always: bool) {
        self.kit.prepare(always || world.grass.iter().any(|field| field.grows()), || Kit::new(gpu));
    }

    #[cfg(test)]
    pub fn is_made(&self) -> bool {
        self.kit.is_made()
    }

    pub fn is_making(&self) -> bool {
        self.kit.is_making()
    }

    /// Draws all fields over the G-buffer, the depth and the motion.
    pub fn record(&mut self, ctx: &mut FrameContext<'_>) {
        self.views.resize_with(crate::capture::view_slots(ctx), Vec::new);
        let patches = &mut self.views[ctx.view_index];
        // Light probes don't look at grass. It is no occluder to speak of, and it would be in the way of their faces.
        let fields: Vec<_> = ctx.world.grass.iter().filter(|field| field.grows() && !ctx.targets.capture).collect();
        patches.truncate(fields.len());
        if fields.is_empty() {
            return;
        }
        let Some(kit) = self.kit.get(ctx.gpu, Kit::new) else { return };
        for (at, field) in fields.iter().enumerate() {
            let fits = |p: &Patch| p.made_for == ctx.targets.generation() && p.samples.len() == field.samples.len();
            match patches.get_mut(at) {
                Some(patch) if fits(patch) => {
                    // Grass that is being painted is new many times a second.
                    if !Arc::ptr_eq(&patch.samples, &field.samples) {
                        ctx.gpu.queue.write_buffer(&patch.land, 0, bytemuck::cast_slice(&field.samples));
                        patch.samples = field.samples.clone();
                    }
                }
                Some(_) => patches[at] = kit.patch(ctx, field),
                None => patches.push(kit.patch(ctx, field)),
            }
            let patch = &patches[at];
            let given = GpuField::new(field, ctx.world.environment.sun_direction);
            ctx.gpu.queue.write_buffer(&patch.uniform, 0, bytemuck::bytes_of(&given));
            let args = BENDS.map(|bends| [BUNDLE * (bends * 2 + 1) * 3, 0, 0, 0]);
            ctx.gpu.queue.write_buffer(&patch.draws, 0, bytemuck::cast_slice(&args));
        }
        let mut pass = ctx
            .encoder
            .begin_compute_pass(&wgpu::ComputePassDescriptor { label: Some("grass in view"), timestamp_writes: None });
        pass.set_pipeline(&kit.pick);
        for (patch, field) in patches.iter().zip(&fields) {
            let tiles = (2 * field.reach.min(MOST_REACH).ceil() as u32 + 1).div_ceil(8);
            pass.set_bind_group(0, &patch.pick, &[]);
            pass.dispatch_workgroups(tiles, tiles, 1);
        }
        drop(pass);

        let t = &*ctx.targets;
        let load = |view| {
            let ops = wgpu::Operations { load: wgpu::LoadOp::Load, store: wgpu::StoreOp::Store };
            Some(wgpu::RenderPassColorAttachment { view, depth_slice: None, resolve_target: None, ops })
        };
        // Before the blades, which have a depth of their own.
        let mut pass = ctx.encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("ground under grass"),
            color_attachments: &[&t.gb_color.view, &t.gb_params.view].map(load),
            ..Default::default()
        });
        for patch in patches.iter() {
            pass.set_bind_group(0, &patch.cover, &[]);
            for part in &kit.cover {
                pass.set_pipeline(part);
                pass.draw(0..3, 0..1);
            }
        }
        drop(pass);
        let mut pass = ctx.encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("grass"),
            color_attachments: &[&t.gb_color.view, &t.gb_normal.view, &t.gb_params.view, &t.hdr.view, &t.motion.view].map(load),
            depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                view: &t.depth.view,
                depth_ops: Some(wgpu::Operations { load: wgpu::LoadOp::Load, store: wgpu::StoreOp::Store }),
                stencil_ops: None,
            }),
            ..Default::default()
        });
        for patch in patches.iter() {
            pass.set_bind_group(0, &patch.draw, &[]);
            for (detail, pipeline) in (0u64..).zip(&kit.draw) {
                pass.set_pipeline(pipeline);
                pass.draw_indirect(&patch.draws, detail * 16);
            }
        }
    }
}
