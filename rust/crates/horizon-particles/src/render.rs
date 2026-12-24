use glam::{Affine2, Vec2};
use horizon_graphics::{BlendMode, Canvas, Color, Image, Rect};

use crate::types::ParticleInstance;
#[cfg(feature = "graphics")]
use horizon_graphics::{GraphicsDevice, GraphicsError, RenderTarget, wgpu};
#[cfg(feature = "graphics")]
use std::num::NonZeroU64;

/// Visual style for drawing particle instances into a 2D [`Canvas`].
#[derive(Clone, Debug)]
#[derive(serde::Serialize, serde::Deserialize)]
pub struct ParticleStyle {
    /// Color at birth (`alive == 1`).
    pub start_color: Color,
    /// Color near death (`alive == 0`).
    pub end_color: Color,
    /// Half-size of the particle quad in world units.
    pub particle_size: f32,
    /// Optional sprite texture. When set, particles are drawn as tinted sprites.
    pub texture: Option<Image>,
    /// How far to stretch particles along velocity, in seconds of motion.
    pub stretch: f32,
    /// Maximum stretch length in world units.
    pub max_stretch: f32,
    /// Time offset (seconds) for interpolated rendering; negative draws slightly back along velocity.
    pub time_offset: f32,
}

impl Default for ParticleStyle {
    fn default() -> Self {
        Self {
            start_color: Color::WHITE,
            end_color: Color::WHITE,
            particle_size: 1.0,
            texture: None,
            stretch: 0.0,
            max_stretch: 32.0,
            time_offset: 0.0,
        }
    }
}

impl ParticleStyle {
    pub fn with_colors(mut self, start: Color, end: Color) -> Self {
        self.start_color = start;
        self.end_color = end;
        self
    }

    pub fn with_size(mut self, particle_size: f32) -> Self {
        self.particle_size = particle_size.max(0.0);
        self
    }

    pub fn with_texture(mut self, texture: Image) -> Self {
        self.texture = Some(texture);
        self
    }
}

/// Draws simulated particle instances into a [`Canvas`].
///
/// Dead instances (`alive <= 0`) are skipped. This is the CPU/Canvas draw bridge used when no
/// dedicated GPU particle renderer is active.
pub fn draw_particles(canvas: &mut Canvas, instances: &[ParticleInstance], style: &ParticleStyle) {
    let size = style.particle_size.max(0.0);
    if size <= 0.0 {
        return;
    }
    for p in instances {
        if p.alive <= 0.0 {
            continue;
        }
        let t = p.alive.clamp(0.0, 1.0);
        let mut color = lerp_color(style.end_color, style.start_color, t);
        // Fade alpha out over lifetime (matches particle fade behavior).
        color.a *= t;

        let center = p.offset + p.velocity * style.time_offset;
        let (rect, rotation) =
            particle_rect(center, p.velocity, size, style.stretch, style.max_stretch);

        if let Some(texture) = &style.texture {
            if rotation.abs() <= 1e-5 {
                canvas.sprite(
                    texture,
                    Rect::new(0.0, 0.0, texture.size().x, texture.size().y),
                    rect,
                    color,
                );
            } else {
                canvas.transformed(
                    glam::Affine2::from_angle_translation(rotation, rect.center()),
                    |c| {
                        let local = Rect::new(
                            -rect.width * 0.5,
                            -rect.height * 0.5,
                            rect.width,
                            rect.height,
                        );
                        c.sprite(
                            texture,
                            Rect::new(0.0, 0.0, texture.size().x, texture.size().y),
                            local,
                            color,
                        );
                    },
                );
            }
        } else if rotation.abs() <= 1e-5 {
            // Unstretched particles are cheap quads/circles; stretched ones become rotated rects.
            if style.stretch <= 0.0 {
                canvas.circle(center, size, color);
            } else {
                canvas.fill_rect(rect, color);
            }
        } else {
            canvas.transformed(
                glam::Affine2::from_angle_translation(rotation, rect.center()),
                |c| {
                    let local = Rect::new(
                        -rect.width * 0.5,
                        -rect.height * 0.5,
                        rect.width,
                        rect.height,
                    );
                    c.fill_rect(local, color);
                },
            );
        }
    }
}

