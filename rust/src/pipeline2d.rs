//! 2D rendering pipeline routing, offscreen target pooling, optional 2D lighting,
//! post-processing, screen transitions, rotation/blur, high-DPI resolve/composite,
//! UI glass panes, and unlit UI-over-world layering.

#[path = "pipeline2d/composite.rs"]
mod composite;
#[path = "pipeline2d/exposure.rs"]
mod exposure;
#[path = "pipeline2d/pool.rs"]
mod pool;
#[path = "pipeline2d/post.rs"]
mod post;
#[path = "pipeline2d/spatial.rs"]
mod spatial;
#[path = "pipeline2d/transitions.rs"]
mod transitions;

use std::sync::Arc;

use composite::CompositePass;
use spatial::CustomSpatialCache;
use glam::Vec2;
use horizon_core::{Color, Rect};
use horizon_graphics::effects::{
    EffectTargets, FrameScaler, PostContext as GraphicsPostContext,
    PostEffect as GraphicsPostEffect,
};
use horizon_graphics::{
    Canvas, GpuLayers, GraphicsDevice, GraphicsError, RenderStats, RenderTarget, Renderer2D,
};
#[cfg(feature = "effects")]
use horizon_lighting::{Lighting2D, RendererLight2D};
#[cfg(feature = "gameplay")]
use horizon_particles::{ParticleBatchItem, ParticleRenderer2D};
use pool::TargetPool;

use crate::presentation::{
    AdaptiveRenderScaleState, AdaptiveScaleUpdate, BloomParams2D, BlurParams2D, CrtParams2D,
    PostEffect2D, PostEffects2D, Presentation2D, RenderScaleChoice, RenderScaleFrame,
    RenderScaleHost, RenderScalePlan2D, RenderScalePolicy2D, Transition2D,
    scaling::{
        CUSTOM_COMPILE_FAILED, CUSTOM_COMPILE_FAILED_BEYOND_LIMIT, CUSTOM_VALIDATING,
        CUSTOM_VALIDATING_BEYOND_LIMIT,
    },
};
#[cfg(feature = "gameplay")]
use crate::presentation::{GpuParticles2D, ParticleStage2D};

pub use composite::{ResolveFilter, ResolveFit, ResolveTransform, coverage_rect};
pub use exposure::{ExposureEffect, ExposureParams};
pub use horizon_graphics::effects::{
    BloomEffect, BlurEffect, CasConstants, CrtEffect, FrameScaler as GraphicsFrameScaler,
    FrameScalerMode, GlassEffect, GlassOptics, GlassParams, GlassStyle, TintVignetteEffect,
    TintVignetteParams, UpscaleLimit,
};
pub use pool::{TargetPoolConfig, TargetPoolStats};
pub use post::{
    BeforeResolveHook, BlurPass2D, ColorGradePass2D, FadePass2D, GraphicsEffectPass, PostContext,
    PostPass2D, PostProcessor2D,
};
pub use spatial::{
    SPATIAL_UPSCALE_WGSL_HEADER, SpatialUpscale, SpatialUpscaler, SpatialUpscalerStatus,
};
pub use transitions::{
    TransitionCurve, TransitionKind, TransitionPlayer2D, TransitionProgress, TransitionSpec2D,
};

/// The rendering tier of a 2D renderer, matching C# `RenderPipeline`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum RenderPipeline {
    /// Direct/forward lean tier when output-sized; avoids offscreen targets, lighting, and post.
    Fast = 0,
    /// Full offscreen tier with optional 2D lighting, before-resolve hooks, and post-processing.
    #[default]
    Fancy = 1,
    /// Throughput lean tier; shares lean 2D path selection with [`RenderPipeline::Fast`].
    Performance = 2,
}

impl RenderPipeline {
    pub const NAMES: [&'static str; 3] = ["Fast", "Fancy", "Performance"];

    pub const fn is_lean(self) -> bool {
        matches!(self, Self::Fast | Self::Performance)
    }

    pub const fn index(self) -> usize {
        self as usize
    }

    pub const fn from_index(index: usize) -> Option<Self> {
        match index {
            0 => Some(Self::Fast),
            1 => Some(Self::Fancy),
            2 => Some(Self::Performance),
            _ => None,
        }
    }

    pub fn from_f32(index: f32) -> Option<Self> {
        if index == 0.0 {
            Some(Self::Fast)
        } else if index == 1.0 {
            Some(Self::Fancy)
        } else if index == 2.0 {
            Some(Self::Performance)
        } else {
            None
        }
    }

    pub fn parse(text: &str) -> Option<Self> {
        let trimmed = text.trim();
        if trimmed.is_empty() {
            return None;
        }
        if trimmed.eq_ignore_ascii_case("fast") || trimmed == "0" {
            Some(Self::Fast)
        } else if trimmed.eq_ignore_ascii_case("fancy") || trimmed == "1" {
            Some(Self::Fancy)
        } else if trimmed.eq_ignore_ascii_case("performance") || trimmed == "2" {
            Some(Self::Performance)
        } else {
            None
        }
    }

    pub const fn key(self) -> &'static str {
        match self {
            Self::Fast => "fast",
            Self::Fancy => "fancy",
            Self::Performance => "performance",
        }
    }
}

/// Concrete execution path chosen for a single 2D frame, matching C# `Renderer2DPath`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Renderer2DPath {
    DirectForward,
    OffscreenFast,
    OffscreenFancy,
    DeferredFancy,
}

impl Renderer2DPath {
    pub const fn uses_offscreen_target(self) -> bool {
        !matches!(self, Self::DirectForward)
    }

    pub const fn uses_gbuffer(self) -> bool {
        matches!(self, Self::DeferredFancy)
    }

    pub const fn uses_depth_stencil(self) -> bool {
        matches!(self, Self::OffscreenFancy | Self::DeferredFancy)
    }

    pub const fn color_attachment_count(self) -> usize {
        match self {
            Self::DirectForward => 0,
            Self::OffscreenFast | Self::OffscreenFancy => 1,
            Self::DeferredFancy => 3,
        }
    }

    pub const fn runs_deferred_lighting(self) -> bool {
        matches!(self, Self::DeferredFancy)
    }

    pub const fn runs_before_resolve(self) -> bool {
        matches!(self, Self::OffscreenFancy | Self::DeferredFancy)
    }

    pub const fn runs_post_processing(self) -> bool {
        matches!(self, Self::OffscreenFancy | Self::DeferredFancy)
    }

    pub const fn holds_picture(self) -> bool {
        !matches!(self, Self::DeferredFancy)
    }
}

/// Pure path-selection and capability functions matching C# `RenderPipeline2D`.
pub struct RenderPipeline2D;

impl RenderPipeline2D {
    pub const DEFAULT: RenderPipeline = RenderPipeline::Fancy;

    pub fn choose(
        pipeline: RenderPipeline,
        is_deferred: bool,
        depth_for_children: bool,
        viewport_size: Vec2,
        output_size: Vec2,
        outer_holds_picture: bool,
    ) -> Renderer2DPath {
        if depth_for_children {
            return Renderer2DPath::OffscreenFancy;
        }
        if pipeline.is_lean() {
            return if Self::matches_output_size(viewport_size, output_size) && outer_holds_picture {
                Renderer2DPath::DirectForward
            } else {
                Renderer2DPath::OffscreenFast
            };
        }
        if is_deferred {
            Renderer2DPath::DeferredFancy
        } else {
            Renderer2DPath::OffscreenFancy
        }
    }

    pub const fn should_preallocate_offscreen(
        pipeline: RenderPipeline,
        depth_for_children: bool,
    ) -> bool {
        depth_for_children || !pipeline.is_lean()
    }

    pub fn matches_output_size(viewport_size: Vec2, output_size: Vec2) -> bool {
        Self::clamp_extent(viewport_size.x) == Self::clamp_extent(output_size.x)
            && Self::clamp_extent(viewport_size.y) == Self::clamp_extent(output_size.y)
    }

    pub fn clamp_extent(value: f32) -> u32 {
        if value.is_finite() && value >= 1.0 {
            value as u32
        } else {
            1
        }
    }

    pub fn clamp_size(size: Vec2) -> [u32; 2] {
        [Self::clamp_extent(size.x), Self::clamp_extent(size.y)]
    }
}

/// Offscreen world target sizing mode.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum TargetResolution {
    /// Follow the enclosing output dimensions multiplied by `render_scale` (`1.0` = native).
    FollowWindow { render_scale: f32 },
    /// Fixed pixel dimensions (e.g. crisp pixel-art canvas) scaled via [`ResolveFit`].
    Fixed { extent: [u32; 2], scale: f32 },
}

impl Default for TargetResolution {
    fn default() -> Self {
        Self::FollowWindow { render_scale: 1.0 }
    }
}

/// How UI overlays compose with the world pass, matching C# `RenderComposition`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum CompositionMode2D {
    /// World renders (and scales/lights/posts) offscreen, resolves, then UI renders crisp at native DPI.
    #[default]
    UiOverWorld,
    /// Both world and UI render into the offscreen target before post/transitions/resolve.
    WholeFrameOffscreen,
}

/// Computed offscreen/output target dimensions and DPI scales for a frame.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TargetLayout {
    pub target_extent: [u32; 2],
    pub output_extent: [u32; 2],
    pub world_scale: f32,
    pub ui_scale: f32,
    pub coverage: Rect,
}

/// Configuration for [`Pipeline2D`].
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Pipeline2DConfig {
    pub pipeline: RenderPipeline,
    pub resolution: TargetResolution,
    pub fit: ResolveFit,
    pub filter: ResolveFilter,
    /// Optional spatial scaler/anti-aliasing pass (`Point`, `Linear`, `Cas`, `Fxaa`) applied when scaling or FXAA is active.
    pub scaler_mode: Option<FrameScalerMode>,
    /// Sharpening strength in `[0, 1]` passed to [`FrameScaler`] in CAS mode.
    pub sharpness: f32,
    /// Enables spatial FXAA pass before scaling or at native output.
    pub fxaa: bool,
    pub resolve_transform: ResolveTransform,
    pub composition: CompositionMode2D,
    /// Force offscreen composition even on `Fast` + native output (e.g. for rotated resolve or transitions).
    pub force_offscreen: bool,
    /// Releases offscreen targets and scratch caches immediately when entering `DirectForward`.
    pub release_offscreen_on_direct: bool,
    pub lighting_enabled: bool,
    pub outer_holds_picture: bool,
    pub depth_for_children: bool,
    pub pool: TargetPoolConfig,
}

impl Default for Pipeline2DConfig {
    fn default() -> Self {
        Self {
            pipeline: RenderPipeline2D::DEFAULT,
            resolution: TargetResolution::default(),
            fit: ResolveFit::Stretch,
            filter: ResolveFilter::Linear,
            scaler_mode: Some(FrameScalerMode::Cas),
            sharpness: 0.0,
            fxaa: false,
            resolve_transform: ResolveTransform::IDENTITY,
            composition: CompositionMode2D::UiOverWorld,
            force_offscreen: false,
            release_offscreen_on_direct: true,
            lighting_enabled: true,
            outer_holds_picture: true,
            depth_for_children: false,
            pool: TargetPoolConfig::default(),
        }
    }
}

