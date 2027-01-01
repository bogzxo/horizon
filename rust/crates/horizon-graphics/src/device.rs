use crate::Caps3D;
use std::sync::{Arc, OnceLock};
use thiserror::Error;

mod formats;
mod readback;
pub use formats::{
    TargetFormat, convert_rgb10a2_to_float32, convert_rgb10a2_to_rgba8, convert_rgba8_to_float32,
    convert_rgba16f_to_float32, convert_rgba16f_to_srgb8, half_to_f32, linear_to_srgb_byte,
    srgb_byte_to_linear,
};
#[cfg(test)]
mod tests;

#[derive(Debug, Error)]
pub enum GraphicsError {
    #[error("Graphics adapter unavailable: {0}")]
    Adapter(#[from] horizon_gpu::RequestAdapterError),
    #[error("Graphics device unavailable: {0}")]
    Device(#[from] horizon_gpu::RequestDeviceError),
    #[error("invalid render size {width} × {height}. The maximum is {limit}")]
    Size { width: u32, height: u32, limit: u32 },
    #[error("GPU readback failed: {0}")]
    Readback(String),
    #[error("device cannot address {bytes} bytes in one buffer")]
    BufferSize { bytes: u64 },
    #[error("render target format {format} is not supported by this device")]
    UnsupportedFormat { format: String },
    #[error(
        "readback region {x},{y} {width}x{height} is outside the {texture_width}x{texture_height} texture"
    )]
    Region {
        x: u32,
        y: u32,
        width: u32,
        height: u32,
        texture_width: u32,
        texture_height: u32,
    },
    #[error(
        "readback of {length} bytes at offset {offset} exceeds the source ({buffer_size} bytes)"
    )]
    BufferRange {
        offset: u64,
        length: u64,
        buffer_size: u64,
    },
    #[error("readback source is not readable: {0}")]
    ReadbackSource(String),
    /// DX12 has no shader compiler for 3D.
    #[error("Can't draw 3D: {0}.")]
    NoCompiler(String),
}

/// The tag of the line [`announce_adapter`] prints. `scripts/verify.ps1` matches it per test case.
#[cfg(not(target_arch = "wasm32"))]
pub const GPU_DEVICE_TAG: &str = "HORIZON_GPU_DEVICE";

/// With `HORIZON_GPU_TEST=1`, the native GPU opt-ins, says on stderr which adapter a device was made on,
/// one line for every device: `HORIZON_GPU_DEVICE name="<adapter>" backend=<Backend> type=<DeviceType>`.
/// Without the variable nothing is printed. Every adapter of the workspace is requested here, so
/// the line follows the test that made the device, wherever its helper lives.
#[cfg(not(target_arch = "wasm32"))]
fn announce_adapter(adapter: &horizon_gpu::Adapter) {
    if std::env::var("HORIZON_GPU_TEST").as_deref() != Ok("1") {
        return;
    }
    let info = adapter.get_info();
    eprintln!(
        "{GPU_DEVICE_TAG} name={:?} backend={:?} type={:?}",
        info.name, info.backend, info.device_type
    );
}

/// One line for every device that 3D gets, so that a report of a slow game says which paths ran.
fn log_3d(gpu: &GraphicsDevice, caps: Caps3D) {
    let info = gpu.adapter.get_info();
    let (hardware, software) = caps.raster();
    horizon_core::log_info!(
        "3D renderer on {} ({:?}): {hardware:?}, software rasterizer for small clusters: {software:?}",
        info.name,
        info.backend
    );
}

/// Lets the callbacks of a device run, for whatever draws frames. When the driver says at this place that the device is
/// lost, wgpu panics, where its other functions only report the error. The callback for a lost device has run by then,
/// so the next frame finds out, and the program goes on with another device.
pub fn poll(device: &horizon_gpu::Device, how: horizon_gpu::PollType) -> Option<horizon_gpu::PollStatus> {
    unless_it_panics(|| device.poll(how).ok())
}

fn unless_it_panics<T>(work: impl FnOnce() -> Option<T>) -> Option<T> {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(work)).ok().flatten()
}

