use bytemuck::{Pod, Zeroable};

use crate::{Color, GraphicsDevice, GraphicsError, RenderTarget};

use super::{PostContext, PostEffect};

/// Configuration for [`TintVignetteEffect`].
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TintVignetteParams {
    /// Multiplicative tint color (`Color::WHITE` leaves colors unchanged; alpha controls weight).
    pub tint: Color,
    /// Fullscreen fade/wash overlay (`Color::TRANSPARENT` leaves scene and alpha untouched).
    pub overlay: Color,
    /// Vignette edge target color (`Color::BLACK` by default; alpha scales edge darkening).
    pub vignette_color: Color,
    /// Vignette strength in `0.0..=1.0` (`0.0` disables the vignette).
    pub vignette_intensity: f32,
    /// Normalized inner radius where the vignette begins (`>= 0.0`).
    pub vignette_radius: f32,
    /// Width of the smooth transition beyond `vignette_radius` (`> 0.0`).
    pub vignette_softness: f32,
    /// Aspect-ratio compensation (`0.0` = viewport oval, `1.0` = isotropic circle).
    pub vignette_roundness: f32,
    /// Normalized UV center of the vignette (`[0.5, 0.5]` is screen center).
    pub vignette_center: [f32; 2],
    /// Linear brightness multiplier applied before vignette (`1.0` = unchanged).
    pub brightness: f32,
    /// Saturation multiplier applied before vignette (`1.0` = unchanged, `0.0` = grayscale).
    pub saturation: f32,
}

impl Default for TintVignetteParams {
    fn default() -> Self {
        Self {
            tint: Color::WHITE,
            overlay: Color::TRANSPARENT,
            vignette_color: Color::BLACK,
            vignette_intensity: 0.35,
            vignette_radius: 0.65,
            vignette_softness: 0.65,
            vignette_roundness: 1.0,
            vignette_center: [0.5, 0.5],
            brightness: 1.0,
            saturation: 1.0,
        }
    }
}

impl TintVignetteParams {
    /// Neutral identity parameters that pass the input frame through unchanged.
    pub fn identity() -> Self {
        Self {
            vignette_intensity: 0.0,
            ..Self::default()
        }
    }

    pub fn with_tint(mut self, tint: Color) -> Self {
        self.tint = tint;
        self
    }

    pub fn with_overlay(mut self, overlay: Color) -> Self {
        self.overlay = overlay;
        self
    }

    pub fn with_vignette_color(mut self, color: Color) -> Self {
        self.vignette_color = color;
        self
    }

    pub fn with_vignette_intensity(mut self, intensity: f32) -> Self {
        self.vignette_intensity = intensity;
        self
    }

    pub fn with_vignette_radius(mut self, radius: f32) -> Self {
        self.vignette_radius = radius;
        self
    }

    pub fn with_vignette_softness(mut self, softness: f32) -> Self {
        self.vignette_softness = softness;
        self
    }

    pub fn with_vignette_roundness(mut self, roundness: f32) -> Self {
        self.vignette_roundness = roundness;
        self
    }

    pub fn with_vignette_center(mut self, center: [f32; 2]) -> Self {
        self.vignette_center = center;
        self
    }

    pub fn with_brightness(mut self, brightness: f32) -> Self {
        self.brightness = brightness;
        self
    }

