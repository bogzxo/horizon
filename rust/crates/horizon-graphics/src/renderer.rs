//! The 2D renderer. Intentional differences from the first WebGPU port, with what to measure
//! once the whole phase can run (nothing here is a measured speedup):
//!
//! * Texture uploads send only the texels an `Image::update` touched when the copy is at most
//!   32 revisions behind, and never pad rows (`write_texture` has no 256 byte row rule). Measure
//!   `RenderStats::upload_bytes` and frame time while the glyph atlas fills.
//! * One sampler per filter for the renderer, not one per image. Measure live sampler count.
//! * Images unused for 1800 draws leave the GPU and upload again on use. Measure texture memory
//!   after a scene change and any hitch when an old image returns.
//! * Bind group, scissor, pipeline and vertex buffer are set only when they change, and an image
//!   is looked up once per run of batches. Measure CPU time of `draw` on a UI with many batches.
//! * Instance and vertex buffers shrink after a 16x drop. Measure peak and steady buffer memory.
//! * A clear color is stored premultiplied, as every blended pixel is, so a translucent clear
//!   composes as the pass leaves it. Opaque clears are unchanged.
//! * The device limits come from the adapter, see `GraphicsDevice::request`.
//! * `BlendMode::Premultiplied` has its own fragment entry points, see canvas.wgsl.

use crate::canvas::{Draw, MeshVertex, Quad};
use crate::image::{Dirty, ImageData};
use crate::{
    BlendMode, Canvas, Color, Filter, GpuLayers, GraphicsDevice, GraphicsError, Image, RenderTarget,
};
use horizon_core::diagnostics::StartupTrace;
use std::{
    collections::HashMap,
    sync::{Arc, Mutex, OnceLock, Weak},
};
use horizon_gpu::{
    BindingResource, BindingType, BufferUsages, ShaderStages, TextureFormat, TextureUsages,
};

#[derive(Clone, Copy, Default, Debug, PartialEq, Eq)]
pub struct RenderStats {
    pub draw_calls: u32,
    pub instances: u32,
    pub triangles: u32,
    pub upload_bytes: u64,
}

/// Draws an image may go unused before its GPU copy is released. The pixels stay on the CPU.
const EVICT_AFTER: u64 = 1800;
/// A stream buffer smaller than this is never shrunk.
const SHRINK_FLOOR: u64 = 4 << 20;
/// A stream buffer is shrunk once the data fits this many times over.
const SHRINK_RATIO: u64 = 16;

/// Device-local cache used by 2D and 3D renderers. A Weak reference keeps the
/// identity unique without keeping a scene's pixels alive after it is unloaded.
pub(crate) struct ResidentImage {
    owner: Weak<ImageData>,
    pub texture: horizon_gpu::Texture,
    pub view: horizon_gpu::TextureView,
    revision: u64,
}
impl ResidentImage {
    pub fn alive(&self) -> bool {
        self.owner.strong_count() != 0
    }
    pub fn new(gpu: &GraphicsDevice, image: &Image) -> Result<Self, GraphicsError> {
        gpu.check_size(image.width(), image.height())?;
        let texture = gpu.device.create_texture(&horizon_gpu::TextureDescriptor {
            label: Some("Horizon image"),
            size: horizon_gpu::Extent3d {
                width: image.width(),
                height: image.height(),
                depth_or_array_layers: 1,
            },
            format: TextureFormat::Rgba8Unorm,
            dimension: horizon_gpu::TextureDimension::D2,
            sample_count: 1,
            mip_level_count: 1,
            usage: TextureUsages::TEXTURE_BINDING | TextureUsages::COPY_DST,
            view_formats: &[],
            texture_binding_view_dimension: None,
        });
        let view = texture.create_view(&Default::default());
        Ok(Self {
            owner: Arc::downgrade(&image.0),
            texture,
            view,
            revision: 0,
        })
    }
    /// Brings the texture level with the pixels and returns the bytes sent.
    pub fn upload(&mut self, gpu: &GraphicsDevice, image: &Image) -> u64 {
        let p = image.0.pixels.read().unwrap_or_else(|e| e.into_inner());
        let (width, height) = (image.width(), image.height());
        let [x0, y0, x1, y1] = match p.dirty_since(self.revision) {
            Dirty::Nothing => return 0,
            Dirty::Region(r) => r,
            Dirty::Everything => [0, 0, width, height],
        };
        let row = width as usize * 4;
        let mut target = self.texture.as_image_copy();
        target.origin = horizon_gpu::Origin3d { x: x0, y: y0, z: 0 };
        // The data starts at the first dirty texel and keeps the image's row stride, so no row
        // is copied or padded on this side. A queue write has no row alignment to meet.
        gpu.queue.write_texture(
            target,
            &p.rgba[(y0 as usize * width as usize + x0 as usize) * 4..],
            horizon_gpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(row as u32),
                rows_per_image: None,
            },
            horizon_gpu::Extent3d {
                width: x1 - x0,
                height: y1 - y0,
                depth_or_array_layers: 1,
            },
        );
        self.revision = p.revision;
        u64::from(x1 - x0) * u64::from(y1 - y0) * 4
    }
}

