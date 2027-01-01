//! The material texture of the C# G-buffer and what the lighting reads from it: how shiny a pixel
//! is, and whether it is a sprite that blocks light.
//!
//! C# (`common/gbuffer.slang`, `renderer2d/deferred.slang`, `spritebatch/sprites.slang`) has a
//! third attachment, `material`:
//!
//! | channel | meaning |
//! | --- | --- |
//! | r | how shiny it is (`writeFlat` 0, sprites 0), times `uSpecularIntensity` it is the `shine` of `directLight` |
//! | g | above a half: a sprite that blocks light, written as `max(coverage, 0.4)`. At or below: not a receiver that blocks, a flat pixel writes `packOcclusion(1) = 0.4` |
//! | b | how much it lights what is around it. Reserved here, the 2D lighting does not read it |
//! | a | how much of the pixel the fragment covers |
//!
//! The Rust renderer takes the same texture as the last argument of
//! [`RendererLight2D::render_with_material`](crate::RendererLight2D::render_with_material), linear
//! `Rgba8Unorm`, cleared to [`MATERIAL_CLEAR`]. The baked openness the C# packs below the half of
//! the green stays on the surface texture here (`render_with_surface`, as before), so the green
//! holds the receiver and nothing else.

use glam::{Vec2, Vec3};

/// The format of the material texture. Linear: the channels are numbers, not colours.
pub const MATERIAL_FORMAT: horizon_gpu::TextureFormat = horizon_gpu::TextureFormat::Rgba8Unorm;

/// What the material texture is cleared to: not shiny, open (`packOcclusion(1.0)`), nothing
/// that lights its surroundings, fully covered.
pub const MATERIAL_CLEAR: [f32; 4] = [0.0, 0.4, 0.0, 1.0];

/// The same as a `horizon_gpu::Color`, for the clear of a render pass.
pub const MATERIAL_CLEAR_COLOR: horizon_gpu::Color = horizon_gpu::Color {
    r: 0.0,
    g: 0.4,
    b: 0.0,
    a: 1.0,
};

/// `OCCLUSION_SCALE` of `gbuffer.slang`: what the green of a pixel that does not block light
/// says when it is wide open, and the least a pixel that does block light writes.
pub const OPEN_GREEN: f32 = 0.4;

/// The green above which a pixel is a sprite that blocks light.
pub const RECEIVER_THRESHOLD: f32 = 0.5;

/// Whether a pixel whose material green is `green` is a sprite that blocks light (C# `green
/// <= 0.5` is a floor, above that a sprite).
pub fn is_sprite_receiver(green: f32) -> bool {
    green > RECEIVER_THRESHOLD
}

/// What a sprite that casts shadows writes into the green for a fragment that covers `coverage`
/// of its pixel (`sprites.slang`: `max(result.a, packOcclusion(1.0))`). A sprite that does not
/// write [`OPEN_GREEN`], like everything flat.
pub fn sprite_green(coverage: f32, blocks_light: bool) -> f32 {
    if blocks_light {
        coverage.max(OPEN_GREEN)
    } else {
        OPEN_GREEN
    }
}

/// How the highlights of shiny pixels look (`DeferredRenderer2D.Shininess` and
/// `SpecularIntensity`). Held by the renderer, set with
/// [`RendererLight2D::set_specular`](crate::RendererLight2D::set_specular).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SpecularOptions {
    /// The power of the highlight, higher is a tighter spot. At least 1 is used. C# default 24.
    pub shininess: f32,
    /// How bright the highlights are, the red of the material is multiplied by it. At least 0
    /// is used. C# default 1.
    pub intensity: f32,
}

impl Default for SpecularOptions {
    fn default() -> Self {
        Self {
            shininess: 24.0,
            intensity: 1.0,
        }
    }
}

impl SpecularOptions {
    /// The values the shader gets: `max(shininess, 1)` and `max(intensity, 0)`.
    pub fn clamped(self) -> Self {
        Self {
            shininess: if self.shininess.is_finite() {
                self.shininess.max(1.0)
            } else {
                24.0
            },
            intensity: if self.intensity.is_finite() {
                self.intensity.max(0.0)
            } else {
                1.0
            },
        }
    }

