use std::io::Read;
use std::sync::Arc;

use crate::{AudioError, decode_ogg, decode_wav};

/// A decoded sound clip: interleaved stereo i16 samples (left, right) at a fixed sample rate.
///
/// 16-bit storage matches CD quality and keeps memory low. Sample buffers are reference-counted so
/// cloning a `Sound` into mixer voices is O(1) and preserves identity for `max_playing`.
/// Use [`Sound::level`] to read a sample as a normalized `f32` in `-1.0..=1.0`.
#[derive(Debug, Clone, PartialEq, Eq)]
#[derive(serde::Serialize, serde::Deserialize)]
pub struct Sound {
    #[cfg_attr(feature = "scene", serde(with = "samples"))]
    samples: Arc<[i16]>,
    sample_rate: u32,
    name: Arc<str>,
    max_playing: usize,
}

/// The samples of a sound that has no file, once for all snapshots of a game.
#[cfg(feature = "scene")]
mod samples {
    use std::sync::Arc;

    use horizon_scene::shelf;
    use serde::{Deserialize, Deserializer, Serialize, Serializer};

    pub fn serialize<S: Serializer>(samples: &Arc<[i16]>, to: S) -> Result<S::Ok, S::Error> {
        match shelf::put(Arc::as_ptr(samples).addr(), || Arc::new(samples.clone())) {
            Some(number) => number.serialize(to),
            None => samples.serialize(to),
        }
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(from: D) -> Result<Arc<[i16]>, D::Error> {
        match shelf::is_read() {
            true => shelf::take::<Arc<[i16]>, D>(from).map(|samples| (*samples).clone()),
            false => Arc::deserialize(from),
        }
    }
}

impl Sound {
    /// Scale factor from i16 sample to normalized level.
    pub const SCALE: f32 = 1.0 / i16::MAX as f32;

    /// Creates a sound from interleaved stereo i16 samples.
    pub fn new(
        samples: Vec<i16>,
        sample_rate: u32,
        name: impl Into<String>,
    ) -> Result<Self, AudioError> {
        if samples.len() % 2 != 0 {
            return Err(AudioError::InvalidFormat(
                "Sound data requires a left and a right sample per frame.".into(),
            ));
        }
        let name: String = name.into();
        Ok(Self {
            samples: Arc::from(samples),
            sample_rate: sample_rate.max(1),
            name: Arc::from(name),
            max_playing: 3,
        })
    }

    /// Creates a sound from interleaved stereo normalized levels (`-1.0..=1.0`).
    /// Values outside the range are clamped.
    pub fn from_levels(
        levels: &[f32],
        sample_rate: u32,
        name: impl Into<String>,
    ) -> Result<Self, AudioError> {
        let mut samples = Vec::with_capacity(levels.len());
        for &level in levels {
            samples.push(Self::to_sample(level));
        }
        Self::new(samples, sample_rate, name)
    }

    /// Decodes a WAV or Ogg Vorbis sound from raw bytes, sniffing magic bytes first and falling back
    /// to the file extension in `name`.
    pub fn from_bytes(bytes: &[u8], name: impl Into<String>) -> Result<Self, AudioError> {
        let name = name.into();
        if bytes.starts_with(b"OggS") {
            return decode_ogg(bytes, name);
        }
        if bytes.starts_with(b"RIFF") {
            return decode_wav(bytes, name);
        }
        let lower = name.to_ascii_lowercase();
        if lower.ends_with(".ogg") {
            return decode_ogg(bytes, name);
        }
        if lower.ends_with(".wav") {
            return decode_wav(bytes, name);
        }
        decode_wav(bytes, name)
    }

    /// Reads and decodes a WAV or Ogg Vorbis sound from a reader.
    pub fn from_reader(mut reader: impl Read, name: impl Into<String>) -> Result<Self, AudioError> {
        let mut bytes = Vec::new();
        reader
            .read_to_end(&mut bytes)
            .map_err(|e| AudioError::Decode(format!("read sound failed: {e}")))?;
        Self::from_bytes(&bytes, name)
    }

    /// Loads and decodes a WAV or Ogg Vorbis sound from a [`horizon_content::ContentSource`].
    #[cfg(feature = "content")]
    pub fn load_from_source(
        source: &dyn horizon_content::ContentSource,
        path: &str,
    ) -> Result<Self, AudioError> {
        use horizon_content::ReadAll;
        let resolved = source.resolve_path(path);
        let bytes = source
            .read_bytes(&resolved)
            .map_err(|e| AudioError::Decode(format!("couldn't read '{path}': {e}")))?;
        Self::from_bytes(&bytes, resolved)
    }

    /// Loads and decodes a WAV or Ogg Vorbis sound from a [`horizon_content::ContentStore`].
    #[cfg(feature = "content")]
    pub fn load_from_store(
        store: &horizon_content::ContentStore,
        path: &str,
    ) -> Result<Self, AudioError> {
        let found = store.find(path);
        let bytes = found
            .read_bytes()
            .map_err(|e| AudioError::Decode(format!("couldn't read '{path}': {e}")))?;
        Self::from_bytes(&bytes, found.path)
    }

    /// Converts a normalized level to a clipped, rounded 16-bit sample.
    pub fn to_sample(level: f32) -> i16 {
        if !level.is_finite() {
            return 0;
        }
        let clamped = level.clamp(-1.0, 1.0);
        (clamped * i16::MAX as f32).round() as i16
    }

    /// Interleaved stereo samples (left, right, left, right, ...).
    pub fn samples(&self) -> &[i16] {
        &self.samples
    }

    /// Returns whether two `Sound` handles share the same underlying sample buffer.
    pub fn shares_buffer(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.samples, &other.samples)
    }

    /// Sample rate in frames per second.
    pub fn sample_rate(&self) -> u32 {
        self.sample_rate
    }

    /// Number of stereo frames.
    pub fn frames(&self) -> usize {
        self.samples.len() / 2
    }

    /// Duration in seconds.
    pub fn duration(&self) -> f32 {
        self.frames() as f32 / self.sample_rate as f32
    }

    /// Returns a sample as a normalized level.
    pub fn level(&self, index: usize) -> f32 {
        self.samples[index] as f32 * Self::SCALE
    }

    /// Name/source for diagnostics.
    pub fn name(&self) -> &str {
        &self.name
    }

    /// Maximum simultaneous voices for this sound. When exceeded, the oldest voice for this sound is reused.
    pub fn max_playing(&self) -> usize {
        self.max_playing
    }

    pub fn set_max_playing(&mut self, max_playing: usize) {
        self.max_playing = max_playing.max(1);
    }
}

#[cfg(test)]
mod tests {
    use super::Sound;

    #[test]
    fn to_sample_clamps_and_rounds() {
        assert_eq!(Sound::to_sample(1.0), i16::MAX);
        assert_eq!(Sound::to_sample(-1.0), -i16::MAX);
        assert_eq!(Sound::to_sample(2.0), i16::MAX);
        assert_eq!(Sound::to_sample(-2.0), -i16::MAX);
        assert_eq!(Sound::to_sample(0.0), 0);
        assert_eq!(Sound::to_sample(f32::NAN), 0);
    }

    #[test]
    fn from_levels_roundtrips_reasonably() {
        let sound = Sound::from_levels(&[1.0, -1.0, 0.5, -0.5], 48_000, "test").unwrap();
        assert_eq!(sound.frames(), 2);
        assert_eq!(sound.sample_rate(), 48_000);
        assert_eq!(sound.name(), "test");
        assert!((sound.level(0) - 1.0).abs() < 0.001);
        assert!((sound.level(1) + 1.0).abs() < 0.001);
    }
}
