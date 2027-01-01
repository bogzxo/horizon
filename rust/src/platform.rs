//! One application handler for desktop and WebAssembly, and the pieces the
//! secondary windows share with it: presentation, window commands, the
//! clipboard and frame pacing.
use crate::capture::{self, Lap, Loop, Readbacks, Sink};
use crate::core::diagnostics::StartupTrace;
use crate::core::diagnostics::{EngineDiagnostics, FrameCounters, FrameStage};
use crate::desktop::{BackdropSurfacePlan, DesktopServices};
use crate::engine::FramePacing;
use crate::graphics::{GraphicsDevice, GraphicsError};
use crate::pipeline2d::{FrameInput2D, Pipeline2D, Pipeline2DStats};
use crate::refused::{RefusedFrames, ReportedErrors};
use crate::secondary::{SecondaryWindowQueue, SecondaryWindowRegistry};
use crate::{Frame, GameEngine, RunMode, Scene, SceneCommands, WindowConfig};
use crate::{FramePolicy, ThermalLevel};
use crate::{SubmittedFrame2D, SurfaceCommand, SurfaceState, SurfaceStatus};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use thiserror::Error;
use web_time::Instant;
use winit::{
    application::ApplicationHandler,
    dpi::{LogicalSize, PhysicalPosition, PhysicalSize},
    event::{DeviceEvent, DeviceId, WindowEvent},
    event_loop::{ActiveEventLoop, ControlFlow, EventLoop, EventLoopProxy},
    monitor::MonitorHandle,
    window::{Fullscreen, Window, WindowAttributes, WindowId, WindowLevel},
};
#[cfg(not(target_os = "macos"))]
use winit::window::CursorGrabMode;