fn particle_rect(
    center: Vec2,
    velocity: Vec2,
    half_size: f32,
    stretch: f32,
    max_stretch: f32,
) -> (Rect, f32) {
    let base = half_size * 2.0;
    let speed = velocity.length();
    let mut length = base;
    let mut rotation = 0.0;
    if stretch > 0.0 && speed > 1e-5 {
        let stretched = (speed * stretch).min(max_stretch.max(base));
        length = stretched.max(base);
        rotation = velocity.y.atan2(velocity.x);
    }
    // Build an axis-aligned rect in local space centered on `center`, rotated by `rotation` at draw time.
    let rect = if rotation.abs() <= 1e-5 {
        Rect::new(center.x - length * 0.5, center.y - base * 0.5, length, base)
    } else {
        Rect::new(center.x - length * 0.5, center.y - base * 0.5, length, base)
    };
    (rect, rotation)
}

fn lerp_color(a: Color, b: Color, t: f32) -> Color {
    let t = t.clamp(0.0, 1.0);
    Color {
        r: a.r + (b.r - a.r) * t,
        g: a.g + (b.g - a.g) * t,
        b: a.b + (b.b - a.b) * t,
        a: a.a + (b.a - a.a) * t,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn draw_particles_skips_dead_and_emits_quads() {
        let mut canvas = Canvas::new();
        let instances = vec![
            ParticleInstance {
                offset: Vec2::new(10.0, 10.0),
                alive: 1.0,
                padding: 0.0,
                velocity: Vec2::ZERO,
            },
            ParticleInstance {
                offset: Vec2::new(20.0, 10.0),
                alive: 0.0,
                padding: 0.0,
                velocity: Vec2::ZERO,
            },
        ];
        draw_particles(&mut canvas, &instances, &ParticleStyle::default());
        assert_eq!(canvas.len(), 1);
    }

    #[test]
    fn draw_particles_stretches_moving_particle() {
        let mut canvas = Canvas::new();
        let instances = vec![ParticleInstance {
            offset: Vec2::new(0.0, 0.0),
            alive: 0.5,
            padding: 0.0,
            velocity: Vec2::new(100.0, 0.0),
        }];
        let style = ParticleStyle {
            stretch: 0.1,
            max_stretch: 50.0,
            particle_size: 2.0,
            ..ParticleStyle::default()
        };
        draw_particles(&mut canvas, &instances, &style);
        assert_eq!(canvas.len(), 1);
    }
}

/// One GPU particle draw entry submitted to [`ParticleRenderer2D::render_batch`].
#[cfg(feature = "graphics")]
pub struct ParticleBatchItem<'a> {
    pub simulator: &'a crate::gpu::GpuParticleSimulator,
    pub count: u32,
    pub style: &'a ParticleStyle,
    pub transform: Affine2,
    pub blend: BlendMode,
    pub clip: Option<Rect>,
}

#[cfg(feature = "graphics")]
struct CachedSimGroup {
    simulator_id: u64,
    group: wgpu::BindGroup,
}

/// WebGPU instanced particle renderer. Consumes GPU simulator instance buffers directly (no readback).
#[cfg(feature = "graphics")]
pub struct ParticleRenderer2D {
    device: wgpu::Device,
    shader: wgpu::ShaderModule,
    bind_group_layout: wgpu::BindGroupLayout,
    pipeline_layout: wgpu::PipelineLayout,
    pipelines: [Option<wgpu::RenderPipeline>; 5],
    uniform_stride: u64,
    uniform: wgpu::Buffer,
    uniform_capacity: usize,
    uniform_scratch: Vec<u8>,
    cached_groups: Vec<CachedSimGroup>,
    format: wgpu::TextureFormat,
}

