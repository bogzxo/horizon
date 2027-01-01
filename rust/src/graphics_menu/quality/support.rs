use super::*;

/// Open-device capabilities. `None` means the feature can be requested.
/// An unavailable feature includes the reason to show in designer tools.
/// The last frame's [`Stats3D`] and [`PresentationReport`] are authoritative
/// about what actually ran.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GraphicsSupport3D {
    pub adapter: String,
    pub backend: String,
    pub rays: Option<&'static str>,
    pub gi: Option<&'static str>,
    pub dlss: Option<&'static str>,
    pub nis: Option<&'static str>,
    pub dynamic_vibrance: Option<&'static str>,
    pub dynamic_generation: bool,
    pub metal_fx_spatial: bool,
    pub metal_fx_temporal: bool,
    pub metal_fx_denoised: bool,
    /// Hardware capability only. Interpolation needs a gameplay surface.
    pub metal_fx_interpolation: bool,
    pub ray_reconstruction: Option<&'static str>,
    pub reflex: Option<&'static str>,
    pub camera: Option<&'static str>,
    pub frame_warp: Option<&'static str>,
    pub generation: Option<&'static str>,
    pub extra: u32,
}

impl Default for GraphicsSupport3D {
    fn default() -> Self {
        let wait = Some("Waiting for the graphics device");
        Self {
            adapter: String::new(),
            backend: String::new(),
            rays: wait,
            gi: wait,
            dlss: wait,
            nis: wait,
            dynamic_vibrance: wait,
            dynamic_generation: false,
            metal_fx_spatial: false,
            metal_fx_temporal: false,
            metal_fx_denoised: false,
            metal_fx_interpolation: false,
            ray_reconstruction: wait,
            reflex: wait,
            camera: wait,
            frame_warp: wait,
            generation: wait,
            extra: 0,
        }
    }
}

impl GraphicsSupport3D {
    /// Call on device creation or replacement. Query interpolation limits
    /// before enabling frame generation, since that query resets frame counts.
    pub fn inspect(gpu: &GraphicsDevice, card: Option<&Card>) -> Self {
        let (adapter, api) = match card {
            Some(card) => (card.name.clone(), card.backend),
            None => {
                let info = gpu.adapter.get_info();
                (info.name, info.backend)
            }
        };
        let backend = match api {
            horizon_gpu::Backend::Dx12 => "DirectX 12".to_string(),
            other => format!("{other:?}"),
        };
        #[cfg(not(target_arch = "wasm32"))]
        {
            use horizon_gpu::VideoError;
            fn why(error: VideoError) -> &'static str {
                match error {
                    VideoError::WarpMissing => "NVIDIA Frame Warp needs the signed NGX late warp runtime.",
                    VideoError::WarpNotBuilt => "This build does not include NVIDIA Frame Warp.",
                    VideoError::NotBuilt => "This build does not include NVIDIA Streamline.",
                    VideoError::NotInstalled | VideoError::Location => {
                        "Install the NVIDIA Streamline runtime with the game."
                    }
                    VideoError::Driver => "Update the NVIDIA display driver.",
                    VideoError::Scheduling => "Enable hardware-accelerated GPU scheduling in Windows and restart.",
                    VideoError::Busy => "Another graphics device is using Streamline.",
                    VideoError::Adapter => "This GPU or driver does not support this feature.",
                    VideoError::Backend => "NVIDIA Streamline is unavailable on this graphics backend.",
                    VideoError::Presentation => "Frame generation requires a supported game window.",
                    VideoError::Signature => "The NVIDIA runtime signature could not be verified.",
                    _ => "The NVIDIA runtime could not initialize this feature.",
                }
            }
            let device = &gpu.device;
            let services = device.video_support();
            let fx = device.metal_fx_support();
            let generation = services.frame_generation.err().map(why);
            let limits = generation.is_none().then(|| device.generation_state(0).ok()).flatten();
            let generation = if backend == "Metal" {
                (!fx.interpolation || !(fx.temporal || fx.denoised))
                    .then_some("MetalFX frame interpolation requires a supported device and macOS 26 or later.")
            } else {
                generation
            };
            let extra = limits.map_or(u32::from(generation.is_none()), |s| s.maximum_extra_frames.max(1));
            Self {
                adapter,
                backend,
                rays: (!device.features().contains(horizon_gpu::Features::EXPERIMENTAL_RAY_QUERY))
                    .then_some("Hardware ray queries are unavailable on this device."),
                gi: device.rtxgi_support().err(),
                dlss: services.dlss.err().map(why),
                nis: services.image_scaling.err().map(why),
                dynamic_vibrance: services.dynamic_vibrance.err().map(why),
                dynamic_generation: limits.is_some_and(|s| s.supports_dynamic != 0),
                metal_fx_spatial: fx.spatial,
                metal_fx_temporal: fx.temporal,
                metal_fx_denoised: fx.denoised,
                metal_fx_interpolation: fx.interpolation,
                ray_reconstruction: services.ray_reconstruction.err().map(why),
                reflex: services.reflex.err().map(why),
                camera: services.reflex_camera.err().map(why),
                frame_warp: services.frame_warp.err().map(why),
                generation,
                extra,
            }
        }
        #[cfg(target_arch = "wasm32")]
        {
            let why = Some("Requires a native graphics backend.");
            Self {
                adapter,
                backend,
                rays: why,
                gi: why,
                dlss: why,
                nis: why,
                dynamic_vibrance: why,
                dynamic_generation: false,
                metal_fx_spatial: false,
                metal_fx_temporal: false,
                metal_fx_denoised: false,
                metal_fx_interpolation: false,
                ray_reconstruction: why,
                reflex: why,
                camera: why,
                frame_warp: why,
                generation: why,
                extra: 0,
            }
        }
    }
}
