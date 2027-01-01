use super::*;
use driver::Instance as _;

#[derive(Debug, thiserror::Error)]
#[error("{0}")]
pub struct RequestAdapterError(String);

#[derive(Debug, thiserror::Error)]
#[error("{0}")]
pub struct RequestDeviceError(pub(super) String);

pub(super) struct Driver {
    #[cfg(horizon_streamline)]
    pub video: Mutex<Video>,
    pub backend: Backend,
    pub raw: Box<dyn driver::DynInstance>,
}

handle!(Instance, Factory);
pub(super) struct Factory {
    pub drivers: Vec<Arc<Driver>>,
    pub errors: Vec<String>,
}

impl Default for Instance {
    fn default() -> Self {
        Self::new(InstanceDescriptor::new_without_display_handle())
    }
}

impl Instance {
    pub fn new(desc: InstanceDescriptor) -> Self {
        let mut factory = Factory { drivers: Vec::new(), errors: Vec::new() };
        let init = driver::InstanceDescriptor {
            name: "Horizon",
            flags: desc.flags,
            memory_budget_thresholds: desc.memory_budget_thresholds,
            backend_options: desc.backend_options,
            telemetry: None,
            display: None,
        };
        macro_rules! start {
            ($name:ident, $module:ident) => {
                if desc.backends.contains(Backend::$name.into()) {
                    #[cfg(horizon_streamline)]
                    let video = Mutex::new(Video::open(Backend::$name));
                    // SAFETY: this creates a fresh driver. No pointers or native
                    // handles from the caller are retained in the descriptor.
                    match unsafe { driver::$module::Instance::init(&init) } {
                        Ok(instance) => factory.drivers.push(Arc::new(Driver {
                            #[cfg(horizon_streamline)]
                            video,
                            backend: Backend::$name,
                            raw: Box::new(instance),
                        })),
                        Err(error) => factory.errors.push(format!("{:?}: {error}", Backend::$name)),
                    }
                }
            };
        }
        #[cfg(windows)]
        start!(Dx12, dx12);
        #[cfg(not(target_vendor = "apple"))]
        start!(Vulkan, vulkan);
        #[cfg(target_vendor = "apple")]
        start!(Metal, metal);
        Self(Arc::new(factory))
    }

    pub async fn enumerate_adapters(&self, backends: Backends) -> Vec<Adapter> {
        self.0
            .drivers
            .iter()
            .filter(|d| backends.contains(d.backend.into()))
            .flat_map(|d| {
                // SAFETY: the driver stays alive with each adapter. No borrowed surface.
                unsafe { d.raw.enumerate_adapters(None) }
                    .into_iter()
                    .map(move |raw| Adapter(Arc::new(Physical { raw, driver: d.clone() })))
            })
            .collect()
    }

    pub async fn request_adapter(
        &self,
        options: &RequestAdapterOptions<'_, '_>,
    ) -> Result<Adapter, RequestAdapterError> {
        let low = options.power_preference == PowerPreference::LowPower;
        let found = self
            .enumerate_adapters(Backends::all())
            .await
            .into_iter()
            .filter(|a| !options.force_fallback_adapter || a.0.raw.info.device_type == DeviceType::Cpu)
            .filter(|a| options.compatible_surface.is_none_or(|s| a.is_surface_supported(s)))
            .min_by_key(|a| match a.0.raw.info.device_type {
                DeviceType::DiscreteGpu => u8::from(low),
                DeviceType::IntegratedGpu => u8::from(!low),
                DeviceType::VirtualGpu => 2,
                DeviceType::Cpu => 4,
                _ => 3,
            });
        found.ok_or_else(|| {
            RequestAdapterError(if self.0.errors.is_empty() {
                "No compatible native graphics adapter".into()
            } else {
                self.0.errors.join(", ")
            })
        })
    }
}

handle!(Adapter, Physical);
pub(super) struct Physical {
    pub raw: driver::DynExposedAdapter,
    pub driver: Arc<Driver>,
}

impl Adapter {
    pub fn features(&self) -> Features {
        self.0.raw.features
    }
    pub fn limits(&self) -> Limits {
        self.0.raw.capabilities.limits.clone()
    }
    pub fn get_info(&self) -> AdapterInfo {
        self.0.raw.info.clone()
    }
    pub fn is_surface_supported(&self, surface: &Surface<'_>) -> bool {
        surface.support(self).is_some()
    }

    pub async fn request_device(&self, desc: &DeviceDescriptor<'_>) -> Result<(Device, Queue), RequestDeviceError> {
        // All devices on a core-capable adapter share its basic shader
        // operations, including the minimal 2D and retry paths.
        let mut request = desc.clone();
        request.required_features |= self.features() & Features::CORE_FEATURES_AND_LIMITS;
        let features = request.required_features;
        if !self.features().contains(features) {
            return Err(RequestDeviceError(format!("Unsupported features {:?}", features - self.features())));
        }
        if features.intersects(Features::all_experimental_mask()) && !desc.experimental_features.is_enabled() {
            return Err(RequestDeviceError("Experimental features disabled".into()));
        }
        if !desc.required_limits.check_limits(&self.limits()) {
            return Err(RequestDeviceError("The requested limits exceed this adapter's limits".into()));
        }
        // SAFETY: only supported limits and features were requested. The device
        // keeps the adapter and its owning instance alive.
        let opened = unsafe { self.0.raw.adapter.open(features, &desc.required_limits, &desc.memory_hints) }
            .map_err(|e| RequestDeviceError(e.to_string()))?;
        Device::open(self.clone(), opened, &request)
    }