#[cfg(feature = "graphics")]
impl std::fmt::Debug for ParticleRenderer2D {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ParticleRenderer2D")
            .field("format", &self.format)
            .field("uniform_capacity", &self.uniform_capacity)
            .field("cached_groups", &self.cached_groups.len())
            .finish()
    }
}

#[cfg(feature = "graphics")]
#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct ParticleUniform {
    screen: [f32; 2],
    scale: f32,
    time_offset: f32,
    start_color: [f32; 4],
    end_color: [f32; 4],
    particle_size: f32,
    stretch: f32,
    max_stretch: f32,
    _pad0: f32,
    mat_x: [f32; 2],
    mat_y: [f32; 2],
    origin: [f32; 2],
    _pad1: [f32; 2],
    count: u32,
    srgb: u32,
    premult: u32,
    _pad2: u32,
}

#[cfg(feature = "graphics")]
fn blend_index(mode: BlendMode) -> usize {
    match mode {
        BlendMode::Alpha | BlendMode::SubpixelErase | BlendMode::SubpixelInk => 0,
        BlendMode::Additive => 1,
        BlendMode::Replace => 2,
        BlendMode::Premultiplied => 3,
        BlendMode::Multiply => 4,
    }
}

#[cfg(feature = "graphics")]
fn blend_state(mode: BlendMode) -> Option<wgpu::BlendState> {
    match mode {
        BlendMode::Alpha | BlendMode::SubpixelErase | BlendMode::SubpixelInk => {
            Some(wgpu::BlendState::ALPHA_BLENDING)
        }
        BlendMode::Premultiplied => Some(wgpu::BlendState::PREMULTIPLIED_ALPHA_BLENDING),
        BlendMode::Replace => None,
        BlendMode::Multiply => Some(wgpu::BlendState {
            color: wgpu::BlendComponent {
                src_factor: wgpu::BlendFactor::Dst,
                dst_factor: wgpu::BlendFactor::OneMinusSrcAlpha,
                operation: wgpu::BlendOperation::Add,
            },
            alpha: wgpu::BlendComponent::OVER,
        }),
        BlendMode::Additive => Some(wgpu::BlendState {
            color: wgpu::BlendComponent {
                src_factor: wgpu::BlendFactor::SrcAlpha,
                dst_factor: wgpu::BlendFactor::One,
                operation: wgpu::BlendOperation::Add,
            },
            alpha: wgpu::BlendComponent::OVER,
        }),
    }
}

#[cfg(feature = "graphics")]
fn create_uniform_buffer(device: &wgpu::Device, bytes: u64) -> wgpu::Buffer {
    device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("horizon-particles-render-uniform"),
        size: bytes,
        usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    })
}

#[cfg(feature = "graphics")]
impl ParticleRenderer2D {
    const INITIAL_UNIFORM_CAPACITY: usize = 8;
    const MAX_CACHED_GROUPS: usize = 64;