pub(crate) fn uniform(device: &horizon_gpu::Device, label: &str, size: u64) -> horizon_gpu::Buffer {
    device.create_buffer(&horizon_gpu::BufferDescriptor {
        label: Some(label),
        size,
        usage: BufferUsages::UNIFORM | BufferUsages::COPY_DST,
        mapped_at_creation: false,
    })
}

pub(crate) fn layout_entry(
    binding: u32,
    visibility: ShaderStages,
    ty: BindingType,
) -> horizon_gpu::BindGroupLayoutEntry {
    horizon_gpu::BindGroupLayoutEntry {
        binding,
        visibility,
        ty,
        count: None,
    }
}

pub(crate) fn shader_texture() -> BindingType {
    BindingType::Texture {
        sample_type: horizon_gpu::TextureSampleType::Float { filterable: true },
        view_dimension: horizon_gpu::TextureViewDimension::D2,
        multisampled: false,
    }
}

pub(crate) fn shader_uniform() -> BindingType {
    BindingType::Buffer {
        ty: horizon_gpu::BufferBindingType::Uniform,
        has_dynamic_offset: false,
        min_binding_size: None,
    }
}

pub(crate) fn stream(
    gpu: &GraphicsDevice,
    slot: &mut Option<horizon_gpu::Buffer>,
    bytes: &[u8],
) -> Result<(), GraphicsError> {
    if bytes.is_empty() {
        return Ok(());
    }
    let len = bytes.len() as u64;
    gpu.check_buffer(len)?;
    let reallocate = slot.as_ref().is_none_or(|b| {
        b.size() < len || (b.size() > SHRINK_FLOOR && len.saturating_mul(SHRINK_RATIO) < b.size())
    });
    if reallocate {
        let max = gpu.device.limits().max_buffer_size;
        // Both are multiples of the copy alignment, so the write below is always valid.
        let size = len
            .next_power_of_two()
            .min(max & !(horizon_gpu::COPY_BUFFER_ALIGNMENT - 1));
        *slot = Some(gpu.device.create_buffer(&horizon_gpu::BufferDescriptor {
            label: Some("Horizon instance stream"),
            size: size.max(len.next_multiple_of(horizon_gpu::COPY_BUFFER_ALIGNMENT)),
            usage: BufferUsages::VERTEX | BufferUsages::COPY_DST,
            mapped_at_creation: false,
        }));
    }
    if let Some(buffer) = slot.as_ref() {
        gpu.queue.write_buffer(buffer, 0, bytes);
    }
    Ok(())
}

/// What a pass clears to. Blended pixels are stored premultiplied by their alpha, so a clear
/// is too, after the conversion to the linear light an sRGB view stores.
pub(crate) fn clear_op(color: Option<Color>, format: TextureFormat) -> horizon_gpu::LoadOp<horizon_gpu::Color> {
    match color {
        None => horizon_gpu::LoadOp::Load,
        Some(c) => {
            let c = if format.has_srgb_suffix() {
                c.linear()
            } else {
                c
            }
            .premultiplied();
            horizon_gpu::LoadOp::Clear(horizon_gpu::Color {
                r: c.r as f64,
                g: c.g as f64,
                b: c.b as f64,
                a: c.a as f64,
            })
        }
    }
}

struct BoundImage {
    asset: ResidentImage,
    group: horizon_gpu::BindGroup,
    /// The draw that last needed the image.
    last_used: u64,
}

fn blend_state(mode: BlendMode) -> Option<horizon_gpu::BlendState> {
    match mode {
        BlendMode::Alpha => Some(horizon_gpu::BlendState::ALPHA_BLENDING),
        BlendMode::Premultiplied => Some(horizon_gpu::BlendState::PREMULTIPLIED_ALPHA_BLENDING),
        BlendMode::Replace => None,
        BlendMode::Multiply => Some(horizon_gpu::BlendState {
            color: horizon_gpu::BlendComponent {
                src_factor: horizon_gpu::BlendFactor::Dst,
                dst_factor: horizon_gpu::BlendFactor::OneMinusSrcAlpha,
                operation: horizon_gpu::BlendOperation::Add,
            },
            alpha: horizon_gpu::BlendComponent::OVER,
        }),
        BlendMode::Additive => Some(horizon_gpu::BlendState {
            color: horizon_gpu::BlendComponent {
                src_factor: horizon_gpu::BlendFactor::SrcAlpha,
                dst_factor: horizon_gpu::BlendFactor::One,
                operation: horizon_gpu::BlendOperation::Add,
            },
            alpha: horizon_gpu::BlendComponent::OVER,
        }),
        BlendMode::SubpixelErase => Some(horizon_gpu::BlendState {
            color: horizon_gpu::BlendComponent {
                src_factor: horizon_gpu::BlendFactor::Zero,
                dst_factor: horizon_gpu::BlendFactor::OneMinusSrc,
                operation: horizon_gpu::BlendOperation::Add,
            },
            alpha: horizon_gpu::BlendComponent {
                src_factor: horizon_gpu::BlendFactor::Zero,
                dst_factor: horizon_gpu::BlendFactor::One,
                operation: horizon_gpu::BlendOperation::Add,
            },
        }),
        BlendMode::SubpixelInk => Some(horizon_gpu::BlendState {
            color: horizon_gpu::BlendComponent {
                src_factor: horizon_gpu::BlendFactor::One,
                dst_factor: horizon_gpu::BlendFactor::One,
                operation: horizon_gpu::BlendOperation::Add,
            },
            alpha: horizon_gpu::BlendComponent {
                src_factor: horizon_gpu::BlendFactor::One,
                dst_factor: horizon_gpu::BlendFactor::OneMinusSrcAlpha,
                operation: horizon_gpu::BlendOperation::Add,
            },
        }),
    }
}

