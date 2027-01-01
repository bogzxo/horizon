use super::*;

handle!(Device, Runtime);
handle!(Queue, Runtime);

/// Resources only retain this portion of the device. The queue is destroyed
/// before the device, which in turn is destroyed before the adapter.
pub(super) struct Context {
    pub video: Video,
    #[cfg(target_vendor = "apple")]
    pub metal_fx: std::sync::OnceLock<MetalFxSupport>,
    fence: Option<Box<dyn driver::DynFence>>,
    pub zeros: std::sync::OnceLock<Box<dyn driver::DynBuffer>>,
    pub queue: Box<dyn driver::DynQueue>,
    pub device: Box<dyn driver::DynDevice>,
    pub adapter: Adapter,
    pub features: Features,
    pub limits: Limits,
    pub errors: Errors,
    pub ordered_buffers: Bu,
    pub ordered_textures: Tu,
    pub rates: Option<ShadingRateSupport>,
}

impl Context {
    pub fn fence(&self) -> &dyn driver::DynFence {
        self.fence.as_deref().unwrap()
    }
    pub fn check(&self, owner: &Arc<Self>) {
        assert!(std::ptr::eq(self, &**owner), "GPU resources from different devices");
    }
}

impl Drop for Context {
    fn drop(&mut self) {
        // SAFETY: the last owner has gone. Runtime::drop drained the queue.
        unsafe {
            if let Some(buffer) = self.zeros.take() {
                self.device.destroy_buffer(buffer);
            }
            self.device.destroy_fence(self.fence.take().unwrap());
        }
    }
}

pub(super) struct Runtime {
    pub state: Mutex<Timeline>,
    pub ctx: Arc<Context>,
}

/// Supported single-sample raster rates. Compute dispatches are unaffected.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ShadingRateSupport {
    /// Side of an image tile in pixels, when rate attachments are supported.
    pub image_tile: Option<u32>,
}

impl ShadingRateSupport {
    fn query(device: &dyn driver::DynDevice) -> Option<Self> {
        #[cfg(windows)]
        if let Some(raw) = device.as_any().downcast_ref::<driver::dx12::Device>() {
            return raw.shading_rate_tile().map(|side| Self { image_tile: (side != 0).then_some(side) });
        }
        let _ = device;
        None
    }
}

/// Fragment footprint. Do not use coarse rates for IDs, coverage or velocity.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ShadingRate {
    #[default]
    Full,
    Wide,
    Tall,
    Quad,
}

impl ShadingRate {
    pub fn pixels(self) -> [u32; 2] {
        match self {
            Self::Full => [1, 1],
            Self::Wide => [2, 1],
            Self::Tall => [1, 2],
            Self::Quad => [2, 2],
        }
    }
}

impl Device {
    pub fn shading_rates(&self) -> Option<ShadingRateSupport> {
        self.0.ctx.rates
    }

    pub(super) fn open(
        adapter: Adapter,
        raw: driver::DynOpenDevice,
        desc: &DeviceDescriptor<'_>,
    ) -> Result<(Device, Queue), RequestDeviceError> {
        // SAFETY: a new fence belongs to the just-created device.
        let fence = unsafe { raw.device.create_fence() }.map_err(|e| RequestDeviceError(e.to_string()))?;
        let ctx = Arc::new(Context {
            video: Video::attach(&adapter, &*raw.device),
            #[cfg(target_vendor = "apple")]
            metal_fx: std::sync::OnceLock::new(),
            rates: ShadingRateSupport::query(&*raw.device),
            fence: Some(fence),
            zeros: Default::default(),
            queue: raw.queue,
            device: raw.device,
            ordered_buffers: adapter.0.raw.adapter.get_ordered_buffer_usages(),
            ordered_textures: adapter.0.raw.adapter.get_ordered_texture_usages(),
            adapter,
            features: desc.required_features,
            limits: desc.required_limits.clone(),
            errors: Errors::default(),
        });
        let runtime = Arc::new(Runtime { state: Mutex::default(), ctx });
        Ok((Self(runtime.clone()), Queue(runtime)))
    }
    pub fn features(&self) -> Features {
        self.0.ctx.features
    }
    pub fn limits(&self) -> Limits {
        self.0.ctx.limits.clone()
    }
    pub fn adapter_info(&self) -> AdapterInfo {
        self.0.ctx.adapter.get_info()
    }
    pub fn generate_allocator_report(&self) -> Option<AllocatorReport> {
        self.0.ctx.device.generate_allocator_report()
    }
    pub fn poll(&self, how: PollType) -> Result<PollStatus, PollError> {
        self.0.poll(how)
    }
}

impl Queue {
    pub fn get_timestamp_period(&self) -> f32 {
        // SAFETY: the queue stays alive during this read.
        unsafe { self.0.ctx.queue.get_timestamp_period() }
    }
}