    /// The `shine` of `directLight` for a pixel whose material red is `red`.
    pub fn shine(self, red: f32) -> f32 {
        red * self.clamped().intensity
    }
}

/// The highlight one light puts on a pixel, C# `directLight`:
///
/// ```text
/// direction = normalize(float3(toLight, light.height))
/// halfway   = normalize(direction + float3(0, 0, 1))
/// highlight = light.color * (reach * shine * pow(max(dot(normal, halfway), 0), shininess))
/// ```
///
/// `reach` is what arrives of the light, brightness over the distance, the cone and the shadow,
/// before the surface has its say. `to_light` is where the light is seen from in world units
/// (for a directional light far off along its rays). A pixel that is not shiny has none, and the
/// result is not multiplied by the surface or by the ambient occlusion, as in C#.
pub fn highlight(
    color: Vec3,
    reach: f32,
    shine: f32,
    shininess: f32,
    normal: Vec3,
    to_light: Vec2,
    light_height: f32,
) -> Vec3 {
    if shine <= 0.0 || reach <= 0.0 {
        return Vec3::ZERO;
    }
    let raw = Vec3::new(to_light.x, to_light.y, light_height);
    let direction = if raw.length() < 1e-4 {
        Vec3::Z
    } else {
        raw.normalize()
    };
    let halfway = (direction + Vec3::Z).normalize();
    color * (reach * shine * normal.dot(halfway).max(0.0).powf(shininess.max(1.0)))
}

/// C# `smoothstep(edge0, edge1, x)` (HLSL): 0 below `edge0`, 1 above `edge1`, the cubic between.
pub fn smoothstep(edge0: f32, edge1: f32, x: f32) -> f32 {
    let t = ((x - edge0) / (edge1 - edge0)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// How much more or less of a light a surface catches than a flat one, C# `directLight`:
/// `hasNormal ? clamp(dot(normal, direction) / max(direction.z, 0.05), 0, 2) : 1`, with
/// `direction = normalize(float3(toLight, lightHeight))` and a pixel having a normal when the
/// part of it that is not facing the viewer is over 0.05 (`surfaceNormal`, `dot(xy, xy) > 0.0025`).
/// A flat pixel (`None`, or a normal straight at the viewer) catches exactly what the light
/// reaches, whatever the height of the light.
pub fn surface_facing(normal: Option<Vec3>, to_light: Vec2, light_height: f32) -> f32 {
    let Some(normal) = normal else {
        return 1.0;
    };
    if normal.truncate().length_squared() <= 0.0025 {
        return 1.0;
    }
    let raw = Vec3::new(to_light.x, to_light.y, light_height);
    let direction = if raw.length_squared() < 1e-8 {
        Vec3::Z
    } else {
        raw.normalize()
    };
    (normal.dot(direction) / direction.z.max(0.05)).clamp(0.0, 2.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn receiver_is_the_c_sharp_threshold() {
        assert!(!is_sprite_receiver(0.0));
        assert!(!is_sprite_receiver(0.4));
        assert!(!is_sprite_receiver(0.5));
        assert!(is_sprite_receiver(0.5001));
        assert!(is_sprite_receiver(1.0));
    }

    #[test]
    fn a_caster_writes_at_least_open() {
        assert_eq!(sprite_green(0.2, true), OPEN_GREEN);
        assert_eq!(sprite_green(1.0, true), 1.0);
        assert_eq!(sprite_green(1.0, false), OPEN_GREEN);
        assert!(!is_sprite_receiver(sprite_green(0.2, true)));
        assert!(is_sprite_receiver(sprite_green(0.9, true)));
    }

    #[test]
    fn a_light_straight_above_a_flat_pixel_peaks() {
        // toLight = 0, height 1: the light is over the pixel, halfway is straight at the viewer.
        let h = highlight(Vec3::ONE, 1.0, 1.0, 24.0, Vec3::Z, Vec2::ZERO, 1.0);
        assert!((h.x - 1.0).abs() < 1e-5);
    }

    #[test]
    fn not_shiny_has_no_highlight() {
        assert_eq!(
            highlight(Vec3::ONE, 1.0, 0.0, 24.0, Vec3::Z, Vec2::ZERO, 1.0),
            Vec3::ZERO
        );
    }
}
