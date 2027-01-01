//! Native reconstruction and low-latency services. An unsupported provider
//! is explicit and never changes simulation timing or selects another vendor.
use super::*;
use crate::{DlssModel, RayModel};

#[repr(u32)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DlssMode {
    Dlaa = 1,
    Quality = 2,
    Balanced = 3,
    Performance = 4,
    UltraPerformance = 5,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[repr(u32)]
pub enum ReflexMode {
    #[default]
    Off,
    On,
    Boost,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u32)]
pub enum LatencyMarker {
    SimulationStart,
    SimulationEnd,
    SubmitStart,
    SubmitEnd,
    PresentStart,
    PresentEnd,
    /// Call immediately before sampling input on the real frame.
    Sleep,
    TriggerFlash = 7,
    PcLatencyPing = 8,
    ControllerInputSample = 13,
    DeltaCalculation = 14,
    LateWarpPresentStart = 15,
    LateWarpPresentEnd = 16,
    CameraConstructed = 17,
    LateWarpSubmitStart = 18,
    LateWarpSubmitEnd = 19,
}

/// Unjittered row-vector matrices, equivalent to columns of the renderer's
/// column-vector matrices. Positions and orientations are from simulation.
#[derive(Clone, Copy, Debug, PartialEq)]
#[repr(C)]
pub struct CameraPose {
    pub world_to_view: [[f32; 4]; 4],
    pub view_to_clip: [[f32; 4]; 4],
}
const _: () = assert!(size_of::<CameraPose>() == 32 * 4);

impl CameraPose {
    /// The Reflex predictor in Streamline 2.14.16 fills its output with a
    /// camera-to-world pose despite its field name. Invert this rigid pose
    /// before exposing the same world-to-view convention as the input.
    #[cfg(horizon_streamline)]
    fn from_prediction(mut self) -> VideoResult<Self> {
        if !self.is_valid() {
            return Err(VideoError::InvalidInput);
        }
        let m = self.world_to_view;
        let dot = |i: usize, j: usize| -> f32 { (0..3).map(|k| m[i][k] * m[j][k]).sum() };
        for i in 0..3 {
            for j in 0..3 {
                let unit = if i == j { 1. } else { 0. };
                if (dot(i, j) - unit).abs() > 0.005 {
                    return Err(VideoError::InvalidInput);
                }
                self.world_to_view[i][j] = m[j][i];
            }
            self.world_to_view[3][i] = -dot(i, 3);
        }
        self.is_valid().then_some(self).ok_or(VideoError::InvalidInput)
    }