#[derive(Debug, Error)]
pub enum RunError {
    #[error(transparent)]
    Mobile(#[from] crate::mobile::MobileError),
    #[error(transparent)]
    Graphics(#[from] GraphicsError),
    #[error(transparent)]
    Surface(#[from] horizon_gpu::CreateSurfaceError),
    #[error(transparent)]
    Window(#[from] winit::error::OsError),
    #[error(transparent)]
    EventLoop(#[from] winit::error::EventLoopError),
    #[error("the display doesn't support presentation with this GPU")]
    UnsupportedDisplay,
    #[error("WebGPU surface validation failed")]
    Validation,
    #[error("HTML canvas not found: {0}")]
    Canvas(String),
    #[error("the GPU device was lost: {0}")]
    DeviceLost(String),
    #[error("player: {0}")]
    StockPlayer(String),
    /// Frames that were asked for in files can't be made, see [`GameEngine::render`].
    #[error("{0}")]
    Render(String),
}

#[cfg(not(target_arch = "wasm32"))]
mod ahead;
#[cfg(all(feature = "nanite", not(target_arch = "wasm32")))]
mod generation;
#[cfg(any(windows, target_os = "linux"))]
mod apart;
#[cfg(any(windows, target_os = "linux"))]
pub use apart::{GameThread, game_threads, on_game_thread};
#[cfg(not(any(target_arch = "wasm32", target_os = "android", target_os = "ios")))]
mod early;
#[cfg(not(any(target_arch = "wasm32", target_os = "android", target_os = "ios")))]
pub use early::prepare_graphics;
#[cfg(not(any(target_arch = "wasm32", target_os = "android", target_os = "ios")))]
mod render;
#[cfg(all(feature = "tools", not(any(target_arch = "wasm32", target_os = "android", target_os = "ios"))))]
mod unseen;
#[cfg(not(any(target_arch = "wasm32", target_os = "android", target_os = "ios")))]
pub use render::{RenderJob, Rendered};
#[cfg(all(feature = "tools", not(any(target_arch = "wasm32", target_os = "android", target_os = "ios"))))]
pub use unseen::{Unseen, UnseenFrame, UnseenTimes, UnseenTrial};
#[cfg(all(feature = "nanite", not(any(target_arch = "wasm32", target_os = "android", target_os = "ios"))))]
pub use early::prepare_3d;
mod gpu_probe;
#[cfg(any(target_os = "macos", test))]
pub(crate) mod pointer_lock;
#[cfg(any(all(any(target_os = "macos", windows), feature = "tools"), test))]
mod stock_messages;
#[cfg(all(any(target_os = "macos", windows), feature = "tools"))]
mod stock_player;
#[cfg(all(any(target_os = "macos", windows), feature = "tools"))]
pub use stock_player::run_stock_player;

// A skipped or failed acquire must not publish a new frame or consume a scale plan.
fn publish_submission(
    engine: &mut GameEngine,
    extent: [u32; 2],
    result: &Result<bool, RunError>,
    submitted: impl FnOnce() -> (
        Pipeline2DStats,
        Option<crate::presentation::RenderScalePlan2D>,
    ),
) {
    let status = engine.resources.get_mut::<SurfaceStatus>().unwrap();
    status.extent = extent;
    if let Err(RunError::DeviceLost(reason)) = result {
        status.state = SurfaceState::DeviceLost;
        status.last_device_loss = Some((status.device_id, reason.clone()));
        status.error = Some(reason.clone());
    }
    if matches!(result, Ok(true)) {
        let offscreen = status.state == SurfaceState::Detached;
        let device_id = status.device_id;
        if offscreen {
            status.offscreen_frames += 1;
        }
        let frame_id = engine
            .resources
            .get::<SubmittedFrame2D>()
            .map_or(1, |s| s.frame_id + 1);
        let (stats, scale_plan) = submitted();
        engine.resources.insert(stats);
        if let Some(plan) = &scale_plan {
            engine.resources.insert(plan.clone());
        } else {
            engine
                .resources
                .remove::<crate::presentation::RenderScalePlan2D>();
        }
        engine.resources.insert(SubmittedFrame2D {
            frame_id,
            device_id,
            offscreen,
            stats,
            scale_plan,
        });
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct OutputPlan {
    format: horizon_gpu::TextureFormat,
    space: horizon_gpu::SurfaceColorSpace,
}
impl OutputPlan {
    fn choose(
        sdr: horizon_gpu::TextureFormat,
        caps: &horizon_gpu::SurfaceCapabilities,
        requested: bool,
        backdrop_sdr: bool,
        float_post_supported: bool,
    ) -> Self {
        use horizon_gpu::{SurfaceColorSpace as Space, SurfaceColorSpaces as Spaces, TextureFormat as F};
        let fallback = Self {
            format: sdr,
            space: Space::Auto,
        };
        if !requested || backdrop_sdr || !float_post_supported {
            return fallback;
        }
        let spaces = caps.color_spaces(F::Rgba16Float);
        let space = if spaces.contains(Spaces::EXTENDED_SRGB_LINEAR) {
            Space::ExtendedSrgbLinear
        } else if spaces.contains(Spaces::EXTENDED_SRGB) {
            Space::ExtendedSrgb
        } else {
            return fallback;
        };
        Self {
            format: F::Rgba16Float,
            space,
        }
    }
}

#[cfg(test)]
mod hdr_plan_tests {
    use super::*;
    use crate::{
        desktop::DisplayColorInfo,
        presentation::{DisplayColorStatus, HdrFallback},
    };
    use horizon_graphics::UiHdr;
    use horizon_gpu::{SurfaceColorSpace as Space, SurfaceColorSpaces as Spaces, TextureFormat as F};

    #[test]
    fn explicit_pair_then_sdr_replacement_and_backdrop_fallback() {
        let mut caps = horizon_gpu::SurfaceCapabilities::default();
        caps.formats.push(F::Bgra8UnormSrgb);
        caps.format_capabilities
            .push(horizon_gpu::SurfaceFormatCapabilities {
                format: F::Rgba16Float,
                color_spaces: Spaces::EXTENDED_SRGB,
            });
        let choose = |caps: &horizon_gpu::SurfaceCapabilities, request, alpha, supported| {
            OutputPlan::choose(caps.formats[0], caps, request, alpha, supported)
        };
        assert_eq!(choose(&caps, true, false, true).space, Space::ExtendedSrgb);
        caps.format_capabilities[0].color_spaces |= Spaces::EXTENDED_SRGB_LINEAR;
        assert_eq!(
            choose(&caps, true, false, true).space,
            Space::ExtendedSrgbLinear
        );
        for (request, alpha, supported) in [
            (false, false, true),
            (true, true, true),
            (true, false, false),
        ] {
            assert_eq!(
                choose(&caps, request, alpha, supported),
                OutputPlan {
                    format: F::Bgra8UnormSrgb,
                    space: Space::Auto
                }
            );
        }
        caps.format_capabilities.clear();
        caps.formats = vec![F::Rgba8Unorm, F::Rgba16Float];
        assert_eq!(
            choose(&caps, true, false, true),
            OutputPlan {
                format: F::Rgba8Unorm,
                space: Space::Auto
            }
        );
    }

    #[test]
    fn synthetic_display_and_power_do_not_override_surface_or_leak_across_ticks() {
        let active = DisplayColorInfo {
            is_hdr_active: true,
            current_headroom: 2.,
            max_potential_headroom: 4.,
            ..DisplayColorInfo::SDR
        };
        let normal = FramePolicy::default();
        let off = DisplayColorStatus::resolve(true, active, false, normal);
        assert_eq!(off.fallback, Some(HdrFallback::OutputUnavailable));
        let idle = DisplayColorStatus::resolve(true, DisplayColorInfo::SDR, true, normal);
        assert_eq!(idle.fallback, Some(HdrFallback::DisplayInactive));
        for status in [
            off,
            idle,
            DisplayColorStatus::resolve(false, active, true, normal),
            DisplayColorStatus::resolve(
                true,
                active,
                true,
                FramePolicy {
                    battery: true,
                    ..normal
                },
            ),
            DisplayColorStatus::resolve(
                true,
                active,
                true,
                FramePolicy {
                    low_power: true,
                    ..normal
                },
            ),
        ] {
            assert_eq!(status.ui_headroom, 1.);
            assert_eq!(status.emissive_boost(1., 3.), 1.);
        }
        let on = DisplayColorStatus::resolve(true, active, true, normal);
        UiHdr::with_headroom(on.ui_headroom, || {
            assert_eq!(UiHdr::emissive_boost(1., 2.), 1.5);
            UiHdr::with_headroom(off.ui_headroom, || {
                assert_eq!(UiHdr::effective_headroom(), 1.)
            });
            assert_eq!(UiHdr::effective_headroom(), 2.);
        });
        assert_eq!(UiHdr::effective_headroom(), 1.);
    }
}
fn display_report(info: &horizon_gpu::DisplayHdrInfo) -> crate::desktop::DisplayColorInfo {
    use crate::desktop::{DisplayColorGamut, DisplayColorInfo};
    let current = info
        .tone_map_headroom()
        .filter(|v| v.is_finite())
        .unwrap_or(1.)
        .max(1.);
    let potential = info
        .headroom
        .as_ref()
        .and_then(|h| h.potential)
        .filter(|h| h.is_finite())
        .unwrap_or(current)
        .max(current);
    DisplayColorInfo {
        is_hdr_active: current > 1.,
        current_headroom: current,
        max_potential_headroom: potential,
        sdr_white_nits: info
            .luminance
            .as_ref()
            .and_then(|l| l.sdr_white_nits)
            .filter(|n| n.is_finite() && *n > 0.)
            .unwrap_or(DisplayColorInfo::SDR.sdr_white_nits),
        gamut: match info.coarse.as_ref().and_then(|c| c.gamut) {
            Some(horizon_gpu::DisplayGamut::DisplayP3) => DisplayColorGamut::DisplayP3,
            Some(horizon_gpu::DisplayGamut::Rec2020) => DisplayColorGamut::Rec2020,
            _ => DisplayColorGamut::Srgb,
        },
    }
}

#[cfg(test)]
mod color_tests {
    use super::*;

    #[test]
    fn display_potential_does_not_create_current_headroom() {
        let mut info = horizon_gpu::DisplayHdrInfo::default();
        info.headroom = Some(horizon_gpu::DisplayHeadroom {
            current: None,
            potential: Some(4.),
            reference: None,
        });
        assert_eq!(display_report(&info).effective_headroom(), 1.);
        info.headroom.as_mut().unwrap().current = Some(2.);
        assert_eq!(display_report(&info).effective_headroom(), 2.);
    }
}

/// Per-presenter surface recovery snapshot. Device loss is handled separately.
/// A successful replacement clears the countdown but retains the last failure.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SurfaceRecovery {
    pub pending: bool,
    pub losses: u64,
    pub failures: u64,
    pub remaining_frames: u8,
    pub last_error: Option<Arc<str>>,
}

impl SurfaceRecovery {
    fn lose(&mut self, detached: bool) {
        if !detached && !self.pending {
            self.pending = true;
            self.losses = self.losses.saturating_add(1);
        }
    }

    fn should_retry(&mut self) -> bool {
        if self.remaining_frames > 0 {
            self.remaining_frames -= 1;
            return false;
        }
        self.pending
    }

    fn failed(&mut self, message: String) {
        self.failures = self.failures.saturating_add(1);
        self.last_error = Some(message.into());
        self.remaining_frames = 30;
    }

    fn clear_pending(&mut self) {
        self.pending = false;
        self.remaining_frames = 0;
    }
}

/// Milliseconds that finding the light of a new scene may add to a frame. Nobody should see more than 4 of them.
#[cfg(feature = "nanite")]
const LIGHT_MS: f32 = 3.5;

#[derive(Clone, Default)]
pub(crate) struct SurfaceFactory {
    #[cfg(any(windows, target_os = "linux"))]
    owner: Option<apart::SurfaceOwner>,
}

impl SurfaceFactory {
    fn create(&self, instance: &horizon_gpu::Instance, window: Arc<Window>) -> Result<horizon_gpu::Surface<'static>, RunError> {
        #[cfg(any(windows, target_os = "linux"))]
        if let Some(owner) = &self.owner {
            return owner.create(instance.clone(), window);
        }
        Ok(instance.create_surface(window)?)
    }
}

/// A window surface and the 2D pipeline that presents a [`Frame`] onto it.
pub struct Presenter {
    hdr_override: Option<String>,
    sdr_format: horizon_gpu::TextureFormat,
    backdrop_sdr: bool,
    last_color_request: Option<bool>,
    last_color_probe: Option<Instant>,
    color_report: crate::desktop::DisplayColorInfo,
    probe: Option<gpu_probe::Probe>,
    // The surface drops before the window it was created from.
    pub(crate) instance: horizon_gpu::Instance,
    pub(crate) surface_factory: SurfaceFactory,
    // Drop the generation session before unconfiguring the swap chain.
    #[cfg(all(feature = "nanite", not(target_arch = "wasm32")))]
    generation: generation::Generation,
    surface: Option<horizon_gpu::Surface<'static>>,
    config: horizon_gpu::SurfaceConfiguration,
    configured: bool,
    /// None for frames that go into files, see [`GameEngine::render`].
    window: Option<Arc<Window>>,
    readbacks: Readbacks,
    stats: Pipeline2DStats,
    detached: bool,
    /// The scene of the last frame was still on its way.
    pub(crate) loads: bool,
    /// Its frames go to an image of its own instead of the window, because that is minimized and its scene is still on its way.
    pub(crate) unseen: bool,
    /// The work of the last such frame, for which the next one waits. No display holds it back.
    unseen_work: Option<horizon_gpu::SubmissionIndex>,
    recovery: SurfaceRecovery,
    detached_target: Option<horizon_gpu::Texture>,
    capture_target: Option<CaptureTarget>,
    suspended: bool,
    pub(crate) lost: Arc<Mutex<Option<String>>>,
    /// Where the time spent submitting and presenting is counted, and what the
    /// renderer drew, when this is the engine's own window.
    diagnostics: Option<Arc<EngineDiagnostics>>,
    pub gpu: GraphicsDevice,
    pub pipeline: Pipeline2D,
    /// Made with the first frame that has a 3D scene, on this presenter's device, and gone with it. It is 38 KB, so it isn't kept
    /// here itself: whoever opens a window has a few presenters on the stack, and Windows gives the main thread 1 MB of that.
    #[cfg(feature = "nanite")]
    scene3d: Option<Box<crate::scene3d::SceneRenderer3D>>,
    /// On its way, for a scene that waits for it.
    #[cfg(feature = "nanite")]
    making3d: Option<crate::scene3d::Making3D>,
    /// Whether the last frame came to the display.
    #[cfg(feature = "nanite")]
    showed: bool,
    /// What the next scene is told about the time of its frame, see [`Presenter::tell_time`].
    #[cfg(feature = "nanite")]
    frame_time: crate::render3d::FrameTime,
    /// How long the display kept the program waiting since somebody asked.
    #[cfg(feature = "nanite")]
    waited: Duration,
    /// What the device refused since it is there, and the frames in a row it did so in.
    errors: Arc<ReportedErrors>,
    refused_frames: RefusedFrames,
    /// It draws on a thread of its own. Its times aren't those of the frame that the host has open then.
    is_apart: bool,
    /// When the display gave the image of the last frame.
    acquired: Option<Instant>,
}
// Same extent and format as the surface. Sampling and writing an sRGB pair
// decodes and encodes once each. No alpha blending or second UI/effects pass.
struct CaptureTarget {
    texture: horizon_gpu::Texture,
    blitter: horizon_gpu::util::TextureBlitter,
}
impl CaptureTarget {
    fn new(gpu: &GraphicsDevice, [width, height]: [u32; 2], format: horizon_gpu::TextureFormat) -> Self {
        let texture = gpu.device.create_texture(&horizon_gpu::TextureDescriptor {
            label: Some("Horizon final frame for readback"),
            size: horizon_gpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: horizon_gpu::TextureDimension::D2,
            format,
            usage: horizon_gpu::TextureUsages::RENDER_ATTACHMENT
                | horizon_gpu::TextureUsages::COPY_SRC
                | horizon_gpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
            texture_binding_view_dimension: None,
        });
        Self {
            texture,
            #[cfg(target_arch = "wasm32")]
            blitter: horizon_gpu::util::TextureBlitter::new(&gpu.device, format),
            #[cfg(not(target_arch = "wasm32"))]
            blitter: horizon_gpu::util::TextureBlitter::with_cache(
                &gpu.device, format, horizon_graphics::pipeline_store::of(&gpu.device).cache(),
            ),
        }
    }
    fn matches(&self, [width, height]: [u32; 2], format: horizon_gpu::TextureFormat) -> bool {
        self.texture.width() == width
            && self.texture.height() == height
            && self.texture.format() == format
    }
    fn present(&self, gpu: &GraphicsDevice, source: &horizon_gpu::TextureView, surface: &horizon_gpu::Texture) {
        let mut encoder = gpu.encoder("Horizon captured frame presentation");
        self.blitter.copy(
            &gpu.device,
            &mut encoder,
            source,
            &surface.create_view(&Default::default()),
        );
        gpu.submit(encoder);
    }
}

impl Presenter {
    /// The format that a window's surface has on nearly every computer.
    const USUAL: horizon_gpu::TextureFormat = horizon_gpu::TextureFormat::Bgra8UnormSrgb;

    /// Has the presenter time submitting and presenting into `diagnostics`, as
    /// [`FrameStage::Submit`] and [`FrameStage::Present`] of the frame the host has open.
    pub fn set_diagnostics(&mut self, diagnostics: Option<Arc<EngineDiagnostics>>) {
        self.diagnostics = diagnostics;
    }
    /// Creates the graphics device along with the surface. The first window of an
    /// application, or the only one.
    pub async fn new(window: Arc<Window>, vsync: bool) -> Result<Self, RunError> {
        Self::new_with_gpu_diagnostics(window, vsync, Self::diagnostics_enabled()).await
    }

    fn diagnostics_enabled() -> bool {
        cfg!(not(target_arch = "wasm32"))
            && std::env::var("HORIZON_GPU_DIAGNOSTICS").as_deref() == Ok("1")
    }
    /// Collect optional queue timestamps and device allocator bytes. Disabled by default.
    pub async fn new_with_gpu_diagnostics(
        window: Arc<Window>,
        vsync: bool,
        enabled: bool,
    ) -> Result<Self, RunError> {
        Self::create(window, vsync, enabled, None, SurfaceFactory::default()).await
    }
    async fn create(
        window: Arc<Window>,
        vsync: bool,
        enabled: bool,
        wake: Option<Box<dyn Fn() + Send + Sync>>,
        surface_factory: SurfaceFactory,
    ) -> Result<Self, RunError> {
        #[cfg(not(any(target_arch = "wasm32", target_os = "android", target_os = "ios")))]
        if let Some((instance, gpu)) = early::take() {
            let surface = surface_factory.create(&instance, window.clone())?;
            // Made without knowing the window, so it can be a card that doesn't reach its screen.
            if gpu.adapter.is_surface_supported(&surface) {
                let mut presenter = Self::on_device(instance, Some((surface, window)), gpu, vsync, enabled, wake)?;
                presenter.surface_factory = surface_factory;
                return Ok(presenter);
            }
        }
        let instance = Self::device_instance();
        StartupTrace::mark("graphics backends found");
        let surface = surface_factory.create(&instance, window.clone())?;
        let mut presenter = Self::create_for_surface(instance, surface, window, vsync, enabled, wake).await?;
        presenter.surface_factory = surface_factory;
        Ok(presenter)
    }

    /// What [`create_for_surface`](Self::create_for_surface) needs to find the device for its scenes.
    fn device_instance() -> horizon_gpu::Instance {
        // How long the steps of each start took, for the progress of the next one.
        #[cfg(all(feature = "nanite", any(target_os = "windows", target_os = "linux", target_os = "macos")))]
        if let Ok(cache) = crate::desktop::PlatformPaths::cache("Horizon") {
            crate::loading::progress::keep_in(cache.join("loading"));
        }
        // One folder for all games and for Hex, because most of their shaders are the same.
        #[cfg(all(feature = "nanite", target_os = "windows"))]
        if let Ok(cache) = crate::desktop::PlatformPaths::cache("Horizon") {
            crate::graphics::shader_store::keep_in(cache.join("shaders"));
        }
        // The same for Vulkan, where each program has a file of its own.
        #[cfg(any(target_os = "windows", target_os = "linux"))]
        crate::graphics::pipeline_store::keep_in(|| {
            crate::desktop::PlatformPaths::cache("Horizon").ok().map(|cache| cache.join("pipelines"))
        });
        #[cfg(feature = "nanite")]
        return GraphicsDevice::instance_3d();
        #[cfg(not(feature = "nanite"))]
        GraphicsDevice::instance()
    }

    async fn create_for_surface(
        instance: horizon_gpu::Instance,
        surface: horizon_gpu::Surface<'static>,
        window: Arc<Window>,
        vsync: bool,
        enabled: bool,
        wake: Option<Box<dyn Fn() + Send + Sync>>,
    ) -> Result<Self, RunError> {
        let gpu = Self::device(&instance, Some(&surface)).await?;
        StartupTrace::mark("graphics device made");
        Self::on_device(instance, Some((surface, window)), gpu, vsync, enabled, wake)
    }

    /// The device for the scenes of a program.
    async fn device(
        instance: &horizon_gpu::Instance,
        surface: Option<&horizon_gpu::Surface<'_>>,
    ) -> Result<GraphicsDevice, GraphicsError> {
        // A menu can enable adaptive scaling after device creation. Negotiate
        // the optional feature now, but allocate no markers until needed.
        #[cfg(not(feature = "nanite"))]
        return GraphicsDevice::request_with_timestamps(instance, surface, true).await;
        // The same holds for a scene in 3D. Timestamps are among what this asks for.
        #[cfg(feature = "nanite")]
        GraphicsDevice::request_3d(instance, surface)
            .await
            .map(|(gpu, _)| gpu)
    }

    fn on_device(
        instance: horizon_gpu::Instance,
        shown: Option<(horizon_gpu::Surface<'static>, Arc<Window>)>,
        gpu: GraphicsDevice,
        vsync: bool,
        enabled: bool,
        wake: Option<Box<dyn Fn() + Send + Sync>>,
    ) -> Result<Self, RunError> {
        let lost = Arc::new(Mutex::new(None));
        let report = Arc::downgrade(&lost);
        // A browser has no Vulkan to ask, and its adapter can't go along with the callback.
        #[cfg(not(target_arch = "wasm32"))]
        let adapter = gpu.adapter.clone();
        gpu.device.set_device_lost_callback(move |reason, message| {
            if let Some(report) = report.upgrade()
                && let Ok(mut slot) = report.lock()
                && slot.is_none()
            {
                #[cfg(not(target_arch = "wasm32"))]
                let message = message + &crate::graphics::vulkan_refusals(&adapter);
                let reason = format!("{reason:?}: {message}");
                crate::core::log_warning!("Graphics device lost. Creating a new one. {reason}");
                *slot = Some(reason);
                drop(slot);
                // A shared secondary may detect the loss while the primary
                // application is idle. Recovery runs on the host event loop.
                if let Some(wake) = &wake {
                    wake();
                }
            }
        });
        let (errors, gone) = (Arc::new(ReportedErrors::default()), Arc::downgrade(&lost));
        let told = errors.clone();
        gpu.device.on_uncaptured_error(Arc::new(move |error| {
            let gone = gone.upgrade().is_none_or(|lost| lost.lock().is_ok_and(|reason| reason.is_some()));
            if let Some(line) = told.line(gone, &error) {
                crate::core::log_error!("{line}");
            }
        }));
        let mut presenter = Self::configure(instance, shown, gpu, vsync, lost)?;
        presenter.errors = errors;
        #[cfg(all(feature = "nanite", not(any(target_arch = "wasm32", target_os = "android", target_os = "ios"))))]
        {
            presenter.making3d = early::take_3d(&presenter.gpu);
        }
        if enabled {
            presenter.probe = Some(gpu_probe::Probe::new(&presenter.gpu, true));
        }
        Ok(presenter)
    }
    /// A surface for another window on a device that already exists.
    pub fn with_device(
        instance: horizon_gpu::Instance,
        gpu: GraphicsDevice,
        window: Arc<Window>,
        vsync: bool,
    ) -> Result<Self, RunError> {
        Self::with_device_on(instance, gpu, window, vsync, SurfaceFactory::default())
    }

    pub(crate) fn with_device_on(
        instance: horizon_gpu::Instance,
        gpu: GraphicsDevice,
        window: Arc<Window>,
        vsync: bool,
        surface_factory: SurfaceFactory,
    ) -> Result<Self, RunError> {
        let surface = surface_factory.create(&instance, window.clone())?;
        let mut presenter = Self::configure(instance, Some((surface, window)), gpu, vsync, Default::default())?;
        presenter.surface_factory = surface_factory;
        Ok(presenter)
    }
    fn configure(
        instance: horizon_gpu::Instance,
        shown: Option<(horizon_gpu::Surface<'static>, Arc<Window>)>,
        gpu: GraphicsDevice,
        vsync: bool,
        lost: Arc<Mutex<Option<String>>>,
    ) -> Result<Self, RunError> {
        let mut config = match &shown {
            Some((surface, window)) => {
                let size = crate::mobile::surface_size(window);
                let mut config = surface
                    .get_default_config(&gpu.adapter, size.width.max(1), size.height.max(1))
                    .ok_or(RunError::UnsupportedDisplay)?;
                let caps = surface.get_capabilities(&gpu.adapter);
                if caps.alpha_modes.contains(&horizon_gpu::CompositeAlphaMode::Opaque) {
                    config.alpha_mode = horizon_gpu::CompositeAlphaMode::Opaque;
                }
                config
            }
            None => horizon_gpu::SurfaceConfiguration {
                usage: horizon_gpu::TextureUsages::RENDER_ATTACHMENT,
                format: Self::USUAL,
                color_space: horizon_gpu::SurfaceColorSpace::Auto,
                width: 1,
                height: 1,
                present_mode: horizon_gpu::PresentMode::AutoNoVsync,
                desired_maximum_frame_latency: 1,
                alpha_mode: horizon_gpu::CompositeAlphaMode::Opaque,
                view_formats: vec![],
            },
        };
        let detached = shown.is_none();
        let (surface, window) = shown.unzip();
        config.desired_maximum_frame_latency = 1;
        config.present_mode = if vsync {
            horizon_gpu::PresentMode::AutoVsync
        } else {
            horizon_gpu::PresentMode::AutoNoVsync
        };
        let pipeline = Pipeline2D::new(&gpu, config.format);
        let mut presenter = Self {
            sdr_format: config.format,
            backdrop_sdr: false,
            last_color_request: None,
            last_color_probe: None,
            color_report: crate::desktop::DisplayColorInfo::SDR,
            hdr_override: std::env::var("HORIZON_HDR").ok(),
            instance,
            surface_factory: SurfaceFactory::default(),
            surface,
            config,
            configured: false,
            window,
            readbacks: Readbacks::default(),
            stats: Pipeline2DStats::default(),
            detached,
            loads: false,
            unseen: false,
            unseen_work: None,
            recovery: SurfaceRecovery::default(),
            detached_target: None,
            capture_target: None,
            #[cfg(all(feature = "nanite", not(target_arch = "wasm32")))]
            generation: Default::default(),
            suspended: false,
            lost,
            diagnostics: None,
            probe: None,
            gpu,
            pipeline,
            #[cfg(feature = "nanite")]
            scene3d: None,
            #[cfg(feature = "nanite")]
            making3d: None,
            #[cfg(feature = "nanite")]
            showed: false,
            #[cfg(feature = "nanite")]
            frame_time: Default::default(),
            #[cfg(feature = "nanite")]
            waited: Duration::ZERO,
            errors: Default::default(),
            refused_frames: Default::default(),
            is_apart: false,
            acquired: None,
        };
        presenter.reconfigure();
        Ok(presenter)
    }
    /// Configures the swapchain unconditionally when dimensions are non-zero.
    pub fn reconfigure(&mut self) {
        #[cfg(all(feature = "nanite", not(target_arch = "wasm32")))]
        self.generation.reset();
        if self.config.width != 0
            && self.config.height != 0
            && let Some(surface) = &self.surface
        {
            surface.configure(&self.gpu.device, &self.config);
            self.configured = true;
        }
    }
    pub fn resize(&mut self, size: [u32; 2]) {
        if size.contains(&0) {
            self.capture_target = None;
            self.pipeline.release_light_cells();
        }
        let limit = self.gpu.device.limits().max_texture_dimension_2d;
        let width = size[0].min(limit);
        let height = size[1].min(limit);
        if self.configured && width == self.config.width && height == self.config.height {
            return;
        }
        self.config.width = width;
        self.config.height = height;
        self.reconfigure();
    }
    pub fn size(&self) -> [u32; 2] {
        [self.config.width, self.config.height]
    }
    /// What the surface can do on this adapter, for negotiating a translucent backdrop.
    pub fn surface_capabilities(&self) -> Option<horizon_gpu::SurfaceCapabilities> {
        let surface = self.surface.as_ref()?;
        Some(surface.get_capabilities(&self.gpu.adapter))
    }
    /// Takes the alpha mode (and surface format) a backdrop negotiated, and configures
    /// the surface again. A new format means the pipeline is built again, for the same
    /// device, and what it had uploaded is uploaded again as it is drawn.
    pub fn apply_surface_plan(&mut self, plan: &BackdropSurfacePlan) {
        let alpha_changed = self.config.alpha_mode != plan.alpha_mode;
        let mut changed = alpha_changed;
        self.config.alpha_mode = plan.alpha_mode;
        self.backdrop_sdr = plan.prefer_sdr || plan.wants_alpha;
        horizon_graphics::Font::set_translucent_surface(plan.wants_alpha);
        if let Some(format) = plan.format {
            self.sdr_format = format;
        }
        if self.backdrop_sdr || self.config.color_space == horizon_gpu::SurfaceColorSpace::Auto {
            changed |= self.switch_space(None);
        }
        self.last_color_request = None;
        // On DX12 DirectComposition (`DxgiFromVisual`), `surface.configure` takes the
        // `ResizeBuffers` fast path and ignores a changed `DXGI_ALPHA_MODE`. Recreating the
        // surface ensures the swapchain is actually rebuilt with the new alpha mode.
        #[cfg(target_os = "windows")]
        if alpha_changed && self.configured && !self.detached && self.surface.is_some()
            && let Some(window) = &self.window
        {
            if let Ok(surface) = self.surface_factory.create(&self.instance, window.clone()) {
                let _ = self.replace_surface(surface);
                self.reconfigure();
                return;
            }
        }
        if changed || !self.configured {
            self.reconfigure();
        }
    }
    /// Whether a frame of this window waits until its display has shown the one before. All windows are drawn on one thread, so
    /// one that waits holds the others up. Those present with Immediate. With Mailbox they still held it up when it was measured
    /// on Windows: a window on 165 Hz got 60 frames a second beside one on 60 Hz, and the other way round hardly any.
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn wait_for_display(&mut self, waits: bool) {
        if self.detached || waits == (self.config.present_mode == horizon_gpu::PresentMode::AutoVsync) {
            return;
        }
        self.config.present_mode = if waits { horizon_gpu::PresentMode::AutoVsync } else { horizon_gpu::PresentMode::AutoNoVsync };
        if self.configured {
            self.reconfigure();
        }
    }
    /// Lets go of the 3D renderer, for another window on the same device that takes it.
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn give_renderer_3d(&mut self) -> Option<Renderer3D> {
        #[cfg(feature = "nanite")]
        {
            let renderer = Renderer3D { device: self.gpu.device.clone(), scene: self.scene3d.take(), making: self.making3d.take() };
            (renderer.scene.is_some() || renderer.making.is_some()).then_some(renderer)
        }
        #[cfg(not(feature = "nanite"))]
        None
    }
    /// Takes the renderer another window had. Nothing changes with one of a device that is gone, or when this window has its own.
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn take_renderer_3d(&mut self, renderer: Renderer3D) {
        #[cfg(feature = "nanite")]
        if renderer.device == self.gpu.device && self.scene3d.is_none() && self.making3d.is_none() {
            (self.scene3d, self.making3d) = (renderer.scene, renderer.making);
        }
        #[cfg(not(feature = "nanite"))]
        drop(renderer);
    }
    /// The renderer of the 3D scene, once a frame had one: for its statistics and for picks.
    #[cfg(feature = "nanite")]
    pub fn render3d(&mut self) -> Option<&mut crate::render3d::Render3D> {
        self.scene3d.as_mut().map(|scene| scene.render_mut())
    }
    /// What the pipeline did for the last frame it drew.
    pub fn stats(&self) -> Pipeline2DStats {
        self.stats
    }
    /// Gives up the surface while the application is suspended. The device, the
    /// pipeline and static resources stay. Transient lighting grids are released.
    pub fn suspend(&mut self) {
        #[cfg(all(feature = "nanite", not(target_arch = "wasm32")))]
        self.generation.reset();
        self.capture_target = None;
        self.pipeline.release_light_cells();
        self.reset_color();
        self.suspended = true;
        self.surface = None;
        self.configured = false;
    }
    /// Takes the surface back after a suspension, on a new window if the platform
    /// made one.
    pub fn resume(&mut self, window: Arc<Window>) -> Result<(), RunError> {
        self.suspended = false;
        if self.detached {
            self.window = Some(window);
            return Ok(());
        }
        self.replace_surface(self.surface_factory.create(&self.instance, window.clone())?)?;
        let size = crate::mobile::surface_size(&window);
        self.window = Some(window);
        self.resize([size.width, size.height]);
        Ok(())
    }
    /// Last surface loss and retry state for this window.
    pub fn surface_recovery(&self) -> &SurfaceRecovery {
        &self.recovery
    }

    pub fn is_suspended(&self) -> bool {
        self.suspended
    }
    /// Why the device was lost, once it has been. Nothing can be drawn after.
    pub fn device_lost(&self) -> Option<String> {
        self.lost.lock().ok()?.clone()
    }
    #[cfg(test)]
    pub(crate) fn validation_errors(&self) -> u32 {
        self.errors.count()
    }
    /// Why the surface gave no picture. wgpu calls every error at this place one of validation, so also a device that the
    /// driver has just taken away. A device that was destroyed says so once its last work is done.
    fn refused(&self) -> RunError {
        let wait = horizon_gpu::PollType::Wait { submission_index: None, timeout: Some(Duration::from_secs(2)) };
        let lost = self.device_lost().or_else(|| {
            crate::graphics::poll(&self.gpu.device, wait);
            self.device_lost()
        });
        lost.map_or(RunError::Validation, RunError::DeviceLost)
    }
    /// Waits for pictures being read back, so a file is on disk before leaving.
    /// Drain native readbacks with a bounded wait. Browser callbacks complete asynchronously.
    pub fn finish_captures(&self) {
        self.readbacks.finish(&self.gpu);
    }
    /// The light that 3D scenes have found so far goes into its files. Not every platform lets a program clean up later.
    fn write_light(&mut self) {
        #[cfg(feature = "nanite")]
        if let Some(scene) = &mut self.scene3d {
            scene.write_light();
        }
    }
    pub(crate) fn is_detached(&self) -> bool {
        self.detached
    }
    fn device_id(&self) -> u64 {
        use std::hash::{Hash, Hasher};
        let mut h = std::collections::hash_map::DefaultHasher::new();
        self.gpu.device.hash(&mut h);
        h.finish()
    }
    pub(crate) fn publish_status(&self, engine: &mut GameEngine) {
        engine.resources.insert(self.recovery.clone());
        #[cfg(feature = "nanite")]
        {
            use crate::graphics_menu::quality::GraphicsSupport3D;
            let card = crate::graphics::Card::of(&self.gpu.adapter);
            if engine.resources.get::<SurfaceStatus>().is_none_or(|prev| prev.device_id != self.device_id())
                || !engine.resources.contains::<GraphicsSupport3D>()
            {
                engine.resources.insert(GraphicsSupport3D::inspect(&self.gpu, Some(&card)));
            }
            engine.resources.insert(card);
        }
        let prev = engine.resources.get::<SurfaceStatus>();
        engine.resources.insert(SurfaceStatus {
            state: if self.detached {
                SurfaceState::Detached
            } else {
                SurfaceState::Attached
            },
            device_id: self.device_id(),
            extent: self.size(),
            offscreen_frames: prev.map_or(0, |p| p.offscreen_frames),
            last_device_loss: prev.and_then(|p| p.last_device_loss.clone()),
            last_request: prev.map_or(0, |p| p.last_request),
            error: None,
        });
    }

    fn command(&mut self, request: SurfaceCommand) -> Result<(), String> {
        let Some(window) = &self.window else {
            return Err("no window in offline rendering".into());
        };
        match request {
            SurfaceCommand::Detach => {
                self.reset_color();
                self.surface = None;
                self.recovery.clear_pending();
                self.detached = true;
            }
            SurfaceCommand::ResizeDetached(size) => {
                if !self.detached {
                    return Err("resize requires a detached surface".into());
                }
                if size.contains(&0)
                    || size
                        .iter()
                        .any(|&v| v > self.gpu.device.limits().max_texture_dimension_2d)
                {
                    return Err("invalid detached extent".into());
                }
                self.resize(size);
            }
            SurfaceCommand::Reattach if self.detached => {
                let surface = self
                    .surface_factory
                    .create(&self.instance, window.clone())
                    .map_err(|e| e.to_string())?;
                let size = crate::mobile::surface_size(window);
                self.replace_surface(surface).map_err(|e| e.to_string())?;
                self.detached = false;
                self.detached_target = None;
                self.resize([size.width, size.height]);
            }
            SurfaceCommand::Reattach => {}
        }
        Ok(())
    }

    fn replace_surface(&mut self, surface: horizon_gpu::Surface<'static>) -> Result<(), RunError> {
        let caps = surface.get_capabilities(&self.gpu.adapter);
        let fresh = surface
            .get_default_config(
                &self.gpu.adapter,
                self.config.width.max(1),
                self.config.height.max(1),
            )
            .ok_or(RunError::UnsupportedDisplay)?;
        if !caps.formats.contains(&self.sdr_format) {
            self.sdr_format = fresh.format;
        }
        if !caps.alpha_modes.contains(&self.config.alpha_mode) {
            self.config.alpha_mode = fresh.alpha_mode;
        }
        // COPY_SRC is negotiated lazily, per surface, by allow_capture.
        self.config.usage = fresh.usage;
        self.reset_color();
        self.surface = Some(surface);
        self.configured = false;
        self.recovery.clear_pending();
        Ok(())
    }

    fn reset_color(&mut self) {
        if let Some(probe) = &mut self.probe {
            probe.invalidate_sample();
        }
        self.switch_space(None);
        self.capture_target = None;
        self.detached_target = None;
        self.color_report = crate::desktop::DisplayColorInfo::SDR;
        self.last_color_probe = None;
    }

    pub(crate) fn display_changed(&mut self) {
        self.last_color_probe = None;
    }

    /// Idle HDR windows still need to observe a monitor or power change. Probe
    /// at most once per second and request paint only on a visible change.
    pub(crate) fn color_deadline(
        &mut self,
        engine: &mut GameEngine,
        pacer: &mut Pacer,
        hidden: bool,
    ) -> Option<Instant> {
        if hidden || self.suspended || self.surface.is_none() || self.size().contains(&0) {
            return None;
        }
        let before = (self.pipeline.display_color, self.config.color_space);
        self.publish_color(engine, pacer);
        if before != (self.pipeline.display_color, self.config.color_space) {
            pacer.request_frame();
        }
        if self.last_color_request != Some(true) {
            return None;
        }
        let probe = self.last_color_probe? + Duration::from_secs(1);
        Some(if pacer.policy.observe_power {
            pacer.power_due.map_or(probe, |d| d.min(probe))
        } else {
            probe
        })
    }

    fn switch_space(&mut self, extended: Option<horizon_gpu::SurfaceColorSpace>) -> bool {
        self.last_color_request = None;
        let space = extended.unwrap_or(horizon_gpu::SurfaceColorSpace::Auto);
        let format = if extended.is_some() {
            horizon_gpu::TextureFormat::Rgba16Float
        } else {
            self.sdr_format
        };
        if self.config.format == format && self.config.color_space == space {
            return false;
        }
        self.config.format = format;
        self.config.color_space = space;
        self.config.view_formats.clear();
        self.pipeline.reset_device(&self.gpu, format);
        self.pipeline.set_surface_space(space);
        self.capture_target = None;
        self.detached_target = None;
        true
    }

    pub(crate) fn publish_color(&mut self, engine: &mut GameEngine, pacer: &Pacer) {
        use crate::presentation::{DisplayColorStatus, HdrPreference};
        let preference = engine.resources.get::<HdrPreference>().copied().unwrap_or_default();
        let status = self.settle_color(preference, pacer.power_of(engine.resources.get::<FramePolicy>()));
        if engine.resources.get::<DisplayColorStatus>() != Some(&status) {
            engine.resources.insert(status);
        }
    }

    /// Gives the surface the colors that a scene prefers, as far as its display and the `power` allow it.
    fn settle_color(
        &mut self,
        preference: crate::presentation::HdrPreference,
        power: FramePolicy,
    ) -> crate::presentation::DisplayColorStatus {
        use crate::presentation::DisplayColorStatus;
        let requested = preference.resolve(self.hdr_override.as_deref());
        let want = requested && !self.backdrop_sdr && self.surface.is_some();
        let now = Instant::now();
        if self.last_color_request != Some(want)
            || (want
                && self
                    .last_color_probe
                    .is_none_or(|last| now.duration_since(last) >= Duration::from_secs(1)))
        {
            let extended = self.surface.as_ref().filter(|_| want).and_then(|surface| {
                let plan = OutputPlan::choose(
                    self.sdr_format,
                    &surface.get_capabilities(&self.gpu.adapter),
                    requested,
                    self.backdrop_sdr,
                    self.gpu
                        .supports_format(horizon_graphics::TargetFormat::Rgba16Float),
                );
                (plan.space != horizon_gpu::SurfaceColorSpace::Auto).then_some(plan.space)
            });
            self.color_report = self
                .surface
                .as_ref()
                .filter(|_| extended.is_some())
                .map(|surface| display_report(&surface.display_hdr_info(&self.gpu.adapter)))
                .unwrap_or_default();
            if self.switch_space(extended) {
                self.resize(self.size());
            }
            self.last_color_request = Some(want);
            self.last_color_probe = Some(now);
        }
        let status = DisplayColorStatus::resolve(
            requested,
            self.color_report,
            self.config.color_space != horizon_gpu::SurfaceColorSpace::Auto,
            power,
        );
        self.pipeline.display_color = Some(status);
        status
    }

    pub(crate) fn present_engine(
        &mut self,
        engine: &mut GameEngine,
        captures: &mut Vec<Sink>,
    ) -> Result<bool, RunError> {
        if engine
            .resources
            .get::<SurfaceStatus>()
            .is_none_or(|s| s.device_id != self.device_id())
        {
            self.publish_status(engine);
        }
        while let Some((id, command)) = engine.scenes.commands.surface_requests.pop_front() {
            let error = self.command(command).err();
            if let Some(window) = &self.window {
                engine.resize(self.size(), window.scale_factor() as f32);
            }
            self.publish_status(engine);
            let status = engine.resources.get_mut::<SurfaceStatus>().unwrap();
            status.error = error;
            status.last_request = id;
        }
        // An editor goes on without its viewport. A game would stay black.
        #[cfg(feature = "nanite")]
        if self.scene3d.is_none() && engine.frame().world3d.as_ref().is_some_and(|world| !world.rests()) {
            self.gpu.can_draw_3d()?;
        }
        self.loads = engine.frame().loads;
        let errors = self.errors.count();
        let result = self.present_capturing(engine.frame(), captures);
        #[cfg(all(feature = "nanite", not(target_arch = "wasm32")))]
        if engine.resources.get::<crate::video::PresentationReport>() != Some(&self.generation.report) {
            engine.resources.insert(self.generation.report);
        }
        // wgpu checks a submission before it gives back, so what this frame got wrong is known now.
        if matches!(result, Ok(true)) && self.refused_frames.count(&self.errors, errors) {
            engine.resources.insert(self.refused_frames.clone());
        }
        engine.clear_scale_sample();
        #[cfg(feature = "nanite")]
        if let Some(scene) = &mut self.scene3d {
            let render = scene.render_mut();
            let hair_editor = engine.frame().world3d.as_ref().is_some_and(|world| world.views.iter().any(|view| view.pick_strands));
            render.time_steps(engine.times_steps() || hair_editor);
            if let Some(stats) = engine.resources.get_mut::<crate::render3d::Stats3D>() {
                stats.clone_from(render.stats());
            }
        }
        // Pages that arrive between two frames show in the next one, also in a program that only draws when
        // something happens.
        #[cfg(feature = "nanite")]
        if self.scene3d.as_ref().is_some_and(|scene| scene.wants_frame()) {
            engine.scenes.commands.request_redraw();
        }
        #[cfg(feature = "nanite")]
        if self.making3d.as_ref().is_some_and(|making| making.is_awaited()) {
            engine.scenes.commands.request_redraw_after(Duration::from_millis(50));
        }
        if engine.resources.get::<SurfaceRecovery>() != Some(&self.recovery) {
            engine.resources.insert(self.recovery.clone());
        }
        publish_submission(engine, self.size(), &result, || {
            (self.stats(), self.pipeline.last_scale_plan().cloned())
        });
        result
    }
    /// Renders the frame's world with the pipeline, then its UI overlay over it.
    /// Returns false when the surface is temporarily unavailable.
    pub fn present(&mut self, frame: &Frame) -> Result<bool, RunError> {
        self.present_capturing(frame, &mut Vec::new())
    }
    /// Present with a one-shot readback of the rendered output (before desktop
    /// composition). Only Ok(true) queues delivery. A readback failure is
    /// delivered through the callback. Native hosts should continue presenting
    /// or call [`Self::finish_captures`] before dropping the presenter.
    pub fn present_with_readback(
        &mut self,
        frame: &Frame,
        done: impl FnOnce(Result<crate::Capture, crate::CaptureError>) + Send + 'static,
    ) -> Result<bool, RunError> {
        self.present_capturing(frame, &mut vec![Sink::Pixels(Box::new(done))])
    }

    /// As [`Presenter::present`], also copying the presented frame to every
    /// capture sink. The sinks are taken once the frame is on its way, and kept
    /// when it could not be drawn.
    pub(crate) fn present_capturing(
        &mut self,
        frame: &Frame,
        captures: &mut Vec<Sink>,
    ) -> Result<bool, RunError> {
        use horizon_gpu::CurrentSurfaceTexture as Status;
        if let Some(reason) = self.device_lost() {
            self.pipeline.release_light_cells();
            return Err(RunError::DeviceLost(reason));
        }
        if self.config.width == 0 || self.config.height == 0 || self.suspended {
            return Ok(false);
        }
        if !self.detached && self.surface.is_none()
            && let Some(window) = &self.window
        {
            if !self.recovery.should_retry() {
                return Ok(false);
            }
            // Only recreate the lost surface. Initial startup, validation and
            // device errors follow their normal paths, including fatal errors.
            let replacement = self
                .surface_factory
                .create(&self.instance, window.clone())
                .and_then(|surface| self.replace_surface(surface));
            match replacement {
                Ok(()) => self.reconfigure(),
                Err(e @ (RunError::Surface(_) | RunError::UnsupportedDisplay)) => {
                    self.recovery.failed(e.to_string());
                    return Ok(false);
                }
                Err(e) => return Err(e),
            }
        }
        #[cfg(feature = "nanite")]
        {
            let ahead = crate::render3d::trial::FRAMES_AHEAD.get() as u32;
            if !self.detached && self.config.desired_maximum_frame_latency != ahead {
                self.config.desired_maximum_frame_latency = ahead;
                self.reconfigure();
            }
        }
        // Browser surfaces often only advertise RENDER_ATTACHMENT. Leave the
        // ordinary frame path alone and acquire before allocating a mirror.
        let mirror = !self.detached && !captures.is_empty() && !self.allow_capture();
        let profiler = self.diagnostics.clone();
        let is_apart = self.is_apart;
        let stage = |stage| profiler.as_ref().filter(|_| !is_apart).map(|d| d.frames.stage(stage));
        // The display gives a frame back when it has shown the last one, so until then the card may still draw. A scene that is
        // recorded meanwhile begins right behind it, and the card has nothing to wait for. The world of the frame is made
        // already, so nobody sees it later. A window that shows nothing has no wait, and would have the card draw without end.
        // Who measures the card would measure the wait with it.
        #[cfg(feature = "nanite")]
        let ahead = std::mem::take(&mut self.showed)
            && !frame.video.is_some_and(|v| v.generation_supported && v.settings.generation_requested())
            && frame.world3d.is_some()
            && self.probe.is_none()
            && frame.presentation.render_scale.policy
                != crate::presentation::RenderScalePolicy2D::Adaptive;
        #[cfg(not(target_arch = "wasm32"))]
        let rendering = frame.video.filter(|v| v.reflex).map(|v| v.submission(&self.gpu.device));
        #[cfg(feature = "nanite")]
        if ahead {
            let _submitting = stage(FrameStage::Submit);
            Self::draw_scene(&self.gpu, &mut self.scene3d, &mut self.making3d, frame, self.frame_time, &self.errors, false);
        }
        // Waiting for the display to give a frame back is the program waiting, not working.
        let acquiring = stage(FrameStage::Present);
        #[cfg(feature = "nanite")]
        let since = Instant::now();
        let acquired = self
            .surface
            .as_ref()
            .filter(|_| !self.unseen)
            .map(|surface| surface.get_current_texture());
        #[cfg(feature = "nanite")]
        {
            self.waited += since.elapsed();
        }
        drop(acquiring);
        self.acquired = Some(Instant::now());
        let (texture, suboptimal) = if let Some(acquired) = acquired {
            let (surface_frame, suboptimal) = match acquired {
                Status::Success(texture) => (texture, false),
                Status::Suboptimal(texture) => (texture, true),
                Status::Timeout | Status::Occluded => return Ok(false),
                // The window changed under the surface. Configure it again and wait for the next frame.
                Status::Outdated => {
                    self.reconfigure();
                    return Ok(false);
                }
                // The surface is gone, such as after a display change. Make another.
                Status::Lost => {
                    let why = crate::graphics::vulkan_refusals(&self.gpu.adapter);
                    if !why.is_empty() {
                        crate::core::log_warning!("Window surface lost. Creating a new one.{why}");
                    }
                    self.surface = None;
                    self.configured = false;
                    self.reset_color();
                    self.recovery.lose(self.detached);
                    return Ok(false);
                }
                Status::Validation => return Err(self.refused()),
            };
            (Some(surface_frame), suboptimal)
        } else {
            let [width, height] = self.size();
            if self.detached_target.as_ref().is_none_or(|t| {
                t.width() != width || t.height() != height || t.format() != self.config.format
            }) {
                self.detached_target =
                    Some(self.gpu.device.create_texture(&horizon_gpu::TextureDescriptor {
                        label: Some("Horizon detached output"),
                        size: horizon_gpu::Extent3d {
                            width,
                            height,
                            depth_or_array_layers: 1,
                        },
                        mip_level_count: 1,
                        sample_count: 1,
                        dimension: horizon_gpu::TextureDimension::D2,
                        format: self.config.format,
                        usage: horizon_gpu::TextureUsages::RENDER_ATTACHMENT
                            | horizon_gpu::TextureUsages::COPY_SRC,
                        view_formats: &[],
                        texture_binding_view_dimension: None,
                    }));
            }
            (None, false)
        };
        let presented = texture
            .as_ref()
            .map(|t| &t.texture)
            .or(self.detached_target.as_ref())
            .unwrap();
        let output = if mirror {
            let extent = self.size();
            if self
                .capture_target
                .as_ref()
                .is_none_or(|t| !t.matches(extent, self.config.format))
            {
                self.capture_target =
                    Some(CaptureTarget::new(&self.gpu, extent, self.config.format));
            }
            &self.capture_target.as_ref().unwrap().texture
        } else {
            presented
        };
        let view = output.create_view(&Default::default());
        let mut input = FrameInput2D::new(&frame.canvas)
            .with_clear(Some(frame.clear_color))
            .with_timing(frame.dt, frame.time);
        if !frame.ui_canvas.is_empty() {
            input = input.with_ui(&frame.ui_canvas);
        }
        #[cfg(feature = "effects")]
        if let Some((lighting, world)) = &frame.lighting {
            input = input.with_lighting(lighting, *world);
        }
        #[cfg(feature = "effects")]
        self.pipeline.warm_lighting(frame.switches_lighting);
        let submitting = stage(FrameStage::Submit);
        self.pipeline.apply_presentation(&frame.presentation);
        let _slow = crate::core::diagnostics::SlowRender::is_on()
            .then(|| crate::core::diagnostics::SlowRender::scope("2D pipeline", "submit"));
        let has_surface = self.surface.is_some() && !self.detached;
        let adaptive = frame.presentation.render_scale.policy
            == crate::presentation::RenderScalePolicy2D::Adaptive;
        let sample_adaptive =
            has_surface && adaptive && frame.presentation.render_scale.gpu_frame_ms.is_none();
        if sample_adaptive
            && self.probe.is_none()
            && self
                .gpu
                .device
                .features()
                .contains(horizon_gpu::Features::TIMESTAMP_QUERY)
        {
            self.probe = Some(gpu_probe::Probe::new(&self.gpu, false));
        } else if !sample_adaptive
            && self
                .probe
                .as_ref()
                .is_some_and(|p| !p.stays())
        {
            self.probe = None;
        }
        let completed_ms = self
            .probe
            .as_mut()
            .and_then(|probe| probe.begin(&self.gpu, profiler.as_deref(), sample_adaptive));
        #[cfg(all(feature = "nanite", not(target_arch = "wasm32")))]
        let generate = self.generation.begin(&self.gpu, frame, self.surface.as_ref(), &self.config,
            has_surface && !self.unseen && captures.is_empty() && self.pipeline.can_separate_hud(input.ui));
        #[cfg(all(feature = "nanite", target_arch = "wasm32"))]
        let generate = false;
        #[cfg(feature = "nanite")]
        if !ahead {
            Self::draw_scene(&self.gpu, &mut self.scene3d, &mut self.making3d, frame, self.frame_time, &self.errors, generate);
        }
        #[cfg(all(feature = "nanite", not(target_arch = "wasm32")))]
        let generate = if generate && !self.scene3d.as_ref().is_some_and(|s| {
            let render = s.render();
            if self.gpu.device.metal_fx_support().interpolation {
                render.interpolation_motion(frame.video.unwrap().id).is_some()
            } else {
                render.generation_ready()
            }
        }) {
            self.generation.skip("Waiting for the first reconstructed frame");
            false
        } else {
            generate
        };
        #[cfg(all(feature = "nanite", not(target_arch = "wasm32")))]
        if let Some(scene) = &mut self.scene3d {
            self.generation.correct_view(&self.gpu, frame, scene, self.window.as_deref(),
                has_surface && !self.unseen && captures.is_empty() && !generate);
        }
        #[cfg(feature = "nanite")]
        if let (Some(_), Some(scene)) = (&frame.world3d, &self.scene3d) {
            input = input.with_layers(scene.layers());
        }
        let size = self.size();
        #[cfg(all(feature = "nanite", not(target_arch = "wasm32")))]
        {
            self.stats = if generate {
                let video = frame.video.unwrap();
                let motion = self.scene3d.as_ref().and_then(|s| s.render().interpolation_motion(video.id));
                self.generation.render(&self.gpu, &mut self.pipeline, &view, size, frame.scale_factor, input,
                    completed_ms, video, motion.map(|m| (m, frame.time)))?
            } else {
                self.pipeline.render_frame(&view, size, frame.scale_factor, input, has_surface, completed_ms)?
            };
        }
        #[cfg(any(not(feature = "nanite"), target_arch = "wasm32"))]
        {
            self.stats = self.pipeline.render_frame(&view, size, frame.scale_factor, input, has_surface, completed_ms)?;
        }
        if mirror {
            self.capture_target
                .as_ref()
                .unwrap()
                .present(&self.gpu, &view, presented);
        }
        if let Some(probe) = &mut self.probe {
            probe.end(&self.gpu);
        }
        drop(_slow);
        drop(submitting);
        #[cfg(not(target_arch = "wasm32"))]
        drop(rendering);
        if let Some(diagnostics) = &profiler {
            let (world, ui) = (&self.stats.world_draws, &self.stats.ui_draws);
            diagnostics.supply_counters(FrameCounters {
                draw_calls: world.draw_calls + ui.draw_calls,
                instances: world.instances + ui.instances,
                triangles: world.triangles + ui.triangles,
                upload_bytes: world.upload_bytes + ui.upload_bytes,
            });
        }
        if !captures.is_empty() {
            self.readbacks.start(
                &self.gpu,
                output,
                std::mem::take(captures),
                self.config.color_space,
            );
        }
        if let Some(texture) = texture {
            if let Some(window) = &self.window {
                window.pre_present_notify();
            }
            let _presenting = stage(FrameStage::Present);
            #[cfg(feature = "nanite")]
            let since = Instant::now();
            #[cfg(not(target_arch = "wasm32"))]
            let latency = frame.video.filter(|v| v.reflex).map(|v| v.present(&self.gpu.device));
            #[cfg(all(feature = "nanite", not(target_arch = "wasm32")))]
            let warp_latency = frame.video.filter(|v| v.reflex && self.generation.report.warp_active == crate::video::WarpMode::Reflex2)
                .map(|v| v.warp_present(&self.gpu.device));
            #[cfg(all(feature = "nanite", not(target_arch = "wasm32")))]
            if let Some(interval) = self.generation.take_interval() {
                // Acquire a second drawable only after relinquishing the first
                // lease. Neither input, scripts nor physics run a second time.
                self.gpu.queue.present_after(texture, interval);
                let surface = self.surface.as_ref().expect("a midpoint requires the main window");
                match surface.get_current_texture() {
                    Status::Success(real) | Status::Suboptimal(real) => {
                        if let Some(window) = &self.window {
                            window.pre_present_notify();
                        }
                        self.generation.present_real(&self.gpu, real, interval);
                    }
                    Status::Timeout | Status::Occluded => self.generation.skip("The window is waiting for a drawable"),
                    Status::Outdated => {
                        self.generation.skip("The game window changed size");
                        self.reconfigure();
                    }
                    Status::Lost => {
                        self.generation.reset();
                        self.surface = None;
                        self.configured = false;
                        self.reset_color();
                        self.recovery.lose(self.detached);
                    }
                    Status::Validation => return Err(self.refused()),
                }
            } else {
                self.gpu.queue.present(texture);
            }
            #[cfg(any(not(feature = "nanite"), target_arch = "wasm32"))]
            self.gpu.queue.present(texture);
            #[cfg(all(feature = "nanite", not(target_arch = "wasm32")))]
            drop(warp_latency);
            #[cfg(not(target_arch = "wasm32"))]
            drop(latency);
            #[cfg(all(feature = "nanite", not(target_arch = "wasm32")))]
            self.generation.presented(&self.gpu);
            #[cfg(feature = "nanite")]
            {
                self.waited += since.elapsed();
                self.showed = true;
            }
        }
        if self.unseen {
            let work = self.gpu.queue.submit([]);
            if let Some(before) = std::mem::replace(&mut self.unseen_work, work) {
                let timeout = Some(Duration::from_secs(1));
                _ = crate::graphics::poll(&self.gpu.device, horizon_gpu::PollType::Wait { submission_index: Some(before), timeout });
            }
        } else {
            (self.unseen_work, self.detached_target) = (None, self.detached_target.take().filter(|_| self.detached));
        }
        if suboptimal {
            self.resize(self.size())
        }
        self.readbacks.poll(&self.gpu);
        Ok(true)
    }
    /// How much time a frame has. The light of a scene that is new is found in what is left of it. `refresh` are the seconds between
    /// two images of a display that holds the program back, and `last` those of the last frame.
    #[cfg(feature = "nanite")]
    fn tell_time(&mut self, refresh: Option<f64>, last: f32) {
        let waited = std::mem::take(&mut self.waited).as_secs_f32();
        // A browser gives a page no times that are exact enough.
        if !cfg!(target_arch = "wasm32") {
            self.frame_time = crate::render3d::FrameTime {
                more_ms: LIGHT_MS,
                refresh_ms: refresh.map_or(0., |seconds| seconds as f32 * 1e3),
                busy_ms: (last - waited).max(0.) * 1e3,
            };
        }
    }
    /// Records and submits the 3D scene. That has to come before the canvas, which shows its picture.
    #[cfg(feature = "nanite")]
    fn draw_scene(
        gpu: &GraphicsDevice,
        renderer: &mut Option<Box<crate::scene3d::SceneRenderer3D>>,
        making: &mut Option<crate::scene3d::Making3D>,
        frame: &Frame,
        time: crate::render3d::FrameTime,
        errors: &ReportedErrors,
        generate: bool,
    ) {
        let Some(world) = &frame.world3d else {
            if let Some(scene) = renderer {
                scene.rest();
            }
            return;
        };
        if renderer.is_none() {
            *renderer = crate::scene3d::SceneRenderer3D::ready(gpu, world, making).map(Box::new);
        }
        let Some(scene) = renderer else { return };
        scene.render_mut().expect_time(time);
        scene.render_mut().set_video_frame(frame.video.map(|v| v.id), generate);
        let before = errors.count();
        let mut encoder = gpu.encoder("Horizon 3D");
        {
            let _slow = crate::core::diagnostics::SlowRender::scope("3D scene", "record");
            scene.draw(&mut encoder, world);
        }
        let _slow = crate::core::diagnostics::SlowRender::scope("3D scene", "submit");
        gpu.submit(encoder);
        // wgpu checks a submission before it gives back.
        if errors.count() != before {
            scene.render_mut().frame_was_refused();
        }
    }
    /// Gives the surface the copy usage a capture needs, when it can have it.
    fn allow_capture(&mut self) -> bool {
        let usage = horizon_gpu::TextureUsages::COPY_SRC;
        if self.config.usage.contains(usage) {
            return true;
        }
        let Some(surface) = &self.surface else {
            return false;
        };
        if !Readbacks::supported(surface, &self.gpu.adapter) {
            return false;
        }
        self.config.usage |= usage;
        self.reconfigure();
        true
    }
}

/// The 3D renderer of a window, between that window and the one that takes it.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) struct Renderer3D {
    #[cfg(feature = "nanite")]
    device: horizon_gpu::Device,
    #[cfg(feature = "nanite")]
    scene: Option<Box<crate::scene3d::SceneRenderer3D>>,
    #[cfg(feature = "nanite")]
    making: Option<crate::scene3d::Making3D>,
}

/// Where `HORIZON_WINDOW` wants the windows, which then don't take the keyboard, for tests on a computer that somebody works
/// at. `background` opens them below the others. `front` keeps them above the others, because a display holds back no window
/// that is covered, and the time between two frames then says nothing.
pub(crate) fn test_level() -> Option<WindowLevel> {
    match std::env::var("HORIZON_WINDOW").ok()?.as_str() {
        "background" | "hidden" => Some(WindowLevel::AlwaysOnBottom),
        "front" => Some(WindowLevel::AlwaysOnTop),
        _ => None,
    }
}

/// Whether the window is made hidden and shown with its first frame.
const SHOWN_LATE: bool = cfg!(any(target_os = "windows", target_os = "macos"));

/// For how long after the window opened its thread is watched.
const START: Duration = Duration::from_secs(15);
/// Longer than this in one go, and somebody notices that the window doesn't answer.
const NOTICED: Duration = Duration::from_millis(50);

/// How long the window's thread was busy in one go while the program started. A window answers nobody meanwhile.
#[derive(Default)]
struct StartWatch {
    opened: Option<Instant>,
    woke: Option<Instant>,
    /// The longest time, and when it began.
    longest: (Duration, Duration),
    noticed: u32,
    done: bool,
}

impl StartWatch {
    fn opened(&mut self, now: Instant) {
        self.opened.get_or_insert(now);
    }
    fn wakes(&mut self, now: Instant) {
        self.woke = Some(now);
    }
    fn waits(&mut self, now: Instant) {
        let (Some(opened), Some(woke)) = (self.opened, self.woke.take()) else {
            return;
        };
        if self.done {
            return;
        }
        let from = woke.max(opened);
        let (busy, at) = (
            now.saturating_duration_since(from),
            from.saturating_duration_since(opened),
        );
        if busy > self.longest.0 {
            self.longest = (busy, at);
        }
        if busy > NOTICED {
            self.noticed += 1;
            if StartupTrace::is_on() {
                crate::core::log_info!(
                    "[Startup] The window didn't respond for {} ms, {} ms after it opened.",
                    busy.as_millis(),
                    at.as_millis()
                );
            }
        }
        if now.saturating_duration_since(opened) > START {
            self.finish();
        }
    }
    fn finish(&mut self) {
        if self.opened.is_none() || std::mem::replace(&mut self.done, true) {
            return;
        }
        crate::core::log_info!(
            "[Startup] Longest time without a response: {} ms, {} ms after the window opened. {} periods exceeded {} ms.",
            self.longest.0.as_millis(),
            self.longest.1.as_millis(),
            self.noticed,
            NOTICED.as_millis()
        );
    }
}

fn attributes(cfg: &WindowConfig) -> Result<WindowAttributes, RunError> {
    let a = Window::default_attributes()
        .with_title(&cfg.title)
        .with_inner_size(LogicalSize::new(cfg.size[0], cfg.size[1]))
        .with_resizable(cfg.resizable)
        .with_decorations(cfg.decorations)
        .with_visible(cfg.visible)
        .with_active(cfg.visible && test_level().is_none())
        .with_window_level(test_level().unwrap_or_default())
        .with_fullscreen(cfg.fullscreen.then_some(Fullscreen::Borderless(None)));
    // On Windows DX12 DirectComposition (`DxgiFromVisual`), `WS_EX_NOREDIRECTIONBITMAP`
    // eliminates the GDI redirection bitmap so Win32 can never erase or flash white during
    // resize or bleed through transparent edges, and skips winit's legacy blur-behind call.
    // Explicitly apply `DWMWCP_ROUND` so frameless (`custom_frame`) windows keep native
    // Windows 11 rounded corners and frame shadow.
    #[cfg(target_os = "windows")]
    let a = {
        use winit::platform::windows::{CornerPreference, WindowAttributesExtWindows};
        let use_dcomp = !matches!(
            std::env::var("WGPU_BACKEND")
                .ok()
                .as_deref()
                .map(str::to_ascii_lowercase)
                .as_deref(),
            Some("vulkan" | "vk" | "gl" | "opengl")
        );
        a.with_transparent(use_dcomp)
            .with_no_redirection_bitmap(use_dcomp)
            .with_undecorated_shadow(!cfg.decorations)
            .with_corner_preference(if cfg.fullscreen {
                CornerPreference::DoNotRound
            } else {
                CornerPreference::Round
            })
    };
    #[cfg(target_os = "linux")]
    let a = known_to_desktop(a);
    #[cfg(target_arch = "wasm32")]
    {
        use wasm_bindgen::JsCast;
        use winit::platform::web::WindowAttributesExtWebSys;
        if let Some(id) = cfg.canvas_id.as_ref() {
            let canvas = web_sys::window()
                .and_then(|w| w.document())
                .and_then(|d| d.get_element_by_id(id))
                .and_then(|e| e.dyn_into::<web_sys::HtmlCanvasElement>().ok())
                .ok_or_else(|| RunError::Canvas(id.clone()))?;
            return Ok(a
                .with_inner_size(LogicalSize::new(
                    canvas.client_width().max(1) as u32,
                    canvas.client_height().max(1) as u32,
                ))
                .with_canvas(Some(canvas)));
        }
        return Ok(a.with_append(true));
    }
    #[cfg(not(target_arch = "wasm32"))]
    Ok(a)
}

/// Gives a window the name of the program as its application id, on Wayland and on X11. A desktop finds the icon in the
/// `.desktop` file of the same name, and keeps the windows of a program together.
#[cfg(target_os = "linux")]
pub(crate) fn known_to_desktop(window: WindowAttributes) -> WindowAttributes {
    use winit::platform::wayland::WindowAttributesExtWayland;

    let program = std::env::current_exe().ok();
    match program.as_deref().and_then(std::path::Path::file_name).and_then(std::ffi::OsStr::to_str) {
        Some(name) => window.with_name(name, name),
        None => window,
    }
}

/// Text on the system clipboard. The browser's is asynchronous, so a paste there
/// arrives later as a [`HostEvent`].
pub(crate) struct Clipboard {
    #[cfg(not(any(target_arch = "wasm32", target_os = "android", target_os = "ios")))]
    system: Option<arboard::Clipboard>,
}
impl Clipboard {
    #[cfg(any(target_os = "android", target_os = "ios"))]
    pub(crate) fn text(&mut self) -> Option<String> {
        None
    }
    pub(crate) fn new() -> Self {
        Self {
            #[cfg(not(any(target_arch = "wasm32", target_os = "android", target_os = "ios")))]
            system: arboard::Clipboard::new().ok(),
        }
    }
    pub(crate) fn set_text(&mut self, text: String) {
        #[cfg(not(any(target_arch = "wasm32", target_os = "android", target_os = "ios")))]
        if let Some(system) = self.system.as_mut() {
            let _ = system.set_text(text);
        }
        #[cfg(target_arch = "wasm32")]
        web::copy(&text);
        #[cfg(any(target_os = "android", target_os = "ios"))]
        let _ = text;
    }
    #[cfg(not(any(target_arch = "wasm32", target_os = "android", target_os = "ios")))]
    pub(crate) fn text(&mut self) -> Option<String> {
        self.system.as_mut()?.get_text().ok()
    }
}

// winit 0.30 calls Android show/hide_soft_input and iOS become/resignFirstResponder
// from set_ime_allowed. Other backends need the IME for hardware composition too.
fn window_ime_allowed(ime: bool, soft: Option<bool>, mobile: bool) -> bool {
    ime && (!mobile || soft.unwrap_or(true))
}

/// Transform logical UI coordinates exactly once, including fractional DPI scales.
fn ime_pixels(
    position: crate::core::Rect,
    bounds: crate::core::Rect,
    scale: f64,
) -> (PhysicalPosition<i32>, PhysicalSize<u32>) {
    let scale = if scale.is_finite() && scale > 0. {
        scale
    } else {
        1.
    };
    let coord = |x: f32| (x as f64 * scale).round() as i32;
    let extent = |x: f32| (x as f64 * scale).ceil().max(1.) as u32;
    (
        PhysicalPosition::new(coord(position.x), coord(position.y)),
        PhysicalSize::new(extent(bounds.width), extent(bounds.height)),
    )
}
fn toggle_maximized(window: &Window) {
    use crate::desktop::bounds;
    bounds::set_maximized(window, !bounds::is_maximized(window));
}
/// Applies pending primary or secondary window commands.
pub(crate) fn apply_window_commands(
    window: &Window,
    c: &mut SceneCommands,
    clipboard: &mut Clipboard,
) -> bool {
    let previous = c.window_status.physical;
    if let Some((id, request)) = c.size_request.take() {
        use crate::{ResizeResult, WindowSize};
        let scale = window.scale_factor();
        let target = match request {
            WindowSize::Logical(size) => size.map(|v| (f64::from(v) * scale).round() as u32),
            WindowSize::Physical(size) => size,
        };
        c.window_status.last_request = id;
        c.expected_size = None;
        if !SceneCommands::CAN_RESIZE {
            c.window_status.result = ResizeResult::Unsupported;
        } else if target.iter().any(|&v| v == 0 || v > i32::MAX as u32) {
            c.window_status.result = ResizeResult::Invalid;
        } else {
            c.expected_size = Some(target);
            c.window_status.result = ResizeResult::Pending;
            let size = winit::dpi::PhysicalSize::new(target[0], target[1]);
            if let Some(actual) = window.request_inner_size(size) {
                c.observe_size([actual.width, actual.height], scale);
            } else if window.inner_size() == size {
                c.observe_size(target, scale);
            }
        }
    }
    if let Some(title) = c.title.take() {
        window.set_title(&title);
    }
    if let Some(full) = c.fullscreen.take() {
        window.set_fullscreen(full.then_some(Fullscreen::Borderless(None)));
    }
    if let Some(minimized) = c.minimized.take() {
        window.set_minimized(minimized);
    }
    if std::mem::take(&mut c.toggle_maximized) {
        toggle_maximized(window);
    }
    if let Some(maximized) = c.maximized.take() {
        crate::desktop::bounds::set_maximized(window, maximized);
    }
    if let Some(movable) = c.movable.take()
        && c.shown_movable.replace(movable) != Some(movable)
    {
        #[cfg(target_os = "macos")]
        crate::desktop::mac_frame::set_movable(window, movable);
    }
    if std::mem::take(&mut c.drag_window) {
        let _ = window.drag_window();
    }
    if let Some(direction) = c.begin_resize.take() {
        let _ = window.drag_resize_window(direction);
    }
    // The border of a frameless window says "resize" over what the scene asked for, and the
    // scene's own cursor is asked again each frame, so it is back when the pointer leaves.
    if let Some(edge) = c.edge_cursor {
        c.cursor = Some(edge);
    }
    if let Some(cursor) = c.cursor.take()
        && c.shown_cursor != Some(cursor)
    {
        window.set_cursor(cursor);
        c.shown_cursor = Some(cursor);
    }
    if let Some(ime) = c.ime.take()
        && let enable = window_ime_allowed(
            ime,
            c.soft_keyboard.take(),
            cfg!(any(target_os = "android", target_os = "ios")),
        )
        && c.shown_ime != Some(enable)
    {
        window.set_ime_allowed(enable);
        c.shown_ime = Some(enable);
        // A window that took the input method away forgot where it was.
        c.shown_ime_area = None;
    }
    if let Some((position, bounds)) = c.ime_cursor_area.take()
        && c.shown_ime_area != Some((position, bounds))
    {
        c.shown_ime_area = Some((position, bounds));
        let scale = window.scale_factor() * f64::from(c.interface_scale());
        let (at, size) = ime_pixels(position, bounds, scale);
        window.set_ime_cursor_area(at, size);
    }
    #[cfg(target_os = "macos")]
    c.settle_pointer(window);
    #[cfg(not(target_os = "macos"))]
    if let Some(grab) = c.grab.take() {
        #[cfg(target_arch = "wasm32")]
        let grabbed = {
            if grab {
                web::lock_pointer(window);
            } else {
                let _ = window.set_cursor_grab(CursorGrabMode::None);
            }
            false
        };
        #[cfg(not(target_arch = "wasm32"))]
        let grabbed = if grab {
            window
                .set_cursor_grab(CursorGrabMode::Locked)
                .or_else(|_| window.set_cursor_grab(CursorGrabMode::Confined))
                .is_ok()
        } else {
            let _ = window.set_cursor_grab(CursorGrabMode::None);
            false
        };
        if cfg!(not(target_arch = "wasm32")) {
            window.set_cursor_visible(!grabbed);
            c.has_pointer = grabbed;
        }
    }
    // A browser gives the mouse later or not at all, and takes it back without asking.
    #[cfg(target_arch = "wasm32")]
    {
        let locked = web_sys::window()
            .and_then(|page| page.document())
            .is_some_and(|document| document.pointer_lock_element().is_some());
        if locked != c.has_pointer {
            window.set_cursor_visible(!locked);
            c.has_pointer = locked;
        }
    }
    if let Some(text) = c.copy.take() {
        clipboard.set_text(text);
    }
    c.is_fullscreen = window.fullscreen().is_some();
    // A synchronous resize need not generate a Resized event.
    previous != c.window_status.physical
}

/// What the event loop should do for a window next.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Wake {
    /// Nothing is due until an event arrives.
    Idle,
    /// Draw now.
    Now,
    /// Draw now and keep the loop spinning.
    Poll,
    /// Draw at this time.
    At(Instant),
}

/// How much a window wants drawn, as C# `FrameDemand`, from least to most.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Demand {
    Idle,
    /// Something changes behind the other windows.
    UnfocusedStreaming,
    /// Something changes that nobody is touching.
    Streaming,
    /// Something moves that a person follows with their eye (`request_smooth`).
    Animating,
    /// Input, or a window being dragged.
    Interactive,
}
impl Demand {
    /// How fast frames come at each demand, in hertz, against a display of `refresh`.
    /// C# `FramePacer.TargetRate`: a rate that is not a whole part of the refresh is
    /// brought down to the nearest that is, so every frame is as long as the others
    /// (30 on a 144 Hz display is every fifth refresh, 28.8 Hz).
    fn target_hz(self, refresh: f64, p: FramePolicy) -> f64 {
        use ThermalLevel::*;
        let limited = p.limit_hz.is_finite() && p.limit_hz > 0.;
        let refresh = if refresh.is_finite() && refresh > 0. {
            refresh
        } else if limited {
            p.limit_hz
        } else {
            FALLBACK_REFRESH_HZ
        };
        let mut ceiling = if limited {
            refresh.min(p.limit_hz)
        } else {
            refresh
        };
        if p.thermal >= Critical {
            ceiling = ceiling.min(30.)
        } else if p.low_power || p.thermal >= Serious {
            ceiling = ceiling.min(60.)
        }
        let desired = match self {
            Self::Idle => return 0.,
            Self::UnfocusedStreaming if p.low_power || p.battery || p.thermal >= Serious => 5.,
            Self::UnfocusedStreaming => 10.,
            Self::Streaming if p.thermal >= Critical => 10.,
            Self::Streaming if p.low_power || p.battery => 15.,
            Self::Streaming if p.thermal >= Serious => 20.,
            Self::Streaming => 30.,
            _ => ceiling,
        };
        refresh / (refresh / ceiling.min(desired)).ceil().max(1.)
    }
}

/// The most frames a second that a window draws while somebody works in another one of the program, on a display of `refresh`:
/// the smallest whole part of it that isn't below 60, so that all frames are equally long. 82.5 on one of 165 Hz.
#[cfg(not(target_arch = "wasm32"))]
fn beside_hz(refresh: Option<f64>) -> f64 {
    let refresh = refresh.filter(|hz| hz.is_finite() && *hz > 0.).unwrap_or(FALLBACK_REFRESH_HZ);
    refresh / (refresh / 60.).floor().max(1.)
}

/// The display's refresh rate the window is on, for a monitor that does not say.
/// C# `FramePacer` takes 120 when neither the display nor the configuration has one.
const FALLBACK_REFRESH_HZ: f64 = 120.;

/// The monitor a window was on when it was last asked. Windows tells a window that its monitor has another rate or
/// resolution in a message that winit keeps to itself, so a running program asks every other second.
#[derive(Default)]
struct SeenDisplay {
    size: Option<[u32; 2]>,
    next: Option<Instant>,
}

impl SeenDisplay {
    const EVERY: Duration = Duration::from_secs(2);

    fn is_due(&mut self, now: Instant) -> bool {
        let due = self.next.is_none_or(|next| now >= next);
        if due {
            self.next = Some(now + Self::EVERY);
        }
        due
    }

    /// Takes the resolution as it is now. True if a window of the size `window` that filled the monitor doesn't fill
    /// it any more. Said once for each change: on some monitors a window that fills them is a little smaller.
    fn outgrown(&mut self, monitor: [u32; 2], window: [u32; 2]) -> bool {
        self.size.replace(monitor).is_some_and(|before| before != monitor) && window != monitor
    }
}

/// The refresh rate of the display a window is on, in hertz. `HORIZON_DISPLAY_HZ`
/// overrides what the monitor reports, as in C#. None where the platform has no answer.
pub(crate) fn display_refresh_hz(window: &Window) -> Option<f64> {
    use crate::desktop::DisplayTimingInfo;
    DisplayTimingInfo::refresh_override().or_else(|| {
        let info = DisplayTimingInfo::from_monitor(&window.current_monitor()?);
        info.is_known().then_some(info.refresh_hz)
    })
}

#[cfg(test)]
fn caption_action(
    engine: &mut GameEngine,
    event: &WindowEvent,
) -> Option<crate::desktop::bounds::CaptionAction> {
    caption_action_in(engine, event, None)
}

fn caption_action_in(
    engine: &mut GameEngine,
    event: &WindowEvent,
    frame: Option<crate::desktop::bounds::FrameMetrics>,
) -> Option<crate::desktop::bounds::CaptionAction> {
    use crate::desktop::bounds::TitleBarDragArea;
    if !matches!(
        event,
        WindowEvent::CursorMoved { .. }
            | WindowEvent::CursorLeft { .. }
            | WindowEvent::MouseInput { .. }
            | WindowEvent::Moved(_)
            | WindowEvent::Resized(_)
            | WindowEvent::Focused(false)
            | WindowEvent::Occluded(true)
            | WindowEvent::ScaleFactorChanged { .. }
    ) {
        return None;
    }
    if frame.is_some() {
        engine
            .resources
            .get_or_default::<TitleBarDragArea>()
            .event_in_frame(event, frame, Instant::now)
    } else {
        engine
            .resources
            .get_mut::<TitleBarDragArea>()?
            .event_in_frame(event, None, Instant::now)
    }
}

/// Counts how often the event loop turns while nobody does anything and nothing is drawn. A program
/// at rest should sleep, and one that doesn't shows nothing but a warm processor.
#[derive(Default)]
struct RestWatch {
    since: Option<Instant>,
    turns: u32,
}
impl RestWatch {
    /// More turns than this in a second without a frame or input are no rest.
    const MOST: u32 = 20;

    /// Something happened that is worth a turn.
    fn busy(&mut self) {
        self.since = None;
    }
    /// The loop turned. Gives the turns of the last second if they were too many.
    fn turn(&mut self, now: Instant) -> Option<u32> {
        let Some(since) = self.since else {
            *self = Self {
                since: Some(now),
                turns: 1,
            };
            return None;
        };
        self.turns += 1;
        if now.saturating_duration_since(since) < Duration::from_secs(1) {
            return None;
        }
        let turns = self.turns;
        self.since = None;
        // A second that only a few turns long apart have filled is one at rest.
        (turns > Self::MOST).then_some(turns)
    }
}

/// What the borders of a frameless window are, `None` where the window has a frame of the
/// system's, which resizes it itself.
fn frame_metrics(window: &Window) -> Option<crate::desktop::bounds::FrameMetrics> {
    if window.is_decorated() {
        return None;
    }
    let size = window.inner_size();
    Some(crate::desktop::bounds::FrameMetrics {
        size: glam::Vec2::new(size.width as f32, size.height as f32),
        scale: window.scale_factor() as f32,
        filled: crate::desktop::bounds::is_maximized(window) || window.fullscreen().is_some(),
        resizable: window.is_resizable(),
    })
}

/// Says where the pointer is before files are held over the window or dropped on it, and before each frame while they
/// are held. While they are dragged no pointer moves on macOS and Windows, and they would land where it was before they
/// were picked up.
#[cfg(any(target_os = "macos", windows))]
pub(crate) fn point_at_files(window: &Window, engine: &mut GameEngine, event: &WindowEvent, time: f64) {
    if engine.asks_for_the_pointer(event)
        && let Some(position) = crate::desktop::bounds::pointer(window)
    {
        let moved = WindowEvent::CursorMoved { device_id: winit::event::DeviceId::dummy(), position };
        engine.route_window_input(&moved, window.scale_factor() as f32, time);
    }
}

/// Handle native caption and border presses synchronously so the compositor can use the
/// button serial. Normal engine event delivery is independent of this opt-in. The pointer over a
/// border of a frameless window is the resize one, whatever the scene asked for.
pub(crate) fn route_caption(window: &Window, engine: &mut GameEngine, event: &WindowEvent) {
    use crate::desktop::bounds::{CaptionAction, TitleBarDragArea};
    let frame = frame_metrics(window);
    let action = caption_action_in(engine, event, frame);
    if matches!(
        event,
        WindowEvent::CursorMoved { .. }
            | WindowEvent::CursorLeft { .. }
            | WindowEvent::Resized(_)
            | WindowEvent::Focused(false)
            | WindowEvent::ScaleFactorChanged { .. }
    ) {
        let cursor = frame.and_then(|frame| {
            engine
                .resources
                .get::<TitleBarDragArea>()?
                .edges_under_pointer(frame)
                .cursor()
        });
        if engine.scenes.commands.edge_cursor != cursor {
            engine.scenes.commands.edge_cursor = cursor;
            if let Some(edge) = cursor {
                window.set_cursor(edge);
                engine.scenes.commands.shown_cursor = Some(edge);
            }
        }
    }
    let Some(action) = action else {
        return;
    };
    if window.is_decorated() || window.fullscreen().is_some() {
        return;
    }
    match action {
        CaptionAction::Drag => {
            let _ = window.drag_window();
        }
        CaptionAction::ToggleMaximize if window.is_resizable() => {
            toggle_maximized(window);
        }
        CaptionAction::ToggleMaximize => {}
        CaptionAction::Resize(edges) => {
            if let Some(direction) = edges.direction() {
                let _ = window.drag_resize_window(direction);
            }
        }
    }
}

// Sample only on an active loop. Never wake an idle app for a power query.
fn read_power() -> (bool, bool) {
    #[cfg(windows)]
    {
        use windows::System::Power::{BatteryStatus, EnergySaverStatus, PowerManager};
        return (
            PowerManager::BatteryStatus().is_ok_and(|s| s == BatteryStatus::Discharging),
            PowerManager::EnergySaverStatus().is_ok_and(|s| s == EnergySaverStatus::On),
        );
    }
    #[cfg(target_os = "linux")]
    {
        let battery = std::fs::read_dir("/sys/class/power_supply")
            .into_iter()
            .flatten()
            .flatten()
            .any(|d| {
                std::fs::read_to_string(d.path().join("status"))
                    .is_ok_and(|s| s.trim() == "Discharging")
            });
        return (battery, false);
    }
    #[cfg(not(any(windows, target_os = "linux")))]
    (false, false)
}

/// Decides when a window draws next, from the scene's requests. An application
/// sleeps until input or a requested frame, a game draws every refresh. The
/// times follow C# `WindowManager.Pacing`/`Application`: input and motion draw at
/// the display's refresh rate for a lease, a change nobody is touching draws at 30 Hz
/// (10 Hz behind other windows), and nothing draws when nothing is wanted.
pub(crate) struct Pacer {
    mode: RunMode,
    deadline: Option<Instant>,
    frames: u32,
    last_input: Option<Instant>,
    motion_active: bool,
    ui_smooth_at: Option<Instant>,
    smooth_until: Option<Instant>,
    uncapped_until: Option<Instant>,
    /// When the next paced frame may start.
    paced_next: Option<Instant>,
    refresh_hz: Option<f64>,
    demand: Demand,
    demand_at: Option<Instant>,
    policy: FramePolicy,
    streaming: bool,
    stream_until: Option<Instant>,
    retry_at: Option<Instant>,
    last_rate: f64,
    power: (bool, bool),
    power_due: Option<Instant>,
    /// Set while nothing asks for frames, until the next frame takes it.
    slept: bool,
    /// When the last frame of a game began that waits for the display, and how many in a row came too fast for one.
    began: Option<Instant>,
    quick: u32,
    /// How many in a row were none of those.
    held: u32,
    /// Until when a game keeps to the refresh rate itself.
    alone_until: Option<Instant>,
    /// Somebody works in another window of the program. A game doesn't care, and a page has no second window.
    #[cfg_attr(target_arch = "wasm32", allow(dead_code))]
    beside: bool,
}
impl Pacer {
    /// So many frames in a row that take less than half a refresh are no display catching up after a slow one.
    const QUICK: u32 = 30;
    /// The same for a game that was alone a moment ago, and how many slower ones in a row say that the display holds it back
    /// again. A display takes two frames at once before it does.
    const STILL_QUICK: u32 = 4;
    const HELD: u32 = 4;
    /// How long a game goes by its own clock before it looks whether the display holds it back again.
    const ALONE: Duration = Duration::from_secs(1);
    /// How long after the last input a window counts as busy (C# `IDLE_AFTER`).
    /// Half a second bridges the pauses between wheel notches, keystrokes and clicks.
    const INPUT_LEASE: Duration = Duration::from_millis(500);
    /// How long `request_smooth` holds the full rate before it must be renewed
    /// (C# `FRAMES_AFTER`).
    const SMOOTH_LEASE: Duration = Duration::from_millis(50);
    /// How long a lower demand waits before it takes over from a higher one, so a gap
    /// in activity doesn't drop the rate (C# `FramePacer.LoweringDelay`).
    const LOWERING_DELAY: Duration = Duration::from_millis(150);

    pub(crate) fn new(mode: RunMode) -> Self {
        Self {
            mode,
            deadline: None,
            frames: 0,
            slept: false,
            last_input: None,
            motion_active: false,
            ui_smooth_at: None,
            smooth_until: None,
            uncapped_until: None,
            paced_next: None,
            refresh_hz: None,
            demand: Demand::Idle,
            demand_at: None,
            policy: FramePolicy::default(),
            streaming: false,
            stream_until: None,
            retry_at: None,
            last_rate: 0.,
            power: (false, false),
            power_due: None,
            began: None,
            quick: 0,
            held: 0,
            alone_until: None,
            beside: false,
        }
    }
    /// Before a frame of a game that waits for the display, or with `waits` false of one that doesn't. No display holds back a
    /// window that lies behind others. The game would then draw as fast as it can for nobody, with a whole core and all the
    /// memory its frames can take.
    fn note_start(&mut self, now: Instant, waits: bool) {
        let half = self.refresh_period() / 2;
        let last = std::mem::replace(&mut self.began, waits.then_some(now));
        let quick = waits && last.is_some_and(|last| now.saturating_duration_since(last) < half);
        (self.quick, self.held) = if quick { (self.quick + 1, 0) } else { (0, self.held + 1) };
        // It looks only for a few frames whether it is still alone, or it would draw a burst of them every second.
        let enough = if self.alone_until.is_some() { Self::STILL_QUICK } else { Self::QUICK };
        if self.quick >= enough {
            (self.quick, self.alone_until) = (0, Some(now + Self::ALONE));
        }
        // While it goes by its own clock no frame is quick, and that says nothing.
        if self.alone_until.is_some_and(|until| until > now) {
            self.held = 0;
        }
        if !waits || self.held >= Self::HELD {
            self.alone_until = None;
        }
    }
    /// When a game that draws all the time draws next.
    fn next_refresh(&self, now: Instant) -> Wake {
        let alone = self.alone_until.is_some_and(|until| until > now);
        let next = self.began.filter(|_| alone).map(|last| last + self.refresh_period());
        next.filter(|at| *at > now).map_or(Wake::Now, Wake::At)
    }
    /// Seconds between two pictures of a display that holds the game back, or `None` if nothing does or nobody knows its rate.
    #[cfg(feature = "nanite")]
    fn held_every(&self, now: Instant) -> Option<f64> {
        let alone = self.alone_until.is_some_and(|until| until > now);
        self.refresh_hz.filter(|_| !alone).map(|hz| 1. / hz)
    }
    pub(crate) fn mode(&self) -> RunMode {
        self.mode
    }
    /// The policy with what the scene says of the battery.
    fn power_of(&self, scene: Option<&FramePolicy>) -> FramePolicy {
        let mut power = self.policy;
        if let Some(scene) = scene {
            power.battery |= scene.battery;
            power.low_power |= scene.low_power;
        }
        power
    }
    /// Tells the pacer the refresh rate of the display the window is on, in hertz.
    pub(crate) fn set_refresh_hz(&mut self, hz: Option<f64>) {
        self.refresh_hz = hz.filter(|hz| hz.is_finite() && *hz > 0.);
    }
    fn refresh(&self) -> f64 {
        self.refresh_hz.unwrap_or(FALLBACK_REFRESH_HZ)
    }
    /// One refresh of the display, which is how long a frame that didn't happen waits.
    fn refresh_period(&self) -> Duration {
        Duration::from_secs_f64(1. / self.refresh().clamp(0.001, 10000.))
    }
    pub(crate) fn note_input(&mut self, now: Instant) {
        self.last_input = Some(now);
    }
    /// A wake time for a frame that didn't happen. Cleared when the next frame starts.
    pub(crate) fn retry(&mut self, now: Instant) {
        self.retry_at = Some(now + self.refresh_period());
    }
    /// Draw one more frame, without a time.
    pub(crate) fn request_frame(&mut self) {
        self.frames = self.frames.max(1);
    }
    /// Whether the loop had nothing to draw for since the last call, so that the next frame's
    /// step is mostly time spent asleep.
    fn take_slept(&mut self) -> bool {
        std::mem::take(&mut self.slept)
    }
    /// How long the frame at `last` asked to wait, in seconds, once that time is over.
    fn waited(&self, last: Instant, now: Instant) -> Option<f32> {
        let due = self.deadline.filter(|at| *at <= now)?;
        Some(due.saturating_duration_since(last).as_secs_f32())
    }
    pub(crate) fn begin_frame(&mut self) {
        self.deadline = None;
        self.retry_at = None;
    }
    /// Reads what the frame's scenes asked for.
    pub(crate) fn end_frame(&mut self, now: Instant, c: &mut SceneCommands) {
        self.frames = self.frames.saturating_sub(1);
        let ui_smooth = std::mem::take(&mut c.ui_smooth);
        if !ui_smooth
            && self
                .ui_smooth_at
                .is_some_and(|frame| self.last_input.is_some_and(|input| input <= frame))
        {
            // Input already serviced by the animation does not keep the window
            // drawing once the animation stops asking for frames.
            self.last_input = None;
        }
        self.ui_smooth_at = ui_smooth.then_some(now);
        if let Some(active) = c.streaming.take()
            && active != self.streaming
        {
            self.streaming = active;
            self.stream_until = (!active).then_some(now + Self::LOWERING_DELAY);
        }
        if let Some(delay) = c.next_frame.take() {
            if delay.is_zero() {
                // Another frame as soon as the demand allows, not as fast as can be drawn.
                self.frames = self.frames.max(1);
            } else {
                self.request_at(now + delay);
            }
        }
        if let Some(pacing) = c.pacing.take() {
            let until = now + Self::SMOOTH_LEASE;
            let extend = |lease: &mut Option<Instant>| {
                *lease = Some(lease.map_or(until, |old| old.max(until)))
            };
            match pacing {
                FramePacing::OnDemand => {
                    self.smooth_until = None;
                    self.uncapped_until = None;
                }
                FramePacing::Smooth => extend(&mut self.smooth_until),
                FramePacing::Uncapped => {
                    extend(&mut self.smooth_until);
                    extend(&mut self.uncapped_until);
                }
            }
        }
        self.frames = self.frames.max(std::mem::take(&mut c.frames_requested));
    }
    /// Reads what a look asked for. No frame was drawn, so what was asked for before still stands.
    fn end_look(&mut self, now: Instant, c: &mut SceneCommands) {
        let frames = self.frames;
        self.end_frame(now, c);
        self.frames = self.frames.max(frames);
    }
    fn request_at(&mut self, at: Instant) {
        self.deadline = Some(self.deadline.map_or(at, |old| old.min(at)));
    }
    /// Takes the demand a window has, but lets a drop wait out the lowering delay.
    fn settle(&mut self, now: Instant, requested: Demand) -> Demand {
        if requested >= self.demand
            || self
                .demand_at
                .is_none_or(|at| now.saturating_duration_since(at) >= Self::LOWERING_DELAY)
        {
            self.demand = requested;
            self.demand_at = Some(now);
        }
        self.demand
    }
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn set_beside(&mut self, beside: bool) {
        self.beside = beside;
    }
    pub(crate) fn sync_policy(&mut self, engine: &GameEngine) {
        self.motion_active =
            self.mode == RunMode::Application && horizon_ui::motion::has_active_motion();
        self.policy = engine
            .resources
            .get::<FramePolicy>()
            .copied()
            .unwrap_or_default();
        self.policy = crate::desktop::apply_thermal_override(self.policy);
        if self.policy.observe_power {
            let now = Instant::now();
            if self.power_due.is_none_or(|at| at <= now) {
                self.power = read_power();
                self.power_due = Some(now + Duration::from_secs(5));
            }
            self.policy.battery |= self.power.0;
            self.policy.low_power |= self.power.1;
        } else {
            self.power_due = None;
        }
        if engine.pumps_pending() {
            self.request_frame();
        }
    }
    pub(crate) fn schedule(&mut self, now: Instant, focused: bool, hidden: bool) -> Wake {
        if hidden {
            self.demand = Demand::Idle;
            self.paced_next = None;
            return Wake::Idle;
        }
        if let Some(at) = self.retry_at {
            return if at > now { Wake::At(at) } else { Wake::Now };
        }
        let constrained = (self.policy.limit_hz.is_finite() && self.policy.limit_hz > 0.)
            || self.policy.low_power
            || self.policy.thermal >= ThermalLevel::Serious;
        if self.mode == RunMode::Game && !constrained {
            return self.next_refresh(now);
        }
        let live = |lease: Option<Instant>| lease.is_some_and(|until| until > now);
        if live(self.uncapped_until) && !constrained {
            self.settle(now, Demand::Interactive);
            return Wake::Poll;
        }
        let timed = self.deadline.is_some_and(|at| at <= now);
        let span = if self.policy.low_power {
            Duration::from_millis(250)
        } else {
            Self::INPUT_LEASE
        };
        let requested = if self
            .last_input
            .is_some_and(|at| now.saturating_duration_since(at) < span)
        {
            Demand::Interactive
        } else if self.mode == RunMode::Game
            || self.motion_active
            || self.ui_smooth_at.is_some()
            || live(self.smooth_until)
            || (constrained && (timed || live(self.uncapped_until)))
        {
            Demand::Animating
        } else if self.frames > 0 || self.streaming || live(self.stream_until) {
            if focused {
                Demand::Streaming
            } else {
                Demand::UnfocusedStreaming
            }
        } else {
            Demand::Idle
        };
        self.slept |= requested == Demand::Idle;
        let demand = self.settle(now, requested);
        // A lease keeps drawing while it lasts, a request draws the frames it asked for.
        if requested != Demand::Idle {
            let mut rate = demand.target_hz(self.refresh_hz.unwrap_or_default(), self.policy);
            #[cfg(not(target_arch = "wasm32"))]
            if self.beside {
                rate = rate.min(beside_hz(self.refresh_hz));
            }
            let rate = rate.clamp(0.001, 10000.);
            let period = Duration::from_secs_f64(1. / rate);
            if rate != self.last_rate {
                // Keep the last admitted boundary when a policy changes mid-period.
                self.paced_next = self.paced_next.and_then(|next| {
                    if self.last_rate <= 0. {
                        return None;
                    }
                    next.checked_sub(Duration::from_secs_f64(1. / self.last_rate))?
                        .checked_add(period)
                });
                self.last_rate = rate;
            }
            if let Some(at) = self.paced_next.filter(|&at| at > now) {
                return if timed && !constrained {
                    Wake::Now
                } else {
                    Wake::At(self.deadline.filter(|&d| d > now).map_or(at, |d| d.min(at)))
                };
            }
            // Keep to the grid of frames while the loop is on time, start a new one when it was late.
            self.paced_next = Some(match self.paced_next {
                Some(last) if now.saturating_duration_since(last) < period => last + period,
                _ => now + period,
            });
            return Wake::Now;
        }
        if !constrained {
            self.paced_next = None;
        }
        match self.deadline {
            _ if timed => Wake::Now,
            Some(at) => Wake::At(at),
            None => Wake::Idle,
        }
    }
}

/// A frame the host opened on the engine's diagnostics, closed when it is dropped, on
/// whichever way `draw` leaves.
pub(crate) struct OpenFrame(pub(crate) Arc<EngineDiagnostics>);
impl Drop for OpenFrame {
    fn drop(&mut self) {
        let _ = self.0.frames.end_frame();
    }
}

/// A key or button going down, or a pointer going down or up: what lets a browser play sound.
fn is_gesture(event: &WindowEvent) -> bool {
    use winit::event::{ElementState, TouchPhase};
    match event {
        WindowEvent::KeyboardInput { event, .. } => {
            event.state == ElementState::Pressed && !event.repeat
        }
        WindowEvent::MouseInput { .. } => true,
        WindowEvent::Touch(touch) => matches!(touch.phase, TouchPhase::Started | TouchPhase::Ended),
        _ => false,
    }
}

enum HostEvent {
    /// Draw the primary window.
    Redraw,
    /// Run the loop's idle work, without drawing the primary window.
    Nudge,
    #[cfg(not(target_arch = "wasm32"))]
    WorkReady,
    /// What the rendering thread with this number says.
    #[cfg(not(target_arch = "wasm32"))]
    Rendered(u64, ahead::Told),
    /// The system wants something of the program and not of a window.
    #[cfg(target_os = "macos")]
    Asked(horizon_macos::Asked),
    #[cfg(target_arch = "wasm32")]
    Ready(u64, Box<Result<Presenter, RunError>>),
    #[cfg(target_arch = "wasm32")]
    Visibility(u64, bool),
    #[cfg(target_arch = "wasm32")]
    Paste(u64, String),
    #[cfg(target_arch = "wasm32")]
    WebIme(u64, crate::input::InputEvent),
    #[cfg(target_arch = "wasm32")]
    FileHover(u64, bool),
    #[cfg(target_arch = "wasm32")]
    FileData(u64, String, Vec<u8>),
}

#[cfg(target_arch = "wasm32")]
impl HostEvent {
    fn accepts_canvas(&self, current: u64, suspended: bool) -> bool {
        match self {
            Self::Visibility(epoch, _)
            | Self::Paste(epoch, _)
            | Self::WebIme(epoch, _)
            | Self::FileHover(epoch, _)
            | Self::FileData(epoch, _, _) => !suspended && *epoch == current,
            // Device completion is separately guarded by the GPU generation.
            Self::Ready(..) | Self::Redraw | Self::Nudge => true,
        }
    }
}

/// Asks again for a graphics device after the last one was lost. While a driver restarts, or a computer wakes up, there
/// may be no card for some seconds, and a program that ended then would take everything unsaved with it.
#[derive(Default)]
struct NextDevice {
    tries: u32,
    at: Option<Instant>,
    /// The card of the lost device and the way to it.
    before: Option<Card>,
    trial: LostDeviceTrial,
}

/// A graphics card by its numbers, and the way to it.
type Card = (horizon_gpu::Backend, u32, u32);

fn card_of(gpu: &GraphicsDevice) -> Card {
    let info = gpu.adapter.get_info();
    (info.backend, info.vendor, info.device)
}

/// `HORIZON_LOSE_DEVICE=8x3` destroys the graphics device after eight seconds and lets the first three tries to get
/// another fail, as while a driver restarts. For trying out any program, a game or Hex.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct LostDeviceTrial {
    after: Option<f64>,
    failing: u32,
}

impl LostDeviceTrial {
    fn parse(text: &str) -> Option<Self> {
        let (after, failing) = text.split_once('x').unwrap_or((text, "0"));
        let after = after.parse().ok().filter(|after: &f64| *after >= 0.0)?;
        Some(Self { after: Some(after), failing: failing.parse().ok()? })
    }

    /// Whether the device has to go now. That happens once.
    fn is_due(&mut self, seconds: f64) -> bool {
        self.after.take_if(|after| *after <= seconds).is_some()
    }
}

impl NextDevice {
    fn from_env() -> Self {
        let trial = std::env::var("HORIZON_LOSE_DEVICE").ok().and_then(|text| LostDeviceTrial::parse(&text));
        Self { trial: trial.unwrap_or_default(), ..Self::default() }
    }

    /// Whether a device on this card will do. While the driver of the old one restarts there may be only another card or
    /// none but the processor, and whoever took that would stay on it. After 16 seconds the old one is gone for good.
    fn accepts(&self, card: Card) -> bool {
        self.tries >= 10 || self.before.is_none_or(|before| before == card)
    }

    /// There is a device again. Returns how many tries came to nothing.
    fn found(&mut self) -> u32 {
        (self.at, self.before) = (None, None);
        std::mem::take(&mut self.tries)
    }

    /// The first tries come soon, later ones every two seconds, for as long as the window is open.
    fn failed(&mut self, now: Instant) {
        let wait = Duration::from_millis(250) * 2u32.pow(self.tries.min(3));
        self.tries = self.tries.saturating_add(1);
        self.at = Some(now + wait);
    }

    /// Whether it is time for the next try, which then counts as made.
    fn is_due(&mut self, now: Instant) -> bool {
        self.at.take_if(|at| *at <= now).is_some()
    }
}

/// Native host resource for requesting a controlled graphics restart. A clone
/// refers only to the device that was current when the resource was obtained.
/// No driver reset or device destruction is requested.
#[cfg(not(target_arch = "wasm32"))]
#[derive(Clone)]
pub struct DeviceRecovery {
    signal: std::sync::Weak<Mutex<Option<String>>>,
    wake: WakeHandle,
}

#[cfg(not(target_arch = "wasm32"))]
impl DeviceRecovery {
    /// Follow the host's device loss path on its next presentation. Returns
    /// false if that generation has already been retired or reported lost.
    pub fn request_replacement(&self) -> bool {
        let Some(signal) = self.signal.upgrade() else {
            return false;
        };
        let Ok(mut slot) = signal.lock() else {
            return false;
        };
        if slot.is_some() {
            return false;
        }
        *slot = Some("controlled device replacement".into());
        drop(slot);
        self.wake.wake();
        true
    }
}

/// How other threads reach a [`Host`].
#[cfg(any(windows, target_os = "linux"))]
#[derive(Clone)]
enum HostProxy {
    /// It runs in the event loop of its window.
    Window(EventLoopProxy<HostEvent>),
    /// It runs on a thread of its own.
    Game(std::sync::mpsc::Sender<apart::Arrived>),
}
#[cfg(any(windows, target_os = "linux"))]
impl HostProxy {
    fn send_event(&self, event: HostEvent) -> Result<(), ()> {
        match self {
            Self::Window(proxy) => proxy.send_event(event).map_err(drop),
            Self::Game(tell) => tell.send(apart::Arrived::Host(event)).map_err(drop),
        }
    }
}
#[cfg(not(any(windows, target_os = "linux")))]
type HostProxy = EventLoopProxy<HostEvent>;

fn host_proxy(events: &Events) -> HostProxy {
    let proxy = events.0.create_proxy();
    #[cfg(any(windows, target_os = "linux"))]
    let proxy = HostProxy::Window(proxy);
    proxy
}

/// The event loop of a program, for code that runs in it or on a thread of its own, see [`on_game_thread`](crate::on_game_thread).
#[derive(Clone, Copy)]
pub struct WindowLoop<'a>(Reached<'a>);

#[derive(Clone, Copy)]
enum Reached<'a> {
    Here(&'a ActiveEventLoop),
    #[cfg(any(windows, target_os = "linux"))]
    Apart(&'a apart::Line),
}

impl<'a> WindowLoop<'a> {
    #[must_use]
    pub fn here(events: &'a ActiveEventLoop) -> Self {
        Self(Reached::Here(events))
    }

    /// Ends the loop, and with it the program's windows.
    pub fn exit(&self) {
        match self.0 {
            Reached::Here(events) => events.exit(),
            #[cfg(any(windows, target_os = "linux"))]
            Reached::Apart(line) => line.exit(),
        }
    }

    pub fn set_control_flow(&self, flow: ControlFlow) {
        match self.0 {
            Reached::Here(events) => events.set_control_flow(flow),
            #[cfg(any(windows, target_os = "linux"))]
            Reached::Apart(line) => line.set_control_flow(flow),
        }
    }

    pub fn create_window(&self, attributes: WindowAttributes) -> Result<Window, winit::error::OsError> {
        match self.0 {
            Reached::Here(events) => events.create_window(attributes),
            #[cfg(any(windows, target_os = "linux"))]
            Reached::Apart(line) => line.ask(move |events| events.create_window(attributes)),
        }
    }

    pub(crate) fn surface_factory(&self) -> SurfaceFactory {
        match self.0 {
            Reached::Here(_) => SurfaceFactory::default(),
            #[cfg(any(windows, target_os = "linux"))]
            Reached::Apart(line) => SurfaceFactory { owner: Some(line.surface_owner()) },
        }
    }

    /// The monitors there are, and the primary one.
    #[must_use]
    pub fn monitors(&self) -> (Vec<MonitorHandle>, Option<MonitorHandle>) {
        fn of(events: &ActiveEventLoop) -> (Vec<MonitorHandle>, Option<MonitorHandle>) {
            (events.available_monitors().collect(), events.primary_monitor())
        }
        match self.0 {
            Reached::Here(events) => of(events),
            #[cfg(any(windows, target_os = "linux"))]
            Reached::Apart(line) => line.ask(of),
        }
    }
}

/// An application can be asleep while an asset loads. Clone this resource to
/// wake the event loop once the result is ready.
#[derive(Clone)]
pub struct WakeHandle(HostProxy);
impl WakeHandle {
    pub fn wake(&self) {
        let _ = self.0.send_event(HostEvent::Redraw);
    }
    /// Wakes the loop to run queued work such as secondary window commands.
    pub(crate) fn nudge(&self) {
        let _ = self.0.send_event(HostEvent::Nudge);
    }
}

/// Polls physical gamepads for the primary window. An application sleeps between
/// events, so it also watches for a change while one is connected.
#[cfg(feature = "gamepad")]
struct GamepadHost {
    poller: Option<crate::input::backend::PlatformGamepadPoller>,
    next: Option<Instant>,
    polled: Option<Instant>,
    pending: bool,
    seen: Vec<(u64, crate::input::GamepadSnapshot)>,
    scratch: Vec<(u64, crate::input::GamepadSnapshot)>,
}
#[cfg(feature = "gamepad")]
impl GamepadHost {
    const WATCH_CONNECTED: Duration = Duration::from_millis(16);
    const WATCH_ABSENT: Duration = Duration::from_millis(500);

    fn new() -> Self {
        Self {
            // A missing native driver or denied browser API leaves the rest of input live.
            poller: crate::input::backend::PlatformGamepadPoller::try_new().ok(),
            next: None,
            polled: None,
            pending: false,
            seen: Vec::new(),
            scratch: Vec::new(),
        }
    }
    fn poll(&mut self, input: &mut crate::input::InputState, now: Instant) {
        if let Some(poller) = self.poller.as_mut() {
            let dt = self
                .polled
                .replace(now)
                .map_or(0., |t| now.saturating_duration_since(t).as_secs_f32());
            crate::input::backend::GamepadPoller::poll(poller, input, dt);
        }
    }
    /// Polls when due, returning whether a pad changed and when to look again.
    fn watch(
        &mut self,
        now: Instant,
        input: &mut crate::input::InputState,
    ) -> (bool, Option<Instant>) {
        if self.pending || self.poller.is_none() {
            return (false, None);
        }
        if self.next.is_some_and(|at| at > now) {
            return (false, self.next);
        }
        let before = input.events().len();
        self.poll(input, now);
        self.scratch.clear();
        self.scratch
            .extend(input.gamepads.connected().map(|pad| (pad.id, pad.state)));
        // A disconnect/reconnect or short button tap can end at the initial snapshot.
        let changed = input.events().len() != before || self.scratch != self.seen;
        self.pending = changed;
        std::mem::swap(&mut self.seen, &mut self.scratch);
        let every = if self.seen.is_empty() {
            Self::WATCH_ABSENT
        } else {
            Self::WATCH_CONNECTED
        };
        self.next = Some(now + every);
        (changed, self.next)
    }
}

/// Seconds on the clock that stamps every input event. It runs through idle sleeps, lost
/// devices and suspensions and never goes back, so two events are always as far apart as they
/// were in real time. The engine's `runtime` is the sum of frame steps and drops idle time.
pub(crate) fn event_clock() -> f64 {
    static START: std::sync::OnceLock<Instant> = std::sync::OnceLock::new();
    // Never zero, so the first press is not "just after" a widget's initial time of zero.
    1.0 + START.get_or_init(Instant::now).elapsed().as_secs_f64()
}

/// The step a frame advances by, `raw` seconds after the last one. The first frame after a real
/// idle sleep counts as one 60 Hz frame, so fades and entrances don't skip their start. While
/// frames keep being asked for (an unfocused window gets ten a second) the step is real time.
///
/// `waited` is how long the last frame asked to wait, if that time is over. This frame is the one that was asked for, so all of
/// the time has passed for it. Otherwise a caret that blinks after half a second would count a sixtieth of it, ask for the rest,
/// and wake the window thirty times instead of once.
fn frame_elapsed(mode: RunMode, slept: bool, waited: Option<f32>, raw: f32) -> f32 {
    if mode == RunMode::Game {
        raw
    } else if let Some(waited) = waited {
        // The computer may have slept in between.
        raw.min(waited + 0.25)
    } else if slept && raw > 0.1 {
        1.0 / 60.0
    } else {
        raw.min(0.25)
    }
}

/// The looks of a window at rest, see [`GameEngine::look`].
struct Looks {
    every: Option<Duration>,
    /// When the last one was, and how long the next one waits after a frame or a look.
    last: Option<Instant>,
    waits: Duration,
}
impl Looks {
    /// A look may take a thousandth of the time until the next one, which is 0.1 % of one core.
    const SHARE: u32 = 1000;
    const LONGEST: Duration = Duration::from_secs(5);

    /// `HORIZON_LOOKS=0` switches them off, for finding what wakes nobody.
    fn new(config: &crate::EngineConfig) -> Self {
        let off = std::env::var("HORIZON_LOOKS").is_ok_and(|value| value.trim() == "0");
        let every = config.look_every.filter(|_| !off && config.mode == RunMode::Application);
        Self { every, last: None, waits: every.unwrap_or_default() }
    }
    /// When the window looks next if it draws nothing before, after a frame at `drawn`.
    fn next(&self, drawn: Option<Instant>) -> Option<Instant> {
        self.every?;
        // Before the first frame there is nothing to look at.
        Some(drawn?.max(self.last.unwrap_or(drawn?)) + self.waits)
    }
    fn took(&mut self, now: Instant, time: Duration) {
        self.last = Some(now);
        self.waits = self.every.unwrap_or_default().max(time * Self::SHARE).min(Self::LONGEST);
    }
}

/// How the 2D pipeline drew a frame, for the log.
fn gpu_line(stats: &Pipeline2DStats) -> String {
    let ([w, h], [shown_w, shown_h]) = (stats.target_extent, stats.output_extent);
    format!("[Engine] GPU path {:?}, {} passes, target {w}x{h} for {shown_w}x{shown_h}", stats.path, stats.post_passes)
}

/// Seconds since the last tick, see [`Host::since_last`].
struct SinceLast {
    raw: f32,
    /// Of an application that slept until a time it had asked for.
    waited: Option<f32>,
    /// What the game gets of it.
    counts: f32,
}

struct Host<S> {
    engine: GameEngine,
    looks: Looks,
    scene: Option<S>,
    window: Option<Arc<Window>>,
    /// `None` too while it draws on a thread of its own, see [`ahead`].
    presenter: Option<Presenter>,
    /// On a thread of its own, see [`apart`], and whether a frame was asked for there.
    #[cfg(any(windows, target_os = "linux"))]
    apart: Option<std::cell::Cell<bool>>,
    #[cfg(not(target_arch = "wasm32"))]
    ahead: ahead::Ahead,
    next_device: NextDevice,
    last: Option<Instant>,
    /// When a game that an editor asks last went on without being seen.
    #[cfg(all(feature = "tools", not(target_arch = "wasm32")))]
    covered: Option<Instant>,
    error: Option<RunError>,
    occluded: bool,
    /// The system asked to close the window, and the scene is asked with the next paint.
    asks_to_close: bool,
    focused: bool,
    minimized: bool,
    /// Between the platform's `suspended` and `resumed`, with no window.
    suspended: bool,
    /// What audio was last told about the window being hidden or suspended.
    audio_paused: bool,
    pacer: Pacer,
    /// Pictures asked for and not yet taken, kept while a frame can't be drawn.
    captures: Vec<Sink>,
    secondary: SecondaryWindowRegistry,
    secondary_queue: SecondaryWindowQueue,
    clipboard: Clipboard,
    /// Display, bounds, backdrop, dialogs and the rich clipboard of the primary window.
    desktop: DesktopServices,
    mobile: crate::mobile::MobileServices,
    desktop_started: bool,
    /// Files the system gave the program before there was a scene to take them.
    to_open: Vec<std::path::PathBuf>,
    last_monitor_key: Option<(Option<String>, [i32; 2])>,
    seen_display: SeenDisplay,
    frame_log: crate::frame_log::FrameLog,
    #[cfg(feature = "gamepad")]
    gamepad: GamepadHost,
    #[cfg(target_arch = "wasm32")]
    _drops: Option<web::DropListeners>,
    #[cfg(target_arch = "wasm32")]
    generation: u64,
    // Separate from presenter generations: recovering the GPU retains the same canvas.
    #[cfg(target_arch = "wasm32")]
    canvas_epoch: u64,
    page_hidden: bool,
    /// The windows are off the screen for good, a close having been accepted.
    hidden_for_exit: bool,
    /// Only with `HORIZON_LOG_LOOPS`.
    rest: RestWatch,
    start: StartWatch,
}
fn event_loop<T: 'static>() -> Result<EventLoop<T>, RunError> {
    StartupTrace::begin();
    // What a driver answered when it failed is only said there. Somebody who has a logger of their own keeps it.
    let _ = crate::core::logging::install_log_facade(crate::core::logging::LevelFilter::Error);
    #[cfg(not(any(target_arch = "wasm32", target_os = "android", target_os = "ios")))]
    prepare_graphics();
    event_clock();
    let mut builder = EventLoop::<T>::with_user_event();
    #[cfg(target_os = "macos")]
    if test_level().is_some() {
        use winit::platform::macos::{ActivationPolicy, EventLoopBuilderExtMacOS};
        // A program comes to the front as it starts, whatever its windows ask for.
        builder
            .with_activate_ignoring_other_apps(false)
            .with_activation_policy(ActivationPolicy::Accessory);
    }
    // The tests make one on a thread each.
    #[cfg(all(test, windows))]
    {
        use winit::platform::windows::EventLoopBuilderExtWindows;
        builder.with_any_thread(true);
    }
    crate::mobile::prepare_event_loop(&mut builder)?;
    Ok(builder.build()?)
}

/// What the system tells the windows of a program. There is one for the whole program, and [`GameEngine::run`] makes it itself.
pub struct Events(EventLoop<HostEvent>);

impl Events {
    pub fn new() -> Result<Self, RunError> {
        let loop_ = event_loop::<HostEvent>()?;
        #[cfg(target_os = "macos")]
        {
            let asked = loop_.create_proxy();
            horizon_macos::listen(move |what| drop(asked.send_event(HostEvent::Asked(what))));
        }
        Ok(Self(loop_))
    }
}

/// An engine with its window for a program that does something else with its thread as well. The window only moves while the
/// program [`pump`](Self::pump)s.
#[cfg(any(windows, target_os = "macos", target_os = "linux"))]
pub struct Opened<S: Scene>(Host<S>);

#[cfg(any(windows, target_os = "macos", target_os = "linux"))]
impl<S: Scene> Opened<S> {
    /// Handles what has happened to the window, and waits for `most` at the longest if nothing has. Gives whether the window is
    /// still there.
    pub fn pump(&mut self, events: &mut Events, most: std::time::Duration) -> Result<bool, RunError> {
        use winit::platform::pump_events::{EventLoopExtPumpEvents, PumpStatus};
        // So long that adding it to the clock would be too much.
        let most = (most < std::time::Duration::from_secs(1 << 32)).then_some(most);
        let status = events.0.pump_app_events(most, &mut self.0);
        if let Some(error) = self.0.error.take() {
            return Err(error);
        }
        Ok(matches!(status, PumpStatus::Continue))
    }

    pub fn engine(&mut self) -> &mut GameEngine {
        &mut self.0.engine
    }

    #[cfg(test)]
    pub(crate) fn backend(&self) -> Option<&'static str> {
        self.0.engine.resources.get::<GraphicsDevice>().map(|gpu| gpu.adapter.get_info().backend.to_str())
    }

    #[cfg(test)]
    pub(crate) fn lose_device(&self) {
        self.0.engine.resources.get::<GraphicsDevice>().expect("a device").device.destroy();
    }

    #[cfg(test)]
    pub(crate) fn validation_errors(&mut self) -> u32 {
        #[cfg(not(target_arch = "wasm32"))]
        self.0.bring_back();
        self.0.presenter.as_ref().map_or(0, |p| p.errors.count())
    }

    #[cfg(test)]
    pub(crate) fn capture_next(
        &mut self,
        done: impl FnOnce(Result<crate::Capture, crate::CaptureError>) + Send + 'static,
    ) {
        self.0.captures.push(crate::capture::Sink::Pixels(Box::new(done)));
    }

    #[cfg(test)]
    pub(crate) fn finish_captures(&mut self) {
        #[cfg(not(target_arch = "wasm32"))]
        self.0.bring_back();
        if let Some(p) = &self.0.presenter {
            p.finish_captures();
        }
    }

    /// Has the scene updated and drawn at the next chance, or wakes up a [`pump`](Self::pump) that waits.
    pub fn redraw(&self) {
        if let Some(wake) = self.0.engine.resources.get::<WakeHandle>() {
            wake.wake();
        }
    }
}

impl GameEngine {
    /// Own the host event loop. On the web this installs the event callbacks
    /// and returns, allowing the browser to continue processing the page.
    pub fn run<S: Scene>(self, scene: S) -> Result<(), RunError> {
        let events = Events::new()?;
        let host = self.host(host_proxy(&events), scene);
        #[cfg(not(target_arch = "wasm32"))]
        {
            let mut host = host;
            events.0.run_app(&mut host)?;
            if let Some(error) = host.error {
                return Err(error);
            }
        }
        #[cfg(target_arch = "wasm32")]
        {
            use winit::platform::web::EventLoopExtWebSys;
            events.0.spawn_app(host);
        }
        Ok(())
    }

