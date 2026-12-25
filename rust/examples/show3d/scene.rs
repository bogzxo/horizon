//! `show.json`: which models lie where, the lights, and the cameras. Metres, degrees, lumens and lux.

use std::path::Path;

use glam::{Affine3A, EulerRot, Quat, Vec2, Vec3};
use horizon::render3d::nanite::PlantKind;
use horizon::render3d::nanite::gpu::*;
use horizon::render3d::{Camera, GiMode, Projection3D, Settings3D, View3D};
use serde::Deserialize;

use crate::volumes::{Mirrored, Volume};
use crate::walk::{Fill, Room, Walk};
use crate::waters::Lake;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Show {
    pub models: Vec<Model>,
    #[serde(default)]
    pub lamps: Vec<Lamp>,
    pub lights: Vec<Light>,
    pub cameras: Vec<Shot>,
    /// Without one the light of the room is everywhere.
    #[serde(default)]
    pub room: Option<Room>,
    #[serde(default)]
    pub walk: Option<Walk>,
    #[serde(default)]
    pub grass: Vec<Land>,
    /// Where it blows to along x and z, and how strong it is, from 0 to 1.
    #[serde(default)]
    pub wind: [f32; 3],
    /// With a picture of their own for what mirrors in them.
    #[serde(default)]
    pub boxes: Vec<Mirrored>,
    /// Boxes of light probes. With them no light has an `ambient`.
    #[serde(default)]
    pub light_probes: Vec<Volume>,
    #[serde(default)]
    pub waters: Vec<Lake>,
}

/// Land with grass on it.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Land {
    /// The samples of a `GrassField` as little-endian words, relative to the project.
    pub file: String,
    pub origin: Vec2,
    pub spacing: f32,
    pub size: [u32; 2],
    pub low: f32,
    pub range: f32,
    /// How many of its blades are broad leaves close to the ground. A field in a scene of a game has 0.375 if it says nothing.
    #[serde(default)]
    pub leaves: f32,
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
    /// `Grass`, `Bush` or `Tree` if it sways in the wind. Its Y axis has to point up from the ground.
    #[serde(default)]
    pub plant: Option<PlantKind>,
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

fn yes() -> bool {
    true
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

/// A lamp that shines to all sides, or into a cone.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Lamp {
    pub at: Vec3,
    pub lumens: f32,
    pub kelvin: f32,
    /// Of the glowing part, in metres.
    pub radius: f32,
    pub range: f32,
    /// The middle of the cone. Without one there is none.
    #[serde(default)]
    pub towards: Option<Vec3>,
    /// From the middle of the cone to its edge.
    #[serde(default)]
    pub angle: f32,
    /// The colour of its glass in linear sRGB, instead of its `kelvin`.
    #[serde(default)]
    pub color: Option<Vec3>,
    #[serde(default = "yes")]
    pub shadows: bool,
    /// The name of the light it is lit in. Without one it is lit in all of them.
    #[serde(default)]
    pub light: Option<String>,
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
    /// Density of the fog, a part a metre, the height in metres up to which it is that dense, and how fast it thins out above.
    /// Without it there is none.
    #[serde(default)]
    pub fog: [f32; 3],
    /// The colour of light, in kelvin, that the picture shows as white.
    #[serde(default = "daylight")]
    pub white: f32,
    /// EV at ISO 100. Without one it is measured.
    #[serde(default)]
    pub ev: Option<f32>,
    /// Outside the room, instead of `ambient`, `sky` and `ev`.
    #[serde(default)]
    pub outside: Option<Fill>,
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
        // A lumen spread over the whole sphere, and in a cone as bright as that. What a shade takes is lost.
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
    linear / luminance(linear)
}