#[derive(Debug, Clone)]
pub struct GraphicsDevice {
    pub adapter: horizon_gpu::Adapter,
    pub device: horizon_gpu::Device,
    pub queue: horizon_gpu::Queue,
    /// What the canvas renderers of the device share, made by the first of them.
    canvas: Arc<OnceLock<crate::renderer::CanvasShared>>,
    /// Its compiled pipelines, where we keep them ourselves. Written once more with the last of the device's handles.
    #[cfg(not(target_arch = "wasm32"))]
    pipelines: Option<Arc<crate::pipeline_store::Kept>>,
    /// And its shaders on DX12, which are written beside the work.
    #[cfg(target_os = "windows")]
    _shaders: Arc<crate::shader_store::Finish>,
}

/// Holds the adapters of a new instance until one of them is chosen, and lets go of those before.
///
/// wgpu opens a device on every adapter to see what it can do, once when the instance is looked into and again when an
/// adapter is asked for, and each time that takes a quarter of a second. DX12 has one device for each adapter in a program and
/// gives it out again as long as somebody holds it. Nobody may hold one longer than that: after a card was lost its device
/// would be given out again, and there would never be a new one.
#[cfg(target_os = "windows")]
fn keep_open(adapters: Vec<horizon_gpu::Adapter>) {
    static OPEN: std::sync::Mutex<Vec<horizon_gpu::Adapter>> = std::sync::Mutex::new(Vec::new());
    let mut open = OPEN.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    let before = std::mem::replace(&mut *open, adapters);
    drop(open);
    drop(before);
}