    /// [`run`](Self::run) for a program that keeps its thread. The window is there after the first [`Opened::pump`].
    #[cfg(any(windows, target_os = "macos", target_os = "linux"))]
    pub fn open<S: Scene>(self, events: &Events, scene: S) -> Opened<S> {
        Opened(self.host(host_proxy(events), scene))
    }

    fn host<S: Scene>(mut self, proxy: HostProxy, scene: S) -> Host<S> {
        StartupTrace::mark("window host");
        let wake = WakeHandle(proxy);
        let secondary_queue = SecondaryWindowQueue::with_wake(wake.clone());
        // Editor links request a redraw directly. Scheduler wakes are scoped to resume.
        #[cfg(all(feature = "tools", not(target_arch = "wasm32")))]
        {
            let waker = wake.clone();
            self.set_waker(Arc::new(move || waker.wake()));
        }
        let desktop = DesktopServices::new(self.desktop.clone(), Some(wake.clone()));
        desktop.attach_to_engine(&mut self);
        #[cfg_attr(target_arch = "wasm32", expect(unused_mut))]
        let mut secondary = SecondaryWindowRegistry::new();
        #[cfg(not(target_arch = "wasm32"))]
        {
            secondary.icon = desktop.icon.clone();
        }
        let mobile = crate::mobile::MobileServices::new(Default::default());
        mobile.attach_to_engine(&mut self);
        self.resources.insert(wake);
        self.resources.insert(secondary_queue.clone());
        let capture = self.capture_options();
        let frame_log = crate::frame_log::FrameLog::new(capture.frame_log.clone(), capture.time_steps);
        if let Some(hook) = frame_log.hook() {
            self.diagnostics.frames.add_hook(hook);
        }
        Host {
            pacer: Pacer::new(self.config.mode),
            looks: Looks::new(&self.config),
            engine: self,
            scene: Some(scene),
            window: None,
            presenter: None,
            #[cfg(any(windows, target_os = "linux"))]
            apart: None,
            #[cfg(not(target_arch = "wasm32"))]
            ahead: Default::default(),
            next_device: NextDevice::from_env(),
            last: None,
            #[cfg(all(feature = "tools", not(target_arch = "wasm32")))]
            covered: None,
            error: None,
            occluded: false,
            asks_to_close: false,
            focused: true,
            minimized: false,
            suspended: false,
            audio_paused: false,
            captures: Vec::new(),
            secondary,
            secondary_queue,
            clipboard: Clipboard::new(),
            desktop,
            mobile,
            desktop_started: false,
            to_open: Vec::new(),
            last_monitor_key: None,
            seen_display: SeenDisplay::default(),
            frame_log,
            #[cfg(feature = "gamepad")]
            gamepad: GamepadHost::new(),
            #[cfg(target_arch = "wasm32")]
            _drops: None,
            #[cfg(target_arch = "wasm32")]
            generation: 0,
            #[cfg(target_arch = "wasm32")]
            canvas_epoch: 0,
            page_hidden: false,
            hidden_for_exit: false,
            rest: RestWatch::default(),
            start: StartWatch::default(),
        }
    }
}

impl<S: Scene> Host<S> {
    /// Closes the window unless the scene refuses.
    fn close(&mut self, events: &WindowLoop<'_>) {
        if self.engine.close_requested() {
            self.hide_for_exit();
            self.secondary.close_all();
            events.exit();
        } else {
            // Let it draw, such as a confirmation.
            self.note_input();
            self.redraw();
        }
    }
    /// Takes every window off the screen once a close is accepted, before the scenes, the sound and the device
    /// are taken down, which can take a while.
    fn hide_for_exit(&mut self) {
        if std::mem::replace(&mut self.hidden_for_exit, true) {
            return;
        }
        self.frame_log.write();
        #[cfg(not(any(target_arch = "wasm32", target_os = "android", target_os = "ios")))]
        {
            if let Some(window) = &self.window {
                window.set_visible(false);
                // A dialog of a hidden window has no button in the taskbar and is easily missed.
                #[cfg(windows)]
                crate::ui::platform::PlatformDialogs::set_owner(None::<&Arc<Window>>);
            }
            self.secondary.hide_all();
        }
    }
    fn fail(&mut self, event_loop: &WindowLoop<'_>, error: RunError) {
        crate::core::logging::logger().log_args(
            crate::core::logging::LogLevel::Error,
            "host",
            format_args!("{error}"),
        );
        self.error = Some(error);
        event_loop.exit();
    }
    fn ready(&mut self, event_loop: &WindowLoop<'_>, result: Result<Presenter, RunError>) {
        let result = result.and_then(|presenter| {
            if self.next_device.accepts(card_of(&presenter.gpu)) {
                return Ok(presenter);
            }
            Err(RunError::DeviceLost("the graphics device isn't available yet".into()))
        });
        match result {
            Ok(mut presenter) => {
                StartupTrace::mark("graphics ready");
                let tries = self.next_device.found();
                if tries > 0 {
                    crate::core::log_info!("Graphics device restored after {} attempts.", tries + 1);
                }
                presenter.set_diagnostics(Some(Arc::clone(&self.engine.diagnostics)));
                if let Some(window) = self.window.clone() {
                    // Once per window: a presenter made after a lost device is the same window.
                    let caps = presenter.surface_capabilities();
                    if !std::mem::replace(&mut self.desktop_started, true) {
                        self.desktop.on_window_created(&window, caps.as_ref());
                    }
                    if let Some(caps) = &caps {
                        let plan = self.desktop.backdrop_mut().negotiate_surface(caps);
                        presenter.apply_surface_plan(&plan);
                    }
                    self.desktop.sync_snapshot_to_engine(&mut self.engine);
                }
                self.engine.resources.insert(presenter.gpu.clone());
                presenter.publish_status(&mut self.engine);
                // Surface IDs belong to the instance which created the device.
                self.secondary
                    .set_graphics(presenter.instance.clone(), presenter.gpu.clone());
                #[cfg(not(target_arch = "wasm32"))]
                {
                    self.secondary.host_loss = Some(presenter.lost.clone());
                    if let Some(wake) = self.engine.resources.get::<WakeHandle>().cloned() {
                        self.engine.resources.insert(DeviceRecovery {
                            signal: Arc::downgrade(&presenter.lost),
                            wake,
                        });
                    }
                }
                if !self.secondary.is_empty() {
                    // Reattach existing secondary windows after device loss.
                    self.secondary.set_device(presenter.gpu.clone());
                }
                presenter
                    .pipeline
                    .set_wake_handle(self.engine.resources.get::<WakeHandle>().cloned());
                self.presenter = Some(presenter);
                self.resize();
                // The first presenter starts the program. One made after a lost device
                // finds the scenes running and leaves them be.
                if let Some(scene) = self.scene.take() {
                    StartupTrace::mark("window ready");
                    crate::sound::activate_host(&mut self.engine);
                    StartupTrace::mark("sound ready");
                    self.engine.start(scene);
                    self.engine.files_opened(std::mem::take(&mut self.to_open));
                    #[cfg(all(feature = "tools", not(target_arch = "wasm32")))]
                    self.engine.connect_environment_bridge();
                    StartupTrace::set_scene_ready(true);
                    StartupTrace::mark("scene started");
                }
                self.sync_audio_pause();
                self.drain_secondary_queue(event_loop);
                self.redraw();
            }
            // Without a scene to start the program was running already, and goes on as soon as there is a device.
            Err(error) if self.scene.is_none() => {
                if self.next_device.tries == 0 {
                    crate::core::log_warning!("No graphics device available. Retrying: {error}");
                }
                self.next_device.failed(Instant::now());
            }
            Err(error) => self.fail(event_loop, error),
        }
    }
    /// Opens, moves and closes the secondary windows as the queue has it.
    fn drain_secondary_queue(&mut self, events: &WindowLoop<'_>) {
        // Another window may take the 3D renderer along.
        #[cfg(not(target_arch = "wasm32"))]
        if self.ahead.is_running() && self.secondary_queue.has_commands() {
            self.bring_back();
        }
        #[cfg(not(target_arch = "wasm32"))]
        let _ = self.secondary.drain_queue_beside(events, &self.secondary_queue, self.presenter.as_mut());
        #[cfg(target_arch = "wasm32")]
        let _ = self.secondary.drain_queue(events, &self.secondary_queue);
    }
    fn redraw(&self) {
        // Its loop draws once it has handled what is there. The window's thread isn't needed for that.
        #[cfg(any(windows, target_os = "linux"))]
        if let Some(asked) = &self.apart {
            asked.set(true);
            return;
        }
        if let Some(w) = &self.window {
            w.request_redraw()
        }
    }
    fn resize(&mut self) {
        #[cfg(not(target_arch = "wasm32"))]
        if self.ahead.is_running() {
            self.resize_ahead();
        }
        if let (Some(w), Some(p)) = (&self.window, &mut self.presenter) {
            let s = crate::mobile::surface_size(w);
            // The scene goes on in the size it had.
            if [s.width, s.height].contains(&0) && p.loads && !p.detached {
                self.minimized = true;
                self.last = None;
                self.sync_audio_pause();
                return;
            }
            self.engine
                .scenes
                .commands
                .observe_size([s.width, s.height], w.scale_factor());
            self.minimized = s.width == 0 || s.height == 0 || w.is_minimized().unwrap_or(false);
            if self.minimized && (p.detached || (s.width != 0 && s.height != 0)) {
                p.pipeline.release_light_cells();
            }
            if !p.detached {
                p.resize([s.width, s.height]);
            }
            self.engine.resize(p.size(), w.scale_factor() as f32);
            self.last = None;
        }
        self.sync_refresh();
        self.sync_audio_pause();
    }
    /// Gives the pacer the refresh rate of the display the window is on now.
    fn sync_refresh(&mut self) {
        if let Some(w) = &self.window {
            self.pacer.set_refresh_hz(display_refresh_hz(w));
        }
    }
    /// Notices a monitor that got another rate or resolution under a window that stayed where it was.
    fn look_at_display(&mut self, now: Instant) {
        if !self.seen_display.is_due(now) {
            return;
        }
        self.sync_refresh();
        let Some(window) = &self.window else { return };
        let Some(monitor) = window.current_monitor() else { return };
        let (whole, size) = (monitor.size(), window.inner_size());
        if self.seen_display.outgrown([whole.width, whole.height], [size.width, size.height])
            && let Some(Fullscreen::Borderless(_)) = window.fullscreen()
        {
            // To fill the same monitor again is no change for winit, unless the window was a plain one in between.
            window.set_fullscreen(None);
            window.set_fullscreen(Some(Fullscreen::Borderless(Some(monitor))));
            self.display_changed();
        }
    }
    fn display_changed(&mut self) {
        if let Some(p) = &mut self.presenter {
            p.display_changed();
        }
        #[cfg(not(target_arch = "wasm32"))]
        self.ahead.display_changed();
    }
    /// Tells audio when the window is hidden, minimized, covered or suspended, and when it isn't.
    fn sync_audio_pause(&mut self) {
        let pause = self.page_hidden || self.occluded || self.minimized || self.suspended;
        if std::mem::replace(&mut self.audio_paused, pause) != pause {
            crate::sound::on_host_hidden(&mut self.engine, pause);
        }
    }
    /// Makes a presenter for `window`. On the web it arrives later as a `Ready` event.
    fn create_presenter(&mut self, events: &WindowLoop<'_>, window: Arc<Window>) {
        let vsync = self.engine.config.window.vsync;
        #[cfg(not(target_arch = "wasm32"))]
        {
            let wake = self.engine.resources.get::<WakeHandle>().cloned();
            self.ready(
                events,
                pollster::block_on(Presenter::create(
                    window,
                    vsync,
                    Presenter::diagnostics_enabled(),
                    wake.map(|handle| {
                        Box::new(move || handle.wake()) as Box<dyn Fn() + Send + Sync>
                    }),
                    events.surface_factory(),
                )),
            );
        }
        #[cfg(target_arch = "wasm32")]
        {
            let Some(wake) = self.engine.resources.get::<WakeHandle>() else {
                self.fail(events, RunError::UnsupportedDisplay);
                return;
            };
            self.generation = self.generation.wrapping_add(1);
            let generation = self.generation;
            let proxy = wake.0.clone();
            if self._drops.is_none() {
                self._drops = web::listen_for_drops(&window, &proxy, self.canvas_epoch);
            }
            wasm_bindgen_futures::spawn_local(async move {
                let result = Presenter::new(window, vsync).await;
                let _ = proxy.send_event(HostEvent::Ready(generation, Box::new(result)));
            });
        }
    }
    /// The device was lost. Its surface and pipeline went with it, the scenes and
    /// their worlds did not, so they carry on over a new presenter.
    fn recover(&mut self, events: &WindowLoop<'_>) {
        if let Some(lost) = self.presenter.take() {
            self.next_device.before = Some(card_of(&lost.gpu));
        }
        self.last = None;
        if self.next_device.trial.failing > 0 {
            self.next_device.trial.failing -= 1;
            self.ready(events, Err(RunError::DeviceLost("requested by HORIZON_LOSE_DEVICE".into())));
            return;
        }
        if let Some(window) = self.window.clone() {
            self.create_presenter(events, window);
        }
    }
    /// Time of an event, on the clock all input events share. See [`event_clock`].
    fn event_time(&self) -> f64 {
        event_clock()
    }
    fn hidden(&self) -> bool {
        self.page_hidden
            || self.suspended
            || self.occluded
            || self.minimized
            || self.surface_size().is_none_or(|size| size.contains(&0))
    }
    /// Whether the scene in this window is still on its way. Each frame brings it further, so whoever looks at something else meanwhile
    /// finds it as far as if they had waited in front of it.
    #[cfg(not(target_arch = "wasm32"))]
    fn loads(&self) -> bool {
        let loads = self.presenter.as_ref().is_some_and(|p| p.loads && !p.is_suspended() && !p.is_detached() && !p.size().contains(&0));
        loads && !self.suspended && !self.hidden_for_exit && !self.ahead.is_running()
    }
    /// A browser asks a page that isn't seen for no frames.
    #[cfg(target_arch = "wasm32")]
    fn loads(&self) -> bool {
        false
    }
    /// Whether no frame is drawn before somebody sees the window again.
    fn rests_hidden(&self) -> bool {
        self.hidden() && !self.loads()
    }
    /// `None` while there is no surface.
    fn surface_size(&self) -> Option<[u32; 2]> {
        #[cfg(not(target_arch = "wasm32"))]
        if let Some(size) = self.ahead.size() {
            return Some(size);
        }
        self.presenter.as_ref().map(Presenter::size)
    }
    fn drain_desktop_commands(&mut self) {
        if self.surface_size().is_none() {
            return;
        }
        if let Some(w) = self.window.clone() {
            let w = &w;
            let prior_sdr = self.desktop.backdrop().prefer_sdr();
            let mut events = self.desktop.drain_commands(w);
            // A runtime request may be the first backdrop this window has used.
            // Negotiate before choosing the clear colour or publishing the snapshot.
            let backdrop_changed = events.iter().any(|e| {
                matches!(
                    e,
                    crate::desktop::DesktopEvent::BackdropChanged(_)
                        | crate::desktop::DesktopEvent::ThemeChanged { .. }
                )
            });
            let surface_changes = backdrop_changed || prior_sdr != self.desktop.backdrop().prefer_sdr();
            #[cfg(not(target_arch = "wasm32"))]
            if surface_changes {
                self.bring_back();
            }
            if surface_changes
                && let Some(p) = &mut self.presenter
                && let Some(caps) = p.surface_capabilities()
            {
                let backdrop = self.desktop.backdrop_mut();
                let plan = backdrop.negotiate_surface(&caps);
                p.apply_surface_plan(&plan);
                let status = backdrop.apply_to_window(w);
                if let Some(crate::desktop::DesktopEvent::BackdropChanged(last)) = events
                    .iter_mut()
                    .rev()
                    .find(|e| matches!(e, crate::desktop::DesktopEvent::BackdropChanged(_)))
                {
                    *last = status;
                } else {
                    events.push(crate::desktop::DesktopEvent::BackdropChanged(status));
                }
            }
            if !events.is_empty() {
                self.desktop.sync_snapshot_to_engine(&mut self.engine);
                for event in &events {
                    self.engine.desktop_event(event);
                }
            }
        }
    }
    /// Puts the window on the screen once its first frame is drawn.
    fn show_first(&mut self) {
        if SHOWN_LATE
            && self.start.opened.is_none()
            && !self.hidden_for_exit
            && let Some(window) = &self.window
        {
            window.set_visible(self.engine.config.window.visible);
            #[cfg(windows)]
            if self.engine.config.window.visible {
                crate::ui::platform::PlatformDialogs::set_owner(Some(window));
            }
            self.start.opened(Instant::now());
            StartupTrace::finish("window shown");
        }
    }
    /// The time since the last tick, for the one that starts `now`.
    fn since_last(&mut self, now: Instant) -> SinceLast {
        let last = self.last.replace(now);
        let raw = last.map_or(0., |t| now.duration_since(t).as_secs_f32());
        let slept = self.pacer.take_slept();
        let waited = last.and_then(|last| self.pacer.waited(last, now));
        // A run that takes pictures at set times counts the time it slept too, or they never come due.
        let counts = if self.engine.capture_deadline().is_some() {
            raw
        } else {
            frame_elapsed(self.pacer.mode(), slept, waited, raw)
        };
        SinceLast { raw, waited, counts }
    }
    fn draw(&mut self, event_loop: &WindowLoop<'_>) {
        #[cfg(not(target_arch = "wasm32"))]
        {
            if self.draws_apart() {
                return self.draw_ahead(event_loop);
            }
            self.bring_back();
        }
        let (unseen, loads) = (self.hidden(), self.loads());
        let Some(p) = &mut self.presenter else { return };
        if self.hidden_for_exit {
            return;
        }
        if !loads && (p.is_suspended() || self.page_hidden || self.occluded || p.size().contains(&0)) {
            self.last = None;
            return;
        }
        p.unseen = unseen && loads;
        #[cfg(not(target_arch = "wasm32"))]
        let video = (self.pacer.mode()==RunMode::Game && !p.unseen && !p.detached)
            .then(|| crate::video::RealFrame::begin(&self.engine)).flatten();
        let now = Instant::now();
        self.look_at_display(now);
        let SinceLast { raw: raw_elapsed, waited, counts: elapsed } = self.since_last(now);
        self.rest.busy();
        let lap = Lap::start(&self.engine.loops);
        self.pacer.begin_frame();
        #[cfg(feature = "nanite")]
        let paced = crate::render3d::trial::OWN_PACE.on();
        #[cfg(not(feature = "nanite"))]
        let paced = true;
        // A page is asked for each frame by its browser, which asks nothing of one that isn't seen.
        let waits = paced && cfg!(not(target_arch = "wasm32")) && self.pacer.mode() == RunMode::Game && self.engine.config.window.vsync;
        self.pacer.note_start(now, waits);
        #[cfg(feature = "nanite")]
        {
            let follows = waits && crate::render3d::trial::EVEN_PICTURE.on();
            self.engine.refresh = self.pacer.held_every(now).filter(|_| follows);
        }
        self.engine.diagnostics.frames.expect_steady(self.pacer.mode() == RunMode::Game);
        let diagnostics = Arc::clone(&self.engine.diagnostics);
        diagnostics.frames.begin_frame();
        let _open = OpenFrame(diagnostics);
        #[cfg(feature = "gamepad")]
        {
            let _polling = self.engine.diagnostics.frames.stage(FrameStage::Input);
            if self.pacer.mode() == RunMode::Game {
                self.gamepad.poll(&mut self.engine.input, now);
            } else {
                self.gamepad.watch(now, &mut self.engine.input);
                self.gamepad.pending = false;
            }
        }
        self.drain_desktop_commands();
        let p = self.presenter.as_mut().unwrap();
        // Before this frame makes one of its own.
        #[cfg(not(target_arch = "wasm32"))]
        if let Some(renderer) = self.secondary.renderer_back() {
            p.take_renderer_3d(renderer);
        }
        #[cfg(feature = "nanite")]
        p.tell_time(self.pacer.held_every(now).filter(|_| waits), raw_elapsed);
        if self.next_device.trial.is_due(event_clock()) {
            crate::core::log_warning!("Destroying the graphics device (HORIZON_LOSE_DEVICE)");
            p.gpu.device.destroy();
        }
        p.publish_color(&mut self.engine, &self.pacer);
        // A translucent backdrop clears to transparent, an opaque window to the scene's colour.
        self.engine.clear_override =
            Some(self.desktop.clear_color_for(self.engine.config.clear_color));
        self.engine.slept_until_asked = waited.is_some() && self.pacer.mode() != RunMode::Game;
        self.engine.tick(elapsed);
        #[cfg(not(target_arch = "wasm32"))]
        self.engine.simulated(video);
        self.captures
            .append(&mut self.engine.scenes.commands.captures);
        #[cfg(all(feature = "tools", not(target_arch = "wasm32")))]
        if let Some(sink) = self.engine.editor_frame_sink() {
            self.captures.push(sink);
        }
        match p.present_engine(&mut self.engine, &mut self.captures) {
            Ok(false) => self.pacer.retry(now),
            Ok(true) => {
                p.gpu.picture_shown();
                if SHOWN_LATE && self.start.opened.is_none() {
                    // The start ends when the window is on the screen with it.
                    StartupTrace::mark("first submitted frame");
                } else if StartupTrace::is_on() {
                    StartupTrace::finish("first submitted frame");
                }
            }
            Err(RunError::DeviceLost(_)) => {
                self.recover(event_loop);
                return;
            }
            Err(e) => {
                self.fail(event_loop, e);
                return;
            }
        }
        self.show_first();
        self.note_frame(elapsed);
        let Some(w) = self.window.as_ref() else {
            return;
        };
        let Some(p) = &self.presenter else { return };
        let commands = &mut self.engine.scenes.commands;
        let resized = apply_window_commands(w, commands, &mut self.clipboard);
        #[cfg(target_arch = "wasm32")]
        if let Some(listeners) = &mut self._drops {
            listeners.update_ime(commands.shown_ime.unwrap_or(false), commands.shown_ime_area);
        }
        self.pacer.end_frame(now, commands);
        self.engine.process_close_request();
        lap.record(&mut self.engine.loops, Loop::Render);
        if let Some(log) = &mut self.engine.loops {
            if let Some(report) = log.due(Instant::now(), Some(gpu_line(&p.stats()))) {
                capture::log(&report);
            }
        }
        if self.engine.exiting() {
            self.hide_for_exit();
            if let Some(p) = &self.presenter {
                p.finish_captures();
            }
            self.secondary.close_all();
            event_loop.exit();
        } else if resized {
            self.resize();
        }
    }
    /// A window at rest looks whether something came that nobody woke it for. A frame is only drawn if there was.
    fn look(&mut self, now: Instant) {
        let elapsed = self.last.replace(now).map_or(0., |last| now.duration_since(last).as_secs_f32());
        // The computer may have slept in between.
        let elapsed = elapsed.min(Looks::LONGEST.as_secs_f32());
        let counts = crate::ui::costs::is_on();
        let (asks, askers) = if cfg!(debug_assertions) || counts {
            crate::ui::costs::askers_of(|| self.engine.look(elapsed))
        } else {
            (self.engine.look(elapsed), Vec::new())
        };
        let took = now.elapsed();
        self.looks.took(now, took);
        if counts {
            eprintln!("[ui looks] {:.3} ms, {}", took.as_secs_f64() * 1e3, if asks { "a frame follows" } else { "nothing came" });
        }
        if asks {
            self.pacer.request_frame();
            // Whoever is named here has to wake the window itself, or ask for a frame at its time.
            let named: Vec<String> = askers.iter().filter(|asker| asker.soonest <= 0.).map(|asker| asker.place.to_string()).collect();
            if !named.is_empty() {
                crate::core::log_warning!("An idle window found pending work without being woken up. Frame requested by {}", named.join(", "));
            }
        }
        let commands = &mut self.engine.scenes.commands;
        let resized = self.window.as_ref().is_some_and(|window| apply_window_commands(window, commands, &mut self.clipboard));
        self.pacer.end_look(now, commands);
        self.engine.process_close_request();
        if self.engine.exiting() {
            self.pacer.request_frame();
        }
        if resized {
            self.resize();
        }
    }
    /// A game that an editor started goes on while its window is covered or minimized, without drawing. The editor lies in front
    /// of it while somebody looks at variables or steps through a script, and its questions are read in the ticks. Says when the
    /// next one is due. Any other game rests, and so does this one while the device is away.
    #[cfg(all(feature = "tools", not(target_arch = "wasm32")))]
    fn go_on_covered(&mut self, events: &WindowLoop<'_>, now: Instant) -> Option<Instant> {
        const EVERY: Duration = Duration::from_micros(16_667);
        let goes_on = self.rests_hidden()
            && !self.suspended
            && !self.hidden_for_exit
            && self.surface_size().is_some()
            && self.engine.resources.contains::<crate::engine::LocalBridge>();
        if !goes_on {
            self.covered = None;
            return None;
        }
        if let Some(next) = self.covered.map(|last| last + EVERY).filter(|next| *next > now) {
            return Some(next);
        }
        let elapsed = self.covered.replace(now).map_or(0., |last| now.duration_since(last).as_secs_f32());
        self.engine.tick(elapsed);
        self.captures.append(&mut self.engine.scenes.commands.captures);
        // Whoever asked for a picture would wait until somebody uncovers the window.
        Readbacks::refuse(std::mem::take(&mut self.captures), || {
            crate::CaptureError::Readback("the window is covered or minimized".into())
        });
        let commands = &mut self.engine.scenes.commands;
        let resized = self.window.as_ref().is_some_and(|window| apply_window_commands(window, commands, &mut self.clipboard));
        self.pacer.end_look(now, commands);
        self.engine.process_close_request();
        if self.engine.exiting() {
            self.hide_for_exit();
            self.secondary.close_all();
            events.exit();
            return None;
        }
        if resized {
            self.resize();
        }
        Some(now + EVERY)
    }
    /// Says what happened in the frame that is about to end, if anybody wants to know.
    fn note_frame(&mut self, elapsed: f32) {
        let frames = &self.engine.diagnostics.frames;
        let slow = frames.slow_frame_ms();
        if !self.frame_log.is_on(slow) {
            return;
        }
        #[cfg_attr(not(feature = "nanite"), allow(unused_mut))]
        let mut happened = crate::frame_log::Happened {
            step: elapsed.into(),
            later: self.engine.last_later,
            ticks: self.engine.last_steps,
            update_us: self.engine.update_us,
            ..Default::default()
        };
        // From the renderer itself, because a game has a `Stats3D` among its resources only if it wants to show one. In a frame
        // without 3D it still has the numbers of the last one that had it.
        #[cfg(feature = "nanite")]
        let own = self.presenter.as_ref().and_then(|presenter| Some(presenter.scene3d.as_ref()?.render().stats()));
        #[cfg(all(feature = "nanite", not(target_arch = "wasm32")))]
        let own = own.or(self.ahead.stats3d.as_deref());
        #[cfg(feature = "nanite")]
        if self.engine.frame().world3d.is_some()
            && let Some(stats) = own
        {
            self.frame_log.note_3d(&mut happened, stats);
        }
        let words = self.frame_log.note(happened);
        if slow > 0. {
            frames.tell(&words);
        }
    }
    fn note_input(&mut self) {
        self.rest.busy();
        self.pacer.note_input(Instant::now());
    }
    fn paste(&mut self) {
        #[cfg(not(target_arch = "wasm32"))]
        if let Some(text) = self.clipboard.text() {
            let time = self.event_time();
            self.engine
                .input
                .push_at(time, crate::input::InputEvent::Paste(text));
        }
        #[cfg(target_arch = "wasm32")]
        if let Some(wake) = self.engine.resources.get::<WakeHandle>() {
            web::paste(wake.0.clone(), self.canvas_epoch);
        }
    }
}

impl<S: Scene> ApplicationHandler<HostEvent> for Host<S> {
    fn new_events(&mut self, _: &ActiveEventLoop, _: winit::event::StartCause) {
        self.start.wakes(Instant::now());
    }
    fn resumed(&mut self, events: &ActiveEventLoop) {
        Host::resumed(self, &WindowLoop::here(events));
    }
    fn memory_warning(&mut self, _: &ActiveEventLoop) {
        self.mobile.on_memory_warning();
        self.mobile.sync_snapshot_to_engine(&mut self.engine);
    }
    fn suspended(&mut self, _: &ActiveEventLoop) {
        Host::suspended(self);
    }
    fn exiting(&mut self, _: &ActiveEventLoop) {
        Host::exiting(self);
    }
    fn user_event(&mut self, events: &ActiveEventLoop, event: HostEvent) {
        Host::user_event(self, &WindowLoop::here(events), event);
    }
    fn device_event(&mut self, _: &ActiveEventLoop, _: DeviceId, event: DeviceEvent) {
        Host::device_event(self, event);
    }
    fn window_event(&mut self, events: &ActiveEventLoop, id: WindowId, event: WindowEvent) {
        Host::window_event(self, &WindowLoop::here(events), id, event);
    }
    fn about_to_wait(&mut self, events: &ActiveEventLoop) {
        Host::about_to_wait(self, &WindowLoop::here(events));
    }
}

/// What happens to a window, told by the event loop or by the window's thread.
impl<S: Scene> Host<S> {
    fn resumed(&mut self, events: &WindowLoop<'_>) {
        if self.window.is_some() {
            self.resize();
            self.redraw();
            return;
        }
        self.desktop.refresh_monitors_in_loop(events);
        let w = match attributes(&self.engine.config.window)
            .map(|a| self.desktop.configure_window_attributes(a))
            // Shown with its first frame. Until the device is there it would stand empty and answer nobody.
            .map(|a| {
                if SHOWN_LATE && self.start.opened.is_none() {
                    a.with_visible(false)
                } else {
                    a
                }
            })
            .and_then(|a| Ok(Arc::new(events.create_window(a)?)))
        {
            Ok(window) => {
                self.desktop.dress_window(&window);
                #[cfg(target_os = "macos")]
                {
                    horizon_macos::text::listen();
                    if self.engine.config.mode == crate::engine::RunMode::Application {
                        horizon_macos::text::offer_emoji();
                    }
                }
                window
            }
            Err(e) => {
                self.fail(events, e);
                return;
            }
        };
        if self.suspended {
            self.occluded = false;
            self.focused = w.has_focus();
            self.engine.input.push_at(
                self.event_time(),
                crate::input::InputEvent::Focus(self.focused),
            );
        }
        if !SHOWN_LATE {
            self.start.opened(Instant::now());
        }
        StartupTrace::mark("window made");
        self.mobile.on_window_created(&w);
        self.mobile.sync_snapshot_to_engine(&mut self.engine);
        self.window = Some(w.clone());
        self.suspended = false;
        #[cfg(not(target_arch = "wasm32"))]
        if let Some(wake) = self.engine.resources.get::<WakeHandle>() {
            let proxy = wake.0.clone();
            self.engine.set_work_waker(Some(Arc::new(move || {
                let _ = proxy.send_event(HostEvent::WorkReady);
            })));
        }
        // Back from a suspension: the device and what is on it stayed, the surface didn't.
        if let Some(presenter) = &mut self.presenter {
            presenter
                .pipeline
                .set_wake_handle(self.engine.resources.get::<WakeHandle>().cloned());
            self.secondary.resume_wakes();
            self.desktop.on_window_created(&w, None);
            #[cfg(target_arch = "wasm32")]
            if let Some(wake) = self.engine.resources.get::<WakeHandle>() {
                self._drops = web::listen_for_drops(&w, &wake.0, self.canvas_epoch);
            }
            match presenter.resume(w.clone()) {
                Ok(()) => {
                    if let Some(caps) = presenter.surface_capabilities() {
                        let plan = self.desktop.on_surface_capabilities(&caps, &w);
                        presenter.apply_surface_plan(&plan);
                    }
                    self.desktop.sync_snapshot_to_engine(&mut self.engine);
                    self.resize();
                    self.redraw();
                }
                Err(e) => self.fail(events, e),
            }
            return;
        }
        self.create_presenter(events, w);
    }
    fn suspended(&mut self) {
        #[cfg(not(target_arch = "wasm32"))]
        {
            self.engine.set_work_waker(None);
            self.bring_back();
        }
        self.mobile.on_suspended();
        self.mobile.sync_snapshot_to_engine(&mut self.engine);
        if let Some(presenter) = &mut self.presenter {
            presenter.pipeline.set_wake_handle(None);
            self.secondary.suspend_wakes();
            presenter.finish_captures();
            presenter.write_light();
            presenter.suspend();
        }
        #[cfg(target_arch = "wasm32")]
        {
            self.generation = self.generation.wrapping_add(1);
            self.canvas_epoch = self.canvas_epoch.wrapping_add(1);
            self._drops = None;
        }
        self.engine
            .input
            .push_at(self.event_time(), crate::input::InputEvent::Focus(false));
        // The platform takes the window with it, and gives another back on resuming.
        self.window = None;
        self.last = None;
        self.suspended = true;
        self.sync_audio_pause();
    }
    fn exiting(&mut self) {
        self.start.finish();
        self.hide_for_exit();
        // The surface goes before its window, and not while another thread draws on it.
        #[cfg(not(target_arch = "wasm32"))]
        self.bring_back();
        #[cfg(not(target_arch = "wasm32"))]
        self.engine.set_work_waker(None);
        if let Some(presenter) = &mut self.presenter {
            presenter.finish_captures();
            presenter.write_light();
            presenter.gpu.keep_pipelines();
        }
        self.secondary.close_all();
        self.engine.finish_scenes();
        self.secondary_queue.shutdown_local();
        crate::sound::shutdown_host(&mut self.engine);
    }
    fn user_event(&mut self, _events: &WindowLoop<'_>, event: HostEvent) {
        #[cfg(target_arch = "wasm32")]
        if !event.accepts_canvas(self.canvas_epoch, self.suspended) {
            return;
        }
        match event {
            HostEvent::Redraw => self.pacer.request_frame(),
            // about_to_wait checks current work in sync_policy. A stale event
            // must not force a frame after detach, suspend or an intervening tick.
            #[cfg(not(target_arch = "wasm32"))]
            HostEvent::WorkReady => {}
            #[cfg(not(target_arch = "wasm32"))]
            HostEvent::Rendered(number, told) => self.rendered(_events, number, told),
            // Unlike a window that closes, and the scene may still say no.
            #[cfg(target_os = "macos")]
            HostEvent::Asked(horizon_macos::Asked::Quit) => {
                self.desktop.note_quit_requested();
                self.close(_events);
            }
            #[cfg(target_os = "macos")]
            HostEvent::Asked(horizon_macos::Asked::Open(files)) => {
                if self.scene.is_some() {
                    self.to_open.extend(files);
                } else {
                    self.engine.files_opened(files);
                    self.note_input();
                    self.pacer.request_frame();
                }
            }
            // Typed without a key, which is an input method's word for the rest of the program.
            #[cfg(target_os = "macos")]
            HostEvent::Asked(horizon_macos::Asked::Type { view, text }) => {
                let own = self.window.as_ref().filter(|window| crate::desktop::mac_frame::shows(window, view));
                let own = own.map(|window| window.id());
                if let Some(window) = own.or_else(|| self.secondary.window_with_view(view)) {
                    self.window_event(_events, window, WindowEvent::Ime(winit::event::Ime::Commit(text)));
                }
            }
            HostEvent::Nudge => {
                // Hidden windows do not draw. A queued restore must still reach
                // the window or no future frame can drain the command queue.
                if self.hidden() && !self.suspended {
                    self.drain_desktop_commands();
                }
                self.pacer.request_frame();
            }
            #[cfg(target_arch = "wasm32")]
            HostEvent::Ready(generation, result) => {
                if generation == self.generation && !self.suspended {
                    self.ready(_events, *result)
                }
            }
            #[cfg(target_arch = "wasm32")]
            HostEvent::Visibility(_, hidden) => {
                self.page_hidden = hidden;
                self.last = None;
                self.sync_audio_pause();
                if hidden {
                    self.engine
                        .input
                        .push_at(self.event_time(), crate::input::InputEvent::Focus(false));
                } else {
                    self.focused = self.window.as_ref().is_some_and(|w| w.has_focus());
                    self.engine.input.push_at(
                        self.event_time(),
                        crate::input::InputEvent::Focus(self.focused),
                    );
                    self.resize();
                    self.pacer.request_frame();
                }
            }
            #[cfg(target_arch = "wasm32")]
            HostEvent::WebIme(_, event) => {
                if self.focused && !self.page_hidden {
                    self.engine.input.push_at(self.event_time(), event);
                    self.note_input();
                    self.pacer.request_frame();
                }
            }
            #[cfg(target_arch = "wasm32")]
            HostEvent::Paste(_, text) => {
                let time = self.event_time();
                self.engine
                    .input
                    .push_at(time, crate::input::InputEvent::Paste(text));
                self.note_input();
                self.pacer.request_frame();
            }
            // A browser tells nothing of where a dragged file is from, only that one is held.
            #[cfg(target_arch = "wasm32")]
            HostEvent::FileHover(_, held) => {
                self.engine.file_hovered(held.then(std::path::PathBuf::new));
                self.note_input();
                self.pacer.request_frame();
            }
            #[cfg(target_arch = "wasm32")]
            HostEvent::FileData(_, name, data) => {
                self.engine.file_dropped_data(name, data);
                self.note_input();
                self.pacer.request_frame();
            }
        }
    }
    fn device_event(&mut self, event: DeviceEvent) {
        // Raw motion is for a locked cursor, and belongs to the focused window only.
        if let DeviceEvent::MouseMotion { delta: (x, y) } = event
            && self.focused
            && self.engine.scenes.commands.counts_motion()
        {
            let time = self.event_time();
            self.engine.input.push_at(
                time,
                crate::input::InputEvent::MouseMotion(glam::Vec2::new(x as f32, y as f32)),
            );
            self.note_input();
            self.pacer.request_frame();
        }
    }
    fn window_event(&mut self, events: &WindowLoop<'_>, id: WindowId, mut event: WindowEvent) {
        if self.secondary.handle_window_event(events, id, &event) {
            return;
        }
        let Some(window) = self.window.as_ref().filter(|w| w.id() == id) else {
            return;
        };
        route_caption(window, &mut self.engine, &event);
        if self.mobile.on_window_event(window, &mut event) {
            self.mobile.sync_snapshot_to_engine(&mut self.engine);
        }
        // Bounds, display, appearance and backdrop follow the window. A DPI change is
        // answered here too, with the size the window should have at the new scale.
        if self.desktop.on_window_event(window, &mut event) {
            self.desktop.sync_snapshot_to_engine(&mut self.engine);
        }
        let monitor_changed = match &event {
            WindowEvent::Moved(_) => {
                let key = window.current_monitor().map(|m| {
                    let pos = m.position();
                    (m.name(), [pos.x, pos.y])
                });
                if key != self.last_monitor_key {
                    self.last_monitor_key = key;
                    true
                } else {
                    false
                }
            }
            WindowEvent::Focused(_) | WindowEvent::ScaleFactorChanged { .. } => true,
            _ => false,
        };
        if monitor_changed {
            // The window is borrowed here, or `display_changed` of the host would do it.
            if let Some(p) = &mut self.presenter {
                p.display_changed();
            }
            #[cfg(not(target_arch = "wasm32"))]
            self.ahead.display_changed();
        }
        // Back from another window of the program, whose dialogs were its own.
        #[cfg(windows)]
        if matches!(event, WindowEvent::Focused(true)) && !self.hidden_for_exit {
            crate::ui::platform::PlatformDialogs::set_owner(Some(window));
        }
        let scale = window.scale_factor() as f32;
        #[cfg(any(target_os = "macos", windows))]
        {
            let (window, time) = (Arc::clone(window), self.event_time());
            point_at_files(&window, &mut self.engine, &event, time);
        }
        match &event {
            // The scene may ask whether to save, in a box of the system that waits for its answer. Windows only shows such a
            // box once the thread has no more messages. winit answers a paint that comes while it hands out any other event by
            // asking for the next one, so there would always be one more. While it hands out a paint none is waiting.
            WindowEvent::CloseRequested if cfg!(windows) => {
                self.asks_to_close = true;
                self.redraw();
                return;
            }
            WindowEvent::CloseRequested => {
                self.close(events);
                return;
            }
            WindowEvent::RedrawRequested if std::mem::take(&mut self.asks_to_close) => {
                self.close(events);
                return;
            }
            WindowEvent::Destroyed => {
                events.exit();
                return;
            }
            WindowEvent::RedrawRequested => {
                #[cfg(not(target_arch = "wasm32"))]
                if !self.secondary.host_paints() {
                    return;
                }
                self.draw(events);
                return;
            }
            WindowEvent::Resized(_) | WindowEvent::ScaleFactorChanged { .. } => {
                self.engine.scenes.commands.shown_ime_area = None;
                self.resize();
            }
            WindowEvent::Moved(_) => {
                // Only query monitor refresh rate when crossing monitors; avoid stalling Win32's
                // modal drag loop with synchronous EnumDisplaySettings calls on every pixel.
                if monitor_changed {
                    self.sync_refresh();
                }
                return;
            }
            WindowEvent::Occluded(value) => {
                self.occluded = *value && self.engine.config.window.visible;
                self.last = None;
                self.sync_audio_pause();
            }
            WindowEvent::HoveredFile(path) => self.engine.file_hovered(Some(path.clone())),
            WindowEvent::HoveredFileCancelled => self.engine.file_hovered(None),
            WindowEvent::DroppedFile(path) => self.engine.file_dropped(path.clone()),
            other => {
                if let WindowEvent::Focused(value) = other {
                    self.focused = *value;
                    #[cfg(target_os = "macos")]
                    self.engine.scenes.commands.settle_pointer(window);
                    if *value {
                        self.sync_refresh();
                    }
                }
                let time = self.event_time();
                let routed = self.engine.route_window_input(other, scale, time);
                if !routed.handled {
                    return;
                }
                // A browser keeps audio locked until a press or a release it can trust.
                if is_gesture(other) {
                    crate::sound::on_user_gesture(&self.engine);
                }
                if routed.paste {
                    self.paste();
                }
            }
        }
        self.note_input();
        self.pacer.request_frame();
    }
    fn about_to_wait(&mut self, events: &WindowLoop<'_>) {
        self.start.waits(Instant::now());
        if self.engine.loops.is_some()
            && let Some(turns) = self.rest.turn(Instant::now())
        {
            capture::log(&format!(
                "[Engine] The event loop ran {turns} times in 1 s without a frame"
            ));
        }
        if !self.suspended
            && let Some(window) = &self.window
            && self.mobile.poll(window)
        {
            self.mobile.sync_snapshot_to_engine(&mut self.engine);
            self.pacer.request_frame();
        }
        #[cfg(target_os = "macos")]
        if let Some(window) = &self.window
            && self.desktop.follow_fullscreen(window)
        {
            self.desktop.sync_snapshot_to_engine(&mut self.engine);
            self.pacer.request_frame();
        }
        events.set_control_flow(ControlFlow::Wait);
        self.drain_secondary_queue(events);
        #[cfg(not(target_arch = "wasm32"))]
        self.secondary.sync_ui_locale(&self.engine.resources);
        #[cfg(not(target_arch = "wasm32"))]
        let mut due = {
            // Windows that a measurement keeps in front count as used, though they leave the keyboard alone.
            let is_measured = test_level() == Some(WindowLevel::AlwaysOnTop);
            let due = self.secondary.about_to_wait_beside(events, self.focused, is_measured);
            let is_in_front = self.secondary.leaves_the_host_waiting();
            // Windows lets a window that is covered show four frames a second, and whoever waits for its display then waits so long.
            // Nobody knows whether it is covered, only that another one is in use.
            let loads_behind = self.loads() && !self.focused && !is_measured;
            if let Some(p) = &mut self.presenter {
                p.wait_for_display(self.engine.config.window.vsync && is_in_front && !loads_behind);
            }
            self.pacer.set_beside(!is_in_front || loads_behind);
            due
        };
        #[cfg(target_arch = "wasm32")]
        let mut due = self.secondary.about_to_wait(events);
        // The drop down's slide goes a step every time round the loop and says when the next is due,
        // and a window that stopped changing size stops resizing.
        #[cfg(not(target_arch = "wasm32"))]
        {
            if let Some(window) = &self.window
                && let Some(next) = self.desktop.step_drop_down(window)
            {
                due = Some(due.map_or(next, |d| d.min(next)));
            }
            if let Some(next) = self.desktop.settle_resizing() {
                due = Some(due.map_or(next, |d| d.min(next)));
            }
        }
        #[cfg(all(feature = "tools", not(target_arch = "wasm32")))]
        if self.surface_size().is_some() && self.engine.editor_frame_pending() {
            if let Some(p) = &self.presenter {
                p.readbacks.poll(&p.gpu);
            } else if let Some(gpu) = self.engine.resources.get::<GraphicsDevice>() {
                crate::graphics::poll(&gpu.device, horizon_gpu::PollType::Poll);
            }
            if self.engine.publish_editor_frame() {
                let next = Instant::now() + Duration::from_millis(8);
                due = Some(due.map_or(next, |d| d.min(next)));
            }
        }
        let now = Instant::now();
        if self.next_device.is_due(now) {
            self.recover(events);
        }
        due = due.into_iter().chain(self.next_device.at).min();
        self.pacer.sync_policy(&self.engine);
        let hidden = self.rests_hidden();
        if let Some(p) = &mut self.presenter {
            due = due
                .into_iter()
                .chain(p.color_deadline(&mut self.engine, &mut self.pacer, hidden))
                .min();
        }

        #[cfg(feature = "gamepad")]
        if self.pacer.mode() == RunMode::Application && !self.hidden() {
            let (changed, next) = self.gamepad.watch(now, &mut self.engine.input);
            if changed {
                self.pacer.note_input(now);
                self.pacer.request_frame();
            }
            due = due.into_iter().chain(next).min();
        }

        // Windows asks no hidden window to paint, so its first frame, which shows it, is drawn without being asked.
        if SHOWN_LATE && self.start.opened.is_none() && self.presenter.is_some() {
            self.draw(events);
            // Also when that frame came to nothing, a window has to appear.
            self.show_first();
        }
        #[cfg(not(target_arch = "wasm32"))]
        if self.secondary.is_host_due(now) {
            self.draw(events);
        }
        // Somebody who types in one window of the program watches the others beside it.
        #[cfg(not(target_arch = "wasm32"))]
        let in_use = self.focused || self.secondary.has_keyboard() || self.loads()
            || test_level() == Some(WindowLevel::AlwaysOnTop)
            || (!self.engine.config.window.visible && std::env::var("HORIZON_WINDOW").as_deref() == Ok("hidden"));
        #[cfg(target_arch = "wasm32")]
        let in_use = self.focused;
        #[cfg(all(feature = "tools", not(target_arch = "wasm32")))]
        {
            due = due.into_iter().chain(self.go_on_covered(events, now)).min();
        }
        // Hidden, held by a debugger or about to end, it goes on as every other game does.
        #[cfg(not(target_arch = "wasm32"))]
        if self.ahead.is_running() && !self.draws_apart() {
            self.bring_back();
        }
        // An event says when the rendering thread has time for the next frame.
        #[cfg(not(target_arch = "wasm32"))]
        let is_busy = self.awaits_frame();
        #[cfg(target_arch = "wasm32")]
        let is_busy = false;
        let mut wake = if is_busy { Wake::Idle } else { self.pacer.schedule(now, in_use, self.rests_hidden()) };
        let rests = matches!(wake, Wake::Idle | Wake::At(_)) && !self.hidden() && self.presenter.is_some();
        if let Some(at) = self.looks.next(self.last).filter(|_| rests) {
            if at <= now {
                self.look(now);
                wake = self.pacer.schedule(now, in_use, self.rests_hidden());
            }
            due = due.into_iter().chain(self.looks.next(self.last)).min();
        }
        match wake {
            Wake::Now | Wake::Poll
                if self.pacer.mode() == RunMode::Game && !self.engine.config.window.visible || self.hidden() && self.loads() =>
            {
                events.set_control_flow(ControlFlow::Poll);
                self.draw(events);
                return;
            }
            Wake::Idle => {}
            Wake::Now => {
                #[cfg(not(target_arch = "wasm32"))]
                self.secondary.host_asks_for_frame(now);
                self.redraw()
            }
            Wake::Poll => {
                events.set_control_flow(ControlFlow::Poll);
                self.redraw();
                return;
            }
            Wake::At(at) => due = Some(due.map_or(at, |other| other.min(at))),
        }
        if let Some(at) = due {
            events.set_control_flow(ControlFlow::WaitUntil(at));
        }
    }
}

/// Browser-only services: the async clipboard and files dragged onto the canvas.
#[cfg(target_arch = "wasm32")]
mod web {
    use super::HostEvent;
    use std::{cell::Cell, rc::Rc};
    use wasm_bindgen::{JsCast, JsValue, closure::Closure, prelude::wasm_bindgen};
    use winit::{event_loop::EventLoopProxy, platform::web::WindowExtWebSys, window::Window};

