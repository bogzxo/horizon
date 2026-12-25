use glam::Vec2;

use crate::{AudioBus, AudioMixer, PlayOptions, Sound, SoundHandle};

/// Distance attenuation curve for 2D spatial audio.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[derive(serde::Serialize, serde::Deserialize)]
pub enum AudioRolloffMode {
    #[default]
    Linear,
    Logarithmic,
}

/// Computes spatialized volume and stereo pan for a 2D source/listener pair.
pub fn compute_spatial(
    source: Vec2,
    listener: Vec2,
    volume: f32,
    min_distance: f32,
    max_distance: f32,
    pan_spread: f32,
    rolloff: AudioRolloffMode,
    spatialize: bool,
) -> (f32, f32) {
    if !spatialize {
        return (volume, 0.0);
    }

    let delta = source - listener;
    let dist = delta.length();
    let min_d = min_distance.max(0.0);
    let max_d = max_distance.max(min_d + 0.001);

    let attenuation = if dist <= min_d {
        1.0
    } else if dist >= max_d {
        0.0
    } else if rolloff == AudioRolloffMode::Linear {
        1.0 - (dist - min_d) / (max_d - min_d)
    } else {
        let ref_d = min_d.max(1.0);
        let raw = ref_d / dist.max(ref_d);
        let floor = ref_d / max_d;
        ((raw - floor) / (1.0 - floor).max(0.0001)).clamp(0.0, 1.0)
    };

    let pan = if pan_spread > 0.001 {
        (delta.x / pan_spread).clamp(-1.0, 1.0)
    } else {
        0.0
    };
    (volume * attenuation, pan)
}

/// A simple 2D listener position holder.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
#[derive(serde::Serialize, serde::Deserialize)]
pub struct AudioListener2D {
    pub position: Vec2,
}

/// A portable 2D spatial audio source that drives a mixer voice.
///
/// This is a plain state object (no engine component dependency). Call [`Self::update`] with
/// source/listener positions to apply attenuation and pan.
#[derive(Debug, Clone)]
#[derive(serde::Serialize, serde::Deserialize)]
pub struct AudioSource2D {
    pub clip: Option<Sound>,
    pub bus: AudioBus,
    pub volume: f32,
    pub pitch: f32,
    pub looping: bool,
    pub spatialize: bool,
    pub min_distance: f32,
    pub max_distance: f32,
    pub pan_spread: f32,
    pub rolloff: AudioRolloffMode,
    /// Seconds a started sound takes to come up from silence, none for at once.
    pub fade_in: f32,
    handle: SoundHandle,
}

impl Default for AudioSource2D {
    fn default() -> Self {
        Self {
            clip: None,
            bus: AudioBus::Effects,
            volume: 1.0,
            pitch: 1.0,
            looping: false,
            spatialize: true,
            min_distance: 64.0,
            max_distance: 800.0,
            pan_spread: 400.0,
            rolloff: AudioRolloffMode::Linear,
            fade_in: 0.0,
            handle: SoundHandle::NONE,
        }
    }
}

impl AudioSource2D {
    pub fn new(clip: Option<Sound>) -> Self {
        Self {
            clip,
            ..Self::default()
        }
    }

    /// The same source with this sound, not playing.
    #[cfg(feature = "scene")]
    pub(crate) fn silent(&self, clip: Option<Sound>) -> Self {
        let handle = SoundHandle::NONE;
        let Self { bus, volume, pitch, looping, spatialize, min_distance, max_distance, pan_spread, rolloff, fade_in, .. } = *self;
        Self { clip, bus, volume, pitch, looping, spatialize, min_distance, max_distance, pan_spread, rolloff, fade_in, handle }
    }

    pub fn is_playing(&self, mixer: &AudioMixer) -> bool {
        !self.handle.is_none() && mixer.is_playing(self.handle)
    }

    pub fn handle(&self) -> SoundHandle {
        self.handle
    }

    /// Hands over what is playing. The source knows nothing of it any more.
    #[cfg(feature = "scene")]
    pub(crate) fn take_handle(&mut self) -> SoundHandle {
        std::mem::replace(&mut self.handle, SoundHandle::NONE)
    }

    #[cfg(feature = "scene")]
    pub(crate) fn set_handle(&mut self, handle: SoundHandle) {
        self.handle = handle;
    }

