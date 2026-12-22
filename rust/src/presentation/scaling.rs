use crate::pipeline2d::{
    CasConstants, FrameScalerMode, ResolveFilter, ResolveFit, TargetResolution, UpscaleLimit,
};

#[path = "scaling/environment.rs"]
mod environment;
#[path = "scaling/stepper.rs"]
mod stepper;

pub use environment::{
    CUSTOM_UNAVAILABLE, CUSTOM_UNAVAILABLE_BEYOND_LIMIT, CUSTOM_UNSUPPORTED,
    CUSTOM_UNSUPPORTED_BEYOND_LIMIT, RenderScaleChoice, RenderScaleEnvironment,
};
/// Why CAS is used while an asynchronous custom upscaler shader is still validating (e.g. WebGPU on `wasm32`).
pub const CUSTOM_VALIDATING: &str =
    "custom upscaler is still validating, CAS does it instead";
/// Why bilinear is used while an asynchronous custom upscaler shader is validating and CAS exceeds its 4x area reach.
pub const CUSTOM_VALIDATING_BEYOND_LIMIT: &str =
    "custom upscaler is still validating, CAS does it instead; CAS exceeds 4x area limit; using bilinear fallback";
/// Why CAS is used when the registered custom upscaler shader failed GPU validation.
pub const CUSTOM_COMPILE_FAILED: &str =
    "custom upscaler shader failed validation, CAS does it instead";
/// Why bilinear is used when the registered custom upscaler shader failed validation and CAS exceeds its 4x area reach.
pub const CUSTOM_COMPILE_FAILED_BEYOND_LIMIT: &str =
    "custom upscaler shader failed validation, CAS does it instead; CAS exceeds 4x area limit; using bilinear fallback";
pub use stepper::{
    RenderScaleFrame, RenderScaleStep, RenderScaleStepper, resolve_available_plan,
};

/// Smallest allowed scene render scale (`0.25`, 1/16th of pixels), matching C# `RenderScaleSettings.SMALLEST`.
pub const SMALLEST_RENDER_SCALE: f32 = 0.25;
/// Default short edge for [`RenderScalePolicy2D::Automatic`], matching C# `RenderScaleSettings.DEFAULT_SHORT_EDGE`.
pub const DEFAULT_SHORT_EDGE: u32 = 720;
/// Minimum short edge for [`RenderScalePolicy2D::Automatic`], matching C# `RenderScaleSettings.FEWEST_SHORT_EDGE`.
pub const FEWEST_SHORT_EDGE: u32 = 16;

/// Policy selecting how the 2D world target dimensions are derived from the output size,
/// matching C# `Horizon.Rendering.Scaling.RenderScalePolicy`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum RenderScalePolicy2D {
    /// Draw at full output resolution (no extra scaling pass when unlit and effect-free).
    #[default]
    Native,
    /// Fixed fraction of the output dimensions (`RenderScale2D::scale`), clamped to `[0.25, 1.0]`.
    Manual,
    /// Fit the short edge to `RenderScale2D::short_edge` (default 720p) preserving aspect ratio.
    Automatic,
    /// Cap density (`target_density`) and total pixel count (`pixel_budget`) via [`DensityRenderScale`].
    Density,
    /// Dynamically adjust scale within `[min_scale, max_scale]` using GPU frame-time hysteresis.
    Adaptive,
}

/// Pixel-density and pixel-budget scaling policy matching C# `DensityRenderScale`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DensityRenderScale {
    /// Maximum display density (pixels per logical point) rendered by the scene (`2.0` = xhdpi).
    pub target_density: f32,
    /// Maximum scene pixel count (`1920 * 1080` default).
    pub pixel_budget: f64,
    /// Floor scale regardless of screen density or pixel count.
    pub minimum: f32,
    /// Quantization step for scale outputs so minor resizes do not churn render targets.
    pub step: f32,
    /// Scales at or above this threshold snap to `1.0` (native).
    pub native_from: f32,
}

impl Default for DensityRenderScale {
    fn default() -> Self {
        Self {
            target_density: 2.0,
            pixel_budget: 1920.0 * 1080.0,
            minimum: 0.5,
            step: 0.05,
            native_from: 0.95,
        }
    }
}

impl DensityRenderScale {
    pub fn sanitized(self) -> Self {
        let def = Self::default();
        let target_density = if self.target_density.is_finite() && self.target_density > 0.0 {
            self.target_density
        } else {
            def.target_density
        };
        let pixel_budget = if self.pixel_budget.is_finite() && self.pixel_budget > 0.0 {
            self.pixel_budget
        } else {
            def.pixel_budget
        };
        let minimum = if self.minimum.is_finite() {
            self.minimum.clamp(SMALLEST_RENDER_SCALE, 1.0)
        } else {
            def.minimum
        };
        let step = if self.step.is_finite() && self.step > 0.0 {
            self.step.min(0.5)
        } else {
            def.step
        };
        let native_from = if self.native_from.is_finite() {
            self.native_from.clamp(minimum, 1.0)
        } else {
            def.native_from.clamp(minimum, 1.0)
        };
        Self {
            target_density,
            pixel_budget,
            minimum,
            step,
            native_from,
        }
    }

