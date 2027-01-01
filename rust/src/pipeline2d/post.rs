use super::composite::words_to_bytes;
use super::pool::TargetPool;
use glam::Vec2;
use horizon_core::Color;
use horizon_graphics::effects::{
    EffectTargets, PostContext as GraphicsPostContext, PostEffect as GraphicsPostEffect, run_chain,
};
use horizon_graphics::{GraphicsDevice, GraphicsError, RenderTarget};

/// Context passed to [`BeforeResolveHook`] and [`PostPass2D`] callbacks.
#[derive(Clone, Copy, Debug)]
pub struct PostContext {
    pub target_size: [u32; 2],
    pub output_size: [u32; 2],
    pub logical_size: Vec2,
    pub scale_factor: f32,
    pub dt: f32,
    pub time: f64,
}

/// Optional callback invoked on `OffscreenFancy` and `DeferredFancy` right before post-processing and resolve.
pub type BeforeResolveHook =
    Box<dyn FnMut(&GraphicsDevice, &RenderTarget, &PostContext) -> Result<(), GraphicsError> + Send>;

/// Offscreen post-processing pass executed in order on `OffscreenFancy` and `DeferredFancy`. It is `Send` because the renderer may
/// have a thread of its own, except in a browser, where GPU objects belong to one thread.
pub trait PostPass2D: horizon_gpu::WasmNotSend {
    fn name(&self) -> &str;

    fn enabled(&self) -> bool {
        true
    }

    fn apply(
        &mut self,
        gpu: &GraphicsDevice,
        input: &RenderTarget,
        output: &RenderTarget,
        ctx: &PostContext,
    ) -> Result<(), GraphicsError>;
}

/// Adapter connecting any [`horizon_graphics::effects::PostEffect`] into [`PostProcessor2D`].
pub struct GraphicsEffectPass<E> {
    pub name: String,
    pub enabled: bool,
    pub effect: E,
}

impl<E> GraphicsEffectPass<E> {
    pub fn new(name: impl Into<String>, effect: E) -> Self {
        Self {
            name: name.into(),
            enabled: true,
            effect,
        }
    }
}

impl<E: GraphicsPostEffect + horizon_gpu::WasmNotSend> PostPass2D for GraphicsEffectPass<E> {
    fn name(&self) -> &str {
        &self.name
    }

    fn enabled(&self) -> bool {
        self.enabled
    }

    fn apply(
        &mut self,
        gpu: &GraphicsDevice,
        input: &RenderTarget,
        output: &RenderTarget,
        ctx: &PostContext,
    ) -> Result<(), GraphicsError> {
        let logical = [
            ctx.logical_size.x.round().max(1.0) as u32,
            ctx.logical_size.y.round().max(1.0) as u32,
        ];
        let gctx = GraphicsPostContext::new(gpu, input, output, ctx.dt).with_logical_size(logical);
        self.effect.render(&gctx)
    }
}

/// Ordered chain of [`PostPass2D`] effects for a 2D pipeline, mirroring C# `PostProcessor`.
#[derive(Default)]
pub struct PostProcessor2D {
    passes: Vec<Box<dyn PostPass2D>>,
}