    pub fn is_valid(&self) -> bool {
        [&self.world_to_view, &self.view_to_clip]
            .into_iter()
            .all(|m| m.iter().all(|row| row.iter().all(|v| v.is_finite()) && row.iter().any(|&v| v != 0.)))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum VideoError {
    #[error("NGX Frame Warp omitted from this build")]
    WarpNotBuilt,
    #[error("no signed Frame Warp runtime installed")]
    WarpMissing,
    #[error("Streamline SDK omitted from this build")]
    NotBuilt,
    #[error("no local Streamline runtime")]
    NotInstalled,
    #[error("Streamline runtime requires an absolute directory")]
    Location,
    #[error("another device owns the Streamline runtime")]
    Busy,
    #[error("MetalFX is unavailable on this device or system")]
    MetalFxUnavailable,
    #[error("MetalFX declined the requested image formats or scaling ratio")]
    MetalFxSetup,
    #[error("unsupported graphics backend")]
    Backend,
    #[error("NVIDIA integration unavailable on this adapter")]
    Adapter,
    #[error("invalid size or incompatible frame images")]
    InvalidInput,
    #[error("Streamline failed to load")]
    Load,
    #[error("Streamline signature could not be verified")]
    Signature,
    #[error("incompatible Streamline API")]
    Interface,
    #[error("NVIDIA driver needs updating")]
    Driver,
    #[error("hardware-accelerated GPU scheduling is disabled")]
    Scheduling,
    #[error("Streamline requires a presentation proxy")]
    Presentation,
    #[error("Streamline returned {0}")]
    Provider(i32),
}
pub type VideoResult<T> = Result<T, VideoError>;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct VideoSupport {
    pub dlss: VideoResult<()>,
    /// Ray Reconstruction is a separate neural model and runtime.
    pub ray_reconstruction: VideoResult<()>,
    pub reflex: VideoResult<()>,
    /// Camera submission and prediction. Independent of presentation warp.
    pub reflex_camera: VideoResult<()>,
    /// NVIDIA NGX Frame Warp. The SDK camera functions alone do not enable it.
    pub frame_warp: VideoResult<()>,
    pub frame_generation: VideoResult<()>,
    pub image_scaling: VideoResult<()>,
    pub dynamic_vibrance: VideoResult<()>,
}

impl VideoSupport {
    fn unavailable(e: VideoError) -> Self {
        Self {
            dlss: Err(e),
            ray_reconstruction: Err(e),
            reflex: Err(e),
            reflex_camera: Err(e),
            frame_warp: Err(e),
            frame_generation: Err(e),
            image_scaling: Err(e),
            dynamic_vibrance: Err(e),
        }
    }
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct GenerationState {
    /// The driver's current DLSS-G validation flags. Zero when valid.
    pub flags: u32,
    pub minimum_extent: u32,
    pub maximum_extra_frames: u32,
    /// Number of real and generated frames presented since the previous query.
    pub presented: u32,
    pub supports_vsync: u32,
    pub supports_dynamic: u32,
}

/// Unjittered row-vector transforms. Each row is a column of the equivalent
/// column-vector matrix in the renderer. Motion points from this frame to the
/// previous frame after scaling. Depth is reversed with zero at infinity.
#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct ReconstructionCamera {
    pub view_to_clip: [[f32; 4]; 4],
    pub clip_to_view: [[f32; 4]; 4],
    pub clip_to_previous: [[f32; 4]; 4],
    pub previous_to_clip: [[f32; 4]; 4],
    pub jitter_pixels: [f32; 2],
    pub motion_scale: [f32; 2],
    pub position: [f32; 3],
    pub right: [f32; 3],
    pub up: [f32; 3],
    pub forward: [f32; 3],
    pub near: f32,
    pub far: f32,
    pub vertical_fov: f32,
    pub aspect: f32,
    pub reset: u32,
    pub orthographic: u32,
}
const _: () = assert!(size_of::<ReconstructionCamera>() == 86 * 4);

/// Nothing is loaded on SDK-free builds. The instance opens the optional SDK
/// before creating the driver. Ownership moves to exactly one device.
pub(super) struct Video {
    pub support: VideoSupport,
    #[cfg(horizon_streamline)]
    pub session: Option<Mutex<streamline::Session>>,
}

impl Video {
    #[cfg(horizon_streamline)]
    pub fn open(backend: Backend) -> Self {
        #[cfg(horizon_streamline)]
        if backend == Backend::Dx12 {
            return match streamline::Session::load() {
                Ok(session) => {
                    Self { support: VideoSupport::unavailable(VideoError::Adapter), session: Some(Mutex::new(session)) }
                }
                Err(e) => Self::unavailable(e),
            };
        }
        let _ = backend;
        Self::unavailable(if cfg!(horizon_streamline) { VideoError::Backend } else { VideoError::NotBuilt })
    }
    pub fn unavailable(e: VideoError) -> Self {
        Self {
            support: VideoSupport::unavailable(e),
            #[cfg(horizon_streamline)]
            session: None,
        }
    }
    pub fn attach(adapter: &Adapter, raw: &dyn driver::DynDevice) -> Self {
        #[cfg(horizon_streamline)]
        {
            let mut slot = adapter.0.driver.video.lock();
            if slot.session.is_none() {
                return Self { support: slot.support, session: None };
            }
            if adapter.0.raw.info.vendor != 0x10de {
                return Self::unavailable(VideoError::Adapter);
            }
            let mut owned = std::mem::replace(&mut *slot, Self::unavailable(VideoError::Busy));
            if let Some(session) = &mut owned.session {
                owned.support = session.get_mut().attach(raw).unwrap_or_else(VideoSupport::unavailable);
            }
            owned
        }
        #[cfg(not(horizon_streamline))]
        {
            let _ = (adapter, raw);
            Self::unavailable(VideoError::NotBuilt)
        }
    }
}

impl Device {
    pub fn video_support(&self) -> VideoSupport {
        self.0.ctx.video.support
    }
    /// The provider chooses the render dimensions. Cache the answer until the mode or output size changes.
    pub fn dlss_input_size(&self, mode: DlssMode, size: [u32; 2]) -> VideoResult<[u32; 2]> {
        self.video_support().dlss?;
        self.optimal_input(mode, size, false)
    }
    /// Query the Ray Reconstruction plugin independently. Its supported
    /// sizes may differ from those for ordinary Super Resolution.
    pub fn dlss_rr_input_size(&self, mode: DlssMode, size: [u32; 2]) -> VideoResult<[u32; 2]> {
        self.video_support().ray_reconstruction?;
        self.optimal_input(mode, size, true)
    }
    fn optimal_input(&self, mode: DlssMode, size: [u32; 2], rays: bool) -> VideoResult<[u32; 2]> {
        if size.contains(&0) {
            return Err(VideoError::InvalidInput);
        }
        #[cfg(horizon_streamline)]
        if let Some(s) = &self.0.ctx.video.session {
            return s.lock().optimal(mode, size, rays);
        }
        let _ = (mode, rays);
        Err(VideoError::NotBuilt)
    }
    pub fn set_reflex(&self, mode: ReflexMode, frame_limit_us: u32) -> VideoResult<()> {
        self.video_support().reflex?;
        #[cfg(horizon_streamline)]
        if let Some(s) = &self.0.ctx.video.session {
            return s.lock().reflex(mode, frame_limit_us);
        }
        let _ = (mode, frame_limit_us);
        Err(VideoError::NotBuilt)
    }
    /// Submit the game camera just after simulation. Use the current pose
    /// for both on the first frame, on camera cuts and after a reset.
    pub fn set_reflex_camera(
        &self,
        frame: u32,
        view: u32,
        current: &CameraPose,
        previous: &CameraPose,
    ) -> VideoResult<()> {
        self.video_support().reflex_camera?;
        if !current.is_valid() || !previous.is_valid() {
            return Err(VideoError::InvalidInput);
        }
        #[cfg(horizon_streamline)]
        if let Some(s) = &self.0.ctx.video.session {
            return s.lock().camera(frame, view, current, previous);
        }
        let _ = (frame, view);
        Err(VideoError::NotBuilt)
    }

    /// The first call enables prediction. No pose is available until the SDK
    /// has received subsequent frames. Never use this as a simulation input.
    pub fn predicted_camera(&self, frame: u32, view: u32) -> VideoResult<Option<CameraPose>> {
        self.video_support().reflex_camera?;
        #[cfg(horizon_streamline)]
        if let Some(s) = &self.0.ctx.video.session {
            return s.lock().predict(frame, view);
        }
        let _ = (frame, view);
        Err(VideoError::NotBuilt)
    }

    /// Most recent complete driver report. There is no fabricated timing
    /// while the driver warms up or when reports are not supported.
    pub fn latency_sample(&self) -> VideoResult<Option<LatencySample>> {
        self.video_support().reflex?;
        #[cfg(horizon_streamline)]
        if let Some(s) = &self.0.ctx.video.session {
            return s.lock().report();
        }
        Err(VideoError::NotBuilt)
    }

    pub fn latency_marker(&self, id: u32, marker: LatencyMarker) -> VideoResult<()> {
        self.video_support().reflex?;
        #[cfg(horizon_streamline)]
        if let Some(s) = &self.0.ctx.video.session {
            return s.lock().marker(id, marker);
        }
        let _ = (id, marker);
        Err(VideoError::NotBuilt)
    }
    /// Choose extra presents per simulation step. Zero disables generation.
    /// Only use this for the primary surface with valid scene and UI tags.
    pub fn set_frame_generation(&self, view: u32, extra: u32) -> VideoResult<()> {
        self.video_support().frame_generation?;
        #[cfg(horizon_streamline)]
        if let Some(s) = &self.0.ctx.video.session {
            return s.lock().generation(view, extra, None);
        }
        let _ = (view, extra);
        Err(VideoError::NotBuilt)
    }

    /// Vary the multiplier to approach the requested refresh rate. Zero asks
    /// the driver to follow the active display. The same primary-surface and
    /// motion requirements apply as for fixed frame generation.
    pub fn set_dynamic_frame_generation(&self, view: u32, target_hz: u32) -> VideoResult<()> {
        self.video_support().frame_generation?;
        #[cfg(horizon_streamline)]
        if let Some(s) = &self.0.ctx.video.session {
            return s.lock().generation(view, 0, Some(target_hz));
        }
        let _ = (view, target_hz);
        Err(VideoError::NotBuilt)
    }

    pub fn generation_state(&self, view: u32) -> VideoResult<GenerationState> {
        self.video_support().frame_generation?;
        #[cfg(horizon_streamline)]
        if let Some(s) = &self.0.ctx.video.session {
            return s.lock().generation_state(view);
        }
        let _ = view;
        Err(VideoError::NotBuilt)
    }
}

#[cfg(target_vendor = "apple")]
mod metal;
mod metal_fx;
#[cfg(horizon_streamline)]
mod streamline;
pub use metal_fx::*;
mod enhance;
pub use enhance::*;
mod warp;
pub(super) use warp::WarpDispatch;
pub use warp::{FrameWarp, WarpInputs};

/// All guides are at the input color resolution and match its jitter.
/// The three material buffers are linear RGBA16F and distance is R32F.
pub struct RayGuides<'a> {
    pub diffuse_albedo: &'a Texture,
    pub specular_albedo: &'a Texture,
    /// World-space shading normal in xyz and perceptual roughness in w.
    pub normal_roughness: &'a Texture,
    /// World units from the primary surface. Zero means no specular hit.
    pub specular_hit_distance: &'a Texture,
}

/// The four images are complete, non-aliased, single-sample 2D allocations.
/// Color is scene-linear HDR, depth reversed and velocity unjittered.
pub struct DlssFrame<'a> {
    /// Simulation ID shared with the latency markers for this real frame.
    pub frame: u32,
    /// Stable across frames, distinct between simultaneous camera views.
    pub view: u32,
    pub mode: DlssMode,
    pub camera: ReconstructionCamera,
    pub color: &'a Texture,
    pub depth: &'a Texture,
    pub motion: &'a Texture,
    pub output: &'a Texture,
    pub for_generation: bool,
}