    /// Computes the quantized render scale in `[minimum, 1.0]` for an output extent and display scale factor.
    pub fn scale_for(self, width: u32, height: u32, density: f32) -> f32 {
        if width == 0 || height == 0 {
            return 1.0;
        }
        let s = self.sanitized();
        let density = if density.is_finite() && density > 0.0 {
            density
        } else {
            1.0
        };
        let mut scale = 1.0f64;
        if density > s.target_density {
            scale = f64::from(s.target_density) / f64::from(density);
        }
        let pixels = f64::from(width) * f64::from(height);
        if pixels > s.pixel_budget {
            scale = scale.min((s.pixel_budget / pixels).sqrt());
        }
        let step = f64::from(s.step);
        let stepped = (((scale / step) + 1e-4).floor() * step) as f32;
        if stepped >= s.native_from {
            1.0
        } else {
            stepped.clamp(s.minimum, 1.0)
        }
    }
}

/// GPU-budget adaptive resolution settings with min/max bounds and temporal hysteresis,
/// matching C# `Horizon.Rendering.Scaling.AdaptiveRenderScale`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct AdaptiveRenderScale {
    pub target_gpu_ms: f64,
    pub min_scale: f32,
    pub max_scale: f32,
    pub initial_scale: Option<f32>,
    pub step: f32,
    pub max_step_down: f32,
    pub max_step_up: f32,
    pub scale_down_threshold_ratio: f64,
    pub scale_up_threshold_ratio: f64,
    pub scale_down_samples: u32,
    pub scale_up_samples: u32,
    pub scale_down_cooldown_frames: u32,
    pub scale_up_cooldown_frames: u32,
    pub smoothing: f64,
    pub max_valid_gpu_ms: f64,
}

impl AdaptiveRenderScale {
    pub const DEFAULT_TARGET_GPU_MS: f64 = 13.5;
    pub const MIN_TARGET_GPU_MS: f64 = 0.5;
    pub const MAX_TARGET_GPU_MS: f64 = 1000.0;
    pub const DEFAULT_MIN_SCALE: f32 = 0.5;
    pub const DEFAULT_MAX_SCALE: f32 = 1.0;
    pub const DEFAULT_STEP: f32 = 0.05;
    pub const MIN_STEP: f32 = 0.01;
    pub const MAX_STEP: f32 = 0.5;
    pub const DEFAULT_MAX_STEP_DOWN: f32 = 0.10;
    pub const DEFAULT_MAX_STEP_UP: f32 = 0.05;
    pub const DEFAULT_SCALE_DOWN_THRESHOLD_RATIO: f64 = 1.05;
    pub const DEFAULT_SCALE_UP_THRESHOLD_RATIO: f64 = 0.85;
    pub const MIN_HYSTERESIS_GAP: f64 = 0.02;
    pub const DEFAULT_SCALE_DOWN_SAMPLES: u32 = 3;
    pub const DEFAULT_SCALE_UP_SAMPLES: u32 = 12;
    pub const DEFAULT_SCALE_DOWN_COOLDOWN_FRAMES: u32 = 4;
    pub const DEFAULT_SCALE_UP_COOLDOWN_FRAMES: u32 = 20;
    pub const DEFAULT_SMOOTHING: f64 = 0.25;
    pub const DEFAULT_MAX_VALID_GPU_MS: f64 = 250.0;

    /// Builds a sanitized policy targeting `target_fps` with `gpu_budget_fraction` GPU share.
    pub fn for_frame_rate(target_fps: f64, gpu_budget_fraction: f64) -> Self {
        let fps = if target_fps.is_finite() && target_fps > 0.0 {
            target_fps
        } else {
            60.0
        };
        let share = if gpu_budget_fraction.is_finite() && gpu_budget_fraction > 0.0 {
            gpu_budget_fraction.clamp(0.25, 1.0)
        } else {
            0.8
        };
        let target_ms = (((1000.0 / fps) * share) * 1000.0).round() / 1000.0;
        Self {
            target_gpu_ms: target_ms,
            ..Self::default()
        }
        .sanitized()
    }

    pub fn scale_down_threshold_ms(self) -> f64 {
        self.target_gpu_ms * self.scale_down_threshold_ratio
    }

    pub fn scale_up_threshold_ms(self) -> f64 {
        self.target_gpu_ms * self.scale_up_threshold_ratio
    }