impl PostProcessor2D {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn add<P: PostPass2D + 'static>(&mut self, pass: P) {
        self.passes.push(Box::new(pass));
    }

    pub fn add_boxed(&mut self, pass: Box<dyn PostPass2D>) {
        self.passes.push(pass);
    }

    pub fn add_graphics_effect<E: GraphicsPostEffect + horizon_gpu::WasmNotSend + 'static>(
        &mut self,
        name: impl Into<String>,
        effect: E,
    ) {
        self.add(GraphicsEffectPass::new(name, effect));
    }

    pub fn remove_by_name(&mut self, name: &str) -> bool {
        let before = self.passes.len();
        self.passes.retain(|p| p.name() != name);
        self.passes.len() != before
    }

    pub fn clear(&mut self) {
        self.passes.clear();
    }

    pub fn len(&self) -> usize {
        self.passes.len()
    }

    pub fn is_empty(&self) -> bool {
        self.passes.is_empty()
    }

    pub fn has_enabled(&self) -> bool {
        self.passes.iter().any(|p| p.enabled())
    }

    pub fn passes(&self) -> &[Box<dyn PostPass2D>] {
        &self.passes
    }

    pub fn passes_mut(&mut self) -> &mut [Box<dyn PostPass2D>] {
        &mut self.passes
    }

    pub(crate) fn run_chain_into(
        &mut self,
        gpu: &GraphicsDevice,
        targets: &mut EffectTargets,
        source: &RenderTarget,
        output: &RenderTarget,
        dt: f32,
        logical_size: [u32; 2],
        scale_factor: f32,
        time: f64,
    ) -> Result<usize, GraphicsError> {
        self.run_chain_with_extra_into(
            gpu,
            targets,
            source,
            output,
            dt,
            logical_size,
            scale_factor,
            time,
            &mut [],
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn run_chain_with_extra_into(
        &mut self,
        gpu: &GraphicsDevice,
        targets: &mut EffectTargets,
        source: &RenderTarget,
        output: &RenderTarget,
        dt: f32,
        logical_size: [u32; 2],
        scale_factor: f32,
        time: f64,
        extra: &mut [&mut dyn GraphicsPostEffect],
    ) -> Result<usize, GraphicsError> {
        let mut adapters: Vec<PassAsEffect<'_>> = self
            .passes
            .iter_mut()
            .filter(|p| p.enabled())
            .map(|p| PassAsEffect {
                pass: &mut **p,
                scale_factor,
                time,
            })
            .collect();
        let count = adapters.len() + extra.len();
        if count == 0 {
            return Ok(0);
        }
        let mut refs: Vec<&mut dyn GraphicsPostEffect> = Vec::with_capacity(count);
        for a in &mut adapters {
            refs.push(a);
        }
        for e in extra.iter_mut() {
            refs.push(*e);
        }
        run_chain(gpu, targets, &mut refs, source, output, dt, logical_size)?;
        Ok(count)
    }
}

struct PassAsEffect<'a> {
    pass: &'a mut dyn PostPass2D,
    scale_factor: f32,
    time: f64,
}

impl GraphicsPostEffect for PassAsEffect<'_> {
    fn is_active(&self) -> bool {
        self.pass.enabled()
    }
    fn render(&mut self, ctx: &GraphicsPostContext<'_>) -> Result<(), GraphicsError> {
        let local_ctx = PostContext {
            target_size: ctx.output_size,
            output_size: ctx.output_size,
            logical_size: Vec2::new(ctx.logical_size[0] as f32, ctx.logical_size[1] as f32),
            scale_factor: self.scale_factor,
            dt: ctx.dt,
            time: self.time,
        };
        self.pass.apply(ctx.gpu, ctx.source, ctx.output, &local_ctx)
    }
}

pub(crate) struct SingleInputShader {
    bind_group_layout: horizon_gpu::BindGroupLayout,
    pipeline: horizon_gpu::RenderPipeline,
    sampler: horizon_gpu::Sampler,
    uniform_buffer: horizon_gpu::Buffer,
}

