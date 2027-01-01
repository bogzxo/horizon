use super::*;
use parking_lot::RwLock;
use raw_window_handle::{HasDisplayHandle, HasWindowHandle};
use std::{
    marker::PhantomData,
    sync::atomic::{AtomicBool, AtomicU32, Ordering},
    time::Duration,
};

#[derive(Debug, thiserror::Error)]
#[error("{0}")]
pub struct CreateSurfaceError(String);

/// An owned window handle keeps the native window alive through the final fence.
pub struct Surface<'window> {
    swaps: Vec<Arc<Swap>>,
    active: Mutex<Option<Arc<Swap>>>,
    lifetime: PhantomData<&'window ()>,
}

impl fmt::Debug for Surface<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Surface").field("drivers", &self.swaps.len()).finish()
    }
}

struct Configured {
    ctx: Arc<Context>,
    runtime: Weak<Runtime>,
    config: SurfaceConfiguration,
}

pub(super) struct Swap {
    pub(super) raw: Box<dyn driver::DynSurface>,
    driver: Arc<Driver>,
    configured: Mutex<Option<Configured>>,
    acquired: AtomicBool,
    failure: Mutex<Option<driver::SurfaceError>>,
    _window: Arc<dyn Send + Sync>,
}

impl Drop for Swap {
    fn drop(&mut self) {
        if let Some(config) = self.configured.get_mut().take() {
            // SAFETY: no live image or view remains. Presentation may still
            // be outstanding after the rendering fence signalled.
            unsafe {
                let _ = config.ctx.queue.wait_for_idle();
                self.raw.unconfigure(&*config.ctx.device);
            }
        }
    }
}

pub(super) struct Lease {
    pub raw: RwLock<Option<Box<dyn driver::DynSurfaceTexture>>>,
    swap: Arc<Swap>,
}
impl Lease {
    pub fn live(&self) -> bool {
        self.raw.read().is_some()
    }
    fn discard(&self) {
        let raw = self.raw.write().take();
        if let Some(image) = raw {
            // SAFETY: take transfers the unique acquired image back to its surface.
            unsafe {
                self.swap.raw.discard_texture(image);
            }
            self.swap.acquired.store(false, Ordering::Release);
        }
    }
}
impl Drop for Lease {
    fn drop(&mut self) {
        self.discard();
    }
}

#[derive(Debug)]
pub struct SurfaceTexture {
    pub texture: Texture,
}

#[derive(Debug)]
pub enum CurrentSurfaceTexture {
    Success(SurfaceTexture),
    Suboptimal(SurfaceTexture),
    Timeout,
    Occluded,
    Outdated,
    Lost,
    Validation,
}

impl Instance {
    pub fn create_surface<W: HasDisplayHandle + HasWindowHandle + Send + Sync + 'static>(
        &self,
        window: W,
    ) -> Result<Surface<'static>, CreateSurfaceError> {
        let window = Arc::new(window);
        let display = window.display_handle().map_err(|e| CreateSurfaceError(e.to_string()))?.as_raw();
        let handle = window.window_handle().map_err(|e| CreateSurfaceError(e.to_string()))?.as_raw();
        let mut swaps = Vec::new();
        let mut errors = self.0.errors.clone();
        for d in &self.0.drivers {
            // SAFETY: both handles come from the same window, which each swap
            // holds until after its native surface is destroyed.
            match unsafe { d.raw.create_surface(display, handle) } {
                Ok(raw) => swaps.push(Arc::new(Swap {
                    raw,
                    driver: d.clone(),
                    configured: Mutex::new(None),
                    acquired: AtomicBool::new(false),
                    failure: Mutex::new(None),
                    _window: window.clone(),
                })),
                Err(err) => errors.push(err.to_string()),
            }
        }
        if swaps.is_empty() {
            return Err(CreateSurfaceError(errors.join(", ")));
        }
        Ok(Surface { swaps, active: Mutex::new(None), lifetime: PhantomData })
    }
}

fn color_space(format: TextureFormat, spaces: types::SurfaceColorSpaces) -> Option<SurfaceColorSpace> {
    use types::SurfaceColorSpaces as Spaces;
    if format == TextureFormat::Rgba16Float && spaces.contains(Spaces::EXTENDED_SRGB_LINEAR) {
        Some(SurfaceColorSpace::ExtendedSrgbLinear)
    } else {
        spaces.contains(Spaces::SRGB).then_some(SurfaceColorSpace::Srgb)
    }
}

