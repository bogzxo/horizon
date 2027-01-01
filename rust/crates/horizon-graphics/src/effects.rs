//! WebGPU post-processing effects for 2D rendering.
//!
//! Portable WGSL/fullscreen-triangle passes. No backend-specific extensions.
//! Chain targets use the destination format and may be ping-ponged. An effect that sums
//! levels up (bloom) keeps its own half-float pyramid, the CRT keeps its own sRGB tube target.
//!
//! C# reference: `Horizon/Rendering/Common/PostProcessing/*` and `Horizon/Rendering/Scaling/*`.
//! The mapping and the evidence behind it are in `docs/coverage/effects.md`.

mod bloom;
mod blur;
mod compat;
mod crt;
mod frame_scaler;
mod gaussian;
mod glass;
mod target;
mod tint_vignette;

pub use bloom::{BloomEffect, bloom_level_sizes};
pub use blur::BlurEffect;
pub use compat::{
    BLOOM_DEFAULT_LEVELS, BLOOM_MOST_LEVELS, BLUR_MOST_LEGACY_ROUNDS, resolve_bloom_levels,
    resolve_blur_min_rounds,
};
pub use crt::CrtEffect;
pub use frame_scaler::{CasConstants, FrameScaler, FrameScalerMode, UpscaleLimit};
pub use gaussian::{
    BlurPlan, blur_level_scissor, blur_margin, blur_plan, blur_plan_with, blur_share,
};
pub use glass::{
    FULL_BLUR_RADIUS as GLASS_FULL_BLUR_RADIUS, GlassEffect, GlassOptics, GlassParams, GlassStyle,
    MAX_BEND as GLASS_MAX_BEND,
};
pub use tint_vignette::{TintVignetteEffect, TintVignetteParams};

use std::cell::{Cell, RefCell};
use std::collections::HashMap;

use crate::{GraphicsDevice, GraphicsError, RenderTarget};

/// A pass or chain was wired up wrongly (wrong input count, missing intermediate target).
/// `GraphicsError` has no dedicated variant, so these travel as `Readback` with a clear message.
fn pass_error(message: impl Into<String>) -> GraphicsError {
    GraphicsError::Readback(format!("post effect: {}", message.into()))
}

/// Plain texture copy. Also serves as the downsample/upsample step: bilinear sampling resizes.
const COPY_WGSL: &str = include_str!("effects/blur_downsample.wgsl");

/// Everything recorded into one command buffer, so the passes of an effect cost one submit
/// instead of one each. Every [`FullscreenPass::encode`] into a batch takes its own slot of the
/// pass's uniform ring, so passes that share a pass object and differ only in their uniform
/// (the rounds of a blur, the levels of a pyramid) keep distinct values: `queue.write_buffer`
/// lands before the whole submission, a single buffer would hold the last write for all of them.
pub(crate) struct Batch {
    encoder: horizon_gpu::CommandEncoder,
    id: u64,
}

static NEXT_BATCH: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);

impl Batch {
    pub(crate) fn new(gpu: &GraphicsDevice, label: &str) -> Self {
        Self {
            encoder: gpu.encoder(label),
            id: NEXT_BATCH.fetch_add(1, std::sync::atomic::Ordering::Relaxed),
        }
    }

    /// The encoder, for work that is recorded by hand between fullscreen passes (the glass).
    #[allow(dead_code)]
    pub(crate) fn encoder(&mut self) -> &mut horizon_gpu::CommandEncoder {
        &mut self.encoder
    }

    pub(crate) fn submit(self, gpu: &GraphicsDevice) {
        gpu.submit(self.encoder);
    }
}

/// How one pass lands on its output.
#[derive(Clone, Copy, Default)]
pub(crate) struct PassOptions {
    /// Keep what the output holds (an additive upsample, a pass that only touches a region).
    pub preserve: bool,
    /// Only draw in this rectangle of the output, `x, y, width, height`. A clear would wipe the
    /// whole attachment, so a scissored pass always preserves.
    pub scissor: Option<[u32; 4]>,
}

/// The uniform slots of a pass, one per encode of the batch being recorded.
struct UniformRing {
    buffer: RefCell<horizon_gpu::Buffer>,
    /// The size of the uniform struct, 16 byte aligned.
    bound: u64,
    stride: u64,
    capacity: Cell<u64>,
    /// The batch that is recording and the next free slot in it.
    cursor: Cell<(u64, u64)>,
}

