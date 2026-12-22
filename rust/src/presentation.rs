//! Ergonomic 2D presentation configuration for per-app and per-frame rendering in `GameEngine`.
//!
//! Exposes [`Presentation2D`] (cloneable and defaultable) covering render tier, composition mode
//! (separate unlit UI-last vs whole-frame offscreen), C# `FrameScaler` (CAS/FXAA/Linear/Point,
//! density & GPU-budget adaptive render scale), post-processing (`BlurEffect`, `BloomEffect`,
//! `ExposureEffect`, `TintVignetteEffect`, `CrtEffect`), GPU screen transitions (`Fade`,
//! `Crossfade`, `Blur`, `Rot`), and clipped UI glass panes (`GlassEffect`).

mod display_color;
#[path = "presentation/scaling.rs"]
pub mod scaling;
pub use display_color::{DisplayColorStatus, HdrFallback, HdrPreference};

#[cfg(feature = "gameplay")]
use glam::Affine2;
use glam::Vec2;
use horizon_core::{Color, Rect};
#[cfg(feature = "gameplay")]
use horizon_graphics::BlendMode;
use horizon_graphics::Canvas;
#[cfg(feature = "gameplay")]
use horizon_particles::{GpuParticleSimulator, ParticleStyle};
#[cfg(feature = "gameplay")]
use std::sync::Arc;

pub use crate::pipeline2d::{
    CompositionMode2D, ExposureEffect, ExposureParams, FrameScalerMode, GlassEffect, GlassOptics,
    GlassParams, GlassStyle, RenderPipeline, ResolveFilter, ResolveFit, ResolveTransform,
    SPATIAL_UPSCALE_WGSL_HEADER, SpatialUpscale, SpatialUpscaler, SpatialUpscalerStatus,
    TargetPoolConfig, TargetResolution, TintVignetteEffect, TintVignetteParams, TransitionCurve,
    TransitionKind, TransitionSpec2D, UpscaleLimit,
};
pub use scaling::{
    AdaptiveRenderScale, AdaptiveRenderScaleController, AdaptiveRenderScaleState,
    AdaptiveScaleAction, AdaptiveScaleUpdate, CUSTOM_COMPILE_FAILED,
    CUSTOM_COMPILE_FAILED_BEYOND_LIMIT, CUSTOM_UNAVAILABLE, CUSTOM_UNAVAILABLE_BEYOND_LIMIT,
    CUSTOM_UNSUPPORTED, CUSTOM_UNSUPPORTED_BEYOND_LIMIT, CUSTOM_VALIDATING,
    CUSTOM_VALIDATING_BEYOND_LIMIT, DEFAULT_SHORT_EDGE, DensityRenderScale, FEWEST_SHORT_EDGE,
    RenderScale2D, RenderScaleChoice, RenderScaleEnvironment, RenderScaleFrame, RenderScalePlan2D,
    RenderScalePolicy2D, RenderScaleStep, RenderScaleStepper, SMALLEST_RENDER_SCALE,
    resolve_available_plan,
};

/// Per-output scale planning shared by the renderer and headless presentation hosts.
/// Layout queries never consume samples. Pass the same frame number for repeated
/// decisions about one acquired image.
#[derive(Default)]
pub struct RenderScaleHost {
    pub(crate) stepper: RenderScaleStepper,
    plan: Option<RenderScalePlan2D>,
}

impl RenderScaleHost {
    pub fn plan(&self) -> Option<&RenderScalePlan2D> {
        self.plan.as_ref()
    }

    pub fn adaptive_state(&self) -> AdaptiveRenderScaleState {
        self.stepper.adaptive_state()
    }

    pub fn step(&mut self, choice: RenderScaleChoice, frame: RenderScaleFrame) -> RenderScaleStep {
        // The stock WGSL renderer provides every built-in mode.
        self.step_with_availability(choice, frame, |_| true)
    }

