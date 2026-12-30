//! A listener-driven bed of sound and a room with an authored decay.

use glam::{Affine3, Vec3};
use serde::{Deserialize, Serialize};

use super::{AssetPath, AudioBus3D};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum AudioAreaShape3D {
    #[default]
    Box,
    Sphere,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum AudioReverbPreset3D {
    #[default]
    Off,
    Room,
    Hall,
    Cave,
    Valley,
}

impl AudioReverbPreset3D {
    /// The decay in seconds when the author has left it at its preset value.
    pub fn decay(self) -> f32 {
        match self {
            Self::Off => 0.0,
            Self::Room => 0.55,
            Self::Hall => 1.6,
            Self::Cave => 3.5,
            Self::Valley => 2.4,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct AudioAreaReverb3D {
    /// The preset for this room. Off leaves the room reverb as it was.
    pub preset: AudioReverbPreset3D,
    /// How much of each sound is sent back by the room, from 0 to 1.
    pub wet: f32,
    /// Time for the reverb to decay by 60 dB, or zero to use the preset.
    pub decay: f32,
}

impl Default for AudioAreaReverb3D {
    fn default() -> Self {
        Self { preset: AudioReverbPreset3D::Off, wet: 0.25, decay: 0.0 }
    }
}

/// Plays a sound at full volume inside the outline. It fades over a margin outside the outline.
/// Its reverb also applies to the other scene sounds heard in that area.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct AudioArea3D {
    /// A box or a sphere stretched to the dimensions of the area.
    pub shape: AudioAreaShape3D,
    /// Full dimensions of the shape in metres, before the entity's scale.
    pub size: Vec3,
    /// The sound file. Leave it empty for an area with reverb alone.
    pub sound: AssetPath,
    /// The volume of the sound inside the area.
    pub volume: f32,
    /// Metres outside the shape at which the sound and reverb are silent.
    pub fade: f32,
    /// Whether the sound repeats while the listener stays inside.
    pub looping: bool,
    /// The bus of the mixer the sound goes to.
    pub bus: AudioBus3D,
    /// How the room sends back sounds the listener hears inside.
    pub reverb: AudioAreaReverb3D,
}

impl Default for AudioArea3D {
    fn default() -> Self {
        Self {
            shape: AudioAreaShape3D::Box,
            size: Vec3::splat(6.0),
            sound: AssetPath::default(),
            volume: 1.0,
            fade: 1.0,
            looping: true,
            bus: AudioBus3D::Effects,
            reverb: AudioAreaReverb3D::default(),
        }
    }
}

impl AudioArea3D {
    /// Rotation and half-size in world metres, shared by the editor and playback.
    pub fn outline(&self, place: Affine3) -> Option<(Affine3, Vec3)> {
        if !place.is_finite() || place.matrix3.determinant().abs() <= 1.0e-9 {
            return None;
        }
        let (scale, rotation, at) = place.to_scale_rotation_translation();
        let half = (self.size * scale).abs() * 0.5;
        (half.is_finite() && half.min_element() > 0.0).then(|| (Affine3::from_rotation_translation(rotation, at), half))
    }

    pub fn weight(&self, place: Affine3, listener: Vec3) -> f32 {
        let Some((pose, half)) = self.outline(place) else { return 0.0 };
        let local = pose.inverse().transform_point3(listener).abs();
        let fade = if self.fade.is_finite() { self.fade.max(0.0) } else { 0.0 };
        if !local.is_finite() || local.cmpgt(half + Vec3::splat(fade)).any() {
            return 0.0;
        }
        let outside = match self.shape {
            AudioAreaShape3D::Box => (local - half).max(Vec3::ZERO).length(),
            AudioAreaShape3D::Sphere => {
                let radius = (local / half).length();
                if radius <= 1.0 {
                    0.0
                } else {
                    // Find the nearest point on the ellipsoid in world metres.
                    let squares = half * half;
                    let mut low = 0.0;
                    let mut high = (half * local).length();
                    for _ in 0..16 {
                        let at = (low + high) * 0.5;
                        if (half * local / (squares + Vec3::splat(at))).length_squared() > 1.0 {
                            low = at;
                        } else {
                            high = at;
                        }
                    }
                    (local - squares * local / (squares + Vec3::splat(high))).length()
                }
            }
        };
        if outside == 0.0 {
            return 1.0;
        }
        let share = if fade > 0.0 { (1.0 - outside / fade).clamp(0.0, 1.0) } else { 0.0 };
        share * share * (3.0 - 2.0 * share)
    }
}

#[cfg(test)]
mod tests {
    use glam::Quat;

    use super::*;

    #[test]
    fn the_audio_area_fades_in_world_metres_after_its_scaled_outline() {
        let place = Affine3::from_scale_rotation_translation(
            Vec3::new(2.0, 1.0, 1.0),
            Quat::from_rotation_y(0.8),
            Vec3::new(10.0, 0.0, -10.0),
        );
        for shape in [AudioAreaShape3D::Box, AudioAreaShape3D::Sphere] {
            let area = AudioArea3D { shape, size: Vec3::splat(2.0), fade: 2.0, ..Default::default() };
            let at = |x| area.weight(place, place.transform_point3(Vec3::X * x));
            assert_eq!(at(0.0), 1.0);
            assert!((at(1.5) - 0.5).abs() < 0.001);
            assert!(at(2.1) < 0.001);
        }
    }
}
