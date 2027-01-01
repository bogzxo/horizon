use bytemuck::{Pod, Zeroable};

use crate::{GraphicsDevice, GraphicsError, RenderTarget};

use super::{PostContext, PostEffect};

const SOFTEST_SCAN: f32 = -5.0;
const TUBE_FORMAT: horizon_gpu::TextureFormat = horizon_gpu::TextureFormat::Rgba8UnormSrgb;

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct ShrinkUniform {
    spread: [f32; 2],
    _pad: [f32; 2],
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct CrtUniform {
    resolution: [f32; 2],
    warp: [f32; 2],
    hard_scan: f32,
    hard_bloom: f32,
    hard_pix: f32,
    scan_mean: f32,
    bloom_norm: f32,
    max_bloom: f32,
    _pad: [f32; 2],
}

struct TubeTarget {
    size: [u32; 2],
    _texture: horizon_gpu::Texture,
    view: horizon_gpu::TextureView,
}

impl TubeTarget {
    fn new(gpu: &GraphicsDevice, width: u32, height: u32) -> Result<Self, GraphicsError> {
        gpu.check_size(width, height)?;
        let texture = gpu.device.create_texture(&horizon_gpu::TextureDescriptor {
            label: Some("Horizon CRT tube target"),
            size: horizon_gpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: horizon_gpu::TextureDimension::D2,
            format: TUBE_FORMAT,
            usage: horizon_gpu::TextureUsages::RENDER_ATTACHMENT | horizon_gpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
            texture_binding_view_dimension: None,
        });
        let view = texture.create_view(&Default::default());
        Ok(Self {
            size: [width, height],
            _texture: texture,
            view,
        })
    }
}

struct FullscreenPass {
    bind_group_layout: horizon_gpu::BindGroupLayout,
    pipeline: horizon_gpu::RenderPipeline,
    uniform: horizon_gpu::Buffer,
}

impl FullscreenPass {
    fn new(
        gpu: &GraphicsDevice,
        label: &str,
        wgsl: &str,
        target_format: horizon_gpu::TextureFormat,
        uniform_size: u64,
    ) -> Self {
        let shader = gpu
            .device
            .create_shader_module(horizon_gpu::ShaderModuleDescriptor {
                label: Some(label),
                source: horizon_gpu::ShaderSource::Wgsl(wgsl.into()),
            });
        let bind_group_layout =
            gpu.device
                .create_bind_group_layout(&horizon_gpu::BindGroupLayoutDescriptor {
                    label: Some(label),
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
                label: Some(label),
                bind_group_layouts: &[Some(&bind_group_layout)],
                immediate_size: 0,
            });
        let pipeline = gpu
            .device
            .create_render_pipeline(&horizon_gpu::RenderPipelineDescriptor {
                label: Some(label),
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
                        format: target_format,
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
        let uniform = gpu.device.create_buffer(&horizon_gpu::BufferDescriptor {
            label: Some(label),
            size: uniform_size,
            usage: horizon_gpu::BufferUsages::UNIFORM | horizon_gpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        Self {
            bind_group_layout,
            pipeline,
            uniform,
        }
    }

    fn draw(
        &self,
        gpu: &GraphicsDevice,
        encoder: &mut horizon_gpu::CommandEncoder,
        sampler: &horizon_gpu::Sampler,
        source: &horizon_gpu::TextureView,
        target: &horizon_gpu::TextureView,
        uniform_bytes: &[u8],
        label: &str,
    ) {
        gpu.queue.write_buffer(&self.uniform, 0, uniform_bytes);
        let bind_group = gpu.device.create_bind_group(&horizon_gpu::BindGroupDescriptor {
            label: Some(label),
            layout: &self.bind_group_layout,
            entries: &[
                horizon_gpu::BindGroupEntry {
                    binding: 0,
                    resource: horizon_gpu::BindingResource::TextureView(source),
                },
                horizon_gpu::BindGroupEntry {
                    binding: 1,
                    resource: horizon_gpu::BindingResource::Sampler(sampler),
                },
                horizon_gpu::BindGroupEntry {
                    binding: 2,
                    resource: self.uniform.as_entire_binding(),
                },
            ],
        });
        let mut pass = encoder.begin_render_pass(&horizon_gpu::RenderPassDescriptor {
            label: Some(label),
            color_attachments: &[Some(horizon_gpu::RenderPassColorAttachment {
                view: target,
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
        pass.set_pipeline(&self.pipeline);
        pass.set_bind_group(0, &bind_group, &[]);
        pass.draw(0..3, 0..1);
    }
}

struct CrtGpu {
    shrink: FullscreenPass,
    tube: FullscreenPass,
    sampler: horizon_gpu::Sampler,
}

impl CrtGpu {
    fn new(gpu: &GraphicsDevice, format: horizon_gpu::TextureFormat) -> Self {
        let shrink = FullscreenPass::new(
            gpu,
            "Horizon CRT shrink",
            include_str!("crt_shrink.wgsl"),
            TUBE_FORMAT,
            size_of::<ShrinkUniform>() as u64,
        );
        let tube = FullscreenPass::new(
            gpu,
            "Horizon CRT tube",
            include_str!("crt.wgsl"),
            format,
            size_of::<CrtUniform>() as u64,
        );
        let sampler = gpu.device.create_sampler(&horizon_gpu::SamplerDescriptor {
            label: Some("Horizon CRT sampler"),
            address_mode_u: horizon_gpu::AddressMode::ClampToEdge,
            address_mode_v: horizon_gpu::AddressMode::ClampToEdge,
            mag_filter: horizon_gpu::FilterMode::Linear,
            min_filter: horizon_gpu::FilterMode::Linear,
            ..Default::default()
        });
        Self {
            shrink,
            tube,
            sampler,
        }
    }
}

/// Cathode-ray tube post-processing effect with scanlines, horizontal dot bloom, and glass bulge.
pub struct CrtEffect {
    /// Logical pixels per tube dot (`1.0` = native dot size, `2.0` = chunky retro dots).
    pub pixel_size: f32,
    /// Optional explicit tube resolution in dots (`[width, height]`). Overrides `pixel_size`.
    pub resolution: Option<[u32; 2]>,
    /// Narrow scanline beam falloff (`-8.0` soft to `-16.0` sharp; clamped at `<= -5.0`).
    pub scanline_hardness: f32,
    /// Wide gap-filling bloom beam falloff (`-2.0` to `-4.0`).
    pub bloom_hardness: f32,
    /// Maximum share of missing line light carried by the wide beam (`0.0..=1.0`).
    pub max_bloom: f32,
    /// Horizontal dot separation falloff (`-2.0` soft to `-4.0` sharp).
    pub pixel_hardness: f32,
    /// Screen glass barrel warp (`[x, y]`; `[0.0, 0.0]` is flat).
    pub warp: [f32; 2],
    attachment: super::Attachment,
    gpu: Option<CrtGpu>,
    small: Option<TubeTarget>,
}

impl Default for CrtEffect {
    fn default() -> Self {
        Self::new()
    }
}

impl CrtEffect {
    /// Creates a CRT effect with Horizon's default aperture/beam tuning and no eager GPU allocation.
    pub fn new() -> Self {
        Self {
            pixel_size: 1.0,
            resolution: None,
            scanline_hardness: -12.0,
            bloom_hardness: -3.0,
            max_bloom: 1.0,
            pixel_hardness: -3.0,
            warp: [1.0 / 32.0, 1.0 / 24.0],
            attachment: Default::default(),
            gpu: None,
            small: None,
        }
    }

    pub fn with_pixel_size(mut self, pixel_size: f32) -> Self {
        self.pixel_size = pixel_size;
        self
    }

    pub fn with_resolution(mut self, width: u32, height: u32) -> Self {
        self.resolution = Some([width.max(1), height.max(1)]);
        self
    }

    pub fn with_scanline_hardness(mut self, hardness: f32) -> Self {
        self.scanline_hardness = hardness;
        self
    }

    pub fn with_bloom_hardness(mut self, hardness: f32) -> Self {
        self.bloom_hardness = hardness;
        self
    }

    pub fn with_max_bloom(mut self, max_bloom: f32) -> Self {
        self.max_bloom = max_bloom;
        self
    }

    pub fn with_pixel_hardness(mut self, hardness: f32) -> Self {
        self.pixel_hardness = hardness;
        self
    }

    pub fn with_warp(mut self, warp: [f32; 2]) -> Self {
        self.warp = warp;
        self
    }

    /// Initializes GPU pipelines and sampler on demand.
    pub fn prepare(&mut self, gpu: &GraphicsDevice) {
        self.prepare_for(gpu, RenderTarget::FORMAT);
    }
    fn prepare_for(&mut self, gpu: &GraphicsDevice, format: horizon_gpu::TextureFormat) {
        if self.attachment.changed(gpu, format) {
            self.gpu = None;
            self.small = None;
        }
        if self.gpu.is_none() {
            self.gpu = Some(CrtGpu::new(gpu, format));
        }
    }

    /// Computes the active tube dot resolution for a given logical picture size.
    pub fn resolve_resolution(&self, logical_size: [u32; 2]) -> [u32; 2] {
        let fallback_w = logical_size[0].max(1) as f32;
        let fallback_h = logical_size[1].max(1) as f32;
        if let Some([rw, rh]) = self.resolution {
            return [rw.max(1), rh.max(1)];
        }
        let px = if self.pixel_size.is_finite() {
            self.pixel_size.max(1.0)
        } else {
            1.0
        };
        // C# `MathF.Round` rounds halves to even, `f32::round` away from zero. An odd logical
        // size over a pixel size of two (1601 / 2) must land on the same dot count.
        let w = (fallback_w / px).round_ties_even().max(1.0) as u32;
        let h = (fallback_h / px).round_ties_even().max(1.0) as u32;
        [w, h]
    }
}

fn sanitize_finite(value: f32, fallback: f32) -> f32 {
    if value.is_finite() { value } else { fallback }
}

fn beam_mean(hardness: f32) -> f32 {
    (std::f32::consts::PI / (-hardness * 2.0_f32.ln())).sqrt()
}

fn spread_of(ratio: f32) -> f32 {
    if ratio <= 2.0 {
        (ratio - 1.0).max(0.0) * 0.5
    } else {
        ratio * 0.25
    }
}

impl PostEffect for CrtEffect {
    fn render(&mut self, ctx: &PostContext<'_>) -> Result<(), GraphicsError> {
        self.prepare_for(ctx.gpu, ctx.output.format());

        let logical = if ctx.logical_size[0] > 0 && ctx.logical_size[1] > 0 {
            ctx.logical_size
        } else {
            [ctx.source_size[0].max(1), ctx.source_size[1].max(1)]
        };
        let [tw, th] = self.resolve_resolution(logical);

        if self.small.as_ref().is_none_or(|t| t.size != [tw, th]) {
            self.small = Some(TubeTarget::new(ctx.gpu, tw, th)?);
        }

        let gpu_res = self.gpu.as_ref().expect("CrtGpu initialized above");
        let small = self.small.as_ref().expect("TubeTarget initialized above");

        let src_w = ctx.source_size[0].max(1) as f32;
        let src_h = ctx.source_size[1].max(1) as f32;
        let res_w = tw as f32;
        let res_h = th as f32;
        let shrink_params = ShrinkUniform {
            spread: [
                spread_of(src_w / res_w) / src_w,
                spread_of(src_h / res_h) / src_h,
            ],
            _pad: [0.0; 2],
        };

        let hard_scan = sanitize_finite(self.scanline_hardness, -12.0).min(SOFTEST_SCAN);
        let hard_bloom = sanitize_finite(self.bloom_hardness, -3.0).min(-0.01);
        let hard_pix = sanitize_finite(self.pixel_hardness, -3.0).min(-0.01);
        let max_bloom = sanitize_finite(self.max_bloom, 1.0).clamp(0.0, 1.0);
        let warp = [
            sanitize_finite(self.warp[0], 1.0 / 32.0).clamp(-0.5, 0.5),
            sanitize_finite(self.warp[1], 1.0 / 24.0).clamp(-0.5, 0.5),
        ];

        let crt_params = CrtUniform {
            resolution: [res_w, res_h],
            warp,
            hard_scan,
            hard_bloom,
            hard_pix,
            scan_mean: beam_mean(hard_scan),
            bloom_norm: 1.0 / beam_mean(hard_bloom),
            max_bloom,
            _pad: [0.0; 2],
        };

        let mut encoder = ctx.gpu.encoder("Horizon CRT");
        gpu_res.shrink.draw(
            ctx.gpu,
            &mut encoder,
            &gpu_res.sampler,
            ctx.source.view(),
            &small.view,
            bytemuck::bytes_of(&shrink_params),
            "Horizon CRT shrink",
        );
        gpu_res.tube.draw(
            ctx.gpu,
            &mut encoder,
            &gpu_res.sampler,
            &small.view,
            ctx.output.view(),
            bytemuck::bytes_of(&crt_params),
            "Horizon CRT tube",
        );
        ctx.gpu.submit(encoder);
        Ok(())
    }
}