impl Light {
    /// What surfaces get from everywhere when the eye is at a place, and the EV there. NaN stands for one to measure.
    pub fn fill(&self, room: Option<&Room>, eye: Vec3) -> Fill {
        // Light probes know how much of the sky reaches each place.
        let sky = if room.is_some_and(|room| room.probes.is_some()) { 1.0 } else { self.sky };
        let inside = Fill { ambient: self.ambient, sky, ev: self.ev.unwrap_or(f32::NAN) };
        match (room, self.outside) {
            (Some(room), Some(outside)) => inside.towards(outside, room.outside(eye)),
            _ => inside,
        }
    }

    pub fn environment(&self, fill: Fill) -> GpuEnvironment {
        let [height, turn] = self.sun.map(|angle| angle.to_radians().sin_cos());
        GpuEnvironment {
            sun_direction: [-height.1 * turn.0, -height.0, -height.1 * turn.1],
            sun_cos_radius: 0.265f32.to_radians().cos(),
            sun_color: [self.sun_lux; 3],
            sky_intensity: 1.0,
            ambient: fill.ambient.into(),
            gi_intensity: fill.sky,
            gi_mode: if fill.sky > 0.0 { GiMode::Probes } else { GiMode::Off } as u32,
            flags: SKY_ATMOSPHERE | if self.sun_shadows { SUN_SHADOWS } else { 0 },
            tone_map: TONE_AGX,
            fog_density: self.fog[0],
            fog_height: self.fog[1],
            fog_falloff: self.fog[2],
            fog_anisotropy: 0.6,
            fog_color: [1.0; 3],
            ..Default::default()
        }
    }

    /// What a camera set to this white multiplies the three channels with. Grey in such light becomes grey.
    pub fn balance(&self) -> Vec3 {
        warmth(daylight()) / warmth(self.white)
    }
}

/// What turns cd/m² into the numbers a tone map takes, by the saturation based speed of ISO 12232.
pub fn exposure(ev: f32) -> Option<f32> {
    ev.is_finite().then(|| 1.0 / (1.2 * ev.exp2()))
}

impl Shot {
    pub fn view(&self, extent: [u32; 2]) -> View3D {
        view(self.from, self.to, self.fov, extent)
    }
}

/// The preset that `HORIZON_PRESET` names, and that name. It counts as a whole, with its budget and its memory, as a game gets it,
/// and without a name it is the one that games begin with.
pub fn preset() -> Result<(String, Settings3D), String> {
    let name = std::env::var("HORIZON_PRESET").unwrap_or_else(|_| "balanced".into());
    let settings = match name.as_str() {
        "low" => Settings3D::low(),
        "balanced" => Settings3D::balanced(),
        "high" => Settings3D::high(),
        // Everything stays as sharp as asked for, for comparing shapes with one another. No game draws like this.
        "sharp" => Settings3D {
            geometry_heap_bytes: 512 << 20,
            // Sixteen lamps shine to all sides, and each has six maps.
            shadow_pool: [8192, 8192],
            ..Settings3D::default()
        },
        _ => return Err(format!("there is no preset {name}, only low, balanced, high and sharp")),
    };
    Ok((name, settings))
}

pub fn view(from: Vec3, to: Vec3, fov: f32, extent: [u32; 2]) -> View3D {
    let d = to - from;
    let rotation = Quat::from_rotation_y((-d.x).atan2(-d.z)) * Quat::from_rotation_x(d.y.atan2(d.x.hypot(d.z)));
    let camera = Camera { position: from, rotation, projection: Projection3D::Perspective { fov }, near: 0.05 };
    let (_, mut settings) = preset().unwrap_or_else(|told| panic!("{told}"));
    // POOL=4096x4096 compares shadow atlases with one another.
    if let Some(pool) = std::env::var("POOL").ok().and_then(|pool| {
        let (width, height) = pool.split_once('x')?;
        Some([width.parse().ok()?, height.parse().ok()?])
    }) {
        settings.shadow_pool = pool;
    }
    let seconds = Some(1.0 / 60.0);
    View3D { extent, camera, previous: camera, cut: false, seconds, settings, ..View3D::default() }
}
