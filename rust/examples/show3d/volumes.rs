//! The boxes of light probes and of reflection probes of a show, for every program that draws one. They are the lists
//! `light_probes` and `boxes` in its file.

use glam::{Quat, Vec3};
use horizon::components3d::{LightProbeVolume3D, ReflectionProbe3D};
use horizon::render3d::{LightProbeVolume, ReflectionProbe};
use serde::Deserialize;

/// A box of light probes. With one of them in the show, all light that no lamp and no sun sends comes from the probes, and
/// outside of the boxes from the sky. The `ambient` of the show's lights then counts nowhere.
#[derive(Clone, Copy, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Volume {
    /// Its middle.
    pub at: Vec3,
    /// Degrees around the vertical.
    #[serde(default)]
    pub turn: f32,
    pub size: Vec3,
    /// Metres between two probes.
    pub spacing: f32,
    /// Metres outside of it over which it fades.
    pub blend: f32,
    /// Where boxes overlap, the one with the highest wins.
    #[serde(default)]
    pub priority: i32,
}

impl Volume {
    pub fn rotation(&self) -> Quat {
        Quat::from_rotation_y(self.turn.to_radians())
    }

    /// For a scene. Its place and rotation belong to the entity.
    pub fn component(&self) -> LightProbeVolume3D {
        LightProbeVolume3D { size: self.size, spacing: self.spacing, blend: self.blend, priority: self.priority }
    }

    /// For the renderer alone, which fades inside of the box. As the engine's `Extractor3D` makes it from the component.
    pub fn drawn(&self, entity: u32) -> LightProbeVolume {
        LightProbeVolume {
            entity,
            position: self.at,
            rotation: self.rotation(),
            half_extent: self.size * 0.5 + self.blend.max(0.05),
            spacing: self.spacing,
            blend: self.blend,
            priority: self.priority,
        }
    }
}

/// A box with a reflection probe in its middle: a picture of its own for what mirrors in it.
#[derive(Clone, Copy, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Mirrored {
    pub at: Vec3,
    pub half: Vec3,
    /// Degrees around the vertical.
    #[serde(default)]
    pub turn: f32,
    pub blend: f32,
    /// Where boxes overlap, the one with the highest wins.
    #[serde(default)]
    pub priority: i32,
}

impl Mirrored {
    pub fn rotation(&self) -> Quat {
        Quat::from_rotation_y(self.turn.to_radians())
    }

    /// For a scene. Its place and rotation belong to the entity.
    pub fn component(&self) -> ReflectionProbe3D {
        ReflectionProbe3D { size: self.half * 2.0, blend: self.blend, priority: self.priority, ..Default::default() }
    }

    /// For the renderer alone.
    pub fn drawn(&self, entity: u32) -> ReflectionProbe {
        ReflectionProbe {
            entity,
            position: self.at,
            rotation: self.rotation(),
            half_extent: self.half,
            blend: self.blend,
            priority: self.priority,
            always: false,
        }
    }
}