    pub fn with_saturation(mut self, saturation: f32) -> Self {
        self.saturation = saturation;
        self
    }
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct TintVignetteUniform {
    tint_rgba: [f32; 4],
    overlay_rgba: [f32; 4],
    vignette_rgba: [f32; 4],
    vignette_center: [f32; 2],
    aspect_scale: [f32; 2],
    vignette_intensity: f32,
    vignette_radius: f32,
    vignette_softness: f32,
    brightness: f32,
    saturation: f32,
    _pad: [f32; 3],
}

struct TintVignetteGpu {
    bind_group_layout: horizon_gpu::BindGroupLayout,
    pipeline: horizon_gpu::RenderPipeline,
    sampler: horizon_gpu::Sampler,
    uniform: horizon_gpu::Buffer,
}

impl TintVignetteGpu {
    fn new(gpu: &GraphicsDevice, format: horizon_gpu::TextureFormat) -> Self {
        let shader = gpu
            .device
            .create_shader_module(horizon_gpu::ShaderModuleDescriptor {
                label: Some("Horizon tint vignette"),
                source: horizon_gpu::ShaderSource::Wgsl(include_str!("tint_vignette.wgsl").into()),
            });
        let bind_group_layout =
            gpu.device
                .create_bind_group_layout(&horizon_gpu::BindGroupLayoutDescriptor {
                    label: Some("Horizon tint vignette"),
                    entries: &[
                        horizon_gpu::BindGroupLayoutEntry {
                            binding: 0,
                            visibility: horizon_gpu::ShaderStages::FRAGMENT,
                            ty: horizon_gpu::BindingType::Texture {
                                sample_type: horizon_gpu::TextureSampleType::Float { filterable: true },
                                view_dimension: horizon_gpu::TextureViewDimension::D2,
                                multisampled: false,
                            },
                            count: None,
                        },
                        horizon_gpu::BindGroupLayoutEntry {
                            binding: 1,
                            visibility: horizon_gpu::ShaderStages::FRAGMENT,
                            ty: horizon_gpu::BindingType::Sampler(horizon_gpu::SamplerBindingType::Filtering),
                            count: None,
                        },
                        horizon_gpu::BindGroupLayoutEntry {
                            binding: 2,
                            visibility: horizon_gpu::ShaderStages::FRAGMENT,
                            ty: horizon_gpu::BindingType::Buffer {
                                ty: horizon_gpu::BufferBindingType::Uniform,
                                has_dynamic_offset: false,
                                min_binding_size: None,
                            },
                            count: None,
                        },
                    ],
                });
        let layout = gpu
            .device
            .create_pipeline_layout(&horizon_gpu::PipelineLayoutDescriptor {
                label: Some("Horizon tint vignette"),
                bind_group_layouts: &[Some(&bind_group_layout)],
                immediate_size: 0,
            });
        let pipeline = gpu
            .device
            .create_render_pipeline(&horizon_gpu::RenderPipelineDescriptor {
                label: Some("Horizon tint vignette"),
                layout: Some(&layout),
                vertex: horizon_gpu::VertexState {
                    module: &shader,
                    entry_point: Some("vs_main"),
                    compilation_options: horizon_gpu::PipelineCompilationOptions::default(),
                    buffers: &[],
                },
                fragment: Some(horizon_gpu::FragmentState {
                    module: &shader,
                    entry_point: Some("fs_main"),
                    compilation_options: horizon_gpu::PipelineCompilationOptions::default(),
                    targets: &[Some(horizon_gpu::ColorTargetState {
                        format: format,
                        blend: None,
                        write_mask: horizon_gpu::ColorWrites::ALL,
                    })],
                }),
                primitive: horizon_gpu::PrimitiveState::default(),
                depth_stencil: None,
                multisample: horizon_gpu::MultisampleState::default(),
                multiview_mask: None,
                cache: crate::pipeline_store::of(&gpu.device).cache(),
            });
        let sampler = gpu.device.create_sampler(&horizon_gpu::SamplerDescriptor {
            label: Some("Horizon tint vignette sampler"),
            address_mode_u: horizon_gpu::AddressMode::ClampToEdge,
            address_mode_v: horizon_gpu::AddressMode::ClampToEdge,
            mag_filter: horizon_gpu::FilterMode::Linear,
            min_filter: horizon_gpu::FilterMode::Linear,
            ..Default::default()
        });
        let uniform = gpu.device.create_buffer(&horizon_gpu::BufferDescriptor {
            label: Some("Horizon tint vignette params"),
            size: size_of::<TintVignetteUniform>() as u64,
            usage: horizon_gpu::BufferUsages::UNIFORM | horizon_gpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        Self {
            bind_group_layout,
            pipeline,
            sampler,
            uniform,
        }
    }
}

/// Resolution-aware tint, overlay fade, grading, and radial vignette post-processing effect.
#[derive(Default)]
pub struct TintVignetteEffect {
    pub params: TintVignetteParams,
    attachment: super::Attachment,
    gpu: Option<TintVignetteGpu>,
}

impl TintVignetteEffect {
    pub fn new(params: TintVignetteParams) -> Self {
        Self {
            params,
            attachment: Default::default(),
            gpu: None,
        }
    }

    pub fn with_params(mut self, params: TintVignetteParams) -> Self {
        self.params = params;
        self
    }

    /// Initializes GPU pipeline and uniform resources on demand.
    pub fn prepare(&mut self, gpu: &GraphicsDevice) {
        self.prepare_for(gpu, RenderTarget::FORMAT);
    }
    fn prepare_for(&mut self, gpu: &GraphicsDevice, format: horizon_gpu::TextureFormat) {
        if self.attachment.changed(gpu, format) {
            self.gpu = None;
        }
        if self.gpu.is_none() {
            self.gpu = Some(TintVignetteGpu::new(gpu, format));
        }
    }
}

fn sanitize(value: f32, fallback: f32) -> f32 {
    if value.is_finite() { value } else { fallback }
}

fn sanitize_linear_rgba(color: Color, fallback: Color) -> [f32; 4] {
    let safe = Color::rgba(
        sanitize(color.r, fallback.r).max(0.0),
        sanitize(color.g, fallback.g).max(0.0),
        sanitize(color.b, fallback.b).max(0.0),
        sanitize(color.a, fallback.a).clamp(0.0, 1.0),
    );
    safe.linear().to_array()
}

impl PostEffect for TintVignetteEffect {
    fn render(&mut self, ctx: &PostContext<'_>) -> Result<(), GraphicsError> {
        self.prepare_for(ctx.gpu, ctx.output.format());
        let gpu_res = self
            .gpu
            .as_ref()
            .expect("TintVignetteGpu initialized above");

        let [w, h] = if ctx.logical_size[0] > 0 && ctx.logical_size[1] > 0 {
            [ctx.logical_size[0] as f32, ctx.logical_size[1] as f32]
        } else {
            [
                ctx.output_size[0].max(1) as f32,
                ctx.output_size[1].max(1) as f32,
            ]
        };
        let aspect = (w / h.max(1.0)).max(1e-4);
        let roundness = sanitize(self.params.vignette_roundness, 1.0).clamp(0.0, 1.0);
        let aspect_scale = [
            1.0 + (aspect.max(1.0) - 1.0) * roundness,
            1.0 + ((1.0 / aspect).max(1.0) - 1.0) * roundness,
        ];

        let uniform = TintVignetteUniform {
            tint_rgba: sanitize_linear_rgba(self.params.tint, Color::WHITE),
            overlay_rgba: sanitize_linear_rgba(self.params.overlay, Color::TRANSPARENT),
            vignette_rgba: sanitize_linear_rgba(self.params.vignette_color, Color::BLACK),
            vignette_center: [
                sanitize(self.params.vignette_center[0], 0.5),
                sanitize(self.params.vignette_center[1], 0.5),
            ],
            aspect_scale,
            vignette_intensity: sanitize(self.params.vignette_intensity, 0.35).clamp(0.0, 1.0),
            vignette_radius: sanitize(self.params.vignette_radius, 0.65).max(0.0),
            vignette_softness: sanitize(self.params.vignette_softness, 0.65).max(1e-4),
            brightness: sanitize(self.params.brightness, 1.0).max(0.0),
            saturation: sanitize(self.params.saturation, 1.0).max(0.0),
            _pad: [0.0; 3],
        };

        ctx.gpu
            .queue
            .write_buffer(&gpu_res.uniform, 0, bytemuck::bytes_of(&uniform));
        let bind_group = ctx
            .gpu
            .device
            .create_bind_group(&horizon_gpu::BindGroupDescriptor {
                label: Some("Horizon tint vignette"),
                layout: &gpu_res.bind_group_layout,
                entries: &[
                    horizon_gpu::BindGroupEntry {
                        binding: 0,
                        resource: horizon_gpu::BindingResource::TextureView(ctx.source.view()),
                    },
                    horizon_gpu::BindGroupEntry {
                        binding: 1,
                        resource: horizon_gpu::BindingResource::Sampler(&gpu_res.sampler),
                    },
                    horizon_gpu::BindGroupEntry {
                        binding: 2,
                        resource: gpu_res.uniform.as_entire_binding(),
                    },
                ],
            });

        let mut encoder = ctx.gpu.encoder("Horizon tint vignette");
        {
            let mut pass = encoder.begin_render_pass(&horizon_gpu::RenderPassDescriptor {
                label: Some("Horizon tint vignette"),
                color_attachments: &[Some(horizon_gpu::RenderPassColorAttachment {
                    view: ctx.output.view(),
                    depth_slice: None,
                    resolve_target: None,
                    ops: horizon_gpu::Operations {
                        load: horizon_gpu::LoadOp::Clear(horizon_gpu::Color::TRANSPARENT),
                        store: horizon_gpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            pass.set_pipeline(&gpu_res.pipeline);
            pass.set_bind_group(0, &bind_group, &[]);
            pass.draw(0..3, 0..1);
        }
        ctx.gpu.submit(encoder);
        Ok(())
    }
}
