use glam::Vec2;
use horizon_core::{Color, Rect};
use horizon_graphics::{GraphicsDevice, GraphicsError, RenderTarget, wgpu};

/// Sampling filter used when resolving an offscreen target onto the output view.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum ResolveFilter {
    /// Point sampling (`FilterMode::Nearest`) for crisp pixel-art scaling.
    Nearest,
    /// Bilinear sampling (`FilterMode::Linear`) for smooth scaling.
    #[default]
    Linear,
}

impl ResolveFilter {
    pub const POINT: Self = Self::Nearest;
}

/// How an offscreen target is mapped into the output viewport.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum ResolveFit {
    #[default]
    Stretch,
    Contain,
    Cover,
    /// Integer-multiple scaling centered in the output viewport (falls back to `Contain` if smaller than source).
    IntegerContain,
}

/// Transform applied when resolving an offscreen target onto the output viewport.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct ResolveTransform {
    /// Clockwise/CCW screen roll in degrees around the resolved quad center.
    pub rotation_degrees: f32,
    /// Additional scale multiplier around center (`1.0` = identity).
    pub scale: Vec2,
    /// Pixel offset in output space.
    pub offset: Vec2,
}

impl ResolveTransform {
    pub const IDENTITY: Self = Self {
        rotation_degrees: 0.0,
        scale: Vec2::ONE,
        offset: Vec2::ZERO,
    };
}

/// Computes the pixel coverage rectangle for `source` inside `output` under `fit`.
pub fn coverage_rect(source: [u32; 2], output: [u32; 2], fit: ResolveFit) -> Rect {
    let out_w = output[0].max(1) as f32;
    let out_h = output[1].max(1) as f32;
    let src_w = source[0].max(1) as f32;
    let src_h = source[1].max(1) as f32;
    match fit {
        ResolveFit::Stretch => Rect::new(0.0, 0.0, out_w, out_h),
        ResolveFit::Contain => {
            let scale = (out_w / src_w).min(out_h / src_h);
            let w = src_w * scale;
            let h = src_h * scale;
            Rect::new((out_w - w) * 0.5, (out_h - h) * 0.5, w, h)
        }
        ResolveFit::Cover => {
            let scale = (out_w / src_w).max(out_h / src_h);
            let w = src_w * scale;
            let h = src_h * scale;
            Rect::new((out_w - w) * 0.5, (out_h - h) * 0.5, w, h)
        }
        ResolveFit::IntegerContain => {
            let raw = (out_w / src_w).min(out_h / src_h);
            let scale = if raw >= 1.0 { raw.floor() } else { raw };
            let w = src_w * scale;
            let h = src_h * scale;
            Rect::new((out_w - w) * 0.5, (out_h - h) * 0.5, w, h)
        }
    }
}

pub(crate) fn words_to_bytes<const N: usize>(words: [u32; N]) -> Vec<u8> {
    let mut bytes = Vec::with_capacity(N * 4);
    for word in words {
        bytes.extend_from_slice(&word.to_le_bytes());
    }
    bytes
}

struct CachedBindGroup {
    target_id: u64,
    filter: ResolveFilter,
    group: wgpu::BindGroup,
}

/// Core WebGPU fullscreen/viewport resolve pass from an RGBA8 [`RenderTarget`] to an output view.
pub(crate) struct CompositePass {
    pub(crate) linear_surface: bool,
    output_format: wgpu::TextureFormat,
    bind_group_layout: wgpu::BindGroupLayout,
    pipeline: wgpu::RenderPipeline,
    uniform_buffer: wgpu::Buffer,
    nearest: wgpu::Sampler,
    linear: wgpu::Sampler,
    cached_groups: Vec<CachedBindGroup>,
}

impl CompositePass {
    const MAX_CACHED_GROUPS: usize = 16;