/// Result of recording a provider's work in queue order. Query after submit.
/// No fence wait or GPU readback is needed.
#[derive(Clone, Debug, Default)]
pub struct Evaluation(Arc<std::sync::OnceLock<VideoResult<()>>>);

impl Evaluation {
    pub fn result(&self) -> Option<VideoResult<()>> {
        self.0.get().copied()
    }
}

pub(super) struct Reconstruction {
    frame: u32,
    view: u32,
    mode: DlssMode,
    camera: ReconstructionCamera,
    textures: [Texture; 4],
    model: u32,
    guides: Option<Box<[Texture; 4]>>,
    for_generation: bool,
    evaluation: Evaluation,
    fallback: CommandBuffer,
}

impl CommandEncoder {
    /// Record a DLSS dispatch. If the SDK rejects this frame during queue
    /// submission, execute the supplied replacement commands in its place.
    /// Validation errors are returned immediately without recording any work.
    pub fn dlss(&mut self, request: DlssFrame<'_>, fallback: CommandBuffer) -> VideoResult<Evaluation> {
        self.dlss_with_model(request, DlssModel::Automatic, fallback)
    }

    /// Super Resolution and DLAA with a specific model preference.
    pub fn dlss_with_model(
        &mut self,
        request: DlssFrame<'_>,
        model: DlssModel,
        fallback: CommandBuffer,
    ) -> VideoResult<Evaluation> {
        self.stream.ctx.video.support.dlss?;
        self.reconstruct_frame(request, model as u32, None, fallback)
    }