/// One fullscreen-triangle pass with a fixed binding layout:
/// textures at `0..textures`, a filtering sampler at `textures`, and, when `uniform_size > 0`,
/// a dynamically offset uniform buffer at `textures + 1`. The WGSL must expose `vs_main` and
/// `fs_main` and write a single color target of the pass's format.
///
/// [`FullscreenPass::draw`] submits its own command buffer. Several draws of one pass in one
/// submission go through [`FullscreenPass::encode`] on a [`Batch`].
pub(crate) struct FullscreenPass {
    pipeline: horizon_gpu::RenderPipeline,
    bind_group_layout: horizon_gpu::BindGroupLayout,
    sampler: horizon_gpu::Sampler,
    uniform: Option<UniformRing>,
    textures: usize,
    label: String,
}

/// A cached pipeline is bound to both a logical device and its attachment format.
#[derive(Default)]
struct Attachment(Option<(horizon_gpu::Device, horizon_gpu::TextureFormat)>);
impl Attachment {
    fn changed(&mut self, gpu: &GraphicsDevice, format: horizon_gpu::TextureFormat) -> bool {
        if self
            .0
            .as_ref()
            .is_some_and(|(d, f)| *d == gpu.device && *f == format)
        {
            return false;
        }
        self.0 = Some((gpu.device.clone(), format));
        true
    }
}

impl FullscreenPass {
    pub(crate) fn new(
        gpu: &GraphicsDevice,
        format: horizon_gpu::TextureFormat,
        wgsl: &str,
        label: &str,
        textures: u32,
        uniform_size: u64,
    ) -> Result<Self, GraphicsError> {
        Self::new_with(gpu, wgsl, label, textures, uniform_size, format, None)
    }

    /// Like [`FullscreenPass::new`] for a color target of another format, optionally blended
    /// onto what is there (see [`PassOptions::preserve`]).
    pub(crate) fn new_with(
        gpu: &GraphicsDevice,
        wgsl: &str,
        label: &str,
        textures: u32,
        uniform_size: u64,
        format: horizon_gpu::TextureFormat,
        blend: Option<horizon_gpu::BlendState>,
    ) -> Result<Self, GraphicsError> {
        let device = &gpu.device;
        let shader = device.create_shader_module(horizon_gpu::ShaderModuleDescriptor {
            label: Some(label),
            source: horizon_gpu::ShaderSource::Wgsl(wgsl.into()),
        });
        let mut entries: Vec<horizon_gpu::BindGroupLayoutEntry> = (0..textures)
            .map(|binding| horizon_gpu::BindGroupLayoutEntry {
                binding,
                visibility: horizon_gpu::ShaderStages::FRAGMENT,
                ty: horizon_gpu::BindingType::Texture {
                    sample_type: horizon_gpu::TextureSampleType::Float { filterable: true },
                    view_dimension: horizon_gpu::TextureViewDimension::D2,
                    multisampled: false,
                },
                count: None,
            })
            .collect();
        entries.push(horizon_gpu::BindGroupLayoutEntry {
            binding: textures,
            visibility: horizon_gpu::ShaderStages::FRAGMENT,
            ty: horizon_gpu::BindingType::Sampler(horizon_gpu::SamplerBindingType::Filtering),
            count: None,
        });
        if uniform_size > 0 {
            entries.push(horizon_gpu::BindGroupLayoutEntry {
                binding: textures + 1,
                visibility: horizon_gpu::ShaderStages::FRAGMENT,
                ty: horizon_gpu::BindingType::Buffer {
                    ty: horizon_gpu::BufferBindingType::Uniform,
                    has_dynamic_offset: true,
                    min_binding_size: None,
                },
                count: None,
            });
        }
        let bind_group_layout = device.create_bind_group_layout(&horizon_gpu::BindGroupLayoutDescriptor {
            label: Some(label),
            entries: &entries,
        });
        let layout = device.create_pipeline_layout(&horizon_gpu::PipelineLayoutDescriptor {
            label: Some(label),
            bind_group_layouts: &[Some(&bind_group_layout)],
            immediate_size: 0,
        });
        let pipeline = device.create_render_pipeline(&horizon_gpu::RenderPipelineDescriptor {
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
                    format,
                    blend,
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
            mag_filter: horizon_gpu::FilterMode::Linear,
            min_filter: horizon_gpu::FilterMode::Linear,
            address_mode_u: horizon_gpu::AddressMode::ClampToEdge,
            address_mode_v: horizon_gpu::AddressMode::ClampToEdge,
            ..Default::default()
        });
        let uniform = (uniform_size > 0).then(|| {
            let bound = uniform_size.next_multiple_of(16);
            let align = u64::from(device.limits().min_uniform_buffer_offset_alignment).max(16);
            let stride = bound.next_multiple_of(align);
            let capacity = 8;
            UniformRing {
                buffer: RefCell::new(device.create_buffer(&horizon_gpu::BufferDescriptor {
                    label: Some(label),
                    size: stride * capacity,
                    usage: horizon_gpu::BufferUsages::UNIFORM | horizon_gpu::BufferUsages::COPY_DST,
                    mapped_at_creation: false,
                })),
                bound,
                stride,
                capacity: Cell::new(capacity),
                cursor: Cell::new((0, 0)),
            }
        });
        Ok(Self {
            pipeline,
            bind_group_layout,
            sampler,
            uniform,
            textures: textures as usize,
            label: label.to_owned(),
        })
    }