/// Every blend mode, in the order of the enum, which is what indexes the pipelines.
const MODES: [BlendMode; 7] = [
    BlendMode::Alpha,
    BlendMode::Additive,
    BlendMode::Replace,
    BlendMode::Premultiplied,
    BlendMode::Multiply,
    BlendMode::SubpixelErase,
    BlendMode::SubpixelInk,
];

fn sampler_slot(filter: Filter) -> usize {
    match filter {
        Filter::Nearest => 0,
        Filter::Linear => 1,
    }
}

// Only fade pipelines bind group 2. Pool the uniforms by scope index across frames.
const MAX_FADES: usize = 256;
struct FadeResources {
    group_layout: horizon_gpu::BindGroupLayout,
    layout: horizon_gpu::PipelineLayout,
    pipelines: HashMap<(bool, BlendMode, bool), horizon_gpu::RenderPipeline>,
    slots: Vec<(horizon_gpu::Buffer, horizon_gpu::BindGroup)>,
    scratch: Vec<[f32; 4]>,
}
impl FadeResources {
    fn new(
        device: &horizon_gpu::Device,
        viewport: &horizon_gpu::BindGroupLayout,
        textures: &horizon_gpu::BindGroupLayout,
    ) -> Self {
        let group_layout = device.create_bind_group_layout(&horizon_gpu::BindGroupLayoutDescriptor {
            label: Some("Horizon fade"),
            entries: &[layout_entry(0, ShaderStages::FRAGMENT, shader_uniform())],
        });
        let layout = device.create_pipeline_layout(&horizon_gpu::PipelineLayoutDescriptor {
            label: Some("Horizon faded canvas"),
            bind_group_layouts: &[Some(viewport), Some(textures), Some(&group_layout)],
            immediate_size: 0,
        });
        Self {
            group_layout,
            layout,
            pipelines: HashMap::new(),
            slots: Vec::new(),
            scratch: Vec::new(),
        }
    }

    fn upload(&mut self, gpu: &GraphicsDevice, canvas: &Canvas) -> Result<u64, GraphicsError> {
        let mut bytes = 0;
        for (index, fade) in canvas.fades.iter().enumerate() {
            self.scratch.clear();
            let mut current = fade;
            loop {
                self.scratch.extend([current.row, current.lengths]);
                if current.parent == 0 {
                    break;
                }
                current = &canvas.fades[current.parent - 1];
            }
            let depth = self.scratch.len() / 2;
            if depth > MAX_FADES {
                return Err(GraphicsError::BufferSize {
                    bytes: depth as u64 * 32,
                });
            }
            self.scratch[1][2] = depth as f32;
            if index == self.slots.len() {
                let buffer = uniform(&gpu.device, "Horizon fade", MAX_FADES as u64 * 32);
                let group = gpu.device.create_bind_group(&horizon_gpu::BindGroupDescriptor {
                    label: Some("Horizon fade"),
                    layout: &self.group_layout,
                    entries: &[horizon_gpu::BindGroupEntry {
                        binding: 0,
                        resource: buffer.as_entire_binding(),
                    }],
                });
                self.slots.push((buffer, group));
            }
            let data = bytemuck::cast_slice(&self.scratch);
            gpu.queue.write_buffer(&self.slots[index].0, 0, data);
            bytes += data.len() as u64;
        }
        Ok(bytes)
    }
}

/// The format drawn to, whether it draws meshes, and how it blends.
type PipelineKey = (TextureFormat, bool, BlendMode);

