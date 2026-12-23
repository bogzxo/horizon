//! How a scene is rendered, as a component of the scene: which lighting it has, how the light is
//! traced, and what happens to the picture after it. Scenes author it as `RenderPipeline2D`,
//! scripts change it through `pipeline`, and [`Scene2D`](crate::Scene2D) reads it every frame.

use horizon_core::Color;
use horizon_graphics::ToneMap;
use horizon_lighting::{Lighting2D, LightingMode, PathTracing2D};
use horizon_scene::{Component, World};
use serde::{Deserialize, Serialize};

use crate::pipeline2d::ExposureParams;
use crate::presentation::{BloomParams2D, PostEffects2D};

/// A name without the case and the punctuation people write it with.
fn plain(name: &str) -> String {
    name.chars()
        .filter(char::is_ascii_alphanumeric)
        .map(|c| c.to_ascii_lowercase())
        .collect()
}

/// Which light the sprites of a scene are in.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[repr(u8)]
pub enum LightingMode2D {
    /// None: every sprite as it was drawn.
    Unlit = 0,
    /// Straight from the lamps, on flat surfaces, with shadows.
    Direct = 1,
    /// As direct, on what the normal, ORM and emissive maps say the surfaces are like.
    #[default]
    Pbr = 2,
    /// As PBR, with the light that walls and whatever glows throw on traced along rays.
    PathTraced = 3,
}

impl LightingMode2D {
    pub const ALL: [Self; 4] = [Self::Unlit, Self::Direct, Self::Pbr, Self::PathTraced];
    pub const NAMES: &'static [&'static str] = &["unlit", "direct", "pbr", "pathtraced"];

    /// The mode of a name, in any case and with any punctuation.
    pub fn parse(name: &str) -> Option<Self> {
        Some(match plain(name).as_str() {
            "unlit" | "none" | "off" => Self::Unlit,
            "direct" | "direct2d" => Self::Direct,
            "pbr" | "2dpbr" | "pbr2d" => Self::Pbr,
            "pathtraced" | "pathtracedpbr" | "pathtracing" | "gi" => Self::PathTraced,
            _ => return None,
        })
    }
}

/// A named set of [`PipelineSettings2D`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[repr(u8)]
pub enum PipelinePreset2D {
    Unlit = 0,
    Direct = 1,
    #[default]
    Pbr = 2,
    PathTraced = 3,
    /// Path traced with twice the bounces, a wide bloom and the ACES film curve.
    Cinematic = 4,
}

impl PipelinePreset2D {
    pub const ALL: [Self; 5] = [
        Self::Unlit,
        Self::Direct,
        Self::Pbr,
        Self::PathTraced,
        Self::Cinematic,
    ];
    pub const NAMES: &'static [&'static str] =
        &["unlit", "direct", "pbr", "pathtraced", "cinematic"];
    /// Names a script may use besides [`NAMES`](Self::NAMES).
    pub const ALIASES: &'static [(&'static str, Self)] = &[
        ("arcade", Self::Unlit),
        ("direct2d", Self::Direct),
        ("2d_pbr", Self::Pbr),
        ("path_traced", Self::PathTraced),
        ("pathtraced_pbr", Self::PathTraced),
        ("path_traced_pbr", Self::PathTraced),
    ];

    /// The preset of a name, in any case and with any punctuation.
    pub fn parse(name: &str) -> Option<Self> {
        let name = plain(name);
        let own = Self::NAMES.iter().copied().zip(Self::ALL);
        own.chain(Self::ALIASES.iter().copied())
            .find(|(known, _)| plain(known) == name)
            .map(|(_, preset)| preset)
    }

    pub fn name(self) -> &'static str {
        Self::NAMES[self as usize]
    }
}

