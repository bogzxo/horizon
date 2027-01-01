use bytemuck::{Pod, Zeroable};

use crate::{GraphicsDevice, GraphicsError, RenderTarget};

use super::{PostContext, PostEffect};

/// Scaling/anti-aliasing filter mode used by [`FrameScaler`], matching C# `Upscaler` & FXAA.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum FrameScalerMode {
    /// Nearest-texel (`textureLoad`) scaling for crisp pixel art.
    Point,
    /// Smooth bilinear filtering.
    Linear,
    /// AMD FidelityFX CAS contrast-adaptive sharpening + upsampling (default).
    #[default]
    Cas,
    /// Spatial FXAA anti-aliasing pass.
    Fxaa,
    /// AMD FidelityFX Super Resolution 1, EASU followed by RCAS.
    Fsr1,
    /// Snapdragon Game Super Resolution 1, mobile green-luma path.
    Gsr1,
}

impl FrameScalerMode {
    pub fn has_reach_limit(self) -> bool {
        matches!(self, Self::Cas | Self::Fsr1)
    }
}

/// Behavior when CAS or FSR 1 exceeds its 4x area upsampling limit, matching C# `UpscaleLimit`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum UpscaleLimit {
    /// Bilinear stretch to at least half output dimensions first, then run CAS.
    #[default]
    Prepass,
    /// Fall back directly to bilinear filtering.
    Bilinear,
}

/// CPU setup constants for AMD FidelityFX CAS, matching C# `CasConstants`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CasConstants {
    pub scale: [f32; 2],
    pub offset: [f32; 2],
    pub peak: f32,
}

impl CasConstants {
    /// Maximum area magnification ratio supported by single-pass CAS (`CAS_AREA_LIMIT`).
    pub const AREA_LIMIT: f32 = 4.0;

    /// Returns true if single-pass CAS supports scaling `input` to `output`.
    pub fn supports_scaling(output_w: f32, output_h: f32, input_w: f32, input_h: f32) -> bool {
        if input_w <= 0.0 || input_h <= 0.0 || output_w <= 0.0 || output_h <= 0.0 {
            return false;
        }
        // The same float expression as C# `CasConstants.SupportsScaling`, a multiply by the
        // reciprocal, so a ratio on the 4x border falls on the same side in both.
        output_w * output_h * (1.0 / (input_w * input_h)) <= Self::AREA_LIMIT
    }

    /// Computes CAS setup parameters for `sharpness` in `[0, 1]` and input/output dimensions.
    pub fn for_sizes(
        sharpness: f32,
        input_w: f32,
        input_h: f32,
        output_w: f32,
        output_h: f32,
    ) -> Self {
        let out_w = output_w.max(1.0);
        let out_h = output_h.max(1.0);
        let rcp_x = 1.0 / out_w;
        let rcp_y = 1.0 / out_h;
        let scale = [input_w * rcp_x, input_h * rcp_y];
        let offset = [0.5 * input_w * rcp_x - 0.5, 0.5 * input_h * rcp_y - 0.5];
        let t = if sharpness.is_nan() {
            0.0
        } else {
            sharpness.clamp(0.0, 1.0)
        };
        let peak = -(1.0 / (8.0 + (5.0 - 8.0) * t));
        Self {
            scale,
            offset,
            peak,
        }
    }