    /// Resolve missing passes without changing the user's requested settings.
    pub fn step_with_availability(
        &mut self,
        choice: RenderScaleChoice,
        frame: RenderScaleFrame,
        available: impl Fn(FrameScalerMode) -> bool,
    ) -> RenderScaleStep {
        self.step_with_custom(choice, frame, available, None)
    }

    /// Resolve a frame plan considering an optional registered [`SpatialUpscaler`].
    ///
    /// When `choice.custom_upscaler` is requested:
    /// - If `custom` is `Some` and either the plan is inactive (native size) or
    ///   `custom.supports(...)` returns `true`, `plan.effective_custom` is set to
    ///   `Some(custom.name())`, `plan.effective_scaler` becomes `None` when active,
    ///   and `plan.fallback` is `None`.
    /// - Otherwise falls back to CAS (or bilinear beyond CAS's 4x area limit / if CAS
    ///   is unavailable) with an explicit fallback reason while preserving `choice`.
    pub fn step_with_custom(
        &mut self,
        choice: RenderScaleChoice,
        mut frame: RenderScaleFrame,
        available: impl Fn(FrameScalerMode) -> bool,
        custom: Option<&dyn SpatialUpscaler>,
    ) -> RenderScaleStep {
        if let Some(ms) = choice.scale.gpu_frame_ms {
            frame.gpu_frame_ms = ms;
        }
        let mut settings = choice.scale;
        if choice.custom_upscaler {
            settings.scaler_mode = Some(FrameScalerMode::Cas);
        }
        let mut step = self.stepper.step(settings, frame, available);
        if choice.custom_upscaler {
            if let Some(upscaler) = custom {
                let pass = SpatialUpscale::new(
                    step.plan.scene_extent,
                    step.plan.output_extent,
                    step.plan.sharpness,
                );
                if !step.plan.active() || upscaler.supports(pass) {
                    step.plan.effective_custom = Some(upscaler.name());
                    if step.plan.active() {
                        step.plan.effective_scaler = None;
                        step.plan.prepass_extent = None;
                    }
                    step.plan.fallback = None;
                } else {
                    Self::apply_custom_fallback(
                        &mut step.plan,
                        settings,
                        frame,
                        self.stepper.adaptive_scale(),
                        CUSTOM_UNSUPPORTED,
                        CUSTOM_UNSUPPORTED_BEYOND_LIMIT,
                    );
                }
            } else {
                Self::apply_custom_fallback(
                    &mut step.plan,
                    settings,
                    frame,
                    self.stepper.adaptive_scale(),
                    CUSTOM_UNAVAILABLE,
                    CUSTOM_UNAVAILABLE_BEYOND_LIMIT,
                );
            }
        }
        step.changed = self.plan.as_ref() != Some(&step.plan);
        if step.changed {
            self.plan = Some(step.plan.clone());
        }
        step
    }

    fn apply_custom_fallback(
        plan: &mut RenderScalePlan2D,
        settings: RenderScale2D,
        frame: RenderScaleFrame,
        adaptive_scale: Option<f32>,
        reason: &'static str,
        beyond_limit_reason: &'static str,
    ) {
        if plan.fallback.is_none() {
            plan.fallback = Some(reason);
        } else {
            // Preserve a more specific backend failure if CAS itself was unavailable.
            let requested = RenderScalePlan2D::compute(
                settings,
                frame.output_extent,
                frame.density,
                frame.max_texture_size,
                adaptive_scale,
            );
            if plan.fallback == requested.fallback {
                plan.fallback = Some(beyond_limit_reason);
            }
        }
    }
}

/// Parameters for `horizon_graphics::effects::BlurEffect`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BlurParams2D {
    pub enabled: bool,
    pub radius: f32,
    pub passes: u32,
}

impl Default for BlurParams2D {
    fn default() -> Self {
        Self {
            enabled: false,
            radius: 8.0,
            passes: 2,
        }
    }
}

impl BlurParams2D {
    pub fn new(radius: f32) -> Self {
        Self {
            enabled: true,
            radius,
            passes: 2,
        }
    }

