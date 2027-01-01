//! Extensible spatial upscaler interface and private WGSL runner for [`crate::pipeline2d::Pipeline2D`].
//!
//! Mirrors C# `Horizon.Rendering.Scaling.ISpatialUpscaler` and `SpatialUpscale` while keeping
//! all raw `wgpu` handles internal to Horizon.
//!
//! On native targets, WGSL compilation and render-pipeline validation are checked synchronously
//! via `wgpu`'s `ErrorScopeGuard` and `ShaderModule::get_compilation_info()`.
//! On `wasm32` (WebGPU), validation completes asynchronously via `wasm_bindgen_futures::spawn_local`
//! without blocking the browser main thread; while pending (or after failure), Horizon never
//! draws with an unvalidated pipeline and falls back cleanly to CAS/bilinear.

use std::sync::Arc;
#[cfg(target_arch = "wasm32")]
use std::{cell::RefCell, rc::Rc};

use horizon_graphics::{GraphicsDevice, GraphicsError, RenderTarget};

/// Dimensions and parameters supplied to a custom [`SpatialUpscaler`] for one frame,
/// matching C# `Horizon.Rendering.Scaling.SpatialUpscale`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SpatialUpscale {
    /// Source scene texture dimensions in pixels (`[width, height]`).
    pub scene_extent: [u32; 2],
    /// Destination output dimensions in pixels (`[width, height]`).
    pub output_extent: [u32; 2],
    /// Requested sharpening strength in `[0.0, 1.0]`.
    pub sharpness: f32,
}

impl SpatialUpscale {
    pub fn new(scene_extent: [u32; 2], output_extent: [u32; 2], sharpness: f32) -> Self {
        let sharpness = if sharpness.is_finite() {
            sharpness.clamp(0.0, 1.0)
        } else {
            0.0
        };
        Self {
            scene_extent,
            output_extent,
            sharpness,
        }
    }

    pub const fn scene_width(self) -> u32 {
        self.scene_extent[0]
    }

    pub const fn scene_height(self) -> u32 {
        self.scene_extent[1]
    }

    pub const fn output_width(self) -> u32 {
        self.output_extent[0]
    }

    pub const fn output_height(self) -> u32 {
        self.output_extent[1]
    }
}