/// Per-frame inputs supplied to [`Pipeline2D::render`].
pub struct FrameInput2D<'a> {
    pub world: &'a Canvas,
    pub ui: Option<&'a Canvas>,
    pub clear: Option<Color>,
    pub dt: f32,
    pub time: f64,
    #[cfg(feature = "effects")]
    pub lighting: Option<(&'a Lighting2D, Rect)>,
    /// The textures behind the canvases' [`Canvas::gpu_layer`] calls. Without them those draw nothing.
    pub layers: Option<&'a GpuLayers>,
}

impl<'a> FrameInput2D<'a> {
    pub fn new(world: &'a Canvas) -> Self {
        Self {
            world,
            ui: None,
            clear: None,
            dt: 0.0,
            time: 0.0,
            #[cfg(feature = "effects")]
            lighting: None,
            layers: None,
        }
    }

    pub fn with_ui(mut self, ui: &'a Canvas) -> Self {
        self.ui = Some(ui);
        self
    }

    pub fn with_clear(mut self, clear: Option<Color>) -> Self {
        self.clear = clear;
        self
    }

    /// Layers whose work is submitted already, such as those of a 3D scene.
    pub fn with_layers(mut self, layers: &'a GpuLayers) -> Self {
        self.layers = Some(layers);
        self
    }

    pub fn with_timing(mut self, dt: f32, time: f64) -> Self {
        self.dt = dt;
        self.time = time;
        self
    }

    #[cfg(feature = "effects")]
    pub fn with_lighting(mut self, lighting: &'a Lighting2D, world_viewport: Rect) -> Self {
        self.lighting = Some((lighting, world_viewport));
        self
    }
}

/// Telemetry from a [`Pipeline2D::render`] call.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Pipeline2DStats {
    pub path: Option<Renderer2DPath>,
    pub target_extent: [u32; 2],
    pub output_extent: [u32; 2],
    pub world_scale: f32,
    pub ui_scale: f32,
    pub world_draws: RenderStats,
    pub ui_draws: RenderStats,
    pub post_passes: usize,
    pub lit: bool,
    pub transition_active: bool,
    pub pool: TargetPoolStats,
}

enum CachedExtra {
    Blur(BlurEffect),
    Bloom(BloomEffect),
    Exposure(ExposureEffect),
    TintVignette(TintVignetteEffect),
    Crt(CrtEffect),
}

impl CachedExtra {
    fn from_desc(desc: PostEffect2D) -> Self {
        match desc {
            PostEffect2D::Blur(p) => Self::Blur(make_blur(p)),
            PostEffect2D::Bloom(p) => Self::Bloom(make_bloom(p)),
            PostEffect2D::Exposure(p) => Self::Exposure(ExposureEffect::new(p)),
            PostEffect2D::TintVignette(p) => Self::TintVignette(TintVignetteEffect::new(p)),
            PostEffect2D::Crt(p) => Self::Crt(make_crt(p)),
        }
    }

    fn matches(&self, desc: PostEffect2D) -> bool {
        matches!(
            (self, desc),
            (Self::Blur(_), PostEffect2D::Blur(_))
                | (Self::Bloom(_), PostEffect2D::Bloom(_))
                | (Self::Exposure(_), PostEffect2D::Exposure(_))
                | (Self::TintVignette(_), PostEffect2D::TintVignette(_))
                | (Self::Crt(_), PostEffect2D::Crt(_))
        )
    }

    fn update(&mut self, desc: PostEffect2D) {
        match (self, desc) {
            (Self::Blur(e), PostEffect2D::Blur(p)) => apply_blur(e, p),
            (Self::Bloom(e), PostEffect2D::Bloom(p)) => apply_bloom(e, p),
            (Self::Exposure(e), PostEffect2D::Exposure(p)) => e.params = p,
            (Self::TintVignette(e), PostEffect2D::TintVignette(p)) => e.params = p,
            (Self::Crt(e), PostEffect2D::Crt(p)) => apply_crt(e, p),
            (slot, other) => *slot = Self::from_desc(other),
        }
    }

    fn as_effect_mut(&mut self) -> &mut dyn GraphicsPostEffect {
        match self {
            Self::Blur(e) => e,
            Self::Bloom(e) => e,
            Self::Exposure(e) => e,
            Self::TintVignette(e) => e,
            Self::Crt(e) => e,
        }
    }
}

fn apply_blur(e: &mut BlurEffect, p: BlurParams2D) {
    e.radius = if p.radius.is_finite() {
        p.radius.max(0.0)
    } else {
        0.0
    };
    // The effect owns minimum-round selection and normalization. Zero selects automatic rounds.
    e.passes = p.passes;
    e.region = None;
}

fn make_blur(p: BlurParams2D) -> BlurEffect {
    let mut e = BlurEffect::new(p.radius);
    apply_blur(&mut e, p);
    e
}

fn apply_bloom(e: &mut BloomEffect, p: BloomParams2D) {
    e.threshold_value = if p.threshold_value.is_finite() {
        p.threshold_value.max(0.0)
    } else {
        0.8
    };
    e.intensity = if p.intensity.is_finite() {
        p.intensity.max(0.0)
    } else {
        0.0
    };
    // Clear explicit overrides from a reused effect. Legacy width selection lives in BloomEffect.
    e.levels = 0;
    e.radius = 1.;
    e.passes = p.passes;
}

fn make_bloom(p: BloomParams2D) -> BloomEffect {
    let mut e = BloomEffect::new();
    apply_bloom(&mut e, p);
    e
}

fn apply_crt(e: &mut CrtEffect, p: CrtParams2D) {
    e.pixel_size = p.pixel_size;
    e.resolution = p.resolution;
    e.scanline_hardness = p.scanline_hardness;
    e.bloom_hardness = p.bloom_hardness;
    e.max_bloom = p.max_bloom;
    e.pixel_hardness = p.pixel_hardness;
    e.warp = p.warp;
}

fn make_crt(p: CrtParams2D) -> CrtEffect {
    let mut e = CrtEffect::new();
    apply_crt(&mut e, p);
    e
}

#[derive(Default)]
struct PresentationPostCache {
    blur: Option<BlurEffect>,
    blur_active: bool,
    bloom: Option<BloomEffect>,
    bloom_active: bool,
    exposure: Option<ExposureEffect>,
    exposure_active: bool,
    tint_vignette: Option<TintVignetteEffect>,
    tint_active: bool,
    crt: Option<CrtEffect>,
    crt_active: bool,
    extra: Vec<CachedExtra>,
    idle_frames: u64,
}

impl PresentationPostCache {
    const IDLE_RELEASE_FRAMES: u64 = 120;

    fn sync(&mut self, desc: &PostEffects2D) {
        if let Some(p) = desc.blur
            && p.is_active()
        {
            let e = self.blur.get_or_insert_with(|| make_blur(p));
            apply_blur(e, p);
            self.blur_active = true;
        } else {
            self.blur_active = false;
        }

        if let Some(p) = desc.bloom
            && p.is_active()
        {
            let e = self.bloom.get_or_insert_with(|| make_bloom(p));
            apply_bloom(e, p);
            self.bloom_active = true;
        } else {
            self.bloom_active = false;
        }

        if let Some(p) = desc.exposure
            && !p.is_identity()
        {
            let e = self.exposure.get_or_insert_with(|| ExposureEffect::new(p));
            e.params = p;
            self.exposure_active = true;
        } else {
            self.exposure_active = false;
        }

        if let Some(p) = desc.tint_vignette
            && PostEffect2D::TintVignette(p).is_active()
        {
            let e = self
                .tint_vignette
                .get_or_insert_with(|| TintVignetteEffect::new(p));
            e.params = p;
            self.tint_active = true;
        } else {
            self.tint_active = false;
        }

        if let Some(p) = desc.crt
            && p.is_active()
        {
            let e = self.crt.get_or_insert_with(|| make_crt(p));
            apply_crt(e, p);
            self.crt_active = true;
        } else {
            self.crt_active = false;
        }

        let active_extra: Vec<PostEffect2D> = desc
            .extra
            .iter()
            .copied()
            .filter(PostEffect2D::is_active)
            .collect();
        self.extra.truncate(active_extra.len());
        for (i, d) in active_extra.into_iter().enumerate() {
            if let Some(slot) = self.extra.get_mut(i) {
                if slot.matches(d) {
                    slot.update(d);
                } else {
                    *slot = CachedExtra::from_desc(d);
                }
            } else {
                self.extra.push(CachedExtra::from_desc(d));
            }
        }

        if self.has_enabled() {
            self.idle_frames = 0;
        }
    }

    fn has_enabled(&self) -> bool {
        self.blur_active
            || self.bloom_active
            || self.exposure_active
            || self.tint_active
            || self.crt_active
            || !self.extra.is_empty()
    }

    fn note_idle(&mut self) {
        if self.has_enabled() {
            self.idle_frames = 0;
            return;
        }
        self.idle_frames = self.idle_frames.saturating_add(1);
        if self.idle_frames > Self::IDLE_RELEASE_FRAMES {
            self.release_gpu();
        }
    }

    fn release_gpu(&mut self) {
        self.blur = None;
        self.bloom = None;
        self.exposure = None;
        self.tint_vignette = None;
        self.crt = None;
        self.extra.clear();
        self.idle_frames = 0;
    }

    fn collect_refs<'a>(&'a mut self, out: &mut Vec<&'a mut dyn GraphicsPostEffect>) {
        if self.blur_active
            && let Some(e) = &mut self.blur
        {
            out.push(e);
        }
        if self.bloom_active
            && let Some(e) = &mut self.bloom
        {
            out.push(e);
        }
        if self.exposure_active
            && let Some(e) = &mut self.exposure
        {
            out.push(e);
        }
        if self.tint_active
            && let Some(e) = &mut self.tint_vignette
        {
            out.push(e);
        }
        if self.crt_active
            && let Some(e) = &mut self.crt
        {
            out.push(e);
        }
        for slot in &mut self.extra {
            out.push(slot.as_effect_mut());
        }
    }
}

#[cfg(feature = "gameplay")]
pub type ParticleRenderHook2D = Box<
    dyn FnMut(
        &GraphicsDevice,
        &horizon_gpu::TextureView,
        &ParticlePassContext,
    ) -> Result<(), GraphicsError>
    + Send,
>;

#[cfg(feature = "gameplay")]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct ParticleSourceId(u64);

#[cfg(feature = "gameplay")]
impl ParticleSourceId {
    pub const fn raw(self) -> u64 {
        self.0
    }
}

#[cfg(feature = "gameplay")]
#[derive(Clone, Copy, Debug)]
pub struct ParticlePassContext {
    pub stage: ParticleStage2D,
    pub target_size: [u32; 2],
    pub output_size: [u32; 2],
    pub scale: f32,
    pub dt: f32,
    pub time: f64,
}

#[cfg(feature = "gameplay")]
struct RegisteredParticle {
    id: ParticleSourceId,
    source: GpuParticles2D,
}