    pub fn sanitized(self) -> Self {
        let target = if self.target_gpu_ms.is_finite() && self.target_gpu_ms > 0.0 {
            self.target_gpu_ms
                .clamp(Self::MIN_TARGET_GPU_MS, Self::MAX_TARGET_GPU_MS)
        } else {
            Self::DEFAULT_TARGET_GPU_MS
        };
        let max_scale = if self.max_scale.is_finite() && self.max_scale > 0.0 {
            self.max_scale.clamp(SMALLEST_RENDER_SCALE, 1.0)
        } else {
            Self::DEFAULT_MAX_SCALE
        };
        let mut min_scale = if self.min_scale.is_finite() && self.min_scale > 0.0 {
            self.min_scale.clamp(SMALLEST_RENDER_SCALE, 1.0)
        } else {
            Self::DEFAULT_MIN_SCALE
        };
        if min_scale > max_scale {
            min_scale = max_scale;
        }
        let initial_scale = self
            .initial_scale
            .filter(|v| v.is_finite() && *v > 0.0)
            .map(|v| v.clamp(min_scale, max_scale));
        let step = if self.step.is_finite() && self.step > 0.0 {
            self.step.clamp(Self::MIN_STEP, Self::MAX_STEP)
        } else {
            Self::DEFAULT_STEP
        };
        let max_step_down = if self.max_step_down.is_finite() && self.max_step_down > 0.0 {
            self.max_step_down.clamp(step, 1.0)
        } else {
            step.max(Self::DEFAULT_MAX_STEP_DOWN)
        };
        let max_step_up = if self.max_step_up.is_finite() && self.max_step_up > 0.0 {
            self.max_step_up.clamp(step, 1.0)
        } else {
            step.max(Self::DEFAULT_MAX_STEP_UP)
        };
        let down_ratio = if self.scale_down_threshold_ratio.is_finite()
            && self.scale_down_threshold_ratio >= 1.0
        {
            self.scale_down_threshold_ratio.clamp(1.0, 2.0)
        } else {
            Self::DEFAULT_SCALE_DOWN_THRESHOLD_RATIO
        };
        let max_up_ratio = (down_ratio - Self::MIN_HYSTERESIS_GAP).max(0.1);
        let up_ratio =
            if self.scale_up_threshold_ratio.is_finite() && self.scale_up_threshold_ratio > 0.0 {
                self.scale_up_threshold_ratio.clamp(0.1, max_up_ratio)
            } else {
                Self::DEFAULT_SCALE_UP_THRESHOLD_RATIO.min(max_up_ratio)
            };
        let down_samples = if self.scale_down_samples > 0 {
            self.scale_down_samples.clamp(1, 120)
        } else {
            Self::DEFAULT_SCALE_DOWN_SAMPLES
        };
        let up_samples = if self.scale_up_samples > 0 {
            self.scale_up_samples.clamp(1, 600)
        } else {
            Self::DEFAULT_SCALE_UP_SAMPLES
        };
        let down_cooldown = self.scale_down_cooldown_frames.min(600);
        let up_cooldown = self.scale_up_cooldown_frames.min(1200);
        let smoothing =
            if self.smoothing.is_finite() && self.smoothing > 0.0 && self.smoothing <= 1.0 {
                self.smoothing
            } else {
                Self::DEFAULT_SMOOTHING
            };
        let min_max_valid = (target * down_ratio * 2.0).max(target * 2.0);
        let max_valid_gpu_ms = if self.max_valid_gpu_ms.is_finite() && self.max_valid_gpu_ms > 0.0 {
            self.max_valid_gpu_ms.clamp(min_max_valid, 10_000.0)
        } else {
            Self::DEFAULT_MAX_VALID_GPU_MS.max(min_max_valid)
        };
        Self {
            target_gpu_ms: target,
            min_scale,
            max_scale,
            initial_scale,
            step,
            max_step_down,
            max_step_up,
            scale_down_threshold_ratio: down_ratio,
            scale_up_threshold_ratio: up_ratio,
            scale_down_samples: down_samples,
            scale_up_samples: up_samples,
            scale_down_cooldown_frames: down_cooldown,
            scale_up_cooldown_frames: up_cooldown,
            smoothing,
            max_valid_gpu_ms,
        }
    }

    pub fn resolve_initial_scale(self) -> f32 {
        let s = self.sanitized();
        s.initial_scale.unwrap_or(s.max_scale)
    }
}

impl Default for AdaptiveRenderScale {
    fn default() -> Self {
        Self {
            target_gpu_ms: Self::DEFAULT_TARGET_GPU_MS,
            min_scale: Self::DEFAULT_MIN_SCALE,
            max_scale: Self::DEFAULT_MAX_SCALE,
            initial_scale: None,
            step: Self::DEFAULT_STEP,
            max_step_down: Self::DEFAULT_MAX_STEP_DOWN,
            max_step_up: Self::DEFAULT_MAX_STEP_UP,
            scale_down_threshold_ratio: Self::DEFAULT_SCALE_DOWN_THRESHOLD_RATIO,
            scale_up_threshold_ratio: Self::DEFAULT_SCALE_UP_THRESHOLD_RATIO,
            scale_down_samples: Self::DEFAULT_SCALE_DOWN_SAMPLES,
            scale_up_samples: Self::DEFAULT_SCALE_UP_SAMPLES,
            scale_down_cooldown_frames: Self::DEFAULT_SCALE_DOWN_COOLDOWN_FRAMES,
            scale_up_cooldown_frames: Self::DEFAULT_SCALE_UP_COOLDOWN_FRAMES,
            smoothing: Self::DEFAULT_SMOOTHING,
            max_valid_gpu_ms: Self::DEFAULT_MAX_VALID_GPU_MS,
        }
    }
}

/// Outcome of a single GPU-time sample processed by [`AdaptiveRenderScaleController`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum AdaptiveScaleAction {
    #[default]
    None,
    Held,
    ScaledDown,
    ScaledUp,
    Cooldown,
    IgnoredInvalid,
}

/// Snapshot of adaptive scaling telemetry.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct AdaptiveRenderScaleState {
    pub active: bool,
    pub scale: f32,
    pub target_gpu_ms: f64,
    pub smoothed_gpu_ms: f64,
    pub last_gpu_ms: f64,
    pub has_valid_sample: bool,
    pub last_action: AdaptiveScaleAction,
    pub over_budget_streak: u32,
    pub under_budget_streak: u32,
    pub frames_since_change: u32,
    pub invalid_sample_count: u32,
}