    pub fn is_active(&self) -> bool {
        self.enabled && self.radius.is_finite() && self.radius >= 0.01
    }
}

/// Parameters for `horizon_graphics::effects::BloomEffect`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BloomParams2D {
    pub enabled: bool,
    pub threshold_value: f32,
    pub intensity: f32,
    pub passes: u32,
}

impl Default for BloomParams2D {
    fn default() -> Self {
        Self {
            enabled: false,
            threshold_value: 0.8,
            intensity: 0.35,
            passes: 2,
        }
    }
}

impl BloomParams2D {
    pub fn new(threshold_value: f32, intensity: f32) -> Self {
        Self {
            enabled: true,
            threshold_value,
            intensity,
            passes: 2,
        }
    }

    pub fn is_active(&self) -> bool {
        self.enabled && self.intensity.is_finite() && self.intensity > 0.0
    }
}

/// Parameters for `horizon_graphics::effects::CrtEffect`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CrtParams2D {
    pub enabled: bool,
    pub pixel_size: f32,
    pub resolution: Option<[u32; 2]>,
    pub scanline_hardness: f32,
    pub bloom_hardness: f32,
    pub max_bloom: f32,
    pub pixel_hardness: f32,
    pub warp: [f32; 2],
}

impl Default for CrtParams2D {
    fn default() -> Self {
        Self {
            enabled: false,
            pixel_size: 1.0,
            resolution: None,
            scanline_hardness: -12.0,
            bloom_hardness: -3.0,
            max_bloom: 1.0,
            pixel_hardness: -3.0,
            warp: [1.0 / 32.0, 1.0 / 24.0],
        }
    }
}

impl CrtParams2D {
    pub fn new() -> Self {
        Self {
            enabled: true,
            ..Self::default()
        }
    }

    pub fn is_active(&self) -> bool {
        self.enabled
    }
}

/// An ordered post-processing pass descriptor backed by `horizon_graphics::effects` or [`ExposureEffect`].
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum PostEffect2D {
    Blur(BlurParams2D),
    Bloom(BloomParams2D),
    Exposure(ExposureParams),
    TintVignette(TintVignetteParams),
    Crt(CrtParams2D),
}

impl PostEffect2D {
    pub fn is_active(&self) -> bool {
        match self {
            Self::Blur(p) => p.is_active(),
            Self::Bloom(p) => p.is_active(),
            Self::Exposure(p) => !p.is_identity(),
            Self::TintVignette(p) => !is_tint_vignette_identity(p),
            Self::Crt(p) => p.is_active(),
        }
    }
}

fn is_tint_vignette_identity(p: &TintVignetteParams) -> bool {
    let near = |a: f32, b: f32| a.is_finite() && (a - b).abs() <= 1e-4;
    near(p.tint.r, 1.0)
        && near(p.tint.g, 1.0)
        && near(p.tint.b, 1.0)
        && near(p.tint.a, 1.0)
        && (!p.overlay.a.is_finite() || p.overlay.a <= 1e-4)
        && (!p.vignette_intensity.is_finite() || p.vignette_intensity <= 1e-4)
        && near(p.brightness, 1.0)
        && near(p.saturation, 1.0)
}

/// Declarative world post-processing configuration for [`Presentation2D`].
///
/// Named slots run in C# canonical order (`blur` -> `bloom` -> `exposure` -> `tint_vignette` ->
/// `crt`), followed by any custom-ordered `extra` effects. Disabled or identity slots are bypassed
/// with zero GPU passes.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct PostEffects2D {
    pub blur: Option<BlurParams2D>,
    pub bloom: Option<BloomParams2D>,
    pub exposure: Option<ExposureParams>,
    pub tint_vignette: Option<TintVignetteParams>,
    pub crt: Option<CrtParams2D>,
    pub extra: Vec<PostEffect2D>,
}