    pub fn new(device: &GraphicsDevice, format: wgpu::TextureFormat) -> Self {
        let shader = device
            .device
            .create_shader_module(wgpu::ShaderModuleDescriptor {
                label: Some("horizon-particles-render"),
                source: wgpu::ShaderSource::Wgsl(PARTICLE_RENDER_WGSL.into()),
            });
        let align = u64::from(device.device.limits().min_uniform_buffer_offset_alignment).max(1);
        let uniform_stride =
            (std::mem::size_of::<ParticleUniform>() as u64).next_multiple_of(align);
        let bind_group_layout =
            device
                .device
                .create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                    label: Some("horizon-particles-render-bgl"),
                    entries: &[
                        wgpu::BindGroupLayoutEntry {
                            binding: 0,
                            visibility: wgpu::ShaderStages::VERTEX | wgpu::ShaderStages::FRAGMENT,
                            ty: wgpu::BindingType::Buffer {
                                ty: wgpu::BufferBindingType::Uniform,
                                has_dynamic_offset: true,
                                min_binding_size: NonZeroU64::new(
                                    std::mem::size_of::<ParticleUniform>() as u64,
                                ),
                            },
                            count: None,
                        },
                        wgpu::BindGroupLayoutEntry {
                            binding: 1,
                            visibility: wgpu::ShaderStages::VERTEX,
                            ty: wgpu::BindingType::Buffer {
                                ty: wgpu::BufferBindingType::Storage { read_only: true },
                                has_dynamic_offset: false,
                                min_binding_size: None,
                            },
                            count: None,
                        },
                    ],
                });
        let pipeline_layout =
            device
                .device
                .create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                    label: Some("horizon-particles-render-pl"),
                    bind_group_layouts: &[Some(&bind_group_layout)],
                    immediate_size: 0,
                });
        let uniform = create_uniform_buffer(
            &device.device,
            uniform_stride * Self::INITIAL_UNIFORM_CAPACITY as u64,
        );
        let mut renderer = Self {
            device: device.device.clone(),
            shader,
            bind_group_layout,
            pipeline_layout,
            pipelines: Default::default(),
            uniform_stride,
            uniform,
            uniform_capacity: Self::INITIAL_UNIFORM_CAPACITY,
            uniform_scratch: Vec::new(),
            cached_groups: Vec::new(),
            format,
        };
        let _ = renderer.ensure_pipeline(BlendMode::Alpha);
        renderer
    }

    pub fn matches_device(&self, device: &GraphicsDevice, format: wgpu::TextureFormat) -> bool {
        self.device == device.device && self.format == format
    }

    fn ensure_pipeline(&mut self, mode: BlendMode) -> usize {
        let idx = blend_index(mode);
        if self.pipelines[idx].is_none() {
            let pipeline = self
                .device
                .create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                    label: Some("horizon-particles-render"),
                    layout: Some(&self.pipeline_layout),
                    vertex: wgpu::VertexState {
                        module: &self.shader,
                        entry_point: Some("vs"),
                        compilation_options: wgpu::PipelineCompilationOptions::default(),
                        buffers: &[],
                    },
                    fragment: Some(wgpu::FragmentState {
                        module: &self.shader,
                        entry_point: Some("fs"),
                        compilation_options: wgpu::PipelineCompilationOptions::default(),
                        targets: &[Some(wgpu::ColorTargetState {
                            format: self.format,
                            blend: blend_state(mode),
                            write_mask: wgpu::ColorWrites::ALL,
                        })],
                    }),
                    primitive: wgpu::PrimitiveState::default(),
                    depth_stencil: None,
                    multisample: wgpu::MultisampleState::default(),
                    multiview_mask: None,
                    cache: horizon_graphics::pipeline_store::of(&self.device).cache(),
                });
            self.pipelines[idx] = Some(pipeline);
        }
        idx
    }

    fn ensure_uniform_capacity(
        &mut self,
        device: &GraphicsDevice,
        needed: usize,
    ) -> Result<(), GraphicsError> {
        if needed <= self.uniform_capacity {
            return Ok(());
        }
        let next = needed
            .next_power_of_two()
            .max(Self::INITIAL_UNIFORM_CAPACITY);
        let bytes = self.uniform_stride * next as u64;
        if bytes > device.device.limits().max_buffer_size {
            return Err(GraphicsError::BufferSize { bytes });
        }
        self.uniform = create_uniform_buffer(&device.device, bytes);
        self.uniform_capacity = next;
        self.cached_groups.clear();
        Ok(())
    }

    fn ensure_bind_group(
        &mut self,
        device: &GraphicsDevice,
        simulator: &crate::gpu::GpuParticleSimulator,
    ) -> usize {
        let sim_id = simulator.id();
        if let Some(pos) = self
            .cached_groups
            .iter()
            .position(|entry| entry.simulator_id == sim_id)
        {
            return pos;
        }
        if self.cached_groups.len() >= Self::MAX_CACHED_GROUPS {
            self.cached_groups.remove(0);
        }
        let group = device.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("horizon-particles-render-bg"),
            layout: &self.bind_group_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                        buffer: &self.uniform,
                        offset: 0,
                        size: NonZeroU64::new(std::mem::size_of::<ParticleUniform>() as u64),
                    }),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: simulator.instances_buffer().as_entire_binding(),
                },
            ],
        });
        self.cached_groups.push(CachedSimGroup {
            simulator_id: sim_id,
            group,
        });
        self.cached_groups.len() - 1
    }

    /// Renders particles from a GPU simulator instance buffer into `target`.
    /// `count` is the number of instances to draw (usually simulator live count/capacity used).
    pub fn render(
        &mut self,
        device: &GraphicsDevice,
        target: &RenderTarget,
        simulator: &crate::gpu::GpuParticleSimulator,
        count: u32,
        style: &ParticleStyle,
        clear: Option<Color>,
    ) -> Result<(), GraphicsError> {
        self.render_to_view(
            device,
            target.view(),
            target.size(),
            1.0,
            Affine2::IDENTITY,
            BlendMode::Alpha,
            simulator,
            count,
            style,
            clear,
        )
    }

    /// Renders particles from a GPU simulator into an arbitrary texture view with explicit scale,
    /// camera/world `Affine2` transform, and `BlendMode`.
    #[allow(clippy::too_many_arguments)]
    pub fn render_to_view(
        &mut self,
        device: &GraphicsDevice,
        view: &wgpu::TextureView,
        extent: [u32; 2],
        scale: f32,
        transform: Affine2,
        blend: BlendMode,
        simulator: &crate::gpu::GpuParticleSimulator,
        count: u32,
        style: &ParticleStyle,
        clear: Option<Color>,
    ) -> Result<(), GraphicsError> {
        let item = ParticleBatchItem {
            simulator,
            count,
            style,
            transform,
            blend,
            clip: None,
        };
        let _ = self.render_batch(
            device,
            view,
            extent,
            scale,
            std::slice::from_ref(&item),
            clear,
        )?;
        Ok(())
    }

    /// Renders one or more GPU particle sources in a single WebGPU render pass without CPU readback.
    pub fn render_batch(
        &mut self,
        device: &GraphicsDevice,
        view: &wgpu::TextureView,
        extent: [u32; 2],
        scale: f32,
        sources: &[ParticleBatchItem<'_>],
        clear: Option<Color>,
    ) -> Result<u32, GraphicsError> {
        if !self.matches_device(device, self.format) {
            return Err(GraphicsError::Readback(
                "particle renderer device or format does not match active GraphicsDevice".into(),
            ));
        }
        let limit = device.device.limits().max_texture_dimension_2d;
        let [w, h] = extent;
        if w == 0 || h == 0 || w > limit || h > limit {
            return Err(GraphicsError::Size {
                width: w,
                height: h,
                limit,
            });
        }

        let scale = if scale.is_finite() && scale > 0.0 {
            scale
        } else {
            1.0
        };
        let srgb = u32::from(self.format.has_srgb_suffix());

        struct PreparedDraw {
            group_idx: usize,
            pipeline_idx: usize,
            uniform_offset: u32,
            scissor: [u32; 4],
            count: u32,
        }

        let mut draws: Vec<PreparedDraw> = Vec::with_capacity(sources.len());
        for src in sources {
            if !src.simulator.device_matches(device) {
                return Err(GraphicsError::Readback(
                    "GPU particle simulator belongs to a different or lost GraphicsDevice".into(),
                ));
            }
            let count = src.count.min(src.simulator.capacity());
            if count == 0 || src.style.particle_size <= 0.0 || !src.style.particle_size.is_finite()
            {
                continue;
            }
            let scissor = match src.clip {
                None => [0, 0, w, h],
                Some(clip) => match clip.pixel_bounds(scale, extent) {
                    Some(rect) => rect,
                    None => continue,
                },
            };
            let pipeline_idx = self.ensure_pipeline(src.blend);
            draws.push(PreparedDraw {
                group_idx: 0,
                pipeline_idx,
                uniform_offset: 0,
                scissor,
                count,
            });
        }

        if draws.is_empty() && clear.is_none() {
            return Ok(0);
        }

        self.ensure_uniform_capacity(device, draws.len().max(1))?;
        let stride = self.uniform_stride as usize;
        let needed_bytes = stride * draws.len().max(1);
        self.uniform_scratch.clear();
        self.uniform_scratch.resize(needed_bytes, 0);

        let mut draw_idx = 0usize;
        for src in sources {
            if !src.simulator.device_matches(device) {
                continue;
            }
            let count = src.count.min(src.simulator.capacity());
            if count == 0 || src.style.particle_size <= 0.0 || !src.style.particle_size.is_finite()
            {
                continue;
            }
            if let Some(clip) = src.clip
                && clip.pixel_bounds(scale, extent).is_none()
            {
                continue;
            }
            let size = src.style.particle_size.max(0.0);
            let stretch = if src.style.stretch.is_finite() {
                src.style.stretch.max(0.0)
            } else {
                0.0
            };
            let max_stretch = if src.style.max_stretch.is_finite() {
                src.style.max_stretch.max(size * 2.0)
            } else {
                size * 2.0
            };
            let time_offset = if src.style.time_offset.is_finite() {
                src.style.time_offset
            } else {
                0.0
            };
            let uniform = ParticleUniform {
                screen: [w as f32, h as f32],
                scale,
                time_offset,
                start_color: src.style.start_color.to_array(),
                end_color: src.style.end_color.to_array(),
                particle_size: size,
                stretch,
                max_stretch,
                _pad0: 0.0,
                mat_x: src.transform.x_axis.to_array(),
                mat_y: src.transform.y_axis.to_array(),
                origin: src.transform.translation.to_array(),
                _pad1: [0.0; 2],
                count,
                srgb,
                premult: u32::from(matches!(
                    src.blend,
                    BlendMode::Premultiplied | BlendMode::Multiply
                )),
                _pad2: 0,
            };
            let byte_offset = draw_idx * stride;
            self.uniform_scratch[byte_offset..byte_offset + std::mem::size_of::<ParticleUniform>()]
                .copy_from_slice(bytemuck::bytes_of(&uniform));
            draws[draw_idx].uniform_offset = byte_offset as u32;
            draws[draw_idx].group_idx = self.ensure_bind_group(device, src.simulator);
            draw_idx += 1;
        }

        if !draws.is_empty() {
            device.queue.write_buffer(
                &self.uniform,
                0,
                &self.uniform_scratch[..draws.len() * stride],
            );
        }

        let load = match clear {
            None => wgpu::LoadOp::Load,
            Some(c) => {
                let c = if self.format.has_srgb_suffix() {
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

        let mut encoder = device.encoder("horizon-particles-render");
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("horizon-particles-render-pass"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load,
                        store: wgpu::StoreOp::Store,
                    },
                })],
                ..Default::default()
            });
            let mut active_pipeline = None;
            let mut active_scissor = None;
            for draw in &draws {
                if active_pipeline != Some(draw.pipeline_idx) {
                    if let Some(pipeline) = self.pipelines[draw.pipeline_idx].as_ref() {
                        pass.set_pipeline(pipeline);
                    }
                    active_pipeline = Some(draw.pipeline_idx);
                }
                if active_scissor != Some(draw.scissor) {
                    let [sx, sy, sw, sh] = draw.scissor;
                    pass.set_scissor_rect(sx, sy, sw, sh);
                    active_scissor = Some(draw.scissor);
                }
                pass.set_bind_group(
                    0,
                    &self.cached_groups[draw.group_idx].group,
                    &[draw.uniform_offset],
                );
                pass.draw(0..6, 0..draw.count);
            }
        }
        device.submit(encoder);
        Ok(draws.len() as u32)
    }

    pub fn format(&self) -> wgpu::TextureFormat {
        self.format
    }
}

