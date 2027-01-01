//! Keep the provider's exact (sometimes odd) dimensions all the way from
//! visibility and picking through reconstruction to the final display layer.
#[cfg(not(target_arch = "wasm32"))]
use crate::MetalFxQuality;
use crate::{
    DlssOptions3D, MetalFxMode, Reconstruction3D, ReconstructionStats, View3D,
    resources::{Gpu, ViewResources},
    view,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Resolution {
    pub rendered: [u32; 2],
    pub output: [u32; 2],
    pub mode: Reconstruction3D,
    pub vibrance: bool,
    pub dlss: DlssOptions3D,
}

impl Resolution {
    pub fn guided(self) -> bool {
        self.dlss.ray_reconstruction || matches!(self.mode, Reconstruction3D::MetalFx(MetalFxMode::Denoised, _))
    }

    pub fn native_taa(self) -> bool {
        matches!(
            self.mode,
            Reconstruction3D::Native | Reconstruction3D::Nis(_) | Reconstruction3D::MetalFx(MetalFxMode::Spatial, _)
        )
    }

    pub fn native(size: [u32; 2]) -> Self {
        Self {
            rendered: size,
            output: size,
            mode: Reconstruction3D::Native,
            vibrance: false,
            dlss: DlssOptions3D::default(),
        }
    }
}

#[cfg(not(target_arch = "wasm32"))]
impl crate::DlssQuality {
    pub(crate) fn mode(self) -> horizon_gpu::DlssMode {
        use horizon_gpu::DlssMode as M;
        match self {
            Self::Dlaa => M::Dlaa,
            Self::Quality => M::Quality,
            Self::Balanced => M::Balanced,
            Self::Performance => M::Performance,
            Self::UltraPerformance => M::UltraPerformance,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
struct Request {
    mode: Reconstruction3D,
    output: [u32; 2],
    fallback: [u32; 2],
    lit: bool,
    vibrance: bool,
    dlss: DlssOptions3D,
}

#[derive(Default)]
pub(crate) struct Choice {
    request: Option<Request>,
    vibrance: bool,
    pub stats: ReconstructionStats,
    mode: Reconstruction3D,
    dlss: DlssOptions3D,
}

impl Choice {
    pub fn resolution(&self) -> Resolution {
        Resolution {
            mode: self.mode,
            vibrance: self.vibrance,
            dlss: self.dlss,
            rendered: self.stats.rendered,
            output: self.stats.output,
        }
    }

    pub fn update(&mut self, gpu: &Gpu, view: &View3D, last: Option<&ViewResources>) {
        let request = Request {
            mode: view.settings.reconstruction,
            output: view.extent,
            fallback: view::render_size(view),
            lit: view.debug.is_lit(),
            vibrance: view.settings.enhancements.vibrance > 0. && view.debug.is_lit(),
            dlss: if matches!(view.settings.reconstruction, Reconstruction3D::Dlss(_)) {
                view.settings.dlss
            } else {
                DlssOptions3D::default()
            },
        };
        if self.request == Some(request) {
            #[cfg(not(target_arch = "wasm32"))]
            if self.vibrance
                && let Some(result) =
                    last.filter(|r| r.resolution.vibrance).and_then(|r| match r.vibrance.as_ref()? {
                        Ok(receipt) => receipt.result(),
                        Err(err) => Some(Err(*err)),
                    })
            {
                self.stats.vibrance_active = result.is_ok();
                if let Err(why) = result {
                    self.vibrance = false;
                    self.stats.vibrance_fallback = Some(why.to_string().into());
                }
            }
            #[cfg(not(target_arch = "wasm32"))]
            if self.mode != Reconstruction3D::Native
                && let Some(result) =
                    last.filter(|r| r.resolution == self.resolution()).and_then(|r| match r.evaluation.as_ref()? {
                        Ok(receipt) => receipt.result(),
                        Err(error) => Some(Err(*error)),
                    })
            {
                match result {
                    Ok(()) => {
                        self.stats.active = self.mode;
                        self.stats.ray_reconstruction = self.dlss.ray_reconstruction;
                    }
                    Err(why) if self.dlss.ray_reconstruction => {
                        self.regular_dlss(gpu, request, why);
                    }
                    Err(why) => {
                        if let Reconstruction3D::MetalFx(mode, quality) = self.mode {
                            self.metal_fx(gpu, request, mode, quality, Some(why));
                        } else {
                            self.disable(request, why.to_string());
                        }
                    }
                }
            }
            let _ = last;
            return;
        }
        self.request = Some(request);
        self.dlss = Default::default();
        self.mode = Reconstruction3D::Native;
        self.stats = ReconstructionStats {
            requested: request.mode,
            rendered: request.fallback,
            output: request.fallback,
            ..Default::default()
        };
        self.vibrance = false;
        #[cfg(not(target_arch = "wasm32"))]
        if request.vibrance {
            match gpu.device.video_support().dynamic_vibrance {
                Ok(()) => self.vibrance = true,
                Err(why) => self.stats.vibrance_fallback = Some(why.to_string().into()),
            }
        }
        if request.mode == Reconstruction3D::Native {
            return;
        }
        if !request.lit {
            return self.disable(request, "Debug views need exact pixel coverage");
        }
        #[cfg(not(target_arch = "wasm32"))]
        match request.mode {
            Reconstruction3D::Native => (),
            Reconstruction3D::Nis(mode) => match gpu.device.video_support().image_scaling {
                Ok(()) => {
                    let size = match mode {
                        crate::NisMode::Sharpen => request.output,
                        crate::NisMode::Quality => request.output.map(|n| n - n / 3),
                        crate::NisMode::Performance => request.output.map(|n| n.div_ceil(2)),
                    };
                    self.enable(request, size, false);
                }
                Err(why) => self.disable(request, why.to_string()),
            },
            Reconstruction3D::MetalFx(mode, quality) => self.metal_fx(gpu, request, mode, quality, None),
            Reconstruction3D::Dlss(q) if request.dlss.ray_reconstruction => {
                match gpu.device.dlss_rr_input_size(q.mode(), request.output) {
                    Ok(size) => self.enable(request, size, true),
                    Err(why) => self.regular_dlss(gpu, request, why),
                }
            }
            Reconstruction3D::Dlss(q) => match gpu.device.dlss_input_size(q.mode(), request.output) {
                Ok(size) => self.enable(request, size, false),
                Err(why) => self.disable(request, why.to_string()),
            },
        }
        #[cfg(target_arch = "wasm32")]
        {
            let _ = gpu;
            self.disable(request, "Native reconstruction is unavailable in the browser");
        }
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn enable(&mut self, request: Request, size: [u32; 2], rays: bool) {
        self.mode = request.mode;
        self.dlss = DlssOptions3D { ray_reconstruction: rays, ..request.dlss };
        self.stats.rendered = size;
        self.stats.output = request.output;
        self.stats.active = Reconstruction3D::Native;
        self.stats.ray_reconstruction = false;
        horizon_core::log_info!(
            "{:?}{} renders {}x{} for {}x{}",
            request.mode,
            if rays { " with Ray Reconstruction" } else { "" },
            size[0],
            size[1],
            request.output[0],
            request.output[1]
        );
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn metal_fx(
        &mut self,
        gpu: &Gpu,
        request: Request,
        mode: MetalFxMode,
        quality: MetalFxQuality,
        failure: Option<horizon_gpu::VideoError>,
    ) {
        let support = gpu.device.metal_fx_support();
        let Some(chosen) = choose_metal_fx(support, mode, failure.is_some()) else {
            return self.disable(request, failure.unwrap_or(horizon_gpu::VideoError::MetalFxUnavailable).to_string());
        };
        if request.mode != Reconstruction3D::MetalFx(chosen, quality) {
            let reason = failure.unwrap_or(horizon_gpu::VideoError::MetalFxUnavailable);
            self.stats.fallback = Some(format!("{mode:?} failed ({reason}). Using MetalFX {chosen:?}.").into());
        }
        self.enable(
            Request { mode: Reconstruction3D::MetalFx(chosen, quality), ..request },
            metal_input(quality, request.output),
            false,
        );
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn regular_dlss(&mut self, gpu: &Gpu, request: Request, why: horizon_gpu::VideoError) {
        let Reconstruction3D::Dlss(q) = request.mode else { return };
        match gpu.device.dlss_input_size(q.mode(), request.output) {
            Ok(size) => {
                self.stats.fallback = Some(format!("Ray Reconstruction unavailable ({why}). Using DLSS.").into());
                self.enable(request, size, false);
            }
            Err(error) => self.disable(request, error.to_string()),
        }
    }

    fn disable(&mut self, request: Request, why: impl Into<std::sync::Arc<str>>) {
        self.dlss = Default::default();
        let reason = why.into();
        horizon_core::log_info!("Using native rendering for {:?} because {reason}", request.mode);
        self.mode = Reconstruction3D::Native;
        self.stats = ReconstructionStats {
            requested: request.mode,
            rendered: request.fallback,
            output: request.fallback,
            fallback: Some(reason),
            vibrance_active: self.stats.vibrance_active,
            vibrance_fallback: self.stats.vibrance_fallback.take(),
            ..Default::default()
        };
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn metal_input(quality: MetalFxQuality, output: [u32; 2]) -> [u32; 2] {
    output.map(|n| match quality {
        MetalFxQuality::Quality => n - n / 3,
        MetalFxQuality::Performance => n.div_ceil(2),
    })
}

#[cfg(not(target_arch = "wasm32"))]
fn choose_metal_fx(support: horizon_gpu::MetalFxSupport, mode: MetalFxMode, failed: bool) -> Option<MetalFxMode> {
    use MetalFxMode::*;
    [Denoised, Temporal, Spatial]
        .into_iter()
        .skip_while(|m| *m != mode)
        .skip(usize::from(failed))
        .find(|&m| support.has(m))
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    use super::*;
    use MetalFxMode::*;
    #[test]
    fn metal_preserves_odd_extents_and_respects_fallback_order() {
        let mut support = horizon_gpu::MetalFxSupport { spatial: true, ..Default::default() };
        assert_eq!(choose_metal_fx(support, Denoised, false), Some(Spatial));
        assert_eq!(choose_metal_fx(support, Spatial, true), None);
        support.temporal = true;
        support.denoised = true;
        assert_eq!(choose_metal_fx(support, Denoised, true), Some(Temporal));
        assert_eq!(choose_metal_fx(support, Temporal, true), Some(Spatial));
        assert_eq!(choose_metal_fx(support, Spatial, false), Some(Spatial));
        assert_eq!(metal_input(MetalFxQuality::Quality, [1920, 1080]), [1280, 720]);
        assert_eq!(metal_input(MetalFxQuality::Performance, [1365, 767]), [683, 384]);
        assert_eq!(metal_input(MetalFxQuality::Quality, [1, 2]), [1, 2]);
    }
}
