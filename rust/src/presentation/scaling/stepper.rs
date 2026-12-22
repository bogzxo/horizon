//! The decision path of C# `FrameScaler.BeginFrame` that needs no device: which frames feed the
//! adaptive controller, which plan a frame gets once an upscaler is found unavailable, and when a
//! plan has changed. C# tests it as `FrameScaler.StepForTesting`.

use super::{
    AdaptiveRenderScale, AdaptiveRenderScaleController, AdaptiveRenderScaleState,
    AdaptiveScaleUpdate, FrameScalerMode, RenderScale2D, RenderScalePlan2D, RenderScalePolicy2D,
};

/// What a frame knows when its plan is made.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RenderScaleFrame {
    pub output_extent: [u32; 2],
    pub density: f32,
    pub max_texture_size: u32,
    /// The GPU time of a finished frame, `0.0` when there is no timestamp.
    pub gpu_frame_ms: f64,
    /// Counts frames, so asking twice for the same one feeds the controller once.
    pub frame_number: u64,
    /// Without a surface nothing was drawn, so the frame time says nothing.
    pub has_surface: bool,
}

impl RenderScaleFrame {
    pub fn new(output_extent: [u32; 2], density: f32, max_texture_size: u32) -> Self {
        Self {
            output_extent,
            density,
            max_texture_size,
            gpu_frame_ms: 0.0,
            frame_number: 0,
            has_surface: true,
        }
    }

    pub fn with_gpu_frame(mut self, gpu_frame_ms: f64, frame_number: u64) -> Self {
        self.gpu_frame_ms = gpu_frame_ms;
        self.frame_number = frame_number;
        self
    }

    pub fn without_surface(mut self) -> Self {
        self.has_surface = false;
        self
    }
}

/// The plan a frame gets, and whether it is not the plan the frame before had.
#[derive(Clone, Debug, PartialEq)]
pub struct RenderScaleStep {
    pub plan: RenderScalePlan2D,
    /// C# `PlanChanged`: true for the first plan and each time the plan differs from the last one.
    pub changed: bool,
}

/// Plans frames and keeps what has to be kept between them: the adaptive controller, the last frame
/// it was fed and the last plan. Make one per window and call [`RenderScaleStepper::step`] each frame.
#[derive(Clone, Debug)]
pub struct RenderScaleStepper {
    controller: AdaptiveRenderScaleController,
    adaptive_active: bool,
    last_adaptive_frame: Option<u64>,
    adaptive_state: AdaptiveRenderScaleState,
    plan: Option<RenderScalePlan2D>,
}

impl Default for RenderScaleStepper {
    fn default() -> Self {
        Self {
            controller: AdaptiveRenderScaleController::default(),
            adaptive_active: false,
            last_adaptive_frame: None,
            adaptive_state: AdaptiveRenderScaleState::INACTIVE,
            plan: None,
        }
    }
}

impl RenderScaleStepper {
    pub fn new() -> Self {
        Self::default()
    }

    /// The last plan, none before the first frame.
    pub fn plan(&self) -> Option<&RenderScalePlan2D> {
        self.plan.as_ref()
    }

    /// The adaptive controller as of the last frame, inactive under any other policy.
    pub fn adaptive_state(&self) -> AdaptiveRenderScaleState {
        self.adaptive_state
    }

    /// The live adaptive scale when the adaptive policy is active, `None` otherwise.
    /// Safe to read from `&self` callers such as target layout queries.
    pub fn adaptive_scale(&self) -> Option<f32> {
        self.adaptive_active
            .then(|| self.controller.current_scale())
    }

    /// Feeds a standalone GPU frame-time sample directly to the single adaptive controller
    /// backing this stepper, refreshing [`Self::adaptive_state`] when adaptive mode is active.
    pub fn update_adaptive_scale(&mut self, gpu_frame_ms: f64) -> AdaptiveScaleUpdate {
        let update = self.controller.update(gpu_frame_ms);
        if self.adaptive_active {
            self.adaptive_state = self.controller.state(true);
        }
        update
    }

    /// Forgets everything, as C# does when the scaler is disposed.
    pub fn reset(&mut self) {
        *self = Self::default();
    }

    /// Makes the plan for a frame under `settings`. `available` says whether the scaler has a
    /// working pass for a mode, see [`resolve_available_plan`].
    pub fn step(
        &mut self,
        settings: RenderScale2D,
        frame: RenderScaleFrame,
        available: impl Fn(FrameScalerMode) -> bool,
    ) -> RenderScaleStep {
        let settings = settings.sanitized();
        let adaptive_scale = self.advance_adaptive(&settings, &frame);
        let requested = RenderScalePlan2D::compute(
            settings,
            frame.output_extent,
            frame.density,
            frame.max_texture_size,
            adaptive_scale,
        );
        let plan = resolve_available_plan(settings, requested, frame.max_texture_size, available);
        let changed = self.plan.as_ref() != Some(&plan);
        if changed {
            self.plan = Some(plan.clone());
        }
        RenderScaleStep { plan, changed }
    }