impl AdaptiveRenderScaleState {
    pub const INACTIVE: Self = Self {
        active: false,
        scale: 1.0,
        target_gpu_ms: 0.0,
        smoothed_gpu_ms: 0.0,
        last_gpu_ms: 0.0,
        has_valid_sample: false,
        last_action: AdaptiveScaleAction::None,
        over_budget_streak: 0,
        under_budget_streak: 0,
        frames_since_change: 0,
        invalid_sample_count: 0,
    };
}

/// Result returned by [`AdaptiveRenderScaleController::update`].
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct AdaptiveScaleUpdate {
    pub scale: f32,
    pub previous_scale: f32,
    pub action: AdaptiveScaleAction,
    pub smoothed_gpu_ms: f64,
}

impl AdaptiveScaleUpdate {
    pub fn changed(self) -> bool {
        self.scale.to_bits() != self.previous_scale.to_bits()
    }
}

/// Stateful GPU-budget resolution controller matching C# `AdaptiveRenderScaleController`.
#[derive(Clone, Debug)]
pub struct AdaptiveRenderScaleController {
    settings: AdaptiveRenderScale,
    current_scale: f32,
    smoothed_gpu_ms: f64,
    last_gpu_ms: f64,
    has_valid_sample: bool,
    over_budget_streak: u32,
    under_budget_streak: u32,
    frames_since_change: u32,
    invalid_sample_count: u32,
    last_action: AdaptiveScaleAction,
}

impl Default for AdaptiveRenderScaleController {
    fn default() -> Self {
        Self::new(AdaptiveRenderScale::default())
    }
}

impl AdaptiveRenderScaleController {
    const READY_FRAMES: u32 = u32::MAX / 2;

    pub fn new(settings: AdaptiveRenderScale) -> Self {
        let mut controller = Self {
            settings: AdaptiveRenderScale::default(),
            current_scale: AdaptiveRenderScale::DEFAULT_MAX_SCALE,
            smoothed_gpu_ms: 0.0,
            last_gpu_ms: 0.0,
            has_valid_sample: false,
            over_budget_streak: 0,
            under_budget_streak: 0,
            frames_since_change: Self::READY_FRAMES,
            invalid_sample_count: 0,
            last_action: AdaptiveScaleAction::None,
        };
        controller.reset(settings);
        controller
    }

    pub fn settings(&self) -> AdaptiveRenderScale {
        self.settings
    }

    pub fn current_scale(&self) -> f32 {
        self.current_scale
    }

    pub fn smoothed_gpu_ms(&self) -> f64 {
        self.smoothed_gpu_ms
    }

    pub fn has_valid_sample(&self) -> bool {
        self.has_valid_sample
    }

    pub fn state(&self, active: bool) -> AdaptiveRenderScaleState {
        if !active {
            return AdaptiveRenderScaleState::INACTIVE;
        }
        AdaptiveRenderScaleState {
            active: true,
            scale: self.current_scale,
            target_gpu_ms: self.settings.target_gpu_ms,
            smoothed_gpu_ms: self.smoothed_gpu_ms,
            last_gpu_ms: self.last_gpu_ms,
            has_valid_sample: self.has_valid_sample,
            last_action: self.last_action,
            over_budget_streak: self.over_budget_streak,
            under_budget_streak: self.under_budget_streak,
            frames_since_change: self.frames_since_change,
            invalid_sample_count: self.invalid_sample_count,
        }
    }

    pub fn configure(&mut self, settings: AdaptiveRenderScale) {
        let next = settings.sanitized();
        if next == self.settings {
            return;
        }
        let thresholds_changed = next.target_gpu_ms.to_bits()
            != self.settings.target_gpu_ms.to_bits()
            || next.scale_down_threshold_ratio.to_bits()
                != self.settings.scale_down_threshold_ratio.to_bits()
            || next.scale_up_threshold_ratio.to_bits()
                != self.settings.scale_up_threshold_ratio.to_bits();

        self.settings = next;
        let clamped = self.current_scale.clamp(next.min_scale, next.max_scale);
        if clamped.to_bits() != self.current_scale.to_bits() {
            self.current_scale = clamped;
            self.reset_after_scale_change();
        } else if thresholds_changed {
            self.over_budget_streak = 0;
            self.under_budget_streak = 0;
        }
    }

    pub fn reset(&mut self, settings: AdaptiveRenderScale) {
        self.settings = settings.sanitized();
        self.current_scale = self.settings.resolve_initial_scale();
        self.smoothed_gpu_ms = 0.0;
        self.last_gpu_ms = 0.0;
        self.has_valid_sample = false;
        self.over_budget_streak = 0;
        self.under_budget_streak = 0;
        self.frames_since_change = Self::READY_FRAMES;
        self.invalid_sample_count = 0;
        self.last_action = AdaptiveScaleAction::None;
    }

    pub fn set_scale(&mut self, scale: f32) {
        if !scale.is_finite() || scale <= 0.0 {
            return;
        }
        let clamped = scale.clamp(self.settings.min_scale, self.settings.max_scale);
        if clamped.to_bits() == self.current_scale.to_bits() {
            return;
        }
        self.current_scale = clamped;
        self.reset_after_scale_change();
    }