impl GraphicsDevice {
    pub(crate) fn canvas_shared(&self) -> &crate::renderer::CanvasShared {
        self.canvas
            .get_or_init(|| crate::renderer::CanvasShared::new(&self.device))
    }
    /// Compiles what a canvas on a target of this format needs for its first frame: the shader, the pipeline
    /// that blends, and the two for text where it is drawn with the subpixels of the display. For a thread beside
    /// the start of a program. A frame that needs one of them meanwhile waits for it and doesn't compile it again.
    pub fn warm_canvas(&self, format: horizon_gpu::TextureFormat) {
        let warm = |mode| self.canvas_shared().pipeline(&self.device, format, false, mode);
        warm(crate::BlendMode::Alpha);
        if crate::font::may_draw_subpixels() {
            warm(crate::BlendMode::SubpixelErase);
            warm(crate::BlendMode::SubpixelInk);
        }
    }
    /// To be called with every picture that was shown, so that what was compiled since is kept for the next start.
    pub fn picture_shown(&self) {
        #[cfg(not(target_arch = "wasm32"))]
        if let Some(pipelines) = &self.pipelines {
            pipelines.picture_shown();
        }
    }
    /// Keeps what was compiled right now, for the end of a program, which doesn't always drop everything.
    pub fn keep_pipelines(&self) {
        #[cfg(not(target_arch = "wasm32"))]
        if let Some(pipelines) = &self.pipelines {
            pipelines.finish();
        }
    }
    /// How many canvas pipelines the device has compiled so far, for measuring a start.
    #[doc(hidden)]
    pub fn canvas_pipeline_count(&self) -> usize {
        self.canvas.get().map_or(0, |shared| shared.pipeline_count())
    }
    pub fn instance() -> horizon_gpu::Instance {
        #[cfg(target_os = "windows")]
        {
            Self::windows_instance(None, horizon_gpu::InstanceFlags::default())
        }
        #[cfg(not(target_os = "windows"))]
        horizon_gpu::Instance::new(horizon_gpu::InstanceDescriptor::new_without_display_handle().with_env())
    }
    /// What wgpu checks for a program that shows 3D. By itself it puts a dispatch and two barriers of its own before every
    /// indirect call, and a frame has some thirty of them. It wants to know that no size is above the limit, and the
    /// renderer's shaders keep theirs below it. On DX12 a shader that is called this way can't ask for `num_workgroups`,
    /// and a draw has to begin at vertex 0 and instance 0. `WGPU_VALIDATION_INDIRECT_CALL=1` brings the check back.
    ///
    /// Shaders are optimised in a build with debug assertions too. Without that they take several times as long, and DXC gives
    /// up on the light probes. `WGPU_DEBUG=1` brings the information for a shader debugger back.
    fn flags_3d() -> horizon_gpu::InstanceFlags {
        horizon_gpu::InstanceFlags::default() - horizon_gpu::InstanceFlags::VALIDATION_INDIRECT_CALL - horizon_gpu::InstanceFlags::DEBUG
    }
    /// [`instance_3d`](Self::instance_3d) on these APIs and no other, for a program that lets one choose.
    pub fn instance_3d_on(backends: horizon_gpu::Backends) -> horizon_gpu::Instance {
        let mut desc = horizon_gpu::InstanceDescriptor::new_without_display_handle();
        desc.flags = Self::flags_3d();
        let mut desc = desc.with_env();
        desc.backends = backends;
        horizon_gpu::Instance::new(desc)
    }
    /// [`instance`](Self::instance) for a program that shows 3D: on Windows, DX12 compiles its shaders
    /// with `dxcompiler.dll` where that is found, which mesh shaders and 64-bit atomics need. Without
    /// the file it is the same instance as before. A program that asks for no 3D has no use for this
    /// and never loads the file.
    pub fn instance_3d() -> horizon_gpu::Instance {
        #[cfg(target_os = "windows")]
        {
            let dxc = crate::dxc::find();
            // For tests, which make a device of their own in every process.
            if let Some(folder) = std::env::var_os("HORIZON_SHADERS").filter(|folder| !folder.is_empty()) {
                crate::shader_store::keep_in(folder.into());
            }
            if dxc.is_none() {
                horizon_core::log_info!(
                    "dxcompiler.dll not found next to the program or in HORIZON_DXC. On DX12, 3D runs without mesh shaders and 64-bit atomics"
                );
            }
            Self::windows_instance_3d(dxc.as_deref())
        }
        #[cfg(not(target_os = "windows"))]
        Self::instance_3d_on(horizon_gpu::Backends::all().with_env())
    }
    #[cfg(target_os = "windows")]
    fn windows_instance_3d(dxc: Option<&std::path::Path>) -> horizon_gpu::Instance {
        crate::dxc::note(dxc.is_some());
        Self::windows_instance(dxc, Self::flags_3d())
    }
    /// Whether this device can draw a scene in 3D in a time that anybody waits for. On DX12 that takes `dxcompiler.dll`. The compiler
    /// that wgpu has without the file is at the shaders of a scene for minutes, and the frame stays empty meanwhile.
    pub fn can_draw_3d(&self) -> Result<(), GraphicsError> {
        #[cfg(target_os = "windows")]
        if let Some(why) = crate::dxc::what_is_missing()
            && self.adapter.get_info().backend == horizon_gpu::Backend::Dx12
        {
            return Err(GraphicsError::NoCompiler(why));
        }
        Ok(())
    }
    /// `dxc` is a compiler library for DX12, or none to leave the choice to wgpu.
    #[cfg(target_os = "windows")]
    fn windows_instance(dxc: Option<&std::path::Path>, flags: horizon_gpu::InstanceFlags) -> horizon_gpu::Instance {
        // DirectComposition (`DxgiFromVisual`) unlocks `CompositeAlphaMode::PreMultiplied`
        // on Windows so native DWM Acrylic/Mica backdrops work cleanly without breaking opaque mode.
        // Default to DX12 so OpenGL's nvoglv64.dll ICD (~41 MB) is never loaded; fall back to
        // Vulkan only when no DX12 adapter is enumerated.
        let mut desc = horizon_gpu::InstanceDescriptor::new_without_display_handle();
        desc.backends = horizon_gpu::Backends::DX12;
        desc.flags = flags;
        desc.backend_options.dx12.presentation_system = horizon_gpu::Dx12SwapchainKind::DxgiFromVisual;
        if let Some(path) = dxc.and_then(std::path::Path::to_str) {
            desc.backend_options.dx12.shader_compiler = horizon_gpu::Dx12Compiler::DynamicDxc {
                dxc_path: path.to_string(),
            };
        }
        let desc = desc.with_env();
        let wanted = desc.backends;
        let instance = horizon_gpu::Instance::new(desc);
        // wgpu 31 makes `enumerate_adapters` async for wasm32; on native Windows it resolves
        // synchronously on the first poll.
        // Asked once, because it opens a device on every adapter.
        let no_dx12 = wanted.contains(horizon_gpu::Backends::DX12) && {
            keep_open(vec![]);
            let waker = std::task::Waker::noop();
            let mut cx = std::task::Context::from_waker(waker);
            let mut fut = std::pin::pin!(instance.enumerate_adapters(horizon_gpu::Backends::DX12));
            match std::future::Future::poll(fut.as_mut(), &mut cx) {
                std::task::Poll::Ready(adapters) => {
                    let none = adapters.is_empty();
                    keep_open(adapters);
                    none
                }
                std::task::Poll::Pending => false,
            }
        };
        if let Some(path) = dxc
            && no_dx12
        {
            // wgpu drops the whole backend when the library does not load.
            horizon_core::log_warning!("Can't start DX12 with {}. Retrying without it", path.display());
            crate::dxc::note(false);
            return Self::windows_instance(None, flags);
        }
        // Fall back to Vulkan only if no DX12 adapter exists.
        if wanted == horizon_gpu::Backends::DX12 && no_dx12 {
            let mut vk_desc = horizon_gpu::InstanceDescriptor::new_without_display_handle();
            vk_desc.flags = flags;
            let mut vk_desc = vk_desc.with_env();
            vk_desc.backends = horizon_gpu::Backends::VULKAN;
            return horizon_gpu::Instance::new(vk_desc);
        }
        instance
    }
    /// Creates an instance tuned for translucent DWM backdrop composition when `translucent` is set.
    pub fn instance_for_backdrop(translucent: bool) -> horizon_gpu::Instance {
        #[cfg(target_os = "windows")]
        {
            let mut desc = horizon_gpu::InstanceDescriptor::new_without_display_handle();
            if translucent {
                desc.backends = horizon_gpu::Backends::DX12;
                desc.backend_options.dx12.presentation_system =
                    horizon_gpu::Dx12SwapchainKind::DxgiFromVisual;
            }
            return horizon_gpu::Instance::new(desc.with_env());
        }
        #[cfg(not(target_os = "windows"))]
        {
            let _ = translucent;
            Self::instance()
        }
    }
    pub async fn headless() -> Result<Self, GraphicsError> {
        Self::request(&Self::instance(), None).await
    }
    pub async fn request(
        instance: &horizon_gpu::Instance,
        surface: Option<&horizon_gpu::Surface<'_>>,
    ) -> Result<Self, GraphicsError> {
        Self::request_with_timestamps(instance, surface, false).await
    }
    /// Request optional pass timestamps only on adapters advertising the feature.
    pub async fn request_with_timestamps(
        instance: &horizon_gpu::Instance,
        surface: Option<&horizon_gpu::Surface<'_>>,
        timestamps: bool,
    ) -> Result<Self, GraphicsError> {
        let adapter = Self::adapter(instance, surface).await?;
        let features = requested_features(adapter.features(), timestamps);
        let limits = required_limits(&adapter.limits());
        Self::open(adapter, features, limits, horizon_gpu::ExperimentalFeatures::disabled()).await
    }
    /// A device for the 3D renderer, and what it was given beyond the device of
    /// [`request`](Self::request): every part of [`Caps3D`] that the adapter has. An adapter with none
    /// of it gets the same device as `request`. Make the instance with
    /// [`instance_3d`](Self::instance_3d).
    pub async fn request_3d(
        instance: &horizon_gpu::Instance,
        surface: Option<&horizon_gpu::Surface<'_>>,
    ) -> Result<(Self, Caps3D), GraphicsError> {
        Self::request_3d_with(instance, surface, Caps3D::ALL).await
    }
    /// As [`request_3d`](Self::request_3d), with nothing that is not in `wanted`. Tests compare the
    /// pictures of a full and a plain device with it.
    pub async fn request_3d_with(
        instance: &horizon_gpu::Instance,
        surface: Option<&horizon_gpu::Surface<'_>>,
        wanted: Caps3D,
    ) -> Result<(Self, Caps3D), GraphicsError> {
        #[cfg(not(target_arch = "wasm32"))]
        let experimental = crate::experimental::token;
        #[cfg(target_arch = "wasm32")]
        let experimental = horizon_gpu::ExperimentalFeatures::disabled;
        Self::request_caps(instance, surface, wanted, experimental).await
    }
    /// `experimental` is called only for an adapter with mesh shaders or ray queries.
    async fn request_caps(
        instance: &horizon_gpu::Instance,
        surface: Option<&horizon_gpu::Surface<'_>>,
        wanted: Caps3D,
        experimental: fn() -> horizon_gpu::ExperimentalFeatures,
    ) -> Result<(Self, Caps3D), GraphicsError> {
        let mut adapter = Self::adapter(instance, surface).await?;
        let supported = adapter.limits();
        let info = adapter.get_info();
        let mut caps = Caps3D::offered(adapter.features(), &supported)
            .that_work_on(info.backend, info.device_type)
            .and(wanted);
        // Do not turn a scene's ordinary reflections into shader-based
        // BVH traversal on pre-M3 Apple devices. Developers can still opt
        // into software queries explicitly for comparison and debugging.
        #[cfg(target_vendor = "apple")]
        if !adapter.accelerated_ray_queries() && std::env::var_os("HORIZON_SOFTWARE_RAYS").as_deref() != Some(std::ffi::OsStr::new("1")) {
            caps.ray_queries = false;
        }
        #[cfg(not(target_arch = "wasm32"))]
        let mut sharc = horizon_gpu::RTXGI_COMPILED && caps.ray_queries
            && matches!(info.backend, horizon_gpu::Backend::Dx12 | horizon_gpu::Backend::Vulkan)
            && adapter.features().contains(horizon_gpu::RTXGI_FEATURES);
        while caps != Caps3D::default() {
            let supported = adapter.limits();
            let limits = caps.limits(required_limits(&supported), &supported);
            let experimental = if caps.mesh_shaders || caps.ray_queries {
                experimental()
            } else {
                horizon_gpu::ExperimentalFeatures::disabled()
            };
            let features = caps.features();
            #[cfg(not(target_arch = "wasm32"))]
            let features = if sharc { features | horizon_gpu::RTXGI_FEATURES } else { features };
            match Self::open(adapter, features, limits, experimental).await {
                Ok(gpu) => {
                    log_3d(&gpu, caps);
                    return Ok((gpu, caps));
                }
                Err(error) => {
                    // A browser hands out one device per adapter. On desktop
                    // keep the existing raster tier if ray queries were refused.
                    adapter = Self::adapter(instance, surface).await?;
                    #[cfg(not(target_arch = "wasm32"))]
                    if sharc {
                        horizon_core::log_warning!("device refused, trying without SHaRC: {error}");
                        sharc = false;
                        let info = adapter.get_info();
                        caps = caps.and(Caps3D::offered(adapter.features(), &adapter.limits())
                            .that_work_on(info.backend, info.device_type));
                        continue;
                    }
                    if caps.ray_queries {
                        horizon_core::log_warning!("device refused, trying without ray queries: {error}");
                        caps.ray_queries = false;
                        let info = adapter.get_info();
                        caps = caps.and(Caps3D::offered(adapter.features(), &adapter.limits())
                            .that_work_on(info.backend, info.device_type));
                    } else {
                        horizon_core::log_warning!("the device for 3D was refused, trying a plain one: {error}");
                        caps = Caps3D::default();
                    }
                }
            }
        }
        let limits = required_limits(&adapter.limits());
        let plain = horizon_gpu::ExperimentalFeatures::disabled();
        let gpu = Self::open(adapter, horizon_gpu::Features::empty(), limits, plain).await?;
        log_3d(&gpu, caps);
        Ok((gpu, caps))
    }
    async fn adapter(
        instance: &horizon_gpu::Instance,
        surface: Option<&horizon_gpu::Surface<'_>>,
    ) -> Result<horizon_gpu::Adapter, GraphicsError> {
        let adapter = instance
            .request_adapter(&adapter_options(
                surface,
                horizon_gpu::PowerPreference::HighPerformance,
            ))
            .await;
        #[cfg(target_os = "windows")]
        keep_open(vec![]);
        let adapter = adapter?;
        #[cfg(not(target_arch = "wasm32"))]
        announce_adapter(&adapter);
        Ok(adapter)
    }
    async fn open(
        adapter: horizon_gpu::Adapter,
        required_features: horizon_gpu::Features,
        required_limits: horizon_gpu::Limits,
        experimental_features: horizon_gpu::ExperimentalFeatures,
    ) -> Result<Self, GraphicsError> {
        // Deliberately require only core WebGPU features. Don't inherit native binding arrays
        // from the desktop adapter when developing a portable shader. The WebGPU default limits
        // are clamped to what the adapter has, so a weak adapter still gets a device, and the
        // texture size follows the adapter so a swapchain above 8192 pixels still fits. Only
        // `request_3d_with` asks for more, and only for what `Caps3D` names. Keeping compiled pipelines
        // is an addition that no shader sees, and a device without it only starts more slowly.
        #[cfg(not(target_arch = "wasm32"))]
        let required_features = required_features | crate::pipeline_store::feature(&adapter);
        let (device, queue) = adapter
            .request_device(&horizon_gpu::DeviceDescriptor {
                label: Some("Horizon"),
                required_features,
                required_limits,
                experimental_features,
                // A block goes back to the driver once nothing is in it. On Vulkan buffers and textures share them, and the
                // blocks of up to 64 MB that `MemoryUsage` takes hardly ever get empty when a game needs less than before.
                memory_hints: horizon_gpu::MemoryHints::Manual { suballocated_device_memory_block_size: (8 << 20)..(16 << 20) },
                ..Default::default()
            })
            .await?;
        #[cfg(not(target_arch = "wasm32"))]
        let pipelines = crate::pipeline_store::Kept::open(&adapter, &device).await;
        Ok(Self {
            adapter,
            device,
            queue,
            canvas: Arc::default(),
            #[cfg(not(target_arch = "wasm32"))]
            pipelines,
            #[cfg(target_os = "windows")]
            _shaders: Arc::new(crate::shader_store::Finish),
        })
    }
    pub fn encoder(&self, label: &str) -> horizon_gpu::CommandEncoder {
        self.device
            .create_command_encoder(&horizon_gpu::CommandEncoderDescriptor { label: Some(label) })
    }
    pub fn submit(&self, encoder: horizon_gpu::CommandEncoder) -> Option<horizon_gpu::SubmissionIndex> {
        self.queue.submit([encoder.finish()])
    }
    /// Creates the existing RGBA8 (`rgba8unorm`) render target.
    pub fn target(&self, width: u32, height: u32) -> Result<RenderTarget, GraphicsError> {
        self.target_with_format(width, height, TargetFormat::Rgba8)
    }
    /// Whether `format` can be used as a render target on this device: it must be allowed as a
    /// render attachment, a sampled texture and a copy source for readback.
    pub fn supports_format(&self, format: TargetFormat) -> bool {
        formats::supported_by_features(
            self.adapter
                .get_texture_format_features(format.texture_format()),
        )
    }
    /// Returns the first format in `candidates` that this device supports, in caller preference
    /// order. Returns [`GraphicsError::UnsupportedFormat`] listing the candidates when none are
    /// supported or the list is empty.
    pub fn choose_target_format(
        &self,
        candidates: &[TargetFormat],
    ) -> Result<TargetFormat, GraphicsError> {
        candidates
            .iter()
            .copied()
            .find(|&format| self.supports_format(format))
            .ok_or_else(|| GraphicsError::UnsupportedFormat {
                format: if candidates.is_empty() {
                    "no candidates".to_string()
                } else {
                    candidates
                        .iter()
                        .map(|format| format.name())
                        .collect::<Vec<_>>()
                        .join(", ")
                },
            })
    }
    /// Creates an offscreen render target in `format`. The target can be rendered to, sampled by
    /// a later pass and copied back with [`RenderTarget::read_rgba`] or
    /// [`RenderTarget::read_rgba_float`].
    pub fn target_with_format(
        &self,
        width: u32,
        height: u32,
        format: TargetFormat,
    ) -> Result<RenderTarget, GraphicsError> {
        self.check_size(width, height)?;
        if !self.supports_format(format) {
            return Err(GraphicsError::UnsupportedFormat {
                format: format.name().to_string(),
            });
        }
        let texture = self.device.create_texture(&horizon_gpu::TextureDescriptor {
            label: Some("Horizon offscreen color"),
            size: horizon_gpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: horizon_gpu::TextureDimension::D2,
            format: format.texture_format(),
            usage: horizon_gpu::TextureUsages::RENDER_ATTACHMENT
                | horizon_gpu::TextureUsages::COPY_SRC
                | horizon_gpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
            texture_binding_view_dimension: None,
        });
        let view = texture.create_view(&Default::default());
        Ok(RenderTarget {
            texture,
            view,
            format,
        })
    }
    /// Copies `length` bytes starting at `byte_offset` out of `buffer` through a staging buffer
    /// and returns them.
    ///
    /// A zero length is a no-op returning an empty vector. The source must have
    /// [`horizon_gpu::BufferUsages::COPY_SRC`]; a buffer without it returns
    /// [`GraphicsError::ReadbackSource`]. The requested byte range must lie inside the buffer
    /// (otherwise [`GraphicsError::BufferRange`]); it need not be copy-aligned, the copy is
    /// widened to the 4-byte WebGPU copy alignment and only the requested bytes are returned.
    /// On `wasm32` this awaits the browser's map callback, so it must be driven by an executor on
    /// the browser event loop rather than a blocking executor.
    pub async fn read_buffer(
        &self,
        buffer: &horizon_gpu::Buffer,
        byte_offset: u64,
        length: u64,
    ) -> Result<Vec<u8>, GraphicsError> {
        if length == 0 {
            return Ok(Vec::new());
        }
        readback::read_buffer_range(self, buffer, byte_offset, length).await
    }
    pub(crate) fn check_size(&self, width: u32, height: u32) -> Result<(), GraphicsError> {
        let limit = self.device.limits().max_texture_dimension_2d;
        if width == 0 || height == 0 || width > limit || height > limit {
            Err(GraphicsError::Size {
                width,
                height,
                limit,
            })
        } else {
            Ok(())
        }
    }
    pub(crate) fn check_buffer(&self, bytes: u64) -> Result<(), GraphicsError> {
        if bytes > self.device.limits().max_buffer_size {
            Err(GraphicsError::BufferSize { bytes })
        } else {
            Ok(())
        }
    }
}