    // Declared here rather than through web-sys, whose clipboard needs an unstable-API cfg.
    #[wasm_bindgen]
    extern "C" {
        #[wasm_bindgen(js_namespace = ["navigator", "clipboard"], js_name = writeText, catch)]
        fn write_text(text: &str) -> Result<js_sys::Promise, JsValue>;
        #[wasm_bindgen(js_namespace = ["navigator", "clipboard"], js_name = readText, catch)]
        fn read_text() -> Result<js_sys::Promise, JsValue>;
    }

    /// Asks the browser for the mouse. It says no without a click or a key just before, for example when a level begins by
    /// itself. The next click asks again, so that isn't an error of the page, as it would be with winit's own way.
    pub(super) fn lock_pointer(window: &Window) {
        let Some(canvas) = window.canvas() else { return };
        let ask = js_sys::Reflect::get(&canvas, &"requestPointerLock".into());
        let Some(ask) = ask.ok().and_then(|ask| ask.dyn_into::<js_sys::Function>().ok()) else { return };
        // Older browsers give no promise.
        if let Ok(answer) = ask.call0(&canvas).and_then(|answer| answer.dyn_into::<js_sys::Promise>()) {
            wasm_bindgen_futures::spawn_local(async move {
                let _ = wasm_bindgen_futures::JsFuture::from(answer).await;
            });
        }
    }