    pub fn update(&mut self, gpu_frame_ms: f64) -> AdaptiveScaleUpdate {
        let previous_scale = self.current_scale;
        if !gpu_frame_ms.is_finite()
            || gpu_frame_ms <= 0.0
            || gpu_frame_ms > self.settings.max_valid_gpu_ms
        {
            self.invalid_sample_count = self.invalid_sample_count.saturating_add(1);
            self.last_action = AdaptiveScaleAction::IgnoredInvalid;
            return AdaptiveScaleUpdate {
                scale: self.current_scale,
                previous_scale,
                action: self.last_action,
                smoothed_gpu_ms: self.smoothed_gpu_ms,
            };
        }

        self.last_gpu_ms = gpu_frame_ms;

        let settle_frames = self
            .settings
            .scale_down_cooldown_frames
            .min(self.settings.scale_up_cooldown_frames);
        if self.frames_since_change < settle_frames {
            self.frames_since_change = self.frames_since_change.saturating_add(1);
            self.last_action = AdaptiveScaleAction::Cooldown;
            return AdaptiveScaleUpdate {
                scale: self.current_scale,
                previous_scale,
                action: self.last_action,
                smoothed_gpu_ms: self.smoothed_gpu_ms,
            };
        }

        self.smoothed_gpu_ms = if self.has_valid_sample {
            self.smoothed_gpu_ms + self.settings.smoothing * (gpu_frame_ms - self.smoothed_gpu_ms)
        } else {
            gpu_frame_ms
        };
        self.has_valid_sample = true;

        let down_threshold = self.settings.scale_down_threshold_ms();
        let up_threshold = self.settings.scale_up_threshold_ms();

        if self.smoothed_gpu_ms > down_threshold {
            self.over_budget_streak = self.over_budget_streak.saturating_add(1);
            self.under_budget_streak = 0;

            if self.current_scale <= self.settings.min_scale {
                self.frames_since_change = self.frames_since_change.saturating_add(1);
                self.last_action = AdaptiveScaleAction::Held;
                return AdaptiveScaleUpdate {
                    scale: self.current_scale,
                    previous_scale,
                    action: self.last_action,
                    smoothed_gpu_ms: self.smoothed_gpu_ms,
                };
            }
            if self.frames_since_change < self.settings.scale_down_cooldown_frames {
                self.frames_since_change = self.frames_since_change.saturating_add(1);
                self.last_action = AdaptiveScaleAction::Cooldown;
                return AdaptiveScaleUpdate {
                    scale: self.current_scale,
                    previous_scale,
                    action: self.last_action,
                    smoothed_gpu_ms: self.smoothed_gpu_ms,
                };
            }
            if self.over_budget_streak >= self.settings.scale_down_samples {
                let next_scale = Self::compute_scale_down(
                    self.current_scale,
                    self.smoothed_gpu_ms,
                    self.settings,
                );
                if next_scale < self.current_scale {
                    let trigger_smoothed = self.smoothed_gpu_ms;
                    self.current_scale = next_scale;
                    self.reset_after_scale_change();
                    self.last_action = AdaptiveScaleAction::ScaledDown;
                    return AdaptiveScaleUpdate {
                        scale: self.current_scale,
                        previous_scale,
                        action: self.last_action,
                        smoothed_gpu_ms: trigger_smoothed,
                    };
                }
            }
            self.frames_since_change = self.frames_since_change.saturating_add(1);
            self.last_action = AdaptiveScaleAction::Held;
            return AdaptiveScaleUpdate {
                scale: self.current_scale,
                previous_scale,
                action: self.last_action,
                smoothed_gpu_ms: self.smoothed_gpu_ms,
            };
        }

        if self.smoothed_gpu_ms < up_threshold {
            self.under_budget_streak = self.under_budget_streak.saturating_add(1);
            self.over_budget_streak = 0;

            if self.current_scale >= self.settings.max_scale {
                self.frames_since_change = self.frames_since_change.saturating_add(1);
                self.last_action = AdaptiveScaleAction::Held;
                return AdaptiveScaleUpdate {
                    scale: self.current_scale,
                    previous_scale,
                    action: self.last_action,
                    smoothed_gpu_ms: self.smoothed_gpu_ms,
                };
            }
            if self.frames_since_change < self.settings.scale_up_cooldown_frames {
                self.frames_since_change = self.frames_since_change.saturating_add(1);
                self.last_action = AdaptiveScaleAction::Cooldown;
                return AdaptiveScaleUpdate {
                    scale: self.current_scale,
                    previous_scale,
                    action: self.last_action,
                    smoothed_gpu_ms: self.smoothed_gpu_ms,
                };
            }
            if self.under_budget_streak >= self.settings.scale_up_samples {
                let next_scale =
                    Self::compute_scale_up(self.current_scale, self.smoothed_gpu_ms, self.settings);
                if next_scale > self.current_scale {
                    let trigger_smoothed = self.smoothed_gpu_ms;
                    self.current_scale = next_scale;
                    self.reset_after_scale_change();
                    self.last_action = AdaptiveScaleAction::ScaledUp;
                    return AdaptiveScaleUpdate {
                        scale: self.current_scale,
                        previous_scale,
                        action: self.last_action,
                        smoothed_gpu_ms: trigger_smoothed,
                    };
                }
            }
            self.frames_since_change = self.frames_since_change.saturating_add(1);
            self.last_action = AdaptiveScaleAction::Held;
            return AdaptiveScaleUpdate {
                scale: self.current_scale,
                previous_scale,
                action: self.last_action,
                smoothed_gpu_ms: self.smoothed_gpu_ms,
            };
        }

        self.over_budget_streak = 0;
        self.under_budget_streak = 0;
        self.frames_since_change = self.frames_since_change.saturating_add(1);
        self.last_action = AdaptiveScaleAction::Held;
        AdaptiveScaleUpdate {
            scale: self.current_scale,
            previous_scale,
            action: self.last_action,
            smoothed_gpu_ms: self.smoothed_gpu_ms,
        }
    }