/// An offscreen color target. The view can also be sampled by a subsequent post-processing pass.
///
/// [`RenderTarget::FORMAT`] remains the RGBA8 format of [`GraphicsDevice::target`];
/// [`GraphicsDevice::target_with_format`] creates linear `Rgba16Float` and packed `Rgb10A2`
/// targets as well.
pub struct RenderTarget {
    texture: horizon_gpu::Texture,
    view: horizon_gpu::TextureView,
    format: TargetFormat,
}
impl RenderTarget {
    /// The format of the existing RGBA8 target ([`TargetFormat::Rgba8`]).
    pub const FORMAT: horizon_gpu::TextureFormat = horizon_gpu::TextureFormat::Rgba8Unorm;
    pub fn view(&self) -> &horizon_gpu::TextureView {
        &self.view
    }
    pub fn size(&self) -> [u32; 2] {
        [self.texture.width(), self.texture.height()]
    }
    /// The underlying WebGPU texture format.
    pub fn format(&self) -> horizon_gpu::TextureFormat {
        self.format.texture_format()
    }
    /// The portable target format this target was created with.
    pub fn target_format(&self) -> TargetFormat {
        self.format
    }
    /// Reads the whole target as sRGB8 `RGBA8` rows in top-left order with the 256-byte transfer
    /// padding removed. Call on the render owner after submitting the desired frame.
    pub async fn read_rgba(&self, gpu: &GraphicsDevice) -> Result<Vec<u8>, GraphicsError> {
        let [width, height] = self.size();
        self.read_rgba_region(gpu, 0, 0, width, height).await
    }
    /// Reads a bounded region of the target as sRGB8 `RGBA8` rows in top-left order.
    ///
    /// An empty region returns an empty vector. `Rgba8` texels are copied unchanged;
    /// `Rgba16Float` texels are converted with the reference linear-to-sRGB clamp rules (values
    /// above 1.0 clip to 255, negatives and NaN to 0, non-finite alpha to 0) and `Rgb10A2`
    /// texels are unpacked with the reference rounding.
    pub async fn read_rgba_region(
        &self,
        gpu: &GraphicsDevice,
        x: u32,
        y: u32,
        width: u32,
        height: u32,
    ) -> Result<Vec<u8>, GraphicsError> {
        if width == 0 || height == 0 {
            return Ok(Vec::new());
        }
        let readback = readback::read_texture_region(self, gpu, x, y, width, height).await?;
        readback::to_rgba8(self.format, &readback.bytes, width, height, readback.plan)
    }
    /// Reads the whole target as unclamped `RGBA32F` (4 floats per texel) in top-left order.
    ///
    /// `Rgba16Float` values above 1.0 and below 0.0 are preserved, as are non-finite values;
    /// `Rgba8` and `Rgb10A2` texels are normalized to `0.0..=1.0`.
    pub async fn read_rgba_float(&self, gpu: &GraphicsDevice) -> Result<Vec<f32>, GraphicsError> {
        let [width, height] = self.size();
        self.read_rgba_float_region(gpu, 0, 0, width, height).await
    }
    /// Reads a bounded region of the target as unclamped `RGBA32F`, 4 floats per texel in
    /// top-left order. An empty region returns an empty vector.
    pub async fn read_rgba_float_region(
        &self,
        gpu: &GraphicsDevice,
        x: u32,
        y: u32,
        width: u32,
        height: u32,
    ) -> Result<Vec<f32>, GraphicsError> {
        if width == 0 || height == 0 {
            return Ok(Vec::new());
        }
        let readback = readback::read_texture_region(self, gpu, x, y, width, height).await?;
        readback::to_float32(self.format, &readback.bytes, width, height, readback.plan)
    }
}