/// High-level 2D WebGPU frame orchestrator built on `horizon_graphics`.
///
/// Routes frames through [`Renderer2DPath::DirectForward`], [`Renderer2DPath::OffscreenFast`],
/// [`Renderer2DPath::OffscreenFancy`], or [`Renderer2DPath::DeferredFancy`], manages bounded
/// offscreen [`RenderTarget`] reuse on resize, executes optional `Lighting2D`, GPU particles,
/// post-processing, [`TransitionPlayer2D`], [`FrameScaler`], and clipped [`GlassEffect`] passes,
/// composites with point/linear + rotation + DPI/fit coverage, and layers unlit UI crisp over the world.
pub struct Pipeline2D {
    gpu: GraphicsDevice,
    output_format: horizon_gpu::TextureFormat,
    linear_surface: bool,
    output_renderer: Renderer2D,
    offscreen_renderer: Option<Renderer2D>,
    compositor: Option<CompositePass>,
    offscreen_compositor: Option<CompositePass>,
    pool: TargetPool,
    effect_targets: EffectTargets,
    last_effect_extent: [u32; 2],
    scaler: FrameScaler,
    spatial_upscaler: Option<Arc<dyn SpatialUpscaler>>,
    spatial_pass: Option<CustomSpatialCache>,
    spatial_epoch: u64,
    wake: Option<crate::WakeHandle>,
    glass: GlassEffect,
    glass_panes: Vec<GlassParams>,
    // Standalone pipelines retain authored optics. Window presenters set
    // this from the effective color path before compositing the frame.
    pub(crate) display_color: Option<crate::presentation::DisplayColorStatus>,
    glass_idle_frames: u64,
    last_glass_panes: usize,
    ui_under_glass: Option<Canvas>,
    #[cfg(feature = "effects")]
    light_renderer: Option<RendererLight2D>,
    /// The renderer of the lights being made on another thread, see `warm_lighting`.
    #[cfg(all(feature = "effects", not(target_arch = "wasm32")))]
    light_warming: Option<std::thread::JoinHandle<RendererLight2D>>,
    /// The scene says how it is rendered, so it may ask for lights at any time.
    #[cfg(feature = "effects")]
    keeps_lighting: bool,
    /// What the auxiliary passes of the lighting are recorded into, one after the other.
    #[cfg(feature = "effects")]
    light_pass: Canvas,
    #[cfg(feature = "gameplay")]
    particle_renderer_offscreen: Option<ParticleRenderer2D>,
    #[cfg(feature = "gameplay")]
    particle_renderer_output: Option<ParticleRenderer2D>,
    #[cfg(feature = "gameplay")]
    presentation_particles: Vec<GpuParticles2D>,
    #[cfg(feature = "gameplay")]
    registered_particles: Vec<RegisteredParticle>,
    #[cfg(feature = "gameplay")]
    next_particle_id: u64,
    #[cfg(feature = "gameplay")]
    particle_hook: Option<ParticleRenderHook2D>,
    before_resolve: Option<BeforeResolveHook>,
    post: PostProcessor2D,
    presentation_post: PresentationPostCache,
    presentation_scale: Option<RenderScaleChoice>,
    scale_host: RenderScaleHost,
    last_plan: Option<RenderScalePlan2D>,
    scale_frame: u64,
    transitions: TransitionPlayer2D,
    transition_managed: bool,
    last_auto_transition_id: Option<u64>,
    config: Pipeline2DConfig,
    last_path: Renderer2DPath,
}

fn post_format(output: horizon_gpu::TextureFormat) -> horizon_graphics::TargetFormat {
    if output == horizon_gpu::TextureFormat::Rgba16Float {
        horizon_graphics::TargetFormat::Rgba16Float
    } else {
        horizon_graphics::TargetFormat::Rgba8
    }
}
impl Pipeline2D {
    pub fn new(gpu: &GraphicsDevice, output_format: horizon_gpu::TextureFormat) -> Self {
        Self::with_config(gpu, output_format, Pipeline2DConfig::default())
    }

    pub fn with_config(
        gpu: &GraphicsDevice,
        output_format: horizon_gpu::TextureFormat,
        config: Pipeline2DConfig,
    ) -> Self {
        let format = post_format(output_format);
        let last_path = RenderPipeline2D::choose(
            config.pipeline,
            false,
            config.depth_for_children,
            Vec2::ONE,
            Vec2::ONE,
            config.outer_holds_picture,
        );

        Self {
            gpu: gpu.clone(),
            output_format,
            linear_surface: false,
            output_renderer: Renderer2D::new(gpu, output_format),
            // Made by the first frame that draws off screen, so a window opens without waiting for them.
            offscreen_renderer: None,
            compositor: None,
            offscreen_compositor: None,
            pool: TargetPool::with_format(config.pool, format),
            effect_targets: EffectTargets::new(),
            last_effect_extent: [0, 0],
            scaler: FrameScaler::new(config.scaler_mode.unwrap_or(FrameScalerMode::Cas))
                .with_sharpness(config.sharpness)
                .with_fxaa(config.fxaa),
            spatial_upscaler: None,
            spatial_pass: None,
            spatial_epoch: 0,
            wake: None,
            glass: GlassEffect::new(),
            glass_panes: Vec::new(),
            display_color: None,
            glass_idle_frames: 0,
            last_glass_panes: 0,
            ui_under_glass: None,
            #[cfg(feature = "effects")]
            light_renderer: None,
            #[cfg(all(feature = "effects", not(target_arch = "wasm32")))]
            light_warming: None,
            #[cfg(feature = "effects")]
            keeps_lighting: false,
            #[cfg(feature = "effects")]
            light_pass: Canvas::default(),
            #[cfg(feature = "gameplay")]
            particle_renderer_offscreen: None,
            #[cfg(feature = "gameplay")]
            particle_renderer_output: None,
            #[cfg(feature = "gameplay")]
            presentation_particles: Vec::new(),
            #[cfg(feature = "gameplay")]
            registered_particles: Vec::new(),
            #[cfg(feature = "gameplay")]
            next_particle_id: 1,
            #[cfg(feature = "gameplay")]
            particle_hook: None,
            before_resolve: None,
            post: PostProcessor2D::new(),
            presentation_post: PresentationPostCache::default(),
            presentation_scale: None,
            scale_host: RenderScaleHost::default(),
            last_plan: None,
            scale_frame: 0,
            transitions: TransitionPlayer2D::new(),
            transition_managed: false,
            last_auto_transition_id: None,
            config,
            last_path,
        }
    }

    pub fn device(&self) -> &GraphicsDevice {
        &self.gpu
    }

    pub(crate) fn set_surface_space(&mut self, space: horizon_gpu::SurfaceColorSpace) {
        self.linear_surface = space == horizon_gpu::SurfaceColorSpace::ExtendedSrgbLinear;
    }

    pub fn output_format(&self) -> horizon_gpu::TextureFormat {
        self.output_format
    }

    /// Rebuilds all GPU pipelines and clears pooled targets after a device reset or format change.
    pub fn reset_device(&mut self, gpu: &GraphicsDevice, output_format: horizon_gpu::TextureFormat) {
        let format = post_format(output_format);
        self.linear_surface = false;
        self.pool.format = format;
        self.gpu = gpu.clone();
        self.output_format = output_format;
        self.output_renderer = Renderer2D::new(gpu, output_format);
        self.offscreen_renderer = None;
        self.compositor = None;
        self.offscreen_compositor = None;
        let mut retired = Vec::new();
        self.pool.clear(&mut retired);
        self.effect_targets.clear();
        self.last_effect_extent = [0, 0];
        let mut scaler = FrameScaler::new(self.config.scaler_mode.unwrap_or(FrameScalerMode::Cas))
            .with_sharpness(self.config.sharpness)
            .with_beyond_limit(self.scaler.beyond_limit)
            .with_fxaa(self.config.fxaa);
        scaler.fxaa_relative_threshold = self.scaler.fxaa_relative_threshold;
        scaler.fxaa_absolute_threshold = self.scaler.fxaa_absolute_threshold;
        self.scaler = scaler;
        self.spatial_epoch = self.spatial_epoch.wrapping_add(1);
        self.spatial_pass = None;
        self.glass = GlassEffect::new();
        self.glass_idle_frames = 0;
        #[cfg(feature = "effects")]
        {
            self.light_renderer = None;
            #[cfg(not(target_arch = "wasm32"))]
            {
                self.light_warming = None;
            }
        }
        #[cfg(feature = "gameplay")]
        {
            self.particle_renderer_offscreen = None;
            self.particle_renderer_output = None;
            self.presentation_particles
                .retain(|p| p.simulator.device_matches(gpu));
            self.registered_particles
                .retain(|p| p.source.simulator.device_matches(gpu));
        }
        self.transitions.reset_gpu();
        self.presentation_post.release_gpu();
    }

    /// Applies a [`Presentation2D`] snapshot (per-app or per-frame) onto this pipeline,
    /// keeping GPU shaders, offscreen target pools, and effect caches intact across frames.
    pub fn apply_presentation(&mut self, presentation: &Presentation2D) {
        self.config.pipeline = presentation.pipeline;
        self.config.composition = presentation.composition;
        self.config.resolve_transform = presentation.resolve_transform;
        self.config.lighting_enabled = presentation.lighting_enabled;
        self.config.force_offscreen = presentation.force_offscreen;
        self.config.release_offscreen_on_direct = presentation.release_offscreen_on_direct;
        self.config.outer_holds_picture = presentation.outer_holds_picture;
        self.config.depth_for_children = presentation.depth_for_children;
        if self.config.pool != presentation.pool {
            self.set_pool_config(presentation.pool);
        }

        let rs = presentation.render_scale.sanitized();
        self.config.fit = rs.fit;
        self.config.filter = rs.filter;
        self.config.scaler_mode = rs.scaler_mode;
        self.config.sharpness = rs.sharpness;
        self.config.fxaa = rs.fxaa;
        self.config.resolution = rs.target_resolution();
        self.scaler.beyond_limit = rs.beyond_limit;
        self.scaler.fxaa_relative_threshold = rs.fxaa_relative_threshold;
        self.scaler.fxaa_absolute_threshold = rs.fxaa_absolute_threshold;
        self.presentation_scale = Some(RenderScaleChoice {
            scale: rs,
            ..presentation.scale_choice()
        });

        self.presentation_post.sync(&presentation.post);

        match presentation.transition {
            Some(Transition2D::Auto { id, spec }) => {
                self.transition_managed = true;
                if self.last_auto_transition_id != Some(id) {
                    self.last_auto_transition_id = Some(id);
                    self.transitions.start(spec);
                }
            }
            Some(Transition2D::Manual {
                spec,
                cover,
                arriving,
            }) => {
                self.transition_managed = true;
                self.last_auto_transition_id = None;
                self.transitions.set_manual(spec, cover, arriving);
            }
            None => {
                if self.transition_managed {
                    let mut retired = Vec::new();
                    self.transitions.cancel_into(&mut self.pool, &mut retired);
                    self.evict_compositor_ids(&retired);
                    self.transition_managed = false;
                    self.last_auto_transition_id = None;
                }
            }
        }

        self.glass_panes.clear();
        self.glass_panes
            .extend_from_slice(presentation.glass.panes());
        if let Some(status) = self.display_color {
            for pane in &mut self.glass_panes {
                pane.headroom = status.ui_headroom;
            }
        }

        match &presentation.ui_under_glass {
            Some(canvas) if !canvas.is_empty() => {
                let dst = self.ui_under_glass.get_or_insert_with(Canvas::new);
                dst.clone_from(canvas);
            }
            _ => {
                if let Some(dst) = &mut self.ui_under_glass {
                    dst.clear();
                }
            }
        }

        #[cfg(feature = "gameplay")]
        {
            self.presentation_particles.clear();
            self.presentation_particles
                .extend(presentation.persistent_particles.iter().cloned());
            self.presentation_particles
                .extend(presentation.particles.iter().cloned());
        }
    }