    /// Reconstruct the noisy lighting and upscale in one provider evaluation.
    /// Never stack a second SR dispatch on the reconstructed output.
    pub fn dlss_ray_reconstruction(
        &mut self,
        request: DlssFrame<'_>,
        guides: RayGuides<'_>,
        model: RayModel,
        fallback: CommandBuffer,
    ) -> VideoResult<Evaluation> {
        self.stream.ctx.video.support.ray_reconstruction?;
        self.reconstruct_frame(request, model as u32, Some(guides), fallback)
    }

    fn reconstruct_frame(
        &mut self,
        request: DlssFrame<'_>,
        model: u32,
        guides: Option<RayGuides<'_>>,
        fallback: CommandBuffer,
    ) -> VideoResult<Evaluation> {
        let ctx = &self.stream.ctx;
        if request.for_generation {
            ctx.video.support.frame_generation?;
        }
        let DlssFrame { frame, view, mode, camera, color, depth, motion, output, for_generation } = request;
        let valid = |t: &Texture, format: TextureFormat, usage: TextureUsages| {
            Arc::ptr_eq(&t.0.ctx, ctx)
                && matches!(t.0.storage, Storage::Device(_))
                && t.format() == format
                && t.usage().contains(usage)
                && t.dimension() == TextureDimension::D2
                && t.size().depth_or_array_layers == 1
                && t.sample_count() == 1
                && t.mip_level_count() == 1
        };
        let sampled = TextureUsages::TEXTURE_BINDING;
        if !Arc::ptr_eq(&fallback.ctx, ctx)
            || !valid(color, TextureFormat::Rgba16Float, sampled)
            || !valid(output, TextureFormat::Rgba16Float, TextureUsages::STORAGE_BINDING)
            || !valid(depth, TextureFormat::R32Float, sampled)
            || !valid(motion, TextureFormat::Rg16Float, sampled)
            || motion.size() != color.size()
            || depth.size() != color.size()
            || color == output
            || color.width() > output.width()
            || color.height() > output.height()
            || !(camera.near > 0.0 && camera.far > camera.near && camera.aspect > 0.0 && camera.vertical_fov > 0.0)
            || !camera.motion_scale.iter().all(|v| v.is_finite() && *v != 0.)
            || !camera.jitter_pixels.iter().all(|v| v.is_finite())
        {
            return Err(VideoError::InvalidInput);
        }
        let guides = if let Some(g) = guides {
            let images = [g.diffuse_albedo, g.specular_albedo, g.normal_roughness, g.specular_hit_distance];
            for (i, t) in images.iter().copied().enumerate() {
                let format = if i < 3 { TextureFormat::Rgba16Float } else { TextureFormat::R32Float };
                if !valid(t, format, sampled)
                    || t.size() != color.size()
                    || [color, depth, motion, output].contains(&t)
                    || images[..i].contains(&t)
                {
                    return Err(VideoError::InvalidInput);
                }
            }
            Some(Box::new(images.map(Clone::clone)))
        } else {
            None
        };
        let evaluation = Evaluation::default();
        let textures = [color, depth, motion, output].map(Clone::clone);
        self.push(Command::Reconstruct(Box::new(Reconstruction {
            frame,
            view,
            mode,
            camera,
            textures,
            model,
            guides,
            for_generation,
            evaluation: evaluation.clone(),
            fallback,
        })));
        Ok(evaluation)
    }
}

