use bytemuck::{Pod, Zeroable};
use horizon_graphics::effects::{
    PostContext as GraphicsPostContext, PostEffect as GraphicsPostEffect, blit,
};
use horizon_graphics::{
    GraphicsDevice, GraphicsError, RenderTarget, TONE_MAP_WGSL, ToneMap,
};

use super::post::{PostContext, PostPass2D};

/// Parameters for [`ExposureEffect`], mirroring C# `Horizon.Rendering.PostProcessing.ExposureEffect`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ExposureParams {
    /// Enables or disables the exposure pass.
    pub enabled: bool,
    /// Fixed exposure multiplier applied alongside adapted exposure (`1.0` = neutral).
    pub exposure: f32,
    /// Mid-tone gamma lift/sink (`1.0` = neutral, `> 1.0` lifts darks/mids).
    pub gamma: f32,
    /// Additional gamma applied only as eye adapts into darkness (`1.0` = none).
    pub dark_gamma: f32,
    /// Highlight roll-off threshold in `[0.0, 1.0]` (`1.0` disables roll-off).
    pub knee: f32,
    /// Peak highlight roll-off ceiling (`1.0` for SDR, `> 1.0` for HDR headroom).
    pub max_peak: f32,
    /// Auto-adaptation strength in `[0.0, 1.0]` (`0.0` = manual only, `1.0` = full auto).
    pub adaptation: f32,
    /// Target middle-grey average brightness (`0.35` default for display-referred input).
    pub key: f32,
    /// Minimum adapted exposure multiplier (`< 1.0` dims bright scenes).
    pub least_adapted: f32,
    /// Maximum adapted exposure multiplier (`> 1.0` boosts dark scenes).
    pub most_adapted: f32,
    /// Adaptation rate when darkening (eye adjusting to dark).
    pub dark_speed: f32,
    /// Adaptation rate when brightening (eye adjusting to light).
    pub light_speed: f32,
    /// The film curve the exposed colour goes through before the roll-off and gamma.
    pub tone_map: ToneMap,
}

impl Default for ExposureParams {
    fn default() -> Self {
        Self {
            enabled: true,
            exposure: 1.0,
            gamma: 1.0,
            dark_gamma: 1.0,
            knee: 0.8,
            max_peak: 1.0,
            adaptation: 0.5,
            key: 0.35,
            least_adapted: 0.8,
            most_adapted: 1.6,
            dark_speed: 0.6,
            light_speed: 1.8,
            tone_map: ToneMap::None,
        }
    }
}

impl ExposureParams {
    /// Neutral identity parameters that pass the picture through untouched.
    pub fn identity() -> Self {
        Self {
            enabled: false,
            knee: 1.0,
            adaptation: 0.0,
            ..Self::default()
        }
    }

    pub fn is_identity(&self) -> bool {
        !self.enabled
            || ((self.exposure - 1.0).abs() <= 1e-4
                && (self.gamma - 1.0).abs() <= 1e-4
                && (self.dark_gamma - 1.0).abs() <= 1e-4
                && self.knee >= 1.0 - 1e-4
                && self.tone_map == ToneMap::None
                && self.adaptation <= 1e-4)
    }

    pub fn with_exposure(mut self, exposure: f32) -> Self {
        self.exposure = exposure;
        self
    }

    pub fn with_gamma(mut self, gamma: f32) -> Self {
        self.gamma = gamma;
        self
    }

    pub fn with_dark_gamma(mut self, dark_gamma: f32) -> Self {
        self.dark_gamma = dark_gamma;
        self
    }

    pub fn with_knee(mut self, knee: f32) -> Self {
        self.knee = knee;
        self
    }

    pub fn with_max_peak(mut self, max_peak: f32) -> Self {
        self.max_peak = max_peak;
        self
    }

    pub fn with_adaptation(mut self, adaptation: f32) -> Self {
        self.adaptation = adaptation;
        self
    }

    pub fn with_key(mut self, key: f32) -> Self {
        self.key = key;
        self
    }

    pub fn with_bounds(mut self, least_adapted: f32, most_adapted: f32) -> Self {
        self.least_adapted = least_adapted;
        self.most_adapted = most_adapted;
        self
    }

    pub fn with_tone_map(mut self, tone_map: ToneMap) -> Self {
        self.tone_map = tone_map;
        self
    }