    #[cfg(feature = "gameplay")]
    pub fn register_particle_source(&mut self, source: GpuParticles2D) -> ParticleSourceId {
        let id = ParticleSourceId(self.next_particle_id);
        self.next_particle_id = self.next_particle_id.wrapping_add(1).max(1);
        self.registered_particles
            .push(RegisteredParticle { id, source });
        id
    }

    #[cfg(feature = "gameplay")]
    pub fn update_particle_source(&mut self, id: ParticleSourceId, source: GpuParticles2D) -> bool {
        if let Some(entry) = self.registered_particles.iter_mut().find(|e| e.id == id) {
            entry.source = source;
            true
        } else {
            false
        }
    }

    #[cfg(feature = "gameplay")]
    pub fn unregister_particle_source(&mut self, id: ParticleSourceId) -> bool {
        let before = self.registered_particles.len();
        self.registered_particles.retain(|e| e.id != id);
        self.registered_particles.len() != before
    }

    #[cfg(feature = "gameplay")]
    pub fn clear_particle_sources(&mut self) {
        self.registered_particles.clear();
    }

    #[cfg(feature = "gameplay")]
    pub fn particle_source_count(&self) -> usize {
        self.registered_particles.len() + self.presentation_particles.len()
    }

    #[cfg(feature = "gameplay")]
    pub fn set_particle_hook(&mut self, hook: Option<ParticleRenderHook2D>) {
        self.particle_hook = hook;
    }

    pub fn adaptive_state(&self) -> AdaptiveRenderScaleState {
        self.scale_host.adaptive_state()
    }

    pub fn update_adaptive_scale(&mut self, gpu_frame_ms: f64) -> AdaptiveScaleUpdate {
        self.scale_host.stepper.update_adaptive_scale(gpu_frame_ms)
    }

    pub fn last_scale_plan(&self) -> Option<&RenderScalePlan2D> {
        self.last_plan.as_ref().or_else(|| self.scale_host.plan())
    }

    pub fn glass_blur_memory(&self) -> (usize, u64) {
        self.glass.blur_memory()
    }

    pub fn last_glass_panes(&self) -> usize {
        self.last_glass_panes
    }

    pub fn exposure_mut(&mut self) -> Option<&mut ExposureEffect> {
        self.presentation_post.exposure.as_mut()
    }

    pub fn config(&self) -> &Pipeline2DConfig {
        &self.config
    }

    pub fn config_mut(&mut self) -> &mut Pipeline2DConfig {
        self.presentation_scale = None;
        self.scale_host = RenderScaleHost::default();
        self.last_plan = None;
        &mut self.config
    }

    pub fn set_pool_config(&mut self, config: TargetPoolConfig) {
        self.config.pool = config;
        let mut retired = Vec::new();
        self.pool.set_config(config, &mut retired);
        self.evict_compositor_ids(&retired);
    }

    pub fn pipeline(&self) -> RenderPipeline {
        self.config.pipeline
    }

    pub fn set_pipeline(&mut self, pipeline: RenderPipeline) {
        self.config.pipeline = pipeline;
    }

    pub fn last_path(&self) -> Renderer2DPath {
        self.last_path
    }

    pub fn pool_stats(&self) -> TargetPoolStats {
        self.pool.stats()
    }

    pub fn post(&self) -> &PostProcessor2D {
        &self.post
    }

    pub fn post_mut(&mut self) -> &mut PostProcessor2D {
        &mut self.post
    }

    pub fn transitions(&self) -> &TransitionPlayer2D {
        &self.transitions
    }

    pub fn transitions_mut(&mut self) -> &mut TransitionPlayer2D {
        self.transition_managed = false;
        &mut self.transitions
    }

    pub fn scaler(&self) -> &FrameScaler {
        &self.scaler
    }

    pub fn scaler_mut(&mut self) -> &mut FrameScaler {
        &mut self.scaler
    }

    /// Registers or clears the user-supplied spatial upscaler used when
    /// `RenderScaleChoice::custom_upscaler` is active, matching C# `ISpatialUpscaler`.
    ///
    /// Invalidates any cached or in-flight WebGPU validation for the previous upscaler.
    pub fn set_spatial_upscaler(&mut self, upscaler: Option<Arc<dyn SpatialUpscaler>>) {
        let same = match (&self.spatial_upscaler, &upscaler) {
            (Some(a), Some(b)) => Arc::ptr_eq(a, b),
            (None, None) => true,
            _ => false,
        };
        if !same {
            self.spatial_epoch = self.spatial_epoch.wrapping_add(1);
            self.spatial_pass = None;
            self.spatial_upscaler = upscaler;
        }
    }

    /// Returns the currently registered custom spatial upscaler, if any.
    pub fn spatial_upscaler(&self) -> Option<&Arc<dyn SpatialUpscaler>> {
        self.spatial_upscaler.as_ref()
    }

    /// Reports the current Horizon-owned validation/compilation status of the registered
    /// custom spatial upscaler on the active GPU device and offscreen target format.
    pub fn spatial_upscaler_status(&self) -> SpatialUpscalerStatus {
        let Some(upscaler) = self.spatial_upscaler.as_ref() else {
            return SpatialUpscalerStatus::Unset;
        };
        let target_format = self.pool.format.texture_format();
        if let Some(cache) = self.spatial_pass.as_ref()
            && cache.matches(&self.gpu, upscaler, target_format, self.spatial_epoch)
        {
            return cache.status();
        }
        SpatialUpscalerStatus::Idle {
            name: upscaler.name(),
        }
    }

    /// Attaches or clears the host [`crate::WakeHandle`] so completed asynchronous
    /// WebGPU shader validation wakes an otherwise idle `RunMode::Application` loop
    /// to promote or report the custom spatial upscaler.
    pub fn set_wake_handle(&mut self, wake: Option<crate::WakeHandle>) {
        #[cfg(target_arch = "wasm32")]
        if let Some(cache) = self.spatial_pass.as_mut() {
            cache.set_wake(wake.clone());
        }
        self.wake = wake;
    }

    /// Eagerly starts (or polls) shader validation and pipeline compilation for the
    /// registered custom spatial upscaler without blocking on `wasm32`.
    pub fn prepare_spatial_upscaler(&mut self) -> SpatialUpscalerStatus {
        self.ensure_spatial_cache();
        self.spatial_upscaler_status()
    }

    fn ensure_spatial_cache(&mut self) {
        let Some(upscaler) = self.spatial_upscaler.as_ref() else {
            self.spatial_pass = None;
            return;
        };
        let target_format = self.pool.format.texture_format();
        if let Some(cache) = self.spatial_pass.as_mut() {
            if cache.matches(&self.gpu, upscaler, target_format, self.spatial_epoch) {
                cache.poll();
                return;
            }
            self.spatial_pass = None;
        }
        self.spatial_pass = Some(CustomSpatialCache::start(
            &self.gpu,
            upscaler,
            target_format,
            self.spatial_epoch,
            self.wake.clone(),
        ));
    }

    pub fn set_before_resolve(&mut self, hook: Option<BeforeResolveHook>) {
        self.before_resolve = hook;
    }

    pub fn output_renderer_mut(&mut self) -> &mut Renderer2D {
        &mut self.output_renderer
    }

    pub fn trim_to_extent(&mut self, output_extent: [u32; 2]) {
        let layout = self.compute_target_layout(output_extent, 1.0);
        let mut retired = Vec::new();
        self.pool.trim_to_extent(layout.target_extent, &mut retired);
        self.evict_compositor_ids(&retired);
        if self.last_effect_extent != layout.target_extent {
            self.effect_targets.clear();
            self.last_effect_extent = [0, 0];
        }
    }

    /// Release transient lighting textures while retaining pipelines and materials.
    pub(crate) fn release_light_cells(&self) {
        #[cfg(feature = "effects")]
        if let Some(renderer) = &self.light_renderer {
            renderer.release_light_cells();
        }
    }

    /// Says whether the scene may switch its lights on while it runs. If so their shaders are
    /// compiled on another thread before it does, and kept when it switches them off again. Free
    /// to call every frame.
    #[cfg(feature = "effects")]
    pub(crate) fn warm_lighting(&mut self, wanted: bool) {
        self.keeps_lighting = wanted;
        #[cfg(not(target_arch = "wasm32"))]
        if wanted && self.light_renderer.is_none() && self.light_warming.is_none() {
            let device = self.gpu.device.clone();
            let format = self.pool.format.texture_format();
            self.light_warming = std::thread::Builder::new()
                .name("horizon light shaders".into())
                .spawn(move || {
                    let renderer = RendererLight2D::new(&device, format);
                    renderer.warm_up_path_tracing(&device);
                    renderer
                })
                .ok();
        }
    }

    pub fn release_fancy(&mut self) {
        self.effect_targets.clear();
        self.last_effect_extent = [0, 0];
        self.glass.release();
        self.presentation_post.release_gpu();
        #[cfg(feature = "effects")]
        {
            if self.keeps_lighting {
                self.release_light_cells();
            } else {
                self.light_renderer = None;
            }
            self.light_pass = Canvas::default();
        }
        #[cfg(feature = "gameplay")]
        {
            self.particle_renderer_offscreen = None;
        }
    }

    pub fn release_offscreen(&mut self) {
        let mut retired = Vec::new();
        self.transitions
            .drain_stale_into(&mut self.pool, &mut retired);
        self.pool.clear(&mut retired);
        self.evict_compositor_ids(&retired);
        self.offscreen_renderer = None;
        self.compositor = None;
        self.offscreen_compositor = None;
        self.scaler.release_targets();
        self.release_fancy();
    }

    pub fn compute_target_layout(
        &self,
        output_extent: [u32; 2],
        scale_factor: f32,
    ) -> TargetLayout {
        let ui_scale = sanitize_scale(scale_factor);
        let out_w = output_extent[0].max(1);
        let out_h = output_extent[1].max(1);
        let output_extent = [out_w, out_h];

        if let Some(choice) = self.presentation_scale {
            let rs = choice.scale;
            let adaptive_scale = if rs.policy == RenderScalePolicy2D::Adaptive {
                self.scale_host.stepper.adaptive_scale()
            } else {
                None
            };
            let limit = self.gpu.device.limits().max_texture_dimension_2d;
            let plan =
                RenderScalePlan2D::compute(rs, output_extent, ui_scale, limit, adaptive_scale);
            let world_scale = if let Some((_, fixed_scale)) = rs.fixed_resolution {
                sanitize_scale(fixed_scale)
            } else {
                ui_scale * plan.effective_scale
            };
            let coverage = coverage_rect(plan.scene_extent, output_extent, self.config.fit);
            return TargetLayout {
                target_extent: plan.scene_extent,
                output_extent,
                world_scale,
                ui_scale,
                coverage,
            };
        }

        let (target_extent, world_scale) = match self.config.resolution {
            TargetResolution::FollowWindow { render_scale } => {
                let rs = if render_scale.is_finite() && render_scale > 0.0 {
                    render_scale.clamp(0.1, 4.0)
                } else {
                    1.0
                };
                let tw = RenderPipeline2D::clamp_extent(out_w as f32 * rs);
                let th = RenderPipeline2D::clamp_extent(out_h as f32 * rs);
                let effective_ratio = (tw as f32 / out_w as f32).min(th as f32 / out_h as f32);
                ([tw, th], ui_scale * effective_ratio)
            }
            TargetResolution::Fixed { extent, scale } => {
                let target_extent = [extent[0].max(1), extent[1].max(1)];
                (target_extent, sanitize_scale(scale))
            }
        };

        let coverage = coverage_rect(target_extent, output_extent, self.config.fit);
        TargetLayout {
            target_extent,
            output_extent,
            world_scale,
            ui_scale,
            coverage,
        }
    }