    /// Writes text to the clipboard. Unavailable outside a secure context or
    /// without permission, in which case nothing is copied.
    pub(super) fn copy(text: &str) {
        let _ = write_text(text);
    }

    /// Reads the clipboard and sends the text to the loop, if it may be read.
    pub(super) fn paste(proxy: EventLoopProxy<HostEvent>, epoch: u64) {
        let Ok(read) = read_text() else { return };
        wasm_bindgen_futures::spawn_local(async move {
            if let Ok(value) = wasm_bindgen_futures::JsFuture::from(read).await
                && let Some(text) = value.as_string()
            {
                let _ = proxy.send_event(HostEvent::Paste(epoch, text));
            }
        });
    }

    #[wasm_bindgen(module = "/src/platform/web_ime.js")]
    extern "C" {
        type CanvasIme;
        #[wasm_bindgen(js_name = canvasIme)]
        fn canvas_ime(
            canvas: &web_sys::HtmlCanvasElement,
            send: &js_sys::Function,
        ) -> Option<CanvasIme>;
        #[wasm_bindgen(method, js_name = setActive)]
        fn set_active(this: &CanvasIme, enabled: bool);
        #[wasm_bindgen(method)]
        fn caret(this: &CanvasIme, x: f32, y: f32, width: f32, height: f32);
        #[wasm_bindgen(method)]
        fn dispose(this: &CanvasIme);
    }