    pub fn with_speeds(mut self, dark_speed: f32, light_speed: f32) -> Self {
        self.dark_speed = dark_speed;
        self.light_speed = light_speed;
        self
    }
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct MeasureUniforms {
    delta_time: f32,
    key: f32,
    strength: f32,
    least: f32,
    most: f32,
    speed_dark: f32,
    speed_light: f32,
    reset: u32,
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct DrawUniforms {
    exposure: f32,
    gamma: f32,
    knee: f32,
    dark_gamma: f32,
    most: f32,
    max_peak: f32,
    tone_map: u32,
    _pad: f32,
}

struct ExposureGpu {
    device: horizon_gpu::Device,
    format: horizon_gpu::TextureFormat,
    measure_layout: horizon_gpu::BindGroupLayout,
    measure_pipeline: horizon_gpu::ComputePipeline,
    measure_uniform: horizon_gpu::Buffer,
    draw_layout: horizon_gpu::BindGroupLayout,
    draw_pipeline: horizon_gpu::RenderPipeline,
    draw_uniform: horizon_gpu::Buffer,
    sampler: horizon_gpu::Sampler,
    adapted: horizon_gpu::Buffer,
}

impl ExposureGpu {
    fn new(gpu: &GraphicsDevice, format: horizon_gpu::TextureFormat) -> Result<Self, GraphicsError> {
        let device = &gpu.device;
        if device.limits().max_storage_buffers_per_shader_stage < 1 {
            return Err(GraphicsError::Readback(
                "exposure effect requires at least 1 storage buffer per shader stage".into(),
            ));
        }

        let measure_shader = device.create_shader_module(horizon_gpu::ShaderModuleDescriptor {
            label: Some("Horizon exposure measure"),
            source: horizon_gpu::ShaderSource::Wgsl(EXPOSURE_MEASURE_WGSL.into()),
        });
        let measure_layout = device.create_bind_group_layout(&horizon_gpu::BindGroupLayoutDescriptor {
            label: Some("Horizon exposure measure bgl"),
            entries: &[
                horizon_gpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: horizon_gpu::ShaderStages::COMPUTE,
                    ty: horizon_gpu::BindingType::Texture {
                        sample_type: horizon_gpu::TextureSampleType::Float { filterable: true },
                        view_dimension: horizon_gpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                horizon_gpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: horizon_gpu::ShaderStages::COMPUTE,
                    ty: horizon_gpu::BindingType::Sampler(horizon_gpu::SamplerBindingType::Filtering),
                    count: None,
                },
                horizon_gpu::BindGroupLayoutEntry {
                    binding: 2,
                    visibility: horizon_gpu::ShaderStages::COMPUTE,
                    ty: horizon_gpu::BindingType::Buffer {
                        ty: horizon_gpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
                horizon_gpu::BindGroupLayoutEntry {
                    binding: 3,
                    visibility: horizon_gpu::ShaderStages::COMPUTE,
                    ty: horizon_gpu::BindingType::Buffer {
                        ty: horizon_gpu::BufferBindingType::Storage { read_only: false },
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
            ],
        });
        let measure_pipeline_layout =
            device.create_pipeline_layout(&horizon_gpu::PipelineLayoutDescriptor {
                label: Some("Horizon exposure measure layout"),
                bind_group_layouts: &[Some(&measure_layout)],
                immediate_size: 0,
            });
        let measure_pipeline = device.create_compute_pipeline(&horizon_gpu::ComputePipelineDescriptor {
            label: Some("Horizon exposure measure"),
            layout: Some(&measure_pipeline_layout),
            module: &measure_shader,
            entry_point: Some("cs_main"),
            compilation_options: Default::default(),
            cache: crate::graphics::pipeline_store::of(device).cache(),
        });

        let draw_shader = device.create_shader_module(horizon_gpu::ShaderModuleDescriptor {
            label: Some("Horizon exposure draw"),
            source: horizon_gpu::ShaderSource::Wgsl(format!("{TONE_MAP_WGSL}{EXPOSURE_DRAW_WGSL}").into()),
        });
        let draw_layout = device.create_bind_group_layout(&horizon_gpu::BindGroupLayoutDescriptor {
            label: Some("Horizon exposure draw bgl"),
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
                horizon_gpu::BindGroupLayoutEntry {
                    binding: 3,
                    visibility: horizon_gpu::ShaderStages::FRAGMENT,
                    ty: horizon_gpu::BindingType::Buffer {
                        ty: horizon_gpu::BufferBindingType::Storage { read_only: true },
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
            ],
        });
        let draw_pipeline_layout = device.create_pipeline_layout(&horizon_gpu::PipelineLayoutDescriptor {
            label: Some("Horizon exposure draw layout"),
            bind_group_layouts: &[Some(&draw_layout)],
            immediate_size: 0,
        });
        let draw_pipeline = device.create_render_pipeline(&horizon_gpu::RenderPipelineDescriptor {
            label: Some("Horizon exposure draw"),
            layout: Some(&draw_pipeline_layout),
            vertex: horizon_gpu::VertexState {
                module: &draw_shader,
                entry_point: Some("vs_main"),
                compilation_options: Default::default(),
                buffers: &[],
            },
            fragment: Some(horizon_gpu::FragmentState {
                module: &draw_shader,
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
            label: Some("Horizon exposure sampler"),
            address_mode_u: horizon_gpu::AddressMode::ClampToEdge,
            address_mode_v: horizon_gpu::AddressMode::ClampToEdge,
            mag_filter: horizon_gpu::FilterMode::Linear,
            min_filter: horizon_gpu::FilterMode::Linear,
            ..Default::default()
        });
        let measure_uniform = device.create_buffer(&horizon_gpu::BufferDescriptor {
            label: Some("Horizon exposure measure uniforms"),
            size: size_of::<MeasureUniforms>() as u64,
            usage: horizon_gpu::BufferUsages::UNIFORM | horizon_gpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let draw_uniform = device.create_buffer(&horizon_gpu::BufferDescriptor {
            label: Some("Horizon exposure draw uniforms"),
            size: size_of::<DrawUniforms>() as u64,
            usage: horizon_gpu::BufferUsages::UNIFORM | horizon_gpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let adapted = device.create_buffer(&horizon_gpu::BufferDescriptor {
            label: Some("Horizon exposure adapted"),
            size: 16,
            usage: horizon_gpu::BufferUsages::STORAGE | horizon_gpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let initial: [f32; 4] = [1.0, 0.0, 0.0, 0.0];
        gpu.queue
            .write_buffer(&adapted, 0, bytemuck::bytes_of(&initial));

        Ok(Self {
            device: device.clone(),
            format,
            measure_layout,
            measure_pipeline,
            measure_uniform,
            draw_layout,
            draw_pipeline,
            draw_uniform,
            sampler,
            adapted,
        })
    }
}

/// WebGPU auto-exposure, highlight knee roll-off, and gamma tone-curve post effect,
/// mirroring C# `Horizon.Rendering.PostProcessing.ExposureEffect`.
pub struct ExposureEffect {
    pub params: ExposureParams,
    reset: bool,
    gpu: Option<ExposureGpu>,
}

impl Default for ExposureEffect {
    fn default() -> Self {
        Self::new(ExposureParams::default())
    }
}

impl ExposureEffect {
    pub fn new(params: ExposureParams) -> Self {
        Self {
            params,
            reset: true,
            gpu: None,
        }
    }

    pub fn with_params(mut self, params: ExposureParams) -> Self {
        self.params = params;
        self
    }

    /// Restarts temporal eye adaptation from the next frame instead of easing from the previous value.
    pub fn reset(&mut self) {
        self.reset = true;
    }

    /// Releases GPU buffers and pipelines.
    pub fn release(&mut self) {
        self.gpu = None;
        self.reset = true;
    }

    fn ensure_gpu(
        &mut self,
        gpu: &GraphicsDevice,
        format: horizon_gpu::TextureFormat,
    ) -> Result<&ExposureGpu, GraphicsError> {
        let rebuild = self
            .gpu
            .as_ref()
            .is_none_or(|existing| existing.device != gpu.device || existing.format != format);
        if rebuild {
            self.gpu = Some(ExposureGpu::new(gpu, format)?);
            self.reset = true;
        }
        self.gpu
            .as_ref()
            .ok_or_else(|| GraphicsError::Readback("exposure GPU state missing".into()))
    }
}

fn sanitize(value: f32, fallback: f32) -> f32 {
    if value.is_finite() { value } else { fallback }
}

impl GraphicsPostEffect for ExposureEffect {
    fn render(&mut self, ctx: &GraphicsPostContext<'_>) -> Result<(), GraphicsError> {
        if self.params.is_identity() {
            return blit(ctx.gpu, ctx.source, ctx.output);
        }

        let reset = self.reset;
        let params = self.params;
        let gpu_res = self.ensure_gpu(ctx.gpu, ctx.output.format())?;

        let adaptation = sanitize(params.adaptation, 0.5).clamp(0.0, 1.0);
        let least = sanitize(params.least_adapted, 0.8).max(0.01);
        let most = sanitize(params.most_adapted, 1.6).max(least);
        let key = sanitize(params.key, 0.35).max(0.001);
        let dark_speed = sanitize(params.dark_speed, 0.6).max(0.0);
        let light_speed = sanitize(params.light_speed, 1.8).max(0.0);
        let dt = sanitize(ctx.dt, 0.0).clamp(0.0, 0.25);

        let exposure = sanitize(params.exposure, 1.0).max(0.0);
        let gamma = sanitize(params.gamma, 1.0).max(0.05);
        let knee = sanitize(params.knee, 0.8).clamp(0.0, 1.0);
        let dark_gamma = sanitize(params.dark_gamma, 1.0).max(0.05);
        let max_peak = sanitize(params.max_peak, 1.0).max(0.001);

        if adaptation > 0.0 {
            let measure_uniforms = MeasureUniforms {
                delta_time: dt,
                key,
                strength: adaptation,
                least,
                most,
                speed_dark: dark_speed,
                speed_light: light_speed,
                reset: u32::from(reset),
            };
            ctx.gpu.queue.write_buffer(
                &gpu_res.measure_uniform,
                0,
                bytemuck::bytes_of(&measure_uniforms),
            );
        } else if reset {
            let neutral: [f32; 4] = [1.0, 0.0, 0.0, 0.0];
            ctx.gpu
                .queue
                .write_buffer(&gpu_res.adapted, 0, bytemuck::bytes_of(&neutral));
        }

        let draw_uniforms = DrawUniforms {
            exposure,
            gamma,
            knee,
            dark_gamma,
            most: most.max(1.001),
            max_peak,
            tone_map: params.tone_map as u32,
            _pad: 0.0,
        };
        ctx.gpu
            .queue
            .write_buffer(&gpu_res.draw_uniform, 0, bytemuck::bytes_of(&draw_uniforms));

        let mut encoder = ctx.gpu.encoder("Horizon exposure");
        if adaptation > 0.0 {
            let measure_bg = ctx
                .gpu
                .device
                .create_bind_group(&horizon_gpu::BindGroupDescriptor {
                    label: Some("Horizon exposure measure"),
                    layout: &gpu_res.measure_layout,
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
                            resource: gpu_res.measure_uniform.as_entire_binding(),
                        },
                        horizon_gpu::BindGroupEntry {
                            binding: 3,
                            resource: gpu_res.adapted.as_entire_binding(),
                        },
                    ],
                });
            let mut cpass = encoder.begin_compute_pass(&horizon_gpu::ComputePassDescriptor {
                label: Some("Horizon exposure measure"),
                timestamp_writes: None,
            });
            cpass.set_pipeline(&gpu_res.measure_pipeline);
            cpass.set_bind_group(0, &measure_bg, &[]);
            cpass.dispatch_workgroups(1, 1, 1);
        }

        let draw_bg = ctx
            .gpu
            .device
            .create_bind_group(&horizon_gpu::BindGroupDescriptor {
                label: Some("Horizon exposure draw"),
                layout: &gpu_res.draw_layout,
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
                        resource: gpu_res.draw_uniform.as_entire_binding(),
                    },
                    horizon_gpu::BindGroupEntry {
                        binding: 3,
                        resource: gpu_res.adapted.as_entire_binding(),
                    },
                ],
            });
        {
            let mut rpass = encoder.begin_render_pass(&horizon_gpu::RenderPassDescriptor {
                label: Some("Horizon exposure draw"),
                color_attachments: &[Some(horizon_gpu::RenderPassColorAttachment {
                    view: ctx.output.view(),
                    depth_slice: None,
                    resolve_target: None,
                    ops: horizon_gpu::Operations {
                        load: horizon_gpu::LoadOp::Clear(horizon_gpu::Color::TRANSPARENT),
                        store: horizon_gpu::StoreOp::Store,
                    },
                })],
                ..Default::default()
            });
            rpass.set_pipeline(&gpu_res.draw_pipeline);
            rpass.set_bind_group(0, &draw_bg, &[]);
            rpass.draw(0..3, 0..1);
        }
        ctx.gpu.submit(encoder);
        self.reset = false;
        Ok(())
    }
}

impl PostPass2D for ExposureEffect {
    fn name(&self) -> &str {
        "exposure"
    }

    fn enabled(&self) -> bool {
        !self.params.is_identity()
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
        <Self as GraphicsPostEffect>::render(self, &gctx)
    }
}

const EXPOSURE_MEASURE_WGSL: &str = r#"
struct MeasureParams {
    delta_time: f32,
    key: f32,
    strength: f32,
    least: f32,
    most: f32,
    speed_dark: f32,
    speed_light: f32,
    reset: u32,
};

struct AdaptedState {
    value: f32,
    _pad0: f32,
    _pad1: f32,
    _pad2: f32,
};

@group(0) @binding(0) var source_tex: texture_2d<f32>;
@group(0) @binding(1) var source_samp: sampler;
@group(0) @binding(2) var<uniform> params: MeasureParams;
@group(0) @binding(3) var<storage, read_write> state: AdaptedState;

var<workgroup> sums: array<f32, 256>;
var<workgroup> weights: array<f32, 256>;

fn luminance(c: vec3<f32>) -> f32 {
    return dot(max(c, vec3<f32>(0.0)), vec3<f32>(0.2126, 0.7152, 0.0722));
}

@compute @workgroup_size(16, 16, 1)
fn cs_main(@builtin(local_invocation_id) id: vec3<u32>) {
    let me = id.x + id.y * 16u;
    var sum = 0.0;
    var weight = 0.0;
    for (var j: u32 = 0u; j < 4u; j = j + 1u) {
        let cell_u = id.xy * 4u + vec2<u32>(j & 1u, j >> 1u) * 2u;
        let cell = vec2<f32>(cell_u) + vec2<f32>(0.5);
        let uv = (cell + vec2<f32>(0.5)) / 64.0;
        let c = textureSampleLevel(source_tex, source_samp, uv, 0.0).rgb;
        let centered = uv - vec2<f32>(0.5);
        let w = 1.0 - saturate(dot(centered, centered) * 2.2);
        sum = sum + log2(luminance(c) + 1e-4) * w;
        weight = weight + w;
    }

    sums[me] = sum;
    weights[me] = weight;
    workgroupBarrier();

    var stride: u32 = 128u;
    loop {
        if (stride == 0u) {
            break;
        }
        if (me < stride) {
            sums[me] = sums[me] + sums[me + stride];
            weights[me] = weights[me] + weights[me + stride];
        }
        workgroupBarrier();
        stride = stride >> 1u;
    }

    if (me != 0u) {
        return;
    }

    let average = exp2(sums[0] / max(weights[0], 1e-4));
    let desired = clamp(
        pow(params.key / max(average, 1e-4), params.strength),
        params.least,
        params.most
    );
    var current = state.value;
    if (!(current > 0.0) || params.reset != 0u) {
        current = desired;
    }

    let dt = clamp(params.delta_time, 0.0, 0.25);
    let speed = select(params.speed_light, params.speed_dark, desired > current);
    state.value = mix(current, desired, 1.0 - exp(-dt * speed));
}
"#;

const EXPOSURE_DRAW_WGSL: &str = r#"
struct DrawParams {
    exposure: f32,
    gamma: f32,
    knee: f32,
    dark_gamma: f32,
    most: f32,
    max_peak: f32,
    tone_map: u32,
    _pad: f32,
};

struct AdaptedState {
    value: f32,
    _pad0: f32,
    _pad1: f32,
    _pad2: f32,
};

@group(0) @binding(0) var source_tex: texture_2d<f32>;
@group(0) @binding(1) var source_samp: sampler;
@group(0) @binding(2) var<uniform> params: DrawParams;
@group(0) @binding(3) var<storage, read> state: AdaptedState;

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
    let source = textureSample(source_tex, source_samp, in.uv);
    var adapted = state.value;
    if (!(adapted > 0.0)) {
        adapted = 1.0;
    }
    var color = tone_map(source.rgb * (params.exposure * adapted), params.tone_map);

    let max_peak = select(1.0, params.max_peak, params.max_peak > 0.001);
    let knee = clamp(params.knee, 0.0, 1.0) * max_peak;
    let brightest = max(color.r, max(color.g, color.b));
    if (params.knee < 1.0 && brightest > knee) {
        let head = max(max_peak - knee, 0.001);
        let rolled = knee + head * (1.0 - exp(-(brightest - knee) / head));
        color = color * (rolled / brightest);
    }

    let dark = saturate((adapted - 1.0) / max(params.most - 1.0, 1e-3));
    let gamma = params.gamma * mix(1.0, params.dark_gamma, dark);
    color = pow(max(color, vec3<f32>(0.0)), vec3<f32>(1.0 / max(gamma, 0.05)));
    return vec4<f32>(color, source.a);
}
"#;