impl PostEffects2D {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn clear(&mut self) {
        *self = Self::default();
    }

    pub fn is_active(&self) -> bool {
        self.blur.as_ref().is_some_and(BlurParams2D::is_active)
            || self.bloom.as_ref().is_some_and(BloomParams2D::is_active)
            || self.exposure.as_ref().is_some_and(|e| !e.is_identity())
            || self
                .tint_vignette
                .as_ref()
                .is_some_and(|t| !is_tint_vignette_identity(t))
            || self.crt.as_ref().is_some_and(CrtParams2D::is_active)
            || self.extra.iter().any(PostEffect2D::is_active)
    }

    pub fn push(&mut self, effect: PostEffect2D) {
        self.extra.push(effect);
    }

    pub fn active_effects(&self) -> Vec<PostEffect2D> {
        let mut out = Vec::with_capacity(5 + self.extra.len());
        if let Some(p) = self.blur
            && p.is_active()
        {
            out.push(PostEffect2D::Blur(p));
        }
        if let Some(p) = self.bloom
            && p.is_active()
        {
            out.push(PostEffect2D::Bloom(p));
        }
        if let Some(p) = self.exposure
            && !p.is_identity()
        {
            out.push(PostEffect2D::Exposure(p));
        }
        if let Some(p) = self.tint_vignette
            && !is_tint_vignette_identity(&p)
        {
            out.push(PostEffect2D::TintVignette(p));
        }
        if let Some(p) = self.crt
            && p.is_active()
        {
            out.push(PostEffect2D::Crt(p));
        }
        for effect in &self.extra {
            if effect.is_active() {
                out.push(*effect);
            }
        }
        out
    }
}

/// GPU transition driver attached to [`Presentation2D`].
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Transition2D {
    /// Automatically timed by `Pipeline2D` using `FrameInput2D::dt`. Changing `id` restarts it.
    Auto { id: u64, spec: TransitionSpec2D },
    /// Driven externally (e.g. by `SceneManager`) with explicit `[0, 1]` cover and phase.
    Manual {
        spec: TransitionSpec2D,
        cover: f32,
        arriving: bool,
    },
}

impl Transition2D {
    pub fn auto(id: u64, spec: TransitionSpec2D) -> Self {
        Self::Auto { id, spec }
    }

    pub fn manual(spec: TransitionSpec2D, cover: f32, arriving: bool) -> Self {
        Self::Manual {
            spec,
            cover: if cover.is_finite() {
                cover.clamp(0.0, 1.0)
            } else {
                0.0
            },
            arriving,
        }
    }
}

/// Clip-stack-aware collector of UI glass panes (`GlassParams`) for UI controls and runtime callers.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct GlassLayer2D {
    panes: Vec<GlassParams>,
    clip_stack: Vec<Option<Rect>>,
}

impl GlassLayer2D {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn clear(&mut self) {
        self.panes.clear();
        self.clip_stack.clear();
    }

    pub fn is_empty(&self) -> bool {
        self.panes.is_empty()
    }

    pub fn len(&self) -> usize {
        self.panes.len()
    }

    pub fn panes(&self) -> &[GlassParams] {
        &self.panes
    }

    pub fn current_clip(&self) -> Option<Rect> {
        self.clip_stack.last().copied().flatten()
    }

    /// Pushes a clip rectangle onto the glass clip stack, intersecting with any parent clip.
    /// Returns `false` if the effective clip region became empty (panes pushed until `pop_clip` are culled).
    pub fn push_clip(&mut self, rect: Rect) -> bool {
        let next = if !is_valid_rect(rect) || rect.is_empty() {
            None
        } else {
            match self.clip_stack.last() {
                None => Some(rect),
                Some(None) => None,
                Some(Some(parent)) => parent.intersection(rect).filter(|r| !r.is_empty()),
            }
        };
        self.clip_stack.push(next);
        next.is_some()
    }

    pub fn pop_clip(&mut self) {
        self.clip_stack.pop();
    }