    pub(crate) fn new(gpu: &GraphicsDevice, output_format: wgpu::TextureFormat) -> Self {
        let device = &gpu.device;
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("Horizon 2D resolve"),
            source: wgpu::ShaderSource::Wgsl(RESOLVE_WGSL.into()),
        });

        let bind_group_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("Horizon 2D resolve bgl"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 2,
                    visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
            ],
        });

        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("Horizon 2D resolve layout"),
            bind_group_layouts: &[Some(&bind_group_layout)],
            immediate_size: 0,
        });

        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("Horizon 2D resolve pipeline"),
            layout: Some(&pipeline_layout),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs_main"),
                compilation_options: Default::default(),
                buffers: &[],
            },
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("fs_main"),
                compilation_options: Default::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format: output_format,
                    blend: Some(wgpu::BlendState::PREMULTIPLIED_ALPHA_BLENDING),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            primitive: wgpu::PrimitiveState::default(),
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            multiview_mask: None,
            cache: crate::graphics::pipeline_store::of(device).cache(),
        });

        let uniform_buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("Horizon 2D resolve uniforms"),
            size: 48,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });

        let nearest = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("Horizon 2D resolve nearest"),
            mag_filter: wgpu::FilterMode::Nearest,
            min_filter: wgpu::FilterMode::Nearest,
            ..Default::default()
        });
        let linear = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("Horizon 2D resolve linear"),
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            ..Default::default()
        });

        Self {
            linear_surface: false,
            output_format,
            bind_group_layout,
            pipeline,
            uniform_buffer,
            nearest,
            linear,
            cached_groups: Vec::new(),
        }
    }

    pub(crate) fn evict_ids(&mut self, ids: &[u64]) {
        if !ids.is_empty() {
            self.cached_groups
                .retain(|entry| !ids.contains(&entry.target_id));
        }
    }

    pub(crate) fn output_format(&self) -> wgpu::TextureFormat {
        self.output_format
    }

    pub(crate) fn draw(
        &mut self,
        gpu: &GraphicsDevice,
        target_id: u64,
        source: &RenderTarget,
        output_view: &wgpu::TextureView,
        output_extent: [u32; 2],
        coverage: Rect,
        transform: ResolveTransform,
        filter: ResolveFilter,
        clear: Option<Color>,
    ) -> Result<(), GraphicsError> {
        let limit = gpu.device.limits().max_texture_dimension_2d;
        if output_extent[0] == 0
            || output_extent[1] == 0
            || output_extent[0] > limit
            || output_extent[1] > limit
        {
            return Err(GraphicsError::Size {
                width: output_extent[0],
                height: output_extent[1],
                limit,
            });
        }
        let out_w = output_extent[0] as f32;
        let out_h = output_extent[1] as f32;
        let scale = Vec2::new(
            if transform.scale.x.is_finite() && transform.scale.x > 0.0 {
                transform.scale.x
            } else {
                1.0
            },
            if transform.scale.y.is_finite() && transform.scale.y > 0.0 {
                transform.scale.y
            } else {
                1.0
            },
        );
        let half_size = coverage.size() * 0.5 * scale;
        let center = coverage.center() + transform.offset;
        let rot = if transform.rotation_degrees.is_finite() {
            transform.rotation_degrees.to_radians()
        } else {
            0.0
        };
        let (sin_r, cos_r) = rot.sin_cos();
        let srgb = u32::from(self.linear_surface || self.output_format.has_srgb_suffix());

        let uniform_bytes = words_to_bytes([
            center.x.to_bits(),
            center.y.to_bits(),
            half_size.x.to_bits(),
            half_size.y.to_bits(),
            out_w.to_bits(),
            out_h.to_bits(),
            cos_r.to_bits(),
            sin_r.to_bits(),
            srgb,
            0,
            0,
            0,
        ]);
        gpu.queue
            .write_buffer(&self.uniform_buffer, 0, &uniform_bytes);

        let group_idx = self.ensure_bind_group(gpu, target_id, source, filter);
        let load = match clear {
            None => wgpu::LoadOp::Load,
            Some(c) => {
                let c = if self.linear_surface || self.output_format.has_srgb_suffix() {
                    c.linear()
                } else {
                    c
                }
                .premultiplied();
                wgpu::LoadOp::Clear(wgpu::Color {
                    r: f64::from(c.r),
                    g: f64::from(c.g),
                    b: f64::from(c.b),
                    a: f64::from(c.a),
                })
            }
        };

        let mut encoder = gpu.encoder("Horizon 2D resolve");
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("Horizon 2D resolve"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: output_view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load,
                        store: wgpu::StoreOp::Store,
                    },
                })],
                ..Default::default()
            });
            pass.set_pipeline(&self.pipeline);
            pass.set_bind_group(0, &self.cached_groups[group_idx].group, &[]);
            pass.draw(0..6, 0..1);
        }
        gpu.submit(encoder);
        Ok(())
    }

    fn ensure_bind_group(
        &mut self,
        gpu: &GraphicsDevice,
        target_id: u64,
        source: &RenderTarget,
        filter: ResolveFilter,
    ) -> usize {
        if let Some(pos) = self
            .cached_groups
            .iter()
            .position(|e| e.target_id == target_id && e.filter == filter)
        {
            return pos;
        }
        if self.cached_groups.len() >= Self::MAX_CACHED_GROUPS {
            self.cached_groups.remove(0);
        }
        let sampler = match filter {
            ResolveFilter::Nearest => &self.nearest,
            ResolveFilter::Linear => &self.linear,
        };
        let group = gpu.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("Horizon 2D resolve bg"),
            layout: &self.bind_group_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(source.view()),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::Sampler(sampler),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: self.uniform_buffer.as_entire_binding(),
                },
            ],
        });
        self.cached_groups.push(CachedBindGroup {
            target_id,
            filter,
            group,
        });
        self.cached_groups.len() - 1
    }
}