/// Horizon-owned validation and compilation status for the registered [`SpatialUpscaler`]
/// on the active GPU device and offscreen target format.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SpatialUpscalerStatus {
    /// No custom spatial upscaler is registered.
    Unset,
    /// Registered, awaiting compilation/validation on the current device and target format.
    Idle { name: &'static str },
    /// Asynchronous WebGPU shader/pipeline validation is in flight; Horizon falls back to
    /// CAS/bilinear until validation succeeds.
    Pending { name: &'static str },
    /// Shader and pipeline passed validation and are ready to execute.
    Ready { name: &'static str },
    /// Shader or pipeline failed validation; Horizon falls back to CAS/bilinear until the
    /// upscaler or device changes.
    Failed { name: &'static str, reason: String },
}

impl SpatialUpscalerStatus {
    pub const fn is_ready(&self) -> bool {
        matches!(self, Self::Ready { .. })
    }

    pub const fn is_pending(&self) -> bool {
        matches!(self, Self::Pending { .. })
    }

    pub const fn is_failed(&self) -> bool {
        matches!(self, Self::Failed { .. })
    }

    pub const fn name(&self) -> Option<&'static str> {
        match self {
            Self::Unset => None,
            Self::Idle { name }
            | Self::Pending { name }
            | Self::Ready { name }
            | Self::Failed { name, .. } => Some(name),
        }
    }

    pub fn error(&self) -> Option<&str> {
        match self {
            Self::Failed { reason, .. } => Some(reason.as_str()),
            _ => None,
        }
    }
}

/// Fixed Horizon-owned WGSL prelude prepended to fragment-only custom upscaler shaders.
///
/// Custom shaders sample straight sRGB RGBA from `source_tex` with `source_samp` (linear,
/// clamp-to-edge) or texel-load via `textureLoad`, read `params: SpatialUpscaleUniforms`,
/// and return `@location(0) vec4<f32>` from `@fragment fn fs_main(in: VsOut) -> @location(0) vec4<f32>`.
pub const SPATIAL_UPSCALE_WGSL_HEADER: &str = r#"
struct SpatialUpscaleUniforms {
    scene_size: vec2<f32>,
    output_size: vec2<f32>,
    inv_scene_size: vec2<f32>,
    inv_output_size: vec2<f32>,
    sharpness: f32,
    _pad0: f32,
    _pad1: f32,
    _pad2: f32,
};

@group(0) @binding(0) var source_tex: texture_2d<f32>;
@group(0) @binding(1) var source_samp: sampler;
@group(0) @binding(2) var<uniform> params: SpatialUpscaleUniforms;

struct VsOut {
    @builtin(position) pos: vec4<f32>,
    @location(0) uv: vec2<f32>,
};

@vertex
fn vs_main(@builtin(vertex_index) vid: u32) -> VsOut {
    var p = array<vec2<f32>, 3>(
        vec2<f32>(-1.0, -3.0),
        vec2<f32>(3.0, 1.0),
        vec2<f32>(-1.0, 1.0),
    );
    let xy = p[vid];
    var out: VsOut;
    out.pos = vec4<f32>(xy, 0.0, 1.0);
    out.uv = vec2<f32>(xy.x * 0.5 + 0.5, 1.0 - (xy.y * 0.5 + 0.5));
    return out;
}
"#;

/// User-supplied spatial upscaler executed by [`crate::pipeline2d::Pipeline2D`] when
/// `RenderScaleChoice::custom_upscaler` is enabled, matching C# `ISpatialUpscaler`.
///
/// All raw GPU resources remain internal to Horizon. Implementations provide a WGSL
/// fragment entry point `fs_main` using [`SPATIAL_UPSCALE_WGSL_HEADER`]'s fixed bindings
/// (or a complete WGSL module declaring the same `@group(0)` bindings and `vs_main`/`fs_main`).
pub trait SpatialUpscaler: Send + Sync {
    /// Display name reported in [`crate::presentation::RenderScalePlan2D::effective_custom`].
    fn name(&self) -> &'static str;

    /// Whether this upscaler can scale `pass.scene_extent` to `pass.output_extent`.
    /// Returning `false` falls back to CAS (or bilinear beyond CAS's 4x area reach).
    fn supports(&self, pass: SpatialUpscale) -> bool;

    /// WGSL fragment shader source defining `@fragment fn fs_main(in: VsOut) -> @location(0) vec4<f32>`.
    fn fragment_wgsl(&self) -> &str;
}

#[derive(Clone, PartialEq, Eq)]
struct CacheKey {
    upscaler_ptr: usize,
    name: &'static str,
    target_format: horizon_gpu::TextureFormat,
    epoch: u64,
    device: horizon_gpu::Device,
}

impl CacheKey {
    fn new(
        gpu: &GraphicsDevice,
        upscaler: &Arc<dyn SpatialUpscaler>,
        target_format: horizon_gpu::TextureFormat,
        epoch: u64,
    ) -> Self {
        Self {
            upscaler_ptr: Arc::as_ptr(upscaler) as *const () as usize,
            name: upscaler.name(),
            target_format,
            epoch,
            device: gpu.device.clone(),
        }
    }

    fn matches(
        &self,
        gpu: &GraphicsDevice,
        upscaler: &Arc<dyn SpatialUpscaler>,
        target_format: horizon_gpu::TextureFormat,
        epoch: u64,
    ) -> bool {
        self.upscaler_ptr == Arc::as_ptr(upscaler) as *const () as usize
            && self.target_format == target_format
            && self.epoch == epoch
            && self.device == gpu.device
    }
}

#[cfg(target_arch = "wasm32")]
enum AsyncOutcome {
    Pending,
    Ready(CustomSpatialPass),
    Failed(String),
}

#[cfg(target_arch = "wasm32")]
struct PendingSlot {
    epoch: u64,
    device: horizon_gpu::Device,
    wake: Option<crate::WakeHandle>,
    outcome: AsyncOutcome,
}

/// Cached GPU validation/pipeline state for the registered [`SpatialUpscaler`].
pub(crate) struct CustomSpatialCache(CacheState);

enum CacheState {
    Ready {
        key: CacheKey,
        pass: CustomSpatialPass,
    },
    #[cfg(target_arch = "wasm32")]
    Pending {
        key: CacheKey,
        slot: Rc<RefCell<PendingSlot>>,
    },
    Failed {
        key: CacheKey,
        reason: String,
    },
}

impl CustomSpatialCache {
    pub(crate) fn matches(
        &self,
        gpu: &GraphicsDevice,
        upscaler: &Arc<dyn SpatialUpscaler>,
        target_format: horizon_gpu::TextureFormat,
        epoch: u64,
    ) -> bool {
        self.key().matches(gpu, upscaler, target_format, epoch)
    }

    fn key(&self) -> &CacheKey {
        match &self.0 {
            CacheState::Ready { key, .. } | CacheState::Failed { key, .. } => key,
            #[cfg(target_arch = "wasm32")]
            CacheState::Pending { key, .. } => key,
        }
    }

    /// Promotes a completed asynchronous WebGPU validation into `Ready` or `Failed`.
    /// No-op on native targets where validation resolves synchronously.
    pub(crate) fn poll(&mut self) {
        #[cfg(target_arch = "wasm32")]
        {
            let transition = if let CacheState::Pending { key, slot } = &self.0 {
                let mut guard = slot.borrow_mut();
                match std::mem::replace(&mut guard.outcome, AsyncOutcome::Pending) {
                    AsyncOutcome::Pending => None,
                    AsyncOutcome::Ready(pass) => Some(CacheState::Ready {
                        key: key.clone(),
                        pass,
                    }),
                    AsyncOutcome::Failed(reason) => Some(CacheState::Failed {
                        key: key.clone(),
                        reason,
                    }),
                }
            } else {
                None
            };
            if let Some(next) = transition {
                self.0 = next;
            }
        }
    }

    /// Updates the [`crate::WakeHandle`] associated with an in-flight asynchronous
    /// WebGPU validation task (or clears it on suspend/detach).
    #[cfg(target_arch = "wasm32")]
    pub(crate) fn set_wake(&mut self, wake: Option<crate::WakeHandle>) {
        if let CacheState::Pending { slot, .. } = &self.0 {
            slot.borrow_mut().wake = wake;
        }
    }

    /// Starts compilation and validation on `gpu` for `upscaler` and `target_format`.
    /// Never blocks on `wasm32`; returns `Pending` until WebGPU finishes validating
    /// and invokes `wake` (if still live and valid) upon completion.
    pub(crate) fn start(
        gpu: &GraphicsDevice,
        upscaler: &Arc<dyn SpatialUpscaler>,
        target_format: horizon_gpu::TextureFormat,
        epoch: u64,
        wake: Option<crate::WakeHandle>,
    ) -> Self {
        #[cfg(not(target_arch = "wasm32"))]
        let _ = wake;
        let key = CacheKey::new(gpu, upscaler, target_format, epoch);
        let (full_wgsl, header_lines) = match prepare_wgsl(upscaler.fragment_wgsl()) {
            Ok(prepared) => prepared,
            Err(reason) => return Self(CacheState::Failed { key, reason }),
        };

        let device = &gpu.device;
        let label = format!("Horizon custom spatial upscaler ({})", upscaler.name());

        // Push validation scope immediately before creating shader + pipeline, and pop it
        // synchronously right after so unrelated GPU passes never enter this scope.
        let validation_scope = device.push_error_scope(horizon_gpu::ErrorFilter::Validation);
        let shader = device.create_shader_module(horizon_gpu::ShaderModuleDescriptor {
            label: Some(&label),
            source: horizon_gpu::ShaderSource::Wgsl(full_wgsl.into()),
        });
        let (bind_group_layout, pipeline) = create_pipeline(device, &shader, &label, target_format);
        let validation_fut = validation_scope.pop();
        let info_fut = shader.get_compilation_info();

        #[cfg(not(target_arch = "wasm32"))]
        {
            let validation_err = pollster::block_on(validation_fut);
            let info = pollster::block_on(info_fut);
            if let Some(reason) = resolve_validation_error(&info, validation_err, header_lines) {
                return Self(CacheState::Failed { key, reason });
            }
            let pass = CustomSpatialPass::from_validated(device, bind_group_layout, pipeline);
            Self(CacheState::Ready { key, pass })
        }

        #[cfg(target_arch = "wasm32")]
        {
            let slot = Rc::new(RefCell::new(PendingSlot {
                epoch,
                device: device.clone(),
                wake,
                outcome: AsyncOutcome::Pending,
            }));
            let weak = Rc::downgrade(&slot);
            let device_owned = device.clone();
            wasm_bindgen_futures::spawn_local(async move {
                let validation_err = validation_fut.await;
                let info = info_fut.await;
                // Guard dropped Pipeline2D, replaced upscaler, changed format, or replaced device.
                // Stale completions exit without waking the host.
                let Some(slot) = weak.upgrade() else {
                    return;
                };
                let wake_to_signal = {
                    let mut guard = slot.borrow_mut();
                    if guard.epoch != epoch || guard.device != device_owned {
                        return;
                    }
                    if let Some(reason) =
                        resolve_validation_error(&info, validation_err, header_lines)
                    {
                        guard.outcome = AsyncOutcome::Failed(reason);
                    } else {
                        let pass = CustomSpatialPass::from_validated(
                            &device_owned,
                            bind_group_layout,
                            pipeline,
                        );
                        guard.outcome = AsyncOutcome::Ready(pass);
                    }
                    guard.wake.clone()
                };
                if let Some(wake) = wake_to_signal {
                    wake.wake();
                }
            });
            Self(CacheState::Pending { key, slot })
        }
    }

    pub(crate) fn status(&self) -> SpatialUpscalerStatus {
        let name = self.key().name;
        match &self.0 {
            CacheState::Ready { .. } => SpatialUpscalerStatus::Ready { name },
            CacheState::Failed { reason, .. } => SpatialUpscalerStatus::Failed {
                name,
                reason: reason.clone(),
            },
            #[cfg(target_arch = "wasm32")]
            CacheState::Pending { slot, .. } => match &slot.borrow().outcome {
                AsyncOutcome::Pending => SpatialUpscalerStatus::Pending { name },
                AsyncOutcome::Ready(_) => SpatialUpscalerStatus::Ready { name },
                AsyncOutcome::Failed(reason) => SpatialUpscalerStatus::Failed {
                    name,
                    reason: reason.clone(),
                },
            },
        }
    }

    pub(crate) fn pass(&self) -> Option<&CustomSpatialPass> {
        match &self.0 {
            CacheState::Ready { pass, .. } => Some(pass),
            _ => None,
        }
    }
}

fn prepare_wgsl(raw: &str) -> Result<(String, u32), String> {
    let body = raw.trim();
    if body.is_empty() || !body.contains("fs_main") {
        return Err("custom spatial upscaler WGSL must define entry point fs_main".into());
    }
    let has_vertex = body.contains("@vertex");
    if has_vertex && !body.contains("vs_main") {
        return Err("custom spatial upscaler WGSL with @vertex must define vs_main".into());
    }
    if has_vertex {
        Ok((body.to_owned(), 0))
    } else {
        let header_lines = SPATIAL_UPSCALE_WGSL_HEADER.lines().count() as u32 + 1;
        Ok((
            format!("{SPATIAL_UPSCALE_WGSL_HEADER}\n{body}"),
            header_lines,
        ))
    }
}

fn resolve_validation_error(
    info: &horizon_gpu::CompilationInfo,
    validation_err: Option<horizon_gpu::Error>,
    header_lines: u32,
) -> Option<String> {
    let mut errors = Vec::new();
    for msg in &info.messages {
        if msg.message_type == horizon_gpu::CompilationMessageType::Error {
            if let Some(loc) = msg.location {
                let line = if header_lines > 0 && loc.line_number > header_lines {
                    loc.line_number - header_lines
                } else {
                    loc.line_number
                };
                errors.push(format!("line {}:{}: {}", line, loc.line_position, msg.message));
            } else {
                errors.push(msg.message.clone());
            }
        }
    }
    if !errors.is_empty() {
        return Some(errors.join("; "));
    }
    validation_err.map(|err| err.to_string())
}

fn create_pipeline(
    device: &horizon_gpu::Device,
    shader: &horizon_gpu::ShaderModule,
    label: &str,
    target_format: horizon_gpu::TextureFormat,
) -> (horizon_gpu::BindGroupLayout, horizon_gpu::RenderPipeline) {
    let bind_group_layout = device.create_bind_group_layout(&horizon_gpu::BindGroupLayoutDescriptor {
        label: Some("Horizon custom spatial upscaler bgl"),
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
        label: Some("Horizon custom spatial upscaler layout"),
        bind_group_layouts: &[Some(&bind_group_layout)],
        immediate_size: 0,
    });

    let pipeline = device.create_render_pipeline(&horizon_gpu::RenderPipelineDescriptor {
        label: Some(label),
        layout: Some(&pipeline_layout),
        vertex: horizon_gpu::VertexState {
            module: shader,
            entry_point: Some("vs_main"),
            compilation_options: Default::default(),
            buffers: &[],
        },
        fragment: Some(horizon_gpu::FragmentState {
            module: shader,
            entry_point: Some("fs_main"),
            compilation_options: Default::default(),
            targets: &[Some(horizon_gpu::ColorTargetState {
                format: target_format,
                blend: None,
                write_mask: horizon_gpu::ColorWrites::ALL,
            })],
        }),
        primitive: horizon_gpu::PrimitiveState {
            topology: horizon_gpu::PrimitiveTopology::TriangleList,
            ..Default::default()
        },
        depth_stencil: None,
        multisample: horizon_gpu::MultisampleState::default(),
        multiview_mask: None,
        cache: crate::graphics::pipeline_store::of(device).cache(),
    });

    (bind_group_layout, pipeline)
}

/// Private cached fullscreen pipeline for a validated [`SpatialUpscaler`].
pub(crate) struct CustomSpatialPass {
    bind_group_layout: horizon_gpu::BindGroupLayout,
    pipeline: horizon_gpu::RenderPipeline,
    sampler: horizon_gpu::Sampler,
    uniform_buffer: horizon_gpu::Buffer,
}

impl CustomSpatialPass {
    fn from_validated(
        device: &horizon_gpu::Device,
        bind_group_layout: horizon_gpu::BindGroupLayout,
        pipeline: horizon_gpu::RenderPipeline,
    ) -> Self {
        let sampler = device.create_sampler(&horizon_gpu::SamplerDescriptor {
            label: Some("Horizon custom spatial upscaler sampler"),
            address_mode_u: horizon_gpu::AddressMode::ClampToEdge,
            address_mode_v: horizon_gpu::AddressMode::ClampToEdge,
            address_mode_w: horizon_gpu::AddressMode::ClampToEdge,
            mag_filter: horizon_gpu::FilterMode::Linear,
            min_filter: horizon_gpu::FilterMode::Linear,
            mipmap_filter: horizon_gpu::MipmapFilterMode::Nearest,
            ..Default::default()
        });

        let uniform_buffer = device.create_buffer(&horizon_gpu::BufferDescriptor {
            label: Some("Horizon custom spatial upscaler uniforms"),
            size: 48,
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

    pub(crate) fn render(
        &self,
        gpu: &GraphicsDevice,
        source: &RenderTarget,
        destination: &RenderTarget,
        sharpness: f32,
    ) -> Result<(), GraphicsError> {
        let [sw, sh] = source.size();
        let [ow, oh] = destination.size();
        let sw_f = sw.max(1) as f32;
        let sh_f = sh.max(1) as f32;
        let ow_f = ow.max(1) as f32;
        let oh_f = oh.max(1) as f32;
        let sharp = if sharpness.is_finite() {
            sharpness.clamp(0.0, 1.0)
        } else {
            0.0
        };
        let uniforms = pack_uniforms([
            sw_f,
            sh_f,
            ow_f,
            oh_f,
            1.0 / sw_f,
            1.0 / sh_f,
            1.0 / ow_f,
            1.0 / oh_f,
            sharp,
            0.0,
            0.0,
            0.0,
        ]);
        gpu.queue.write_buffer(&self.uniform_buffer, 0, &uniforms);

        let bind_group = gpu.device.create_bind_group(&horizon_gpu::BindGroupDescriptor {
            label: Some("Horizon custom spatial upscaler bg"),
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

        let mut encoder = gpu
            .device
            .create_command_encoder(&horizon_gpu::CommandEncoderDescriptor {
                label: Some("Horizon custom spatial upscaler encoder"),
            });
        {
            let mut pass = encoder.begin_render_pass(&horizon_gpu::RenderPassDescriptor {
                label: Some("Horizon custom spatial upscaler pass"),
                color_attachments: &[Some(horizon_gpu::RenderPassColorAttachment {
                    view: destination.view(),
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
        gpu.queue.submit(Some(encoder.finish()));
        Ok(())
    }
}

fn pack_uniforms(values: [f32; 12]) -> [u8; 48] {
    let mut bytes = [0u8; 48];
    for (i, value) in values.into_iter().enumerate() {
        bytes[i * 4..(i + 1) * 4].copy_from_slice(&value.to_le_bytes());
    }
    bytes
}
