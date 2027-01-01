//! 2D lighting for Horizon: complete CPU light/occluder/AO/emissive queries
//! and a portable WebGPU deferred lighting pass.
//!
//! Covers C# `Light2D` (`Point`, `Spot`, `Directional`), `direction`,
//! `outer_angle` (`cone_angle`), `cone_softness`, `height`, `glow`, `size` (soft
//! penumbra), `flicker`, `reach`, `sprite_shadow`, `EmissiveSource2D`,
//! `AmbientOcclusion2D`, height/opacity-aware `Occluder2D`, signed-distance
//! `OcclusionField2D`, tiled light culling (`LightTiles`), and WebGPU
//! `RendererLight2D`.

use glam::{Vec2, Vec3};
use horizon_core::Rect;
use std::sync::Mutex;

mod cells;
mod gi;
mod material;
mod tone;
pub use cells::{LightCellGrid, LightCellsOptions, LightCellsStatus, should_build_light_cells};
use cells::{f32_to_f16_bits, fit_capacity};
pub use gi::{LightingMode, PathTracing2D};
pub use horizon_graphics::ToneMap;
pub use material::{
    MATERIAL_CLEAR, MATERIAL_CLEAR_COLOR, MATERIAL_FORMAT, OPEN_GREEN, RECEIVER_THRESHOLD,
    SpecularOptions, highlight as specular_highlight, is_sprite_receiver, smoothstep, sprite_green,
    surface_facing,
};
pub use tone::{DEFAULT_MAX_PEAK, roll_off};

/// What kind of light a [`Light2D`] represents, matching C# `Horizon.Rendering.Lighting.LightType`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum LightType {
    /// Omnidirectional radial falloff within `radius`.
    #[default]
    Point = 0,
    /// Directional cone centered on `direction`, `outer_angle` to each side.
    Spot = 1,
    /// Infinite parallel rays along `direction` with shadow distance `reach`.
    Directional = 2,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Light2D {
    pub light_type: LightType,
    pub position: Vec2,
    /// Beam direction angle in radians (`0` along `+X`, CCW with `+Y` up).
    pub direction: f32,
    /// From the axis of a spot to its edge in radians, half the width of the cone, as in `SpotLight3D`.
    pub outer_angle: f32,
    /// Soft fade fraction at the cone edge in `[0.0, 1.0]`.
    pub cone_softness: f32,
    /// Maximum raycast distance in world units for directional shadows.
    pub shadow_distance: f32,
    pub color: Vec3,
    pub range: f32,
    pub intensity: f32,
    /// The exponent of the falloff `(1 - d² / r²)^attenuation`. **`2.0`, the default, is the C#
    /// falloff** (`direct.slang` `lightReach`: `falloff = (1 - d²/r²)²`, 0.9216 at a fifth of the
    /// radius). C# has no such field, any other value is a Rust extension: `1.0` fades more
    /// slowly, `3.0` more steeply.
    pub attenuation: f32,
    /// Elevation above the 2D plane in world units (`48.0` default in C#).
    pub height: f32,
    /// Atmospheric air glow hanging around the light (`0.0` = none).
    pub glow: f32,
    /// Emitter radius in world units (`0.0` = hard shadows, `> 0.0` = soft penumbra).
    pub size: f32,
    /// Deterministic flame/lamp waver factor (`0.0` = steady).
    pub flicker: f32,
    /// Shadow opacity from sprite/translucent occluders in `[0.0, 1.0]`.
    pub sprite_shadow: f32,
    /// How much of the light goes on from what it falls on when it is path traced, 1 being all
    /// of it and 0 a lamp that only lights things directly.
    pub bounce: f32,
    pub cast_shadows: bool,
    pub enabled: bool,
}

impl Default for Light2D {
    fn default() -> Self {
        Self {
            light_type: LightType::Point,
            position: Vec2::ZERO,
            direction: -std::f32::consts::FRAC_PI_2,
            outer_angle: std::f32::consts::FRAC_PI_4,
            cone_softness: 0.5,
            shadow_distance: 400.0,
            color: Vec3::ONE,
            range: 128.0,
            intensity: 1.0,
            attenuation: 2.0,
            height: 48.0,
            glow: 0.0,
            size: 0.0,
            flicker: 0.0,
            sprite_shadow: 1.0,
            bounce: 1.0,
            cast_shadows: true,
            enabled: true,
        }
    }
}

impl Light2D {
    pub fn point(position: Vec2, color: Vec3, radius: f32, intensity: f32) -> Self {
        Self {
            light_type: LightType::Point,
            position,
            color,
            range: radius,
            intensity,
            ..Self::default()
        }
    }

    pub fn spot(
        position: Vec2,
        direction: f32,
        outer_angle: f32,
        color: Vec3,
        radius: f32,
        intensity: f32,
    ) -> Self {
        Self {
            light_type: LightType::Spot,
            position,
            direction,
            outer_angle,
            color,
            range: radius,
            intensity,
            ..Self::default()
        }
    }

    pub fn directional(direction: f32, color: Vec3, intensity: f32, reach: f32) -> Self {
        Self {
            light_type: LightType::Directional,
            direction,
            color,
            intensity,
            shadow_distance: reach.max(1.0),
            ..Self::default()
        }
    }

    pub fn with_direction(mut self, radians: f32) -> Self {
        self.direction = radians;
        self
    }

    pub fn with_outer_angle(mut self, radians: f32) -> Self {
        self.outer_angle = radians.max(0.0);
        self
    }

    pub fn with_cone_softness(mut self, softness: f32) -> Self {
        self.cone_softness = softness.clamp(0.0, 1.0);
        self
    }

    pub fn with_height(mut self, height: f32) -> Self {
        self.height = height.max(0.0);
        self
    }

    pub fn with_glow(mut self, glow: f32) -> Self {
        self.glow = glow.max(0.0);
        self
    }

    pub fn with_size(mut self, size: f32) -> Self {
        self.size = size.max(0.0);
        self
    }

    pub fn with_flicker(mut self, flicker: f32) -> Self {
        self.flicker = flicker.max(0.0);
        self
    }

    pub fn with_reach(mut self, reach: f32) -> Self {
        self.shadow_distance = reach.max(1.0);
        self
    }

    pub fn with_sprite_shadow(mut self, sprite_shadow: f32) -> Self {
        self.sprite_shadow = sprite_shadow.clamp(0.0, 1.0);
        self
    }

    pub fn dir_vec(&self) -> Vec2 {
        let (s, c) = self.direction.sin_cos();
        Vec2::new(c, s)
    }

    pub fn cone_cosines(&self) -> (f32, f32) {
        if self.light_type != LightType::Spot {
            return (-2.0, -2.0);
        }
        // inner = outer * (1 - clamp(cone_softness, 0.01, 1)), never quite hard. The guard keeps the smoothstep's edges apart.
        let half = self.outer_angle.clamp(0.0, std::f32::consts::PI);
        let soft = self.cone_softness.clamp(0.01, 1.0);
        let inner = (half * (1.0 - soft)).cos();
        let outer = half.cos();
        (inner.max(outer + 1e-4), outer)
    }

    /// Computes effective `(intensity, radius)` modulated deterministically by `flicker` and `time`.
    pub fn effective_params(&self, time: f32, index: usize) -> (f32, f32) {
        if self.flicker <= 0.0 || !time.is_finite() {
            return (self.intensity.max(0.0), self.range.max(0.0));
        }
        let phase = index as f32 * 1.731 + self.position.x * 0.037 + self.position.y * 0.053;
        let w1 = (time * 7.3 + phase).sin();
        let w2 = (time * 13.7 + phase * 1.9).sin();
        let w3 = (time * 23.1 + phase * 0.6).cos();
        let wave = (w1 * 0.5 + w2 * 0.35 + w3 * 0.15).clamp(-1.0, 1.0);
        let f = self.flicker.clamp(0.0, 1.0);
        let i_mul = (1.0 + wave * 0.28 * f).max(0.1);
        let r_mul = (1.0 + wave * 0.10 * f).max(0.25);
        (
            self.intensity.max(0.0) * i_mul,
            self.range.max(0.0) * r_mul,
        )
    }

    pub fn affects_rect(&self, rect: Rect) -> bool {
        if !self.enabled || self.intensity <= 0.0 {
            return false;
        }
        if self.light_type == LightType::Directional {
            return true;
        }
        if self.range <= 0.0 {
            return false;
        }
        let max_r = self.range * (1.0 + self.flicker.clamp(0.0, 1.0) * 0.1);
        let c = rect.center();
        let half = rect.size() * 0.5;
        let d = (self.position - c).abs() - half;
        let outside = Vec2::new(d.x.max(0.0), d.y.max(0.0));
        outside.length_squared() <= max_r * max_r
    }
}

/// What one light brings to a point, see [`Lighting2D::light_reach`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct LightReach {
    /// `intensity * falloff * visibility`, the light before the surface and the occlusion have
    /// their say (C# `reach`).
    pub reach: f32,
    /// The falloff alone, 1 for a directional light (C# `falloff`).
    pub falloff: f32,
    /// Where the light is seen from, relative to the point; far off along the rays for a
    /// directional one (C# `toLight`).
    pub to_light: Vec2,
}

/// Axis-aligned 2D occluder in world units with configurable opacity (sprite vs solid wall) and height.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Occluder2D {
    pub rect: Rect,
    /// `1.0` for solid walls; `< 1.0` for translucent/sprite shadow casters.
    pub opacity: f32,
    /// World height (`0.0` = inherits global wall height / taller than any light).
    pub height: f32,
}

impl Occluder2D {
    pub fn new(rect: Rect) -> Self {
        Self {
            rect,
            opacity: 1.0,
            height: 0.0,
        }
    }

    pub fn sprite(rect: Rect, opacity: f32, height: f32) -> Self {
        Self {
            rect,
            opacity: opacity.clamp(0.0, 1.0),
            height: height.max(0.0),
        }
    }

    pub fn with_opacity(mut self, opacity: f32) -> Self {
        self.opacity = opacity.clamp(0.0, 1.0);
        self
    }

    pub fn with_height(mut self, height: f32) -> Self {
        self.height = height.max(0.0);
        self
    }

    pub fn contains(&self, p: Vec2) -> bool {
        self.rect.contains(p)
    }

    /// Exact signed distance from point `p` to this rectangle (negative inside).
    pub fn signed_distance(&self, p: Vec2) -> f32 {
        let half = self.rect.size() * 0.5;
        let d = (p - self.rect.center()).abs() - half;
        let outside = d.max(Vec2::ZERO).length();
        let inside = d.x.max(d.y).min(0.0);
        outside + inside
    }

    /// Slab intersection returning `(hit, enter_t, exit_t)` along segment `p0 -> p1` (`t` in `[0, 1]`).
    pub fn segment_interval(&self, p0: Vec2, p1: Vec2) -> Option<(f32, f32)> {
        let min = self.rect.min();
        let max = self.rect.max();
        let d = p1 - p0;
        let mut tmin = 0.0f32;
        let mut tmax = 1.0f32;
        for axis in 0..2 {
            let (s, dir, min_a, max_a) = match axis {
                0 => (p0.x, d.x, min.x, max.x),
                _ => (p0.y, d.y, min.y, max.y),
            };
            if dir.abs() < 1e-6 {
                if s < min_a || s > max_a {
                    return None;
                }
            } else {
                let inv = 1.0 / dir;
                let mut t1 = (min_a - s) * inv;
                let mut t2 = (max_a - s) * inv;
                if t1 > t2 {
                    std::mem::swap(&mut t1, &mut t2);
                }
                tmin = tmin.max(t1);
                tmax = tmax.min(t2);
                if tmin > tmax {
                    return None;
                }
            }
        }
        (tmax >= 0.0 && tmin <= 1.0).then_some((tmin.max(0.0), tmax.min(1.0)))
    }

    /// Slab intersection for segment `p0 -> p1`.
    pub fn segment_hit(&self, p0: Vec2, p1: Vec2) -> bool {
        self.segment_interval(p0, p1).is_some()
    }
}

/// Spotlight descriptor convertible to [`Light2D`]. Preserved for compatibility.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SpotLight2D {
    pub position: Vec2,
    /// Beam direction angle in radians (`0` along `+X`, CCW with `+Y` up).
    pub direction: f32,
    /// Full cone width in radians.
    pub cone_angle: f32,
    /// Softness fraction of cone edge in `[0, 1]`.
    pub cone_softness: f32,
    pub color: Vec3,
    pub radius: f32,
    pub intensity: f32,
    pub attenuation: f32,
    pub height: f32,
    pub glow: f32,
    pub size: f32,
    pub flicker: f32,
    pub sprite_shadow: f32,
    pub cast_shadows: bool,
    pub enabled: bool,
}

impl Default for SpotLight2D {
    fn default() -> Self {
        Self {
            position: Vec2::ZERO,
            direction: -std::f32::consts::FRAC_PI_2,
            cone_angle: std::f32::consts::FRAC_PI_2,
            cone_softness: 0.5,
            color: Vec3::ONE,
            radius: 128.0,
            intensity: 1.0,
            attenuation: 2.0,
            height: 48.0,
            glow: 0.0,
            size: 0.0,
            flicker: 0.0,
            sprite_shadow: 1.0,
            cast_shadows: true,
            enabled: true,
        }
    }
}

impl SpotLight2D {
    pub fn cone_cosines(&self) -> (f32, f32) {
        let half =
            (self.cone_angle.clamp(0.0, std::f32::consts::TAU) * 0.5).min(std::f32::consts::PI);
        let soft = self.cone_softness.clamp(0.01, 1.0);
        let inner = (half * (1.0 - soft)).cos();
        let outer = half.cos();
        (inner.max(outer + 1e-4), outer)
    }

    pub fn dir_vec(&self) -> Vec2 {
        let (s, c) = self.direction.sin_cos();
        Vec2::new(c, s)
    }
}

impl From<SpotLight2D> for Light2D {
    fn from(s: SpotLight2D) -> Self {
        Self {
            light_type: LightType::Spot,
            position: s.position,
            direction: s.direction,
            outer_angle: s.cone_angle * 0.5,
            cone_softness: s.cone_softness,
            color: s.color,
            range: s.radius,
            intensity: s.intensity,
            attenuation: s.attenuation,
            height: s.height,
            glow: s.glow,
            size: s.size,
            flicker: s.flicker,
            sprite_shadow: s.sprite_shadow,
            cast_shadows: s.cast_shadows,
            enabled: s.enabled,
            ..Self::default()
        }
    }
}

/// Directional light descriptor convertible to [`Light2D`]. Preserved for compatibility.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DirectionalLight2D {
    /// Ray direction angle in radians (`0` along `+X`, CCW with `+Y` up).
    pub direction: f32,
    pub color: Vec3,
    pub intensity: f32,
    /// Maximum shadow raycast distance in world units.
    pub reach: f32,
    pub height: f32,
    pub size: f32,
    pub sprite_shadow: f32,
    pub cast_shadows: bool,
    pub enabled: bool,
}

impl Default for DirectionalLight2D {
    fn default() -> Self {
        Self {
            direction: -std::f32::consts::FRAC_PI_2,
            color: Vec3::ONE,
            intensity: 1.0,
            reach: 400.0,
            height: 48.0,
            size: 0.0,
            sprite_shadow: 1.0,
            cast_shadows: true,
            enabled: true,
        }
    }
}

impl DirectionalLight2D {
    pub fn dir_vec(&self) -> Vec2 {
        let (s, c) = self.direction.sin_cos();
        Vec2::new(c, s)
    }
}

impl From<DirectionalLight2D> for Light2D {
    fn from(d: DirectionalLight2D) -> Self {
        Self {
            light_type: LightType::Directional,
            direction: d.direction,
            color: d.color,
            intensity: d.intensity,
            shadow_distance: d.reach,
            height: d.height,
            size: d.size,
            sprite_shadow: d.sprite_shadow,
            cast_shadows: d.cast_shadows,
            enabled: d.enabled,
            ..Self::default()
        }
    }
}

/// Self-luminous 2D emitter (emissive sprite/prop/panel) adding local fill light and air glow
/// without casting shadows against itself.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct EmissiveSource2D {
    pub position: Vec2,
    /// Optional rectangular emitter bounds; when `None`, treated as a point emitter.
    pub rect: Option<Rect>,
    pub color: Vec3,
    pub radius: f32,
    pub intensity: f32,
    /// Air halo contribution independent of surface albedo.
    pub glow: f32,
    pub enabled: bool,
}

impl Default for EmissiveSource2D {
    fn default() -> Self {
        Self {
            position: Vec2::ZERO,
            rect: None,
            color: Vec3::ONE,
            radius: 64.0,
            intensity: 1.0,
            glow: 0.35,
            enabled: true,
        }
    }
}

impl EmissiveSource2D {
    pub fn point(position: Vec2, color: Vec3, radius: f32, intensity: f32) -> Self {
        Self {
            position,
            rect: None,
            color,
            radius: radius.max(1.0),
            intensity: intensity.max(0.0),
            ..Self::default()
        }
    }

    pub fn rect(rect: Rect, color: Vec3, radius: f32, intensity: f32) -> Self {
        Self {
            position: rect.center(),
            rect: Some(rect),
            color,
            radius: radius.max(1.0),
            intensity: intensity.max(0.0),
            ..Self::default()
        }
    }

    pub fn with_glow(mut self, glow: f32) -> Self {
        self.glow = glow.max(0.0);
        self
    }

    pub fn distance(&self, p: Vec2) -> f32 {
        match self.rect {
            Some(r) => {
                let half = r.size() * 0.5;
                let d = (p - r.center()).abs() - half;
                d.max(Vec2::ZERO).length()
            }
            None => (p - self.position).length(),
        }
    }
}

/// 2D screen/world-space corner & crevice darkening matching C# `AmbientOcclusion2D`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct AmbientOcclusion2D {
    pub enabled: bool,
    pub radius: f32,
    pub strength: f32,
    pub samples: u32,
    pub direct_strength: f32,
}

impl AmbientOcclusion2D {
    /// LightCells.ClampAoParams, shared by the CPU evaluator and shader uniforms.
    pub fn clamped(self) -> Self {
        Self {
            enabled: self.enabled && self.strength > 0.,
            samples: self.samples.clamp(1, 32),
            radius: self.radius.max(1.),
            strength: self.strength.clamp(0., 1.),
            direct_strength: self.direct_strength.clamp(0., 1.),
        }
    }
}
impl Default for AmbientOcclusion2D {
    fn default() -> Self {
        Self {
            enabled: false,
            radius: 16.0,
            strength: 0.85,
            samples: 8,
            direct_strength: 0.4,
        }
    }
}

