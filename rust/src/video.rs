//! Device-independent preferences for the primary game window. Simulation,
//! animation and input advance once per real frame regardless of presentation.

/// Latency requests are separate from reconstruction and remain usable at
/// native resolution. Boost asks the driver to keep higher GPU clocks.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Latency {
    #[default]
    Off,
    On,
    Boost,
}

/// Insert this resource into the engine to configure the running player.
/// Zero extra frames leaves the ordinary presentation path untouched.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct VideoSettings {
    pub latency: Latency,
    /// An optional driver frame interval in microseconds. Zero is uncapped.
    pub interval_us: u32,
    pub extra_frames: u32,
}

impl VideoSettings {
    /// NVIDIA Frame Generation requires Reflex on every real frame.
    pub fn effective_latency(self) -> Latency {
        self.available_latency(true)
    }

    fn available_latency(self, generation_supported: bool) -> Latency {
        if generation_supported && self.extra_frames > 0 && self.latency == Latency::Off {
            Latency::On
        } else {
            self.latency
        }
    }
}

#[doc(hidden)]
#[derive(Clone, Copy, Debug)]
pub struct RealFrame {
    pub(crate) id: u32,
    pub(crate) settings: VideoSettings,
    pub(crate) latency: Latency,
    pub(crate) generation_supported: bool,
}

#[cfg(not(target_arch = "wasm32"))]
mod native {
    use super::*;
    use crate::{GameEngine, graphics::GraphicsDevice};
    use horizon_gpu::{Device, LatencyMarker as Marker, ReflexMode};
    use std::sync::atomic::{AtomicU32, Ordering};

    static NEXT: AtomicU32 = AtomicU32::new(1);

    impl RealFrame {
        pub(crate) fn begin(engine: &GameEngine) -> Option<Self> {
            let device = &engine.resources.get::<GraphicsDevice>()?.device;
            let support = device.video_support();
            support.reflex.ok()?;
            let generation_supported = support.frame_generation.is_ok();
            let settings = engine.resources.get::<VideoSettings>().copied().unwrap_or_default();
            let latency = settings.available_latency(generation_supported);
            let mode = match latency {
                Latency::Off => ReflexMode::Off,
                Latency::On => ReflexMode::On,
                Latency::Boost => ReflexMode::Boost,
            };
            device.set_reflex(mode, settings.interval_us).ok()?;
            let id = NEXT.fetch_add(1, Ordering::Relaxed);
            device.latency_marker(id, Marker::Sleep).ok()?;
            device.latency_marker(id, Marker::SimulationStart).ok()?;
            Some(Self { id, settings, latency, generation_supported })
        }

        pub(crate) fn simulated(self, engine: &GameEngine) {
            if let Some(gpu) = engine.resources.get::<GraphicsDevice>() {
                let _ = gpu.device.latency_marker(self.id, Marker::SimulationEnd);
            }
        }

        pub(crate) fn submission(self, device: &Device) -> EndMarker {
            EndMarker::new(device, self.id, Marker::SubmitStart, Marker::SubmitEnd)
        }
        pub(crate) fn present(self, device: &Device) -> EndMarker {
            EndMarker::new(device, self.id, Marker::PresentStart, Marker::PresentEnd)
        }
    }

    /// Early returns (including driver errors) must also close the interval.
    pub(crate) struct EndMarker {
        device: Device,
        id: u32,
        end: Marker,
    }
    impl EndMarker {
        fn new(device: &Device, id: u32, start: Marker, end: Marker) -> Self {
            let _ = device.latency_marker(id, start);
            Self { device: device.clone(), id, end }
        }
    }
    impl Drop for EndMarker {
        fn drop(&mut self) {
            let _ = self.device.latency_marker(self.id, self.end);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn generation_needs_low_latency_and_preserves_boost() {
        let mut settings = VideoSettings::default();
        assert_eq!(settings.effective_latency(), Latency::Off);
        settings.extra_frames = 1;
        assert_eq!(settings.effective_latency(), Latency::On);
        assert_eq!(settings.available_latency(false), Latency::Off);
        settings.latency = Latency::Boost;
        assert_eq!(settings.effective_latency(), Latency::Boost);
        settings.extra_frames = 0;
        assert_eq!(settings.effective_latency(), Latency::Boost);
    }
}

/// A report for the last primary window presentation. The simulation rate
/// must always be measured separately from the number of displayed frames.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PresentationReport {
    pub latency: Latency,
    pub extra_requested: u32,
    pub extra_configured: u32,
    /// Number of frames actually displayed according to the driver.
    pub presented: Option<u32>,
    pub status_flags: u32,
    pub unavailable: Option<&'static str>,
    pub simulation_to_gpu_us: Option<u64>,
}
