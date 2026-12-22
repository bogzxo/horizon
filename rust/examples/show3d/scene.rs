//! `show.json`: which models lie where, the lights, and the cameras. Metres, degrees, lumens and lux.

use std::path::Path;

use glam::{Affine3A, EulerRot, Quat, Vec3};
use horizon::render3d::nanite::gpu::*;
use horizon::render3d::{Camera, GiMode, Projection3D, Settings3D, View3D};
use serde::Deserialize;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Show {
    pub models: Vec<Model>,
    #[serde(default)]
    pub lamps: Vec<Lamp>,
    pub lights: Vec<Light>,
    pub cameras: Vec<Shot>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Model {
    /// Relative to the project.
    pub file: String,
    #[serde(default)]
    pub places: Vec<Place>,
    /// Each of its nodes becomes an instance, and each of its meshes is cooked once.
    #[serde(default)]
    pub parts: bool,
    /// The name of the light it belongs to. Without one it is always there.
    #[serde(default)]
    pub light: Option<String>,
    /// It surrounds the scene and lets the sun through.
    #[serde(default)]
    pub backdrop: bool,
}

#[derive(Clone, Copy, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Place {
    pub at: Vec3,
    /// Around x, y and z, applied in the order z, x, y as everywhere in Horizon.
    #[serde(default)]
    pub turn: Vec3,
    #[serde(default = "one")]
    pub scale: f32,
}

fn one() -> f32 {
    1.0
}

/// The white of sRGB.
fn daylight() -> f32 {
    6504.0
}

impl Place {
    pub const ORIGIN: Self = Self { at: Vec3::ZERO, turn: Vec3::ZERO, scale: 1.0 };

    pub fn transform(&self) -> Affine3A {
        Affine3A::from_scale_rotation_translation(Vec3::splat(self.scale), self.rotation(), self.at)
    }

    fn rotation(&self) -> Quat {
        let turn = self.turn * std::f32::consts::PI / 180.0;
        Quat::from_euler(EulerRot::YXZ, turn.y, turn.x, turn.z)
    }
}

/// A lamp that shines to all sides.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Lamp {
    pub at: Vec3,
    pub lumens: f32,
    pub kelvin: f32,
    /// Of the glowing part, in metres.
    pub radius: f32,
    pub range: f32,
}

/// The part of the light that changes with the hour.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Light {
    pub name: String,
    /// Height over the horizon and direction it comes from.
    pub sun: [f32; 2],
    /// Without the air in front of it. The atmosphere takes its part.
    pub sun_lux: f32,
    /// Share of the light of the sky that reaches surfaces. 0 leaves only `ambient`.
    #[serde(default)]
    pub sky: f32,
    /// Light from everywhere, in cd/m². It stands in for bounces and for the sky as seen through the windows.
    #[serde(default)]
    pub ambient: Vec3,
    /// 1 when the lamps are lit.
    #[serde(default)]
    pub lamps: f32,
    #[serde(default)]
    pub sun_shadows: bool,
    #[serde(default)]
    pub lamp_shadows: bool,
    /// The colour of light, in kelvin, that the picture shows as white.
    #[serde(default = "daylight")]
    pub white: f32,
    /// EV at ISO 100. Without one it is measured.
    #[serde(default)]
    pub ev: Option<f32>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Shot {
    pub name: String,
    pub from: Vec3,
    pub to: Vec3,
    /// Vertical.
    pub fov: f32,
    /// Added to the light's EV.
    #[serde(default)]
    pub ev: f32,
}

impl Show {
    pub fn read(path: &Path) -> Result<Self, String> {
        let failure = |e: &dyn std::fmt::Display| format!("{}: {e}", path.display());
        let text = std::fs::read_to_string(path).map_err(|e| failure(&e))?;
        serde_json::from_str(&text).map_err(|e| failure(&e))
    }
}

impl Lamp {
    pub fn gpu(&self) -> GpuLight {
        // A lumen spread over the whole sphere.
        let candela = self.lumens / (4.0 * std::f32::consts::PI);
        GpuLight {
            position: self.at.into(),
            range: self.range,
            color: (warmth(self.kelvin) * candela).into(),
            kind: LIGHT_OMNI,
            source_radius: self.radius,
            ..bytemuck::Zeroable::zeroed()
        }
    }
}

/// The colour of a glowing body in linear sRGB, with a luminance of 1. After Tanner Helland's fit, which is in
/// display values and good from 1,000 to 40,000 K.
pub fn warmth(kelvin: f32) -> Vec3 {
    let t = kelvin / 100.0;
    let color = if t <= 66.0 {
        let blue = if t <= 19.0 { 0.0 } else { 138.517_73 * (t - 10.0).ln() - 305.044_8 };
        Vec3::new(255.0, 99.470_8 * t.ln() - 161.119_57, blue)
    } else {
        Vec3::new(329.698_73 * (t - 60.0).powf(-0.133_204_76), 288.122_17 * (t - 60.0).powf(-0.075_514_846), 255.0)
    };
    let linear = (color / 255.0).clamp(Vec3::ZERO, Vec3::ONE).powf(2.2);
    linear / linear.dot(Vec3::new(0.2126, 0.7152, 0.0722))
}

impl Light {
    pub fn environment(&self) -> GpuEnvironment {
        let [height, turn] = self.sun.map(|angle| angle.to_radians().sin_cos());
        GpuEnvironment {
            sun_direction: [-height.1 * turn.0, -height.0, -height.1 * turn.1],
            sun_cos_radius: 0.265f32.to_radians().cos(),
            sun_color: [self.sun_lux; 3],
            sky_intensity: 1.0,
            ambient: self.ambient.into(),
            gi_intensity: self.sky,
            gi_mode: if self.sky > 0.0 { GiMode::Sky } else { GiMode::Off } as u32,
            flags: SKY_ATMOSPHERE | if self.sun_shadows { SUN_SHADOWS } else { 0 },
            tone_map: TONE_AGX,
            ..Default::default()
        }
    }

    /// What a camera set to this white multiplies the three channels with. Grey in such light becomes grey.
    pub fn balance(&self) -> Vec3 {
        warmth(daylight()) / warmth(self.white)
    }

    /// What turns cd/m² into the numbers a tone map takes, by the saturation based speed of ISO 12232.
    pub fn exposure(&self, camera: &Shot) -> Option<f32> {
        self.ev.map(|ev| 1.0 / (1.2 * (ev + camera.ev).exp2()))
    }
}

impl Shot {
    pub fn view(&self, extent: [u32; 2]) -> View3D {
        let d = self.to - self.from;
        let rotation = Quat::from_rotation_y((-d.x).atan2(-d.z)) * Quat::from_rotation_x(d.y.atan2(d.x.hypot(d.z)));
        let camera = Camera {
            position: self.from,
            rotation,
            projection: Projection3D::Perspective { fov: self.fov },
            near: 0.05,
        };
        let settings = Settings3D {
            gi: GiMode::Sky,
            geometry_heap_bytes: 512 << 20,
            // Sixteen lamps shine to all sides, and each has six maps.
            shadow_pool: [8192, 8192],
            ..Settings3D::default()
        };
        View3D { extent, camera, previous: camera, cut: false, settings, ..View3D::default() }
    }
}