    fn reset_after_scale_change(&mut self) {
        self.over_budget_streak = 0;
        self.under_budget_streak = 0;
        self.frames_since_change = 0;
        self.has_valid_sample = false;
        self.smoothed_gpu_ms = 0.0;
    }

    fn compute_scale_down(
        current_scale: f32,
        smoothed_gpu_ms: f64,
        settings: AdaptiveRenderScale,
    ) -> f32 {
        let ideal_scale =
            f64::from(current_scale) * (settings.target_gpu_ms / smoothed_gpu_ms).sqrt();
        let raw_drop = (f64::from(current_scale) - ideal_scale).max(0.0);
        let step = f64::from(settings.step);
        let max_steps = ((f64::from(settings.max_step_down) / step) + 1e-4)
            .floor()
            .max(1.0) as i32;
        let steps = ((raw_drop / step) - 1e-4)
            .ceil()
            .clamp(1.0, max_steps as f64) as i32;
        let delta = f64::from(settings.max_step_down).min(f64::from(steps) * step);
        let rounded = (((f64::from(current_scale) - delta) * 10_000.0).round() / 10_000.0) as f32;
        rounded.clamp(settings.min_scale, settings.max_scale)
    }

    fn compute_scale_up(
        current_scale: f32,
        smoothed_gpu_ms: f64,
        settings: AdaptiveRenderScale,
    ) -> f32 {
        let headroom_target = settings.scale_up_threshold_ms();
        let ideal_scale = f64::from(current_scale) * (headroom_target / smoothed_gpu_ms).sqrt();
        let raw_rise = (ideal_scale - f64::from(current_scale)).max(0.0);
        let step = f64::from(settings.step);
        let max_steps = ((f64::from(settings.max_step_up) / step) + 1e-4)
            .floor()
            .max(1.0) as i32;
        let steps = ((raw_rise / step) + 1e-4)
            .floor()
            .clamp(1.0, max_steps as f64) as i32;
        let delta = f64::from(settings.max_step_up).min(f64::from(steps) * step);
        let rounded = (((f64::from(current_scale) + delta) * 10_000.0).round() / 10_000.0) as f32;
        rounded.clamp(settings.min_scale, settings.max_scale)
    }
}

/// Complete render scale and `FrameScaler` configuration for [`crate::presentation::Presentation2D`].
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RenderScale2D {
    pub policy: RenderScalePolicy2D,
    /// Manual render scale factor in `[0.25, 1.0]` (used when `policy == Manual`).
    pub scale: f32,
    /// Short-edge target in pixels (used when `policy == Automatic`, default `720`).
    pub short_edge: u32,
    /// Optional fixed offscreen pixel resolution and logical scale override (e.g. crisp pixel art).
    pub fixed_resolution: Option<([u32; 2], f32)>,
    pub fit: ResolveFit,
    pub filter: ResolveFilter,
    /// Spatial scaler mode (`Point`, `Linear`, `Cas`, `Fxaa`). `None` uses plain resolve filtering.
    pub scaler_mode: Option<FrameScalerMode>,
    /// CAS sharpening strength in `[0.0, 1.0]`.
    pub sharpness: f32,
    /// Behavior when CAS exceeds its 4x area reach.
    pub beyond_limit: UpscaleLimit,
    /// Enables spatial FXAA edge anti-aliasing before scaling or at native output.
    pub fxaa: bool,
    pub fxaa_relative_threshold: f32,
    pub fxaa_absolute_threshold: f32,
    pub density: DensityRenderScale,
    pub adaptive: AdaptiveRenderScale,
    /// Optional per-frame GPU time measurement (ms) fed to [`AdaptiveRenderScaleController`].
    pub gpu_frame_ms: Option<f64>,
}

impl Default for RenderScale2D {
    fn default() -> Self {
        Self::native()
    }
}

impl RenderScale2D {
    pub fn native() -> Self {
        Self {
            policy: RenderScalePolicy2D::Native,
            scale: 1.0,
            short_edge: DEFAULT_SHORT_EDGE,
            fixed_resolution: None,
            fit: ResolveFit::Stretch,
            filter: ResolveFilter::Linear,
            scaler_mode: Some(FrameScalerMode::Cas),
            sharpness: 0.0,
            beyond_limit: UpscaleLimit::Prepass,
            fxaa: false,
            fxaa_relative_threshold: 0.166,
            fxaa_absolute_threshold: 0.0833,
            density: DensityRenderScale::default(),
            adaptive: AdaptiveRenderScale::default(),
            gpu_frame_ms: None,
        }
    }

    pub fn auto() -> Self {
        Self {
            policy: RenderScalePolicy2D::Automatic,
            ..Self::native()
        }
    }