/// 2D lighting scene configuration and light/occluder/emissive lists.
#[derive(Debug, Clone, PartialEq)]
pub struct Lighting2D {
    pub ambient: Vec3,
    pub lights: Vec<Light2D>,
    pub spots: Vec<SpotLight2D>,
    pub directional: Vec<DirectionalLight2D>,
    pub emissive: Vec<EmissiveSource2D>,
    pub occluders: Vec<Occluder2D>,
    pub ambient_occlusion: AmbientOcclusion2D,
    /// Optional pre-baked tile/silhouette mask `(viewport, cols, rows, open_bytes_0_to_255)`.
    pub occlusion_mask: Option<OcclusionMask2D>,
    /// Global wall height (`0.0` = taller than any light).
    pub wall_height: f32,
    /// Global multiplier on `Light2D::glow` (`1.0` default).
    pub glow_scale: f32,
    /// Global extra shadow softness in world units.
    pub shadow_softness: f32,
    /// Finds what blocks light to two world units instead of eight, so that shadows start at the
    /// foot of the thing that throws them. Path traced light always does.
    pub fine_shadows: bool,
    /// Simulation time in seconds used by deterministic light `flicker`.
    pub time: f32,
    /// World Y convention (`true` = `+Y` up as in `Camera2D`, `false` = `+Y` down screen space).
    pub y_up: bool,
    /// Lighting grid spacing in world units. Zero keeps per-screen-pixel evaluation.
    pub lighting_pixel_size: f32,
    pub show_ambient_occlusion: bool,
    pub baked_strength: f32,
    /// Whether light comes straight from the lamps only or is path traced.
    pub mode: LightingMode,
    /// The settings of the path traced light, for [`LightingMode::PathTraced`].
    pub path_tracing: PathTracing2D,
    /// Whether sprites show their normal and occlusion, roughness and metalness maps. Without,
    /// every surface is flat. What glows does so either way.
    pub surface_maps: bool,
    /// What the lit colour is multiplied by before it is mapped to the display.
    pub exposure: f32,
    /// The curve that maps it. [`ToneMap::None`] keeps the C# shoulder, see [`roll_off`].
    pub tone_map: ToneMap,
}

/// Pre-baked tile or silhouette occlusion mask (`255` = open, `0` = blocked).
#[derive(Debug, Clone, PartialEq)]
pub struct OcclusionMask2D {
    pub viewport: Rect,
    pub width: u32,
    pub height: u32,
    pub openness: Vec<u8>,
}

impl OcclusionMask2D {
    pub fn from_bools(viewport: Rect, width: u32, height: u32, blocked: &[bool]) -> Self {
        let len = (width as usize).saturating_mul(height as usize);
        let mut openness = vec![255u8; len];
        for (i, &is_blocked) in blocked.iter().take(len).enumerate() {
            if is_blocked {
                openness[i] = 0;
            }
        }
        Self {
            viewport,
            width: width.max(1),
            height: height.max(1),
            openness,
        }
    }

    pub fn from_grid(
        viewport: Rect,
        width: u32,
        height: u32,
        mut blocked: impl FnMut(u32, u32) -> bool,
    ) -> Self {
        let w = width.max(1);
        let h = height.max(1);
        let mut openness = Vec::with_capacity((w as usize).saturating_mul(h as usize));
        for y in 0..h {
            for x in 0..w {
                openness.push(if blocked(x, y) { 0 } else { 255 });
            }
        }
        Self {
            viewport,
            width: w,
            height: h,
            openness,
        }
    }
}

impl Default for Lighting2D {
    fn default() -> Self {
        Self {
            ambient: Vec3::splat(0.1),
            lights: Vec::new(),
            spots: Vec::new(),
            directional: Vec::new(),
            emissive: Vec::new(),
            occluders: Vec::new(),
            ambient_occlusion: AmbientOcclusion2D::default(),
            occlusion_mask: None,
            wall_height: 0.0,
            glow_scale: 1.0,
            shadow_softness: 0.0,
            fine_shadows: false,
            time: 0.0,
            y_up: true,
            lighting_pixel_size: 0.,
            show_ambient_occlusion: false,
            baked_strength: 1.,
            mode: LightingMode::Direct,
            path_tracing: PathTracing2D::default(),
            surface_maps: true,
            exposure: 1.0,
            tone_map: ToneMap::None,
        }
    }
}

impl Lighting2D {
    pub fn new(ambient: Vec3) -> Self {
        Self {
            ambient,
            ..Self::default()
        }
    }

    pub fn add_light(&mut self, light: Light2D) {
        self.lights.push(light);
    }

    pub fn add_spot(&mut self, light: SpotLight2D) {
        self.spots.push(light);
    }

    pub fn add_directional(&mut self, light: DirectionalLight2D) {
        self.directional.push(light);
    }

    pub fn add_emissive(&mut self, source: EmissiveSource2D) {
        self.emissive.push(source);
    }

    pub fn clear_lights(&mut self) {
        self.lights.clear();
        self.spots.clear();
        self.directional.clear();
        self.emissive.clear();
    }

    pub fn add_occluder(&mut self, rect: Rect) {
        self.occluders.push(Occluder2D::new(rect));
    }

    pub fn add_occluder_ex(&mut self, occluder: Occluder2D) {
        self.occluders.push(occluder);
    }

    pub fn add_sprite_occluder(&mut self, rect: Rect, opacity: f32, height: f32) {
        self.occluders
            .push(Occluder2D::sprite(rect, opacity, height));
    }

    pub fn clear_occluders(&mut self) {
        self.occluders.clear();
        self.occlusion_mask = None;
    }

    pub fn set_occlusion_mask(&mut self, mask: Option<OcclusionMask2D>) {
        self.occlusion_mask = mask;
    }

    pub fn visibility(&self, point: Vec2, light: &Light2D) -> f32 {
        match light.light_type {
            LightType::Directional => {
                let to_source = -light.dir_vec() * light.shadow_distance.max(1.0);
                self.visibility_to(
                    point,
                    point + to_source,
                    light.cast_shadows,
                    light.height,
                    light.size + self.shadow_softness,
                    light.sprite_shadow,
                    true,
                )
            }
            LightType::Point | LightType::Spot => self.visibility_to(
                point,
                light.position,
                light.cast_shadows,
                light.height,
                light.size + self.shadow_softness,
                light.sprite_shadow,
                false,
            ),
        }
    }

    fn visibility_to(
        &self,
        point: Vec2,
        target: Vec2,
        cast_shadows: bool,
        light_height: f32,
        penumbra_size: f32,
        sprite_shadow: f32,
        directional: bool,
    ) -> f32 {
        if !cast_shadows {
            return 1.0;
        }
        let to_light = target - point;
        let dist = to_light.length();
        if dist <= 1e-4 {
            return 1.0;
        }
        let dir = to_light / dist;
        let eps = (dist * 0.001).clamp(0.01, 0.5);
        let start = point + dir * eps;
        let end = target - dir * eps;
        let in_wall = self
            .occluders
            .iter()
            .any(|o| o.opacity >= 0.999 && o.contains(point));
        if in_wall {
            return 0.0;
        }

        let mut vis = 1.0f32;
        if let Some(m) = &self.occlusion_mask
            && m.width > 0
            && m.height > 0
            && m.viewport.width.abs() > f32::EPSILON
            && m.viewport.height.abs() > f32::EPSILON
        {
            let steps = ((dist / 8.0).ceil() as u32).clamp(4, 48);
            for s in 1..steps {
                let t = s as f32 / steps as f32;
                let p = start.lerp(end, t);
                let u = (p.x - m.viewport.x) / m.viewport.width;
                let v = (p.y - m.viewport.y) / m.viewport.height;
                if (0.0..=1.0).contains(&u) && (0.0..=1.0).contains(&v) {
                    let mx = ((u * m.width as f32).floor() as u32).min(m.width - 1);
                    let my = ((v * m.height as f32).floor() as u32).min(m.height - 1);
                    if let Some(&open) = m.openness.get((my * m.width + mx) as usize)
                        && open < 128
                    {
                        return 0.0;
                    }
                }
            }
        }
        for occ in &self.occluders {
            // A sprite that the point itself lies inside does not self-occlude.
            if occ.opacity < 0.999 && occ.contains(point) {
                continue;
            }
            let eff_h = if occ.height > 0.0 {
                occ.height
            } else {
                self.wall_height
            };
            let reach = if !directional && light_height > 0.0 && eff_h > 0.0 && eff_h < light_height
            {
                dist * (eff_h / light_height)
            } else {
                dist
            };

            if let Some((t0, _t1)) = occ.segment_interval(start, end) {
                let hit_dist = t0 * (dist - eps * 2.0) + eps;
                if hit_dist <= reach {
                    if occ.opacity >= 0.999 {
                        return 0.0;
                    }
                    vis *= 1.0 - (occ.opacity * sprite_shadow).clamp(0.0, 1.0);
                    if vis <= 0.0 {
                        return 0.0;
                    }
                }
            } else if penumbra_size > 0.0 {
                // Distance-based soft penumbra near occluder edges when segment grazes by.
                let seg_len = (end - start).length();
                if seg_len > 1e-4 {
                    let mid_t = ((occ.rect.center() - start).dot(dir) / seg_len).clamp(0.05, 0.95);
                    let closest = start + dir * (mid_t * seg_len);
                    let edge_d = occ.signed_distance(closest);
                    let hit_dist = mid_t * seg_len;
                    if hit_dist <= reach && edge_d > 0.0 {
                        let pen =
                            (edge_d * dist / (penumbra_size * hit_dist.max(0.5))).clamp(0.0, 1.0);
                        let smooth = pen * pen * (3.0 - 2.0 * pen);
                        let blocker = if occ.opacity >= 0.999 {
                            1.0
                        } else {
                            (occ.opacity * sprite_shadow).clamp(0.0, 1.0)
                        };
                        vis = vis.min(1.0 - blocker * (1.0 - smooth));
                    }
                }
            }
        }
        vis.clamp(0.0, 1.0)
    }

    pub fn ambient_occlusion_at(&self, point: Vec2) -> f32 {
        let ao = self.ambient_occlusion.clamped();
        if !ao.enabled || ao.radius <= 0.0 || ao.strength <= 0.0 || self.occluders.is_empty() {
            return 1.0;
        }
        let samples = ao.samples;
        let mut min_d = f32::MAX;
        for occ in &self.occluders {
            min_d = min_d.min(occ.signed_distance(point));
        }
        if min_d <= 0.0 || min_d >= ao.radius {
            return 1.0;
        }
        let mut occluded = 0.0f32;
        for i in 0..samples {
            let angle = (i as f32 / samples as f32) * std::f32::consts::TAU;
            let dir = Vec2::new(angle.cos(), angle.sin());
            let mut hit_t = ao.radius;
            for occ in &self.occluders {
                if let Some((t0, _)) = occ.segment_interval(point, point + dir * ao.radius) {
                    hit_t = hit_t.min(t0 * ao.radius);
                }
            }
            occluded += 1.0 - (hit_t / ao.radius);
        }
        (1.0 - ao.strength.clamp(0.0, 1.0) * (occluded / samples as f32)).clamp(0.0, 1.0)
    }

    /// C# `ambientOcclusionPair` of `shaders/lighting/direct.slang` on the CPU, for the rectangle
    /// occluders of this scene: `(with sprites, without sprites)`. The receiver decides which one
    /// counts, a pixel that is itself a sprite that blocks light (it is inside a sprite occluder)
    /// takes the second so it is not hemmed in by itself.
    ///
    /// `field_cell` is the size in world units of a texel of the occlusion field the GPU path
    /// marches (it sets the step, the margin and the wall exit, see [`OcclusionField2D`]). Walls
    /// are the occluders that are solid, sprites the ones that are translucent
    /// (`opacity < 0.999`, the field's sprite flag). The occlusion mask is not part of it.
    pub fn ambient_occlusion_pair_reference(&self, point: Vec2, field_cell: f32) -> (f32, f32) {
        let ao = self.ambient_occlusion.clamped();
        let texel = field_cell.max(1e-3);
        let is_sprite = |o: &Occluder2D| o.opacity < 0.999;
        let has_walls = self.occluders.iter().any(|o| !is_sprite(o));
        let has_sprites = self.occluders.iter().any(is_sprite);
        if !ao.enabled || (!has_walls && !has_sprites) {
            return (1.0, 1.0);
        }
        let radius = ao.radius;
        let samples = ao.samples as i32;
        let walls = |p: Vec2| {
            self.occluders
                .iter()
                .filter(|o| !is_sprite(o))
                .map(|o| o.signed_distance(p))
                .fold(1.0e9f32, f32::min)
        };
        let sprites = |p: Vec2| {
            self.occluders
                .iter()
                .filter(|o| is_sprite(o))
                .map(|o| o.signed_distance(p))
                .fold(1.0e9f32, f32::min)
        };

        let mut at = point;
        let mut base_dir = Vec2::X;
        let mut span = std::f32::consts::TAU;
        let mut share = 1.0f32;
        let d = walls(at);
        let margin = 2.0 * texel;
        let walls_near = d <= radius + margin;
        let sprites_near = has_sprites && sprites(at) <= radius + margin;
        if !walls_near && !sprites_near {
            return (1.0, 1.0);
        }
        if d < texel {
            if -d >= radius {
                return (1.0, 1.0);
            }
            let slope = Vec2::new(
                walls(at + Vec2::new(texel, 0.0)) - walls(at - Vec2::new(texel, 0.0)),
                walls(at + Vec2::new(0.0, texel)) - walls(at - Vec2::new(0.0, texel)),
            );
            if slope.dot(slope) < 1e-8 {
                return (1.0, 1.0);
            }
            let outward = slope.normalize();
            if d < 0.0 {
                at += outward * (-d + 0.5 * texel);
                let still = walls(at);
                if still < 0.0 {
                    at += outward * (-still + 0.5 * texel);
                    if walls(at) < 0.0 {
                        return (1.0, 1.0);
                    }
                }
                share = 1.0 - (-d / radius).clamp(0.0, 1.0);
            }
            base_dir = Vec2::new(outward.y, -outward.x);
            span = std::f32::consts::PI;
        }

        let half_step = 0.5 * span / samples as f32;
        let (sin_half, cos_half) = half_step.sin_cos();
        let cos_step = cos_half * cos_half - sin_half * sin_half;
        let sin_step = 2.0 * sin_half * cos_half;
        let mut direction = Vec2::new(
            base_dir.x * cos_half - base_dir.y * sin_half,
            base_dir.x * sin_half + base_dir.y * cos_half,
        );
        let mut occluded_with = 0.0f32;
        let mut occluded_without = 0.0f32;
        for _ in 0..samples {
            if sprites_near {
                let mut t = 0.5 * texel;
                let mut hit = radius;
                for _ in 0..4 {
                    let ahead = at + direction * t;
                    let distance = if walls_near {
                        walls(ahead).min(sprites(ahead))
                    } else {
                        sprites(ahead)
                    };
                    if distance < 0.05 {
                        hit = t;
                        break;
                    }
                    t += distance.max(0.5 * texel);
                    if t >= radius {
                        break;
                    }
                }
                occluded_with += 1.0 - hit / radius;
            }
            if walls_near {
                let mut t = 0.5 * texel;
                let mut hit = radius;
                for _ in 0..4 {
                    let distance = walls(at + direction * t);
                    if distance < 0.05 {
                        hit = t;
                        break;
                    }
                    t += distance.max(0.5 * texel);
                    if t >= radius {
                        break;
                    }
                }
                occluded_without += 1.0 - hit / radius;
            }
            direction = Vec2::new(
                direction.x * cos_step - direction.y * sin_step,
                direction.x * sin_step + direction.y * cos_step,
            );
        }
        let scale = ao.strength * share / samples as f32;
        let without = 1.0 - scale * occluded_without;
        let with = if sprites_near {
            1.0 - scale * occluded_with
        } else {
            without
        };
        (with, without)
    }

    /// Whether `point` is inside an occluder that is a sprite, which is how the receiver of the
    /// light is told to be a sprite that blocks light (the C# G-buffer's material green).
    pub fn receiver_is_sprite(&self, point: Vec2) -> bool {
        self.occluders
            .iter()
            .any(|o| o.opacity < 0.999 && o.contains(point))
    }

    /// Whether the receiver at `point` is a sprite that blocks light. With the material of the
    /// G-buffer (`material_green` is its green) it is what the pixel says, above a half; without,
    /// it is told from the occluders as in [`receiver_is_sprite`](Self::receiver_is_sprite).
    pub fn receiver_is_sprite_with_material(
        &self,
        point: Vec2,
        material_green: Option<f32>,
    ) -> bool {
        match material_green {
            Some(green) => is_sprite_receiver(green),
            None => self.receiver_is_sprite(point),
        }
    }

    /// The ambient occlusion the lit pass uses for a receiver: C# `green <= 0.5 ? aoWithSprites :
    /// aoWithoutSprites`. A floor is hemmed in by sprites as well, a sprite that blocks light is
    /// not hemmed in by itself. `field_cell` as in
    /// [`ambient_occlusion_pair_reference`](Self::ambient_occlusion_pair_reference).
    pub fn ambient_occlusion_for_receiver(
        &self,
        point: Vec2,
        field_cell: f32,
        material_green: Option<f32>,
    ) -> f32 {
        let (with, without) = self.ambient_occlusion_pair_reference(point, field_cell);
        if self.receiver_is_sprite_with_material(point, material_green) {
            without
        } else {
            with
        }
    }

    /// The highlights of every light on a pixel that is `material_red` shiny, with `normal`, as
    /// the lit pass and the light cells add them: not multiplied by the surface or by the ambient
    /// occlusion (C# `directLight`'s `highlights`). The reach of a light is what the surface
    /// light has before the facing and the occlusion take their share.
    pub fn highlights_reference(
        &self,
        point: Vec2,
        normal: Vec3,
        material_red: f32,
        specular: SpecularOptions,
    ) -> Vec3 {
        let specular = specular.clamped();
        let shine = specular.shine(material_red);
        if shine <= 0.0 {
            return Vec3::ZERO;
        }
        let mut total = Vec3::ZERO;
        let mut one = |light: &Light2D, idx: usize| {
            if let Some(found) = self.light_reach(light, idx, point) {
                total += material::highlight(
                    light.color,
                    found.reach,
                    shine,
                    specular.shininess,
                    normal,
                    found.to_light,
                    light.height,
                );
            }
        };
        for (i, light) in self.lights.iter().enumerate() {
            one(light, i);
        }
        let base = self.lights.len();
        for (i, spot) in self.spots.iter().enumerate() {
            let l: Light2D = (*spot).into();
            one(&l, base + i);
        }
        let dir_base = base + self.spots.len();
        for (i, d) in self.directional.iter().enumerate() {
            let l: Light2D = (*d).into();
            one(&l, dir_base + i);
        }
        total
    }