/// What every canvas renderer of a device has alike: the parsed shader, the layouts, the samplers and the
/// pipelines made so far. A pipeline is made by the first draw that needs it, so a frame waits only for the
/// ones it uses, and the renderers of other windows and targets get it as it is.
pub(crate) struct CanvasShared {
    shader: horizon_gpu::ShaderModule,
    viewport: horizon_gpu::BindGroupLayout,
    textures: horizon_gpu::BindGroupLayout,
    layout: horizon_gpu::PipelineLayout,
    /// Nearest and linear.
    samplers: [horizon_gpu::Sampler; 2],
    /// Each has a lock of its own, so that two threads can make two at once.
    pipelines: Mutex<HashMap<PipelineKey, Arc<OnceLock<horizon_gpu::RenderPipeline>>>>,
}
impl std::fmt::Debug for CanvasShared {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CanvasShared").finish_non_exhaustive()
    }
}
impl CanvasShared {
    pub(crate) fn new(device: &horizon_gpu::Device) -> Self {
        let shader = device.create_shader_module(horizon_gpu::include_wgsl!("canvas.wgsl"));
        let viewport = device.create_bind_group_layout(&horizon_gpu::BindGroupLayoutDescriptor {
            label: Some("Horizon viewport"),
            entries: &[layout_entry(
                0,
                ShaderStages::VERTEX_FRAGMENT,
                shader_uniform(),
            )],
        });
        let textures = device.create_bind_group_layout(&horizon_gpu::BindGroupLayoutDescriptor {
            label: Some("Horizon atlas"),
            entries: &[
                layout_entry(0, ShaderStages::FRAGMENT, shader_texture()),
                layout_entry(
                    1,
                    ShaderStages::FRAGMENT,
                    BindingType::Sampler(horizon_gpu::SamplerBindingType::Filtering),
                ),
            ],
        });
        let layout = device.create_pipeline_layout(&horizon_gpu::PipelineLayoutDescriptor {
            label: Some("Horizon canvas"),
            bind_group_layouts: &[Some(&viewport), Some(&textures)],
            immediate_size: 0,
        });
        let sampler = |filter: horizon_gpu::FilterMode, label: &'static str| {
            device.create_sampler(&horizon_gpu::SamplerDescriptor {
                label: Some(label),
                mag_filter: filter,
                min_filter: filter,
                ..Default::default()
            })
        };
        let samplers = [
            sampler(horizon_gpu::FilterMode::Nearest, "Horizon nearest"),
            sampler(horizon_gpu::FilterMode::Linear, "Horizon linear"),
        ];
        Self {
            shader,
            viewport,
            textures,
            layout,
            samplers,
            pipelines: Mutex::new(HashMap::new()),
        }
    }

    pub(crate) fn pipeline(
        &self,
        device: &horizon_gpu::Device,
        format: TextureFormat,
        mesh: bool,
        mode: BlendMode,
    ) -> horizon_gpu::RenderPipeline {
        let slot = Arc::clone(
            self.pipelines
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .entry((format, mesh, mode))
                .or_default(),
        );
        slot.get_or_init(|| {
            let made = Renderer2D::pipeline(
                device,
                format,
                &self.layout,
                &self.shader,
                mode,
                mesh,
                None,
                false,
            );
            if StartupTrace::is_on() {
                let what = if mesh { "mesh" } else { "canvas" };
                StartupTrace::mark(&format!("Compiled {what} pipeline {mode:?} for {format:?}"));
            }
            made
        })
        .clone()
    }

    pub(crate) fn pipeline_count(&self) -> usize {
        self.pipelines
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .len()
    }
}

/// Renders sprites, analytical shapes and glyphs from a Canvas in painter's order.
/// Use one renderer per output format. The renderer owns no window or main loop.
pub struct Renderer2D {
    gpu: GraphicsDevice,
    format: TextureFormat,
    white: Image,
    images: HashMap<usize, BoundImage>,
    /// By the number of the layer. Kept while the layer stays the same texture.
    layers: Vec<Option<(horizon_gpu::TextureView, horizon_gpu::BindGroup)>>,
    textures: horizon_gpu::BindGroupLayout,
    /// Nearest and linear, shared by every image.
    samplers: [horizon_gpu::Sampler; 2],
    /// Made, or taken from the device's shared ones, when a canvas first has a batch of the mode.
    pipelines: [Option<horizon_gpu::RenderPipeline>; MODES.len()],
    mesh_pipelines: [Option<horizon_gpu::RenderPipeline>; MODES.len()],
    shader: horizon_gpu::ShaderModule,
    layout: horizon_gpu::PipelineLayout,
    masked: HashMap<(bool, BlendMode, i8), horizon_gpu::RenderPipeline>,
    stencil: Option<([u32; 2], horizon_gpu::TextureView)>,
    viewport: horizon_gpu::BindGroupLayout,
    fades: Option<Box<FadeResources>>,
    screen: horizon_gpu::Buffer,
    screen_group: horizon_gpu::BindGroup,
    instances: Option<horizon_gpu::Buffer>,
    mesh_vertices: Option<horizon_gpu::Buffer>,
    draws: u64,
}