    type ImeCallback = Closure<dyn FnMut(bool, String, u32, u32)>;
    type Area = (crate::core::Rect, crate::core::Rect);

    fn ime_event(commit: bool, text: String, start: u32, end: u32) -> crate::input::InputEvent {
        use crate::input::InputEvent;
        if commit && !text.is_empty() {
            return InputEvent::Text(text);
        }
        let byte = |offset: u32| {
            let mut units = 0;
            for (index, ch) in text.char_indices() {
                if units == offset {
                    return Some(index);
                }
                units += ch.len_utf16() as u32;
            }
            (units == offset).then_some(text.len())
        };
        let cursor = byte(start).zip(byte(end)).map(|(a, b)| a.min(b)..a.max(b));
        InputEvent::Composition { text, cursor }
    }

    /// Canvas callbacks share the lifetime and epoch of the surface.
    pub(super) struct DropListeners {
        canvas: web_sys::HtmlCanvasElement,
        visibility: Option<(web_sys::Document, Closure<dyn FnMut(web_sys::Event)>)>,
        ime: Option<CanvasIme>,
        _send: ImeCallback,
        active: bool,
        area: Option<Area>,
        listeners: Vec<(&'static str, Closure<dyn FnMut(web_sys::DragEvent)>)>,
    }
    impl DropListeners {
        pub(super) fn update_ime(&mut self, enabled: bool, area: Option<Area>) {
            let Some(ime) = &self.ime else { return };
            if enabled != self.active {
                ime.set_active(enabled);
                self.active = enabled;
                self.area = None;
            }
            if enabled && self.area != area {
                self.area = area;
                if let Some((pos, bounds)) = area {
                    ime.caret(pos.x, pos.y, bounds.width, bounds.height);
                }
            }
        }
    }