    pub fn compute_spatial(&self, source_pos: Vec2, listener_pos: Vec2) -> (f32, f32) {
        compute_spatial(
            source_pos,
            listener_pos,
            self.volume,
            self.min_distance,
            self.max_distance,
            self.pan_spread,
            self.rolloff,
            self.spatialize,
        )
    }

    pub fn play(
        &mut self,
        mixer: &AudioMixer,
        source_pos: Vec2,
        listener_pos: Vec2,
    ) -> SoundHandle {
        let Some(clip) = self.clip.clone() else {
            return SoundHandle::NONE;
        };
        self.stop(mixer, 0.0);
        let (vol, pan) = self.compute_spatial(source_pos, listener_pos);
        self.handle = mixer.play_with(
            Some(&clip),
            PlayOptions {
                bus: self.bus,
                volume: vol,
                pitch: self.pitch,
                pan,
                looping: self.looping,
                fade_in: self.fade_in,
                start_seconds: 0.0,
            },
        );
        self.handle
    }

    /// Holds the sound where it is. Says whether there was one playing.
    pub fn pause(&self, mixer: &AudioMixer) -> bool {
        mixer.pause(self.handle)
    }

    /// Carries a paused sound on.
    pub fn resume(&self, mixer: &AudioMixer) -> bool {
        mixer.resume(self.handle)
    }

    pub fn is_paused(&self, mixer: &AudioMixer) -> bool {
        mixer.is_paused(self.handle)
    }

    /// Moves the playing sound to `seconds` into the clip.
    pub fn seek(&self, mixer: &AudioMixer, seconds: f32) -> bool {
        mixer.seek(self.handle, seconds)
    }

    /// Where the playing sound is, in seconds of the clip.
    pub fn position(&self, mixer: &AudioMixer) -> Option<f64> {
        mixer.position(self.handle)
    }

    /// Sets whether the clip, as it is playing, goes round again. [`looping`](Self::looping) is what the next
    /// [`play`](Self::play) starts with, and is set to the same.
    pub fn set_looping(&mut self, mixer: &AudioMixer, looping: bool) {
        self.looping = looping;
        mixer.set_loop(self.handle, looping);
    }

    pub fn stop(&mut self, mixer: &AudioMixer, fade_seconds: f32) {
        if self.handle.is_none() {
            return;
        }
        mixer.stop(self.handle, fade_seconds);
        self.handle = SoundHandle::NONE;
    }

    /// Updates mixer volume/pan/pitch for the current spatial position.
    pub fn update(&mut self, mixer: &AudioMixer, source_pos: Vec2, listener_pos: Vec2) {
        if self.handle.is_none() {
            return;
        }
        if !mixer.is_playing(self.handle) {
            self.handle = SoundHandle::NONE;
            return;
        }
        let (vol, pan) = self.compute_spatial(source_pos, listener_pos);
        mixer.set_volume(self.handle, vol);
        mixer.set_pan(self.handle, pan);
        mixer.set_pitch(self.handle, self.pitch);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use glam::Vec2;

    #[test]
    fn spatial_linear_attenuation_and_pan() {
        let (v, pan) = compute_spatial(
            Vec2::new(100.0, 0.0),
            Vec2::ZERO,
            1.0,
            0.0,
            200.0,
            100.0,
            AudioRolloffMode::Linear,
            true,
        );
        assert!((v - 0.5).abs() < 0.001);
        assert!((pan - 1.0).abs() < 0.001);

        let (v2, pan2) = compute_spatial(
            Vec2::new(-50.0, 0.0),
            Vec2::ZERO,
            1.0,
            0.0,
            200.0,
            100.0,
            AudioRolloffMode::Linear,
            true,
        );
        assert!((v2 - 0.75).abs() < 0.001);
        assert!((pan2 + 0.5).abs() < 0.001);
    }

    #[test]
    fn spatial_disabled_returns_flat() {
        let (v, pan) = compute_spatial(
            Vec2::new(999.0, 0.0),
            Vec2::ZERO,
            0.7,
            10.0,
            20.0,
            100.0,
            AudioRolloffMode::Logarithmic,
            false,
        );
        assert_eq!(v, 0.7);
        assert_eq!(pan, 0.0);
    }
}