    /// Records a draw of `inputs` (bound in order) into `output` on `batch`. `uniform` is copied
    /// into this encode's own slot of the pass's uniform ring, truncated to the struct's size.
    pub(crate) fn encode(
        &self,
        gpu: &GraphicsDevice,
        batch: &mut Batch,
        inputs: &[&horizon_gpu::TextureView],
        output: &horizon_gpu::TextureView,
        uniform: &[u8],
        options: PassOptions,
    ) -> Result<(), GraphicsError> {
        if inputs.len() != self.textures {
            return Err(pass_error(format!(
                "{} expects {} input textures, got {}",
                self.label,
                self.textures,
                inputs.len()
            )));
        }
        let mut entries: Vec<horizon_gpu::BindGroupEntry<'_>> = inputs
            .iter()
            .enumerate()
            .map(|(binding, view)| horizon_gpu::BindGroupEntry {
                binding: binding as u32,
                resource: horizon_gpu::BindingResource::TextureView(view),
            })
            .collect();
        entries.push(horizon_gpu::BindGroupEntry {
            binding: self.textures as u32,
            resource: horizon_gpu::BindingResource::Sampler(&self.sampler),
        });
        // The ring's buffer may be replaced by a bigger one mid batch. Passes already recorded
        // keep the one they were bound to alive, with their data in it.
        let mut ring_buffer = None;
        let mut offset = 0u32;
        if let Some(ring) = &self.uniform {
            let (id, slot) = ring.cursor.get();
            let slot = if id == batch.id { slot } else { 0 };
            if slot >= ring.capacity.get() {
                let capacity = ring.capacity.get() * 2;
                *ring.buffer.borrow_mut() = gpu.device.create_buffer(&horizon_gpu::BufferDescriptor {
                    label: Some(&self.label),
                    size: ring.stride * capacity,
                    usage: horizon_gpu::BufferUsages::UNIFORM | horizon_gpu::BufferUsages::COPY_DST,
                    mapped_at_creation: false,
                });
                ring.capacity.set(capacity);
            }
            ring.cursor.set((batch.id, slot + 1));
            let buffer = ring.buffer.borrow().clone();
            let len = uniform.len().min(ring.bound as usize) & !3;
            if len > 0 {
                gpu.queue
                    .write_buffer(&buffer, slot * ring.stride, &uniform[..len]);
            }
            offset = (slot * ring.stride) as u32;
            ring_buffer = Some((buffer, ring.bound));
        }
        if let Some((buffer, bound)) = &ring_buffer {
            entries.push(horizon_gpu::BindGroupEntry {
                binding: self.textures as u32 + 1,
                resource: horizon_gpu::BindingResource::Buffer(horizon_gpu::BufferBinding {
                    buffer,
                    offset: 0,
                    size: std::num::NonZeroU64::new(*bound),
                }),
            });
        }
        let bind_group = gpu.device.create_bind_group(&horizon_gpu::BindGroupDescriptor {
            label: Some(&self.label),
            layout: &self.bind_group_layout,
            entries: &entries,
        });
        let preserve = options.preserve || options.scissor.is_some();
        let mut pass = batch
            .encoder
            .begin_render_pass(&horizon_gpu::RenderPassDescriptor {
                label: Some(&self.label),
                color_attachments: &[Some(horizon_gpu::RenderPassColorAttachment {
                    view: output,
                    depth_slice: None,
                    resolve_target: None,
                    ops: horizon_gpu::Operations {
                        load: if preserve {
                            horizon_gpu::LoadOp::Load
                        } else {
                            horizon_gpu::LoadOp::Clear(horizon_gpu::Color::TRANSPARENT)
                        },
                        store: horizon_gpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
        pass.set_pipeline(&self.pipeline);
        if let Some([x, y, w, h]) = options.scissor {
            pass.set_scissor_rect(x, y, w, h);
        }
        if ring_buffer.is_some() {
            pass.set_bind_group(0, Some(&bind_group), &[offset]);
        } else {
            pass.set_bind_group(0, Some(&bind_group), &[]);
        }
        pass.draw(0..3, 0..1);
        Ok(())
    }

    /// Draws `inputs` (bound in order) into `output`, replacing its contents, in a submission of
    /// its own.
    pub(crate) fn draw(
        &self,
        gpu: &GraphicsDevice,
        inputs: &[&RenderTarget],
        output: &RenderTarget,
        uniform: &[u8],
    ) -> Result<(), GraphicsError> {
        let views: Vec<&horizon_gpu::TextureView> = inputs.iter().map(|t| t.view()).collect();
        self.draw_views(gpu, &views, output.view(), uniform, false)
    }

    /// [`FullscreenPass::draw`] over raw views, for targets that are not a `RenderTarget`.
    /// With `preserve` the output keeps what it holds and the pass's blend state applies on top
    /// of it (an additive upsample), without it the output is cleared first and replaced.
    pub(crate) fn draw_views(
        &self,
        gpu: &GraphicsDevice,
        inputs: &[&horizon_gpu::TextureView],
        output: &horizon_gpu::TextureView,
        uniform: &[u8],
        preserve: bool,
    ) -> Result<(), GraphicsError> {
        let mut batch = Batch::new(gpu, &self.label);
        self.encode(
            gpu,
            &mut batch,
            inputs,
            output,
            uniform,
            PassOptions {
                preserve,
                scissor: None,
            },
        )?;
        batch.submit(gpu);
        Ok(())
    }

    /// Single-texture convenience for passes without a second input.
    pub(crate) fn draw_one(
        &self,
        gpu: &GraphicsDevice,
        input: &RenderTarget,
        output: &RenderTarget,
        uniform: &[u8],
    ) -> Result<(), GraphicsError> {
        self.draw(gpu, &[input], output, uniform)
    }
}

thread_local! {
    static COPY_PASS: RefCell<Option<(horizon_gpu::Device, horizon_gpu::TextureFormat, FullscreenPass)>> =
        const { RefCell::new(None) };
}

pub fn blit(
    gpu: &GraphicsDevice,
    source: &RenderTarget,
    output: &RenderTarget,
) -> Result<(), GraphicsError> {
    if std::ptr::eq(source, output) {
        return Ok(());
    }
    let format = output.format();
    COPY_PASS.with(|cell| {
        let mut cached = cell.borrow_mut();
        if !matches!(&*cached, Some((device, f, _)) if *device == gpu.device && *f == format) {
            let pass =
                FullscreenPass::new_with(gpu, COPY_WGSL, "horizon-blit", 1, 0, format, None)?;
            *cached = Some((gpu.device.clone(), format, pass));
        }
        let (_, _, pass) = cached
            .as_ref()
            .ok_or_else(|| pass_error("blit pipeline missing"))?;
        pass.draw_one(gpu, source, output, &[])
    })
}

/// A fullscreen post-processing pass input/output pair.
pub struct PostContext<'a> {
    pub gpu: &'a GraphicsDevice,
    pub source: &'a RenderTarget,
    pub output: &'a RenderTarget,
    /// Source size in pixels.
    pub source_size: [u32; 2],
    /// Output size in pixels.
    pub output_size: [u32; 2],
    /// Logical/pre-scale size in pixels (for effects that should stay stable under scaling).
    pub logical_size: [u32; 2],
    /// Frame delta time in seconds.
    pub dt: f32,
}

impl<'a> PostContext<'a> {
    pub fn new(
        gpu: &'a GraphicsDevice,
        source: &'a RenderTarget,
        output: &'a RenderTarget,
        dt: f32,
    ) -> Self {
        Self {
            gpu,
            source,
            output,
            source_size: source.size(),
            output_size: output.size(),
            logical_size: source.size(),
            dt,
        }
    }

    pub fn with_logical_size(mut self, logical_size: [u32; 2]) -> Self {
        self.logical_size = logical_size;
        self
    }
}

/// A composable post effect.
pub trait PostEffect {
    fn render(&mut self, ctx: &PostContext<'_>) -> Result<(), GraphicsError>;

    /// Whether the effect changes the picture right now. [`run_chain`] leaves out the effects
    /// that report `false`, which costs nothing, the way the C# `PostProcessor` passes the
    /// picture on past an effect that is switched off (`PostEffect.Enabled`, `PostContext.Copy`).
    /// An effect that answers `false` must be one whose `render` would only copy its source.
    fn is_active(&self) -> bool {
        true
    }
}

/// Ping-pong target cache for multi-pass effect chains.
#[derive(Default)]
pub struct EffectTargets {
    device: Option<horizon_gpu::Device>,
    targets: HashMap<([u32; 2], u8), RenderTarget>,
}

impl EffectTargets {
    pub fn new() -> Self {
        Self::default()
    }

    /// Ensures a cached target of the given size/key exists.
    pub fn get_or_create(
        &mut self,
        gpu: &GraphicsDevice,
        width: u32,
        height: u32,
        key: u8,
    ) -> Result<(), GraphicsError> {
        self.ensure_format(gpu, [width, height], key, crate::TargetFormat::Rgba8)
    }

    fn ensure_format(
        &mut self,
        gpu: &GraphicsDevice,
        [width, height]: [u32; 2],
        key: u8,
        format: crate::TargetFormat,
    ) -> Result<(), GraphicsError> {
        if self.device.as_ref() != Some(&gpu.device) {
            self.targets.clear();
            self.device = Some(gpu.device.clone());
        }
        let k = ([width.max(1), height.max(1)], key);
        if self
            .targets
            .get(&k)
            .is_none_or(|t| t.target_format() != format)
        {
            self.targets
                .insert(k, gpu.target_with_format(k.0[0], k.0[1], format)?);
        }
        Ok(())
    }
    pub fn get(&self, width: u32, height: u32, key: u8) -> Option<&RenderTarget> {
        self.targets.get(&([width.max(1), height.max(1)], key))
    }

    pub fn clear(&mut self) {
        self.device = None;
        self.targets.clear();
    }

    /// Drops the ping-pong targets of [`run_chain`] (keys 0 and 1) that are not of `size`, so
    /// that a window or scale that resizes does not keep every size it ever had alive.
    pub fn retain_chain_size(&mut self, size: [u32; 2]) {
        let size = [size[0].max(1), size[1].max(1)];
        self.targets
            .retain(|(s, key), _| *key >= CHAIN_KEYS || *s == size);
    }

    /// How many targets are alive, for diagnostics and tests.
    pub fn len(&self) -> usize {
        self.targets.len()
    }

    pub fn is_empty(&self) -> bool {
        self.targets.is_empty()
    }
}

/// The two keys [`run_chain`] ping-pongs between.
const CHAIN_KEYS: u8 = 2;

/// The cached ping-pong target for `key`, or an error if the chain did not create it.
fn chain_target<'a>(
    targets: &'a EffectTargets,
    size: [u32; 2],
    key: u8,
) -> Result<&'a RenderTarget, GraphicsError> {
    targets
        .get(size[0], size[1], key)
        .ok_or_else(|| pass_error("missing ping-pong target"))
}

/// Runs a sequence of effects, ping-ponging between two cached targets.
/// Final result is written to `output`. If no effect is active, the source is blitted.
///
/// As in the C# `PostProcessor`, the effects before the last run at the size of the picture
/// (`source`), and only the last one draws at the size of where the picture is shown (`output`),
/// which is what lets a CRT or a scaler be the effect that stretches. Effects that report
/// [`PostEffect::is_active`] as `false` are skipped without a copy. Ping-pong targets of a size
/// the chain no longer runs at are released.
pub fn run_chain(
    gpu: &GraphicsDevice,
    targets: &mut EffectTargets,
    effects: &mut [&mut dyn PostEffect],
    source: &RenderTarget,
    output: &RenderTarget,
    dt: f32,
    logical_size: [u32; 2],
) -> Result<(), GraphicsError> {
    let count = effects.iter().filter(|e| e.is_active()).count();
    let Some(last) = count.checked_sub(1) else {
        return blit(gpu, source, output);
    };
    let size = source.size();
    targets.retain_chain_size(size);
    // Active effect n < last writes to key n % 2, two keys are only needed past the third effect.
    for key in 0..last.min(CHAIN_KEYS as usize) as u8 {
        targets.ensure_format(gpu, size, key, output.target_format())?;
    }
    let mut latest: Option<u8> = None;
    let mut n = 0;
    for effect in effects.iter_mut() {
        if !effect.is_active() {
            continue;
        }
        let input = match latest {
            None => source,
            Some(key) => chain_target(targets, size, key)?,
        };
        let key = (n % CHAIN_KEYS as usize) as u8;
        let destination = if n == last {
            output
        } else {
            chain_target(targets, size, key)?
        };
        effect.render(&PostContext {
            gpu,
            source: input,
            output: destination,
            source_size: input.size(),
            output_size: destination.size(),
            logical_size,
            dt,
        })?;
        latest = Some(key);
        n += 1;
    }
    Ok(())
}