    impl Drop for DropListeners {
        fn drop(&mut self) {
            if let Some(ime) = &self.ime {
                ime.dispose();
            }
            if let Some((doc, callback)) = &self.visibility {
                let _ = doc.remove_event_listener_with_callback(
                    "visibilitychange",
                    callback.as_ref().unchecked_ref(),
                );
            }
            for (name, listener) in &self.listeners {
                let _ = self
                    .canvas
                    .remove_event_listener_with_callback(name, listener.as_ref().unchecked_ref());
            }
        }
    }

    /// Sends a hover state while files are dragged over the canvas, and the name
    /// and contents of each file dropped on it.
    pub(super) fn listen_for_drops(
        window: &Window,
        proxy: &EventLoopProxy<HostEvent>,
        epoch: u64,
    ) -> Option<DropListeners> {
        let canvas = window.canvas()?;
        let held = Rc::new(Cell::new(false));
        let mut listeners: Vec<(&'static str, Closure<dyn FnMut(web_sys::DragEvent)>)> = Vec::new();
        let mut add = |name: &'static str, mut on: Box<dyn FnMut(web_sys::DragEvent)>| {
            let closure = Closure::<dyn FnMut(web_sys::DragEvent)>::new(move |e| on(e));
            let _ = canvas.add_event_listener_with_callback(name, closure.as_ref().unchecked_ref());
            listeners.push((name, closure));
        };
        let (p, h) = (proxy.clone(), held.clone());
        add(
            "dragover",
            Box::new(move |e| {
                // Without this the browser refuses the drop.
                e.prevent_default();
                if !h.replace(true) {
                    let _ = p.send_event(HostEvent::FileHover(epoch, true));
                }
            }),
        );
        let (p, h) = (proxy.clone(), held.clone());
        add(
            "dragleave",
            Box::new(move |_| {
                if h.replace(false) {
                    let _ = p.send_event(HostEvent::FileHover(epoch, false));
                }
            }),
        );
        let p = proxy.clone();
        add(
            "drop",
            Box::new(move |e| {
                e.prevent_default();
                if held.replace(false) {
                    let _ = p.send_event(HostEvent::FileHover(epoch, false));
                }
                let Some(files) = e.data_transfer().and_then(|t| t.files()) else {
                    return;
                };
                let p = p.clone();
                let files: Vec<_> = (0..files.length()).filter_map(|i| files.item(i)).collect();
                // FileList belongs to this event. Snapshot handles now and preserve drop order.
                wasm_bindgen_futures::spawn_local(async move {
                    for file in files {
                        let Ok(buffer) =
                            wasm_bindgen_futures::JsFuture::from(file.array_buffer()).await
                        else {
                            web_sys::console::warn_1(
                                &"Horizon can't read a dropped file".into(),
                            );
                            continue;
                        };
                        let data = js_sys::Uint8Array::new(&buffer).to_vec();
                        if p.send_event(HostEvent::FileData(epoch, file.name(), data))
                            .is_err()
                        {
                            break;
                        }
                    }
                });
            }),
        );
        let visibility = web_sys::window()
            .and_then(|w| w.document())
            .and_then(|doc| {
                let d = doc.clone();
                let p = proxy.clone();
                let callback = Closure::<dyn FnMut(web_sys::Event)>::new(move |_| {
                    let _ = p.send_event(HostEvent::Visibility(epoch, d.hidden()));
                });
                doc.add_event_listener_with_callback(
                    "visibilitychange",
                    callback.as_ref().unchecked_ref(),
                )
                .ok()?;
                let _ = proxy.send_event(HostEvent::Visibility(epoch, doc.hidden()));
                Some((doc, callback))
            });
        let p = proxy.clone();
        let send = ImeCallback::new(move |commit, text, start, end| {
            let _ = p.send_event(HostEvent::WebIme(
                epoch,
                ime_event(commit, text, start, end),
            ));
        });
        Some(DropListeners {
            ime: canvas_ime(&canvas, send.as_ref().unchecked_ref()),
            _send: send,
            active: false,
            area: None,
            canvas,
            listeners,
            visibility,
        })
    }
}

#[cfg(test)]
mod pacing_tests {
    #[test]
    fn caption_opt_in_reserves_controls_and_keeps_pointer_input() {
        use crate::core::Rect;
        use crate::desktop::bounds::{CaptionAction, TitleBarDragArea};
        use winit::event::{ElementState, MouseButton};
        for scale in [1_f32, 1.5] {
            let mut engine = GameEngine::default();
            let click = |engine: &mut GameEngine, x: f32, y: f32| {
                let motion = WindowEvent::CursorMoved {
                    device_id: DeviceId::dummy(),
                    position: PhysicalPosition::new((x * scale) as f64, (y * scale) as f64),
                };
                assert_eq!(caption_action(engine, &motion), None);
                assert!(engine.route_window_input(&motion, scale, 0.).handled);
                let mut result = None;
                for state in [ElementState::Pressed, ElementState::Released] {
                    let button = WindowEvent::MouseInput {
                        device_id: DeviceId::dummy(),
                        state,
                        button: MouseButton::Left,
                    };
                    let action = caption_action(engine, &button);
                    if state == ElementState::Pressed {
                        result = action;
                    } else {
                        assert_eq!(action, None);
                    }
                    assert!(engine.route_window_input(&button, scale, 0.).handled);
                    assert_eq!(
                        engine.input.button(crate::input::MouseButton::Left).down,
                        state == ElementState::Pressed
                    );
                }
                assert_eq!(engine.input.mouse, glam::Vec2::new(x, y));
                result
            };
            assert_eq!(click(&mut engine, 400., 12.), None);
            engine.resources.insert(TitleBarDragArea::new(
                Rect::new(0., 0., 800. * scale, 34. * scale),
                &[
                    Rect::new(28. * scale, 0., 246. * scale, 34. * scale),
                    Rect::new(710. * scale, 0., 44. * scale, 34. * scale),
                ],
            ));
            assert_eq!(click(&mut engine, 400., 12.), Some(CaptionAction::Drag));
            for (x, y) in [(60., 12.), (730., 12.), (730., 12.), (400., 80.)] {
                assert_eq!(click(&mut engine, x, y), None);
            }
            engine.resources.remove::<TitleBarDragArea>();
            assert_eq!(click(&mut engine, 400., 12.), None);
        }
    }

    #[test]
    fn a_device_is_asked_for_until_there_is_one() {
        let start = Instant::now();
        let mut next = NextDevice::default();
        assert!(!next.is_due(start + Duration::from_secs(9)), "nothing was lost");
        let mut now = start;
        for wait in [250, 500, 1000, 2000, 2000, 2000] {
            next.failed(now);
            now += Duration::from_millis(wait);
            assert!(!next.is_due(now - Duration::from_millis(1)));
            assert!(next.is_due(now) && !next.is_due(now), "one try each time");
        }
        assert_eq!((next.found(), next.tries, next.at), (6, 0, None));
        next.failed(now);
        assert!(next.is_due(now + Duration::from_millis(250)), "the next loss begins from the start");
    }

    #[test]
    fn the_card_of_before_is_waited_for_but_not_forever() {
        let (card, other_way) = ((horizon_gpu::Backend::Dx12, 0x10de, 1), (horizon_gpu::Backend::Vulkan, 0x10de, 1));
        let mut next = NextDevice::default();
        assert!(next.accepts(card), "a start takes what there is");
        next.before = Some(card);
        assert!(next.accepts(card) && !next.accepts(other_way) && !next.accepts((horizon_gpu::Backend::Dx12, 0x1414, 0x8c)));
        for _ in 0..10 {
            assert!(!next.accepts(other_way));
            next.failed(Instant::now());
        }
        assert!(next.accepts(other_way));
        next.found();
        assert_eq!(next.before, None);
    }

    #[test]
    fn a_device_can_be_lost_on_purpose() {
        let trial = |after, failing| Some(LostDeviceTrial { after: Some(after), failing });
        assert_eq!(LostDeviceTrial::parse("8"), trial(8.0, 0));
        assert_eq!(LostDeviceTrial::parse("0.5x3"), trial(0.5, 3));
        assert_eq!([LostDeviceTrial::parse("x3"), LostDeviceTrial::parse("-1"), LostDeviceTrial::parse("8x")], [None; 3]);
        let mut trial = trial(8.0, 0).unwrap();
        assert!(!trial.is_due(7.9) && trial.is_due(8.1) && !trial.is_due(9.0));
    }

    #[test]
    fn surface_recovery_is_local_and_counts_only_distinct_losses() {
        let mut first = SurfaceRecovery::default();
        let mut second = SurfaceRecovery::default();
        assert!(!first.should_retry());
        first.lose(true);
        assert_eq!(first.losses, 0);
        first.lose(false);
        first.lose(false);
        assert_eq!(first.losses, 1);
        assert!(first.should_retry());
        first.failed("no compatible format".into());
        assert!(!second.should_retry());
        second.lose(false);
        assert!(second.should_retry());
        assert_eq!(second.failures, 0);
        first.clear_pending();
        assert!(!first.should_retry());
        assert_eq!(first.remaining_frames, 0);
        first.lose(false);
        assert_eq!(first.losses, 2);
        assert!(first.should_retry());
        assert_eq!(first.last_error.as_deref(), Some("no compatible format"));
    }

    #[test]
    fn surface_recovery_waits_thirty_paced_frames_after_each_failure() {
        for mode in [RunMode::Game, RunMode::Application] {
            let mut pacer = Pacer::new(mode);
            let mut now = Instant::now();
            let mut recovery = SurfaceRecovery::default();
            recovery.lose(false);
            for attempt in 1..=2 {
                assert!(recovery.should_retry());
                recovery.failed(format!("failed {attempt}"));
                assert_eq!(recovery.failures, attempt);
                for remaining in (0..30).rev() {
                    pacer.retry(now);
                    assert!(matches!(pacer.schedule(now, true, true), Wake::Idle));
                    let Wake::At(at) = pacer.schedule(now, true, false) else {
                        panic!("missing retry deadline");
                    };
                    assert!(at > now);
                    now = at;
                    assert!(matches!(pacer.schedule(now, true, false), Wake::Now));
                    pacer.begin_frame();
                    assert!(!recovery.should_retry());
                    assert_eq!(recovery.remaining_frames, remaining);
                }
            }
            assert!(recovery.should_retry());
            recovery.clear_pending();
            assert!(!recovery.should_retry());
            assert_eq!(recovery.losses, 1);
            assert_eq!(recovery.last_error.as_deref(), Some("failed 2"));
        }
    }

    #[test]
    fn demand_hold_is_measured_from_last_equal_or_higher_request() {
        use Demand::*;
        let mut p = Pacer::new(RunMode::Application);
        let t = Instant::now();
        let at = |ms| t + Duration::from_millis(ms);
        assert_eq!(p.settle(at(0), Streaming), Streaming);
        assert_eq!(p.settle(at(50), Interactive), Interactive);
        assert_eq!(p.settle(at(100), Interactive), Interactive);
        assert_eq!(p.settle(at(249), Streaming), Interactive);
        assert_eq!(p.settle(at(250), Streaming), Streaming);
        assert_eq!(p.schedule(at(251), true, true), Wake::Idle);
        assert_eq!(p.demand, Idle);
        assert_eq!(p.settle(at(252), Animating), Animating);
    }

    #[test]
    fn serious_thermal_cap_shortens_rate_during_hold_without_an_early_frame() {
        let mut p = Pacer::new(RunMode::Application);
        p.set_refresh_hz(Some(120.));
        let t = Instant::now();
        p.note_input(t);
        assert_eq!(p.schedule(t, true, false), Wake::Now);
        assert_eq!(p.last_rate, 120.);
        p.last_input = None; // Lower request is Streaming, not another input renewal.
        p.streaming = true;
        p.policy.thermal = ThermalLevel::Serious;
        let due = t + Duration::from_secs_f64(1. / 60.);
        assert_eq!(
            p.schedule(t + Duration::from_millis(1), true, false),
            Wake::At(due)
        );
        assert_eq!(p.demand, Demand::Interactive);
        assert_eq!(p.last_rate, 60.);
        assert_eq!(p.schedule(due, true, false), Wake::Now);
    }