impl<'a> Batch<'a> {
    pub(super) fn reconstruct(&mut self, frame: &'a Reconstruction) -> Result<(), driver::DeviceError> {
        self.flush();
        for texture in &frame.textures[..3] {
            self.texture(texture, whole(), Tu::RESOURCE);
        }
        if let Some(guides) = &frame.guides {
            for image in guides.iter() {
                self.texture(image, whole(), Tu::RESOURCE);
            }
        }
        self.texture(&frame.textures[3], whole(), Tu::STORAGE_WRITE_ONLY);
        #[cfg(horizon_streamline)]
        let status = self
            .ctx
            .video
            .session
            .as_ref()
            .ok_or(VideoError::NotBuilt)
            .and_then(|s| s.lock().evaluate(self.raw, frame));
        #[cfg(not(horizon_streamline))]
        let status = {
            let _ = (frame.frame, frame.view, frame.mode, frame.model, &frame.camera, frame.for_generation);
            Err(VideoError::NotBuilt)
        };
        #[cfg(horizon_streamline)]
        if status.is_ok() && frame.for_generation {
            if let Some(s) = &self.ctx.video.session {
                self.until_present.surface = s.lock().primary();
                self.until_present.motion = Some([frame.textures[1].clone(), frame.textures[2].clone()]);
            }
        }
        let _ = frame.evaluation.0.set(status);
        if status.is_err() {
            self.execute(&frame.fallback.commands)?;
        }
        Ok(())
    }
}

pub(super) struct DisplayInputs {
    frame: u32,
    view: u32,
    hudless: Texture,
    ui: Option<Texture>,
    evaluation: Evaluation,
}

/// The graphics fence may signal before the presentation thread reaches
/// Present. Keep separate strong references until that surface consumes them.
#[derive(Default)]
pub(super) struct PresentationInputs {
    surface: Weak<Swap>,
    #[cfg(horizon_streamline)]
    motion: Option<[Texture; 2]>,
    #[cfg(horizon_streamline)]
    display: Option<(Texture, Option<Texture>)>,
}