    pub fn short_edge_of(pixels: u32) -> Self {
        Self {
            policy: RenderScalePolicy2D::Automatic,
            short_edge: pixels,
            ..Self::native()
        }
    }

    pub fn at(scale: f32) -> Self {
        Self {
            policy: RenderScalePolicy2D::Manual,
            scale,
            ..Self::native()
        }
    }

    pub fn fixed(width: u32, height: u32, scale: f32) -> Self {
        Self {
            fixed_resolution: Some(([width.max(1), height.max(1)], scale)),
            ..Self::native()
        }
    }

    pub fn density(policy: DensityRenderScale) -> Self {
        Self {
            policy: RenderScalePolicy2D::Density,
            density: policy,
            ..Self::native()
        }
    }

    pub fn adaptive_budget(
        policy: AdaptiveRenderScale,
        scaler_mode: FrameScalerMode,
        sharpness: f32,
    ) -> Self {
        Self {
            policy: RenderScalePolicy2D::Adaptive,
            adaptive: policy.sanitized(),
            scaler_mode: Some(scaler_mode),
            sharpness,
            ..Self::native()
        }
    }

    pub fn with_scaler(mut self, mode: Option<FrameScalerMode>) -> Self {
        self.scaler_mode = mode;
        self
    }

    pub fn with_sharpness(mut self, sharpness: f32) -> Self {
        self.sharpness = sharpness;
        self
    }

    pub fn with_beyond_limit(mut self, limit: UpscaleLimit) -> Self {
        self.beyond_limit = limit;
        self
    }

    pub fn with_fxaa(mut self, enabled: bool) -> Self {
        self.fxaa = enabled;
        self
    }

    pub fn with_fit(mut self, fit: ResolveFit) -> Self {
        self.fit = fit;
        self
    }

    pub fn with_filter(mut self, filter: ResolveFilter) -> Self {
        self.filter = filter;
        self
    }

    pub fn with_gpu_frame_ms(mut self, gpu_frame_ms: f64) -> Self {
        self.gpu_frame_ms = Some(gpu_frame_ms);
        self
    }

    pub fn sanitized(self) -> Self {
        let scale = if self.scale.is_finite() && self.scale > 0.0 {
            self.scale.clamp(SMALLEST_RENDER_SCALE, 1.0)
        } else {
            1.0
        };
        let sharpness = if self.sharpness.is_finite() {
            self.sharpness.clamp(0.0, 1.0)
        } else {
            0.0
        };
        let short_edge = if self.short_edge == 0 {
            DEFAULT_SHORT_EDGE
        } else {
            self.short_edge.clamp(FEWEST_SHORT_EDGE, 16_384)
        };
        let fxaa_relative_threshold = if self.fxaa_relative_threshold.is_finite() {
            self.fxaa_relative_threshold.clamp(0.01, 1.0)
        } else {
            0.166
        };
        let fxaa_absolute_threshold = if self.fxaa_absolute_threshold.is_finite() {
            self.fxaa_absolute_threshold.clamp(0.001, 0.5)
        } else {
            0.0833
        };
        let fixed_resolution = self.fixed_resolution.map(|([w, h], s)| {
            let clean_s = if s.is_finite() && s > 0.0 { s } else { 1.0 };
            ([w.max(1), h.max(1)], clean_s)
        });
        Self {
            policy: self.policy,
            scale,
            short_edge,
            fixed_resolution,
            fit: self.fit,
            filter: self.filter,
            scaler_mode: self.scaler_mode,
            sharpness,
            beyond_limit: self.beyond_limit,
            fxaa: self.fxaa,
            fxaa_relative_threshold,
            fxaa_absolute_threshold,
            density: self.density.sanitized(),
            adaptive: self.adaptive.sanitized(),
            gpu_frame_ms: self.gpu_frame_ms,
        }
    }

    pub fn target_resolution(self) -> TargetResolution {
        let s = self.sanitized();
        if let Some((extent, scale)) = s.fixed_resolution {
            return TargetResolution::Fixed { extent, scale };
        }
        let render_scale = match s.policy {
            RenderScalePolicy2D::Manual => s.scale,
            _ => 1.0,
        };
        TargetResolution::FollowWindow { render_scale }
    }
}

/// Resolved dimensions and effective scaler choice for a single frame, matching C# `RenderScalePlan`.
#[derive(Clone, Debug, PartialEq)]
pub struct RenderScalePlan2D {
    pub output_extent: [u32; 2],
    pub scene_extent: [u32; 2],
    pub density: f32,
    pub policy: RenderScalePolicy2D,
    pub requested_scale: f32,
    pub effective_scale: f32,
    pub requested_scaler: Option<FrameScalerMode>,
    pub effective_scaler: Option<FrameScalerMode>,
    /// Registered custom spatial upscaler name when `custom_upscaler` is active for this frame.
    pub effective_custom: Option<&'static str>,
    pub sharpness: f32,
    pub prepass_extent: Option<[u32; 2]>,
    pub fallback: Option<&'static str>,
}

impl RenderScalePlan2D {
    pub fn active(&self) -> bool {
        self.scene_extent != self.output_extent
    }

