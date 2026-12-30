//! [`EnvironmentVolume3D`]: fog, exposure, bloom and color grading that count in one place alone, as in a cave or a cellar.
//!
//! What it sets is a preset, the same file that a scene can go over to, and what lies between the preset and the scene
//! follows the same rule for every field, [`between`]. A volume belongs to what somebody sees: the renderer asks for each
//! view what is around its camera. Wind and weather are the same everywhere, because physics and plants know nothing of a camera.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use glam::{Affine3, Vec2, Vec3, Vec3Swizzles};
use serde::{Deserialize, Serialize};

use super::{AssetPath, Environment3D, FieldSet3D, LookFiles3D, between, eased, registry};
use crate::assets2d::ComponentType;
use crate::hidl::Value;
use crate::physics3d::{Collider3D, ColliderShape3D};
use crate::render3d::Look3D;
use crate::scene::Entity;

/// The groups of a preset that count in a volume.
const GROUPS: [&str; 4] = ["fog", "exposure", "bloom", "grading"];

thread_local! {
    /// The fields of the environment by their names, for whoever has one without a world around it.
    static FIELDS: ComponentType<Environment3D> = registry::environment();
}

/// A place with fog, exposure, bloom and color grading of its own. Its shape is that of the `Collider3D` beside it: a box, a
/// sphere, a capsule or a cylinder.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct EnvironmentVolume3D {
    /// The preset that counts in there, such as `environments/cave.environment.hor`: what it says about fog, exposure, bloom and
    /// color grading. Sky, weather and time are the same everywhere.
    pub preset: AssetPath,
    /// Metres outside of the shape over which it fades in.
    pub blend: f32,
    /// One with a higher number lies over the others. Those with the same number share the place where they overlap.
    pub priority: i32,
    /// How much of the preset counts, from 0 to 1.
    pub intensity: f32,
}

impl Default for EnvironmentVolume3D {
    fn default() -> Self {
        Self { preset: AssetPath::default(), blend: 2.0, priority: 0, intensity: 1.0 }
    }
}

impl EnvironmentVolume3D {
    /// Whether this field of a preset counts in a volume, `fog.density` for one.
    pub fn can_set(field: &str) -> bool {
        field.split_once('.').is_some_and(|(group, _)| GROUPS.contains(&group))
    }
}

/// The presets of the project by their files. Whoever has the files gives them to the world: the host of the scripts in a
/// game, and Hex in its viewport.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct EnvironmentPresets3D {
    all: BTreeMap<AssetPath, Arc<FieldSet3D>>,
    /// The tables for the colors that they name.
    tables: Vec<AssetPath>,
}

impl EnvironmentPresets3D {
    pub fn new(presets: impl IntoIterator<Item = (AssetPath, FieldSet3D)>) -> Self {
        Self::from_files(presets.into_iter().map(|(path, preset)| (path, Arc::new(preset))).collect())
    }

    fn from_files(all: BTreeMap<AssetPath, Arc<FieldSet3D>>) -> Self {
        let table = |preset: &Arc<FieldSet3D>| match preset.get("grading.lut") {
            Some(Value::String(path)) if !path.is_empty() => Some(AssetPath::new(path)),
            _ => None,
        };
        let tables: BTreeSet<AssetPath> = all.values().filter_map(table).collect();
        Self { tables: tables.into_iter().collect(), all }
    }

    #[cfg(feature = "scripting")]
    pub(crate) fn replace_read(&mut self, read: impl IntoIterator<Item = (AssetPath, Option<FieldSet3D>)>) {
        let mut all = std::mem::take(&mut self.all);
        for (path, preset) in read {
            if let Some(preset) = preset {
                all.insert(path, Arc::new(preset));
            } else {
                all.remove(&path);
            }
        }
        *self = Self::from_files(all);
    }

    pub fn get(&self, path: &AssetPath) -> Option<&Arc<FieldSet3D>> {
        self.all.get(path)
    }

    pub(super) fn tables(&self) -> &[AssetPath] {
        &self.tables
    }
}