impl Surface<'_> {
    fn for_adapter(&self, adapter: &Adapter) -> Option<&Arc<Swap>> {
        self.swaps.iter().find(|s| Arc::ptr_eq(&s.driver, &adapter.0.driver))
    }

    pub(super) fn support(&self, adapter: &Adapter) -> Option<driver::SurfaceCapabilities> {
        let swap = self.for_adapter(adapter)?;
        // SAFETY: the adapter and surface come from the same instance.
        unsafe { adapter.0.raw.adapter.surface_capabilities(&*swap.raw) }
    }
    pub fn display_hdr_info(&self, adapter: &Adapter) -> DisplayHdrInfo {
        self.for_adapter(adapter)
            .and_then(|swap| {
                // SAFETY: as in support, this is a read-only query on a live surface.
                unsafe { adapter.0.raw.adapter.surface_display_hdr_info(&*swap.raw) }
            })
            .unwrap_or_default()
    }
    pub fn get_capabilities(&self, adapter: &Adapter) -> SurfaceCapabilities {
        let Some(caps) = self.support(adapter) else {
            return SurfaceCapabilities::default();
        };
        let mut usages = TextureUsages::RENDER_ATTACHMENT;
        usages.set(TextureUsages::COPY_SRC, caps.usage.contains(Tu::COPY_SRC));
        usages.set(TextureUsages::COPY_DST, caps.usage.contains(Tu::COPY_DST));
        usages.set(TextureUsages::TEXTURE_BINDING, caps.usage.contains(Tu::RESOURCE));
        let formats =
            caps.formats.iter().filter_map(|f| color_space(f.format, f.color_spaces).map(|_| f.format)).collect();
        SurfaceCapabilities {
            formats,
            format_capabilities: caps.formats,
            usages,
            present_modes: caps.present_modes,
            alpha_modes: caps.composite_alpha_modes,
        }
    }
    pub fn get_default_config(&self, adapter: &Adapter, width: u32, height: u32) -> Option<SurfaceConfiguration> {
        let caps = self.get_capabilities(adapter);
        Some(SurfaceConfiguration {
            width,
            height,
            usage: TextureUsages::RENDER_ATTACHMENT,
            format: *caps.formats.first()?,
            color_space: SurfaceColorSpace::Auto,
            present_mode: *caps.present_modes.first()?,
            desired_maximum_frame_latency: 2,
            alpha_mode: CompositeAlphaMode::Auto,
            view_formats: Vec::new(),
        })
    }
    pub fn configure(&self, device: &Device, config: &SurfaceConfiguration) {
        let ctx = &device.0.ctx;
        let swap = self.for_adapter(&ctx.adapter).expect("surface for another adapter");
        let caps = self.support(&ctx.adapter).expect("unsupported window");
        let mut active = self.active.lock();
        if let Some(previous) = active.as_ref() {
            let mut old = previous.configured.lock();
            if let Some(config) = old.as_ref() {
                assert!(!previous.acquired.load(Ordering::Acquire), "cannot resize an acquired frame");
                if let Some(runtime) = config.runtime.upgrade() {
                    let _ = runtime.poll(PollType::wait_indefinitely());
                }
                // SAFETY: reconfiguration is serialized with acquisition and all images were returned.
                unsafe {
                    let _ = config.ctx.queue.wait_for_idle();
                    if !Arc::ptr_eq(previous, swap) || !Arc::ptr_eq(&config.ctx, ctx) {
                        previous.raw.unconfigure(&*config.ctx.device);
                        *old = None;
                    }
                }
            }
        }
        let format = config.format;
        let spaces = caps.formats.iter().find(|f| f.format == format).expect("surface format").color_spaces;
        let color_space = match config.color_space {
            SurfaceColorSpace::Auto => color_space(format, spaces).expect("surface color space"),
            specific => {
                assert!(spaces.contains(specific.to_color_spaces().unwrap()));
                specific
            }
        };
        let alpha = match config.alpha_mode {
            CompositeAlphaMode::Auto => caps.composite_alpha_modes[0],
            other => other,
        };
        let present = match config.present_mode {
            PresentMode::AutoVsync => PresentMode::Fifo,
            PresentMode::AutoNoVsync => [PresentMode::Immediate, PresentMode::Mailbox, PresentMode::Fifo]
                .into_iter()
                .find(|m| caps.present_modes.contains(m))
                .unwrap(),
            mode => mode,
        };
        assert!(caps.present_modes.contains(&present) && caps.composite_alpha_modes.contains(&alpha));
        let range = caps.maximum_frame_latency;
        let usage = texture_flags(config.usage, format);
        assert!(caps.usage.contains(usage) && config.width > 0 && config.height > 0);
        let native = driver::SurfaceConfiguration {
            maximum_frame_latency: config.desired_maximum_frame_latency.clamp(*range.start(), *range.end()),
            present_mode: present,
            composite_alpha_mode: alpha,
            format,
            color_space,
            usage,
            extent: Extent3d { width: config.width, height: config.height, depth_or_array_layers: 1 },
            view_formats: config.view_formats.iter().copied().filter(|f| *f != format).collect(),
        };
        #[cfg(horizon_streamline)]
        if let Some(session) = &ctx.video.session {
            session.lock().hook(swap);
        }
        // SAFETY: no drawable is borrowed, the driver matches and the format
        // and presentation modes were resolved against this surface.
        let result = unsafe { swap.raw.configure(&*ctx.device, &native) };
        *swap.failure.lock() = result.err();
        *swap.configured.lock() =
            Some(Configured { ctx: ctx.clone(), runtime: Arc::downgrade(&device.0), config: config.clone() });
        *active = Some(swap.clone());
    }

    /// Whether this particular surface owns the vendor presentation hooks.
    /// Secondary viewports remain on the ordinary swap chain.
    pub fn has_generation_proxy(&self) -> bool {
        #[cfg(horizon_streamline)]
        if let Some(swap) = self.active.lock().as_ref()
            && let Some(config) = &*swap.configured.lock()
            && let Some(session) = &config.ctx.video.session
        {
            return session.lock().primary().ptr_eq(&Arc::downgrade(swap));
        }
        false
    }

    pub fn get_current_texture(&self) -> CurrentSurfaceTexture {
        use CurrentSurfaceTexture as Status;
        let active = self.active.lock();
        let Some(swap) = active.as_ref() else {
            return Status::Validation;
        };
        let configured = swap.configured.lock();
        let Some(config) = configured.as_ref() else {
            return Status::Lost;
        };
        if let Some(err) = swap.failure.lock().take() {
            return status(&config.ctx, err);
        }
        if swap.acquired.swap(true, Ordering::AcqRel) {
            return Status::Validation;
        }
        // SAFETY: only one image is acquired at a time from a configured
        // surface. The device's submission fence survives the image.
        let item = unsafe { swap.raw.acquire_texture(Some(Duration::from_secs(1)), config.ctx.fence()) };
        let acquired = match item {
            Ok(item) => item,
            Err(err) => {
                swap.acquired.store(false, Ordering::Release);
                return status(&config.ctx, err);
            }
        };
        let desc = &config.config;
        let lease = Arc::new(Lease { raw: RwLock::new(Some(acquired.texture)), swap: swap.clone() });
        let frame = SurfaceTexture {
            texture: Texture(Arc::new(Image {
                storage: Storage::Surface(lease),
                ctx: config.ctx.clone(),
                size: Extent3d { width: desc.width, height: desc.height, depth_or_array_layers: 1 },
                dimension: TextureDimension::D2,
                format: desc.format,
                mips: 1,
                layers: 1,
                samples: 1,
                usage: desc.usage,
                view_formats: desc.view_formats.clone(),
                states: smallvec::smallvec![AtomicU32::new(Tu::UNINITIALIZED.bits())],
            })),
        };
        if acquired.suboptimal { Status::Suboptimal(frame) } else { Status::Success(frame) }
    }
}