    /// What one light does to `point`, C# `lightReach` (`direct.slang`): the falloff over the
    /// distance (a point and a spot fade to nothing at their radius with `(1 - d² / r²)` to the
    /// power of the light's `attenuation`, 2 being C#, a directional light is 1 everywhere), the
    /// smoothstep cone of a spot, and the visibility of the light from the point. `None` for a
    /// light that does not get there at all.
    pub fn light_reach(&self, light: &Light2D, index: usize, point: Vec2) -> Option<LightReach> {
        if !light.enabled || light.intensity <= 0.0 {
            return None;
        }
        let (intensity, radius) = light.effective_params(self.time, index);
        if intensity <= 0.0 {
            return None;
        }
        match light.light_type {
            LightType::Directional => {
                let visibility = self.visibility(point, light);
                (visibility > 0.0).then(|| LightReach {
                    reach: intensity * visibility,
                    falloff: 1.0,
                    to_light: -light.dir_vec() * light.shadow_distance.max(1.0),
                })
            }
            LightType::Point | LightType::Spot => {
                if radius <= 0.0 {
                    return None;
                }
                let to_light = light.position - point;
                let distance_squared = to_light.length_squared();
                let radius_squared = radius * radius;
                if distance_squared >= radius_squared {
                    return None;
                }
                let mut falloff =
                    (1.0 - distance_squared / radius_squared).powf(light.attenuation.max(0.001));
                if light.light_type == LightType::Spot {
                    let (cos_inner, cos_outer) = light.cone_cosines();
                    let along =
                        (-to_light).dot(light.dir_vec()) / distance_squared.max(1e-6).sqrt();
                    falloff *= smoothstep(cos_outer, cos_inner, along);
                    if falloff <= 0.0 {
                        return None;
                    }
                }
                let visibility = self.visibility(point, light);
                (visibility > 0.0).then(|| LightReach {
                    reach: intensity * falloff * visibility,
                    falloff,
                    to_light,
                })
            }
        }
    }

    /// Evaluates total `(surface_light, air_glow)` at `point` in world coordinates, on a flat
    /// surface (no normal map).
    pub fn sample_lit_and_glow(&self, point: Vec2) -> (Vec3, Vec3) {
        self.sample_lit_and_glow_on(point, None)
    }

    /// As [`sample_lit_and_glow`](Self::sample_lit_and_glow) on a surface with `normal` (`None`,
    /// or one that faces the viewer, is flat): each light is as strong as the surface catches it
    /// (see [`surface_facing`]), C# `directLight`: `light += color * reach * facing`,
    /// `glow += color * reach * falloff * glow * glowScale`.
    pub fn sample_lit_and_glow_on(&self, point: Vec2, normal: Option<Vec3>) -> (Vec3, Vec3) {
        let ao_factor = self.ambient_occlusion_at(point);
        let mut direct_ao = 1.0;
        if self.ambient_occlusion.enabled && self.ambient_occlusion.direct_strength > 0.0 {
            direct_ao =
                1.0 - (1.0 - ao_factor) * self.ambient_occlusion.direct_strength.clamp(0.0, 1.0);
        }
        let mut color = self.ambient * ao_factor;
        let mut glow = Vec3::ZERO;

        let mut eval = |light: &Light2D, idx: usize| {
            let Some(found) = self.light_reach(light, idx, point) else {
                return;
            };
            let facing = surface_facing(normal, found.to_light, light.height);
            color += light.color * (found.reach * facing * direct_ao);
            if light.glow > 0.0 && self.glow_scale > 0.0 {
                glow += light.color * (found.reach * found.falloff * light.glow * self.glow_scale);
            }
        };

        for (i, light) in self.lights.iter().enumerate() {
            eval(light, i);
        }
        let base_idx = self.lights.len();
        for (i, spot) in self.spots.iter().enumerate() {
            let l: Light2D = (*spot).into();
            eval(&l, base_idx + i);
        }
        let dir_base = base_idx + self.spots.len();
        for (i, d) in self.directional.iter().enumerate() {
            let l: Light2D = (*d).into();
            eval(&l, dir_base + i);
        }

        for src in &self.emissive {
            if !src.enabled || src.intensity <= 0.0 || src.radius <= 0.0 {
                continue;
            }
            let d = src.distance(point);
            if d >= src.radius {
                continue;
            }
            let x = (1.0 - d / src.radius).clamp(0.0, 1.0);
            let falloff = x * x;
            color += src.color * (src.intensity * falloff);
            if src.glow > 0.0 && self.glow_scale > 0.0 {
                glow += src.color * (src.intensity * falloff * src.glow * self.glow_scale);
            }
        }

        (color, glow)
    }

    pub fn sample(&self, point: Vec2) -> Vec3 {
        let (lit, glow) = self.sample_lit_and_glow(point);
        lit + glow
    }
}

/// 2D tile/cell visibility for lights over a viewport.
#[derive(Debug, Clone)]
pub struct LightTiles {
    pub tile_size_px: u32,
    pub columns: u32,
    pub rows: u32,
    pub viewport: Rect,
    pub max_lights_per_tile: usize,
    /// Per-tile light indices, row-major. `u16::MAX` means "use full light list fallback".
    pub indices: Vec<u16>,
    pub counts: Vec<u16>,
}

impl Default for LightTiles {
    fn default() -> Self {
        Self {
            tile_size_px: 32,
            columns: 0,
            rows: 0,
            viewport: Rect::ZERO,
            max_lights_per_tile: 32,
            indices: Vec::new(),
            counts: Vec::new(),
        }
    }
}

impl LightTiles {
    pub fn new(tile_size_px: u32, max_lights_per_tile: usize) -> Self {
        Self {
            tile_size_px: tile_size_px.max(8),
            max_lights_per_tile: max_lights_per_tile.max(1),
            ..Self::default()
        }
    }

    pub fn resize_for_viewport(&mut self, viewport: Rect, pixel_width: u32, pixel_height: u32) {
        let ts = self.tile_size_px.max(8);
        let cols = ((pixel_width.max(1) + ts - 1) / ts).max(1);
        let rows = ((pixel_height.max(1) + ts - 1) / ts).max(1);
        let tile_count = (cols as usize).saturating_mul(rows as usize);
        let cap = tile_count.saturating_mul(self.max_lights_per_tile);
        self.columns = cols;
        self.rows = rows;
        self.viewport = viewport;
        self.indices.clear();
        self.indices.resize(cap, 0);
        self.counts.clear();
        self.counts.resize(tile_count, 0);
    }

    pub fn rebuild(
        &mut self,
        viewport: Rect,
        pixel_width: u32,
        pixel_height: u32,
        lights: &[Light2D],
    ) {
        self.resize_for_viewport(viewport, pixel_width, pixel_height);
        if self.columns == 0 || self.rows == 0 {
            return;
        }
        let ts = self.tile_size_px.max(8) as f32;
        let ts_x = (viewport.width / pixel_width.max(1) as f32).abs() * ts;
        let ts_y = (viewport.height / pixel_height.max(1) as f32).abs() * ts;
        let ts_x = ts_x.max(0.0001);
        let ts_y = ts_y.max(0.0001);
        let mut overflow = vec![false; self.counts.len()];
        for (li, light) in lights.iter().enumerate() {
            if !light.enabled || light.intensity <= 0.0 {
                continue;
            }
            let (x0, x1, y0, y1) = if light.light_type == LightType::Directional {
                (0, self.columns - 1, 0, self.rows - 1)
            } else {
                if light.range <= 0.0 {
                    continue;
                }
                let max_r = light.range * (1.0 + light.flicker.clamp(0.0, 1.0) * 0.1);
                let min_x = ((light.position.x - max_r - viewport.x) / ts_x).floor() as i32;
                let max_x = ((light.position.x + max_r - viewport.x) / ts_x).floor() as i32;
                let min_y = ((light.position.y - max_r - viewport.y) / ts_y).floor() as i32;
                let max_y = ((light.position.y + max_r - viewport.y) / ts_y).floor() as i32;
                (
                    min_x.clamp(0, self.columns as i32 - 1) as u32,
                    max_x.clamp(0, self.columns as i32 - 1) as u32,
                    min_y.clamp(0, self.rows as i32 - 1) as u32,
                    max_y.clamp(0, self.rows as i32 - 1) as u32,
                )
            };
            if x0 > x1 || y0 > y1 {
                continue;
            }
            for ty in y0..=y1 {
                for tx in x0..=x1 {
                    if light.light_type != LightType::Directional {
                        let tile_rect = Rect::new(
                            viewport.x + tx as f32 * ts_x,
                            viewport.y + ty as f32 * ts_y,
                            ts_x,
                            ts_y,
                        );
                        if !light.affects_rect(tile_rect) {
                            continue;
                        }
                    }
                    let tile = (ty * self.columns + tx) as usize;
                    if overflow[tile] {
                        continue;
                    }
                    let count = self.counts[tile] as usize;
                    if count >= self.max_lights_per_tile || li > u16::MAX as usize - 2 {
                        self.counts[tile] = u16::MAX;
                        overflow[tile] = true;
                        continue;
                    }
                    let base = tile * self.max_lights_per_tile;
                    self.indices[base + count] = li as u16;
                    self.counts[tile] = count as u16 + 1;
                }
            }
        }
    }

    pub fn tile_index(&self, tx: u32, ty: u32) -> Option<usize> {
        if tx >= self.columns || ty >= self.rows {
            return None;
        }
        Some((ty * self.columns + tx) as usize)
    }

    pub fn tile_light_indices<'a>(&'a self, tile: usize, all: &'a [Light2D]) -> TileLightSlice<'a> {
        if tile >= self.counts.len() {
            return TileLightSlice::All(all);
        }
        let count = self.counts[tile];
        if count == u16::MAX {
            return TileLightSlice::All(all);
        }
        let base = tile * self.max_lights_per_tile;
        let end = base + count as usize;
        TileLightSlice::Indices(&self.indices[base..end.min(self.indices.len())], all)
    }
}

pub enum TileLightSlice<'a> {
    All(&'a [Light2D]),
    Indices(&'a [u16], &'a [Light2D]),
}

/// CPU-built occlusion + signed-distance field over viewport for shadows, penumbrae, and 2D AO.
#[derive(Debug, Clone)]
pub struct OcclusionField2D {
    pub viewport: Rect,
    pub width: u32,
    pub height: u32,
    pub cell_size: f32,
    pub sdf_range: f32,
    /// Transmittance (`255` = open, `0` = blocked, intermediate = partial opacity).
    pub data: Vec<u8>,
    /// Signed distance in world units (`< 0` inside occluders, `> 0` outside).
    pub sdf: Vec<f32>,
    /// Occluder height per cell (`0.0` = inherits global wall height).
    pub heights: Vec<f32>,
    /// `0` = solid/open, `255` = sprite/translucent occluder.
    pub sprite_flags: Vec<u8>,
    /// Signed distance to the solid occluders (and the mask) alone, world units. Empty unless
    /// [`OcclusionField2D::rebuild_with_split`] built it. The C# ambient occlusion tells walls
    /// from sprites, `sdf` is the nearer of the two.
    pub wall_sdf: Vec<f32>,
    /// Signed distance to the translucent (sprite) occluders alone. Empty like `wall_sdf`.
    pub sprite_sdf: Vec<f32>,
    work: DistanceWork,
}

/// Rectangles times cells of a field up to which every distance is measured to every rectangle.
const MOST_RECT_DISTANCES: usize = 1 << 18;

/// What [`distance_field`] works in, kept so that no frame allocates for it.
#[derive(Clone, Debug, Default)]
struct DistanceWork {
    /// To the nearest blocked cell of the same row, squared, in cells.
    rows: Vec<f32>,
    /// The rows whose parabola is the lowest somewhere in the column, and from where on.
    lowest: Vec<(usize, f32)>,
}

/// The distance from the middle of each cell to the nearest blocked cell, less half a cell for the
/// edge of that one, up to `range`. Blocked cells are half a cell deep. Exact between middles and
/// linear in the cells, after Felzenszwalb and Huttenlocher, "Distance Transforms of Sampled
/// Functions": the soft edge of a shadow is worked out from how the distance changes along a ray,
/// and draws the errors of a chamfer transform as contour lines.
fn distance_field(
    w: usize,
    h: usize,
    cell: f32,
    range: f32,
    solid: impl Fn(usize) -> bool,
    work: &mut DistanceWork,
    out: &mut [f32],
) {
    let far = (w + h) as f32 * 2.0;
    let DistanceWork { rows, lowest } = work;
    rows.clear();
    rows.resize(w * h, far * far);
    for y in 0..h {
        let row = &mut rows[y * w..(y + 1) * w];
        let mut since = far;
        for (x, d) in row.iter_mut().enumerate() {
            since = if solid(y * w + x) { 0.0 } else { since + 1.0 };
            *d = since;
        }
        since = far;
        for d in row.iter_mut().rev() {
            since = if *d == 0.0 { 0.0 } else { since + 1.0 };
            let near = d.min(since).min(far);
            *d = near * near;
        }
    }
    for x in 0..w {
        lowest.clear();
        let at = |y: usize| rows[y * w + x] + (y * y) as f32;
        for y in 0..h {
            let mut from = f32::NEG_INFINITY;
            while let Some(&(under, start)) = lowest.last() {
                from = (at(y) - at(under)) / (2 * (y - under)) as f32;
                if from > start {
                    break;
                }
                lowest.pop();
                from = f32::NEG_INFINITY;
            }
            lowest.push((y, from));
        }
        let mut current = 0;
        for y in 0..h {
            while lowest.get(current + 1).is_some_and(|next| next.1 <= y as f32) {
                current += 1;
            }
            let near = lowest[current].0;
            let squared = rows[near * w + x] + (y.abs_diff(near) * y.abs_diff(near)) as f32;
            out[y * w + x] = if squared == 0.0 {
                -cell * 0.5
            } else {
                ((squared.sqrt() - 0.5) * cell).min(range)
            };
        }
    }
}

impl Default for OcclusionField2D {
    fn default() -> Self {
        Self {
            viewport: Rect::ZERO,
            width: 1,
            height: 1,
            cell_size: 8.0,
            sdf_range: 128.0,
            data: vec![255],
            sdf: vec![128.0],
            heights: vec![0.0],
            sprite_flags: vec![0],
            wall_sdf: Vec::new(),
            sprite_sdf: Vec::new(),
            work: DistanceWork::default(),
        }
    }
}

impl OcclusionField2D {
    pub fn new(cell_size: f32) -> Self {
        Self {
            cell_size: cell_size.max(1.0),
            sdf_range: 128.0,
            ..Self::default()
        }
    }

    pub fn rebuild(&mut self, viewport: Rect, occluders: &[Occluder2D], max_dim: u32) {
        self.rebuild_with_mask(viewport, occluders, None, max_dim);
    }

    /// [`OcclusionField2D::rebuild_with_mask`] and then the distances to the solid occluders and
    /// to the sprites on their own (`wall_sdf`, `sprite_sdf`), which the C# ambient occlusion
    /// needs. The field that shadows march (`sdf`) is exactly what `rebuild_with_mask` makes.
    pub fn rebuild_with_split(
        &mut self,
        viewport: Rect,
        occluders: &[Occluder2D],
        mask: Option<&OcclusionMask2D>,
        max_dim: u32,
    ) {
        self.rebuild_with_mask(viewport, occluders, mask, max_dim);
        let (w, h) = (self.width as usize, self.height as usize);
        let len = w.saturating_mul(h);
        let range = self.sdf_range;
        let cs = self.cell_size.max(1.0);
        self.wall_sdf.clear();
        self.wall_sdf.resize(len, range);
        self.sprite_sdf.clear();
        self.sprite_sdf.resize(len, range);
        if viewport.width.abs() <= f32::EPSILON || viewport.height.abs() <= f32::EPSILON {
            return;
        }
        let is_sprite = |o: &Occluder2D| o.opacity < 0.999;
        if !occluders.is_empty() && occluders.len() <= 128 && mask.is_none() {
            for y in 0..h {
                let wy = viewport.y + ((y as f32 + 0.5) / h as f32) * viewport.height;
                for x in 0..w {
                    let wx = viewport.x + ((x as f32 + 0.5) / w as f32) * viewport.width;
                    let p = Vec2::new(wx, wy);
                    let (mut walls, mut sprites) = (range, range);
                    for occ in occluders {
                        let d = occ.signed_distance(p);
                        if is_sprite(occ) {
                            sprites = sprites.min(d);
                        } else {
                            walls = walls.min(d);
                        }
                    }
                    let idx = y * w + x;
                    let blocked = self.data[idx] < 128;
                    if blocked && self.sprite_flags[idx] == 0 && walls > 0.0 {
                        walls = -cs * 0.5;
                    }
                    if blocked && self.sprite_flags[idx] != 0 && sprites > 0.0 {
                        sprites = -cs * 0.5;
                    }
                    self.wall_sdf[idx] = walls.clamp(-range, range);
                    self.sprite_sdf[idx] = sprites.clamp(-range, range);
                }
            }
        } else if mask.is_some() || !occluders.is_empty() {
            let data = &self.data;
            let flags = &self.sprite_flags;
            chamfer_field(
                w,
                h,
                cs,
                range,
                |i| data[i] < 128 && flags[i] == 0,
                &mut self.wall_sdf,
            );
            chamfer_field(
                w,
                h,
                cs,
                range,
                |i| data[i] < 128 && flags[i] != 0,
                &mut self.sprite_sdf,
            );
        }
    }