    /// Runs `draw` with `rect` pushed onto the clip stack, mirroring `Canvas::clipped`.
    pub fn clipped(&mut self, rect: Rect, draw: impl FnOnce(&mut Self)) {
        self.push_clip(rect);
        draw(self);
        self.pop_clip();
    }

    /// Clips a single [`GlassParams`] to `clip`, returning `None` if empty or outside the clip.
    pub fn clip_pane_to(mut pane: GlassParams, clip: Rect) -> Option<GlassParams> {
        if !is_valid_pane(&pane) || !is_valid_rect(clip) || clip.is_empty() {
            return None;
        }
        let effective_clip = match pane.clip {
            Some(existing) if is_valid_rect(existing) && !existing.is_empty() => {
                existing.intersection(clip)?
            }
            Some(_) => return None,
            None => clip,
        };
        if effective_clip.is_empty() || !pane.rect.intersects(effective_clip) {
            return None;
        }
        pane.clip = Some(effective_clip);
        Some(pane)
    }

    /// Pushes a glass pane, applying any active clip from the clip stack and culling invisible panes.
    pub fn push(&mut self, mut pane: GlassParams) {
        if !is_valid_pane(&pane) {
            return;
        }
        match self.clip_stack.last() {
            Some(None) => return,
            Some(Some(stack_clip)) => {
                let Some(clipped) = Self::clip_pane_to(pane, *stack_clip) else {
                    return;
                };
                pane = clipped;
            }
            None => {
                if let Some(c) = pane.clip {
                    if !is_valid_rect(c) || c.is_empty() || !pane.rect.intersects(c) {
                        return;
                    }
                }
            }
        }
        self.panes.push(pane);
    }

    /// Pushes a glass pane clipped to `clip` (also intersected with any active clip stack).
    pub fn push_clipped(&mut self, pane: GlassParams, clip: Rect) {
        if let Some(clipped) = Self::clip_pane_to(pane, clip) {
            self.push(clipped);
        }
    }

    pub fn push_frosted(&mut self, rect: Rect, radius: f32, tint: Color) {
        self.push(
            GlassParams::frosted(rect)
                .with_radius(radius)
                .with_tint(tint),
        );
    }

    pub fn push_liquid(&mut self, rect: Rect, radius: f32, tint: Color) {
        self.push(
            GlassParams::liquid(rect)
                .with_radius(radius)
                .with_tint(tint),
        );
    }

    pub fn push_acrylic(&mut self, rect: Rect, radius: f32, tint: Color) {
        self.push(
            GlassParams::acrylic(rect)
                .with_radius(radius)
                .with_tint(tint),
        );
    }

    pub fn push_see_through_acrylic(&mut self, rect: Rect, radius: f32, tint: Color) {
        self.push(
            GlassParams::see_through_acrylic(rect)
                .with_radius(radius)
                .with_tint(tint),
        );
    }

    /// Clips all currently queued panes to `clip`, removing any that lie outside `clip`.
    pub fn clip_all(&mut self, clip: Rect) {
        let mut idx = 0;
        while idx < self.panes.len() {
            if let Some(clipped) = Self::clip_pane_to(self.panes[idx], clip) {
                self.panes[idx] = clipped;
                idx += 1;
            } else {
                self.panes.swap_remove(idx);
            }
        }
    }

    pub fn set_pointer(&mut self, pointer: Option<Vec2>) {
        if let Some(p) = pointer
            && p.x.is_finite()
            && p.y.is_finite()
        {
            for pane in &mut self.panes {
                if pane.pointer.is_none() {
                    pane.pointer = Some(p);
                }
            }
        }
    }

    pub fn set_headroom(&mut self, headroom: f32) {
        let h = if headroom.is_finite() {
            headroom.max(1.0)
        } else {
            1.0
        };
        for pane in &mut self.panes {
            pane.headroom = h;
        }
    }

    pub fn append(&mut self, other: &GlassLayer2D) {
        for &pane in &other.panes {
            self.push(pane);
        }
    }