    /// Convenience helper to render directly into an RGBA8 [`RenderTarget`].
    pub fn render_target(
        &mut self,
        target: &RenderTarget,
        scale_factor: f32,
        input: FrameInput2D<'_>,
    ) -> Result<Pipeline2DStats, GraphicsError> {
        self.render_frame(
            target.view(),
            target.size(),
            scale_factor,
            input,
            false,
            None,
        )
    }

    /// Executes the 2D pipeline for one frame into `output_view`, layering `input.ui` over world.
    pub fn render(
        &mut self,
        output_view: &horizon_gpu::TextureView,
        output_extent: [u32; 2],
        scale_factor: f32,
        input: FrameInput2D<'_>,
    ) -> Result<Pipeline2DStats, GraphicsError> {
        self.render_frame(output_view, output_extent, scale_factor, input, true, None)
    }

    #[cfg(all(feature = "nanite", not(target_arch = "wasm32")))]
    pub(crate) fn can_separate_hud(&self, ui: Option<&Canvas>) -> bool {
        self.config.composition == CompositionMode2D::UiOverWorld && !self.linear_surface
            && self.glass_panes.is_empty() && self.ui_under_glass.as_ref().is_none_or(Canvas::is_empty)
            && ui.and_then(Canvas::glass_layers).is_none()
    }

    #[cfg(all(feature = "nanite", not(target_arch = "wasm32")))]
    pub(crate) fn draw_ui_plane(&mut self, target: &horizon_gpu::TextureView, size: [u32; 2], scale: f32,
        ui: &Canvas, layers: &GpuLayers) -> Result<RenderStats, GraphicsError> {
        self.output_renderer.draw_with_layers(target, size, sanitize_scale(scale), ui, Some(Color::TRANSPARENT), layers)
    }