    /// Computes intermediate prepass dimensions so CAS stays within `AREA_LIMIT`.
    pub fn cas_reach(output_w: u32, output_h: u32, scene_w: u32, scene_h: u32) -> [u32; 2] {
        let w = scene_w
            .max((output_w / 2) + (output_w & 1))
            .min(output_w.max(1))
            .max(1);
        let h = scene_h
            .max((output_h / 2) + (output_h & 1))
            .min(output_h.max(1))
            .max(1);
        [w, h]
    }
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct Uniforms4 {
    v0: [f32; 4],
    v1: [f32; 4],
}

struct ScalePass {
    bind_group_layout: horizon_gpu::BindGroupLayout,
    pipeline: horizon_gpu::RenderPipeline,
    sampler: horizon_gpu::Sampler,
    uniform_buffer: horizon_gpu::Buffer,
}

impl ScalePass {
    fn new(
        gpu: &GraphicsDevice,
        format: horizon_gpu::TextureFormat,
        label: &str,
        wgsl: &str,
        filter: horizon_gpu::FilterMode,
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
            cache: crate::pipeline_store::of(device).cache(),
        });
        let sampler = device.create_sampler(&horizon_gpu::SamplerDescriptor {
            label: Some(label),
            mag_filter: filter,
            min_filter: filter,
            ..Default::default()
        });
        let uniform_buffer = device.create_buffer(&horizon_gpu::BufferDescriptor {
            label: Some(label),
            size: std::mem::size_of::<Uniforms4>() as u64,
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

    fn draw(
        &self,
        gpu: &GraphicsDevice,
        label: &str,
        source: &RenderTarget,
        output: &RenderTarget,
        uniforms: &Uniforms4,
    ) {
        gpu.queue
            .write_buffer(&self.uniform_buffer, 0, bytemuck::bytes_of(uniforms));
        let bg = gpu.device.create_bind_group(&horizon_gpu::BindGroupDescriptor {
            label: Some(label),
            layout: &self.bind_group_layout,
            entries: &[
                horizon_gpu::BindGroupEntry {
                    binding: 0,
                    resource: horizon_gpu::BindingResource::TextureView(source.view()),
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
            pass.set_bind_group(0, Some(&bg), &[]);
            pass.draw(0..3, 0..1);
        }
        gpu.submit(encoder);
    }
}

/// WebGPU 2D spatial scaler and edge anti-aliasing pass (`Point`, `Linear`, `Cas`, `Fxaa`),
/// matching C# `Horizon.Rendering.Scaling.FrameScaler`.
pub struct FrameScaler {
    pub mode: FrameScalerMode,
    pub sharpness: f32,
    pub beyond_limit: UpscaleLimit,
    pub fxaa_before_scale: bool,
    pub fxaa_relative_threshold: f32,
    pub fxaa_absolute_threshold: f32,

    attachment: super::Attachment,
    nearest: Option<ScalePass>,
    linear: Option<ScalePass>,
    cas: Option<ScalePass>,
    easu: Option<ScalePass>,
    rcas: Option<ScalePass>,
    gsr: Option<ScalePass>,
    easu_target: Option<RenderTarget>,
    fxaa: Option<ScalePass>,
    prepass_target: Option<RenderTarget>,
    fxaa_target: Option<RenderTarget>,
}

impl Default for FrameScaler {
    fn default() -> Self {
        Self::new(FrameScalerMode::default())
    }
}

impl FrameScaler {
    pub fn new(mode: FrameScalerMode) -> Self {
        Self {
            mode,
            sharpness: 0.0,
            beyond_limit: UpscaleLimit::Prepass,
            fxaa_before_scale: false,
            fxaa_relative_threshold: 0.166,
            fxaa_absolute_threshold: 0.0833,
            attachment: Default::default(),
            nearest: None,
            linear: None,
            cas: None,
            easu: None,
            rcas: None,
            gsr: None,
            easu_target: None,
            fxaa: None,
            prepass_target: None,
            fxaa_target: None,
        }
    }

    pub fn with_sharpness(mut self, sharpness: f32) -> Self {
        self.sharpness = if sharpness.is_finite() {
            sharpness.clamp(0.0, 1.0)
        } else {
            0.0
        };
        self
    }

    pub fn with_beyond_limit(mut self, beyond_limit: UpscaleLimit) -> Self {
        self.beyond_limit = beyond_limit;
        self
    }

    pub fn with_fxaa(mut self, enabled: bool) -> Self {
        self.fxaa_before_scale = enabled;
        self
    }

    pub fn release_targets(&mut self) {
        self.easu_target = None;
        self.prepass_target = None;
        self.fxaa_target = None;
    }

    pub fn render_scaled(
        &mut self,
        gpu: &GraphicsDevice,
        source: &RenderTarget,
        output: &RenderTarget,
    ) -> Result<(), GraphicsError> {
        let ctx = PostContext::new(gpu, source, output, 0.0);
        self.render(&ctx)
    }

    fn ensure_target(
        gpu: &GraphicsDevice,
        format: crate::TargetFormat,
        slot: &mut Option<RenderTarget>,
        extent: [u32; 2],
    ) -> Result<(), GraphicsError> {
        let extent = [extent[0].max(1), extent[1].max(1)];
        let needs = match slot.as_ref() {
            Some(t) => t.size() != extent,
            None => true,
        };
        if needs {
            *slot = Some(gpu.target_with_format(extent[0], extent[1], format)?);
        }
        Ok(())
    }

    fn draw_nearest(&mut self, gpu: &GraphicsDevice, source: &RenderTarget, output: &RenderTarget) {
        let pass = self.nearest.get_or_insert_with(|| {
            ScalePass::new(
                gpu,
                output.format(),
                "frame-scaler-nearest",
                include_str!("scale_nearest.wgsl"),
                horizon_gpu::FilterMode::Nearest,
            )
        });
        let [sw, sh] = source.size();
        let [ow, oh] = output.size();
        let uniforms = Uniforms4 {
            v0: [
                sw as f32 / ow.max(1) as f32,
                sh as f32 / oh.max(1) as f32,
                sw as f32,
                sh as f32,
            ],
            v1: [0.0; 4],
        };
        pass.draw(gpu, "frame-scaler-nearest", source, output, &uniforms);
    }

    fn draw_linear(&mut self, gpu: &GraphicsDevice, source: &RenderTarget, output: &RenderTarget) {
        let pass = self.linear.get_or_insert_with(|| {
            ScalePass::new(
                gpu,
                output.format(),
                "frame-scaler-linear",
                include_str!("scale_linear.wgsl"),
                horizon_gpu::FilterMode::Linear,
            )
        });
        let uniforms = Uniforms4 {
            v0: [0.0; 4],
            v1: [0.0; 4],
        };
        pass.draw(gpu, "frame-scaler-linear", source, output, &uniforms);
    }

    fn draw_cas(&mut self, gpu: &GraphicsDevice, source: &RenderTarget, output: &RenderTarget) {
        let [sw, sh] = source.size();
        let [ow, oh] = output.size();
        let c = CasConstants::for_sizes(self.sharpness, sw as f32, sh as f32, ow as f32, oh as f32);
        let pass = self.cas.get_or_insert_with(|| {
            ScalePass::new(
                gpu,
                output.format(),
                "frame-scaler-cas",
                include_str!("cas.wgsl"),
                horizon_gpu::FilterMode::Linear,
            )
        });
        let uniforms = Uniforms4 {
            v0: [c.scale[0], c.scale[1], c.offset[0], c.offset[1]],
            v1: [c.peak, sw as f32, sh as f32, 0.0],
        };
        pass.draw(gpu, "frame-scaler-cas", source, output, &uniforms);
    }

    fn spatial_uniforms(&self, source: &RenderTarget, output: &RenderTarget) -> Uniforms4 {
        let [sw, sh] = source.size().map(|x| x as f32);
        let [ow, oh] = output.size().map(|x| (x as f32).recip());
        let knob = if self.sharpness.is_finite() {
            self.sharpness.clamp(0., 1.)
        } else {
            0.
        };
        let amount = if self.mode == FrameScalerMode::Fsr1 {
            (-2.0 * (1.0 - knob)).exp2()
        } else {
            1.0 + knob
        };
        Uniforms4 {
            v0: [sw * ow, sh * oh, 0.5 * sw * ow - 0.5, 0.5 * sh * oh - 0.5],
            v1: [amount, 0., 0., 0.],
        }
    }

    fn draw_spatial(&mut self, gpu: &GraphicsDevice, source: &RenderTarget, output: &RenderTarget) {
        if self.mode == FrameScalerMode::Cas {
            self.draw_cas(gpu, source, output);
            return;
        }
        let uniforms = self.spatial_uniforms(source, output);
        if self.mode == FrameScalerMode::Gsr1 {
            let pass = self.gsr.get_or_insert_with(|| {
                ScalePass::new(
                    gpu,
                    output.format(),
                    "GSR 1",
                    include_str!("gsr1.wgsl"),
                    horizon_gpu::FilterMode::Linear,
                )
            });
            pass.draw(gpu, "GSR 1", source, output, &uniforms);
            return;
        }
        debug_assert_eq!(self.mode, FrameScalerMode::Fsr1);
        let easu = self.easu.get_or_insert_with(|| {
            ScalePass::new(
                gpu,
                output.format(),
                "FSR 1 EASU",
                include_str!("fsr1_easu.wgsl"),
                horizon_gpu::FilterMode::Linear,
            )
        });
        // As in FrameScaler.Passes.cs, keep the scaled image if no intermediate fits.
        if Self::ensure_target(
            gpu,
            output.target_format(),
            &mut self.easu_target,
            output.size(),
        )
        .is_err()
        {
            self.easu_target = None;
            easu.draw(gpu, "FSR 1 EASU", source, output, &uniforms);
            return;
        }
        let intermediate = self.easu_target.as_ref().unwrap();
        easu.draw(gpu, "FSR 1 EASU", source, intermediate, &uniforms);
        let rcas = self.rcas.get_or_insert_with(|| {
            ScalePass::new(
                gpu,
                output.format(),
                "FSR 1 RCAS",
                include_str!("fsr1_rcas.wgsl"),
                horizon_gpu::FilterMode::Nearest,
            )
        });
        rcas.draw(gpu, "FSR 1 RCAS", intermediate, output, &uniforms);
    }

    fn draw_fxaa(&mut self, gpu: &GraphicsDevice, source: &RenderTarget, output: &RenderTarget) {
        let [sw, sh] = source.size();
        let pass = self.fxaa.get_or_insert_with(|| {
            ScalePass::new(
                gpu,
                output.format(),
                "frame-scaler-fxaa",
                include_str!("fxaa.wgsl"),
                horizon_gpu::FilterMode::Linear,
            )
        });
        let rel = self.fxaa_relative_threshold.clamp(0.01, 1.0);
        let abs = self.fxaa_absolute_threshold.clamp(0.001, 0.5);
        let uniforms = Uniforms4 {
            v0: [1.0 / sw.max(1) as f32, 1.0 / sh.max(1) as f32, rel, abs],
            v1: [0.0; 4],
        };
        pass.draw(gpu, "frame-scaler-fxaa", source, output, &uniforms);
    }
}

impl PostEffect for FrameScaler {
    fn render(&mut self, ctx: &PostContext<'_>) -> Result<(), GraphicsError> {
        if self.attachment.changed(ctx.gpu, ctx.output.format()) {
            self.release_targets();
            self.nearest = None;
            self.linear = None;
            self.cas = None;
            self.easu = None;
            self.rcas = None;
            self.gsr = None;
            self.fxaa = None;
        }
        let gpu = ctx.gpu;
        let [sw, sh] = ctx.source.size();
        let [ow, oh] = ctx.output.size();

        if self.mode != FrameScalerMode::Fsr1 {
            self.easu_target = None;
        }
        if !self.mode.has_reach_limit()
            || self.beyond_limit != UpscaleLimit::Prepass
            || CasConstants::supports_scaling(ow as f32, oh as f32, sw as f32, sh as f32)
        {
            self.prepass_target = None;
        }
        if self.mode == FrameScalerMode::Fxaa {
            if [sw, sh] == [ow, oh] {
                self.draw_fxaa(gpu, ctx.source, ctx.output);
            } else {
                Self::ensure_target(
                    gpu,
                    ctx.output.target_format(),
                    &mut self.fxaa_target,
                    [sw, sh],
                )?;
                let fxaa_out = self.fxaa_target.take().unwrap();
                self.draw_fxaa(gpu, ctx.source, &fxaa_out);
                self.draw_linear(gpu, &fxaa_out, ctx.output);
                self.fxaa_target = Some(fxaa_out);
            }
            return Ok(());
        }

        let source_after_fxaa = if self.fxaa_before_scale {
            Self::ensure_target(
                gpu,
                ctx.output.target_format(),
                &mut self.fxaa_target,
                [sw, sh],
            )?;
            let fxaa_out = self.fxaa_target.take().unwrap();
            self.draw_fxaa(gpu, ctx.source, &fxaa_out);
            Some(fxaa_out)
        } else {
            None
        };
        let effective_src = source_after_fxaa.as_ref().unwrap_or(ctx.source);

        match self.mode {
            FrameScalerMode::Point => self.draw_nearest(gpu, effective_src, ctx.output),
            FrameScalerMode::Linear => self.draw_linear(gpu, effective_src, ctx.output),
            FrameScalerMode::Gsr1 => self.draw_spatial(gpu, effective_src, ctx.output),
            FrameScalerMode::Cas | FrameScalerMode::Fsr1 => {
                if CasConstants::supports_scaling(ow as f32, oh as f32, sw as f32, sh as f32) {
                    self.draw_spatial(gpu, effective_src, ctx.output);
                } else if self.beyond_limit == UpscaleLimit::Prepass {
                    let pre = CasConstants::cas_reach(ow, oh, sw, sh);
                    Self::ensure_target(
                        gpu,
                        ctx.output.target_format(),
                        &mut self.prepass_target,
                        pre,
                    )?;
                    let pre_target = self.prepass_target.take().unwrap();
                    self.draw_linear(gpu, effective_src, &pre_target);
                    self.draw_spatial(gpu, &pre_target, ctx.output);
                    self.prepass_target = Some(pre_target);
                } else {
                    self.draw_linear(gpu, effective_src, ctx.output);
                }
            }
            FrameScalerMode::Fxaa => unreachable!(),
        }

        if let Some(fxaa_out) = source_after_fxaa {
            self.fxaa_target = Some(fxaa_out);
        }
        Ok(())
    }
}

#[cfg(all(test, not(target_arch = "wasm32")))]
#[test]
fn spatial_wgsl_validates_without_optional_capabilities() {
    use horizon_gpu::naga::{
        front::wgsl,
        valid::{Capabilities, ValidationFlags, Validator},
    };
    for shader in [
        include_str!("fsr1_easu.wgsl"),
        include_str!("fsr1_rcas.wgsl"),
        include_str!("gsr1.wgsl"),
    ] {
        let module = wgsl::parse_str(shader)
            .unwrap_or_else(|error| panic!("{}", error.emit_to_string(shader)));
        Validator::new(ValidationFlags::all(), Capabilities::empty())
            .validate(&module)
            .unwrap_or_else(|error| panic!("{}", error.emit_to_string(shader)));
    }
}