/// The settings of the 2D render pipeline that belong to a scene, authored as
/// `RenderPipeline2D`. The first enabled one in the world counts.
///
/// A [preset](Self::apply_preset) picks the technique: the lighting mode, the shadows, the rays,
/// the bloom and the film curve. The mood of the scene stays its own: the ambient light, the
/// softness of its shadows and the exposure.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PipelineSettings2D {
    /// The preset that was applied last. Every other setting may have been changed since.
    pub preset: PipelinePreset2D,
    pub lighting_mode: LightingMode2D,
    /// The light that is everywhere, its colour times its intensity.
    pub ambient: Color,
    pub ambient_intensity: f32,
    /// Whether anything casts a shadow.
    pub shadows: bool,
    /// How much bigger every lamp is for its shadows, in world units.
    pub shadow_softness: f32,
    /// Rays that leave a point at the finest grid: 4, 16 or 64.
    pub gi_rays: u32,
    /// How often traced light is thrown back before it is lost.
    pub gi_bounces: u32,
    /// How much the traced light counts.
    pub gi_intensity: f32,
    /// How big the traced picture is against the lit one, 0.1 to 1.
    pub gi_scale: f32,
    pub bloom: bool,
    pub bloom_intensity: f32,
    pub bloom_threshold: f32,
    pub tone_map: ToneMap,
    /// What the light is multiplied by before the film curve.
    pub exposure: f32,
}

impl Component for PipelineSettings2D {
    fn stays_as_it_is(&self) -> bool {
        true
    }
}

impl Default for PipelineSettings2D {
    fn default() -> Self {
        Self::preset(PipelinePreset2D::default())
    }
}

impl PipelineSettings2D {
    pub fn preset(preset: PipelinePreset2D) -> Self {
        let mut settings = Self {
            preset,
            lighting_mode: LightingMode2D::Unlit,
            ambient: Color::WHITE,
            ambient_intensity: 0.25,
            shadows: true,
            shadow_softness: 0.0,
            gi_rays: 4,
            gi_bounces: 4,
            gi_intensity: 1.0,
            gi_scale: 0.5,
            bloom: false,
            bloom_intensity: 0.35,
            bloom_threshold: 0.8,
            tone_map: ToneMap::None,
            exposure: 1.0,
        };
        settings.apply_preset(preset);
        settings
    }

    /// Switches to the technique of `preset`, see the type for what it leaves alone.
    pub fn apply_preset(&mut self, preset: PipelinePreset2D) {
        use PipelinePreset2D as P;
        let traced = matches!(preset, P::PathTraced | P::Cinematic);
        self.preset = preset;
        self.lighting_mode = match preset {
            P::Unlit => LightingMode2D::Unlit,
            P::Direct => LightingMode2D::Direct,
            P::Pbr => LightingMode2D::Pbr,
            P::PathTraced | P::Cinematic => LightingMode2D::PathTraced,
        };
        self.shadows = true;
        self.gi_rays = 4;
        self.gi_bounces = if preset == P::Cinematic { 8 } else { 4 };
        self.gi_intensity = 1.0;
        self.gi_scale = 0.5;
        self.bloom = traced;
        (self.bloom_intensity, self.bloom_threshold) = match preset {
            P::Cinematic => (0.6, 0.65),
            _ => (0.35, 0.8),
        };
        self.tone_map = if preset == P::Cinematic {
            ToneMap::Aces
        } else {
            ToneMap::None
        };
    }

    /// The settings that count in `world`.
    pub fn active(world: &World) -> Option<&Self> {
        world
            .iter()
            .filter(|(id, _)| world.hierarchy_enabled(*id))
            .find_map(|(_, entity)| {
                entity
                    .component_infos()
                    .filter(|info| info.enabled)
                    .find_map(|info| world.component::<Self>(info.id))
            })
    }