impl Renderer2D {
    fn pipeline(
        device: &horizon_gpu::Device,
        format: TextureFormat,
        layout: &horizon_gpu::PipelineLayout,
        shader: &horizon_gpu::ShaderModule,
        mode: BlendMode,
        mesh: bool,
        mask: Option<i8>,
        faded: bool,
    ) -> horizon_gpu::RenderPipeline {
        let quad_attributes = horizon_gpu::vertex_attr_array![
            0=>Float32x4, 1=>Float32x4, 2=>Float32x4, 3=>Float32x4, 4=>Float32x4, 5=>Float32x4
        ];
        let mesh_attributes = horizon_gpu::vertex_attr_array![0=>Float32x2, 1=>Float32x2, 2=>Float32x4];

        let premultiplied = mode == BlendMode::Premultiplied;
        let (vertex, fragment, buffer) = match (mesh, premultiplied) {
            (false, false) => (
                "vs",
                match mode {
                    BlendMode::Multiply => "fs_multiply",
                    BlendMode::SubpixelErase => "fs_subpixel_erase",
                    BlendMode::SubpixelInk => "fs_subpixel_ink",
                    _ => "fs",
                },
                horizon_gpu::VertexBufferLayout {
                    array_stride: size_of::<Quad>() as u64,
                    step_mode: horizon_gpu::VertexStepMode::Instance,
                    attributes: &quad_attributes,
                },
            ),
            (false, true) => (
                "vs",
                "fs_premult",
                horizon_gpu::VertexBufferLayout {
                    array_stride: size_of::<Quad>() as u64,
                    step_mode: horizon_gpu::VertexStepMode::Instance,
                    attributes: &quad_attributes,
                },
            ),
            (true, false) => (
                "mesh_vs",
                if mode == BlendMode::Multiply {
                    "mesh_fs_multiply"
                } else {
                    "mesh_fs"
                },
                horizon_gpu::VertexBufferLayout {
                    array_stride: size_of::<MeshVertex>() as u64,
                    step_mode: horizon_gpu::VertexStepMode::Vertex,
                    attributes: &mesh_attributes,
                },
            ),
            (true, true) => (
                "mesh_vs",
                "mesh_fs_premult",
                horizon_gpu::VertexBufferLayout {
                    array_stride: size_of::<MeshVertex>() as u64,
                    step_mode: horizon_gpu::VertexStepMode::Vertex,
                    attributes: &mesh_attributes,
                },
            ),
        };
        let fragment = if faded {
            match (mesh, mode) {
                (false, BlendMode::Premultiplied) => "fs_fade_premult",
                (true, BlendMode::Premultiplied) => "mesh_fs_fade_premult",
                (false, BlendMode::Multiply) => "fs_fade_multiply",
                (true, BlendMode::Multiply) => "mesh_fs_fade_multiply",
                (false, BlendMode::SubpixelErase) => "fs_fade_subpixel_erase",
                (false, BlendMode::SubpixelInk) => "fs_fade_subpixel_ink",
                (false, _) => "fs_fade",
                (true, _) => "mesh_fs_fade",
            }
        } else {
            fragment
        };
        device.create_render_pipeline(&horizon_gpu::RenderPipelineDescriptor {
            label: Some(if mesh {
                "Horizon mesh canvas"
            } else {
                "Horizon canvas"
            }),
            layout: Some(layout),
            vertex: horizon_gpu::VertexState {
                module: shader,
                entry_point: Some(vertex),
                compilation_options: Default::default(),
                buffers: &[Some(buffer)],
            },
            fragment: Some(horizon_gpu::FragmentState {
                module: shader,
                entry_point: Some(if mask.is_some_and(|op| op != 0) {
                    if mesh { "mesh_fs_mask" } else { "fs_mask" }
                } else {
                    fragment
                }),
                compilation_options: Default::default(),
                targets: &[Some(horizon_gpu::ColorTargetState {
                    format,
                    blend: blend_state(mode),
                    write_mask: if mask.is_some_and(|op| op != 0) {
                        horizon_gpu::ColorWrites::empty()
                    } else {
                        horizon_gpu::ColorWrites::ALL
                    },
                })],
            }),
            primitive: Default::default(),
            multisample: Default::default(),
            depth_stencil: mask.map(|write| {
                let face = horizon_gpu::StencilFaceState {
                    compare: horizon_gpu::CompareFunction::Equal,
                    pass_op: match write {
                        1 => horizon_gpu::StencilOperation::IncrementClamp,
                        -1 => horizon_gpu::StencilOperation::DecrementClamp,
                        _ => horizon_gpu::StencilOperation::Keep,
                    },
                    ..Default::default()
                };
                horizon_gpu::DepthStencilState {
                    format: TextureFormat::Stencil8,
                    depth_write_enabled: None,
                    depth_compare: None,
                    stencil: horizon_gpu::StencilState {
                        front: face,
                        back: face,
                        read_mask: 0xff,
                        write_mask: if write != 0 { 0xff } else { 0 },
                    },
                    bias: Default::default(),
                }
            }),
            multiview_mask: None,
            cache: crate::pipeline_store::of(device).cache(),
        })
    }