    pub fn push_all(&mut self, panes: impl IntoIterator<Item = GlassParams>) {
        for pane in panes {
            self.push(pane);
        }
    }

    /// Appends all visible, clipped glass panes from a [`horizon_ui::Ui`].
    pub fn extend_from_ui(&mut self, ui: &horizon_ui::Ui) {
        self.push_all(ui.glass_panes());
    }
}

fn is_valid_rect(r: Rect) -> bool {
    r.x.is_finite() && r.y.is_finite() && r.width.is_finite() && r.height.is_finite()
}

fn is_valid_pane(p: &GlassParams) -> bool {
    p.opacity.is_finite() && p.opacity > 0.0 && is_valid_rect(p.rect) && !p.rect.is_empty()
}

/// Pipeline stage where a GPU particle source renders.
#[cfg(feature = "gameplay")]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum ParticleStage2D {
    /// Drawn after the world canvas and before deferred `Lighting2D` (lit by scene lights).
    #[default]
    BeforeLighting,
    /// Drawn after `Lighting2D` and before post-processing/bloom/transitions/scaler (emissive/glowing).
    AfterLighting,
    /// Drawn in screen space after `UiOverWorld` UI (unlit, at native UI DPI).
    UiOverlay,
}

/// Optional per-frame GPU compute simulation step executed by `Pipeline2D` before drawing.
#[cfg(feature = "gameplay")]
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ParticleStep2D {
    pub max_age: f32,
    pub gravity: Vec2,
    pub time_scale: f32,
}

#[cfg(feature = "gameplay")]
impl Default for ParticleStep2D {
    fn default() -> Self {
        Self {
            max_age: 2.5,
            gravity: Vec2::ZERO,
            time_scale: 1.0,
        }
    }
}

/// Registered GPU-simulated particle draw entry for [`Presentation2D`] and `Pipeline2D`.
#[cfg(feature = "gameplay")]
#[derive(Clone, Debug)]
pub struct GpuParticles2D {
    pub simulator: Arc<GpuParticleSimulator>,
    pub count: u32,
    pub style: ParticleStyle,
    pub transform: Affine2,
    pub blend: BlendMode,
    pub stage: ParticleStage2D,
    pub clip: Option<Rect>,
    pub step: Option<ParticleStep2D>,
}

#[cfg(feature = "gameplay")]
impl GpuParticles2D {
    pub fn new(simulator: Arc<GpuParticleSimulator>, count: u32, style: ParticleStyle) -> Self {
        Self {
            simulator,
            count,
            style,
            transform: Affine2::IDENTITY,
            blend: BlendMode::Alpha,
            stage: ParticleStage2D::BeforeLighting,
            clip: None,
            step: None,
        }
    }

    pub fn with_transform(mut self, transform: Affine2) -> Self {
        self.transform = transform;
        self
    }

    pub fn with_blend(mut self, blend: BlendMode) -> Self {
        self.blend = blend;
        self
    }

    pub fn with_stage(mut self, stage: ParticleStage2D) -> Self {
        self.stage = stage;
        self
    }

    /// Marks particles as emissive (`AfterLighting` + `BlendMode::Additive`), feeding bloom/post.
    pub fn emissive(mut self) -> Self {
        self.stage = ParticleStage2D::AfterLighting;
        self.blend = BlendMode::Additive;
        self
    }

    pub fn with_clip(mut self, clip: Rect) -> Self {
        self.clip = Some(clip);
        self
    }

    pub fn with_step(mut self, max_age: f32, gravity: Vec2) -> Self {
        self.step = Some(ParticleStep2D {
            max_age,
            gravity,
            time_scale: 1.0,
        });
        self
    }

    pub fn with_time_scale(mut self, time_scale: f32) -> Self {
        let mut step = self.step.unwrap_or_default();
        step.time_scale = time_scale;
        self.step = Some(step);
        self
    }
}