/// Builds adapter request options preserving explicit power preference and never forcing a
/// software fallback adapter. On `wasm32`, `wgpu` 31.0.1 maps `HighPerformance`/`LowPower` to
/// `powerPreference` on `GpuRequestAdapterOptions` and omits the field only for `None`.
fn adapter_options<'a, 'b>(
    surface: Option<&'a horizon_gpu::Surface<'b>>,
    power_preference: horizon_gpu::PowerPreference,
) -> horizon_gpu::RequestAdapterOptions<'a, 'b> {
    horizon_gpu::RequestAdapterOptions {
        compatible_surface: surface,
        power_preference,
        force_fallback_adapter: false,
        ..Default::default()
    }
}

/// Selects only core WebGPU features plus optional `TIMESTAMP_QUERY` when advertised.
fn requested_features(supported: horizon_gpu::Features, timestamps: bool) -> horizon_gpu::Features {
    if timestamps {
        supported & horizon_gpu::Features::TIMESTAMP_QUERY
    } else {
        horizon_gpu::Features::empty()
    }
}

/// Clamps WebGPU default limits down to what `supported` provides while preserving its texture
/// resolution limits (both above and below 8192).
fn required_limits(supported: &horizon_gpu::Limits) -> horizon_gpu::Limits {
    horizon_gpu::Limits::default()
        .or_worse_values_from(supported)
        .using_resolution(supported.clone())
}