    pub(crate) fn render_frame(
        &mut self,
        output_view: &horizon_gpu::TextureView,
        output_extent: [u32; 2],
        scale_factor: f32,
        input: FrameInput2D<'_>,
        has_surface: bool,
        completed_ms: Option<f64>,
    ) -> Result<Pipeline2DStats, GraphicsError> {
        check_extent(&self.gpu, output_extent)?;
        let no_layers = GpuLayers::default();
        let layers = input.layers.unwrap_or(&no_layers);
        let ui_scale = sanitize_scale(scale_factor);
        let limit = self.gpu.device.limits().max_texture_dimension_2d;
        let (layout, active_custom) = if let Some(choice) = self.presentation_scale {
            self.scale_frame = self.scale_frame.wrapping_add(1);
            let mut sample = RenderScaleFrame::new(output_extent, ui_scale, limit)
                .with_gpu_frame(completed_ms.unwrap_or_default(), self.scale_frame);
            if !has_surface {
                sample = sample.without_surface();
            }
            let status = if choice.custom_upscaler && self.spatial_upscaler.is_some() {
                self.prepare_spatial_upscaler()
            } else {
                SpatialUpscalerStatus::Unset
            };
            let usable_custom = status
                .is_ready()
                .then(|| self.spatial_upscaler.as_deref())
                .flatten();
            let mut plan = self
                .scale_host
                .step_with_custom(choice, sample, |_| true, usable_custom)
                .plan;
            if choice.custom_upscaler && plan.effective_custom.is_none() {
                match status {
                    SpatialUpscalerStatus::Pending { .. } => {
                        plan = plan
                            .with_custom_fallback(CUSTOM_VALIDATING, CUSTOM_VALIDATING_BEYOND_LIMIT);
                    }
                    SpatialUpscalerStatus::Failed { .. } => {
                        plan = plan.with_custom_fallback(
                            CUSTOM_COMPILE_FAILED,
                            CUSTOM_COMPILE_FAILED_BEYOND_LIMIT,
                        );
                    }
                    _ => {}
                }
            }
            self.last_plan = Some(plan.clone());
            // An explicit measurement belongs only to the next draw.
            if let Some(pending) = &mut self.presentation_scale {
                pending.scale.gpu_frame_ms = None;
            }
            let rs = choice.scale;
            let world_scale = if let Some((_, fixed_scale)) = rs.fixed_resolution {
                sanitize_scale(fixed_scale)
            } else {
                ui_scale * plan.effective_scale
            };
            let coverage = coverage_rect(plan.scene_extent, output_extent, self.config.fit);
            let scene_extent = plan.scene_extent;
            let custom = plan.effective_custom.is_some();

            (
                TargetLayout {
                    target_extent: scene_extent,
                    output_extent,
                    world_scale,
                    ui_scale,
                    coverage,
                },
                custom,
            )
        } else {
            (self.compute_target_layout(output_extent, scale_factor), false)
        };
        check_extent(&self.gpu, layout.target_extent)?;

        #[cfg(feature = "effects")]
        let has_lighting = self.config.lighting_enabled && input.lighting.is_some();
        #[cfg(not(feature = "effects"))]
        let has_lighting = false;

        let has_post = self.post.has_enabled() || self.presentation_post.has_enabled();
        let ordered = input.ui.and_then(Canvas::glass_layers);
        let has_glass = !self.glass_panes.is_empty() || ordered.is_some();
        let has_ui_under_glass = self
            .ui_under_glass
            .as_ref()
            .is_some_and(|canvas| !canvas.is_empty());

        let coverage_extent = [
            RenderPipeline2D::clamp_extent(layout.coverage.width.round()),
            RenderPipeline2D::clamp_extent(layout.coverage.height.round()),
        ];
        let coverage_matches_output = layout.coverage.x.abs() <= 0.5
            && layout.coverage.y.abs() <= 0.5
            && (layout.coverage.width - layout.output_extent[0] as f32).abs() <= 0.5
            && (layout.coverage.height - layout.output_extent[1] as f32).abs() <= 0.5;
        let needs_scaler = self.config.fxaa
            || self.config.scaler_mode == Some(FrameScalerMode::Fxaa)
            || (layout.target_extent != coverage_extent
                && (self.config.scaler_mode.is_some() || active_custom));

        let separate_ui = self.config.composition == CompositionMode2D::UiOverWorld;
        let needs_offscreen_override = self.linear_surface
            || self.config.force_offscreen
            || self.transitions.is_active()
            || has_post
            || has_glass
            || has_ui_under_glass
            || self.before_resolve.is_some()
            || self.config.resolve_transform != ResolveTransform::IDENTITY
            || !coverage_matches_output
            || self.config.composition == CompositionMode2D::WholeFrameOffscreen
            || needs_scaler;

        let chosen_path = RenderPipeline2D::choose(
            self.config.pipeline,
            has_lighting,
            self.config.depth_for_children,
            Vec2::new(
                layout.target_extent[0] as f32,
                layout.target_extent[1] as f32,
            ),
            Vec2::new(
                layout.output_extent[0] as f32,
                layout.output_extent[1] as f32,
            ),
            self.config.outer_holds_picture && !needs_offscreen_override,
        );

        let fancy_no_effects_bypass = chosen_path == Renderer2DPath::OffscreenFancy
            && !has_lighting
            && !needs_offscreen_override
            && !self.config.depth_for_children
            && self.config.outer_holds_picture
            && layout.target_extent == layout.output_extent;

        let effective_path =
            if chosen_path == Renderer2DPath::DirectForward || fancy_no_effects_bypass {
                Renderer2DPath::DirectForward
            } else {
                chosen_path
            };
        self.last_path = effective_path;
        self.last_glass_panes = 0;

        let mut stats = Pipeline2DStats {
            path: Some(effective_path),
            target_extent: layout.target_extent,
            output_extent: layout.output_extent,
            world_scale: layout.world_scale,
            ui_scale: layout.ui_scale,
            transition_active: self.transitions.is_active(),
            ..Default::default()
        };

        if effective_path == Renderer2DPath::DirectForward {
            if chosen_path == Renderer2DPath::DirectForward
                && self.config.release_offscreen_on_direct
            {
                self.release_offscreen();
            } else {
                self.note_idle_effects();
            }
            stats.world_draws = self.output_renderer.draw_with_layers(
                output_view,
                layout.output_extent,
                layout.ui_scale,
                input.world,
                input.clear,
                layers,
            )?;
            #[cfg(feature = "gameplay")]
            {
                self.step_particle_sources(input.dt)?;
                self.draw_particle_stage(
                    true,
                    ParticleStage2D::BeforeLighting,
                    output_view,
                    layout.output_extent,
                    layout.output_extent,
                    layout.ui_scale,
                    input.dt,
                    input.time,
                )?;
                self.draw_particle_stage(
                    true,
                    ParticleStage2D::AfterLighting,
                    output_view,
                    layout.output_extent,
                    layout.output_extent,
                    layout.ui_scale,
                    input.dt,
                    input.time,
                )?;
            }
            if let Some(ui) = input.ui
                && !ui.is_empty()
            {
                stats.ui_draws = self.output_renderer.draw_with_layers(
                    output_view,
                    layout.output_extent,
                    layout.ui_scale,
                    ui,
                    None,
                    layers,
                )?;
            }
            #[cfg(feature = "gameplay")]
            self.draw_particle_stage(
                true,
                ParticleStage2D::UiOverlay,
                output_view,
                layout.output_extent,
                layout.output_extent,
                layout.ui_scale,
                input.dt,
                input.time,
            )?;
            let mut retired = Vec::new();
            self.transitions
                .drain_stale_into(&mut self.pool, &mut retired);
            self.pool.end_frame(&mut retired);
            self.evict_compositor_ids(&retired);
            stats.pool = self.pool.stats();
            return Ok(stats);
        }

        if effective_path == Renderer2DPath::OffscreenFast {
            self.release_fancy();
        }

        let mut retired = Vec::new();
        self.transitions
            .drain_stale_into(&mut self.pool, &mut retired);

        let mut current = self.pool.acquire(&self.gpu, layout.target_extent)?;
        let offscreen_clear = Some(input.clear.unwrap_or(Color::TRANSPARENT));
        {
            let offscreen_renderer = self.offscreen_renderer.get_or_insert_with(|| {
                Renderer2D::new(&self.gpu, self.pool.format.texture_format())
            });
            stats.world_draws = offscreen_renderer.draw_with_layers(
                current.target().view(),
                layout.target_extent,
                layout.world_scale,
                input.world,
                offscreen_clear,
                layers,
            )?;
        }

        #[cfg(feature = "gameplay")]
        {
            self.step_particle_sources(input.dt)?;
            self.draw_particle_stage(
                false,
                ParticleStage2D::BeforeLighting,
                current.target().view(),
                layout.target_extent,
                layout.output_extent,
                layout.world_scale,
                input.dt,
                input.time,
            )?;
        }

        #[cfg(feature = "effects")]
        if effective_path.runs_deferred_lighting()
            && let Some((lighting, world_viewport)) = input.lighting
        {
            let lit = self.pool.acquire(&self.gpu, layout.target_extent)?;
            #[cfg(not(target_arch = "wasm32"))]
            if let Some(warming) = self.light_warming.take() {
                self.light_renderer = warming.join().ok();
            }
            let light_renderer = self.light_renderer.get_or_insert_with(|| {
                RendererLight2D::new(&self.gpu.device, self.pool.format.texture_format())
            });
            // Every auxiliary target is the frame's painter order drawn again, recorded into one
            // canvas that is kept, so that no frame allocates for it.
            let pass = &mut self.light_pass;
            let mut auxiliary = |canvas: &Canvas, clear: Color| -> Result<_, GraphicsError> {
                let target = self.pool.acquire(&self.gpu, layout.target_extent)?;
                let extra = self.offscreen_renderer.as_mut().unwrap().draw_with_layers(
                    target.target().view(),
                    layout.target_extent,
                    layout.world_scale,
                    canvas,
                    Some(clear),
                    layers,
                )?;
                stats.world_draws.draw_calls += extra.draw_calls;
                stats.world_draws.instances += extra.instances;
                stats.world_draws.triangles += extra.triangles;
                stats.world_draws.upload_bytes += extra.upload_bytes;
                Ok(target)
            };
            let surface = if input.world.surface_pass(lighting.surface_maps, pass) {
                let flat = Color::rgba(128. / 255., 128. / 255., 128. / 255., 1.);
                Some(auxiliary(pass, flat)?)
            } else {
                None
            };
            let geometry = match input.world.geometry_canvas() {
                Some(canvas)
                    if lighting.ambient_occlusion.enabled && lighting.baked_strength > 0. =>
                {
                    Some(auxiliary(canvas, Color::WHITE)?)
                }
                _ => None,
            };
            let traced = lighting.mode == horizon_lighting::LightingMode::PathTraced;
            // Who casts a shadow is told by the material, which the traced rays need too.
            let receivers = lighting.ambient_occlusion.enabled
                && lighting.ambient_occlusion.strength > 0.
                || traced && lighting.path_tracing.sprites_block;
            let highlights = !lighting.show_ambient_occlusion
                && (!lighting.lights.is_empty()
                    || !lighting.spots.is_empty()
                    || !lighting.directional.is_empty()
                    || !lighting.emissive.is_empty());
            let material = if input.world.material_pass(receivers, highlights, pass) {
                let [r, g, b, a] = horizon_lighting::MATERIAL_CLEAR;
                Some(auxiliary(pass, Color::rgba(r, g, b, a))?)
            } else {
                None
            };
            let pbr = if lighting.surface_maps && input.world.pbr_pass(pass) {
                Some(auxiliary(pass, Canvas::PBR_CLEAR)?)
            } else {
                None
            };
            let emissive = if input.world.emissive_pass(pass) {
                Some(auxiliary(pass, Color::BLACK)?)
            } else {
                None
            };
            fn view(target: &Option<pool::PooledTarget>) -> Option<&horizon_gpu::TextureView> {
                target.as_ref().map(|t| t.target().view())
            }
            light_renderer.render_surfaces(
                &self.gpu.device,
                &self.gpu.queue,
                current.target().view(),
                lit.target().view(),
                lighting,
                world_viewport,
                layout.target_extent[0],
                layout.target_extent[1],
                true,
                horizon_lighting::SurfaceMaps {
                    surface: view(&surface),
                    geometry: view(&geometry),
                    material: view(&material),
                    pbr: view(&pbr),
                    emissive: view(&emissive),
                },
            );
            for target in [surface, geometry, material, pbr, emissive].into_iter().flatten() {
                self.pool.recycle(target, &mut retired);
            }
            self.pool.recycle(current, &mut retired);
            current = lit;
            stats.lit = true;
        }

        #[cfg(feature = "gameplay")]
        self.draw_particle_stage(
            false,
            ParticleStage2D::AfterLighting,
            current.target().view(),
            layout.target_extent,
            layout.output_extent,
            layout.world_scale,
            input.dt,
            input.time,
        )?;

        let logical_size_u32 = [
            (layout.output_extent[0] as f32 / layout.ui_scale)
                .round()
                .max(1.0) as u32,
            (layout.output_extent[1] as f32 / layout.ui_scale)
                .round()
                .max(1.0) as u32,
        ];

        if self.config.composition == CompositionMode2D::WholeFrameOffscreen {
            if has_ui_under_glass && let Some(under) = self.ui_under_glass.as_ref() {
                let offscreen_renderer = self.offscreen_renderer.get_or_insert_with(|| {
                    Renderer2D::new(&self.gpu, self.pool.format.texture_format())
                });
                offscreen_renderer.draw_with_layers(
                    current.target().view(),
                    layout.target_extent,
                    layout.world_scale,
                    under,
                    None,
                    layers,
                )?;
            }
            if !self.glass_panes.is_empty() {
                let glass_out = self.pool.acquire(&self.gpu, layout.target_extent)?;
                self.glass.scale = layout.world_scale;
                self.glass.panes.clear();
                self.glass.panes.extend_from_slice(&self.glass_panes);
                let gctx = GraphicsPostContext::new(
                    &self.gpu,
                    current.target(),
                    glass_out.target(),
                    input.dt,
                )
                .with_logical_size(logical_size_u32);
                self.glass.render(&gctx)?;
                self.last_glass_panes = self.glass_panes.len();
                self.glass_idle_frames = 0;
                self.pool.recycle(current, &mut retired);
                current = glass_out;
            }
            if let Some(parts) = &ordered {
                current = self.ordered_glass(
                    current,
                    parts,
                    layout.world_scale,
                    logical_size_u32,
                    input.dt,
                    layers,
                    &mut retired,
                    &mut stats.ui_draws,
                )?;
            } else if let Some(ui) = input.ui
                && !ui.is_empty()
            {
                let offscreen_renderer = self.offscreen_renderer.get_or_insert_with(|| {
                    Renderer2D::new(&self.gpu, self.pool.format.texture_format())
                });
                stats.ui_draws = offscreen_renderer.draw_with_layers(
                    current.target().view(),
                    layout.target_extent,
                    layout.world_scale,
                    ui,
                    None,
                    layers,
                )?;
            }
        }

        let post_ctx = PostContext {
            target_size: layout.target_extent,
            output_size: layout.output_extent,
            logical_size: Vec2::new(logical_size_u32[0] as f32, logical_size_u32[1] as f32),
            scale_factor: layout.ui_scale,
            dt: input.dt,
            time: input.time,
        };

        if effective_path.runs_before_resolve()
            && let Some(hook) = self.before_resolve.as_mut()
        {
            hook(&self.gpu, current.target(), &post_ctx)?;
        }

        if effective_path.runs_post_processing() && has_post {
            if self.last_effect_extent != layout.target_extent {
                self.effect_targets.clear();
                self.last_effect_extent = layout.target_extent;
            }
            let next = self.pool.acquire(&self.gpu, layout.target_extent)?;
            let mut extra_refs: Vec<&mut dyn GraphicsPostEffect> = Vec::new();
            self.presentation_post.collect_refs(&mut extra_refs);
            stats.post_passes = self.post.run_chain_with_extra_into(
                &self.gpu,
                &mut self.effect_targets,
                current.target(),
                next.target(),
                input.dt,
                logical_size_u32,
                layout.ui_scale,
                input.time,
                &mut extra_refs,
            )?;
            self.pool.recycle(current, &mut retired);
            current = next;
        } else {
            self.presentation_post.note_idle();
        }

        if self.transitions.is_active() {
            current = self.transitions.apply(
                &self.gpu,
                &mut self.pool,
                current,
                layout.target_extent,
                &mut retired,
            )?;
            let _ = self.transitions.advance(input.dt);
            self.transitions
                .drain_stale_into(&mut self.pool, &mut retired);
        }

        if needs_scaler {
            check_extent(&self.gpu, coverage_extent)?;
            let mut ran_custom = false;
            if active_custom && layout.target_extent != coverage_extent {
                let target_format = self.pool.format.texture_format();
                let ready = self.spatial_upscaler.as_ref().is_some_and(|upscaler| {
                    self.spatial_pass.as_ref().is_some_and(|cache| {
                        cache.matches(&self.gpu, upscaler, target_format, self.spatial_epoch)
                            && cache.pass().is_some()
                    })
                });
                if ready {
                    if self.config.fxaa {
                        self.scaler.mode = FrameScalerMode::Fxaa;
                        self.scaler.sharpness = self.config.sharpness;
                        self.scaler.fxaa_before_scale = false;
                        let aa_out = self.pool.acquire(&self.gpu, layout.target_extent)?;
                        let aa_ctx = GraphicsPostContext::new(
                            &self.gpu,
                            current.target(),
                            aa_out.target(),
                            input.dt,
                        )
                        .with_logical_size(logical_size_u32);
                        self.scaler.render(&aa_ctx)?;
                        self.pool.recycle(current, &mut retired);
                        current = aa_out;
                    } else {
                        self.scaler.release_targets();
                    }
                    let scaled = self.pool.acquire(&self.gpu, coverage_extent)?;
                    if let Some(pass) = self.spatial_pass.as_ref().and_then(CustomSpatialCache::pass)
                    {
                        pass.render(
                            &self.gpu,
                            current.target(),
                            scaled.target(),
                            self.config.sharpness,
                        )?;
                        self.pool.recycle(current, &mut retired);
                        current = scaled;
                        ran_custom = true;
                    } else {
                        self.pool.recycle(scaled, &mut retired);
                    }
                }
            }
            if !ran_custom {
                self.scaler.mode = if active_custom {
                    FrameScalerMode::Cas
                } else {
                    self.config.scaler_mode.unwrap_or(FrameScalerMode::Fxaa)
                };
                self.scaler.sharpness = self.config.sharpness;
                self.scaler.fxaa_before_scale = self.config.fxaa;
                let scaled = self.pool.acquire(&self.gpu, coverage_extent)?;
                let scale_ctx = GraphicsPostContext::new(
                    &self.gpu,
                    current.target(),
                    scaled.target(),
                    input.dt,
                )
                .with_logical_size(logical_size_u32);
                self.scaler.render(&scale_ctx)?;
                self.pool.recycle(current, &mut retired);
                current = scaled;
            }
        } else {
            self.scaler.release_targets();
        }

        let mut final_coverage = layout.coverage;
        let mut final_transform = self.config.resolve_transform;
        let mut final_filter = self.config.filter;
        let mut final_clear = input.clear;

        if self.linear_surface || (separate_ui && (has_glass || has_ui_under_glass)) {
            let already_output_aligned = current.size() == layout.output_extent
                && coverage_matches_output
                && self.config.resolve_transform == ResolveTransform::IDENTITY;
            if !already_output_aligned {
                let resolved = self.pool.acquire(&self.gpu, layout.output_extent)?;
                let off_comp = self.offscreen_compositor.get_or_insert_with(|| {
                    CompositePass::new(&self.gpu, self.pool.format.texture_format())
                });
                off_comp.draw(
                    &self.gpu,
                    current.id(),
                    current.target(),
                    resolved.target().view(),
                    layout.output_extent,
                    layout.coverage,
                    self.config.resolve_transform,
                    self.config.filter,
                    input.clear,
                )?;
                self.pool.recycle(current, &mut retired);
                current = resolved;
            }
            if separate_ui
                && has_ui_under_glass
                && let Some(under) = self.ui_under_glass.as_ref()
            {
                let offscreen_renderer = self.offscreen_renderer.get_or_insert_with(|| {
                    Renderer2D::new(&self.gpu, self.pool.format.texture_format())
                });
                offscreen_renderer.draw_with_layers(
                    current.target().view(),
                    layout.output_extent,
                    layout.ui_scale,
                    under,
                    None,
                    layers,
                )?;
            }
            if separate_ui {
                if !self.glass_panes.is_empty() {
                    let glass_out = self.pool.acquire(&self.gpu, layout.output_extent)?;
                    self.glass.scale = layout.ui_scale;
                    self.glass.panes.clear();
                    self.glass.panes.extend_from_slice(&self.glass_panes);
                    let gctx = GraphicsPostContext::new(
                        &self.gpu,
                        current.target(),
                        glass_out.target(),
                        input.dt,
                    )
                    .with_logical_size(logical_size_u32);
                    self.glass.render(&gctx)?;
                    self.last_glass_panes = self.glass_panes.len();
                    self.glass_idle_frames = 0;
                    self.pool.recycle(current, &mut retired);
                    current = glass_out;
                }
                if let Some(parts) = &ordered {
                    current = self.ordered_glass(
                        current,
                        parts,
                        layout.ui_scale,
                        logical_size_u32,
                        input.dt,
                        layers,
                        &mut retired,
                        &mut stats.ui_draws,
                    )?;
                } else if !has_glass {
                    self.note_idle_glass();
                }
            }
            if self.linear_surface {
                if separate_ui
                    && ordered.is_none()
                    && let Some(ui) = input.ui
                    && !ui.is_empty()
                {
                    stats.ui_draws = self
                        .offscreen_renderer
                        .get_or_insert_with(|| {
                            Renderer2D::new(&self.gpu, self.pool.format.texture_format())
                        })
                        .draw_with_layers(
                            current.target().view(),
                            layout.output_extent,
                            layout.ui_scale,
                            ui,
                            None,
                            layers,
                        )?;
                }
                #[cfg(feature = "gameplay")]
                self.draw_particle_stage(
                    false,
                    ParticleStage2D::UiOverlay,
                    current.target().view(),
                    layout.output_extent,
                    layout.output_extent,
                    layout.ui_scale,
                    input.dt,
                    input.time,
                )?;
            }
            final_coverage = Rect::new(
                0.0,
                0.0,
                layout.output_extent[0] as f32,
                layout.output_extent[1] as f32,
            );
            final_transform = ResolveTransform::IDENTITY;
            final_filter = ResolveFilter::Nearest;
            final_clear = input.clear.map(|_| Color::TRANSPARENT);
        } else if self.config.composition == CompositionMode2D::UiOverWorld || !has_glass {
            self.note_idle_glass();
        }

        let compositor = self
            .compositor
            .get_or_insert_with(|| CompositePass::new(&self.gpu, self.output_format));
        compositor.linear_surface = self.linear_surface;
        compositor.draw(
            &self.gpu,
            current.id(),
            current.target(),
            output_view,
            layout.output_extent,
            final_coverage,
            final_transform,
            final_filter,
            final_clear,
        )?;
        self.pool.recycle(current, &mut retired);

        if !self.linear_surface {
            if self.config.composition == CompositionMode2D::UiOverWorld
                && ordered.is_none()
                && let Some(ui) = input.ui
                && !ui.is_empty()
            {
                stats.ui_draws = self.output_renderer.draw_with_layers(
                    output_view,
                    layout.output_extent,
                    layout.ui_scale,
                    ui,
                    None,
                    layers,
                )?;
            }

            #[cfg(feature = "gameplay")]
            self.draw_particle_stage(
                true,
                ParticleStage2D::UiOverlay,
                output_view,
                layout.output_extent,
                layout.output_extent,
                layout.ui_scale,
                input.dt,
                input.time,
            )?;
        }
        self.pool.end_frame(&mut retired);
        self.evict_compositor_ids(&retired);
        stats.pool = self.pool.stats();
        Ok(stats)
    }