/// Complete per-app or per-frame 2D presentation configuration applied via
/// [`crate::pipeline2d::Pipeline2D::apply_presentation`].
#[derive(Clone, Debug)]
pub struct Presentation2D {
    pub pipeline: RenderPipeline,
    pub composition: CompositionMode2D,
    pub render_scale: RenderScale2D,
    /// Retain the requested custom backend while using the built-in fallback.
    pub custom_upscaler: bool,
    pub resolve_transform: ResolveTransform,
    pub lighting_enabled: bool,
    pub force_offscreen: bool,
    pub release_offscreen_on_direct: bool,
    pub outer_holds_picture: bool,
    pub depth_for_children: bool,
    pub pool: TargetPoolConfig,
    pub post: PostEffects2D,
    pub transition: Option<Transition2D>,
    pub glass: GlassLayer2D,
    /// Optional screen-space UI drawn behind [`Self::glass`] panes (while `Frame::ui_canvas` draws last on top).
    pub ui_under_glass: Option<Canvas>,
    /// Per-frame GPU particle draw entries (cleared each frame by [`Self::clear_frame_overlays`]).
    #[cfg(feature = "gameplay")]
    pub particles: Vec<GpuParticles2D>,
    /// Persistent per-app GPU particle draw entries preserved across frames.
    #[cfg(feature = "gameplay")]
    pub persistent_particles: Vec<GpuParticles2D>,
}

impl Default for Presentation2D {
    fn default() -> Self {
        Self {
            pipeline: RenderPipeline::Fancy,
            composition: CompositionMode2D::UiOverWorld,
            render_scale: RenderScale2D::default(),
            custom_upscaler: false,
            resolve_transform: ResolveTransform::IDENTITY,
            lighting_enabled: true,
            force_offscreen: false,
            release_offscreen_on_direct: true,
            outer_holds_picture: true,
            depth_for_children: false,
            pool: TargetPoolConfig::default(),
            post: PostEffects2D::default(),
            transition: None,
            glass: GlassLayer2D::default(),
            ui_under_glass: None,
            #[cfg(feature = "gameplay")]
            particles: Vec::new(),
            #[cfg(feature = "gameplay")]
            persistent_particles: Vec::new(),
        }
    }
}

impl Presentation2D {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn fast() -> Self {
        Self {
            pipeline: RenderPipeline::Fast,
            ..Self::default()
        }
    }

    pub fn fancy() -> Self {
        Self::default()
    }

    pub fn with_pipeline(mut self, pipeline: RenderPipeline) -> Self {
        self.pipeline = pipeline;
        self
    }

    pub fn with_composition(mut self, composition: CompositionMode2D) -> Self {
        self.composition = composition;
        self
    }

    pub fn with_render_scale(mut self, render_scale: RenderScale2D) -> Self {
        self.render_scale = render_scale;
        self.custom_upscaler = false;
        self
    }

    pub fn with_scale_choice(mut self, choice: RenderScaleChoice) -> Self {
        self.composition = choice.composition;
        self.render_scale = choice.scale;
        self.custom_upscaler = choice.custom_upscaler;
        if self.custom_upscaler {
            self.render_scale.scaler_mode = Some(FrameScalerMode::Cas);
        }
        self
    }

    pub fn scale_choice(&self) -> RenderScaleChoice {
        RenderScaleChoice {
            scale: self.render_scale,
            composition: self.composition,
            custom_upscaler: self.custom_upscaler
                && self.render_scale.scaler_mode == Some(FrameScalerMode::Cas),
        }
    }

    pub fn with_resolve_transform(mut self, transform: ResolveTransform) -> Self {
        self.resolve_transform = transform;
        self
    }

    pub fn with_blur(mut self, radius: f32, passes: u32) -> Self {
        self.post.blur = Some(BlurParams2D {
            enabled: true,
            radius,
            passes,
        });
        self
    }

