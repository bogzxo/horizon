//! The provider sees native-resolution motion and reversed depth. All
//! post-lens work, including UI composition, sees the output resolution.
use super::*;
use crate::{MetalFxMode, Reconstruction3D, resources::ViewResources, view::view_projection};
use glam::{Mat4, Vec2, Vec3};
use horizon_gpu::{self as gpu, ReconstructionCamera, TextureFormat as F};

pub(super) const GUIDES: PassDesc =
    PassDesc::inferred("screen", &["capture_guides", "capture_separate"], &[include_str!("guides.wgsl")]);
pub(super) const CONVERT: PassDesc =
    PassDesc::inferred("screen", &["convert", "fallback"], &[include_str!("reconstruct.wgsl")]);

pub(super) struct Reconstruct {
    pub output: Target,
    temporal: Option<Box<Temporal>>,
    spatial: Option<Box<[Draw; 2]>>,
    scaler: Option<gpu::VideoResult<gpu::MetalFxScaler>>,
    guides: Option<Box<Guides>>,
}

struct Temporal {
    depth: Target,
    motion: Target,
    inputs: Draw,
    fallback: Draw,
}

/// Kept only while the active view uses neural ray reconstruction.
/// A cleared miss image covers the first frame before the TLAS is ready,
/// or a diffuse-only scene with no specular rays.
struct Guides {
    input: Draw,
    diffuse: Target,
    specular: Target,
    surface: Target,
    roughness: Option<Target>,
    misses: Option<Target>,
    captured: u32,
}

impl Guides {
    fn new(ctx: &FrameContext<'_>, table: &gpu::TextureView, linear: &gpu::Sampler) -> Self {
        use BindingResource::{Sampler, TextureView as Texture};
        let device = ctx.gpu;
        let t = &*ctx.targets;
        let target = |name| Target::new(device, name, t.size, 1, F::Rgba16Float, TextureUsages::RENDER_ATTACHMENT);
        let shader = device.device.create_shader_module(GUIDES.module());
        let separate = matches!(t.resolution.mode, Reconstruction3D::MetalFx(MetalFxMode::Denoised, _));
        let input = Draw::new(
            device,
            &shader,
            if separate { "capture_separate" } else { "capture_guides" },
            if separate {
                &[F::Rgba16Float, F::Rgba16Float, F::Rgba16Float, F::R16Float]
            } else {
                &[F::Rgba16Float; 3]
            },
            &[
                (0, t.uniform.as_entire_binding()),
                (1, Texture(&t.depth.view)),
                (2, Texture(&t.gb_color.view)),
                (3, Texture(&t.gb_normal.view)),
                (4, Texture(&t.gb_params.view)),
                (5, Texture(table)),
                (6, Sampler(linear)),
            ],
        );
        Self {
            input,
            diffuse: target("Diffuse albedo"),
            specular: target("Specular albedo"),
            surface: target("Normal and roughness"),
            roughness: separate
                .then(|| Target::new(device, "Roughness", t.size, 1, F::R16Float, TextureUsages::RENDER_ATTACHMENT)),
            misses: None,
            captured: ctx.frame,
        }
    }

    fn capture(&mut self, ctx: &mut FrameContext<'_>) {
        self.captured = ctx.frame;
        if let Some(roughness) = &self.roughness {
            self.input.draw(
                &mut ctx.encoder,
                [&self.diffuse, &self.specular, &self.surface, roughness],
                "Ray reconstruction guides",
            );
        } else {
            self.input.draw(
                &mut ctx.encoder,
                [&self.diffuse, &self.specular, &self.surface],
                "Ray reconstruction guides",
            );
        }
        if ctx.targets.specular_hit.is_none() && self.misses.is_none() {
            let blank = Target::new(
                ctx.gpu,
                "No specular hit",
                ctx.targets.size,
                1,
                F::R32Float,
                TextureUsages::RENDER_ATTACHMENT,
            );
            drop(ctx.encoder.begin_render_pass(&gpu::RenderPassDescriptor {
                label: Some("Clear specular misses"),
                color_attachments: &[Some(gpu::RenderPassColorAttachment {
                    view: &blank.view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: gpu::Operations {
                        load: gpu::LoadOp::Clear(gpu::Color::TRANSPARENT),
                        store: gpu::StoreOp::Store,
                    },
                })],
                ..Default::default()
            }));
            self.misses = Some(blank);
        } else if ctx.targets.specular_hit.is_some() {
            self.misses = None;
        }
    }