#[cfg(test)]
mod request_tests {
    use super::*;

    #[test]
    fn adapter_options_preserve_power_preference_and_reject_forced_fallback() {
        for pref in [
            horizon_gpu::PowerPreference::HighPerformance,
            horizon_gpu::PowerPreference::LowPower,
            horizon_gpu::PowerPreference::None,
        ] {
            let options = adapter_options(None, pref);
            assert_eq!(options.power_preference, pref);
            assert!(!options.force_fallback_adapter);
            assert!(options.compatible_surface.is_none());
        }
    }

    #[test]
    fn requested_features_stay_webgpu_portable_and_opt_into_timestamps_only() {
        let rich = horizon_gpu::Features::TIMESTAMP_QUERY
            | horizon_gpu::Features::TEXTURE_BINDING_ARRAY
            | horizon_gpu::Features::POLYGON_MODE_LINE;
        assert_eq!(requested_features(rich, false), horizon_gpu::Features::empty());
        assert_eq!(
            requested_features(rich, true),
            horizon_gpu::Features::TIMESTAMP_QUERY
        );
        assert!(horizon_gpu::Features::ALLOWED_ON_WEB_BACKEND.contains(requested_features(rich, true)));
        assert_eq!(
            requested_features(horizon_gpu::Features::TEXTURE_BINDING_ARRAY, true),
            horizon_gpu::Features::empty()
        );
    }