const RESOLVE_WGSL: &str = r#"
struct ResolveUniforms {
    center_half: vec4<f32>,
    output_rot: vec4<f32>,
    flags: vec4<u32>,
};

@group(0) @binding(0) var source_tex: texture_2d<f32>;
@group(0) @binding(1) var source_samp: sampler;
@group(0) @binding(2) var<uniform> uniforms: ResolveUniforms;

struct VsOut {
    @builtin(position) pos: vec4<f32>,
    @location(0) uv: vec2<f32>,
};

@vertex
fn vs_main(@builtin(vertex_index) vid: u32) -> VsOut {
    let corners = array<vec2<f32>, 6>(
        vec2<f32>(0.0, 0.0),
        vec2<f32>(1.0, 0.0),
        vec2<f32>(1.0, 1.0),
        vec2<f32>(0.0, 0.0),
        vec2<f32>(1.0, 1.0),
        vec2<f32>(0.0, 1.0)
    );
    let c = corners[vid];
    let local = (c * 2.0 - vec2<f32>(1.0, 1.0)) * uniforms.center_half.zw;
    let cos_r = uniforms.output_rot.z;
    let sin_r = uniforms.output_rot.w;
    let rotated = vec2<f32>(
        local.x * cos_r + local.y * sin_r,
        -local.x * sin_r + local.y * cos_r
    );
    let px = uniforms.center_half.xy + rotated;
    let ndc = vec2<f32>(
        (px.x / uniforms.output_rot.x) * 2.0 - 1.0,
        1.0 - (px.y / uniforms.output_rot.y) * 2.0
    );
    var out: VsOut;
    out.pos = vec4<f32>(ndc, 0.0, 1.0);
    out.uv = c;
    return out;
}

fn srgb_to_linear(c: vec3<f32>) -> vec3<f32> {
    return select(
        pow(max((c + 0.055) / 1.055, vec3<f32>(0.0)), vec3<f32>(2.4)),
        c / 12.92,
        c <= vec3<f32>(0.04045)
    );
}

@fragment
fn fs_main(in: VsOut) -> @location(0) vec4<f32> {
    let color = textureSample(source_tex, source_samp, in.uv);
    if uniforms.flags.x != 0u {
        let straight = select(vec3<f32>(0.0), color.rgb / color.a, color.a > 0.0);
        return vec4<f32>(srgb_to_linear(straight) * color.a, color.a);
    }
    return color;
}
"#;
