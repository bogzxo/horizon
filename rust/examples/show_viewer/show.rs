//! The description of a show: which models lie where, the lights and the cameras. Metres, degrees, lumens and lux.

use std::path::Path;

use glam::{EulerRot, Quat, Vec3};
use horizon::core::Color;
use serde::Deserialize;

#[derive(Deserialize)]
pub struct Show {
    pub models: Vec<Model>,
    #[serde(default)]
    pub lamps: Vec<Lamp>,
    pub lights: Vec<Light>,
    pub cameras: Vec<Shot>,
}

#[derive(Deserialize)]
pub struct Model {
    /// Relative to the project.
    pub file: String,
    #[serde(default)]
    pub places: Vec<Place>,
    /// Each of its nodes becomes an entity, and each of its meshes is cooked once.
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
pub struct Place {
    pub at: Vec3,
    /// Around x, y and z, applied in the order z, x, y.
    #[serde(default)]
    pub turn: Vec3,
    #[serde(default = "one")]
    pub scale: f32,
}

fn one() -> f32 {
    1.0
}

fn daylight() -> f32 {
    6500.0
}

/// A lamp that shines to all sides.
#[derive(Deserialize)]
pub struct Lamp {
    pub at: Vec3,
    pub lumens: f32,
    pub kelvin: f32,
    pub radius: f32,
    pub range: f32,
}

/// The part of the light that changes with the hour.
#[derive(Deserialize)]
pub struct Light {
    pub name: String,
    /// Height over the horizon and the direction it comes from.
    pub sun: [f32; 2],
    pub sun_lux: f32,
    /// Light from everywhere, in cd/m².
    #[serde(default)]
    pub ambient: Vec3,
    /// 1 when the lamps are lit.
    #[serde(default)]
    pub lamps: f32,
    #[serde(default)]
    pub sun_shadows: bool,
    #[serde(default)]
    pub lamp_shadows: bool,
    /// The colour of light, in kelvin, that looks white.
    #[serde(default = "daylight")]
    pub white: f32,
}

#[derive(Deserialize)]
pub struct Shot {
    pub from: Vec3,
    pub to: Vec3,
    /// Vertical.
    pub fov: f32,
}

impl Show {
    pub fn read(project: &Path, file: &str) -> Result<Self, String> {
        let path = project.join(file);
        let failure = |e: &dyn std::fmt::Display| format!("{}: {e}", path.display());
        let text = std::fs::read_to_string(&path).map_err(|e| failure(&e))?;
        let show: Self = serde_json::from_str(&text).map_err(|e| failure(&e))?;
        if show.lights.is_empty() || show.cameras.is_empty() {
            return Err(failure(&"it needs a light and a camera"));
        }
        Ok(show)
    }
}

impl Place {
    pub const ORIGIN: Self = Self { at: Vec3::ZERO, turn: Vec3::ZERO, scale: 1.0 };

    pub fn rotation(&self) -> Quat {
        let turn = self.turn * std::f32::consts::PI / 180.0;
        Quat::from_euler(EulerRot::YXZ, turn.y, turn.x, turn.z)
    }
}

impl Lamp {
    /// What makes its [`color`](Self::color) as strong as its lumens, which are spread over the whole sphere.
    pub fn candela(&self) -> f32 {
        let color = self.color().linear();
        let bright = 0.2126 * color.r + 0.7152 * color.g + 0.0722 * color.b;
        self.lumens / (4.0 * std::f32::consts::PI * bright)
    }

    /// The colour of a glowing body, with its brightest channel at 1. After Tanner Helland's fit, which is good from
    /// 1,000 to 40,000 K.
    pub fn color(&self) -> Color {
        let t = self.kelvin / 100.0;
        let color = if t <= 66.0 {
            let blue = if t <= 19.0 { 0.0 } else { 138.517_73 * (t - 10.0).ln() - 305.044_8 };
            Vec3::new(255.0, 99.470_8 * t.ln() - 161.119_57, blue)
        } else {
            let red = 329.698_73 * (t - 60.0).powf(-0.133_204_76);
            Vec3::new(red, 288.122_17 * (t - 60.0).powf(-0.075_514_846), 255.0)
        };
        let color = (color / 255.0).clamp(Vec3::ZERO, Vec3::ONE);
        Color::rgb(color.x, color.y, color.z)
    }
}

impl Light {
    /// The way its rays go.
    pub fn direction(&self) -> Vec3 {
        let [(rise, flat), (east, south)] = self.sun.map(|angle| angle.to_radians().sin_cos());
        -Vec3::new(flat * east, rise, flat * south)
    }
}
