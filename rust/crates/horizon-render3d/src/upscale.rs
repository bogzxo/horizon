//! Keep the provider's exact (sometimes odd) dimensions all the way from
//! visibility and picking through reconstruction to the final display layer.
use crate::{
    Reconstruction3D, ReconstructionStats, View3D,
    resources::{Gpu, ViewResources},
    view,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Resolution {
    pub rendered: [u32; 2],
    pub output: [u32; 2],
    pub mode: Reconstruction3D,
}

impl Resolution {
    pub fn native(size: [u32; 2]) -> Self {
        Self { rendered: size, output: size, mode: Reconstruction3D::Native }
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
}

#[derive(Default)]
pub(crate) struct Choice {
    request: Option<Request>,
    pub stats: ReconstructionStats,
    mode: Reconstruction3D,
}

impl Choice {
    pub fn resolution(&self) -> Resolution {
        Resolution { mode: self.mode, rendered: self.stats.rendered, output: self.stats.output }
    }

    pub fn update(&mut self, gpu: &Gpu, view: &View3D, last: Option<&ViewResources>) {
        let request = Request {
            mode: view.settings.reconstruction,
            output: view.extent,
            fallback: view::render_size(view),
            lit: view.debug.is_lit(),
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
                    Ok(()) => self.stats.active = self.mode,
                    Err(why) => self.disable(request, why.to_string()),
                }
            }
            let _ = last;
            return;
        }
        self.request = Some(request);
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
            Reconstruction3D::Dlss(q) => match gpu.device.dlss_input_size(q.mode(), request.output) {
                Ok(size) => {
                    self.mode = request.mode;
                    self.stats.rendered = size;
                    self.stats.output = request.output;
                    horizon_core::log_info!(
                        "DLSS {q:?} renders {}x{} for {}x{}",
                        size[0],
                        size[1],
                        request.output[0],
                        request.output[1]
                    );
                }
                Err(why) => self.disable(request, why.to_string()),
            },
        }
        #[cfg(target_arch = "wasm32")]
        {
            let _ = gpu;
            self.disable(request, "Native reconstruction is unavailable in the browser");
        }
    }

    fn disable(&mut self, request: Request, why: impl Into<std::sync::Arc<str>>) {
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