    pub fn new(gpu: &GraphicsDevice, format: TextureFormat) -> Self {
        let device = &gpu.device;
        let shared = gpu.canvas_shared();
        let screen = uniform(device, "Horizon viewport", 16);
        let screen_group = device.create_bind_group(&horizon_gpu::BindGroupDescriptor {
            label: Some("Horizon viewport"),
            layout: &shared.viewport,
            entries: &[horizon_gpu::BindGroupEntry {
                binding: 0,
                resource: screen.as_entire_binding(),
            }],
        });
        Self {
            gpu: gpu.clone(),
            format,
            white: Image::solid(Color::WHITE),
            images: HashMap::new(),
            layers: Vec::new(),
            textures: shared.textures.clone(),
            samplers: shared.samplers.clone(),
            pipelines: Default::default(),
            mesh_pipelines: Default::default(),
            shader: shared.shader.clone(),
            layout: shared.layout.clone(),
            masked: HashMap::new(),
            stencil: None,
            screen,
            screen_group,
            viewport: shared.viewport.clone(),
            fades: None,
            instances: None,
            mesh_vertices: None,
            draws: 0,
        }
    }

    pub fn offscreen(gpu: &GraphicsDevice) -> Self {
        Self::new(gpu, RenderTarget::FORMAT)
    }
    pub fn render(
        &mut self,
        target: &RenderTarget,
        canvas: &Canvas,
        clear: Option<Color>,
    ) -> Result<RenderStats, GraphicsError> {
        self.draw(target.view(), target.size(), 1., canvas, clear)
    }

    /// Draws into `view`, whose size in pixels is `extent`. Canvas coordinates are logical
    /// pixels, `scale` output pixels each.
    pub fn draw(
        &mut self,
        view: &horizon_gpu::TextureView,
        extent: [u32; 2],
        scale: f32,
        canvas: &Canvas,
        clear: Option<Color>,
    ) -> Result<RenderStats, GraphicsError> {
        self.draw_with_layers(view, extent, scale, canvas, clear, &GpuLayers::default())
    }