    fn inputs<'a>(&'a self, frame: u32, t: &'a ViewResources) -> Option<gpu::RayGuides<'a>> {
        if self.captured != frame {
            return None;
        }
        let distance =
            t.specular_hit.as_ref().map(|v| v.texture()).or_else(|| self.misses.as_ref().map(|t| &t.texture))?;
        Some(gpu::RayGuides {
            diffuse_albedo: &self.diffuse.texture,
            specular_albedo: &self.specular.texture,
            normal_roughness: &self.surface.texture,
            specular_hit_distance: distance,
        })
    }
}

struct Draw {
    pipeline: gpu::RenderPipeline,
    group: gpu::BindGroup,
}

impl Draw {
    fn new(
        gpu: &Gpu,
        shader: &gpu::ShaderModule,
        entry: &str,
        formats: &[F],
        resources: &[(u32, BindingResource<'_>)],
    ) -> Self {
        let targets = formats.iter().map(|&format| Some(format.into())).collect::<Vec<_>>();
        let pipeline = gpu.device.create_render_pipeline(&gpu::RenderPipelineDescriptor {
            label: Some(entry),
            layout: None,
            vertex: gpu::VertexState {
                module: shader,
                entry_point: Some("screen"),
                compilation_options: Default::default(),
                buffers: &[],
            },
            fragment: Some(gpu::FragmentState {
                module: shader,
                entry_point: Some(entry),
                compilation_options: Default::default(),
                targets: &targets,
            }),
            primitive: Default::default(),
            depth_stencil: None,
            multisample: Default::default(),
            multiview_mask: None,
            cache: horizon_graphics::pipeline_store::of(&gpu.device).cache(),
        });
        let group = bind(gpu, entry, &pipeline.get_bind_group_layout(0), resources);
        Self { pipeline, group }
    }

    fn draw<const N: usize>(&self, encoder: &mut gpu::CommandEncoder, targets: [&Target; N], name: &str) {
        let colors = targets.map(|t| {
            Some(gpu::RenderPassColorAttachment {
                view: &t.view,
                depth_slice: None,
                resolve_target: None,
                ops: gpu::Operations { load: gpu::LoadOp::Clear(gpu::Color::TRANSPARENT), store: gpu::StoreOp::Store },
            })
        });
        let mut pass = encoder.begin_render_pass(&gpu::RenderPassDescriptor {
            label: Some(name),
            color_attachments: &colors,
            ..Default::default()
        });
        pass.set_pipeline(&self.pipeline);
        pass.set_bind_group(0, &self.group, &[]);
        pass.draw(0..3, 0..1);
    }
}

impl Reconstruct {
    pub fn new(gpu: &Gpu, targets: &ViewResources, linear: &gpu::Sampler, history: Option<&[Target; 2]>) -> Self {
        use BindingResource::{Sampler, TextureView as Texture};
        let raster = TextureUsages::RENDER_ATTACHMENT;
        let output = Target::new(
            gpu,
            "Reconstructed HDR",
            targets.resolution.output,
            1,
            HDR_FORMAT,
            raster | TextureUsages::STORAGE_BINDING,
        );
        let scaler = match targets.resolution.mode {
            Reconstruction3D::MetalFx(mode, _) => {
                Some(gpu.device.create_metal_fx(mode, targets.size, targets.resolution.output))
            }
            _ => None,
        };
        let shader = gpu.device.create_shader_module(CONVERT.module());
        let fallback = |source: &Target| {
            Draw::new(gpu, &shader, "fallback", &[HDR_FORMAT], &[(2, Texture(&source.view)), (3, Sampler(linear))])
        };
        let (temporal, spatial) = if let Some(h) = history {
            (None, Some(Box::new(h.each_ref().map(fallback))))
        } else {
            let depth = Target::new(gpu, "Reversed depth", targets.size, 1, F::R32Float, raster);
            let motion = Target::new(gpu, "Reconstruction motion", targets.size, 1, F::Rg16Float, raster);
            let inputs = Draw::new(
                gpu,
                &shader,
                "convert",
                &[F::R32Float, F::Rg16Float],
                &[(0, Texture(&targets.depth.view)), (1, Texture(&targets.motion.view))],
            );
            (Some(Box::new(Temporal { depth, motion, inputs, fallback: fallback(&targets.hdr) })), None)
        };
        Self { temporal, spatial, output, scaler, guides: None }
    }

    pub fn capture(&mut self, ctx: &mut FrameContext<'_>, table: &gpu::TextureView, linear: &gpu::Sampler) {
        self.guides.get_or_insert_with(|| Box::new(Guides::new(ctx, table, linear))).capture(ctx);
    }

    fn scaler(&self) -> gpu::VideoResult<&gpu::MetalFxScaler> {
        self.scaler.as_ref().ok_or(gpu::VideoError::InvalidInput)?.as_ref().map_err(|e| *e)
    }

    fn finish(&self, ctx: &mut FrameContext<'_>, fallback: &Draw, evaluation: gpu::VideoResult<gpu::Evaluation>) {
        if evaluation.is_err() {
            fallback.draw(&mut ctx.encoder, [&self.output], "Invalid reconstruction inputs");
        }
        ctx.targets.evaluation = Some(evaluation);
        ctx.targets.last = Some((ctx.frame, self.output.view.clone()));
    }

    pub fn after_taa(&self, ctx: &mut FrameContext<'_>, history: &[Target; 2], written: usize) {
        let Some(draws) = &self.spatial else { return };
        let draw = &draws[written];
        let mut fallback = ctx.gpu.device.create_command_encoder(&Default::default());
        draw.draw(&mut fallback, [&self.output], "Spatial scaling fallback");
        let color = &history[written].texture;
        let output = &self.output.texture;
        let evaluation = if matches!(ctx.targets.resolution.mode, Reconstruction3D::Nis(_)) {
            let inputs = gpu::NisFrame {
                frame: ctx.targets.video.0.unwrap_or(ctx.frame),
                view: ctx.view_index as u32,
                input: color,
                output,
                sharpness: ctx.view.settings.enhancements.sharpness.clamp(0., 1.),
            };
            ctx.encoder.nvidia_image_scaling(inputs, fallback.finish())
        } else {
            let inputs = gpu::MetalFxFrame { color, output, temporal: None };
            self.scaler().and_then(|s| ctx.encoder.metal_fx(s, inputs, fallback.finish()))
        };
        self.finish(ctx, draw, evaluation);
    }

    pub fn record(&self, ctx: &mut FrameContext<'_>, reset: bool) {
        let Some(t) = &self.temporal else { return };
        t.inputs.draw(&mut ctx.encoder, [&t.depth, &t.motion], "Depth and motion");
        let mut fallback = ctx.gpu.device.create_command_encoder(&Default::default());
        t.fallback.draw(&mut fallback, [&self.output], "Reconstruction fallback");
        let options = ctx.targets.resolution.dlss;
        let evaluation = match ctx.targets.resolution.mode {
            Reconstruction3D::Native | Reconstruction3D::Nis(_) => return,
            Reconstruction3D::MetalFx(_, _) => self.scaler().and_then(|s| {
                let [w, h] = ctx.targets.size;
                let jitter_pixels = (ctx.targets.jitter_ndc * Vec2::new(-(w as f32), h as f32) * 0.5).to_array();
                if ctx.targets.video.1
                    && let crate::Projection3D::Perspective { fov } = ctx.view.camera.projection
                {
                    ctx.targets.interpolation = Some(gpu::MetalFxMotion {
                        scaler: s.clone(),
                        depth: t.depth.texture.clone(),
                        motion: t.motion.texture.clone(),
                        jitter_pixels,
                        near: ctx.view.camera.near,
                        vertical_degrees: fov,
                        reset,
                    });
                }
                let denoise = self
                    .guides
                    .as_ref()
                    .and_then(|g| Some((g.inputs(ctx.frame, ctx.targets)?, &g.roughness.as_ref()?.texture)));
                let request = gpu::MetalFxFrame {
                    color: &ctx.targets.hdr.texture,
                    output: &self.output.texture,
                    temporal: Some(gpu::MetalFxTemporal {
                        depth: &t.depth.texture,
                        motion: &t.motion.texture,
                        jitter_pixels,
                        reset,
                        denoise,
                    }),
                };
                ctx.encoder.metal_fx(s, request, fallback.finish())
            }),
            Reconstruction3D::Dlss(mode) => {
                let request = gpu::DlssFrame {
                    frame: ctx.targets.video.0.unwrap_or(ctx.frame),
                    view: ctx.view_index as u32,
                    mode: mode.mode(),
                    camera: camera(ctx.view, ctx.targets.size, ctx.targets.jitter_ndc, reset),
                    color: &ctx.targets.hdr.texture,
                    depth: &t.depth.texture,
                    motion: &t.motion.texture,
                    output: &self.output.texture,
                    for_generation: ctx.targets.video.1,
                };
                if options.ray_reconstruction {
                    if let Some(inputs) = self.guides.as_ref().and_then(|g| g.inputs(ctx.frame, ctx.targets)) {
                        ctx.encoder.dlss_ray_reconstruction(request, inputs, options.ray_model, fallback.finish())
                    } else {
                        Err(gpu::VideoError::InvalidInput)
                    }
                } else {
                    ctx.encoder.dlss_with_model(request, options.model, fallback.finish())
                }
            }
        };
        self.finish(ctx, &t.fallback, evaluation);
    }
}

fn camera(view: &View3D, [w, h]: [u32; 2], jitter: Vec2, reset: bool) -> ReconstructionCamera {
    let c = &view.camera;
    let aspect = w as f32 / h as f32;
    let rotation = Mat4::from_quat(c.rotation);
    let current = view_projection(c, aspect, Vec2::ZERO);
    let projection = current * rotation;
    let previous = if reset {
        Mat4::IDENTITY
    } else {
        view_projection(&view.previous, aspect, Vec2::ZERO)
            * Mat4::from_translation(c.position - view.previous.position)
            * current.inverse()
    };
    let (vertical_fov, orthographic) = match c.projection {
        Projection3D::Perspective { fov } => (fov.to_radians(), 0),
        Projection3D::Orthographic { .. } => (std::f32::consts::FRAC_PI_2, 1),
    };
    ReconstructionCamera {
        view_to_clip: projection.to_cols_array_2d(),
        clip_to_view: projection.inverse().to_cols_array_2d(),
        clip_to_previous: previous.to_cols_array_2d(),
        previous_to_clip: previous.inverse().to_cols_array_2d(),
        // The projection translates geometry. A sample at a fixed pixel
        // therefore moves in the opposite direction, with screen Y down.
        jitter_pixels: (jitter * Vec2::new(-(w as f32), h as f32) * 0.5).to_array(),
        motion_scale: [1.; 2],
        position: c.position.to_array(),
        right: (c.rotation * Vec3::X).to_array(),
        up: (c.rotation * Vec3::Y).to_array(),
        forward: (c.rotation * Vec3::NEG_Z).to_array(),
        near: c.near,
        far: ORTHO_FAR,
        vertical_fov,
        aspect,
        reset: reset.into(),
        orthographic,
    }
}