#[cfg(feature = "graphics")]
const PARTICLE_RENDER_WGSL: &str = r#"
struct Uniforms {
    screen: vec2<f32>,
    scale: f32,
    time_offset: f32,
    start_color: vec4<f32>,
    end_color: vec4<f32>,
    particle_size: f32,
    stretch: f32,
    max_stretch: f32,
    _pad0: f32,
    mat_x: vec2<f32>,
    mat_y: vec2<f32>,
    origin: vec2<f32>,
    _pad1: vec2<f32>,
    count: u32,
    srgb: u32,
    premult: u32,
    _pad2: u32,
};

struct ParticleInstance {
    offset: vec2<f32>,
    alive: f32,
    _pad: f32,
    velocity: vec2<f32>,
};

@group(0) @binding(0) var<uniform> u: Uniforms;
@group(0) @binding(1) var<storage, read> instances: array<ParticleInstance>;

struct VsOut {
    @builtin(position) position: vec4<f32>,
    @location(0) color: vec4<f32>,
    @location(1) local: vec2<f32>,
};

@vertex
fn vs(@builtin(vertex_index) vid: u32, @builtin(instance_index) iid: u32) -> VsOut {
    var corners = array<vec2<f32>, 6>(
        vec2<f32>(-0.5, -0.5), vec2<f32>(0.5, -0.5), vec2<f32>(0.5, 0.5),
        vec2<f32>(-0.5, -0.5), vec2<f32>(0.5, 0.5), vec2<f32>(-0.5, 0.5)
    );
    let p = instances[iid];
    let corner = corners[vid];

    let base = max(u.particle_size * 2.0, 0.0001);
    var len = base;
    var ang = 0.0;
    let speed = length(p.velocity);
    if (u.stretch > 0.0 && speed > 0.0001) {
        len = clamp(speed * u.stretch, base, max(u.max_stretch, base));
        ang = atan2(p.velocity.y, p.velocity.x);
    }
    let local = vec2<f32>(corner.x * len, corner.y * base);
    let c = cos(ang);
    let s = sin(ang);
    let rotated = vec2<f32>(local.x * c - local.y * s, local.x * s + local.y * c);
    let world = p.offset + p.velocity * u.time_offset + rotated;
    let view_pos = u.origin + u.mat_x * world.x + u.mat_y * world.y;

    var out: VsOut;
    let ndc = vec2<f32>(
        (view_pos.x * u.scale / max(u.screen.x, 1.0)) * 2.0 - 1.0,
        1.0 - (view_pos.y * u.scale / max(u.screen.y, 1.0)) * 2.0
    );
    out.position = vec4<f32>(ndc, 0.0, 1.0);
    let t = clamp(p.alive, 0.0, 1.0);
    var color = mix(u.end_color, u.start_color, t);
    color.a = color.a * t;
    if (p.alive <= 0.0 || iid >= u.count) {
        color.a = 0.0;
        out.position = vec4<f32>(2.0, 2.0, 0.0, 1.0);
    }
    out.color = color;
    out.local = corner;
    return out;
}

fn linear_rgb(c: vec3<f32>) -> vec3<f32> {
    return select(
        pow(max((c + 0.055) / 1.055, vec3<f32>(0.0)), vec3<f32>(2.4)),
        c / 12.92,
        c <= vec3<f32>(0.04045)
    );
}

@fragment
fn fs(in: VsOut) -> @location(0) vec4<f32> {
    let d = length(in.local) * 2.0;
    let mask = 1.0 - smoothstep(0.8, 1.0, d);
    let alpha = in.color.a * mask;
    var rgb = in.color.rgb;
    if (u.srgb != 0u) {
        rgb = linear_rgb(rgb);
    }
    if (u.premult != 0u) {
        rgb = rgb * alpha;
    }
    return vec4<f32>(rgb, alpha);
}
"#;