    pub fn with_bloom(mut self, threshold_value: f32, intensity: f32, passes: u32) -> Self {
        self.post.bloom = Some(BloomParams2D {
            enabled: true,
            threshold_value,
            intensity,
            passes,
        });
        self
    }

    pub fn with_exposure(mut self, exposure: ExposureParams) -> Self {
        self.post.exposure = Some(exposure);
        self
    }

    pub fn with_tint_vignette(mut self, params: TintVignetteParams) -> Self {
        self.post.tint_vignette = Some(params);
        self
    }

    pub fn with_crt(mut self, crt: CrtParams2D) -> Self {
        self.post.crt = Some(crt);
        self
    }

    pub fn push_effect(&mut self, effect: PostEffect2D) {
        self.post.push(effect);
    }

    pub fn with_transition(mut self, transition: Transition2D) -> Self {
        self.transition = Some(transition);
        self
    }

    pub fn push_glass(&mut self, pane: GlassParams) {
        self.glass.push(pane);
    }

    pub fn with_glass(mut self, pane: GlassParams) -> Self {
        self.glass.push(pane);
        self
    }

    pub fn clipped_glass(&mut self, clip: Rect, draw: impl FnOnce(&mut GlassLayer2D)) {
        self.glass.clipped(clip, draw);
    }

    pub fn push_glass_panes(&mut self, panes: impl IntoIterator<Item = GlassParams>) {
        self.glass.push_all(panes);
    }

    /// Appends all visible, clipped UI glass panes from `ui` (`ui.glass_panes()`).
    pub fn push_ui_glass(&mut self, ui: &horizon_ui::Ui) {
        self.glass.extend_from_ui(ui);
    }

    /// Replaces queued UI glass panes with `ui.glass_panes()`.
    pub fn sync_ui_glass(&mut self, ui: &horizon_ui::Ui) {
        self.glass.clear();
        self.glass.extend_from_ui(ui);
    }

    /// Clears per-frame UI glass panes, `ui_under_glass`, and per-frame GPU particles while
    /// preserving app-wide effects, persistent particles, and render scaling.
    pub fn clear_frame_overlays(&mut self) {
        self.glass.clear();
        if let Some(canvas) = &mut self.ui_under_glass {
            canvas.clear();
        }
        #[cfg(feature = "gameplay")]
        self.particles.clear();
    }

    #[cfg(feature = "gameplay")]
    pub fn push_particles(&mut self, particles: GpuParticles2D) {
        self.particles.push(particles);
    }

    #[cfg(feature = "gameplay")]
    pub fn with_particles(mut self, particles: GpuParticles2D) -> Self {
        self.persistent_particles.push(particles);
        self
    }

    #[cfg(feature = "gameplay")]
    pub fn add_persistent_particles(&mut self, particles: GpuParticles2D) {
        self.persistent_particles.push(particles);
    }

    #[cfg(feature = "gameplay")]
    pub fn clear_particles(&mut self) {
        self.particles.clear();
        self.persistent_particles.clear();
    }

    /// Clears all post-processing effects.
    pub fn clear_effects(&mut self) {
        self.post.clear();
    }

    /// Returns `true` when no post effects, glass panes, transitions, scaling, or forced offscreen flags are active.
    pub fn is_no_effects(&self) -> bool {
        let s = self.render_scale.sanitized();
        let scale_inactive = s.policy == RenderScalePolicy2D::Native
            && s.fixed_resolution.is_none()
            && !s.fxaa
            && s.scaler_mode != Some(FrameScalerMode::Fxaa)
            && s.fit == ResolveFit::Stretch;
        scale_inactive
            && !self.force_offscreen
            && !self.depth_for_children
            && self.outer_holds_picture
            && self.composition == CompositionMode2D::UiOverWorld
            && self.resolve_transform == ResolveTransform::IDENTITY
            && !self.post.is_active()
            && self.transition.is_none()
            && self.glass.is_empty()
            && self.ui_under_glass.as_ref().is_none_or(Canvas::is_empty)
    }
}