    #[test]
    fn required_limits_clamp_weak_adapters_and_keep_adapter_resolution() {
        let weak = horizon_gpu::Limits {
            max_texture_dimension_1d: 4096,
            max_texture_dimension_2d: 4096,
            max_texture_dimension_3d: 1024,
            max_buffer_size: 64 * 1024 * 1024,
            max_bind_groups: 2,
            ..horizon_gpu::Limits::default()
        };
        let weak_req = required_limits(&weak);
        assert_eq!(weak_req.max_texture_dimension_1d, 4096);
        assert_eq!(weak_req.max_texture_dimension_2d, 4096);
        assert_eq!(weak_req.max_texture_dimension_3d, 1024);
        assert_eq!(weak_req.max_buffer_size, 64 * 1024 * 1024);
        assert_eq!(weak_req.max_bind_groups, 2);

        let desktop = horizon_gpu::Limits {
            max_texture_dimension_1d: 16384,
            max_texture_dimension_2d: 16384,
            max_texture_dimension_3d: 4096,
            max_buffer_size: 1024 * 1024 * 1024,
            max_bind_groups: 8,
            ..horizon_gpu::Limits::default()
        };
        let desktop_req = required_limits(&desktop);
        assert_eq!(desktop_req.max_texture_dimension_1d, 16384);
        assert_eq!(desktop_req.max_texture_dimension_2d, 16384);
        assert_eq!(desktop_req.max_texture_dimension_3d, 4096);
        assert_eq!(
            desktop_req.max_buffer_size,
            horizon_gpu::Limits::default().max_buffer_size
        );
        assert_eq!(
            desktop_req.max_bind_groups,
            horizon_gpu::Limits::default().max_bind_groups
        );
    }
}