    /// Puts the settings on the lighting of a frame, which already has its lamps. `false` when
    /// the frame is to have no lighting at all.
    pub fn light(&self, lighting: &mut Lighting2D) -> bool {
        if self.lighting_mode == LightingMode2D::Unlit {
            return false;
        }
        let ambient = [self.ambient.r, self.ambient.g, self.ambient.b];
        lighting.ambient = glam::Vec3::from_array(ambient) * finite(self.ambient_intensity, 0.25);
        lighting.shadow_softness = finite(self.shadow_softness, 0.0);
        lighting.fine_shadows = true;
        lighting.surface_maps = self.lighting_mode != LightingMode2D::Direct;
        lighting.mode = if self.lighting_mode == LightingMode2D::PathTraced {
            LightingMode::PathTraced
        } else {
            LightingMode::Direct
        };
        lighting.path_tracing = PathTracing2D {
            rays: self.gi_rays,
            bounces: self.gi_bounces,
            strength: finite(self.gi_intensity, 1.0),
            scale: finite(self.gi_scale, 0.5),
            sprites_block: self.shadows,
            ..lighting.path_tracing
        };
        if !self.shadows {
            for light in &mut lighting.lights {
                light.cast_shadows = false;
            }
        }
        lighting.exposure = finite(self.exposure, 1.0);
        lighting.tone_map = self.tone_map;
        true
    }

    /// Puts what happens to the picture after the lighting on the effects of a frame. A frame
    /// that is not lit is exposed there, a lit one is as it is lit.
    pub fn post(&self, post: &mut PostEffects2D) {
        post.bloom = self.bloom.then(|| {
            BloomParams2D::new(
                finite(self.bloom_threshold, 0.8),
                finite(self.bloom_intensity, 0.35),
            )
        });
        let plain = self.tone_map == ToneMap::None && self.exposure == 1.0;
        post.exposure = (self.lighting_mode == LightingMode2D::Unlit && !plain).then(|| {
            ExposureParams {
                enabled: true,
                exposure: finite(self.exposure, 1.0),
                tone_map: self.tone_map,
                ..ExposureParams::identity()
            }
        });
    }
}

fn finite(value: f32, fallback: f32) -> f32 {
    if value.is_finite() {
        value.max(0.0)
    } else {
        fallback
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn presets_go_by_every_spelling() {
        for (name, preset) in PipelinePreset2D::NAMES.iter().zip(PipelinePreset2D::ALL) {
            assert_eq!(PipelinePreset2D::parse(name), Some(preset));
            assert_eq!(preset.name(), *name);
        }
        for name in ["pathtraced_pbr", "Path-Traced PBR", "PathTraced"] {
            assert_eq!(PipelinePreset2D::parse(name), Some(PipelinePreset2D::PathTraced));
        }
        assert_eq!(PipelinePreset2D::parse("arcade"), Some(PipelinePreset2D::Unlit));
        assert_eq!(PipelinePreset2D::parse("lit"), None);
    }

    #[test]
    fn a_preset_keeps_the_mood_of_the_scene() {
        let mut settings = PipelineSettings2D {
            ambient: Color::rgba(0.1, 0.2, 0.6, 1.0),
            ambient_intensity: 0.5,
            shadow_softness: 7.0,
            exposure: 1.4,
            ..PipelineSettings2D::default()
        };
        settings.apply_preset(PipelinePreset2D::Cinematic);
        assert_eq!(settings.lighting_mode, LightingMode2D::PathTraced);
        assert!(settings.bloom && settings.tone_map == ToneMap::Aces);
        settings.apply_preset(PipelinePreset2D::Direct);
        assert!(!settings.bloom && settings.tone_map == ToneMap::None);
        assert_eq!(settings.ambient_intensity, 0.5);
        assert_eq!(settings.shadow_softness, 7.0);
        assert_eq!(settings.exposure, 1.4);

        let mut lighting = Lighting2D::default();
        lighting.add_light(Default::default());
        assert!(settings.light(&mut lighting));
        assert!(!lighting.surface_maps && lighting.mode == LightingMode::Direct);
        assert!((lighting.ambient - glam::Vec3::new(0.05, 0.1, 0.3)).length() < 1e-6);
        settings.shadows = false;
        settings.light(&mut lighting);
        assert!(!lighting.lights[0].cast_shadows);
        settings.apply_preset(PipelinePreset2D::Unlit);
        assert!(!settings.light(&mut lighting));
        // Without the lighting the exposure is an effect of its own.
        let mut post = PostEffects2D::default();
        settings.post(&mut post);
        assert_eq!(post.exposure.unwrap().exposure, 1.4);
        assert!(post.bloom.is_none());
    }
}