    fn advance_adaptive(&mut self, settings: &RenderScale2D, frame: &RenderScaleFrame) -> Option<f32> {
        if settings.policy == RenderScalePolicy2D::Adaptive {
            let policy: AdaptiveRenderScale = settings.adaptive.sanitized();
            if self.adaptive_active {
                self.controller.configure(policy);
            } else {
                self.controller.reset(policy);
                self.adaptive_active = true;
                self.last_adaptive_frame = None;
            }

            let [width, height] = frame.output_extent;
            if frame.has_surface
                && width > 0
                && height > 0
                && self.last_adaptive_frame != Some(frame.frame_number)
            {
                self.last_adaptive_frame = Some(frame.frame_number);
                self.controller.update(frame.gpu_frame_ms);
            }

            self.adaptive_state = self.controller.state(true);
            return Some(self.controller.current_scale());
        }

        if self.adaptive_active {
            self.adaptive_active = false;
            self.last_adaptive_frame = None;
            self.adaptive_state = AdaptiveRenderScaleState::INACTIVE;
        }
        None
    }
}

/// Picks a plan that can be drawn when the scaler cannot do the one asked for, C# `ResolveAvailablePlan`.
///
/// A frame at native size is never touched. Otherwise the plan is kept when its scaler (and the
/// bilinear stretch ahead of it, if it has one) is available. Failing that, CAS and then bilinear
/// are tried in the same scene the adaptive controller chose, with the reason said. With nothing
/// available the frame is drawn at the window's size.
pub fn resolve_available_plan(
    settings: RenderScale2D,
    requested: RenderScalePlan2D,
    max_texture_size: u32,
    available: impl Fn(FrameScalerMode) -> bool,
) -> RenderScalePlan2D {
    let works = |plan: &RenderScalePlan2D| {
        plan.effective_scaler.is_none_or(&available)
            && (plan.prepass_extent.is_none() || available(FrameScalerMode::Linear))
    };
    if !requested.active() || works(&requested) {
        return requested;
    }

    let adaptive_scale =
        (settings.policy == RenderScalePolicy2D::Adaptive).then_some(requested.requested_scale);
    for candidate in [FrameScalerMode::Cas, FrameScalerMode::Linear] {
        if requested.effective_scaler == Some(candidate) {
            continue;
        }
        let fallback = RenderScalePlan2D::compute(
            settings.with_scaler(Some(candidate)),
            requested.output_extent,
            requested.density,
            max_texture_size,
            adaptive_scale,
        );
        if works(&fallback) {
            return RenderScalePlan2D {
                requested_scaler: requested.requested_scaler,
                fallback: Some(unavailable_reason(
                    requested.effective_scaler,
                    fallback.effective_scaler,
                )),
                ..fallback
            };
        }
    }

    RenderScalePlan2D {
        scene_extent: requested.output_extent,
        effective_scale: 1.0,
        prepass_extent: None,
        fallback: Some("no working upscaler is available, rendering at native resolution"),
        ..requested
    }
}

/// "X is unavailable, Y does it instead", with the C# names (`RenderScalePlan.NameOf`).
fn unavailable_reason(wanted: Option<FrameScalerMode>, used: Option<FrameScalerMode>) -> &'static str {
    use FrameScalerMode::{Cas, Fsr1, Fxaa, Gsr1, Linear, Point};
    match (wanted, used) {
        (Some(Fsr1), Some(Cas)) => "FSR 1 is unavailable, CAS does it instead",
        (Some(Fsr1), Some(Linear)) => "FSR 1 is unavailable, Bilinear does it instead",
        (Some(Gsr1), Some(Cas)) => "GSR 1 is unavailable, CAS does it instead",
        (Some(Gsr1), Some(Linear)) => "GSR 1 is unavailable, Bilinear does it instead",
        (Some(Point), Some(Cas)) => "Nearest is unavailable, CAS does it instead",
        (Some(Point), Some(Linear)) => "Nearest is unavailable, Bilinear does it instead",
        (Some(Fxaa), Some(Cas)) => "FXAA is unavailable, CAS does it instead",
        (Some(Fxaa), Some(Linear)) => "FXAA is unavailable, Bilinear does it instead",
        (Some(Cas), Some(Linear)) => "CAS is unavailable, Bilinear does it instead",
        (Some(Linear), Some(Cas)) => "Bilinear is unavailable, CAS does it instead",
        (None, Some(Cas)) => "the plain resolve is unavailable, CAS does it instead",
        (None, Some(Linear)) => "the plain resolve is unavailable, Bilinear does it instead",
        _ => "the requested upscaler is unavailable, another does it instead",
    }
}