impl PresentationInputs {
    pub fn complete(&mut self, swap: &Arc<Swap>) {
        if self.surface.as_ptr() == Arc::as_ptr(swap) {
            *self = Self::default();
        }
    }
}

impl CommandEncoder {
    /// Supply post-tone-map color before drawing any HUD, together with
    /// optional premultiplied UI. Both use the primary back buffer's extent.
    pub fn tag_display(
        &mut self,
        frame: u32,
        view: u32,
        hudless: &Texture,
        ui: Option<&Texture>,
    ) -> VideoResult<Evaluation> {
        let ctx = &self.stream.ctx;
        ctx.video.support.frame_generation?;
        let valid = |t: &Texture| {
            Arc::ptr_eq(&t.0.ctx, ctx)
                && matches!(t.0.storage, Storage::Device(_))
                && t.dimension() == TextureDimension::D2
                && t.sample_count() == 1
                && t.mip_level_count() == 1
                && t.size() == hudless.size()
                && t.size().depth_or_array_layers == 1
                && t.usage().contains(TextureUsages::TEXTURE_BINDING)
                && matches!(
                    t.format().remove_srgb_suffix(),
                    TextureFormat::Rgba8Unorm
                        | TextureFormat::Bgra8Unorm
                        | TextureFormat::Rgba16Float
                        | TextureFormat::Rgb10a2Unorm
                )
        };
        if !valid(hudless) || ui.is_some_and(|t| t == hudless || !valid(t)) {
            return Err(VideoError::InvalidInput);
        }
        let evaluation = Evaluation::default();
        self.push(Command::Display(Box::new(DisplayInputs {
            frame,
            view,
            hudless: hudless.clone(),
            ui: ui.cloned(),
            evaluation: evaluation.clone(),
        })));
        Ok(evaluation)
    }
}

impl<'a> Batch<'a> {
    pub(super) fn display(&mut self, input: &'a DisplayInputs) {
        self.flush();
        self.texture(&input.hudless, whole(), Tu::RESOURCE);
        if let Some(t) = &input.ui {
            self.texture(t, whole(), Tu::RESOURCE);
        }
        #[cfg(horizon_streamline)]
        let status = self.ctx.video.session.as_ref().ok_or(VideoError::NotBuilt).and_then(|s| {
            let mut session = s.lock();
            session.display(self.raw, input)?;
            self.until_present.surface = session.primary();
            self.until_present.display = Some((input.hudless.clone(), input.ui.clone()));
            Ok(())
        });
        #[cfg(not(horizon_streamline))]
        let status = {
            let _ = (input.frame, input.view, &self.until_present);
            Err(VideoError::NotBuilt)
        };
        let _ = input.evaluation.0.set(status);
    }
}

/// Reflex marker and GPU timestamps in microseconds. The simulation-to-GPU
/// interval excludes scanout and monitor latency.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LatencySample {
    pub frame: u64,
    pub simulation_start: u64,
    pub simulation_end: u64,
    pub submit_start: u64,
    pub submit_end: u64,
    pub present_start: u64,
    pub present_end: u64,
    pub gpu_start: u64,
    pub gpu_end: u64,
    /// Zero when missing from the driver report.
    pub input_sample: u64,
    pub camera_constructed: u64,
    pub driver_start: u64,
    pub driver_end: u64,
    pub render_queue_start: u64,
    pub render_queue_end: u64,
    pub gpu_active_us: u64,
    pub gpu_frame_us: u64,
    pub cross_adapter_copy_us: u64,
}

fn interval(begin: u64, end: u64) -> Option<u64> {
    if begin == 0 {
        return None;
    }
    end.checked_sub(begin)
}

impl LatencySample {
    pub fn simulation_to_gpu_us(self) -> Option<u64> {
        interval(self.simulation_start, self.gpu_end)
    }
    pub fn camera_to_gpu_us(self) -> Option<u64> {
        interval(self.camera_constructed, self.gpu_end)
    }
    pub fn render_queue_us(self) -> Option<u64> {
        interval(self.render_queue_start, self.render_queue_end)
    }
    pub fn input_to_gpu_us(self) -> Option<u64> {
        interval(self.input_sample, self.gpu_end)
    }
}