    // Each pane samples all preceding UI. Reuse the two pool targets as a ping-pong pair.
    fn ordered_glass(
        &mut self,
        mut current: pool::PooledTarget,
        parts: &[(Canvas, Option<GlassParams>)],
        scale: f32,
        logical: [u32; 2],
        dt: f32,
        layers: &GpuLayers,
        retired: &mut Vec<u64>,
        stats: &mut RenderStats,
    ) -> Result<pool::PooledTarget, GraphicsError> {
        self.glass.scale = scale;
        self.glass_idle_frames = 0;
        for (content, pane) in parts {
            if !content.is_empty() {
                let renderer = self.offscreen_renderer.get_or_insert_with(|| {
                    Renderer2D::new(&self.gpu, self.pool.format.texture_format())
                });
                let drawn = renderer.draw_with_layers(
                    current.target().view(),
                    current.size(),
                    scale,
                    content,
                    None,
                    layers,
                )?;
                stats.draw_calls += drawn.draw_calls;
                stats.instances += drawn.instances;
                stats.triangles += drawn.triangles;
                stats.upload_bytes += drawn.upload_bytes;
            }
            if let Some(pane) = pane {
                let next = self.pool.acquire(&self.gpu, current.size())?;
                self.glass.panes.clear();
                let mut pane = *pane;
                if let Some(status) = self.display_color {
                    pane.headroom = status.ui_headroom;
                }
                self.glass.panes.push(pane);
                let ctx = GraphicsPostContext::new(&self.gpu, current.target(), next.target(), dt)
                    .with_logical_size(logical);
                self.glass.render(&ctx)?;
                self.last_glass_panes += 1;
                self.pool.recycle(current, retired);
                current = next;
            }
        }
        Ok(current)
    }

    #[cfg(feature = "gameplay")]
    fn step_particle_sources(&self, dt: f32) -> Result<(), GraphicsError> {
        let mut stepped_ids: Vec<u64> = Vec::new();
        for src in self
            .registered_particles
            .iter()
            .map(|r| &r.source)
            .chain(self.presentation_particles.iter())
        {
            if !src.simulator.device_matches(&self.gpu) {
                return Err(GraphicsError::Readback(
                    "GPU particle simulator belongs to a different or lost GraphicsDevice".into(),
                ));
            }
            let Some(step) = src.step else {
                continue;
            };
            let sim_id = src.simulator.id();
            if stepped_ids.contains(&sim_id) {
                continue;
            }
            stepped_ids.push(sim_id);
            let eff_dt = if dt.is_finite() && dt > 0.0 && step.time_scale.is_finite() {
                (dt * step.time_scale).max(0.0)
            } else {
                0.0
            };
            if eff_dt > 0.0 {
                src.simulator
                    .simulate(src.count, eff_dt, step.max_age, step.gravity)?;
            }
        }
        Ok(())
    }

    #[cfg(feature = "gameplay")]
    #[allow(clippy::too_many_arguments)]
    fn draw_particle_stage(
        &mut self,
        to_output: bool,
        stage: ParticleStage2D,
        view: &horizon_gpu::TextureView,
        target_extent: [u32; 2],
        output_extent: [u32; 2],
        scale: f32,
        dt: f32,
        time: f64,
    ) -> Result<(), GraphicsError> {
        let mut items: Vec<ParticleBatchItem<'_>> = Vec::new();
        for src in self
            .registered_particles
            .iter()
            .map(|r| &r.source)
            .chain(self.presentation_particles.iter())
        {
            if src.stage == stage && src.count > 0 {
                items.push(ParticleBatchItem {
                    simulator: &src.simulator,
                    count: src.count,
                    style: &src.style,
                    transform: src.transform,
                    blend: src.blend,
                    clip: src.clip,
                });
            }
        }

        if !items.is_empty() {
            let format = if to_output {
                self.output_format
            } else {
                self.pool.format.texture_format()
            };
            let slot = if to_output {
                &mut self.particle_renderer_output
            } else {
                &mut self.particle_renderer_offscreen
            };
            let rebuild = slot
                .as_ref()
                .is_none_or(|r| !r.matches_device(&self.gpu, format));
            if rebuild {
                *slot = Some(ParticleRenderer2D::new(&self.gpu, format));
            }
            if let Some(renderer) = slot.as_mut() {
                let _ =
                    renderer.render_batch(&self.gpu, view, target_extent, scale, &items, None)?;
            }
        }

        if let Some(hook) = self.particle_hook.as_mut() {
            let ctx = ParticlePassContext {
                stage,
                target_size: target_extent,
                output_size: output_extent,
                scale,
                dt,
                time,
            };
            hook(&self.gpu, view, &ctx)?;
        }
        Ok(())
    }

    fn note_idle_glass(&mut self) {
        self.glass_idle_frames = self.glass_idle_frames.saturating_add(1);
        if self.glass_idle_frames > 120 {
            self.glass.release();
            self.glass_idle_frames = 0;
        }
    }

    fn note_idle_effects(&mut self) {
        self.note_idle_glass();
        self.presentation_post.note_idle();
    }

    fn evict_compositor_ids(&mut self, ids: &[u64]) {
        if let Some(compositor) = &mut self.compositor {
            compositor.evict_ids(ids);
        }
        if let Some(off_comp) = &mut self.offscreen_compositor {
            off_comp.evict_ids(ids);
        }
    }
}

fn sanitize_scale(scale: f32) -> f32 {
    if scale.is_finite() && scale > 0.0 {
        scale
    } else {
        1.0
    }
}

fn check_extent(gpu: &GraphicsDevice, extent: [u32; 2]) -> Result<(), GraphicsError> {
    let limit = gpu.device.limits().max_texture_dimension_2d;
    let [width, height] = extent;
    if width == 0 || height == 0 || width > limit || height > limit {
        Err(GraphicsError::Size {
            width,
            height,
            limit,
        })
    } else {
        Ok(())
    }
}

/// Regression source for the opt-in real adapter suite. Sample interiors, away from coverage ramps.
#[cfg(all(test, feature = "effects", not(target_arch = "wasm32")))]
mod material_pixels {
    use super::*;
    use crate::graphics::{BlendMode, Filter, Image};
    use glam::Vec3;

    // Reuse the same pipeline, cached passes and device across attachment changes.
    async fn verify_float_switches(gpu: &GraphicsDevice, pipeline: &mut Pipeline2D) {
        use horizon_graphics::TargetFormat::{Rgba8, Rgba16Float};
        use horizon_gpu::SurfaceColorSpace::{Auto, ExtendedSrgb, ExtendedSrgbLinear};
        pipeline
            .post_mut()
            .add_graphics_effect("blur", BlurEffect::new(2.0));
        pipeline
            .post_mut()
            .add(FadePass2D::new(Color::TRANSPARENT, 0.5));
        for (format, space, width) in [
            (Rgba8, Auto, 32),
            (Rgba16Float, ExtendedSrgb, 48),
            (Rgba16Float, ExtendedSrgbLinear, 32),
            (Rgba8, Auto, 48),
        ] {
            let target = gpu.target_with_format(width, 16, format).unwrap();
            pipeline.reset_device(gpu, target.format());
            pipeline.set_surface_space(space);
            let mut world = Canvas::new();
            world.fill_rect(
                Rect::new(0., 0., width as f32, 16.),
                Color::rgba(2.5, 0.5, 0.25, 0.5),
            );
            let mut ui = Canvas::new();
            ui.fill_rect(Rect::new(0., 0., 8., 16.), Color::rgb(0.5, 0.25, 0.75));
            pipeline
                .render_target(
                    &target,
                    1.,
                    FrameInput2D::new(&world)
                        .with_ui(&ui)
                        .with_clear(Some(Color::TRANSPARENT)),
                )
                .unwrap();
            let rgba = target
                .read_rgba_float_region(gpu, width - 5, 8, 1, 1)
                .await
                .unwrap();
            let linear = space == ExtendedSrgbLinear;
            let transfer = |v: f32| {
                if linear {
                    ((v + 0.055) / 1.055).powf(2.4)
                } else {
                    v
                }
            };
            for (i, expected) in [
                (1, 0.5 * transfer(0.5)),
                (2, 0.5 * transfer(0.25)),
                (3, 0.5),
            ] {
                assert!(
                    (rgba[i] - expected).abs() < 0.012,
                    "{space:?} {rgba:?} channel {i} expected {expected}"
                );
            }
            if format == Rgba16Float {
                assert!(
                    (rgba[0] - 0.5 * transfer(2.5)).abs() < 0.025,
                    "{space:?} HDR {rgba:?}"
                );
            }
            let hud = target
                .read_rgba_float_region(gpu, 4, 8, 1, 1)
                .await
                .unwrap();
            assert!(
                (hud[0] - transfer(0.5)).abs() < 0.008 && (hud[3] - 1.).abs() < 0.002,
                "{space:?} HUD {hud:?}"
            );
            if linear || format == Rgba8 {
                let capture = target.read_rgba_region(gpu, 4, 8, 1, 1).await.unwrap();
                for (v, reference) in capture.iter().zip([128, 64, 191, 255]) {
                    assert!(
                        v.abs_diff(reference) <= 2,
                        "{space:?} screenshot {capture:?}"
                    );
                }
            }
        }
    }