/// What is wrong with the values of a preset, as far as they count in a volume.
pub(crate) fn wrong_value(preset: &FieldSet3D) -> Option<String> {
    let mut trial = Environment3D::default();
    FIELDS.with(|fields| {
        let own = preset.fields.iter().filter(|(name, _)| EnvironmentVolume3D::can_set(name));
        own.into_iter().find_map(|(name, value)| fields.give(&mut trial, name, value).err().map(|why| format!("`{name}`: {why}")))
    })
}

/// A volume of this frame.
pub(crate) struct VolumeNow {
    preset: Arc<FieldSet3D>,
    blend: f32,
    priority: i32,
    intensity: f32,
    shape: Collider3D,
    matrix: Affine3,
}

impl VolumeNow {
    /// `None` for one without a shape, without a preset or with one that the world doesn't have.
    pub fn new(volume: &EnvironmentVolume3D, entity: &Entity, matrix: Affine3, presets: &EnvironmentPresets3D) -> Option<Self> {
        let EnvironmentVolume3D { preset, blend, priority, intensity } = volume;
        let shape = entity.enabled_components::<Collider3D>().find(|collider| collider.enabled)?.clone();
        Some(Self { preset: presets.get(preset)?.clone(), blend: *blend, priority: *priority, intensity: *intensity, shape, matrix })
    }

    /// How much of it counts at a place, from 0 to 1.
    fn share(&self, at: Vec3) -> f32 {
        let Some(away) = distance(&self.shape, &self.matrix, at) else { return 0.0 };
        let part = if away <= 0.0 {
            1.0
        } else if self.blend > 0.0 {
            1.0 - away / self.blend
        } else {
            0.0
        };
        // A script may have divided nothing by nothing, and `max` takes the other number then.
        (eased(part.max(0.0)) * self.intensity.clamp(0.0, 1.0)).max(0.0)
    }

    fn sets(&self) -> impl Iterator<Item = &(String, Value)> {
        self.preset.fields.iter().filter(|(name, _)| EnvironmentVolume3D::can_set(name))
    }
}

/// Metres from a place to a shape, 0 inside of it, with the sizes that physics gives it. `None` for the shape of a model.
fn distance(shape: &Collider3D, matrix: &Affine3, at: Vec3) -> Option<f32> {
    let (scale, rotation, position) = matrix.to_scale_rotation_translation();
    let size = scale.abs();
    let at = rotation.normalize().inverse() * (at - position) - shape.offset * scale;
    let around = shape.radius * size.x.max(size.z);
    let half = shape.height * size.y * 0.5;
    Some(match shape.shape {
        ColliderShape3D::Box => (at.abs() - shape.size * size * 0.5).max(Vec3::ZERO).length(),
        ColliderShape3D::Sphere => (at.length() - shape.radius * size.max_element()).max(0.0),
        ColliderShape3D::Capsule => {
            let straight = (half - around).max(0.0);
            ((at - Vec3::Y * at.y.clamp(-straight, straight)).length() - around).max(0.0)
        }
        ColliderShape3D::Cylinder => Vec2::new(at.xz().length() - around, at.y.abs() - half).max(Vec2::ZERO).length(),
        ColliderShape3D::Convex | ColliderShape3D::Mesh => return None,
    })
}