fn status(ctx: &Context, error: driver::SurfaceError) -> CurrentSurfaceTexture {
    use CurrentSurfaceTexture as Status;
    match error {
        driver::SurfaceError::Timeout => Status::Timeout,
        driver::SurfaceError::Occluded => Status::Occluded,
        driver::SurfaceError::Outdated => Status::Outdated,
        driver::SurfaceError::Device(error) => {
            ctx.errors.driver(error);
            Status::Lost
        }
        _ => Status::Lost,
    }
}

impl Queue {
    pub fn present(&self, frame: SurfaceTexture) {
        self.present_after(frame, Duration::ZERO);
    }

    /// On Metal the compositor keeps the preceding drawable visible for at
    /// least this interval. Other drivers use their ordinary present policy.
    pub fn present_after(&self, frame: SurfaceTexture, _minimum: Duration) {
        let image = &frame.texture.0;
        let Storage::Surface(lease) = &image.storage else { unreachable!() };
        self.0.ctx.check(&image.ctx);
        let mut queue = self.0.state.lock();
        let raw = lease.raw.write().take().expect("an image can be presented only once");
        #[cfg(target_vendor = "apple")]
        let raw = {
            let mut raw = raw;
            if !_minimum.is_zero()
                && let Some(drawable) = raw.as_any_mut().downcast_mut::<driver::metal::SurfaceTexture>()
            {
                drawable.set_minimum_duration(_minimum.as_secs_f64());
            }
            raw
        };
        // SAFETY: submit transitioned this acquired image to PRESENT on this
        // queue. The exclusive lease prevents recording work after present.
        let result = unsafe { self.0.ctx.queue.present(&*lease.swap.raw, raw, &[]) };
        queue.until_present.complete(&lease.swap);
        lease.swap.acquired.store(false, Ordering::Release);
        if let Err(e) = result {
            *lease.swap.failure.lock() = Some(e);
        }
    }
}