impl SingleInputShader {
    pub(crate) fn new(
        gpu: &GraphicsDevice,
        format: horizon_gpu::TextureFormat,
        label: &str,
        wgsl: &str,
    ) -> Self {
        let device = &gpu.device;
        let shader = device.create_shader_module(horizon_gpu::ShaderModuleDescriptor {
            label: Some(label),
            source: horizon_gpu::ShaderSource::Wgsl(wgsl.into()),
        });
        let bind_group_layout = device.create_bind_group_layout(&horizon_gpu::BindGroupLayoutDescriptor {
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
        let pipeline_layout = device.create_pipeline_layout(&horizon_gpu::PipelineLayoutDescriptor {
            label: Some(label),
            bind_group_layouts: &[Some(&bind_group_layout)],
            immediate_size: 0,
        });
        let pipeline = device.create_render_pipeline(&horizon_gpu::RenderPipelineDescriptor {
            label: Some(label),
            layout: Some(&pipeline_layout),
            vertex: horizon_gpu::VertexState {
                module: &shader,
                entry_point: Some("vs_main"),
                compilation_options: Default::default(),
                buffers: &[],
            },
            fragment: Some(horizon_gpu::FragmentState {
                module: &shader,
                entry_point: Some("fs_main"),
                compilation_options: Default::default(),
                targets: &[Some(horizon_gpu::ColorTargetState {
                    format,
                    blend: None,
                    write_mask: horizon_gpu::ColorWrites::ALL,
                })],
            }),
            primitive: horizon_gpu::PrimitiveState::default(),
            depth_stencil: None,
            multisample: horizon_gpu::MultisampleState::default(),
            multiview_mask: None,
            cache: crate::graphics::pipeline_store::of(device).cache(),
        });
        let sampler = device.create_sampler(&horizon_gpu::SamplerDescriptor {
            label: Some(label),
            mag_filter: horizon_gpu::FilterMode::Linear,
            min_filter: horizon_gpu::FilterMode::Linear,
            ..Default::default()
        });
        let uniform_buffer = device.create_buffer(&horizon_gpu::BufferDescriptor {
            label: Some(label),
            size: 32,
            usage: horizon_gpu::BufferUsages::UNIFORM | horizon_gpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        Self {
            bind_group_layout,
            pipeline,
            sampler,
            uniform_buffer,
        }
    }

    pub(crate) fn run(
        &self,
        gpu: &GraphicsDevice,
        label: &str,
        input: &RenderTarget,
        output: &RenderTarget,
        uniform_words: [u32; 8],
    ) {
        let bytes = words_to_bytes(uniform_words);
        gpu.queue.write_buffer(&self.uniform_buffer, 0, &bytes);
        let group = gpu.device.create_bind_group(&horizon_gpu::BindGroupDescriptor {
            label: Some(label),
            layout: &self.bind_group_layout,
            entries: &[
                horizon_gpu::BindGroupEntry {
                    binding: 0,
                    resource: horizon_gpu::BindingResource::TextureView(input.view()),
                },
                horizon_gpu::BindGroupEntry {
                    binding: 1,
                    resource: horizon_gpu::BindingResource::Sampler(&self.sampler),
                },
                horizon_gpu::BindGroupEntry {
                    binding: 2,
                    resource: self.uniform_buffer.as_entire_binding(),
                },
            ],
        });

        let mut encoder = gpu.encoder(label);
        {
            let mut pass = encoder.begin_render_pass(&horizon_gpu::RenderPassDescriptor {
                label: Some(label),
                color_attachments: &[Some(horizon_gpu::RenderPassColorAttachment {
                    view: output.view(),
                    depth_slice: None,
                    resolve_target: None,
                    ops: horizon_gpu::Operations {
                        load: horizon_gpu::LoadOp::Clear(horizon_gpu::Color::TRANSPARENT),
                        store: horizon_gpu::StoreOp::Store,
                    },
                })],
                ..Default::default()
            });
            pass.set_pipeline(&self.pipeline);
            pass.set_bind_group(0, &group, &[]);
            pass.draw(0..3, 0..1);
        }
        gpu.submit(encoder);
    }
}

pub(crate) struct DualInputShader {
    bind_group_layout: horizon_gpu::BindGroupLayout,
    pipeline: horizon_gpu::RenderPipeline,
    sampler: horizon_gpu::Sampler,
    uniform_buffer: horizon_gpu::Buffer,
}

impl DualInputShader {
    pub(crate) fn new(
        gpu: &GraphicsDevice,
        format: horizon_gpu::TextureFormat,
        label: &str,
        wgsl: &str,
    ) -> Self {
        let device = &gpu.device;
        let shader = device.create_shader_module(horizon_gpu::ShaderModuleDescriptor {
            label: Some(label),
            source: horizon_gpu::ShaderSource::Wgsl(wgsl.into()),
        });
        let bind_group_layout = device.create_bind_group_layout(&horizon_gpu::BindGroupLayoutDescriptor {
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
                    ty: horizon_gpu::BindingType::Texture {
                        sample_type: horizon_gpu::TextureSampleType::Float { filterable: true },
                        view_dimension: horizon_gpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                horizon_gpu::BindGroupLayoutEntry {
                    binding: 2,
                    visibility: horizon_gpu::ShaderStages::FRAGMENT,
                    ty: horizon_gpu::BindingType::Sampler(horizon_gpu::SamplerBindingType::Filtering),
                    count: None,
                },
                horizon_gpu::BindGroupLayoutEntry {
                    binding: 3,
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
        let pipeline_layout = device.create_pipeline_layout(&horizon_gpu::PipelineLayoutDescriptor {
            label: Some(label),
            bind_group_layouts: &[Some(&bind_group_layout)],
            immediate_size: 0,
        });
        let pipeline = device.create_render_pipeline(&horizon_gpu::RenderPipelineDescriptor {
            label: Some(label),
            layout: Some(&pipeline_layout),
            vertex: horizon_gpu::VertexState {
                module: &shader,
                entry_point: Some("vs_main"),
                compilation_options: Default::default(),
                buffers: &[],
            },
            fragment: Some(horizon_gpu::FragmentState {
                module: &shader,
                entry_point: Some("fs_main"),
                compilation_options: Default::default(),
                targets: &[Some(horizon_gpu::ColorTargetState {
                    format,
                    blend: None,
                    write_mask: horizon_gpu::ColorWrites::ALL,
                })],
            }),
            primitive: horizon_gpu::PrimitiveState::default(),
            depth_stencil: None,
            multisample: horizon_gpu::MultisampleState::default(),
            multiview_mask: None,
            cache: crate::graphics::pipeline_store::of(device).cache(),
        });
        let sampler = device.create_sampler(&horizon_gpu::SamplerDescriptor {
            label: Some(label),
            mag_filter: horizon_gpu::FilterMode::Linear,
            min_filter: horizon_gpu::FilterMode::Linear,
            ..Default::default()
        });
        let uniform_buffer = device.create_buffer(&horizon_gpu::BufferDescriptor {
            label: Some(label),
            size: 16,
            usage: horizon_gpu::BufferUsages::UNIFORM | horizon_gpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        Self {
            bind_group_layout,
            pipeline,
            sampler,
            uniform_buffer,
        }
    }

    pub(crate) fn run(
        &self,
        gpu: &GraphicsDevice,
        label: &str,
        first: &RenderTarget,
        second: &RenderTarget,
        output: &RenderTarget,
        uniform_words: [u32; 4],
    ) {
        let bytes = words_to_bytes(uniform_words);
        gpu.queue.write_buffer(&self.uniform_buffer, 0, &bytes);
        let group = gpu.device.create_bind_group(&horizon_gpu::BindGroupDescriptor {
            label: Some(label),
            layout: &self.bind_group_layout,
            entries: &[
                horizon_gpu::BindGroupEntry {
                    binding: 0,
                    resource: horizon_gpu::BindingResource::TextureView(first.view()),
                },
                horizon_gpu::BindGroupEntry {
                    binding: 1,
                    resource: horizon_gpu::BindingResource::TextureView(second.view()),
                },
                horizon_gpu::BindGroupEntry {
                    binding: 2,
                    resource: horizon_gpu::BindingResource::Sampler(&self.sampler),
                },
                horizon_gpu::BindGroupEntry {
                    binding: 3,
                    resource: self.uniform_buffer.as_entire_binding(),
                },
            ],
        });

        let mut encoder = gpu.encoder(label);
        {
            let mut pass = encoder.begin_render_pass(&horizon_gpu::RenderPassDescriptor {
                label: Some(label),
                color_attachments: &[Some(horizon_gpu::RenderPassColorAttachment {
                    view: output.view(),
                    depth_slice: None,
                    resolve_target: None,
                    ops: horizon_gpu::Operations {
                        load: horizon_gpu::LoadOp::Clear(horizon_gpu::Color::TRANSPARENT),
                        store: horizon_gpu::StoreOp::Store,
                    },
                })],
                ..Default::default()
            });
            pass.set_pipeline(&self.pipeline);
            pass.set_bind_group(0, &group, &[]);
            pass.draw(0..3, 0..1);
        }
        gpu.submit(encoder);
    }
}

/// Multi-round separable Gaussian blur matching C# `GaussianBlur.cs` and `blur.slang`.
#[derive(Default)]
pub(crate) struct GaussianBlurKernel {
    device: Option<(horizon_gpu::Device, horizon_gpu::TextureFormat)>,
    copy: Option<SingleInputShader>,
    blur: Option<SingleInputShader>,
    mix: Option<DualInputShader>,
}

impl GaussianBlurKernel {
    pub(crate) const FULL_RADIUS: f32 = 2.0;
    const QUARTER_FROM: f32 = 12.0;
    const TAP_REACH: f32 = 3.25;
    const RADIUS_PER_ROUND: f32 = 8.0;
    const MAX_ROUNDS: usize = 3;
    const DEEPER_FROM: f32 = 12.0;
    const MOST_DEEPER: usize = 3;

    pub(crate) fn reset_gpu(&mut self) {
        self.device = None;
        self.copy = None;
        self.blur = None;
        self.mix = None;
    }

    pub(crate) fn share(radius: f32) -> f32 {
        (radius / Self::FULL_RADIUS).clamp(0.0, 1.0)
    }

    pub(crate) fn blur(
        &mut self,
        gpu: &GraphicsDevice,
        pool: &mut TargetPool,
        source: &RenderTarget,
        output: &RenderTarget,
        radius: f32,
        retired: &mut Vec<u64>,
    ) -> Result<(), GraphicsError> {
        if self
            .device
            .as_ref()
            .is_some_and(|(d, f)| *d != gpu.device || *f != output.format())
        {
            self.reset_gpu();
        }
        self.device = Some((gpu.device.clone(), output.format()));
        let copy = self.copy.get_or_insert_with(|| {
            SingleInputShader::new(gpu, output.format(), "Horizon 2D copy", COPY_WGSL)
        });
        let blur = self.blur.get_or_insert_with(|| {
            SingleInputShader::new(gpu, output.format(), "Horizon 2D blur", BLUR_WGSL)
        });

        let src_size = source.size();
        if !radius.is_finite() || radius <= 0.01 {
            copy.run(gpu, "Horizon 2D copy", source, output, [0; 8]);
            return Ok(());
        }

        let half = [(src_size[0] / 2).max(1), (src_size[1] / 2).max(1)];

        pool.format = output.target_format();
        let mut at = pool.acquire(gpu, half)?;
        let mut factor = 2.0f32;
        if radius >= Self::QUARTER_FROM {
            let quarter = [(half[0] / 2).max(1), (half[1] / 2).max(1)];
            let q = pool.acquire(gpu, quarter)?;
            copy.run(gpu, "Horizon 2D downsample", source, q.target(), [0; 8]);
            pool.recycle(at, retired);
            at = q;
            factor = 4.0;

            let mut depth = 0;
            while depth < Self::MOST_DEEPER
                && radius / factor > Self::DEEPER_FROM
                && at.size()[0] >= 8
                && at.size()[1] >= 8
            {
                let next_size = [(at.size()[0] / 2).max(1), (at.size()[1] / 2).max(1)];
                let next = pool.acquire(gpu, next_size)?;
                copy.run(
                    gpu,
                    "Horizon 2D downsample",
                    at.target(),
                    next.target(),
                    [0; 8],
                );
                pool.recycle(at, retired);
                at = next;
                factor *= 2.0;
                depth += 1;
            }
        } else {
            copy.run(gpu, "Horizon 2D half copy", source, at.target(), [0; 8]);
        }

        let level_size = at.size();
        let other = pool.acquire(gpu, level_size)?;
        let here = radius / factor;
        let rounds = ((here / (Self::RADIUS_PER_ROUND * if factor > 2.0 { 0.5 } else { 1.0 }))
            .ceil() as usize)
            .clamp(1, Self::MAX_ROUNDS);
        let step = here.max(0.0) / (rounds as f32).sqrt() / Self::TAP_REACH;
        let step_x = step / level_size[0] as f32;
        let step_y = step / level_size[1] as f32;

        for _ in 0..rounds {
            blur.run(
                gpu,
                "Horizon 2D blur X",
                at.target(),
                other.target(),
                [step_x.to_bits(), 0.0f32.to_bits(), 0, 0, 0, 0, 0, 0],
            );
            blur.run(
                gpu,
                "Horizon 2D blur Y",
                other.target(),
                at.target(),
                [0.0f32.to_bits(), step_y.to_bits(), 0, 0, 0, 0, 0, 0],
            );
        }
        pool.recycle(other, retired);

        let share = Self::share(radius);
        if share < 1.0 {
            let mix = self.mix.get_or_insert_with(|| {
                DualInputShader::new(gpu, output.format(), "Horizon 2D mix", MIX_WGSL)
            });
            mix.run(
                gpu,
                "Horizon 2D blur blend",
                source,
                at.target(),
                output,
                [share.to_bits(), 0, 0, 0],
            );
        } else {
            copy.run(gpu, "Horizon 2D upsample", at.target(), output, [0; 8]);
        }

        pool.recycle(at, retired);
        Ok(())
    }
}

/// Built-in separable Gaussian blur post-processing pass matching C# `GaussianBlur`.
pub struct BlurPass2D {
    pub radius: f32,
    pub enabled: bool,
    device: Option<(horizon_gpu::Device, horizon_gpu::TextureFormat)>,
    kernel: GaussianBlurKernel,
    scratch: TargetPool,
}

impl Default for BlurPass2D {
    fn default() -> Self {
        Self {
            radius: 0.0,
            enabled: false,
            device: None,
            kernel: GaussianBlurKernel::default(),
            scratch: TargetPool::new(Default::default()),
        }
    }
}

impl BlurPass2D {
    pub fn new(radius: f32) -> Self {
        Self {
            radius,
            enabled: true,
            device: None,
            kernel: GaussianBlurKernel::default(),
            scratch: TargetPool::new(Default::default()),
        }
    }
}

impl PostPass2D for BlurPass2D {
    fn name(&self) -> &str {
        "blur"
    }

    fn enabled(&self) -> bool {
        self.enabled && self.radius > 0.01
    }

    fn apply(
        &mut self,
        gpu: &GraphicsDevice,
        input: &RenderTarget,
        output: &RenderTarget,
        _ctx: &PostContext,
    ) -> Result<(), GraphicsError> {
        let mut retired = Vec::new();
        if self
            .device
            .as_ref()
            .is_some_and(|(d, f)| *d != gpu.device || *f != output.format())
        {
            self.scratch.clear(&mut retired);
            self.kernel.reset_gpu();
        }
        self.device = Some((gpu.device.clone(), output.format()));
        self.kernel.blur(
            gpu,
            &mut self.scratch,
            input,
            output,
            self.radius,
            &mut retired,
        )?;
        self.scratch.end_frame(&mut retired);
        Ok(())
    }
}

/// Built-in color fade post-processing pass.
pub struct FadePass2D {
    pub color: Color,
    pub opacity: f32,
    pub enabled: bool,
    device: Option<(horizon_gpu::Device, horizon_gpu::TextureFormat)>,
    shader: Option<SingleInputShader>,
}

impl FadePass2D {
    pub fn new(color: Color, opacity: f32) -> Self {
        Self {
            color,
            opacity,
            enabled: true,
            device: None,
            shader: None,
        }
    }
}

impl PostPass2D for FadePass2D {
    fn name(&self) -> &str {
        "fade"
    }

    fn enabled(&self) -> bool {
        self.enabled && self.opacity > 0.0
    }

    fn apply(
        &mut self,
        gpu: &GraphicsDevice,
        input: &RenderTarget,
        output: &RenderTarget,
        _ctx: &PostContext,
    ) -> Result<(), GraphicsError> {
        if self
            .device
            .as_ref()
            .is_some_and(|(d, f)| *d != gpu.device || *f != output.format())
        {
            self.shader = None;
        }
        self.device = Some((gpu.device.clone(), output.format()));
        let shader = self.shader.get_or_insert_with(|| {
            SingleInputShader::new(gpu, output.format(), "Horizon 2D fade", FADE_WGSL)
        });
        let alpha = (self.opacity.clamp(0.0, 1.0) * self.color.a.clamp(0.0, 1.0)).clamp(0.0, 1.0);
        shader.run(
            gpu,
            "Horizon 2D fade",
            input,
            output,
            [
                self.color.r.to_bits(),
                self.color.g.to_bits(),
                self.color.b.to_bits(),
                alpha.to_bits(),
                0,
                0,
                0,
                0,
            ],
        );
        Ok(())
    }
}

/// Built-in exposure/contrast/saturation/vignette post-processing pass.
pub struct ColorGradePass2D {
    pub exposure: f32,
    pub contrast: f32,
    pub saturation: f32,
    pub vignette: f32,
    pub enabled: bool,
    device: Option<(horizon_gpu::Device, horizon_gpu::TextureFormat)>,
    shader: Option<SingleInputShader>,
}

impl Default for ColorGradePass2D {
    fn default() -> Self {
        Self {
            exposure: 1.0,
            contrast: 1.0,
            saturation: 1.0,
            vignette: 0.0,
            enabled: true,
            device: None,
            shader: None,
        }
    }
}

impl PostPass2D for ColorGradePass2D {
    fn name(&self) -> &str {
        "color_grade"
    }

    fn enabled(&self) -> bool {
        self.enabled
    }

    fn apply(
        &mut self,
        gpu: &GraphicsDevice,
        input: &RenderTarget,
        output: &RenderTarget,
        _ctx: &PostContext,
    ) -> Result<(), GraphicsError> {
        if self
            .device
            .as_ref()
            .is_some_and(|(d, f)| *d != gpu.device || *f != output.format())
        {
            self.shader = None;
        }
        self.device = Some((gpu.device.clone(), output.format()));
        let shader = self.shader.get_or_insert_with(|| {
            SingleInputShader::new(gpu, output.format(), "Horizon 2D grade", GRADE_WGSL)
        });
        shader.run(
            gpu,
            "Horizon 2D grade",
            input,
            output,
            [
                self.exposure.max(0.0).to_bits(),
                self.contrast.max(0.0).to_bits(),
                self.saturation.max(0.0).to_bits(),
                self.vignette.clamp(0.0, 1.0).to_bits(),
                0,
                0,
                0,
                0,
            ],
        );
        Ok(())
    }
}

pub(crate) const COPY_WGSL: &str = r#"
@group(0) @binding(0) var source_tex: texture_2d<f32>;
@group(0) @binding(1) var source_samp: sampler;
@group(0) @binding(2) var<uniform> _unused: vec4<f32>;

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

@fragment
fn fs_main(in: VsOut) -> @location(0) vec4<f32> {
    return textureSample(source_tex, source_samp, in.uv);
}
"#;

const BLUR_WGSL: &str = r#"
struct BlurUniforms {
    step_pad: vec4<f32>,
    _pad: vec4<f32>,
};

@group(0) @binding(0) var source_tex: texture_2d<f32>;
@group(0) @binding(1) var source_samp: sampler;
@group(0) @binding(2) var<uniform> uniforms: BlurUniforms;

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

@fragment
fn fs_main(in: VsOut) -> @location(0) vec4<f32> {
    let step = uniforms.step_pad.xy;
    var sum = textureSample(source_tex, source_samp, in.uv) * 0.2270270270;
    sum += textureSample(source_tex, source_samp, in.uv + step * 1.3846153846) * 0.3162162162;
    sum += textureSample(source_tex, source_samp, in.uv - step * 1.3846153846) * 0.3162162162;
    sum += textureSample(source_tex, source_samp, in.uv + step * 3.2307692308) * 0.0702702703;
    sum += textureSample(source_tex, source_samp, in.uv - step * 3.2307692308) * 0.0702702703;
    return sum;
}
"#;

pub(crate) const MIX_WGSL: &str = r#"
struct MixUniforms {
    params: vec4<f32>,
};

@group(0) @binding(0) var first_tex: texture_2d<f32>;
@group(0) @binding(1) var second_tex: texture_2d<f32>;
@group(0) @binding(2) var tex_samp: sampler;
@group(0) @binding(3) var<uniform> uniforms: MixUniforms;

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

@fragment
fn fs_main(in: VsOut) -> @location(0) vec4<f32> {
    let a = textureSample(first_tex, tex_samp, in.uv);
    let b = textureSample(second_tex, tex_samp, in.uv);
    return mix(a, b, uniforms.params.x);
}
"#;

const FADE_WGSL: &str = r#"
struct FadeUniforms {
    color: vec4<f32>,
    _pad: vec4<f32>,
};

@group(0) @binding(0) var source_tex: texture_2d<f32>;
@group(0) @binding(1) var source_samp: sampler;
@group(0) @binding(2) var<uniform> uniforms: FadeUniforms;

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

@fragment
fn fs_main(in: VsOut) -> @location(0) vec4<f32> {
    let base = textureSample(source_tex, source_samp, in.uv);
    return vec4<f32>(mix(base.rgb, uniforms.color.rgb, uniforms.color.a), base.a);
}
"#;

const GRADE_WGSL: &str = r#"
struct GradeUniforms {
    params: vec4<f32>,
    _pad: vec4<f32>,
};

@group(0) @binding(0) var source_tex: texture_2d<f32>;
@group(0) @binding(1) var source_samp: sampler;
@group(0) @binding(2) var<uniform> uniforms: GradeUniforms;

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

@fragment
fn fs_main(in: VsOut) -> @location(0) vec4<f32> {
    let base = textureSample(source_tex, source_samp, in.uv);
    var rgb = base.rgb * uniforms.params.x;
    rgb = (rgb - 0.5) * uniforms.params.y + 0.5;
    let luma = dot(rgb, vec3<f32>(0.2126, 0.7152, 0.0722));
    rgb = mix(vec3<f32>(luma), rgb, uniforms.params.z);
    let d = length(in.uv - vec2<f32>(0.5)) * 1.41421356;
    let vig = 1.0 - uniforms.params.w * smoothstep(0.35, 1.0, d);
    return vec4<f32>(clamp(rgb * vig, vec3<f32>(0.0), vec3<f32>(1.0)), base.a);
}
"#;