    /// As [`draw`](Self::draw), with the textures of the canvas's [`Canvas::gpu_layer`] calls. None of
    /// them may be the target itself, and the work that renders them is submitted before.
    pub fn draw_with_layers(
        &mut self,
        view: &horizon_gpu::TextureView,
        extent: [u32; 2],
        scale: f32,
        canvas: &Canvas,
        clear: Option<Color>,
        layers: &GpuLayers,
    ) -> Result<RenderStats, GraphicsError> {
        let [w, h] = extent;
        self.gpu.check_size(w, h)?;
        let gpu = &self.gpu;
        let scale = if scale.is_finite() && scale > 0. {
            scale
        } else {
            1.
        };
        let screen = [
            (w as f32).to_bits(),
            (h as f32).to_bits(),
            scale.to_bits(),
            self.format.has_srgb_suffix() as u32,
        ];
        let quad_bytes = bytemuck::cast_slice(&canvas.quads);
        let mesh_bytes = bytemuck::cast_slice(&canvas.mesh_vertices);
        stream(gpu, &mut self.instances, quad_bytes)?;
        stream(gpu, &mut self.mesh_vertices, mesh_bytes)?;
        gpu.queue
            .write_buffer(&self.screen, 0, bytemuck::cast_slice(&screen));
        let mut stats = RenderStats {
            upload_bytes: quad_bytes.len() as u64 + mesh_bytes.len() as u64 + 16,
            ..Default::default()
        };
        // Patch just the layer instance in the streaming buffer. This costs
        // one small upload during a turn, with no additional pass or texture.
        if let Some((target, warp)) = layers.warp
            && let Some(buffer) = &self.instances
        {
            for batch in &canvas.batches {
                if batch.layer == Some(target) && let Draw::Quads(range) = &batch.draw {
                    for index in range.clone() {
                        let quad = canvas.quads[index as usize].project(warp);
                        let bytes = bytemuck::bytes_of(&quad);
                        gpu.queue.write_buffer(buffer, u64::from(index) * bytes.len() as u64, bytes);
                        stats.upload_bytes += bytes.len() as u64;
                    }
                }
            }
        }
        self.draws += 1;
        let draw = self.draws;
        self.images
            .retain(|_, entry| entry.asset.alive() && draw - entry.last_used <= EVICT_AFTER);
        // Every image of the canvas is made resident and current before the pass begins.
        let mut previous = None;
        for batch in &canvas.batches {
            if let Some(layer) = batch.layer {
                let at = layer.0 as usize;
                let Some(view) = layers.get(layer) else {
                    if let Some(gone) = self.layers.get_mut(at) {
                        *gone = None;
                    }
                    continue;
                };
                if self.layers.len() <= at {
                    self.layers.resize(at + 1, None);
                }
                if self.layers[at].as_ref().is_none_or(|(bound, _)| bound != view) {
                    let group = gpu.device.create_bind_group(&horizon_gpu::BindGroupDescriptor {
                        label: Some("Horizon GPU layer"),
                        layout: &self.textures,
                        entries: &[
                            horizon_gpu::BindGroupEntry {
                                binding: 0,
                                resource: BindingResource::TextureView(view),
                            },
                            horizon_gpu::BindGroupEntry {
                                binding: 1,
                                resource: BindingResource::Sampler(
                                    &self.samplers[sampler_slot(Filter::Linear)],
                                ),
                            },
                        ],
                    });
                    self.layers[at] = Some((view.clone(), group));
                }
                continue;
            }
            let image = batch.image.as_ref().unwrap_or(&self.white);
            let key = image.key();
            if previous == Some(key) {
                continue;
            }
            previous = Some(key);
            let bound = match self.images.entry(key) {
                std::collections::hash_map::Entry::Vacant(v) => {
                    let asset = ResidentImage::new(gpu, image)?;
                    let group = gpu.device.create_bind_group(&horizon_gpu::BindGroupDescriptor {
                        label: Some("Horizon sprite"),
                        layout: &self.textures,
                        entries: &[
                            horizon_gpu::BindGroupEntry {
                                binding: 0,
                                resource: BindingResource::TextureView(&asset.view),
                            },
                            horizon_gpu::BindGroupEntry {
                                binding: 1,
                                resource: BindingResource::Sampler(
                                    &self.samplers[sampler_slot(image.filter())],
                                ),
                            },
                        ],
                    });
                    v.insert(BoundImage {
                        asset,
                        group,
                        last_used: 0,
                    })
                }
                std::collections::hash_map::Entry::Occupied(o) => o.into_mut(),
            };
            if bound.last_used != draw {
                bound.last_used = draw;
                stats.upload_bytes += bound.asset.upload(gpu, image);
            }
        }
        // As is every pipeline. The masked and faded ones have maps of their own below.
        for batch in &canvas.batches {
            if batch.fade != 0 || batch.mask.0 != 0 {
                continue;
            }
            let (mesh, range) = match &batch.draw {
                Draw::Quads(range) => (false, range),
                Draw::Mesh(range) => (true, range),
            };
            let slots = if mesh {
                &mut self.mesh_pipelines
            } else {
                &mut self.pipelines
            };
            let slot = &mut slots[batch.blend as usize];
            if slot.is_none() && !range.is_empty() {
                *slot = Some(gpu.canvas_shared().pipeline(
                    &gpu.device,
                    self.format,
                    mesh,
                    batch.blend,
                ));
            }
        }
        if !canvas.fades.is_empty() {
            let fades = self.fades.get_or_insert_with(|| {
                Box::new(FadeResources::new(
                    &gpu.device,
                    &self.viewport,
                    &self.textures,
                ))
            });
            stats.upload_bytes += fades.upload(gpu, canvas)?;
            for batch in canvas.batches.iter().filter(|b| b.fade != 0) {
                let mesh = matches!(batch.draw, Draw::Mesh(_));
                let stencil = batch.mask.0 != 0;
                fades
                    .pipelines
                    .entry((mesh, batch.blend, stencil))
                    .or_insert_with(|| {
                        Self::pipeline(
                            &gpu.device,
                            self.format,
                            &fades.layout,
                            &self.shader,
                            batch.blend,
                            mesh,
                            stencil.then_some(0),
                            true,
                        )
                    });
            }
        }
        let mut encoder = gpu.encoder("Horizon canvas");
        let mut first = 0;
        loop {
            let group = canvas.batches.get(first).map_or(0, |b| b.mask.0);
            let end = canvas.batches[first..]
                .iter()
                .position(|b| b.mask.0 != group)
                .map_or(canvas.batches.len(), |n| first + n);
            let batches = &canvas.batches[first..end];
            if group != 0 {
                if self
                    .stencil
                    .as_ref()
                    .is_none_or(|(size, _)| *size != extent)
                {
                    let texture = gpu.device.create_texture(&horizon_gpu::TextureDescriptor {
                        label: Some("Horizon sprite mask"),
                        size: horizon_gpu::Extent3d {
                            width: w,
                            height: h,
                            depth_or_array_layers: 1,
                        },
                        mip_level_count: 1,
                        sample_count: 1,
                        dimension: horizon_gpu::TextureDimension::D2,
                        format: TextureFormat::Stencil8,
                        usage: horizon_gpu::transient_attachment_usage(),
                        view_formats: &[],
                        texture_binding_view_dimension: None,
                    });
                    self.stencil = Some((extent, texture.create_view(&Default::default())));
                }
                for batch in batches {
                    if batch.fade != 0 {
                        continue;
                    }
                    let mesh = matches!(batch.draw, Draw::Mesh(_));
                    self.masked
                        .entry((
                            mesh,
                            batch.blend,
                            if batch.pop { -1 } else { batch.mask.1 as i8 },
                        ))
                        .or_insert_with(|| {
                            Self::pipeline(
                                &gpu.device,
                                self.format,
                                &self.layout,
                                &self.shader,
                                batch.blend,
                                mesh,
                                Some(if batch.pop { -1 } else { batch.mask.1 as i8 }),
                                false,
                            )
                        });
                }
            }
            let mut pass = encoder.begin_render_pass(&horizon_gpu::RenderPassDescriptor {
                label: Some("Horizon canvas"),
                color_attachments: &[Some(horizon_gpu::RenderPassColorAttachment {
                    view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: horizon_gpu::Operations {
                        load: clear_op(if first == 0 { clear } else { None }, self.format),
                        store: horizon_gpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: (group != 0).then(|| {
                    horizon_gpu::RenderPassDepthStencilAttachment {
                        view: &self.stencil.as_ref().unwrap().1,
                        depth_ops: None,
                        stencil_ops: Some(horizon_gpu::Operations {
                            load: horizon_gpu::LoadOp::Clear(0),
                            store: horizon_gpu::StoreOp::Discard,
                        }),
                    }
                }),
                ..Default::default()
            });

            pass.set_bind_group(0, &self.screen_group, &[]);
            // What the pass has now, so a run of batches that share a state sets it once.
            let mut image_key = None;
            let mut scissor = None;
            let mut active: Option<(bool, usize, i8, bool)> = None;
            for batch in batches {
                let rect = match batch.clip {
                    None => [0, 0, w, h],
                    Some(clip) => match clip.pixel_bounds(scale, extent) {
                        Some(rect) => rect,
                        None => continue,
                    },
                };
                let (mesh, range) = match &batch.draw {
                    Draw::Quads(range) => (false, range),
                    Draw::Mesh(range) => (true, range),
                };
                if range.is_empty() {
                    continue;
                }
                let Some(buffer) = (if mesh {
                    &self.mesh_vertices
                } else {
                    &self.instances
                }) else {
                    continue;
                };
                if let Some(layer) = batch.layer {
                    let Some(Some((_, group))) = self.layers.get(layer.0 as usize) else {
                        continue;
                    };
                    pass.set_bind_group(1, group, &[]);
                    image_key = None;
                } else {
                    let key = batch.image.as_ref().unwrap_or(&self.white).key();
                    if image_key != Some(key) {
                        pass.set_bind_group(1, &self.images[&key].group, &[]);
                        image_key = Some(key);
                    }
                }
                if scissor != Some(rect) {
                    let [x, y, width, height] = rect;
                    pass.set_scissor_rect(x, y, width, height);
                    scissor = Some(rect);
                }
                if group != 0 {
                    pass.set_stencil_reference(
                        u32::from(batch.depth) - u32::from(batch.mask.1 && !batch.pop),
                    );
                }
                let slot = (
                    mesh,
                    batch.blend as usize,
                    if batch.pop { -1 } else { batch.mask.1 as i8 },
                );
                let slot = (slot.0, slot.1, slot.2, batch.fade != 0);
                if active != Some(slot) {
                    if active.map(|a| a.0) != Some(mesh) {
                        pass.set_vertex_buffer(0, buffer.slice(..));
                    }
                    let plain = if mesh {
                        &self.mesh_pipelines[slot.1]
                    } else {
                        &self.pipelines[slot.1]
                    };
                    pass.set_pipeline(if batch.fade != 0 {
                        &self.fades.as_ref().unwrap().pipelines[&(mesh, batch.blend, group != 0)]
                    } else if group != 0 {
                        &self.masked[&(
                            mesh,
                            batch.blend,
                            if batch.pop { -1 } else { batch.mask.1 as i8 },
                        )]
                    } else {
                        plain.as_ref().expect("the pipelines of a canvas are made before its pass")
                    });
                    active = Some(slot);
                }
                if batch.fade != 0 {
                    pass.set_bind_group(
                        2,
                        &self.fades.as_ref().unwrap().slots[batch.fade - 1].1,
                        &[],
                    );
                }
                if mesh {
                    pass.draw(range.clone(), 0..1);
                    let verts = range.len() as u32;
                    stats.instances += verts;
                    stats.triangles += verts / 3;
                } else {
                    pass.draw(0..6, range.clone());
                    stats.instances += range.len() as u32;
                    stats.triangles += range.len() as u32 * 2;
                }
                stats.draw_calls += 1;
            }
            drop(pass);
            if end == canvas.batches.len() {
                break;
            }
            first = end;
        }
        gpu.submit(encoder);
        Ok(stats)
    }
}

#[cfg(test)]
mod blend_tests {
    use super::*;

    #[test]
    fn canvas_pipeline_indices_and_multiply_factors() {
        for (index, mode) in MODES.iter().enumerate() {
            assert_eq!(*mode as usize, index);
        }
        assert_eq!(blend_state(BlendMode::Replace), None);
        let multiply = blend_state(BlendMode::Multiply).unwrap();
        assert_eq!(multiply.color.src_factor, horizon_gpu::BlendFactor::Dst);
        assert_eq!(
            multiply.color.dst_factor,
            horizon_gpu::BlendFactor::OneMinusSrcAlpha
        );
        assert_eq!(multiply.alpha, horizon_gpu::BlendComponent::OVER);
    }
}