    fn near(pixels: &[u8], x: usize, expected: [u8; 4]) {
        let offset = 4 * (2 * 32 + x);
        for (&actual, want) in pixels[offset..offset + 4].iter().zip(expected) {
            assert!(
                actual.abs_diff(want) <= 2,
                "x={x} expected {expected:?}, got {:?}",
                &pixels[offset..offset + 4]
            );
        }
    }

    #[test]
    #[ignore = "requires a real WebGPU adapter"]
    fn nested_mask_restore_multiply_and_composite_pixels() {
        pollster::block_on(async {
            let gpu = GraphicsDevice::headless().await.unwrap();
            let output = gpu.target(32, 4).unwrap();
            let mut pipeline = Pipeline2D::new(&gpu, RenderTarget::FORMAT);
            pipeline.config_mut().pipeline = RenderPipeline::Fancy;
            pipeline.config_mut().scaler_mode = None;
            let r = |x, w| Rect::new(x, 0., w, 4.);
            let mut world = Canvas::new();
            world.fill_rect(r(0., 32.), Color::WHITE);
            world.masked(
                |c| c.fill_rect(r(4., 16.), Color::WHITE),
                |c| {
                    c.fill_rect(r(0., 32.), Color::RED);
                    c.masked(
                        |m| {
                            m.fill_rect(r(8., 16.), Color::WHITE);
                            m.fill_rect(r(8., 4.), Color::WHITE);
                        },
                        |c| c.fill_rect(r(0., 32.), Color::GREEN),
                    );
                    c.fill_rect(r(12., 4.), Color::BLUE);
                },
            );
            world.blended(BlendMode::Multiply, |c| {
                c.fill_rect(r(24., 8.), Color::rgba(0., 0., 0., 0.5))
            });
            let mut ui = Canvas::new();
            ui.fill_rect(r(28., 4.), Color::RED);
            pipeline
                .render_target(&output, 1., FrameInput2D::new(&world).with_ui(&ui))
                .unwrap();
            let pixels = output.read_rgba(&gpu).await.unwrap();
            for (x, want) in [
                (2, [255; 4]),
                (6, [255, 0, 0, 255]),
                (10, [0, 255, 0, 255]),
                (14, [0, 0, 255, 255]),
                (18, [0, 255, 0, 255]),
                (22, [255; 4]),
                (26, [128, 128, 128, 255]),
                (30, [255, 0, 0, 255]),
            ] {
                near(&pixels, x, want);
            }
            verify_float_switches(&gpu, &mut pipeline).await;
        });
    }

    #[test]
    #[ignore = "requires a real WebGPU adapter"]
    fn scene_light_cells_rebuild_after_minimize() {
        use crate::scene2d::{Scene2D, Scene2DApp, Scene2DContext};
        use horizon_lighting::{Light2D, LightCellsStatus};
        struct Room;
        impl Scene2DApp for Room {
            fn render_world(&mut self, ctx: &mut Scene2DContext<'_>, frame: &mut crate::Frame) {
                frame.fill_rect(ctx.camera.bounds(), Color::WHITE);
            }
        }
        pollster::block_on(async {
            let gpu = GraphicsDevice::headless().await.unwrap();
            let output = gpu.target(32, 32).unwrap();
            let mut pipeline = Pipeline2D::new(&gpu, RenderTarget::FORMAT);
            pipeline.config_mut().pipeline = RenderPipeline::Fancy;
            pipeline.config_mut().scaler_mode = None;
            let config = crate::EngineConfig::default();
            let mut lights = Lighting2D::new(Vec3::splat(0.1));
            lights.lighting_pixel_size = 2.;
            lights.add_light(Light2D::point(glam::Vec2::ZERO, Vec3::ONE, 12., 1.));
            let scene = Scene2D::new(Room, &config).with_lighting(lights);
            let mut engine = crate::GameEngine::new(config);
            engine.resize([32, 32], 1.);
            engine.start(scene);
            let mut first = None;
            for _ in 0..2 {
                let frame = engine.tick(1. / 60.);
                let (lighting, view) = frame.lighting.as_ref().unwrap();
                let input = FrameInput2D::new(&frame.canvas).with_lighting(lighting, *view);
                assert!(pipeline.render_target(&output, 1., input).unwrap().lit);
                let status = pipeline
                    .light_renderer
                    .as_ref()
                    .unwrap()
                    .light_cells_status();
                assert!(
                    matches!(status, LightCellsStatus::Built { count: [x,y], .. } if x > 0 && y > 0),
                    "{status:?}"
                );
                let pixels = output.read_rgba(&gpu).await.unwrap();
                assert!(pixels.chunks_exact(4).any(|p| p[0] > 0));
                if let Some(previous) = &first {
                    assert_eq!(previous, &pixels);
                }
                first = Some(pixels);
                pipeline.release_light_cells();
            }
        });
    }

    #[test]
    #[ignore = "requires a real WebGPU adapter"]
    fn deferred_material_replay_only_runs_for_active_consumers() {
        pollster::block_on(async {
            let gpu = GraphicsDevice::headless().await.unwrap();
            let target = gpu.target(16, 16).unwrap();
            let mut pipeline = Pipeline2D::new(&gpu, RenderTarget::FORMAT);
            pipeline.config_mut().pipeline = RenderPipeline::Fancy;
            pipeline.config_mut().scaler_mode = None;
            let area = Rect::new(0., 0., 16., 16.);
            let art = Image::solid(Color::WHITE);
            let shine = art.surface_map_with_specular(None, None, 1., &art).unwrap();
            let mut render = |lighting: &Lighting2D, map: Option<&Image>, caster: bool| {
                let mut world = Canvas::new();
                world.sprite_surface(map, 0., caster, |c| c.image(&art, area, Color::WHITE));
                let input = FrameInput2D::new(&world).with_lighting(lighting, area);
                let stats = pipeline.render_target(&target, 1., input).unwrap();
                assert!(stats.lit);
                stats.world_draws.draw_calls
            };
            let mut lighting = Lighting2D::new(Vec3::ZERO);
            lighting.ambient_occlusion.enabled = false;
            assert_eq!(render(&lighting, Some(&shine), false), 1);
            lighting.add_light(horizon_lighting::Light2D::point(
                glam::Vec2::splat(8.),
                Vec3::ONE,
                16.,
                1.,
            ));
            assert_eq!(render(&lighting, None, false), 1);
            assert_eq!(render(&lighting, Some(&shine), false), 2);
            assert_eq!(render(&lighting, None, true), 1);
            lighting.ambient_occlusion.enabled = true;
            lighting.ambient_occlusion.strength = 1.;
            assert_eq!(render(&lighting, None, true), 2);
        });
    }

    #[test]
    #[ignore = "requires a real WebGPU adapter"]
    fn deferred_material_and_ao_debug_pixels() {
        pollster::block_on(async {
            let gpu = GraphicsDevice::headless().await.unwrap();
            let output = gpu.target(32, 4).unwrap();
            let mut pipeline = Pipeline2D::new(&gpu, RenderTarget::FORMAT);
            pipeline.config_mut().pipeline = RenderPipeline::Fancy;
            pipeline.config_mut().scaler_mode = None;
            let area = Rect::new(0., 0., 32., 4.);
            let mut world = Canvas::new();
            let art = Image::solid(Color::WHITE);
            let map = Image::from_rgba(1, 1, vec![128, 128, 64, 255], Filter::Nearest).unwrap();
            world.surface(Some(&map), 0., |c| c.image(&art, area, Color::WHITE));
            world.surface(None, 1., |c| {
                c.fill_rect(Rect::new(16., 0., 16., 4.), Color::WHITE)
            });
            let mut lights = Lighting2D::new(Vec3::ZERO);
            lights.ambient_occlusion.enabled = true;
            lights.lighting_pixel_size = 2.;
            let stats = pipeline
                .render_target(
                    &output,
                    1.,
                    FrameInput2D::new(&world).with_lighting(&lights, area),
                )
                .unwrap();
            assert!(stats.lit);
            let pixels = output.read_rgba(&gpu).await.unwrap();
            near(&pixels, 4, [0, 0, 0, 255]);
            // An emissive white pixel is lit to 1.0, which C# `rollOff` (deferred.slang, peak 1,
            // knee 0.8) brings to 0.8 + 0.2 (1 - e^-1) = 0.9264, 236 of 255. The 216 this once
            // expected was the old Rust curve 1 / (1 + 0.18).
            near(&pixels, 20, [236, 236, 236, 255]);
            lights.show_ambient_occlusion = true;
            pipeline
                .render_target(
                    &output,
                    1.,
                    FrameInput2D::new(&world).with_lighting(&lights, area),
                )
                .unwrap();
            let pixels = output.read_rgba(&gpu).await.unwrap();
            near(&pixels, 4, [64, 64, 64, 255]);
            near(&pixels, 20, [255; 4]);
        });
    }
}

#[cfg(test)]
mod legacy_effect_tests {
    use super::*;
    #[test]
    fn reusable_effects_forward_raw_passes_and_clear_overrides() {
        let mut blur = BlurEffect::default();
        let mut bloom = BloomEffect::default();
        for passes in [2, 0, 4, 9] {
            blur.region = Some([0, 0, 2, 2]);
            bloom.levels = 8;
            assert_eq!(bloom.effective_levels(), 8);
            bloom.radius = 3.;
            apply_bloom(
                &mut bloom,
                BloomParams2D {
                    passes,
                    ..Default::default()
                },
            );
            apply_blur(
                &mut blur,
                BlurParams2D {
                    passes,
                    ..Default::default()
                },
            );
            assert_eq!((bloom.levels, bloom.radius, bloom.passes), (0, 1., passes));
            assert_eq!((blur.radius, blur.passes), (8., passes));
            assert_eq!(blur.region, None);
            assert_eq!(blur.effective_min_rounds(), passes.min(4));
            assert_eq!(
                bloom.effective_levels(),
                if passes == 0 { 5 } else { 3 + passes.min(4) }
            );
        }
    }
}