    pub fn rebuild_with_mask(
        &mut self,
        viewport: Rect,
        occluders: &[Occluder2D],
        mask: Option<&OcclusionMask2D>,
        max_dim: u32,
    ) {
        self.viewport = viewport;
        let cs = self.cell_size.max(1.0);
        self.sdf_range = (cs * 16.0).max(128.0);
        let w = ((viewport.width.abs() / cs).ceil() as u32).clamp(1, max_dim.max(1));
        let h = ((viewport.height.abs() / cs).ceil() as u32).clamp(1, max_dim.max(1));
        self.width = w;
        self.height = h;
        let len = (w as usize).saturating_mul(h as usize);
        self.data.clear();
        self.data.resize(len, 255);
        self.sdf.clear();
        self.sdf.resize(len, self.sdf_range);
        self.heights.clear();
        self.heights.resize(len, 0.0);
        self.sprite_flags.clear();
        self.sprite_flags.resize(len, 0);

        if viewport.width.abs() <= f32::EPSILON || viewport.height.abs() <= f32::EPSILON {
            return;
        }

        // Rasterize rect occluders into transmittance, height, and sprite channels.
        for occ in occluders {
            let min = occ.rect.min();
            let max = occ.rect.max();
            // The cells the rectangle covers are `floor(low)` up to `ceil(high) - 1`: a cell is
            // `[i, i + 1)`, so a rectangle that ends exactly on a cell's edge (a sprite from 8 to
            // 24 with a cell of 1) does not reach into the next one. It used to take `ceil(high)`
            // as covered too, one cell too many on the high side of every occluder, which the
            // ambient occlusion then saw as a strip of sprite the art never had. (A viewport with
            // a negative size is the same rectangle the other way round, hence low and high.)
            let cell_x = |v: f32| ((v - viewport.x) / viewport.width) * w as f32;
            let cell_y = |v: f32| ((v - viewport.y) / viewport.height) * h as f32;
            let (x_a, x_b) = (cell_x(min.x), cell_x(max.x));
            let (y_a, y_b) = (cell_y(min.y), cell_y(max.y));
            let x_lo = x_a.min(x_b).floor() as i32;
            let x_hi = (x_a.max(x_b).ceil() as i32 - 1).max(x_lo);
            let y_lo = y_a.min(y_b).floor() as i32;
            let y_hi = (y_a.max(y_b).ceil() as i32 - 1).max(y_lo);
            if x_hi < 0 || x_lo >= w as i32 || y_hi < 0 || y_lo >= h as i32 {
                continue;
            }
            let x0 = x_lo.clamp(0, w as i32 - 1) as u32;
            let x1 = x_hi.clamp(0, w as i32 - 1) as u32;
            let y0 = y_lo.clamp(0, h as i32 - 1) as u32;
            let y1 = y_hi.clamp(0, h as i32 - 1) as u32;
            let trans = ((1.0 - occ.opacity.clamp(0.0, 1.0)) * 255.0).round() as u8;
            let is_sprite = if occ.opacity < 0.999 { 255 } else { 0 };
            for y in y0..=y1 {
                for x in x0..=x1 {
                    let idx = (y * w + x) as usize;
                    if trans < self.data[idx] {
                        self.data[idx] = trans;
                        self.heights[idx] = occ.height;
                        self.sprite_flags[idx] = is_sprite;
                    }
                }
            }
        }

        // Apply optional tile/silhouette mask into openness.
        if let Some(m) = mask
            && m.width > 0
            && m.height > 0
            && m.viewport.width.abs() > f32::EPSILON
            && m.viewport.height.abs() > f32::EPSILON
        {
            for y in 0..h {
                let wy = viewport.y + ((y as f32 + 0.5) / h as f32) * viewport.height;
                let my = ((wy - m.viewport.y) / m.viewport.height * m.height as f32).floor() as i32;
                if my < 0 || my >= m.height as i32 {
                    continue;
                }
                for x in 0..w {
                    let wx = viewport.x + ((x as f32 + 0.5) / w as f32) * viewport.width;
                    let mx =
                        ((wx - m.viewport.x) / m.viewport.width * m.width as f32).floor() as i32;
                    if mx < 0 || mx >= m.width as i32 {
                        continue;
                    }
                    let midx = (my as u32 * m.width + mx as u32) as usize;
                    if let Some(&open) = m.openness.get(midx) {
                        let idx = (y * w + x) as usize;
                        self.data[idx] = self.data[idx].min(open);
                    }
                }
            }
        }

        // Exact signed distance evaluation over rect occluders while that is little work.
        if !occluders.is_empty()
            && occluders.len() <= 128
            && occluders.len().saturating_mul(len) <= MOST_RECT_DISTANCES
            && mask.is_none()
        {
            for y in 0..h {
                let wy = viewport.y + ((y as f32 + 0.5) / h as f32) * viewport.height;
                for x in 0..w {
                    let wx = viewport.x + ((x as f32 + 0.5) / w as f32) * viewport.width;
                    let p = Vec2::new(wx, wy);
                    let mut best = self.sdf_range;
                    for occ in occluders {
                        best = best.min(occ.signed_distance(p));
                    }
                    let idx = (y * w + x) as usize;
                    if self.data[idx] < 128 && best > 0.0 {
                        best = -cs * 0.5;
                    }
                    self.sdf[idx] = best.clamp(-self.sdf_range, self.sdf_range);
                }
            }
        } else if mask.is_some() || !occluders.is_empty() {
            // Many rectangles, or the cells of a tilemap: from the cells themselves.
            let data = &self.data;
            distance_field(
                w as usize,
                h as usize,
                cs,
                self.sdf_range,
                |i| data[i] < 128,
                &mut self.work,
                &mut self.sdf,
            );
        }
    }

    pub fn sample_open(&self, point: Vec2) -> f32 {
        if self.width == 0 || self.height == 0 || self.data.is_empty() {
            return 1.0;
        }
        if self.viewport.width.abs() <= f32::EPSILON || self.viewport.height.abs() <= f32::EPSILON {
            return 1.0;
        }
        let u = ((point.x - self.viewport.x) / self.viewport.width).clamp(0.0, 1.0);
        let v = ((point.y - self.viewport.y) / self.viewport.height).clamp(0.0, 1.0);
        let x = (u * (self.width.saturating_sub(1)) as f32).round() as u32;
        let y = (v * (self.height.saturating_sub(1)) as f32).round() as u32;
        self.data[(y * self.width + x) as usize] as f32 / 255.0
    }

    pub fn sample_sdf(&self, point: Vec2) -> f32 {
        if self.width == 0 || self.height == 0 || self.sdf.is_empty() {
            return self.sdf_range;
        }
        if self.viewport.width.abs() <= f32::EPSILON || self.viewport.height.abs() <= f32::EPSILON {
            return self.sdf_range;
        }
        let u = ((point.x - self.viewport.x) / self.viewport.width).clamp(0.0, 1.0);
        let v = ((point.y - self.viewport.y) / self.viewport.height).clamp(0.0, 1.0);
        let x = (u * (self.width.saturating_sub(1)) as f32).round() as u32;
        let y = (v * (self.height.saturating_sub(1)) as f32).round() as u32;
        self.sdf[(y * self.width + x) as usize]
    }
}

struct CachedOcclusion {
    size: [u32; 2],
    texture: horizon_gpu::Texture,
    view: horizon_gpu::TextureView,
}

/// Two pass 3x3 chamfer distance transform of the cells `solid` says are blocked: `0` for a
/// cell next to nothing, `-cell / 2` for a blocked cell, up to `range` in the open. The same
/// transform `rebuild_with_mask` makes of everything, kept apart so the walls and the sprites
/// can each have a field.
fn chamfer_field(
    w: usize,
    h: usize,
    cell: f32,
    range: f32,
    solid: impl Fn(usize) -> bool,
    out: &mut [f32],
) {
    let ortho = cell;
    let diag = cell * std::f32::consts::SQRT_2;
    for (i, d) in out.iter_mut().enumerate().take(w * h) {
        *d = if solid(i) { 0.0 } else { range };
    }
    for y in 0..h {
        for x in 0..w {
            let idx = y * w + x;
            let mut d = out[idx];
            if x > 0 {
                d = d.min(out[idx - 1] + ortho);
            }
            if y > 0 {
                d = d.min(out[idx - w] + ortho);
                if x > 0 {
                    d = d.min(out[idx - w - 1] + diag);
                }
                if x + 1 < w {
                    d = d.min(out[idx - w + 1] + diag);
                }
            }
            out[idx] = d;
        }
    }
    for y in (0..h).rev() {
        for x in (0..w).rev() {
            let idx = y * w + x;
            let mut d = out[idx];
            if x + 1 < w {
                d = d.min(out[idx + 1] + ortho);
            }
            if y + 1 < h {
                d = d.min(out[idx + w] + ortho);
                if x > 0 {
                    d = d.min(out[idx + w - 1] + diag);
                }
                if x + 1 < w {
                    d = d.min(out[idx + w + 1] + diag);
                }
            }
            out[idx] = if solid(idx) {
                -cell * 0.5
            } else {
                d.min(range)
            };
        }
    }
}

/// The cells of the light cell grid, two `Rgba16Float` textures the cell pass renders into.
struct CellTextures {
    capacity: [u32; 2],
    _light: horizon_gpu::Texture,
    light_view: horizon_gpu::TextureView,
    _extra: horizon_gpu::Texture,
    extra_view: horizon_gpu::TextureView,
}

/// The walls and sprites distance field of the C# ambient occlusion, two half floats a texel.
struct CachedSdf {
    size: [u32; 2],
    texture: horizon_gpu::Texture,
    view: horizon_gpu::TextureView,
}

/// What the light cells keep between frames.
struct CellState {
    textures: Option<CellTextures>,
    quiet_frames: u32,
    /// Frames in a row that built no cells, after enough of them the textures go.
    idle_frames: u32,
    sdf: Option<CachedSdf>,
    sdf_bytes: Vec<u8>,
    status: LightCellsStatus,
    options: LightCellsOptions,
}

impl Default for CellState {
    fn default() -> Self {
        Self {
            textures: None,
            quiet_frames: 0,
            idle_frames: 0,
            sdf: None,
            sdf_bytes: Vec::new(),
            status: LightCellsStatus::NotRequested,
            options: LightCellsOptions::default(),
        }
    }
}

fn surface_entry(binding: u32) -> horizon_gpu::BindGroupLayoutEntry {
    horizon_gpu::BindGroupLayoutEntry {
        binding,
        visibility: horizon_gpu::ShaderStages::FRAGMENT,
        ty: horizon_gpu::BindingType::Texture {
            sample_type: horizon_gpu::TextureSampleType::Float { filterable: true },
            view_dimension: horizon_gpu::TextureViewDimension::D2,
            multisampled: false,
        },
        count: None,
    }
}

fn shader_source() -> String {
    format!("{}{SHADER}", horizon_graphics::TONE_MAP_WGSL)
}

fn make_target_texture(
    device: &horizon_gpu::Device,
    label: &str,
    size: [u32; 2],
    format: horizon_gpu::TextureFormat,
    usage: horizon_gpu::TextureUsages,
) -> (horizon_gpu::Texture, horizon_gpu::TextureView) {
    let texture = device.create_texture(&horizon_gpu::TextureDescriptor {
        label: Some(label),
        size: horizon_gpu::Extent3d {
            width: size[0].max(1),
            height: size[1].max(1),
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: horizon_gpu::TextureDimension::D2,
        format,
        usage,
        view_formats: &[],
        texture_binding_view_dimension: None,
    });
    let view = texture.create_view(&horizon_gpu::TextureViewDescriptor::default());
    (texture, view)
}

#[derive(Default)]
struct ScratchBuffers {
    tiles: LightTiles,
    occlusion: OcclusionField2D,
    occ_rgba: Vec<u8>,
    occ_gpu: Option<CachedOcclusion>,
    headers: Vec<GpuTileHeader>,
    indices: Vec<u32>,
    flattened: Vec<Light2D>,
}

/// The pictures of a frame besides its colours, all of them as big as it is and linear. What is
/// missing is plain: flat, chalk, dark.
#[derive(Clone, Copy, Default)]
pub struct SurfaceMaps<'a> {
    /// The normals, the baked openness and the self-light, `Canvas::surface_pass`.
    pub surface: Option<&'a horizon_gpu::TextureView>,
    /// The openness of the geometry, `Canvas::geometry_canvas`.
    pub geometry: Option<&'a horizon_gpu::TextureView>,
    /// See [`MATERIAL_CLEAR`], `Canvas::material_pass`.
    pub material: Option<&'a horizon_gpu::TextureView>,
    /// Roughness, metalness and openness, `Canvas::pbr_pass`.
    pub pbr: Option<&'a horizon_gpu::TextureView>,
    /// The light surfaces give off, `Canvas::emissive_pass`.
    pub emissive: Option<&'a horizon_gpu::TextureView>,
}

/// GPU renderer for 2D lighting. Samples a scene texture and writes a lit output texture.
pub struct RendererLight2D {
    pipeline: horizon_gpu::RenderPipeline,
    bind_group_layout: horizon_gpu::BindGroupLayout,
    sampler: horizon_gpu::Sampler,
    occlusion_sampler: horizon_gpu::Sampler,
    uniform_buffer: horizon_gpu::Buffer,
    lights_buffer: horizon_gpu::Buffer,
    tile_header_buffer: horizon_gpu::Buffer,
    tile_index_buffer: horizon_gpu::Buffer,
    emissive_buffer: horizon_gpu::Buffer,
    max_lights: usize,
    max_tiles: usize,
    max_indices_per_tile: usize,
    tile_size_px: u32,
    scratch: Mutex<ScratchBuffers>,
    /// The pass that works the light cells out, see `cells.rs`.
    cells_pipeline: horizon_gpu::RenderPipeline,
    cells: Mutex<CellState>,
    /// One cell and one distance texel of nothing, bound where there are no cells or no field.
    dummy_cells: (horizon_gpu::Texture, horizon_gpu::TextureView),
    dummy_sdf: (horizon_gpu::Texture, horizon_gpu::TextureView),
    /// How the highlights of shiny pixels of the material texture look.
    specular: Mutex<SpecularOptions>,
    max_peak: Mutex<f32>,
    /// The path traced light, see `gi.rs`.
    gi: Mutex<gi::GiState>,
}

#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct GpuUniforms {
    ambient: [f32; 4],   // rgb, glow_scale
    viewport: [f32; 4],  // min_x, min_y, width, height in world units
    params0: [f32; 4],   // light_count, tile_cols, tile_rows, tile_size_px
    params1: [f32; 4],   // screen_w, screen_h, max_indices_per_tile, use_tiles
    shadow_ao: [f32; 4], // wall_height, shadow_softness, sdf_range, y_up
    surface: [f32; 4],
    material_flags: [u32; 4],
    ao_params: [f32; 4], // ao_enabled, ao_radius, ao_strength, ao_direct_strength
    cells0: [f32; 4],    // grid origin x, y (world), cells across, up
    cells1: [f32; 4],    // pixel size, cells built (0/1), reference ambient occlusion (0/1), 0
    ao_ref: [f32; 4],    // occlusion texel x, y (world), has sprite occluders, has solid occluders
    specular: [f32; 4],  // shininess, specular intensity, max peak, 0
    traced: [f32; 4],    // path traced (0/1), strength, ambient scale, fog
    post: [f32; 4],      // exposure, tone map, has pbr maps, has emissive maps
}

#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct GpuLight {
    position_radius: [f32; 4], // x, y, radius (or reach), kind (0=point, 1=spot, 2=directional)
    color_intensity: [f32; 4], // r, g, b, effective_intensity
    extra: [f32; 4],           // attenuation, cast_shadows, enabled, cos_outer
    cone_dir: [f32; 4],        // dir_x, dir_y, cos_inner, height
    fx: [f32; 4],              // glow, size, sprite_shadow, bounce
}

#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct GpuEmissive {
    bounds: [f32; 4], // x_or_minx, y_or_miny, size_x, size_y (size_x <= 0 => point)
    color_intensity: [f32; 4], // r, g, b, intensity
    params: [f32; 4], // radius, glow, enabled, 0
}

#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct GpuEmissiveBlock {
    header: [u32; 4], // count, 0, 0, 0
    items: [GpuEmissive; RendererLight2D::MAX_EMISSIVE],
}

#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct GpuTileHeader {
    offset_count: [u32; 4], // offset, count, overflow(0/1), pad
}

/// What the cells of the lighting are made of: colour and the occlusion of two kinds in the alpha.
const CELL_FORMAT: horizon_gpu::TextureFormat = horizon_gpu::TextureFormat::Rgba16Float;
/// The distance to the walls and to the sprites, in world units.
const SDF_FORMAT: horizon_gpu::TextureFormat = horizon_gpu::TextureFormat::Rg16Float;

/// Compiles pipelines at the same time, each of which can take a good part of a second.
#[cfg(not(target_arch = "wasm32"))]
fn at_once<const N: usize>(
    jobs: [&(dyn Fn() -> horizon_gpu::RenderPipeline + Sync); N],
) -> [horizon_gpu::RenderPipeline; N] {
    std::thread::scope(|scope| {
        jobs.map(|job| scope.spawn(job))
            .map(|job| job.join().unwrap_or_else(|panic| std::panic::resume_unwind(panic)))
    })
}

/// One after the other, a page has the one thread.
#[cfg(target_arch = "wasm32")]
fn at_once<const N: usize>(jobs: [&dyn Fn() -> horizon_gpu::RenderPipeline; N]) -> [horizon_gpu::RenderPipeline; N] {
    jobs.map(|job| job())
}

impl RendererLight2D {
    pub const MAX_LIGHTS: usize = 64;
    pub const MAX_TILES: usize = 4096; // e.g. 64x64
    pub const MAX_INDICES_PER_TILE: usize = 32;
    pub const MAX_EMISSIVE: usize = 32;
    pub const DEFAULT_TILE_SIZE_PX: u32 = 32;
    pub const MAX_OCCLUSION_DIM: u32 = 512;

