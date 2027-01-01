//! Keep the provider's exact (sometimes odd) dimensions all the way from
//! visibility and picking through reconstruction to the final display layer.
use crate::{
    DlssOptions3D, Reconstruction3D, ReconstructionStats, View3D,
    resources::{Gpu, ViewResources},
    view,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Resolution {
    pub rendered: [u32; 2],
    pub output: [u32; 2],
    pub mode: Reconstruction3D,
    pub dlss: DlssOptions3D,
}

impl Resolution {
    pub fn native(size: [u32; 2]) -> Self {
        Self { rendered: size, output: size, mode: Reconstruction3D::Native, dlss: DlssOptions3D::default() }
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
    dlss: DlssOptions3D,
}

#[derive(Default)]
pub(crate) struct Choice {
    request: Option<Request>,
    pub stats: ReconstructionStats,
    mode: Reconstruction3D,
    dlss: DlssOptions3D,
}

impl Choice {
    pub fn resolution(&self) -> Resolution {
        Resolution { mode: self.mode, dlss: self.dlss, rendered: self.stats.rendered, output: self.stats.output }
    }

    pub fn update(&mut self, gpu: &Gpu, view: &View3D, last: Option<&ViewResources>) {
        let request = Request {
            mode: view.settings.reconstruction,
            output: view.extent,
            fallback: view::render_size(view),
            lit: view.debug.is_lit(),
            dlss: if view.settings.reconstruction == Reconstruction3D::Native {
                DlssOptions3D::default()
            } else {
                view.settings.dlss
            },
        };
        if self.request == Some(request) {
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
                    Err(why) => self.disable(request, why.to_string()),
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
        if request.mode == Reconstruction3D::Native {
            return;
        }
        if !request.lit {
            return self.disable(request, "Debug views need exact pixel coverage");
        }
        #[cfg(not(target_arch = "wasm32"))]
        match request.mode {
            Reconstruction3D::Native => (),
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
            ..Default::default()
        };
    }
}
