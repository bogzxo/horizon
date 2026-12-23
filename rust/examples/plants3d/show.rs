//! `show_full.json` of the Bistro project: its models, lamps, lights, room and walk. The format is the one the
//! show programs of the full Bistro read. Only what the street scene needs is here.

use std::path::Path;

use glam::{Affine3A, EulerRot, Quat, Vec2, Vec3, vec2};
use horizon::render3d::nanite::gpu::{GpuLight, LIGHT_OMNI, LIGHT_SPOT};
use serde::Deserialize;

use crate::volumes::{Mirrored, Volume};

#[derive(Deserialize)]
pub struct Show {
    pub models: Vec<Model>,
    #[serde(default)]
    pub lamps: Vec<Lamp>,
    pub lights: Vec<Light>,
    pub room: Option<Room>,
    pub walk: Option<Walk>,
    /// Boxes of light probes. With them no light has an `ambient`.
    #[serde(default)]
    pub light_probes: Vec<Volume>,
    /// With a picture of their own for what mirrors in them.
    #[serde(default)]
    pub boxes: Vec<Mirrored>,
}

#[derive(Deserialize)]
pub struct Model {
    /// Relative to the project.
    pub file: String,
    #[serde(default)]
    pub places: Vec<Place>,
    #[serde(default)]
    pub parts: bool,
    #[serde(default)]
    pub light: Option<String>,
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

fn yes() -> bool {
    true
}

impl Place {
    pub fn transform(&self) -> Affine3A {
        let turn = self.turn * std::f32::consts::PI / 180.0;
        let rotation = Quat::from_euler(EulerRot::YXZ, turn.y, turn.x, turn.z);
        Affine3A::from_scale_rotation_translation(Vec3::splat(self.scale), rotation, self.at)
    }
}

#[derive(Deserialize)]
pub struct Lamp {
    pub at: Vec3,
    pub lumens: f32,
    pub kelvin: f32,
    pub radius: f32,
    pub range: f32,
    #[serde(default)]
    pub towards: Option<Vec3>,
    #[serde(default)]
    pub angle: f32,
    #[serde(default)]
    pub color: Option<Vec3>,
    #[serde(default = "yes")]
    pub shadows: bool,
    #[serde(default)]
    pub light: Option<String>,
}

#[derive(Deserialize)]
pub struct Light {
    pub name: String,
    pub sun: [f32; 2],
    pub sun_lux: f32,
    #[serde(default)]
    pub sky: f32,
    #[serde(default)]
    pub ambient: Vec3,
    #[serde(default)]
    pub lamps: f32,
    #[serde(default)]
    pub sun_shadows: bool,
    #[serde(default)]
    pub lamp_shadows: bool,
    #[serde(default = "daylight")]
    pub white: f32,
    #[serde(default)]
    pub ev: Option<f32>,
    #[serde(default)]
    pub outside: Option<Fill>,
}

fn daylight() -> f32 {
    6504.0
}

/// The light that surfaces get from everywhere, and the camera's exposure for it.
#[derive(Clone, Copy, Debug, Deserialize)]
pub struct Fill {
    pub ambient: Vec3,
    #[serde(default)]
    pub sky: f32,
    pub ev: f32,
}

impl Fill {
    /// Between two places, in doublings.
    pub fn towards(self, other: Self, share: f32) -> Self {
        if share <= 0.0 {
            return self;
        }
        if share >= 1.0 {
            return other;
        }
        let ambient = self.ambient.max(Vec3::splat(1e-4));
        let ratio = other.ambient.max(Vec3::splat(1e-4)) / ambient;
        let rising = ratio.element_product().powf((1.0 - share) / -3.0);
        Self {
            ambient: ambient * ratio.powf(share),
            sky: self.sky + (other.sky - self.sky) * share * rising.min(1.0),
            ev: self.ev + (other.ev - self.ev) * share,
        }
    }
}

/// The inside of a house, which is lit a thousand times less than the street.
#[derive(Deserialize)]
pub struct Room {
    pub floor: Vec<Vec2>,
    pub low: f32,
    pub high: f32,
    pub edge: f32,
}

impl Room {
    /// 0 in the room and 1 in the street.
    pub fn outside(&self, at: Vec3) -> f32 {
        let place = vec2(at.x, at.z);
        let (mut within, mut far) = (false, f32::MAX);
        for (at, a) in self.floor.iter().enumerate() {
            let b = self.floor[(at + 1) % self.floor.len()];
            let (side, to) = (b - *a, place - *a);
            let along = (to.dot(side) / side.length_squared().max(1e-12)).clamp(0.0, 1.0);
            far = far.min(to.distance(side * along));
            if (a.y > place.y) != (b.y > place.y) && place.x < a.x + (place.y - a.y) / (b.y - a.y) * side.x {
                within = !within;
            }
        }
        let flat = if within { 0.0 } else { far };
        let up = (self.low - at.y).max(at.y - self.high).max(0.0);
        let share = (flat.hypot(up) / self.edge.max(1e-3)).min(1.0);
        share * share * (3.0 - 2.0 * share)
    }
}

#[derive(Clone, Copy, Deserialize)]
pub struct Stop {
    pub at: Vec3,
    pub to: Vec3,
}

#[derive(Deserialize)]
pub struct Walk {
    pub stops: Vec<Stop>,
    pub fov: f32,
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
        let candela = self.lumens / (4.0 * std::f32::consts::PI);
        let color = self.color.map_or_else(|| warmth(self.kelvin), |c| c / luminance(c).max(1e-6));
        let cone = self.towards.map(|towards| {
            let outer = self.angle.clamp(1.0, 89.0);
            (towards.normalize_or(Vec3::NEG_Y), outer.to_radians().cos(), (outer * 0.6).to_radians().cos())
        });
        let (direction, cos_outer, cos_inner) = cone.unwrap_or((Vec3::ZERO, 0.0, 0.0));
        GpuLight {
            position: self.at.into(),
            range: self.range,
            color: (color * candela).into(),
            kind: if cone.is_some() { LIGHT_SPOT } else { LIGHT_OMNI },
            direction: direction.into(),
            cos_outer,
            cos_inner,
            source_radius: self.radius,
            ..bytemuck::Zeroable::zeroed()
        }
    }
}

fn luminance(color: Vec3) -> f32 {
    color.dot(Vec3::new(0.2126, 0.7152, 0.0722))
}

/// The colour of a glowing body in linear sRGB with a luminance of 1, after Tanner Helland's fit.
fn warmth(kelvin: f32) -> Vec3 {
    let t = kelvin / 100.0;
    let color = if t <= 66.0 {
        let blue = if t <= 19.0 { 0.0 } else { 138.517_73 * (t - 10.0).ln() - 305.044_8 };
        Vec3::new(255.0, 99.470_8 * t.ln() - 161.119_57, blue)
    } else {
        Vec3::new(329.698_73 * (t - 60.0).powf(-0.133_204_76), 288.122_17 * (t - 60.0).powf(-0.075_514_846), 255.0)
    };
    let linear = (color / 255.0).clamp(Vec3::ZERO, Vec3::ONE).powf(2.2);
    linear / luminance(linear)
}