    #[test]
    fn low_power_uses_current_policy_and_battery_alone_keeps_normal_input() {
        let t = Instant::now();
        for (low_power, window_ms) in [(false, 500), (true, 250)] {
            let mut p = Pacer::new(RunMode::Application);
            p.note_input(t);
            p.policy.battery = true;
            p.policy.low_power = low_power; // Can change after the input.
            let end = t + Duration::from_millis(window_ms);
            assert_eq!(
                p.schedule(end - Duration::from_millis(1), true, false),
                Wake::Now
            );
            assert_eq!(p.schedule(end, true, false), Wake::Idle);
        }
    }

    /// Vsync holds a game back only while its window is seen.
    #[test]
    fn a_game_behind_other_windows_keeps_to_the_refresh_rate() {
        let mut p = Pacer::new(RunMode::Game);
        p.set_refresh_hz(Some(100.));
        let (mut now, mut drawn) = (Instant::now(), 0);
        let start = now;
        let mut run = |p: &mut Pacer, ms: u64, takes: Duration, waits: bool| {
            let (end, before) = (now + Duration::from_millis(ms), drawn);
            while now < end {
                match p.schedule(now, false, false) {
                    Wake::At(at) => now = at,
                    _ => {
                        p.note_start(now, waits);
                        drawn += 1;
                        now += takes;
                    }
                }
            }
            drawn - before
        };
        // The display takes one frame every 10 ms.
        assert_eq!(run(&mut p, 2000, Duration::from_millis(10), true), 200);
        // Nobody does, and one is ready after a tenth of that.
        let hidden = run(&mut p, 10_000, Duration::from_millis(1), true);
        assert!((1000..1080).contains(&hidden), "{hidden} frames in 10 s");
        // It is seen again. After a second at the most the display holds it back, and then for good.
        run(&mut p, 2000, Duration::from_millis(10), true);
        assert!(p.alone_until.is_none());
        assert_eq!(run(&mut p, 3000, Duration::from_millis(10), true), 300);
        // A slow frame after which the display catches up with a few quick ones doesn't make it go alone.
        run(&mut p, 40, Duration::from_millis(40), true);
        run(&mut p, u64::from(Pacer::QUICK) - 2, Duration::from_millis(1), true);
        assert!(p.alone_until.is_none());
        // Without vsync it was asked for.
        assert_eq!(run(&mut p, 1000, Duration::from_millis(1), false), 1000);
        assert!(now > start);
    }

    #[test]
    fn scheduled_activity_does_not_turn_into_background_polling() {
        let t = Instant::now();
        let mut p = Pacer::new(RunMode::Application);
        p.set_refresh_hz(Some(120.));
        p.motion_active = true;
        assert_eq!(p.schedule(t, false, false), Wake::Now);
        assert_eq!(p.demand, Demand::Animating);
        let period = Duration::from_secs_f64(1. / 120.);
        assert_eq!(p.schedule(t, false, false), Wake::At(t + period));
        p.motion_active = false;
        assert_eq!(p.schedule(t + period, false, false), Wake::Idle);
        p.motion_active = true;
        assert_eq!(p.schedule(t + period, true, true), Wake::Idle);
    }

    #[test]
    fn one_shot_redraw_coalesces_and_dynamic_deadline_yields_to_fixed_cap() {
        let mut p = Pacer::new(RunMode::Application);
        let t = Instant::now();
        p.set_refresh_hz(Some(120.));
        p.policy.limit_hz = 30.;
        p.request_frame();
        p.request_frame();
        assert_eq!(p.schedule(t, true, false), Wake::Now);
        p.begin_frame();
        p.end_frame(t, &mut SceneCommands::default());
        assert_eq!(p.schedule(t, true, false), Wake::Idle);
        p.request_at(t + Duration::from_millis(2));
        assert_eq!(
            p.schedule(t, true, false),
            Wake::At(t + Duration::from_millis(2))
        );
        let due = t + Duration::from_secs_f64(1. / 30.);
        assert_eq!(
            p.schedule(t + Duration::from_millis(2), true, false),
            Wake::At(due)
        );
        assert_eq!(p.schedule(due, true, false), Wake::Now);
        p.begin_frame();
        assert_eq!(p.schedule(due, true, false), Wake::Idle);
    }
    #[test]
    fn future_deadline_can_raise_streaming_demand_but_never_spin_under_a_cap() {
        for delay in [2, 20] {
            let mut p = Pacer::new(RunMode::Application);
            let t = Instant::now();
            p.set_refresh_hz(Some(120.));
            p.policy.low_power = true;
            p.streaming = true;
            assert_eq!(p.schedule(t, true, false), Wake::Now);
            assert_eq!(p.last_rate, 15.);
            let alarm = t + Duration::from_millis(delay);
            p.request_at(alarm);
            assert_eq!(p.schedule(t, true, false), Wake::At(alarm));
            let earliest = t + Duration::from_secs_f64(1. / 60.);
            if alarm < earliest {
                assert_eq!(p.schedule(alarm, true, false), Wake::At(earliest));
                assert_eq!(p.schedule(earliest, true, false), Wake::Now);
            } else {
                assert_eq!(p.schedule(alarm, true, false), Wake::Now);
            }
            assert_eq!(p.last_rate, 60.);
        }
    }
    #[test]
    fn host_policy_touch_keyboard_is_separate_from_hardware_ime() {
        let mut commands = crate::SceneCommands::default();
        commands.set_ui_ime(true, false);
        assert!(super::window_ime_allowed(
            commands.ime.unwrap(),
            commands.soft_keyboard,
            false
        ));
        assert!(!super::window_ime_allowed(
            commands.ime.unwrap(),
            commands.soft_keyboard,
            true
        ));
        commands.set_ui_ime(true, true);
        assert!(super::window_ime_allowed(
            commands.ime.unwrap(),
            commands.soft_keyboard,
            true
        ));
        commands.set_ui_ime(false, true);
        assert!(!super::window_ime_allowed(
            commands.ime.unwrap(),
            commands.soft_keyboard,
            true
        ));
        commands.set_ime(true);
        assert_eq!(commands.soft_keyboard, None);
        assert!(super::window_ime_allowed(
            true,
            commands.soft_keyboard,
            true
        ));
    }

    use super::*;

    #[cfg(target_arch = "wasm32")]
    #[test]
    fn browser_callbacks_cannot_reach_a_suspended_or_replaced_canvas() {
        for event in [
            HostEvent::Visibility(7, true),
            HostEvent::Paste(7, String::new()),
            HostEvent::WebIme(7, crate::input::InputEvent::Text(String::new())),
            HostEvent::FileHover(7, true),
            HostEvent::FileData(7, String::new(), vec![]),
        ] {
            assert!(event.accepts_canvas(7, false));
            assert!(!event.accepts_canvas(7, true));
            assert!(!event.accepts_canvas(8, false));
        }
        assert!(HostEvent::Nudge.accepts_canvas(8, false));
    }

    #[test]
    fn host_policy_thermal_override_is_applied_to_pacing_only() {
        let mut engine = GameEngine::default();
        let mut pacer = Pacer::new(RunMode::Application);
        for thermal in [ThermalLevel::Critical, ThermalLevel::Nominal] {
            let reported = FramePolicy {
                thermal,
                ..Default::default()
            };
            engine.resources.insert(reported);
            pacer.sync_policy(&engine);
            let forced = crate::desktop::thermal_override().unwrap_or(thermal);
            assert_eq!(pacer.policy.thermal, forced);
            assert_eq!(engine.resources.get::<FramePolicy>().unwrap(), &reported);
            assert_eq!(
                Demand::Interactive.target_hz(120., pacer.policy),
                match forced {
                    ThermalLevel::Critical => 30.,
                    ThermalLevel::Serious => 60.,
                    _ => 120.,
                }
            );
        }
    }

    #[test]
    fn refresh_change_preserves_idle_and_rebases_active_deadlines() {
        let mut pacer = Pacer::new(RunMode::Application);
        let now = Instant::now();
        pacer.set_refresh_hz(Some(60.));
        assert_eq!(pacer.schedule(now, true, false), Wake::Idle);
        pacer.note_input(now);
        assert_eq!(pacer.schedule(now, true, false), Wake::Now);
        let next = now + Duration::from_secs_f64(1. / 60.);
        pacer.set_refresh_hz(Some(60.));
        assert_eq!(pacer.schedule(now, true, false), Wake::At(next));
        pacer.set_refresh_hz(Some(120.));
        let sooner = now + Duration::from_secs_f64(1. / 120.);
        assert_eq!(pacer.schedule(now, true, false), Wake::At(sooner));
        assert_eq!(pacer.schedule(sooner, true, true), Wake::Idle);
        pacer.set_refresh_hz(Some(240.));
        assert_eq!(pacer.schedule(sooner, true, true), Wake::Idle);
    }

    #[test]
    fn reference_refresh_and_power_divisors() {
        use Demand::*;
        use ThermalLevel::*;
        for (display, limit, want) in [
            (0., 0., 120.),
            (0., 30., 30.),
            (60., 120., 60.),
            (144., 60., 48.),
            (240., 30., 30.),
            (59.94, 0., 59.94),
        ] {
            assert_eq!(
                Interactive.target_hz(
                    display,
                    FramePolicy {
                        limit_hz: limit,
                        ..Default::default()
                    }
                ),
                want
            );
        }
        for (low_power, battery, thermal, want) in [
            (false, true, Nominal, [120., 15., 5.]),
            (false, false, Fair, [120., 30., 10.]),
            (true, false, Nominal, [60., 15., 5.]),
            (false, false, Serious, [60., 20., 5.]),
            (true, false, Serious, [60., 15., 5.]),
            (false, false, Critical, [30., 10., 5.]),
            (true, true, Critical, [30., 10., 5.]),
        ] {
            let policy = FramePolicy {
                low_power,
                battery,
                thermal,
                ..Default::default()
            };
            assert_eq!(Animating.target_hz(120., policy), want[0]);
            assert_eq!(
                [Interactive, Streaming, UnfocusedStreaming].map(|d| d.target_hz(120., policy)),
                want
            );
        }
        for (demand, hz, expected) in [
            (Interactive, 120., 120.),
            (Animating, 120., 120.),
            (Streaming, 120., 30.),
            (UnfocusedStreaming, 120., 10.),
            (Idle, 120., 0.),
            (Streaming, 60., 30.),
            (UnfocusedStreaming, 60., 10.),
            (Animating, 240., 240.),
        ] {
            assert_eq!(demand.target_hz(hz, FramePolicy::default()), expected);
        }
        assert_eq!(Streaming.target_hz(144., FramePolicy::default()), 28.8);
        assert_eq!(
            UnfocusedStreaming.target_hz(144., FramePolicy::default()),
            9.6
        );
    }

    #[cfg(feature = "gamepad")]
    #[test]
    fn unavailable_gamepad_neither_requires_a_device_nor_keeps_a_window_awake() {
        let mut host = GamepadHost {
            poller: None,
            next: None,
            polled: None,
            pending: false,
            seen: Vec::new(),
            scratch: Vec::new(),
        };
        let mut input = crate::input::InputState::default();
        let now = Instant::now();
        host.poll(&mut input, now);
        assert_eq!(host.watch(now, &mut input), (false, None));
        assert!(host.polled.is_none());
    }

    #[test]
    fn streaming_release_and_hidden_demand() {
        let mut p = Pacer::new(RunMode::Application);
        let mut c = SceneCommands::default();
        let t = Instant::now();
        assert_eq!(p.schedule(t, true, false), Wake::Idle);
        c.set_streaming(true);
        p.end_frame(t, &mut c);
        let later = t + Duration::from_secs(600);
        assert_eq!(p.schedule(later, true, false), Wake::Now);
        c.set_streaming(false);
        p.end_frame(later, &mut c);
        assert_ne!(
            p.schedule(later + Duration::from_millis(149), true, false),
            Wake::Idle
        );
        assert_eq!(
            p.schedule(later + Duration::from_millis(150), true, false),
            Wake::Idle
        );
        p.note_input(later);
        assert_eq!(p.schedule(later, true, true), Wake::Idle);
        assert_eq!(p.schedule(later, true, false), Wake::Now);
    }

    #[test]
    #[cfg(not(target_arch = "wasm32"))]
    fn a_window_beside_the_one_in_use_draws_a_whole_part_of_the_refresh_rate() {
        for (display, most) in [(60., 60.), (75., 75.), (120., 60.), (144., 72.), (165., 82.5), (240., 60.)] {
            assert_eq!(beside_hz(Some(display)), most);
        }
        let t = Instant::now();
        for (beside, rate) in [(true, 82.5), (false, 165.)] {
            let mut p = Pacer::new(RunMode::Application);
            p.set_refresh_hz(Some(165.));
            p.set_beside(beside);
            p.note_input(t);
            assert_eq!(p.schedule(t, true, false), Wake::Now);
            assert_eq!(p.schedule(t, true, false), Wake::At(t + Duration::from_secs_f64(1. / rate)));
        }
    }

    #[test]
    fn retry_waits_even_in_game_mode_and_smooth_input_expires() {
        let t = Instant::now();
        let mut p = Pacer::new(RunMode::Game);
        p.retry(t);
        assert_eq!(p.schedule(t, true, false), Wake::At(t + p.refresh_period()));
        p.begin_frame();
        p.policy.limit_hz = 60.;
        p.set_refresh_hz(Some(144.));
        assert_eq!(p.schedule(t, true, false), Wake::Now);
        assert_eq!(
            p.schedule(t, true, false),
            Wake::At(t + Duration::from_secs_f64(1. / 48.))
        );
        let mut p = Pacer::new(RunMode::Application);
        let mut c = SceneCommands::default();
        c.request_smooth();
        p.end_frame(t, &mut c);
        assert_eq!(p.schedule(t, true, false), Wake::Now);
        assert_eq!(p.schedule(t + Pacer::SMOOTH_LEASE, true, false), Wake::Idle);
        p.note_input(t);
        assert_eq!(p.schedule(t + Pacer::INPUT_LEASE, true, false), Wake::Idle);
    }
    #[test]
    fn constrained_deadlines_and_uncapped_leases_respect_the_grid() {
        let mut p = Pacer::new(RunMode::Application);
        let t = Instant::now();
        p.policy.limit_hz = 30.;
        p.set_refresh_hz(Some(60.));
        p.deadline = Some(t);
        assert_eq!(p.schedule(t, true, false), Wake::Now);
        p.begin_frame();
        assert_eq!(p.schedule(t, true, false), Wake::Idle);
        p.deadline = Some(t);
        let next = Wake::At(t + Duration::from_secs_f64(1. / 30.));
        assert_eq!(p.schedule(t, true, false), next);
        p.uncapped_until = Some(t + Duration::from_millis(50));
        assert_eq!(p.schedule(t, true, false), next);
    }
    #[test]
    fn urgent_application_deadlines_shorten_a_wake_and_expire_after_one_frame() {
        let t = Instant::now();
        let mut p = Pacer::new(RunMode::Application);
        let mut c = SceneCommands::default();
        c.request_redraw_after(Duration::from_secs(8));
        c.request_redraw_after(Duration::from_secs(2));
        p.end_frame(t, &mut c);
        p.request_at(t + Duration::from_secs(4));
        let due = t + Duration::from_secs(2);
        assert_eq!(p.schedule(t, false, false), Wake::At(due));
        assert_eq!(p.schedule(due, false, true), Wake::Idle);
        assert_eq!(p.schedule(due, true, false), Wake::Now);
        p.begin_frame();
        p.end_frame(due, &mut c);
        assert_eq!(p.schedule(due, true, false), Wake::Idle);
    }
    #[test]
    fn detached_submissions_count_only_success_and_keep_the_last_frame_on_loss() {
        let mut e = GameEngine::new(Default::default());
        let extent = [320, 200];
        e.resources.insert(SurfaceStatus {
            state: SurfaceState::Detached,
            device_id: 7,
            extent,
            offscreen_frames: 0,
            last_device_loss: None,
            last_request: 1,
            error: None,
        });
        publish_submission(&mut e, extent, &Ok(false), || unreachable!());
        assert!(!e.resources.contains::<SubmittedFrame2D>());
        for _ in 0..5 {
            publish_submission(&mut e, extent, &Ok(true), || {
                (
                    Pipeline2DStats {
                        output_extent: extent,
                        ..Default::default()
                    },
                    None,
                )
            });
        }
        publish_submission(
            &mut e,
            extent,
            &Err(RunError::DeviceLost("lost".into())),
            || unreachable!(),
        );
        let frame = e.resources.get::<SubmittedFrame2D>().unwrap();
        assert_eq!(
            (frame.frame_id, frame.device_id, frame.offscreen),
            (5, 7, true)
        );
        assert_eq!(frame.stats.output_extent, extent);
        let status = e.resources.get::<SurfaceStatus>().unwrap();
        assert_eq!(status.offscreen_frames, 5);
        assert_eq!(status.last_device_loss, Some((7, "lost".into())));
        assert_eq!(status.state, SurfaceState::DeviceLost);
    }
    #[test]
    fn dpi_and_window_requests_keep_units_and_order() {
        let r = crate::core::Rect::new(10., -2., 0., 13.);
        assert_eq!(
            ime_pixels(r, r, 1.5),
            (PhysicalPosition::new(15, -3), PhysicalSize::new(1, 20))
        );
        let mut c = SceneCommands::default();
        let a = c.surface(SurfaceCommand::Detach);
        let b = c.surface(SurfaceCommand::ResizeDetached([320, 200]));
        let d = c.surface(SurfaceCommand::Reattach);
        assert_eq!(
            c.surface_requests.iter().map(|v| v.0).collect::<Vec<_>>(),
            [a, b, d]
        );
        assert_eq!(c.frames_requested, 2);
    }
    #[test]
    fn client_size_tracks_the_window_independently_of_render_targets() {
        use crate::{ResizeResult, WindowSize};
        let mut c = SceneCommands::default();
        let first = c.request_inner_size(WindowSize::Logical([200, 100]));
        let second = c.request_inner_size(WindowSize::Physical([300, 150]));
        assert!(second > first);
        assert_eq!(
            c.size_request,
            Some((second, WindowSize::Physical([300, 150])))
        );
        c.window_status.last_request = second;
        c.expected_size = Some([300, 150]);
        c.observe_size([300, 150], 1.5);
        assert_eq!(c.window_size().logical, [200., 100.]);
        assert_eq!(c.window_size().result, ResizeResult::Observed);
        c.expected_size = Some([10, 10]);
        c.observe_size([100, 100], 2.);
        assert_eq!(c.window_size().result, ResizeResult::Constrained);
    }

    #[test]
    fn allocation_probe_executes_once_and_reports_availability() {
        let mut buffer = Vec::new();
        let counts =
            crate::measure_thread_allocations(|| buffer.push(std::hint::black_box(42_u32)));
        assert_eq!(buffer, [42]);
        if cfg!(all(
            feature = "allocation-counts",
            not(target_arch = "wasm32")
        )) {
            let counts = counts.unwrap();
            assert!(counts.count >= 1 && counts.bytes >= 4);
        } else {
            assert_eq!(counts, None);
        }
    }
    #[test]
    fn host_diagnostics_close_once_and_preserve_real_counters() {
        let d = Arc::new(EngineDiagnostics::new(60.));
        d.frames.set_enabled(true);
        d.frames.begin_frame();
        {
            let _open = OpenFrame(d.clone());
            d.supply_counters(FrameCounters {
                draw_calls: 8,
                ..Default::default()
            });
        }
        let s = d.snapshot();
        assert_eq!(s.frames, 1);
        assert_eq!(s.counters.unwrap().draw_calls, 8);
    }
}

#[cfg(test)]
mod size_tests {
    /// Each window moves its presenter a few times while it opens, and all of these copies lie on the stack at once. With a
    /// presenter of 47 KB Hex needed more than the 1 MB of its main thread and ended right after its start.
    #[test]
    fn a_window_fits_on_the_stack_a_few_times() {
        assert!(size_of::<super::Presenter>() < 12 << 10, "{}", size_of::<super::Presenter>());
        assert!(size_of::<crate::secondary::SecondaryWindow>() < 28 << 10, "{}", size_of::<crate::secondary::SecondaryWindow>());
    }
}

#[cfg(test)]
mod start_tests {
    use super::StartWatch;
    use std::time::{Duration, Instant};

    #[test]
    fn only_the_time_after_the_window_opened_counts_as_not_answering() {
        let (began, mut watch) = (Instant::now(), StartWatch::default());
        let at = |ms| began + Duration::from_millis(ms);
        let ms = Duration::from_millis;

        // The device and the first frame are made in one turn, and the window opens near its end.
        watch.wakes(at(0));
        watch.opened(at(900));
        watch.waits(at(920));
        assert_eq!((watch.longest, watch.noticed), ((ms(20), ms(0)), 0));

        watch.wakes(at(1_000));
        watch.waits(at(1_070));
        assert_eq!((watch.longest, watch.noticed), ((ms(70), ms(100)), 1));

        // Asleep is not busy, and the watch ends some time after the start.
        watch.wakes(at(20_000));
        watch.waits(at(20_001));
        assert!(watch.done);
        watch.wakes(at(21_000));
        watch.waits(at(22_000));
        assert_eq!((watch.longest, watch.noticed), ((ms(70), ms(100)), 1));
    }

    #[test]
    fn a_window_that_never_opened_is_not_watched() {
        let (began, mut watch) = (Instant::now(), StartWatch::default());
        watch.wakes(began);
        watch.waits(began + Duration::from_secs(60));
        watch.finish();
        assert_eq!((watch.longest.0, watch.done), (Duration::ZERO, false));
    }
}

#[cfg(test)]
mod rest_tests {
    use super::RestWatch;
    use std::time::{Duration, Instant};

    /// The turns of a loop that runs every `ms`, as they are told over three seconds.
    fn told(ms: u64, mut busy: impl FnMut(u64) -> bool) -> Vec<u32> {
        let (began, mut rest) = (Instant::now(), RestWatch::default());
        let turn = |n| {
            if busy(n) {
                rest.busy();
            }
            rest.turn(began + Duration::from_millis(n * ms))
        };
        (0..3_000 / ms).filter_map(turn).collect()
    }

    #[test]
    fn a_loop_that_turns_for_nothing_is_told_and_one_at_rest_or_at_work_is_not() {
        let told_of = told(2, |_| false);
        assert!(!told_of.is_empty() && told_of.iter().all(|turns| *turns > 400));
        // A blinking caret and a look at the files now and then.
        assert!(told(250, |_| false).is_empty());
        // Every tenth turn draws a frame or takes a key.
        assert!(told(2, |n| n % 10 == 0).is_empty());
    }
}
#[cfg(test)]
mod display_tests {
    use super::SeenDisplay;
    use std::time::{Duration, Instant};

    #[test]
    fn another_resolution_under_a_window_is_noticed_once() {
        let (began, mut seen) = (Instant::now(), SeenDisplay::default());
        assert!(seen.is_due(began) && !seen.is_due(began + Duration::from_secs(1)));
        assert!(seen.is_due(began + Duration::from_secs(3)));

        let (wide, small) = ([2560, 1440], [1920, 1080]);
        assert!(!seen.outgrown(wide, wide));
        assert!(seen.outgrown(small, wide), "the monitor got smaller under the window");
        assert!(!seen.outgrown(small, wide), "it has been said");
        assert!(!seen.outgrown(wide, wide), "the window came along by itself");
    }
}
#[cfg(test)]
mod event_clock_tests {
    use super::{Duration, Instant, Looks, Pacer, RunMode, SceneCommands, Wake, event_clock, frame_elapsed};

    #[test]
    fn event_timestamps_keep_idle_time_and_never_decrease() {
        let mut last = event_clock();
        assert!(last > 0.0);
        std::thread::sleep(std::time::Duration::from_millis(120));
        let after = event_clock();
        assert!(after - last >= 0.11, "idle time was lost: {}", after - last);
        for _ in 0..1000 {
            let now = event_clock();
            assert!(now >= last);
            last = now;
        }
    }

    #[test]
    fn only_the_first_frame_after_a_sleep_is_shortened() {
        let mode = RunMode::Application;
        assert_eq!(frame_elapsed(mode, true, None, 3.0), 1.0 / 60.0);
        // Ten frames a second while frames are asked for is real time.
        assert_eq!(frame_elapsed(mode, false, None, 0.1), 0.1);
        assert_eq!(frame_elapsed(mode, false, None, 2.0), 0.25);
        assert_eq!(frame_elapsed(RunMode::Game, false, None, 2.0), 2.0);
    }

    #[test]
    fn a_frame_that_was_asked_for_after_a_time_counts_all_of_it() {
        let mode = RunMode::Application;
        assert_eq!(frame_elapsed(mode, true, Some(0.53), 0.54), 0.54);
        // The computer slept for an hour in between.
        assert_eq!(frame_elapsed(mode, true, Some(0.53), 3600.0), 0.78);
    }

    #[test]
    fn a_window_at_rest_looks_less_often_when_a_look_takes_long() {
        let config = crate::EngineConfig { look_every: Some(Duration::from_millis(500)), ..crate::EngineConfig::default() };
        let began = Instant::now();
        assert_eq!(Looks::new(&config).next(Some(began)), None, "a game draws all the time");
        let mut looks = Looks::new(&config.application());
        assert_eq!(looks.next(None), None, "nothing was drawn yet");
        assert_eq!(looks.next(Some(began)), Some(began + Duration::from_millis(500)));
        for (took, waits) in [(100, 500), (2_000, 2_000), (40_000, 5_000)] {
            looks.took(began, Duration::from_micros(took));
            assert_eq!(looks.next(Some(began)), Some(began + Duration::from_millis(waits)));
        }
        assert_eq!(Looks::new(&crate::EngineConfig::default().application()).next(Some(began)), None, "nobody wants it");
    }

    #[test]
    fn a_caret_wakes_a_window_once_for_each_blink() {
        const BLINK: f32 = 0.53;
        let mut pacer = Pacer::new(RunMode::Application);
        let (mut now, mut shown, mut blink, mut flips) = (Instant::now(), 0, 0.0, 0);
        let mut last = now;
        while flips < 4 {
            let slept = pacer.take_slept();
            let waited = pacer.waited(last, now);
            blink += frame_elapsed(pacer.mode(), slept, waited, now.duration_since(last).as_secs_f32());
            last = now;
            pacer.begin_frame();
            shown += 1;
            if blink >= BLINK {
                (blink, flips) = (0.0, flips + 1);
            }
            let mut commands = SceneCommands::default();
            commands.request_redraw_after(Duration::from_secs_f32(BLINK - blink));
            pacer.end_frame(now, &mut commands);
            now = match pacer.schedule(now, true, false) {
                Wake::At(at) => at + Duration::from_millis(1),
                wake => panic!("a caret alone lets the window sleep, not {wake:?}"),
            };
        }
        assert!(shown <= 6, "{shown} frames for 4 blinks");
    }
}