    /// Replaces a generic missing-custom-upscaler fallback reason with a more specific
    /// custom-upscaler lifecycle reason (such as async validation in flight or shader validation failure).
    pub fn with_custom_fallback(
        mut self,
        reason: &'static str,
        beyond_limit_reason: &'static str,
    ) -> Self {
        if self.effective_custom.is_none() {
            if self.fallback == Some(CUSTOM_UNAVAILABLE) {
                self.fallback = Some(reason);
            } else if self.fallback == Some(CUSTOM_UNAVAILABLE_BEYOND_LIMIT) {
                self.fallback = Some(beyond_limit_reason);
            }
        }
        self
    }

    pub fn compute(
        requested: RenderScale2D,
        output_extent: [u32; 2],
        density: f32,
        max_texture_size: u32,
        adaptive_scale: Option<f32>,
    ) -> Self {
        let settings = requested.sanitized();
        let density = if density.is_finite() && density > 0.0 {
            density
        } else {
            1.0
        };
        let [out_w, out_h] = output_extent;
        if out_w == 0 || out_h == 0 {
            return Self {
                output_extent,
                scene_extent: output_extent,
                density,
                policy: settings.policy,
                requested_scale: 1.0,
                effective_scale: 1.0,
                requested_scaler: settings.scaler_mode,
                effective_scaler: settings.scaler_mode,
                effective_custom: None,
                sharpness: settings.sharpness,
                prepass_extent: None,
                fallback: None,
            };
        }

        let limit = max_texture_size.max(1);
        let (scene_extent, requested_scale) = if let Some((extent, _)) = settings.fixed_resolution {
            let clamped = [extent[0].clamp(1, limit), extent[1].clamp(1, limit)];
            let ratio = (clamped[0] as f32 / out_w as f32).min(clamped[1] as f32 / out_h as f32);
            (clamped, ratio)
        } else if settings.policy == RenderScalePolicy2D::Automatic {
            let (sw, sh) = short_edge_extent(out_w, out_h, settings.short_edge);
            let short_side = out_w.min(out_h);
            let scale = if short_side == 0 {
                1.0
            } else {
                sw.min(sh) as f32 / short_side as f32
            };
            ([sw.min(limit), sh.min(limit)], scale)
        } else {
            let scale = match settings.policy {
                RenderScalePolicy2D::Native => 1.0,
                RenderScalePolicy2D::Manual => settings.scale,
                RenderScalePolicy2D::Density => settings.density.scale_for(out_w, out_h, density),
                RenderScalePolicy2D::Adaptive => adaptive_scale
                    .filter(|v| v.is_finite() && *v > 0.0)
                    .unwrap_or_else(|| settings.adaptive.resolve_initial_scale())
                    .clamp(settings.adaptive.min_scale, settings.adaptive.max_scale),
                RenderScalePolicy2D::Automatic => unreachable!(),
            };
            (
                [
                    shrink_extent(out_w, scale, limit),
                    shrink_extent(out_h, scale, limit),
                ],
                scale,
            )
        };

        let mut effective_scaler = settings.scaler_mode;
        let mut prepass_extent = None;
        let mut fallback = None;

        if effective_scaler.is_some_and(FrameScalerMode::has_reach_limit)
            && scene_extent != output_extent
            && !CasConstants::supports_scaling(
                out_w as f32,
                out_h as f32,
                scene_extent[0] as f32,
                scene_extent[1] as f32,
            )
        {
            if settings.beyond_limit == UpscaleLimit::Prepass {
                prepass_extent = Some(CasConstants::cas_reach(
                    out_w,
                    out_h,
                    scene_extent[0],
                    scene_extent[1],
                ));
            } else {
                effective_scaler = Some(FrameScalerMode::Linear);
                fallback = Some(if settings.scaler_mode == Some(FrameScalerMode::Fsr1) {
                    "FSR 1 exceeds 4x area limit; using bilinear fallback"
                } else {
                    "CAS exceeds 4x area limit; using bilinear fallback"
                });
            }
        }

        let effective_scale = if out_w == 0 || out_h == 0 {
            1.0
        } else {
            (scene_extent[0] as f32 / out_w as f32).min(scene_extent[1] as f32 / out_h as f32)
        };

        Self {
            output_extent,
            scene_extent,
            density,
            policy: settings.policy,
            requested_scale,
            effective_scale,
            requested_scaler: settings.scaler_mode,
            effective_scaler,
            effective_custom: None,
            sharpness: settings.sharpness,
            prepass_extent,
            fallback,
        }
    }
}

fn short_edge_extent(output_w: u32, output_h: u32, short_edge: u32) -> (u32, u32) {
    let short_side = output_w.min(output_h);
    if short_side <= short_edge {
        return (output_w, output_h);
    }
    if output_w <= output_h {
        let long = ((f64::from(output_h) * f64::from(short_edge)) / f64::from(output_w))
            .round()
            .max(1.0) as u32;
        (short_edge.max(1), long)
    } else {
        let long = ((f64::from(output_w) * f64::from(short_edge)) / f64::from(output_h))
            .round()
            .max(1.0) as u32;
        (long, short_edge.max(1))
    }
}

fn shrink_extent(output: u32, scale: f32, max_texture_size: u32) -> u32 {
    if scale >= 1.0 {
        return output.min(max_texture_size).max(1);
    }
    let scaled = (f64::from(output) * f64::from(scale)).round() as u32;
    scaled.clamp(1, output.min(max_texture_size).max(1))
}