    pub fn get_texture_format_features(&self, format: TextureFormat) -> TextureFormatFeatures {
        use TextureFormatFeatureFlags as F;
        use TextureUsages as U;
        use driver::TextureFormatCapabilities as C;
        // SAFETY: this is a read-only format query on a live adapter.
        let caps = unsafe { self.0.raw.adapter.texture_format_capabilities(format) };
        let mut allowed_usages = U::empty();
        let mut flags = F::empty();
        for (cap, usage) in [
            (C::SAMPLED, U::TEXTURE_BINDING),
            (C::COPY_SRC, U::COPY_SRC),
            (C::COPY_DST, U::COPY_DST),
            (C::COLOR_ATTACHMENT | C::DEPTH_STENCIL_ATTACHMENT, U::RENDER_ATTACHMENT | U::TRANSIENT_ATTACHMENT),
            (C::STORAGE_READ_ONLY | C::STORAGE_WRITE_ONLY | C::STORAGE_READ_WRITE, U::STORAGE_BINDING),
            (C::STORAGE_ATOMIC, U::STORAGE_ATOMIC),
        ] {
            allowed_usages.set(usage, caps.intersects(cap));
        }
        for (cap, flag) in [
            (C::SAMPLED_LINEAR, F::FILTERABLE),
            (C::COLOR_ATTACHMENT_BLEND, F::BLENDABLE),
            (C::MULTISAMPLE_X2, F::MULTISAMPLE_X2),
            (C::MULTISAMPLE_X4, F::MULTISAMPLE_X4),
            (C::MULTISAMPLE_X8, F::MULTISAMPLE_X8),
            (C::MULTISAMPLE_X16, F::MULTISAMPLE_X16),
            (C::MULTISAMPLE_RESOLVE, F::MULTISAMPLE_RESOLVE),
            (C::STORAGE_READ_ONLY, F::STORAGE_READ_ONLY),
            (C::STORAGE_WRITE_ONLY, F::STORAGE_WRITE_ONLY),
            (C::STORAGE_READ_WRITE, F::STORAGE_READ_WRITE),
            (C::STORAGE_ATOMIC, F::STORAGE_ATOMIC),
        ] {
            flags.set(flag, caps.contains(cap));
        }
        TextureFormatFeatures { allowed_usages, flags }
    }

    /// Suitable for the engine's real-time ray effects. Metal can also
    /// support the query API on older families using shader traversal.
    pub fn accelerated_ray_queries(&self) -> bool {
        #[cfg(target_vendor = "apple")]
        if let Some(adapter) = self.0.raw.adapter.as_any().downcast_ref::<driver::metal::Adapter>() {
            return self.features().contains(Features::EXPERIMENTAL_RAY_QUERY) && adapter.accelerated_ray_queries();
        }
        self.features().contains(Features::EXPERIMENTAL_RAY_QUERY) && self.0.raw.info.device_type != DeviceType::Cpu
    }

    /// Allocated GPU resources and the recommended total on a unified Metal device.
    /// A snapshot, not a reservation or the machine's installed RAM.
    pub fn unified_memory_budget(&self) -> Option<(u64, u64)> {
        #[cfg(target_vendor = "apple")]
        {
            self.0.raw.adapter.as_any().downcast_ref::<driver::metal::Adapter>()?.unified_memory_budget()
        }
        #[cfg(not(target_vendor = "apple"))]
        {
            None
        }
    }

    /// Dedicated memory, excluding small CPU-visible windows into the same heap.
    pub fn dedicated_memory(&self) -> Option<u64> {
        let native = self.0.raw.adapter.as_any();
        #[cfg(windows)]
        if let Some(a) = native.downcast_ref::<driver::dx12::Adapter>() {
            // SAFETY: the DXGI adapter belongs to this live adapter.
            return unsafe { a.raw_adapter().GetDesc1() }
                .ok()
                .map(|d| d.DedicatedVideoMemory as u64)
                .filter(|n| *n > 0);
        }
        #[cfg(not(target_vendor = "apple"))]
        if let Some(a) = native.downcast_ref::<driver::vulkan::Adapter>() {
            // SAFETY: this physical device belongs to the borrowed instance.
            let info = unsafe {
                a.shared_instance().raw_instance().get_physical_device_memory_properties(a.raw_physical_device())
            };
            return info
                .memory_heaps_as_slice()
                .iter()
                .filter(|h| h.flags.as_raw() & 1 != 0)
                .map(|h| h.size)
                .max()
                .filter(|n| *n > 0);
        }
        let _ = native;
        None
    }

    #[cfg(not(target_vendor = "apple"))]
    pub fn memory_budget(&self) -> Option<(u64, u64)> {
        self.0.raw.adapter.as_any().downcast_ref::<driver::vulkan::Adapter>()?.memory_budget()
    }
}

#[cfg(windows)]
#[doc(hidden)]
pub use driver::dx12::{SHADER_STORE, ShaderRequest, ShaderStore};
#[cfg(not(target_vendor = "apple"))]
#[doc(hidden)]
pub use driver::{
    made,
    vulkan::{Refusal, take_refusals},
};
