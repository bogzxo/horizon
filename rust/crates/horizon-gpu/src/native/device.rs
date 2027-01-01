use super::*;

handle!(Device, Runtime);
handle!(Queue, Runtime);

/// Resources only retain this portion of the device. The queue is destroyed
/// before the device, which in turn is destroyed before the adapter.
pub(super) struct Context {
    fence: Option<Box<dyn driver::DynFence>>,
    pub queue: Box<dyn driver::DynQueue>,
    pub device: Box<dyn driver::DynDevice>,
    pub adapter: Adapter,
    pub features: Features,
    pub limits: Limits,
    pub errors: Errors,
    pub ordered_buffers: Bu,
    pub ordered_textures: Tu,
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
        unsafe { self.device.destroy_fence(self.fence.take().unwrap()) }
    }
}

pub(super) struct Runtime {
    pub state: Mutex<Timeline>,
    pub ctx: Arc<Context>,
}

impl Device {
    pub(super) fn open(
        adapter: Adapter,
        raw: driver::DynOpenDevice,
        desc: &DeviceDescriptor<'_>,
    ) -> Result<(Device, Queue), RequestDeviceError> {
        // SAFETY: a new fence belongs to the just-created device.
        let fence = unsafe { raw.device.create_fence() }.map_err(|e| RequestDeviceError(e.to_string()))?;
        let ctx = Arc::new(Context {
            fence: Some(fence),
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
