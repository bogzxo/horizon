//! Device-independent preferences for the primary game window. Simulation,
//! animation and input advance once per real frame regardless of presentation.

#[cfg(all(feature = "nanite", not(target_arch = "wasm32")))]
mod late;
#[cfg(all(feature = "nanite", not(target_arch = "wasm32")))]
pub(crate) use late::{Correction, Motion};
#[cfg(all(feature = "nanite", not(target_arch = "wasm32")))]
pub use late::{LateLook, LateView};

/// How to correct the displayed camera between simulation and presentation.
/// This never changes the simulated camera or the next frame's history.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum WarpMode {
    #[default]
    Off,
    /// Late rotation in the existing view draw. No additional render target.
    Horizon,
    /// NVIDIA camera prediction, presented by Horizon's rotational projection.
    ReflexPrediction,
    /// Requires the separate NVIDIA Frame Warp runtime and fresh input.
    Reflex2,
}

/// Latency requests are separate from reconstruction and remain usable at
/// native resolution. Boost asks the driver to keep higher GPU clocks.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum Latency {
    #[default]
    Off,
    On,
    Boost,
}

/// Insert this resource into the engine to configure the running player.
/// With dynamic generation off and zero extra frames, presentation is unchanged.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct VideoSettings {
    pub latency: Latency,
    pub warp: WarpMode,
    /// Maximum angle in thousandths of a degree, capped at 2000.
    /// Zero uses the application's LateLook calibration.
    pub warp_limit_mdeg: u32,
    /// An optional driver frame interval in microseconds. Zero is uncapped.
    pub interval_us: u32,
    pub extra_frames: u32,
    /// Dynamic frame generation supersedes a fixed multiplier. Some(0) follows display refresh.
    pub dynamic_target_hz: Option<u32>,
}

impl VideoSettings {
    pub fn generation_requested(self) -> bool {
        self.extra_frames > 0 || self.dynamic_target_hz.is_some()
    }
    /// NVIDIA Frame Generation requires Reflex on every real frame.
    pub fn effective_latency(self) -> Latency {
        self.available_latency(true)
    }

    fn available_latency(self, generation_supported: bool) -> Latency {
        if self.latency == Latency::Off
            && (generation_supported && self.generation_requested()
                || matches!(self.warp, WarpMode::ReflexPrediction | WarpMode::Reflex2))
        {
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
    pub(crate) reflex: bool,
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
            let settings = engine.video_settings();
            let device = engine.resources.get::<GraphicsDevice>().map(|gpu| &gpu.device);
            let support = device.map(Device::video_support);
            let generation_supported = support.is_some_and(|s| s.frame_generation.is_ok());
            let Some(device) = device.filter(|_| support.is_some_and(|s| s.reflex.is_ok())) else {
                let generation_supported = settings.generation_requested()
                    && device.is_some_and(|d| d.metal_fx_support().interpolation);
                return (settings.warp != WarpMode::Off || settings.generation_requested()).then(|| Self {
                    id: NEXT.fetch_add(1, Ordering::Relaxed),
                    settings,
                    latency: Latency::Off,
                    generation_supported,
                    reflex: false,
                });
            };
            let mut effective = settings;
            if let Some(s) = support
                && (s.reflex_camera.is_err() || (settings.warp == WarpMode::Reflex2 && s.frame_warp.is_err()))
            {
                effective.warp = WarpMode::Off;
            }
            let latency = effective.available_latency(generation_supported);
            let mode = match latency {
                Latency::Off => ReflexMode::Off,
                Latency::On => ReflexMode::On,
                Latency::Boost => ReflexMode::Boost,
            };
            device.set_reflex(mode, settings.interval_us).ok()?;
            let id = NEXT.fetch_add(1, Ordering::Relaxed);
            device.latency_marker(id, Marker::Sleep).ok()?;
            device.latency_marker(id, Marker::SimulationStart).ok()?;
            let _ = device.latency_marker(id, Marker::DeltaCalculation);
            let _ = device.latency_marker(id, Marker::ControllerInputSample);
            Some(Self { id, settings, latency, generation_supported, reflex: true })
        }

        pub(crate) fn simulated(self, engine: &GameEngine) {
            if self.reflex
                && let Some(gpu) = engine.resources.get::<GraphicsDevice>()
            {
                let _ = gpu.device.latency_marker(self.id, Marker::SimulationEnd);
            }
        }

        pub(crate) fn submission(self, device: &Device) -> EndMarker {
            EndMarker::new(device, self.id, Marker::SubmitStart, Marker::SubmitEnd)
        }
        #[cfg(feature = "nanite")]
        pub(crate) fn warp_present(self, device: &Device) -> EndMarker {
            EndMarker::new(device, self.id, Marker::LateWarpPresentStart, Marker::LateWarpPresentEnd)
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
    pub dynamic_requested_hz: Option<u32>,
    pub dynamic_configured_hz: Option<u32>,
    /// Whether both the MetalFX midpoint and real frame went to the
    /// presentation queue. This is not a hardware display counter.
    pub interpolated: bool,
    /// Number of frames actually displayed according to the driver.
    pub presented: Option<u32>,
    pub status_flags: u32,
    pub unavailable: Option<&'static str>,
    pub simulation_to_gpu_us: Option<u64>,
    pub camera_to_gpu_us: Option<u64>,
    pub render_queue_us: Option<u64>,
    pub warp_requested: WarpMode,
    /// Actual operation for this frame, including stationary frames.
    pub warp_active: WarpMode,
    pub warp_reason: Option<&'static str>,
    pub rotation_millidegrees: u32,
}