/// What is around a place: the environment of the scene, with the volumes that reach there laid over it from the lowest priority
/// to the highest, and what that does to the colors. `None` where none of them reaches, so that nobody pays for them there.
pub(crate) fn with_volumes(
    scene: &Environment3D,
    volumes: &[VolumeNow],
    at: Vec3,
    files: Option<&LookFiles3D>,
) -> Option<(Environment3D, Look3D)> {
    let mut reach: Vec<(&VolumeNow, f32)> = volumes.iter().map(|one| (one, one.share(at))).filter(|(_, share)| *share > 0.0).collect();
    if reach.is_empty() {
        return None;
    }
    reach.sort_by_key(|(volume, _)| volume.priority);
    let (mut now, mut look) = (scene.clone(), scene.look(files));
    FIELDS.with(|fields| {
        for layer in reach.chunk_by(|(a, _), (b, _)| a.priority == b.priority) {
            let (below, look_below) = (now.clone(), look.clone());
            let all: f32 = layer.iter().map(|(_, share)| share).sum();
            let names: BTreeSet<&str> = layer.iter().flat_map(|(volume, _)| volume.sets()).map(|(name, _)| &**name).collect();
            // Each of them goes on from what those before it have made. So all get their shares, and what is left stays as it was below.
            let mut counted = (1.0 - all).max(0.0);
            for (volume, share) in layer {
                let share = share / all.max(1.0);
                counted += share;
                let part = share / counted;
                let mut inside = below.clone();
                let mut has_table = false;
                for (name, value) in volume.sets() {
                    has_table |= name.starts_with("grading.lut");
                    // A value of another kind was told when the preset was read.
                    let _ = fields.give(&mut inside, name, value);
                }
                for name in &names {
                    if let (Some(from), Some(to)) = (fields.value_of(&now, name), fields.value_of(&inside, name)) {
                        let _ = fields.give(&mut now, name, &between(name, &from, &to, part));
                    }
                }
                let to = if has_table {
                    inside.grading.lut_before = None;
                    &inside.look(files)
                } else {
                    &look_below
                };
                look = look.mix(to, part);
            }
        }
    });
    // Two tables can count at once, which the fields can't say.
    let look = Look3D { tables: look.tables, ..now.look(None) };
    Some((now, look))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::components3d::ToneMap3D;

    fn preset(fields: &[(&str, Value)]) -> FieldSet3D {
        FieldSet3D { fields: fields.iter().map(|(name, value)| ((*name).to_owned(), value.clone())).collect() }
    }

    fn volume(fields: &[(&str, f64)], at: Vec3, size: Vec3, priority: i32) -> VolumeNow {
        let fields: Vec<_> = fields.iter().map(|(name, value)| (*name, Value::Number(*value))).collect();
        VolumeNow {
            preset: Arc::new(preset(&fields)),
            blend: 2.0,
            priority,
            intensity: 1.0,
            shape: Collider3D { size, sensor: true, ..Default::default() },
            matrix: Affine3::from_translation(at),
        }
    }

    fn inside(volumes: &[VolumeNow], at: Vec3) -> Environment3D {
        with_volumes(&Environment3D::default(), volumes, at, None).expect("one reaches there").0
    }

    #[test]
    fn a_volume_fades_in_outside_of_its_shape() {
        let cave = [volume(&[("fog.density", 0.4), ("exposure.bias", -2.0), ("weather.rain", 1.0), ("time_of_day", 3.0)], Vec3::X * 10.0, Vec3::splat(4.0), 0)];
        assert_eq!(with_volumes(&Environment3D::default(), &cave, Vec3::ZERO, None).map(|_| ()), None);
        let middle = inside(&cave, Vec3::X * 10.0);
        assert_eq!((middle.fog.density, middle.exposure.bias), (0.4, -2.0));
        // Time and weather are the same everywhere, and all that it doesn't name is that of the scene.
        assert_eq!((middle.time_of_day, middle.fog.falloff, middle.bloom), (None, 0.1, Environment3D::default().bloom));
        assert_eq!(inside(&cave, Vec3::X * 8.0), middle, "at its edge it counts in full");
        let half = inside(&cave, Vec3::X * 7.0);
        assert!((half.fog.density - 0.2).abs() < 1e-6 && (half.exposure.bias + 1.0).abs() < 1e-6, "{half:?}");
    }

    #[test]
    fn a_higher_priority_lies_over_and_the_same_one_shares() {
        let (at, size) = (Vec3::ZERO, Vec3::splat(4.0));
        let low = || volume(&[("fog.density", 0.4), ("bloom.intensity", 1.0)], at, size, 0);
        let high = |much| VolumeNow { intensity: much, ..volume(&[("fog.density", 0.8)], at, size, 5) };
        let both = inside(&[high(0.5), low()], at);
        assert!((both.fog.density - 0.6).abs() < 1e-6, "{}", both.fog.density);
        assert_eq!(both.bloom.intensity, 1.0, "what the higher one doesn't name is that of the lower one");
        assert_eq!(inside(&[high(1.0), low()], at).fog.density, 0.8);
        // Two of the same number split the place, whichever comes first in the scene.
        let other = || volume(&[("fog.density", 0.8), ("bloom.intensity", 0.0)], at, size, 0);
        for pair in [[low(), other()], [other(), low()]] {
            let shared = inside(&pair, at);
            assert!((shared.fog.density - 0.6).abs() < 1e-6 && (shared.bloom.intensity - 0.5).abs() < 1e-6, "{shared:?}");
        }
        // One that names a field alone shares it with what is below.
        let shared = inside(&[low(), volume(&[("exposure.bias", 2.0)], at, size, 0)], at);
        assert!((shared.exposure.bias - 1.0).abs() < 1e-6 && (shared.fog.density - 0.2).abs() < 1e-6, "{shared:?}");
        // Where both only reach in part, the rest is the scene's.
        let quarter = |mut one: VolumeNow| {
            one.intensity = 0.25;
            one
        };
        let shared = inside(&[quarter(low()), quarter(other())], at);
        assert!((shared.fog.density - 0.3).abs() < 1e-6, "{}", shared.fog.density);
    }

    #[test]
    fn a_shape_is_as_large_as_physics_has_it() {
        let turned = Affine3::from_scale_rotation_translation(Vec3::new(1.0, 2.0, 3.0), glam::Quat::from_rotation_y(std::f32::consts::FRAC_PI_2), Vec3::Y);
        let shape = |shape| Collider3D { shape, size: Vec3::splat(2.0), radius: 0.5, height: 4.0, ..Default::default() };
        let from = |kind, at: Vec3| distance(&shape(kind), &turned, at).unwrap();
        // The long side of the box lies along x now, three metres each way.
        assert!((from(ColliderShape3D::Box, Vec3::new(5.0, 1.0, 0.0)) - 2.0).abs() < 1e-5);
        assert!(from(ColliderShape3D::Box, Vec3::new(2.9, 2.9, 0.9)) < 1e-5);
        assert!((from(ColliderShape3D::Sphere, Vec3::new(0.0, 4.0, 0.0)) - 1.5).abs() < 1e-5);
        // A radius goes by the wider of the two sides, here 1.5 m, and the height by the scale up.
        assert!((from(ColliderShape3D::Capsule, Vec3::new(0.0, 6.0, 0.0)) - 1.0).abs() < 1e-5);
        assert!((from(ColliderShape3D::Cylinder, Vec3::new(4.5, 9.0, 0.0)) - 5.0).abs() < 1e-5);
        assert_eq!(distance(&shape(ColliderShape3D::Mesh), &turned, Vec3::ZERO), None);
        let aside = Collider3D { offset: Vec3::X * 10.0, ..shape(ColliderShape3D::Sphere) };
        assert!(distance(&aside, &Affine3::IDENTITY, Vec3::X * 10.0).unwrap() < 1e-5);
    }

    #[test]
    fn a_choice_changes_over_in_the_middle_and_a_wrong_value_is_told() {
        let mut one = volume(&[], Vec3::ZERO, Vec3::ONE, 0);
        one.preset = Arc::new(preset(&[("grading.tonemap", Value::String("agx".into()))]));
        one.intensity = 0.4;
        assert_eq!(inside(std::slice::from_ref(&one), Vec3::ZERO).grading.tonemap, ToneMap3D::Aces);
        one.intensity = 0.6;
        assert_eq!(inside(std::slice::from_ref(&one), Vec3::ZERO).grading.tonemap, ToneMap3D::Agx);
        assert_eq!(wrong_value(&one.preset), None);
        let wrong = preset(&[("weather.rain", Value::Bool(true)), ("fog.density", Value::String("thick".into()))]);
        assert!(wrong_value(&wrong).is_some_and(|why| why.starts_with("`fog.density`")));
    }
}