    pub fn new(device: &horizon_gpu::Device, output_format: horizon_gpu::TextureFormat) -> Self {
        let shader = device.create_shader_module(horizon_gpu::ShaderModuleDescriptor {
            label: Some("horizon-lighting-2d"),
            source: horizon_gpu::ShaderSource::Wgsl(shader_source().into()),
        });

        let bind_group_layout = device.create_bind_group_layout(&horizon_gpu::BindGroupLayoutDescriptor {
            label: Some("horizon-lighting-2d-bgl"),
            entries: &[
                horizon_gpu::BindGroupLayoutEntry {
                    binding: 10,
                    visibility: horizon_gpu::ShaderStages::FRAGMENT,
                    ty: horizon_gpu::BindingType::Texture {
                        sample_type: horizon_gpu::TextureSampleType::Float { filterable: true },
                        view_dimension: horizon_gpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                horizon_gpu::BindGroupLayoutEntry {
                    binding: 9,
                    visibility: horizon_gpu::ShaderStages::FRAGMENT,
                    ty: horizon_gpu::BindingType::Texture {
                        sample_type: horizon_gpu::TextureSampleType::Float { filterable: true },
                        view_dimension: horizon_gpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                horizon_gpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: horizon_gpu::ShaderStages::FRAGMENT,
                    ty: horizon_gpu::BindingType::Texture {
                        sample_type: horizon_gpu::TextureSampleType::Float { filterable: true },
                        view_dimension: horizon_gpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                horizon_gpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: horizon_gpu::ShaderStages::FRAGMENT,
                    ty: horizon_gpu::BindingType::Sampler(horizon_gpu::SamplerBindingType::Filtering),
                    count: None,
                },
                horizon_gpu::BindGroupLayoutEntry {
                    binding: 2,
                    visibility: horizon_gpu::ShaderStages::FRAGMENT,
                    ty: horizon_gpu::BindingType::Buffer {
                        ty: horizon_gpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
                horizon_gpu::BindGroupLayoutEntry {
                    binding: 3,
                    visibility: horizon_gpu::ShaderStages::FRAGMENT,
                    ty: horizon_gpu::BindingType::Buffer {
                        ty: horizon_gpu::BufferBindingType::Storage { read_only: true },
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
                horizon_gpu::BindGroupLayoutEntry {
                    binding: 4,
                    visibility: horizon_gpu::ShaderStages::FRAGMENT,
                    ty: horizon_gpu::BindingType::Buffer {
                        ty: horizon_gpu::BufferBindingType::Storage { read_only: true },
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
                horizon_gpu::BindGroupLayoutEntry {
                    binding: 5,
                    visibility: horizon_gpu::ShaderStages::FRAGMENT,
                    ty: horizon_gpu::BindingType::Buffer {
                        ty: horizon_gpu::BufferBindingType::Storage { read_only: true },
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
                horizon_gpu::BindGroupLayoutEntry {
                    binding: 6,
                    visibility: horizon_gpu::ShaderStages::FRAGMENT,
                    ty: horizon_gpu::BindingType::Texture {
                        sample_type: horizon_gpu::TextureSampleType::Float { filterable: true },
                        view_dimension: horizon_gpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                horizon_gpu::BindGroupLayoutEntry {
                    binding: 7,
                    visibility: horizon_gpu::ShaderStages::FRAGMENT,
                    ty: horizon_gpu::BindingType::Sampler(horizon_gpu::SamplerBindingType::Filtering),
                    count: None,
                },
                horizon_gpu::BindGroupLayoutEntry {
                    binding: 8,
                    visibility: horizon_gpu::ShaderStages::FRAGMENT,
                    ty: horizon_gpu::BindingType::Buffer {
                        ty: horizon_gpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
                horizon_gpu::BindGroupLayoutEntry {
                    binding: 11,
                    visibility: horizon_gpu::ShaderStages::FRAGMENT,
                    ty: horizon_gpu::BindingType::Texture {
                        sample_type: horizon_gpu::TextureSampleType::Float { filterable: true },
                        view_dimension: horizon_gpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                horizon_gpu::BindGroupLayoutEntry {
                    binding: 12,
                    visibility: horizon_gpu::ShaderStages::FRAGMENT,
                    ty: horizon_gpu::BindingType::Texture {
                        sample_type: horizon_gpu::TextureSampleType::Float { filterable: false },
                        view_dimension: horizon_gpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                horizon_gpu::BindGroupLayoutEntry {
                    binding: 13,
                    visibility: horizon_gpu::ShaderStages::FRAGMENT,
                    ty: horizon_gpu::BindingType::Texture {
                        sample_type: horizon_gpu::TextureSampleType::Float { filterable: false },
                        view_dimension: horizon_gpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                // The path traced light, the PBR maps and what surfaces give off.
                surface_entry(15),
                surface_entry(16),
                surface_entry(17),
                // The material of the G-buffer, see `material.rs`.
                horizon_gpu::BindGroupLayoutEntry {
                    binding: 14,
                    visibility: horizon_gpu::ShaderStages::FRAGMENT,
                    ty: horizon_gpu::BindingType::Texture {
                        sample_type: horizon_gpu::TextureSampleType::Float { filterable: true },
                        view_dimension: horizon_gpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
            ],
        });

        let pipeline_layout = device.create_pipeline_layout(&horizon_gpu::PipelineLayoutDescriptor {
            label: Some("horizon-lighting-2d-pl"),
            bind_group_layouts: &[Some(&bind_group_layout)],
            immediate_size: 0,
        });

        let cells_pipeline = || device.create_render_pipeline(&horizon_gpu::RenderPipelineDescriptor {
            label: Some("horizon-lighting-2d-cells-pipeline"),
            layout: Some(&pipeline_layout),
            vertex: horizon_gpu::VertexState {
                module: &shader,
                entry_point: Some("vs_main"),
                compilation_options: horizon_gpu::PipelineCompilationOptions::default(),
                buffers: &[],
            },
            fragment: Some(horizon_gpu::FragmentState {
                module: &shader,
                entry_point: Some("fs_cells"),
                compilation_options: horizon_gpu::PipelineCompilationOptions::default(),
                targets: &[
                    Some(horizon_gpu::ColorTargetState {
                        format: CELL_FORMAT,
                        blend: None,
                        write_mask: horizon_gpu::ColorWrites::ALL,
                    }),
                    Some(horizon_gpu::ColorTargetState {
                        format: CELL_FORMAT,
                        blend: None,
                        write_mask: horizon_gpu::ColorWrites::ALL,
                    }),
                ],
            }),
            primitive: horizon_gpu::PrimitiveState::default(),
            depth_stencil: None,
            multisample: horizon_gpu::MultisampleState::default(),
            multiview_mask: None,
            cache: horizon_graphics::pipeline_store::of(device).cache(),
        });
        let dummy_cells = make_target_texture(
            device,
            "horizon-lighting-2d-no-cells",
            [1, 1],
            CELL_FORMAT,
            horizon_gpu::TextureUsages::TEXTURE_BINDING,
        );
        let dummy_sdf = make_target_texture(
            device,
            "horizon-lighting-2d-no-sdf",
            [1, 1],
            SDF_FORMAT,
            horizon_gpu::TextureUsages::TEXTURE_BINDING,
        );

        let pipeline = || device.create_render_pipeline(&horizon_gpu::RenderPipelineDescriptor {
            label: Some("horizon-lighting-2d-pipeline"),
            layout: Some(&pipeline_layout),
            vertex: horizon_gpu::VertexState {
                module: &shader,
                entry_point: Some("vs_main"),
                compilation_options: horizon_gpu::PipelineCompilationOptions::default(),
                buffers: &[],
            },
            fragment: Some(horizon_gpu::FragmentState {
                module: &shader,
                entry_point: Some("fs_main"),
                compilation_options: horizon_gpu::PipelineCompilationOptions::default(),
                targets: &[Some(horizon_gpu::ColorTargetState {
                    format: output_format,
                    blend: None,
                    write_mask: horizon_gpu::ColorWrites::ALL,
                })],
            }),
            primitive: horizon_gpu::PrimitiveState::default(),
            depth_stencil: None,
            multisample: horizon_gpu::MultisampleState::default(),
            multiview_mask: None,
            cache: horizon_graphics::pipeline_store::of(device).cache(),
        });

        let [cells_pipeline, pipeline] = at_once([&cells_pipeline, &pipeline]);

        let sampler = device.create_sampler(&horizon_gpu::SamplerDescriptor {
            label: Some("horizon-lighting-2d-sampler"),
            mag_filter: horizon_gpu::FilterMode::Linear,
            min_filter: horizon_gpu::FilterMode::Linear,
            ..Default::default()
        });
        let occlusion_sampler = device.create_sampler(&horizon_gpu::SamplerDescriptor {
            label: Some("horizon-lighting-2d-occ-sampler"),
            mag_filter: horizon_gpu::FilterMode::Linear,
            min_filter: horizon_gpu::FilterMode::Linear,
            ..Default::default()
        });

        let uniform_buffer = device.create_buffer(&horizon_gpu::BufferDescriptor {
            label: Some("horizon-lighting-2d-uniforms"),
            size: std::mem::size_of::<GpuUniforms>() as u64,
            usage: horizon_gpu::BufferUsages::UNIFORM | horizon_gpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let lights_buffer = device.create_buffer(&horizon_gpu::BufferDescriptor {
            label: Some("horizon-lighting-2d-lights"),
            size: (std::mem::size_of::<GpuLight>() * Self::MAX_LIGHTS) as u64,
            usage: horizon_gpu::BufferUsages::STORAGE | horizon_gpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let tile_header_buffer = device.create_buffer(&horizon_gpu::BufferDescriptor {
            label: Some("horizon-lighting-2d-tiles"),
            size: (std::mem::size_of::<GpuTileHeader>() * Self::MAX_TILES) as u64,
            usage: horizon_gpu::BufferUsages::STORAGE | horizon_gpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let tile_index_buffer = device.create_buffer(&horizon_gpu::BufferDescriptor {
            label: Some("horizon-lighting-2d-tile-indices"),
            size: (std::mem::size_of::<u32>() * Self::MAX_TILES * Self::MAX_INDICES_PER_TILE)
                as u64,
            usage: horizon_gpu::BufferUsages::STORAGE | horizon_gpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let emissive_buffer = device.create_buffer(&horizon_gpu::BufferDescriptor {
            label: Some("horizon-lighting-2d-emissive"),
            size: std::mem::size_of::<GpuEmissiveBlock>() as u64,
            usage: horizon_gpu::BufferUsages::UNIFORM | horizon_gpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });

        Self {
            pipeline,
            bind_group_layout,
            sampler,
            occlusion_sampler,
            uniform_buffer,
            lights_buffer,
            tile_header_buffer,
            tile_index_buffer,
            emissive_buffer,
            max_lights: Self::MAX_LIGHTS,
            max_tiles: Self::MAX_TILES,
            max_indices_per_tile: Self::MAX_INDICES_PER_TILE,
            tile_size_px: Self::DEFAULT_TILE_SIZE_PX,
            scratch: Mutex::new(ScratchBuffers {
                tiles: LightTiles::new(Self::DEFAULT_TILE_SIZE_PX, Self::MAX_INDICES_PER_TILE),
                occlusion: OcclusionField2D::new(8.0),
                ..Default::default()
            }),
            cells_pipeline,
            cells: Mutex::new(CellState::default()),
            dummy_cells,
            dummy_sdf,
            specular: Mutex::new(SpecularOptions::default()),
            max_peak: Mutex::new(tone::DEFAULT_MAX_PEAK),
            gi: Mutex::default(),
        }
    }

    /// Compiles the shaders of the path traced light now, rather than when the first frame of it
    /// is drawn. Direct3D takes seconds for them, so do this on another thread before a game
    /// switches to it.
    pub fn warm_up_path_tracing(&self, device: &horizon_gpu::Device) {
        self.gi
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .warm_up(device, &self.bind_group_layout, &shader_source());
    }

    /// Changes how the light cell grid is built (see [`LightCellsOptions`]). Takes at the next
    /// frame, from any thread.
    pub fn set_light_cells(&self, options: LightCellsOptions) {
        self.cells
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .options = options;
    }

    /// The light cell settings in use.
    pub fn light_cells_options(&self) -> LightCellsOptions {
        self.cells
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .options
    }

    /// Changes how the highlights of shiny pixels look (see [`SpecularOptions`]), the C#
    /// `Shininess` and `SpecularIntensity`. Takes at the next frame, from any thread. Only
    /// frames that are given a material texture have highlights.
    pub fn set_specular(&self, options: SpecularOptions) {
        *self
            .specular
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = options;
    }

    /// The highlight settings in use.
    pub fn specular_options(&self) -> SpecularOptions {
        *self
            .specular
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// Where the bright end of the lit picture starts to be rolled off, C# `MaxPeak` (default 1,
    /// see [`roll_off`]). Takes at the next frame, from any thread.
    pub fn set_max_peak(&self, max_peak: f32) {
        *self
            .max_peak
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = max_peak;
    }

    /// The peak the lit picture is rolled off towards.
    pub fn max_peak(&self) -> f32 {
        *self
            .max_peak
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// What the last frame did about its light cells.
    pub fn light_cells_status(&self) -> LightCellsStatus {
        self.cells
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .status
    }

    /// Frees the textures of the cell grid and of the distance field the ambient occlusion reads,
    /// for a window that is minimized or a scene that is not lit for a while. The next frame that
    /// needs them makes them again.
    pub fn release_light_cells(&self) {
        let mut cells = self
            .cells
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        cells.textures = None;
        cells.sdf = None;
        cells.sdf_bytes = Vec::new();
        cells.quiet_frames = 0;
    }

    pub fn new_for_target(device: &horizon_gpu::Device) -> Self {
        Self::new(device, horizon_graphics::RenderTarget::FORMAT)
    }

    pub fn render_targets(
        &self,
        gpu: &horizon_graphics::GraphicsDevice,
        scene: &horizon_graphics::RenderTarget,
        output: &horizon_graphics::RenderTarget,
        lighting: &Lighting2D,
        viewport: Rect,
    ) {
        let size = scene.size();
        self.render_with_size(
            &gpu.device,
            &gpu.queue,
            scene.view(),
            output.view(),
            lighting,
            viewport,
            size[0],
            size[1],
            true,
        );
    }

    /// Renders a lit image by sampling `scene_view` and writing to `output_view`.
    /// `viewport` is world-space rect mapped to the full texture (`min_x, min_y, width, height`).
    pub fn render(
        &self,
        device: &horizon_gpu::Device,
        queue: &horizon_gpu::Queue,
        scene_view: &horizon_gpu::TextureView,
        output_view: &horizon_gpu::TextureView,
        lighting: &Lighting2D,
        viewport: Rect,
    ) {
        self.render_with_size(
            device,
            queue,
            scene_view,
            output_view,
            lighting,
            viewport,
            1,
            1,
            false,
        );
    }

    pub fn render_with_size(
        &self,
        device: &horizon_gpu::Device,
        queue: &horizon_gpu::Queue,
        scene_view: &horizon_gpu::TextureView,
        output_view: &horizon_gpu::TextureView,
        lighting: &Lighting2D,
        viewport: Rect,
        pixel_width: u32,
        pixel_height: u32,
        use_tiles: bool,
    ) {
        self.render_with_surface(
            device,
            queue,
            scene_view,
            output_view,
            lighting,
            viewport,
            pixel_width,
            pixel_height,
            use_tiles,
            None,
            None,
        )
    }
    pub fn render_with_surface(
        &self,
        device: &horizon_gpu::Device,
        queue: &horizon_gpu::Queue,
        scene_view: &horizon_gpu::TextureView,
        output_view: &horizon_gpu::TextureView,
        lighting: &Lighting2D,
        viewport: Rect,
        pixel_width: u32,
        pixel_height: u32,
        use_tiles: bool,
        surface: Option<&horizon_gpu::TextureView>,
        geometry: Option<&horizon_gpu::TextureView>,
    ) {
        self.render_with_material(
            device,
            queue,
            scene_view,
            output_view,
            lighting,
            viewport,
            pixel_width,
            pixel_height,
            use_tiles,
            surface,
            geometry,
            None,
        )
    }

    /// As [`render_with_surface`](Self::render_with_surface), with the material texture of the
    /// C# G-buffer as well: linear `Rgba8Unorm` cleared to [`MATERIAL_CLEAR`], red how shiny a
    /// pixel is (its highlights come out of the lights, see [`SpecularOptions`]), green above a
    /// half a sprite that blocks light (the receiver the ambient occlusion goes by), blue
    /// reserved, alpha the coverage. Without one the frame is lit as it always was: nothing is
    /// shiny and the receiver is told from the occlusion field.
    pub fn render_with_material(
        &self,
        device: &horizon_gpu::Device,
        queue: &horizon_gpu::Queue,
        scene_view: &horizon_gpu::TextureView,
        output_view: &horizon_gpu::TextureView,
        lighting: &Lighting2D,
        viewport: Rect,
        pixel_width: u32,
        pixel_height: u32,
        use_tiles: bool,
        surface: Option<&horizon_gpu::TextureView>,
        geometry: Option<&horizon_gpu::TextureView>,
        material: Option<&horizon_gpu::TextureView>,
    ) {
        self.render_surfaces(
            device,
            queue,
            scene_view,
            output_view,
            lighting,
            viewport,
            pixel_width,
            pixel_height,
            use_tiles,
            SurfaceMaps {
                surface,
                geometry,
                material,
                ..SurfaceMaps::default()
            },
        );
    }

    /// Lights a frame with everything its surfaces say about themselves, and path traces it
    /// first when [`Lighting2D::mode`] says so.
    pub fn render_surfaces(
        &self,
        device: &horizon_gpu::Device,
        queue: &horizon_gpu::Queue,
        scene_view: &horizon_gpu::TextureView,
        output_view: &horizon_gpu::TextureView,
        lighting: &Lighting2D,
        viewport: Rect,
        pixel_width: u32,
        pixel_height: u32,
        use_tiles: bool,
        maps: SurfaceMaps<'_>,
    ) {
        let SurfaceMaps {
            surface,
            geometry,
            material,
            pbr,
            emissive,
        } = maps;
        let path_traced = lighting.mode == LightingMode::PathTraced
            && viewport.width.abs() > 1e-4
            && viewport.height.abs() > 1e-4;
        let specular = self.specular_options().clamped();
        let mut scratch = self
            .scratch
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let ScratchBuffers {
            tiles,
            occlusion,
            occ_rgba,
            occ_gpu,
            headers,
            indices,
            flattened,
        } = &mut *scratch;

        let pixel_width = pixel_width.max(1);
        let pixel_height = pixel_height.max(1);

        flattened.clear();
        for l in lighting.lights.iter().take(self.max_lights) {
            flattened.push(*l);
        }
        for s in lighting
            .spots
            .iter()
            .take(self.max_lights.saturating_sub(flattened.len()))
        {
            flattened.push((*s).into());
        }
        for d in lighting
            .directional
            .iter()
            .take(self.max_lights.saturating_sub(flattened.len()))
        {
            flattened.push((*d).into());
        }

        tiles.max_lights_per_tile = self.max_indices_per_tile;
        tiles.tile_size_px = self.tile_size_px;
        if use_tiles {
            tiles.rebuild(viewport, pixel_width, pixel_height, flattened);
        } else {
            tiles.resize_for_viewport(viewport, 1, 1);
            tiles.counts.clear();
            tiles.counts.push(u16::MAX);
            tiles.indices.clear();
            tiles.columns = 1;
            tiles.rows = 1;
        }
        // With a lighting pixel size the ambient occlusion is the C# one, which tells walls from
        // sprites and so needs a distance field of each. Without one it is what it always was.
        let ao = lighting.ambient_occlusion.clamped();
        let reference_ao = lighting.lighting_pixel_size > 0.0 && ao.enabled;
        // Art lit a pixel at a time has its walls and sprites told apart to the pixel, as the C#
        // sprite field is. A frame without a lighting pixel size keeps the coarse field it had.
        occlusion.cell_size = if lighting.lighting_pixel_size > 0.0 {
            lighting.lighting_pixel_size.clamp(1.0, 8.0)
        } else if path_traced || lighting.fine_shadows {
            // A wall a ray lands on has to be where it is drawn, eight units are too coarse.
            2.0
        } else {
            8.0
        };
        if reference_ao {
            occlusion.rebuild_with_split(
                viewport,
                &lighting.occluders,
                lighting.occlusion_mask.as_ref(),
                Self::MAX_OCCLUSION_DIM,
            );
        } else {
            occlusion.rebuild_with_mask(
                viewport,
                &lighting.occluders,
                lighting.occlusion_mask.as_ref(),
                Self::MAX_OCCLUSION_DIM,
            );
        }

        let mut lights: [GpuLight; Self::MAX_LIGHTS] = [GpuLight {
            position_radius: [0.0; 4],
            color_intensity: [0.0; 4],
            extra: [0.0; 4],
            cone_dir: [0.0; 4],
            fx: [0.0; 4],
        }; Self::MAX_LIGHTS];

        for (count, l) in flattened.iter().enumerate() {
            let (eff_intensity, eff_radius) = l.effective_params(lighting.time, count);
            let dir = l.dir_vec();
            let (cos_inner, cos_outer) = l.cone_cosines();
            let range = if l.light_type == LightType::Directional {
                l.shadow_distance.max(1.0)
            } else {
                eff_radius
            };
            lights[count] = GpuLight {
                position_radius: [l.position.x, l.position.y, range, l.light_type as u8 as f32],
                color_intensity: [l.color.x, l.color.y, l.color.z, eff_intensity],
                extra: [
                    l.attenuation,
                    if l.cast_shadows { 1.0 } else { 0.0 },
                    if l.enabled { 1.0 } else { 0.0 },
                    cos_outer,
                ],
                cone_dir: [dir.x, dir.y, cos_inner, l.height],
                fx: [
                    l.glow,
                    l.size,
                    l.sprite_shadow,
                    if l.bounce.is_finite() { l.bounce.max(0.0) } else { 1.0 },
                ],
            };
        }
        let count = flattened.len();

        let mut emissive_block = GpuEmissiveBlock {
            header: [0, 0, 0, 0],
            items: [GpuEmissive {
                bounds: [0.0; 4],
                color_intensity: [0.0; 4],
                params: [0.0; 4],
            }; Self::MAX_EMISSIVE],
        };
        let em_count = lighting.emissive.len().min(Self::MAX_EMISSIVE);
        emissive_block.header[0] = em_count as u32;
        for (i, src) in lighting.emissive.iter().take(em_count).enumerate() {
            let bounds = match src.rect {
                Some(r) => [r.x, r.y, r.width.max(0.0), r.height.max(0.0)],
                None => [src.position.x, src.position.y, -1.0, -1.0],
            };
            emissive_block.items[i] = GpuEmissive {
                bounds,
                color_intensity: [src.color.x, src.color.y, src.color.z, src.intensity],
                params: [
                    src.radius.max(1.0),
                    src.glow.max(0.0),
                    if src.enabled { 1.0 } else { 0.0 },
                    0.0,
                ],
            };
        }

        let tile_count = ((tiles.columns as usize).saturating_mul(tiles.rows as usize))
            .min(self.max_tiles)
            .max(1);
        headers.clear();
        headers.resize(
            self.max_tiles,
            GpuTileHeader {
                offset_count: [0, 0, 1, 0],
            },
        );
        let max_idx = self.max_tiles * self.max_indices_per_tile;
        indices.clear();
        indices.resize(max_idx, 0);
        let mut use_tile_lists = use_tiles && tile_count <= self.max_tiles;
        if use_tile_lists {
            for t in 0..tile_count {
                let c = *tiles.counts.get(t).unwrap_or(&u16::MAX);
                let offset = (t * self.max_indices_per_tile) as u32;
                if c == u16::MAX {
                    headers[t] = GpuTileHeader {
                        offset_count: [0, 0, 1, 0],
                    };
                } else {
                    let n = (c as usize).min(self.max_indices_per_tile);
                    headers[t] = GpuTileHeader {
                        offset_count: [offset, n as u32, 0, 0],
                    };
                    let base = t * self.max_indices_per_tile;
                    for i in 0..n {
                        if let Some(v) = tiles.indices.get(base + i) {
                            indices[offset as usize + i] = *v as u32;
                        }
                    }
                }
            }
        } else {
            use_tile_lists = false;
        }

        let occ_w = occlusion.width.max(1);
        let occ_h = occlusion.height.max(1);
        let needed_bytes = (occ_w as usize) * (occ_h as usize) * 8;
        occ_rgba.clear();
        occ_rgba.reserve(needed_bytes);
        let sdf_range = occlusion.sdf_range.max(1.0);
        for i in 0..(occ_w as usize * occ_h as usize) {
            let trans = *occlusion.data.get(i).unwrap_or(&255);
            // The distance and the height are in world units.
            let distance = occlusion.sdf.get(i).copied().unwrap_or(sdf_range);
            let height = occlusion.heights.get(i).copied().unwrap_or(0.0).clamp(0.0, 256.0);
            let sprite = occlusion.sprite_flags.get(i).copied().unwrap_or(0);
            for value in [f32::from(trans) / 255.0, distance, height, f32::from(sprite) / 255.0] {
                occ_rgba.extend_from_slice(&f32_to_f16_bits(value).to_le_bytes());
            }
        }
        let needs_new_occ = occ_gpu.as_ref().is_none_or(|c| c.size != [occ_w, occ_h]);
        if needs_new_occ {
            let texture = device.create_texture(&horizon_gpu::TextureDescriptor {
                label: Some("horizon-lighting-2d-occlusion"),
                size: horizon_gpu::Extent3d {
                    width: occ_w,
                    height: occ_h,
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: horizon_gpu::TextureDimension::D2,
                format: horizon_gpu::TextureFormat::Rgba16Float,
                usage: horizon_gpu::TextureUsages::TEXTURE_BINDING | horizon_gpu::TextureUsages::COPY_DST,
                view_formats: &[],
                texture_binding_view_dimension: None,
            });
            let view = texture.create_view(&horizon_gpu::TextureViewDescriptor::default());
            *occ_gpu = Some(CachedOcclusion {
                size: [occ_w, occ_h],
                texture,
                view,
            });
        }
        let cached_occ = occ_gpu.as_ref().unwrap();
        queue.write_texture(
            horizon_gpu::TexelCopyTextureInfo {
                texture: &cached_occ.texture,
                mip_level: 0,
                origin: horizon_gpu::Origin3d::ZERO,
                aspect: horizon_gpu::TextureAspect::All,
            },
            occ_rgba,
            horizon_gpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(8 * occ_w),
                rows_per_image: Some(occ_h),
            },
            horizon_gpu::Extent3d {
                width: occ_w,
                height: occ_h,
                depth_or_array_layers: 1,
            },
        );
        let occ_view = &cached_occ.view;

        let mut cell_guard = self
            .cells
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let CellState {
            textures: cell_textures,
            quiet_frames,
            idle_frames,
            sdf: sdf_gpu,
            sdf_bytes,
            status: cell_status,
            options: cell_options,
        } = &mut *cell_guard;

        // The distances to the walls and to the sprites, for the C# ambient occlusion.
        if reference_ao {
            let len = occ_w as usize * occ_h as usize;
            sdf_bytes.clear();
            sdf_bytes.reserve(len * 4);
            for i in 0..len {
                let wall = occlusion.wall_sdf.get(i).copied().unwrap_or(sdf_range);
                let sprite = occlusion.sprite_sdf.get(i).copied().unwrap_or(sdf_range);
                sdf_bytes.extend_from_slice(&f32_to_f16_bits(wall).to_le_bytes());
                sdf_bytes.extend_from_slice(&f32_to_f16_bits(sprite).to_le_bytes());
            }
            if sdf_gpu.as_ref().is_none_or(|c| c.size != [occ_w, occ_h]) {
                let (texture, view) = make_target_texture(
                    device,
                    "horizon-lighting-2d-sdf",
                    [occ_w, occ_h],
                    SDF_FORMAT,
                    horizon_gpu::TextureUsages::TEXTURE_BINDING | horizon_gpu::TextureUsages::COPY_DST,
                );
                *sdf_gpu = Some(CachedSdf {
                    size: [occ_w, occ_h],
                    texture,
                    view,
                });
            }
            if let Some(field) = sdf_gpu.as_ref() {
                queue.write_texture(
                    horizon_gpu::TexelCopyTextureInfo {
                        texture: &field.texture,
                        mip_level: 0,
                        origin: horizon_gpu::Origin3d::ZERO,
                        aspect: horizon_gpu::TextureAspect::All,
                    },
                    sdf_bytes,
                    horizon_gpu::TexelCopyBufferLayout {
                        offset: 0,
                        bytes_per_row: Some(4 * occ_w),
                        rows_per_image: Some(occ_h),
                    },
                    horizon_gpu::Extent3d {
                        width: occ_w,
                        height: occ_h,
                        depth_or_array_layers: 1,
                    },
                );
            }
        } else if sdf_gpu.is_some() {
            *sdf_gpu = None;
            *sdf_bytes = Vec::new();
        }
        let sdf_view = match (reference_ao, sdf_gpu.as_ref()) {
            (true, Some(field)) => &field.view,
            _ => &self.dummy_sdf.1,
        };

        // The light cells, C# LightCells.Build: a grid over the view, a cell either side of it.
        let pixel_size = lighting.lighting_pixel_size.max(0.0);
        let mut built: Option<LightCellGrid> = None;
        // The cells know no highlights of their own, a frame that has some is lit by the pixel.
        if pbr.is_some()
            || !should_build_light_cells(pixel_size, !cell_options.enabled, count, ao.enabled)
        {
            *cell_status = if pixel_size > 0.0 && !cell_options.enabled && (count > 0 || ao.enabled)
            {
                LightCellsStatus::Disabled
            } else {
                LightCellsStatus::NotRequested
            };
        } else if let Some(grid) = LightCellGrid::for_view(viewport, pixel_size) {
            let limit = device.limits().max_texture_dimension_2d;
            if grid.fits(cell_options, limit) {
                let capacity = fit_capacity(
                    cell_textures.as_ref().map(|t| t.capacity),
                    grid.count,
                    quiet_frames,
                );
                if cell_textures
                    .as_ref()
                    .is_none_or(|t| t.capacity != capacity)
                {
                    let usage = horizon_gpu::TextureUsages::RENDER_ATTACHMENT
                        | horizon_gpu::TextureUsages::TEXTURE_BINDING;
                    let (light, light_view) = make_target_texture(
                        device,
                        "horizon-lighting-2d-cells-light",
                        capacity,
                        CELL_FORMAT,
                        usage,
                    );
                    let (extra, extra_view) = make_target_texture(
                        device,
                        "horizon-lighting-2d-cells-extra",
                        capacity,
                        CELL_FORMAT,
                        usage,
                    );
                    *cell_textures = Some(CellTextures {
                        capacity,
                        _light: light,
                        light_view,
                        _extra: extra,
                        extra_view,
                    });
                }
                *cell_status = LightCellsStatus::Built {
                    origin: grid.origin,
                    count: grid.count,
                    capacity,
                };
                built = Some(grid);
            } else {
                *cell_status = LightCellsStatus::TooLarge {
                    across: grid.count[0],
                    up: grid.count[1],
                };
            }
        } else {
            *cell_status = LightCellsStatus::InvalidView;
        }
        let cells_ready = built.is_some() && cell_textures.is_some();
        if cells_ready {
            *idle_frames = 0;
        } else {
            // A scene that is not lit by cells for a good while gives their memory back.
            *idle_frames = idle_frames.saturating_add(1);
            if *idle_frames >= cells::SHRINK_AFTER_FRAMES {
                *cell_textures = None;
            }
        }
        let (cells_origin, cells_count) = built.map_or(([0.0; 2], [0u32; 2]), |g| {
            ([g.origin.x, g.origin.y], g.count)
        });
        let has_sprite_occluders = lighting.occluders.iter().any(|o| o.opacity < 0.999);
        let has_solid_occluders = lighting.occlusion_mask.is_some()
            || lighting.occluders.iter().any(|o| o.opacity >= 0.999);
        let uniforms = GpuUniforms {
            ambient: [
                lighting.ambient.x,
                lighting.ambient.y,
                lighting.ambient.z,
                lighting.glow_scale.max(0.0),
            ],
            viewport: [viewport.x, viewport.y, viewport.width, viewport.height],
            params0: [
                count as f32,
                tiles.columns.max(1) as f32,
                tiles.rows.max(1) as f32,
                tiles.tile_size_px.max(1) as f32,
            ],
            params1: [
                pixel_width as f32,
                pixel_height as f32,
                self.max_indices_per_tile as f32,
                if use_tile_lists { 1.0 } else { 0.0 },
            ],
            shadow_ao: [
                lighting.wall_height.max(0.0),
                lighting.shadow_softness.max(0.0),
                sdf_range,
                if lighting.y_up { 1.0 } else { 0.0 },
            ],
            surface: [
                lighting.lighting_pixel_size.max(0.),
                lighting.baked_strength.clamp(0., 1.),
                lighting.show_ambient_occlusion as u32 as f32,
                ao.samples as f32,
            ],
            material_flags: [
                surface.is_some() as u32,
                geometry.is_some() as u32,
                material.is_some() as u32,
                0,
            ],
            ao_params: [
                if ao.enabled { 1.0 } else { 0.0 },
                ao.radius,
                ao.strength,
                ao.direct_strength,
            ],
            cells0: [
                cells_origin[0],
                cells_origin[1],
                cells_count[0] as f32,
                cells_count[1] as f32,
            ],
            cells1: [
                pixel_size,
                if cells_ready { 1.0 } else { 0.0 },
                if reference_ao { 1.0 } else { 0.0 },
                0.0,
            ],
            ao_ref: [
                viewport.width.abs() / occ_w as f32,
                viewport.height.abs() / occ_h as f32,
                if has_sprite_occluders { 1.0 } else { 0.0 },
                if has_solid_occluders { 1.0 } else { 0.0 },
            ],
            specular: [
                specular.shininess,
                specular.intensity,
                tone::clamped_peak(self.max_peak()),
                0.0,
            ],
            traced: [
                f32::from(u8::from(path_traced)),
                lighting.path_tracing.strength.max(0.0),
                lighting.path_tracing.ambient_scale.max(0.0),
                lighting.path_tracing.fog.max(0.0),
            ],
            post: [
                if lighting.exposure.is_finite() {
                    lighting.exposure.max(0.0)
                } else {
                    1.0
                },
                f32::from(lighting.tone_map as u8),
                f32::from(u8::from(pbr.is_some())),
                f32::from(u8::from(emissive.is_some())),
            ],
        };
        queue.write_buffer(&self.uniform_buffer, 0, bytemuck::bytes_of(&uniforms));
        queue.write_buffer(&self.lights_buffer, 0, bytemuck::cast_slice(&lights));
        queue.write_buffer(&self.tile_header_buffer, 0, bytemuck::cast_slice(headers));
        queue.write_buffer(&self.tile_index_buffer, 0, bytemuck::cast_slice(indices));
        queue.write_buffer(
            &self.emissive_buffer,
            0,
            bytemuck::bytes_of(&emissive_block),
        );

        // The same bindings twice: for the pass that works the cells out, which draws into the
        // cell textures and so cannot also read them, and for the lit pass that reads them.
        let no_cells = &self.dummy_cells.1;
        let make_group = |cell_light: &horizon_gpu::TextureView,
                          cell_extra: &horizon_gpu::TextureView,
                          traced: Option<&horizon_gpu::TextureView>| {
            device.create_bind_group(&horizon_gpu::BindGroupDescriptor {
                label: Some("horizon-lighting-2d-bg"),
                layout: &self.bind_group_layout,
                entries: &[
                    horizon_gpu::BindGroupEntry {
                        binding: 0,
                        resource: horizon_gpu::BindingResource::TextureView(scene_view),
                    },
                    horizon_gpu::BindGroupEntry {
                        binding: 1,
                        resource: horizon_gpu::BindingResource::Sampler(&self.sampler),
                    },
                    horizon_gpu::BindGroupEntry {
                        binding: 2,
                        resource: self.uniform_buffer.as_entire_binding(),
                    },
                    horizon_gpu::BindGroupEntry {
                        binding: 3,
                        resource: self.lights_buffer.as_entire_binding(),
                    },
                    horizon_gpu::BindGroupEntry {
                        binding: 4,
                        resource: self.tile_header_buffer.as_entire_binding(),
                    },
                    horizon_gpu::BindGroupEntry {
                        binding: 5,
                        resource: self.tile_index_buffer.as_entire_binding(),
                    },
                    horizon_gpu::BindGroupEntry {
                        binding: 6,
                        resource: horizon_gpu::BindingResource::TextureView(occ_view),
                    },
                    horizon_gpu::BindGroupEntry {
                        binding: 7,
                        resource: horizon_gpu::BindingResource::Sampler(&self.occlusion_sampler),
                    },
                    horizon_gpu::BindGroupEntry {
                        binding: 8,
                        resource: self.emissive_buffer.as_entire_binding(),
                    },
                    horizon_gpu::BindGroupEntry {
                        binding: 10,
                        resource: horizon_gpu::BindingResource::TextureView(
                            geometry.unwrap_or(scene_view),
                        ),
                    },
                    horizon_gpu::BindGroupEntry {
                        binding: 9,
                        resource: horizon_gpu::BindingResource::TextureView(surface.unwrap_or(scene_view)),
                    },
                    horizon_gpu::BindGroupEntry {
                        binding: 11,
                        resource: horizon_gpu::BindingResource::TextureView(sdf_view),
                    },
                    horizon_gpu::BindGroupEntry {
                        binding: 12,
                        resource: horizon_gpu::BindingResource::TextureView(cell_light),
                    },
                    horizon_gpu::BindGroupEntry {
                        binding: 13,
                        resource: horizon_gpu::BindingResource::TextureView(cell_extra),
                    },
                    horizon_gpu::BindGroupEntry {
                        binding: 15,
                        resource: horizon_gpu::BindingResource::TextureView(traced.unwrap_or(no_cells)),
                    },
                    horizon_gpu::BindGroupEntry {
                        binding: 16,
                        resource: horizon_gpu::BindingResource::TextureView(pbr.unwrap_or(no_cells)),
                    },
                    horizon_gpu::BindGroupEntry {
                        binding: 17,
                        resource: horizon_gpu::BindingResource::TextureView(emissive.unwrap_or(no_cells)),
                    },
                    horizon_gpu::BindGroupEntry {
                        binding: 14,
                        resource: horizon_gpu::BindingResource::TextureView(
                            material.unwrap_or(scene_view),
                        ),
                    },
                ],
            })
        };
        let (lit_light, lit_extra) = match cell_textures.as_ref() {
            Some(t) if cells_ready => (&t.light_view, &t.extra_view),
            _ => (no_cells, no_cells),
        };
        let mut encoder = device.create_command_encoder(&horizon_gpu::CommandEncoderDescriptor {
            label: Some("horizon-lighting-2d-encoder"),
        });
        let mut gi = self
            .gi
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if path_traced {
            let frame = gi::GiFrame {
                device,
                queue,
                lit_group: &make_group(no_cells, no_cells, None),
                lit_layout: &self.bind_group_layout,
                lit_shader: shader_source,
                view: viewport,
                width: pixel_width,
                height: pixel_height,
                y_up: lighting.y_up,
                time: lighting.time,
            };
            gi.prepare(&frame, &lighting.path_tracing);
            gi.trace(&frame, &lighting.path_tracing, &mut encoder);
        } else {
            gi.release();
        }
        let bind_group = make_group(lit_light, lit_extra, gi.light());
        if let (true, Some(textures)) = (cells_ready, cell_textures.as_ref()) {
            let cells_group = make_group(no_cells, no_cells, None);
            let attachment = |view| {
                Some(horizon_gpu::RenderPassColorAttachment {
                    view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: horizon_gpu::Operations {
                        load: horizon_gpu::LoadOp::Clear(horizon_gpu::Color::TRANSPARENT),
                        store: horizon_gpu::StoreOp::Store,
                    },
                })
            };
            let mut pass = encoder.begin_render_pass(&horizon_gpu::RenderPassDescriptor {
                label: Some("horizon-lighting-2d-cells-pass"),
                color_attachments: &[
                    attachment(&textures.light_view),
                    attachment(&textures.extra_view),
                ],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            // Only the cells of this frame's grid, the textures may be bigger.
            pass.set_viewport(
                0.0,
                0.0,
                cells_count[0] as f32,
                cells_count[1] as f32,
                0.0,
                1.0,
            );
            pass.set_scissor_rect(0, 0, cells_count[0], cells_count[1]);
            pass.set_pipeline(&self.cells_pipeline);
            pass.set_bind_group(0, &cells_group, &[]);
            pass.draw(0..3, 0..1);
        }
        {
            let mut pass = encoder.begin_render_pass(&horizon_gpu::RenderPassDescriptor {
                label: Some("horizon-lighting-2d-pass"),
                color_attachments: &[Some(horizon_gpu::RenderPassColorAttachment {
                    view: output_view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: horizon_gpu::Operations {
                        load: horizon_gpu::LoadOp::Clear(horizon_gpu::Color::BLACK),
                        store: horizon_gpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            pass.set_pipeline(&self.pipeline);
            pass.set_bind_group(0, &bind_group, &[]);
            pass.draw(0..3, 0..1);
        }
        queue.submit([encoder.finish()]);
    }
}

const SHADER: &str = r#"
struct Uniforms {
    ambient: vec4<f32>,
    viewport: vec4<f32>,
    params0: vec4<f32>,
    params1: vec4<f32>,
    shadow_ao: vec4<f32>,
    surface: vec4<f32>,
    material_flags:vec4u,
    ao_params: vec4<f32>,
    cells0: vec4<f32>,
    cells1: vec4<f32>,
    ao_ref: vec4<f32>,
    // shininess, specular intensity
    specular: vec4<f32>,
    // path traced, strength, ambient scale, fog
    traced: vec4<f32>,
    // exposure, tone map, has pbr maps, has emissive maps
    post: vec4<f32>,
};

struct Light {
    position_radius: vec4<f32>,
    color_intensity: vec4<f32>,
    extra: vec4<f32>,
    cone_dir: vec4<f32>,
    fx: vec4<f32>,
};

struct Emissive {
    bounds: vec4<f32>,
    color_intensity: vec4<f32>,
    params: vec4<f32>,
};

struct EmissiveBlock {
    header: vec4<u32>,
    items: array<Emissive, 32>,
};

struct TileHeader {
    offset_count: vec4<u32>,
};

@group(0) @binding(0) var scene_tex: texture_2d<f32>;
@group(0) @binding(1) var scene_samp: sampler;
@group(0) @binding(2) var<uniform> uniforms: Uniforms;
@group(0) @binding(3) var<storage, read> lights: array<Light>;
@group(0) @binding(4) var<storage, read> tiles: array<TileHeader>;
@group(0) @binding(5) var<storage, read> tile_indices: array<u32>;
@group(0) @binding(6) var occ_tex: texture_2d<f32>;
@group(0) @binding(7) var occ_samp: sampler;
@group(0) @binding(8) var<uniform> emissives: EmissiveBlock;
@group(0) @binding(9) var surface_tex: texture_2d<f32>;
@group(0) @binding(10) var geometry_tex: texture_2d<f32>;
// The distance to the solid occluders (r) and to the sprites (g), for the C# ambient occlusion.
@group(0) @binding(11) var sdf_tex: texture_2d<f32>;
// The lighting worked out per cell, see fs_cells: direct light (rgb) and the occlusion with
// sprites (a), glow (rgb) and the occlusion without sprites (a).
@group(0) @binding(12) var cells_light_tex: texture_2d<f32>;
@group(0) @binding(13) var cells_extra_tex: texture_2d<f32>;
// The material of the G-buffer (see material.rs): r how shiny, g above a half a sprite that blocks
// light. Only read when material_flags.z says there is one.
@group(0) @binding(14) var material_tex: texture_2d<f32>;
// The path traced light (see gi.rs), roughness, metalness and openness, and the root of a quarter of
// what surfaces give off. uniforms.traced and uniforms.post say which of them there are.
@group(0) @binding(15) var gi_tex: texture_2d<f32>;
@group(0) @binding(16) var pbr_tex: texture_2d<f32>;
@group(0) @binding(17) var glow_tex: texture_2d<f32>;

// The physically based surface of the pixel being lit. Chalk has no highlight and costs nothing.
struct Shading {
    on: bool,
    roughness: f32,
    base: vec3<f32>,
};
var<private> shading: Shading;

fn emitted(stored: vec3<f32>) -> vec3<f32> {
    return stored * stored * 4.0;
}

struct VsOut {
    @builtin(position) pos: vec4<f32>,
    @location(0) uv: vec2<f32>,
};

@vertex
fn vs_main(@builtin(vertex_index) vid: u32) -> VsOut {
    var p = array<vec2<f32>, 3>(
        vec2<f32>(-1.0, -3.0),
        vec2<f32>(3.0, 1.0),
        vec2<f32>(-1.0, 1.0)
    );
    let xy = p[vid];
    var out: VsOut;
    out.pos = vec4<f32>(xy, 0.0, 1.0);
    out.uv = vec2<f32>(xy.x * 0.5 + 0.5, 1.0 - (xy.y * 0.5 + 0.5));
    return out;
}

fn occ_sample_at(world: vec2<f32>) -> vec4<f32> {
    let vp = uniforms.viewport;
    if (abs(vp.z) <= 0.0001 || abs(vp.w) <= 0.0001) {
        return vec4<f32>(1.0, max(uniforms.shadow_ao.z, 1.0), 0.0, 0.0);
    }
    let uv = vec2<f32>((world.x - vp.x) / vp.z, (world.y - vp.y) / vp.w);
    if (uv.x < 0.0 || uv.x > 1.0 || uv.y < 0.0 || uv.y > 1.0) {
        return vec4<f32>(1.0, max(uniforms.shadow_ao.z, 1.0), 0.0, 0.0);
    }
    return textureSampleLevel(occ_tex, occ_samp, uv, 0.0);
}

fn occ_sdf_at(world: vec2<f32>) -> f32 {
    return occ_sample_at(world).g;
}

fn shadow_visibility(
    world: vec2<f32>,
    light_pos: vec2<f32>,
    light_height: f32,
    penumbra_size: f32,
    sprite_shadow: f32,
    directional: bool,
) -> f32 {
    let origin_occ = occ_sample_at(world);
    if (origin_occ.r < 0.5 && origin_occ.a < 0.5) {
        return 1.0;
    }
    let to_light = light_pos - world;
    let dist = length(to_light);
    if (dist <= 0.001) {
        return 1.0;
    }
    let dir = to_light / dist;
    let vp_extent = max(abs(uniforms.viewport.z), abs(uniforms.viewport.w));
    let texel = max(vp_extent / 256.0, 1.0);
    let eps = clamp(dist * 0.005, 0.05, texel);
    var t = eps;
    var visible = 1.0;
    var through = 1.0;
    var previous = 1e9;
    var inside_sprite = false;
    var sprite_entered_t = 0.0;
    var sprite_max_opacity = 0.0;
    let global_wall_h = uniforms.shadow_ao.x;

    for (var i: u32 = 0u; i < 64u; i = i + 1u) {
        if (t >= dist - eps) {
            break;
        }
        let p = world + dir * t;
        let occ = occ_sample_at(p);
        let d = occ.g;
        var blocker_h = occ.b;
        if (blocker_h <= 0.0) {
            blocker_h = global_wall_h;
        }
        var max_reach = dist;
        if (!directional && light_height > 0.0 && blocker_h > 0.0 && blocker_h < light_height) {
            max_reach = dist * blocker_h / light_height;
        }

        if (occ.a > 0.5 && occ.r < 0.99) {
            if (!inside_sprite) {
                inside_sprite = true;
                sprite_entered_t = t;
                sprite_max_opacity = 1.0 - occ.r;
            } else {
                sprite_max_opacity = max(sprite_max_opacity, 1.0 - occ.r);
            }
            t += texel * 0.5;
            continue;
        }

        if (inside_sprite) {
            inside_sprite = false;
            // Attenuate once per sprite crossing if within height reach and light is not behind it.
            if (sprite_entered_t <= max_reach && origin_occ.a < 0.5) {
                through *= clamp(1.0 - sprite_max_opacity * sprite_shadow, 0.0, 1.0);
                if (through <= 0.01) {
                    return 0.0;
                }
            }
            sprite_max_opacity = 0.0;
        }

        if (occ.r < 0.5 && occ.a <= 0.5 && t <= max_reach) {
            return 0.0;
        }

        if (penumbra_size > 0.0 && d > 0.0 && t <= max_reach) {
            let y = select(0.0, d * d / max(2.0 * previous, 0.0001), d < previous);
            let nearest = sqrt(max(d * d - y * y, 0.0));
            let pen = nearest * dist / max(penumbra_size * max(t - y, 0.5), 0.0001);
            visible = min(visible, clamp(pen, 0.0, 1.0));
            previous = d;
        }

        t += max(abs(d), texel * 0.5);
    }

    visible = clamp(visible, 0.0, 1.0);
    return visible * visible * (3.0 - 2.0 * visible) * through;
}

fn ambient_occlusion_at(world: vec2<f32>) -> f32 {
    if (uniforms.ao_params.x < 0.5) {
        return 1.0;
    }
    let radius = uniforms.ao_params.y;
    let strength = uniforms.ao_params.z;
    if (radius <= 0.0 || strength <= 0.0) {
        return 1.0;
    }
    let d0 = occ_sdf_at(world);
    if (d0 <= 0.0 || d0 >= radius) {
        return 1.0;
    }
    var occluded = 0.0;
    let samples = u32(uniforms.surface.w);
    let step_angle = 6.2831853 / f32(samples);
    for (var i: u32 = 0u; i < samples; i = i + 1u) {
        let a = f32(i) * step_angle;
        let dir = vec2<f32>(cos(a), sin(a));
        var t = 0.5;
        var hit = radius;
        for (var s: u32 = 0u; s < 4u; s = s + 1u) {
            let d = occ_sdf_at(world + dir * t);
            if (d < 0.05) {
                hit = t;
                break;
            }
            t += max(d, 1.0);
            if (t >= radius) {
                break;
            }
        }
        occluded += 1.0 - (hit / radius);
    }
    return clamp(1.0 - strength * occluded / f32(samples), 0.0, 1.0);
}

struct LightOut {
    surface: vec3<f32>,
    glow: vec3<f32>,
};

// The highlight one light puts on a shiny pixel, C# directLight: the light itself mirrored where the
// surface is turned halfway between the viewer and the light. Not multiplied by the surface, and
// the ambient occlusion has no say in it.
fn highlight(color: vec3<f32>, reach: f32, shine: f32, normal: vec3<f32>, to_light: vec2<f32>, height: f32) -> vec3<f32> {
    if (shine <= 0.0 || reach <= 0.0) {
        return vec3<f32>(0.0);
    }
    var direction = vec3<f32>(to_light, height);
    let len = length(direction);
    if (len < 0.0001) {
        direction = vec3<f32>(0.0, 0.0, 1.0);
    } else {
        direction = direction / len;
    }
    let halfway = normalize(direction + vec3<f32>(0.0, 0.0, 1.0));
    let shininess = max(uniforms.specular.x, 1.0);
    let ndh = dot(normal, halfway);
    if (ndh <= 0.0) {
        return vec3<f32>(0.0);
    }
    return color * (reach * shine * pow(ndh, shininess));
}

// The highlight of the pixel's own surface: GGX, seen from straight above. The light of this
// renderer is scaled so that a white surface facing it shows it as it is, so the pi of the diffuse
// term is left out of both. A lamp with a size has a wider highlight.
fn glossy(color: vec3<f32>, reach: f32, normal: vec3<f32>, to_light: vec2<f32>, height: f32, size: f32) -> vec3<f32> {
    let raw = vec3<f32>(to_light, max(height, 1.0));
    let away = length(raw);
    let direction = raw / away;
    let ndl = dot(normal, direction);
    if (ndl <= 0.0) { return vec3<f32>(0.0); }
    let halfway = normalize(direction + vec3<f32>(0.0, 0.0, 1.0));
    let ndh = max(dot(normal, halfway), 0.0);
    let ndv = max(normal.z, 0.05);
    let a = clamp(shading.roughness * shading.roughness + 0.5 * size / away, 0.02, 1.0);
    let a2 = a * a;
    let lobe = ndh * ndh * (a2 - 1.0) + 1.0;
    let masked = ndl * sqrt(ndv * ndv * (1.0 - a2) + a2) + ndv * sqrt(ndl * ndl * (1.0 - a2) + a2);
    let shape = min(a2 / (lobe * lobe) * 0.5 / masked * ndl, 16.0);
    let fresnel = shading.base + (1.0 - shading.base) * pow(1.0 - halfway.z, 5.0);
    let chalk = 1.0 - smoothstep(0.85, 1.0, shading.roughness);
    return color * fresnel * (reach * shape * chalk);
}

// C# direct.slang lightReach and directLight. The falloff over the distance, (1 - d^2 / r^2) to the
// power of the light's attenuation (2 is C#), the smoothstep cone of a spot, the visibility, and
// how much of it the surface catches: a flat pixel all of it, one with a normal
// clamp(dot(normal, direction) / max(direction.z, 0.05), 0, 2).
fn eval_light(l: Light, world: vec2<f32>, direct_ao: f32, normal:vec3f, shine: f32) -> LightOut {
    var out: LightOut;
    out.surface = vec3<f32>(0.0);
    out.glow = vec3<f32>(0.0);
    if (l.extra.z <= 0.0 || l.color_intensity.a <= 0.0) {
        return out;
    }
    let kind = l.position_radius.w;
    let light_height = l.cone_dir.w;
    let glow_amount = l.fx.x;
    let penumbra = l.fx.y + uniforms.shadow_ao.y;
    let sprite_shadow = l.fx.z;
    let glow_scale = uniforms.ambient.w;

    var to_light = vec2<f32>(0.0);
    var falloff = 1.0;
    let directional = kind > 1.5;
    var source = l.position_radius.xy;
    if (directional) {
        to_light = -l.cone_dir.xy * max(l.position_radius.z, 1.0);
        source = world + to_light;
    } else {
        let radius = max(l.position_radius.z, 0.0001);
        to_light = l.position_radius.xy - world;
        let distance_squared = dot(to_light, to_light);
        let radius_squared = radius * radius;
        if (distance_squared >= radius_squared) {
            return out;
        }
        let one_minus_ratio = clamp(1.0 - distance_squared / radius_squared, 0.0, 1.0);
        if (one_minus_ratio <= 0.00001) {
            return out;
        }
        falloff = pow(one_minus_ratio, max(l.extra.x, 0.001));
        if (kind > 0.5) {
            let along = dot(-to_light, l.cone_dir.xy) * inverseSqrt(max(distance_squared, 0.000001));
            falloff = falloff * smoothstep(l.extra.w, l.cone_dir.z, along);
            if (falloff <= 0.0) {
                return out;
            }
        }
    }
    // Every call here is compiled as its own copy of the march, most of the time the shader takes
    // to compile: one call for all kinds of light.
    var vis = 1.0;
    if (l.extra.y > 0.5) {
        vis = shadow_visibility(world, source, light_height, penumbra, sprite_shadow, directional);
    }
    if (vis <= 0.0) {
        return out;
    }

    let reach = l.color_intensity.a * falloff * vis;
    var facing = 1.0;
    if (dot(normal.xy, normal.xy) > 0.0025) {
        let raw = vec3<f32>(to_light, light_height);
        var direction = vec3<f32>(0.0, 0.0, 1.0);
        if (dot(raw, raw) > 0.00000001) {
            direction = normalize(raw);
        }
        facing = clamp(dot(normal, direction) / max(direction.z, 0.05), 0.0, 2.0);
    }
    out.surface = l.color_intensity.rgb * (reach * facing * direct_ao);
    if (glow_amount > 0.0 && glow_scale > 0.0) {
        out.glow = l.color_intensity.rgb * (reach * falloff * glow_amount * glow_scale);
    }
    out.glow = out.glow + highlight(l.color_intensity.rgb, reach, shine, normal, to_light, light_height);
    if (shading.on) {
        out.glow += glossy(l.color_intensity.rgb, reach * direct_ao, normal, to_light, light_height, l.fx.y);
    }
    return out;
}

// ---- the lighting worked out once per cell, C# light_cells.slang and ambientOcclusionPair -----

// The size of a texel of the occlusion field in world units, which is how finely the marches look.
fn ref_texel() -> f32 {
    return max(max(uniforms.ao_ref.x, uniforms.ao_ref.y), 0.0001);
}

// How far the nearest solid occluder (x) and the nearest sprite (y) are, negative inside one and
// carried on past the edge of the field. 1e9 for a kind there is none of.
fn ref_distances(position: vec2<f32>) -> vec2<f32> {
    let vp = uniforms.viewport;
    if (abs(vp.z) <= 0.0001 || abs(vp.w) <= 0.0001) {
        return vec2<f32>(1.0e9);
    }
    let texel = (position - vp.xy) / vp.zw;
    let inside = clamp(texel, vec2<f32>(0.0), vec2<f32>(1.0));
    let field = textureSampleLevel(sdf_tex, occ_samp, inside, 0.0).rg;
    let outside = max(abs(texel - 0.5) - 0.5, vec2<f32>(0.0));
    var walls = field.x;
    var sprites = field.y;
    if (any(outside > vec2<f32>(0.0))) {
        let beyond = length(outside * vp.zw);
        walls = max(walls, 0.0) + beyond;
        sprites = max(sprites, 0.0) + beyond;
    }
    if (uniforms.ao_ref.w < 0.5) {
        walls = 1.0e9;
    }
    if (uniforms.ao_ref.z < 0.5) {
        sprites = 1.0e9;
    }
    return vec2<f32>(walls, sprites);
}

fn ref_walls(position: vec2<f32>) -> f32 {
    return ref_distances(position).x;
}

fn ref_anything(position: vec2<f32>) -> f32 {
    let d = ref_distances(position);
    return min(d.x, d.y);
}

// C# ambientOcclusionPair: (with sprites, without sprites). A point inside a wall is its face, the
// rays start just outside and go the way the face looks, a flat floor is wide open and its corners
// are not. The pixel of a sprite that blocks light takes the second so it is not hemmed in by
// itself, whoever reads this picks which.
fn ao_pair(position: vec2<f32>) -> vec2<f32> {
    let radius = uniforms.ao_params.y;
    let strength = uniforms.ao_params.z;
    let samples = i32(uniforms.surface.w);
    let has_walls = uniforms.ao_ref.w > 0.5;
    let has_sprites = uniforms.ao_ref.z > 0.5;
    if ((!has_walls && !has_sprites) || samples <= 0 || radius <= 0.0 || strength <= 0.0) {
        return vec2<f32>(1.0, 1.0);
    }
    let texel = ref_texel();
    var at = position;
    var base_dir = vec2<f32>(1.0, 0.0);
    var span = 6.2831853;
    var share = 1.0;

    let d = ref_walls(at);
    let margin = 2.0 * texel;
    let walls_near = d <= radius + margin;
    let sprites_near = has_sprites && ref_distances(at).y <= radius + margin;
    if (!walls_near && !sprites_near) {
        return vec2<f32>(1.0, 1.0);
    }

    if (d < texel) {
        if (-d >= radius) {
            return vec2<f32>(1.0, 1.0);
        }
        let slope = vec2<f32>(
            ref_walls(at + vec2<f32>(texel, 0.0)) - ref_walls(at - vec2<f32>(texel, 0.0)),
            ref_walls(at + vec2<f32>(0.0, texel)) - ref_walls(at - vec2<f32>(0.0, texel)),
        );
        if (dot(slope, slope) < 1.0e-8) {
            return vec2<f32>(1.0, 1.0);
        }
        let outward = normalize(slope);
        if (d < 0.0) {
            at = at + outward * (-d + 0.5 * texel);
            let still = ref_walls(at);
            if (still < 0.0) {
                at = at + outward * (-still + 0.5 * texel);
                if (ref_walls(at) < 0.0) {
                    return vec2<f32>(1.0, 1.0);
                }
            }
            share = 1.0 - clamp(-d / radius, 0.0, 1.0);
        }
        base_dir = vec2<f32>(outward.y, -outward.x);
        span = 3.1415927;
    }

    let half_step = 0.5 * span / f32(samples);
    let sin_half = sin(half_step);
    let cos_half = cos(half_step);
    let cos_step = cos_half * cos_half - sin_half * sin_half;
    let sin_step = 2.0 * sin_half * cos_half;
    var direction = vec2<f32>(
        base_dir.x * cos_half - base_dir.y * sin_half,
        base_dir.x * sin_half + base_dir.y * cos_half,
    );

    var occluded_with = 0.0;
    var occluded_without = 0.0;
    for (var i: i32 = 0; i < samples; i = i + 1) {
        if (sprites_near) {
            var t = 0.5 * texel;
            var hit_with = radius;
            for (var s: i32 = 0; s < 4; s = s + 1) {
                let ahead = at + direction * t;
                var distance = ref_distances(ahead).y;
                if (walls_near) {
                    distance = ref_anything(ahead);
                }
                if (distance < 0.05) {
                    hit_with = t;
                    break;
                }
                t = t + max(distance, 0.5 * texel);
                if (t >= radius) {
                    break;
                }
            }
            occluded_with = occluded_with + (1.0 - hit_with / radius);
        }
        if (walls_near) {
            var tw = 0.5 * texel;
            var hit_without = radius;
            for (var s: i32 = 0; s < 4; s = s + 1) {
                let distance = ref_walls(at + direction * tw);
                if (distance < 0.05) {
                    hit_without = tw;
                    break;
                }
                tw = tw + max(distance, 0.5 * texel);
                if (tw >= radius) {
                    break;
                }
            }
            occluded_without = occluded_without + (1.0 - hit_without / radius);
        }
        direction = vec2<f32>(
            direction.x * cos_step - direction.y * sin_step,
            direction.x * sin_step + direction.y * cos_step,
        );
    }
    let scale = strength * share / f32(samples);
    let ao_without = 1.0 - scale * occluded_without;
    var ao_with = ao_without;
    if (sprites_near) {
        ao_with = 1.0 - scale * occluded_with;
    }
    return vec2<f32>(ao_with, ao_without);
}

// What every light of the tile a point of the screen is in throws on a point of the world, as
// fs_main does it for a pixel, for the cell pass.
fn gather_lights(world: vec2<f32>, frag_in: vec2<f32>, normal: vec3<f32>, direct_ao: f32, shine: f32, bounced: bool) -> LightOut {
    var total: LightOut;
    total.surface = vec3<f32>(0.0);
    total.glow = vec3<f32>(0.0);
    let y_up = uniforms.shadow_ao.w > 0.5;
    let light_count = u32(clamp(uniforms.params0.x, 0.0, 64.0));
    let tile_cols = max(u32(uniforms.params0.y), 1u);
    let tile_rows = max(u32(uniforms.params0.z), 1u);
    let tile_size = max(uniforms.params0.w, 1.0);
    let screen_w = max(uniforms.params1.x, 1.0);
    let screen_h = max(uniforms.params1.y, 1.0);
    let max_per_tile = u32(clamp(uniforms.params1.z, 0.0, 64.0));
    // One loop for the lights of the tile and for all of them, see eval_light.
    var by_tile = false;
    var first = 0u;
    var count = light_count;
    if (uniforms.params1.w > 0.5) {
        let frag_y = select(frag_in.y, screen_h - frag_in.y, y_up);
        let frag = vec2<f32>(clamp(frag_in.x, 0.0, screen_w - 0.001), clamp(frag_y, 0.0, screen_h - 0.001));
        let tx = min(u32(frag.x / tile_size), tile_cols - 1u);
        let ty = min(u32(frag.y / tile_size), tile_rows - 1u);
        let tile_index = ty * tile_cols + tx;
        if (tile_index < arrayLength(&tiles)) {
            let h = tiles[tile_index].offset_count;
            if (h.z == 0u) {
                by_tile = true;
                first = h.x;
                count = min(h.y, max_per_tile);
            }
        }
    }
    for (var i: u32 = 0u; i < count; i = i + 1u) {
        var li = i;
        if (by_tile) {
            if (first + i >= arrayLength(&tile_indices)) { break; }
            li = tile_indices[first + i];
            if (li >= light_count) { continue; }
        }
        let res = eval_light(lights[li], world, direct_ao, normal, shine);
        let share = select(1.0, lights[li].fx.w, bounced);
        total.surface = total.surface + res.surface * share;
        total.glow = total.glow + res.glow;
    }
    return total;
}

struct CellsOut {
    @location(0) light: vec4<f32>,
    @location(1) extra: vec4<f32>,
};

// One cell of the grid: where its middle is in the world, what the lights throw on it (before the
// occlusion takes its share of them, the lit pass does that) and its two ambient occlusions.
@fragment
fn fs_cells(in: VsOut) -> CellsOut {
    var out: CellsOut;
    out.light = vec4<f32>(0.0, 0.0, 0.0, 1.0);
    out.extra = vec4<f32>(0.0, 0.0, 0.0, 1.0);
    let cell = vec2<i32>(floor(in.pos.xy));
    let count = vec2<i32>(uniforms.cells0.zw);
    if (cell.x >= count.x || cell.y >= count.y) {
        return out;
    }
    let pixel = max(uniforms.cells1.x, 0.0001);
    let position = uniforms.cells0.xy + (vec2<f32>(cell) + 0.5) * pixel;
    let vp = uniforms.viewport;
    if (abs(vp.z) <= 0.0001 || abs(vp.w) <= 0.0001) {
        return out;
    }
    let world_uv = (position - vp.xy) / vp.zw;
    if (world_uv.x < 0.0 || world_uv.x > 1.0 || world_uv.y < 0.0 || world_uv.y > 1.0) {
        return out;
    }
    let y_up = uniforms.shadow_ao.w > 0.5;
    let uv = vec2<f32>(world_uv.x, select(world_uv.y, 1.0 - world_uv.y, y_up));

    var material = vec3<f32>(128.0);
    if (uniforms.material_flags.x != 0u) {
        material = textureSampleLevel(surface_tex, scene_samp, uv, 0.0).rgb * 255.0;
    }
    let xy = (material.xy - 128.0) / 127.0 * vec2<f32>(1.0, select(1.0, -1.0, y_up));
    let normal = normalize(vec3<f32>(xy, sqrt(max(0.0, 1.0 - dot(xy, xy)))));

    // How shiny the surface is at the middle of the cell, C# light_cells.slang reads the material
    // there too. No material, nothing is shiny.
    var shine = 0.0;
    if (uniforms.material_flags.z != 0u) {
        shine = textureSampleLevel(material_tex, scene_samp, uv, 0.0).r * max(uniforms.specular.y, 0.0);
    }
    if (uniforms.params0.x > 0.5) {
        let screen = uv * vec2<f32>(max(uniforms.params1.x, 1.0), max(uniforms.params1.y, 1.0));
        let g = gather_lights(position, screen, normal, 1.0, shine, false);
        out.light = vec4<f32>(g.surface, 1.0);
        out.extra = vec4<f32>(g.glow, 1.0);
    }
    if (uniforms.cells1.z > 0.5 && uniforms.ao_params.x > 0.5) {
        let pair = ao_pair(position);
        out.light.a = pair.x;
        out.extra.a = pair.y;
    }
    return out;
}

// C# deferred.slang rollOff: left as it is up to 80% of the peak, an exponential shoulder over it,
// the colour as a whole brought down by its brightest channel so it keeps its hue.
fn roll_off(color: vec3<f32>, max_peak: f32) -> vec3<f32> {
    let safe = select(vec3<f32>(0.0), color, color == color);
    let peak = select(1.0, max_peak, max_peak > 0.001);
    let knee = 0.8 * peak;
    let brightest = max(safe.r, max(safe.g, safe.b));
    if (!(brightest > knee)) { return max(safe, vec3<f32>(0.0)); }
    let head = max(peak - knee, 0.001);
    let rolled = knee + head * (1.0 - exp(-(brightest - knee) / head));
    return max(safe, vec3<f32>(0.0)) * (rolled / max(brightest, 0.0001));
}

@fragment
fn fs_main(in: VsOut) -> @location(0) vec4<f32> {
    let scene = textureSample(scene_tex, scene_samp, in.uv);
    let y_up = uniforms.shadow_ao.w > 0.5;
    let world_uv = vec2<f32>(in.uv.x, select(in.uv.y, 1.0 - in.uv.y, y_up));
    var world = uniforms.viewport.xy + world_uv * uniforms.viewport.zw;
    let cell=uniforms.surface.x;
    if cell>0. { world=(floor(world/cell)+0.5)*cell; }

    var material = vec3f(128.);
    if uniforms.material_flags.x!=0u {
        material = textureLoad(surface_tex,vec2i(in.pos.xy),0).rgb * 255.;
    }
    let xy = (material.xy - 128.) / 127. * vec2f(1.,select(1.,-1.,y_up));
    let normal = normalize(vec3f(xy, sqrt(max(0.,1.-dot(xy,xy)))));
    let emission = clamp((material.b - 128.) / 127.,0.,1.);
    var baked = 1.;
    if uniforms.ao_params.x>0.5 {
        baked=min(1.,material.b/128.);
        if uniforms.material_flags.y!=0u {baked*=textureLoad(geometry_tex,vec2i(in.pos.xy),0).b;}
    }
    // The material of the G-buffer at this pixel: how shiny, and whether it is a sprite that blocks
    // light. Without one, nothing is shiny and the receiver is told from the occlusion field.
    var shine = 0.0;
    var material_green = -1.0;
    if uniforms.material_flags.z != 0u {
        let from_material = textureLoad(material_tex, vec2i(in.pos.xy), 0);
        shine = from_material.r * max(uniforms.specular.y, 0.);
        material_green = from_material.g;
    }
    // Roughness, metalness and openness. A metal has no colour of its own but what it mirrors: the
    // lamps in its highlights, and of the light around it most but not all.
    var albedo = scene.rgb;
    var open = 1.0;
    if uniforms.post.z > 0.5 {
        let orm = textureLoad(pbr_tex, vec2i(in.pos.xy), 0);
        shading.on = orm.r < 0.995 || orm.g > 0.005;
        shading.roughness = orm.r;
        shading.base = mix(vec3f(0.04), scene.rgb, orm.g);
        albedo = scene.rgb * (1.0 - 0.4 * orm.g);
        open = orm.b;
    }
    let use_cells = cell > 0. && uniforms.cells1.y > 0.5;
    var cells_light = vec3f(0.);
    var cells_glow = vec3f(0.);
    var cells_ao = vec2f(1.);
    if use_cells {
        let grid = vec2i(uniforms.cells0.zw);
        let at_cell = clamp(vec2i(floor((world - uniforms.cells0.xy) / cell)), vec2i(0), grid - vec2i(1));
        let from_light = textureLoad(cells_light_tex, at_cell, 0);
        let from_extra = textureLoad(cells_extra_tex, at_cell, 0);
        cells_light = from_light.rgb;
        cells_glow = from_extra.rgb;
        cells_ao = vec2f(from_light.a, from_extra.a);
    }
    var traced = 1.0;
    if uniforms.cells1.z > 0.5 {
        // The C# occlusion: a pixel that is a sprite that blocks light is not hemmed in by sprites
        if uniforms.ao_params.x > 0.5 {
            var pair = cells_ao;
            if !use_cells { pair = ao_pair(world); }
            var receiver_is_sprite = occ_sample_at(world).a > 0.5;
            if material_green >= 0.0 {
                receiver_is_sprite = material_green > 0.5;
            }
            traced = select(pair.x, pair.y, receiver_is_sprite);
        }
    } else {
        traced = ambient_occlusion_at(world);
    }
    let ao = traced * mix(1.,baked,uniforms.surface.y);
    if uniforms.surface.z>0.5 {return vec4f(vec3f(ao),scene.a);}
    // The crevices of a surface keep all of the light around out and half of a lamp's.
    let direct_ao = (1.0 - (1.0 - ao) * uniforms.ao_params.w) * mix(0.5, 1.0, open);
    var lit = uniforms.ambient.rgb * (ao * open);
    var air_glow = vec3<f32>(0.0);
    if uniforms.traced.x > 0.5 {
        let at = (world - uniforms.viewport.xy) / uniforms.viewport.zw;
        let around = textureSampleLevel(gi_tex, occ_samp, vec2f(at.x, select(at.y, 1.0 - at.y, y_up)), 0.0).rgb;
        lit = lit * uniforms.traced.z + around * (uniforms.traced.y * ao * open);
        air_glow = around * uniforms.traced.w;
    }

    let light_count = u32(clamp(uniforms.params0.x, 0.0, 64.0));
    let tile_cols = max(u32(uniforms.params0.y), 1u);
    let tile_rows = max(u32(uniforms.params0.z), 1u);
    let tile_size = max(uniforms.params0.w, 1.0);
    let screen_w = max(uniforms.params1.x, 1.0);
    let screen_h = max(uniforms.params1.y, 1.0);
    let max_per_tile = u32(clamp(uniforms.params1.z, 0.0, 64.0));
    let use_tiles = uniforms.params1.w > 0.5;

    // One loop for the lights of the tile and for all of them, see eval_light.
    var by_tile = false;
    var first = 0u;
    var count = light_count;
    if use_cells {
        // Lit a cell at a time already, the lights took no occlusion yet and take their share now
        lit += cells_light * direct_ao;
        air_glow += cells_glow;
        count = 0u;
    }
    if (use_tiles && cell<=0.) {
        let frag_y = select(in.pos.y, screen_h - in.pos.y, y_up);
        let frag = vec2<f32>(clamp(in.pos.x, 0.0, screen_w - 0.001), clamp(frag_y, 0.0, screen_h - 0.001));
        let tx = min(u32(frag.x / tile_size), tile_cols - 1u);
        let ty = min(u32(frag.y / tile_size), tile_rows - 1u);
        let tile_index = ty * tile_cols + tx;
        let max_tiles = arrayLength(&tiles);
        if (tile_index < max_tiles) {
            let h = tiles[tile_index].offset_count;
            let overflow = h.z;
            if (overflow == 0u) {
                by_tile = true;
                first = h.x;
                count = min(h.y, max_per_tile);
            }
        }
    }
    for (var i: u32 = 0u; i < count; i = i + 1u) {
        var li = i;
        if (by_tile) {
            if (first + i >= arrayLength(&tile_indices)) { break; }
            li = tile_indices[first + i];
            if (li >= light_count) { continue; }
        }
        let res = eval_light(lights[li], world, direct_ao, normal, shine);
        lit += res.surface;
        air_glow += res.glow;
    }

    let em_count = min(emissives.header.x, 32u);
    let glow_scale = uniforms.ambient.w;
    for (var i: u32 = 0u; i < em_count; i = i + 1u) {
        let e = emissives.items[i];
        if (e.params.z <= 0.5 || e.color_intensity.a <= 0.0) {
            continue;
        }
        var d = 0.0;
        if (e.bounds.z > 0.0 && e.bounds.w > 0.0) {
            let center = e.bounds.xy + e.bounds.zw * 0.5;
            let half = e.bounds.zw * 0.5;
            let q = max(abs(world - center) - half, vec2<f32>(0.0));
            d = length(q);
        } else {
            d = length(world - e.bounds.xy);
        }
        let radius = max(e.params.x, 1.0);
        if (d < radius) {
            let x = clamp(1.0 - d / radius, 0.0, 1.0);
            let f = x * x;
            lit += e.color_intensity.rgb * (e.color_intensity.a * f);
            if (e.params.y > 0.0 && glow_scale > 0.0) {
                air_glow += e.color_intensity.rgb * (e.color_intensity.a * f * e.params.y * glow_scale);
            }
        }
    }

    // C# deferred.slang: the colour as it is up to 80% of the peak, then an exponential shoulder.
    // The alpha of the scene stays (C# lights an opaque G-buffer and returns 1).
    if uniforms.post.w > 0.5 {
        air_glow += emitted(textureLoad(glow_tex, vec2i(in.pos.xy), 0).rgb);
    }
    let combined = (mix(albedo * lit, scene.rgb, emission) + air_glow) * uniforms.post.x;
    let curve = u32(uniforms.post.y);
    if curve != 0u {
        return vec4f(tone_map(combined, curve), scene.a);
    }
    let mapped = roll_off(combined, uniforms.specular.z);
    return vec4<f32>(clamp(mapped, vec3<f32>(0.0), vec3<f32>(1.0)), scene.a);
}
"#;

#[cfg(test)]
mod lighting_reference_tests {
    use super::*;
    #[test]
    fn light_cells_clamp_ao_and_gate_zero_strength() {
        let defaults = AmbientOcclusion2D::default();
        assert!(!defaults.clamped().enabled);
        assert!(
            !AmbientOcclusion2D {
                enabled: true,
                strength: 0.,
                ..defaults
            }
            .clamped()
            .enabled
        );
        let high = AmbientOcclusion2D {
            enabled: true,
            radius: 0.1,
            strength: 2.5,
            samples: 64,
            ..defaults
        }
        .clamped();
        assert_eq!(
            (high.enabled, high.samples, high.radius, high.strength),
            (true, 32, 1., 1.)
        );
        let mut scene = Lighting2D::default();
        scene.ambient_occlusion = AmbientOcclusion2D {
            enabled: true,
            radius: 24.,
            strength: 0.5,
            samples: 0,
            ..defaults
        };
        assert_eq!(scene.ambient_occlusion.clamped().samples, 1);
        scene
            .occluders
            .push(Occluder2D::new(Rect::new(12., -1., 2., 2.)));
        assert!((scene.ambient_occlusion_at(Vec2::ZERO) - 0.75).abs() < 1e-5);
    }
    #[test]
    fn directional_overflow_falls_back_to_all_lights_and_resets_when_rebuilt() {
        let mut tiles = LightTiles::new(16, 1);
        let view = Rect::new(-8., -4., 32., 16.);
        let light = Light2D::directional(0., Vec3::ONE, 1., 32.);
        let lights = [light.clone(), light];
        tiles.rebuild(view, 32, 16, &lights);
        for tile in 0..2 {
            assert!(
                matches!(tiles.tile_light_indices(tile,&lights),TileLightSlice::All(v) if v.len()==2)
            );
        }
        tiles.rebuild(view, 32, 16, &lights[..1]);
        assert_eq!(tiles.counts, [1, 1]);
        tiles.rebuild(view, 32, 16, &[]);
        assert_eq!(tiles.counts, [0, 0]);
    }

    /// The field shadows march is as far as the nearest blocked cell of all of them.
    #[test]
    fn the_distance_field_is_exact() {
        let (w, h, cell, range) = (37usize, 23usize, 2.0f32, 40.0f32);
        let blocked = |seed: usize| move |i: usize| (i * 7919 + seed * 104_729) % 97 == 0;
        let mut work = DistanceWork::default();
        let mut field = vec![0.0; w * h];
        for seed in 0..6 {
            // The last one has nothing in it.
            let solid = |i: usize| seed < 5 && blocked(seed)(i);
            distance_field(w, h, cell, range, solid, &mut work, &mut field);
            for (i, &found) in field.iter().enumerate() {
                let nearest = (0..w * h)
                    .filter(|&o| solid(o))
                    .map(|o| {
                        let across = (o % w).abs_diff(i % w) as f32;
                        across.hypot((o / w).abs_diff(i / w) as f32)
                    })
                    .fold(f32::MAX, f32::min);
                let expected = if nearest == 0.0 {
                    -1.0
                } else {
                    ((nearest - 0.5) * cell).min(range)
                };
                assert!((found - expected).abs() < 1e-3, "{seed} {i}: {found} {expected}");
            }
        }
    }
}
