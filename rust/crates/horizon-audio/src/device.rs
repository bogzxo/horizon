use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use crate::{AudioError, AudioMixer, SoundFlow};

#[cfg(not(target_arch = "wasm32"))]
const ENV_AUDIO_DISABLE: &str = "HORIZON_AUDIO";

/// Fixed block size requested by the Web Audio `AudioWorklet` path (~10.7 ms at 48 kHz).
#[cfg(any(test, all(feature = "device", target_arch = "wasm32")))]
const WORKLET_CHUNK_FRAMES: usize = 512;

#[derive(Default)]
pub(crate) struct AudioDeviceState {
    paused: AtomicBool,
    stopped: AtomicBool,
}

impl AudioDeviceState {
    #[cfg(test)]
    pub(crate) fn new() -> Arc<Self> {
        Arc::new(Self::default())
    }

    pub(crate) fn is_paused(&self) -> bool {
        self.paused.load(Ordering::Acquire)
    }

    pub(crate) fn is_stopped(&self) -> bool {
        self.stopped.load(Ordering::Acquire)
    }

    /// Transitions from playing to paused; returns `true` only when the state changed.
    fn try_pause(&self) -> bool {
        !self.is_stopped() && !self.paused.swap(true, Ordering::AcqRel)
    }

    /// Transitions from paused to playing; returns `true` only when the state changed.
    fn try_resume(&self) -> bool {
        !self.is_stopped() && self.paused.swap(false, Ordering::AcqRel)
    }

    /// Transitions to stopped; returns `true` only on the first stop.
    fn try_stop(&self) -> bool {
        !self.stopped.swap(true, Ordering::AcqRel)
    }
}

/// Real-time output device that pulls interleaved stereo `f32` samples from an [`AudioMixer`].
///
/// Can also be constructed in disabled/offline mode via [`AudioDevice::disabled`] or
/// [`AudioDevice::open_or_disabled`] so callers always have an [`AudioMixer`] without requiring
/// OS audio hardware. Dropping or stopping the device releases the backend stream and stops all
/// active voices on its mixer.
pub struct AudioDevice {
    mixer: Arc<AudioMixer>,
    state: Arc<AudioDeviceState>,
    inner: DeviceInner,
}

enum DeviceInner {
    #[cfg(all(feature = "device", not(target_arch = "wasm32")))]
    Native(crate::keeper::Keeper),
    #[cfg(all(feature = "device", target_arch = "wasm32"))]
    Web(web::WebDevice),
    Disabled,
}

impl AudioDevice {
    /// Opens the default output device and starts playback.
    pub fn new(mixer: Arc<AudioMixer>) -> Result<Self, AudioError> {
        Self::with_mixer(mixer)
    }

    /// Opens the default output device for `mixer`, or returns a disabled device when
    /// `HORIZON_AUDIO=off` is set on native targets.
    pub fn with_mixer(mixer: Arc<AudioMixer>) -> Result<Self, AudioError> {
        #[cfg(not(feature = "device"))]
        {
            let _ = mixer;
            Err(AudioError::Unsupported(
                "audio device support is disabled (enable the `device` feature)".into(),
            ))
        }
        #[cfg(feature = "device")]
        {
            if Self::env_says_off() {
                return Ok(Self::disabled(mixer));
            }
            let state = Arc::new(AudioDeviceState::default());
            #[cfg(not(target_arch = "wasm32"))]
            {
                let (keeper, first) = native::start(mixer.clone(), state.clone());
                first?;
                Ok(Self {
                    inner: DeviceInner::Native(keeper),
                    mixer,
                    state,
                })
            }
            #[cfg(target_arch = "wasm32")]
            {
                Ok(Self {
                    inner: DeviceInner::Web(web::WebDevice::new(mixer.clone(), state.clone())?),
                    mixer,
                    state,
                })
            }
        }
    }

    /// Creates an offline device with no OS audio backend (`is_open() == false`).
    ///
    /// Matches C#'s `new AudioDevice(open: false)`: `mixer` remains fully usable for deterministic
    /// software mixing.
    pub fn disabled(mixer: Arc<AudioMixer>) -> Self {
        Self {
            mixer,
            state: Arc::new(AudioDeviceState::default()),
            inner: DeviceInner::Disabled,
        }
    }

    /// Opens the default audio output when `open` is true and `HORIZON_AUDIO` is not `"off"`,
    /// falling back gracefully to a disabled offline device on failure (matching C# `AudioDevice.For`).
    /// Without an output it waits for one instead, except in a browser, and sounds go on unheard until then.
    pub fn open_or_disabled(mixer: Arc<AudioMixer>, open: bool) -> Self {
        if !open || Self::env_says_off() {
            return Self::disabled(mixer);
        }
        #[cfg(all(feature = "device", not(target_arch = "wasm32")))]
        {
            let state = Arc::new(AudioDeviceState::default());
            let (keeper, _) = native::start(mixer.clone(), state.clone());
            Self {
                inner: DeviceInner::Native(keeper),
                mixer,
                state,
            }
        }
        #[cfg(not(all(feature = "device", not(target_arch = "wasm32"))))]
        Self::with_mixer(mixer.clone()).unwrap_or_else(|_| Self::disabled(mixer))
    }

    /// Returns whether a `HORIZON_AUDIO` environment variable value disables audio output.
    pub fn says_off(value: Option<&str>) -> bool {
        value.is_some_and(|v| v.trim().eq_ignore_ascii_case("off"))
    }

    fn env_says_off() -> bool {
        #[cfg(not(target_arch = "wasm32"))]
        {
            Self::says_off(std::env::var(ENV_AUDIO_DISABLE).ok().as_deref())
        }
        #[cfg(target_arch = "wasm32")]
        {
            false
        }
    }

    /// Returns the mixer driven by this device.
    pub fn mixer(&self) -> &Arc<AudioMixer> {
        &self.mixer
    }

    /// Whether a real-time OS or browser output device is currently open. It isn't for a moment while the
    /// output is unplugged or the system goes over to another one.
    pub fn is_open(&self) -> bool {
        #[cfg(all(feature = "device", not(target_arch = "wasm32")))]
        if let DeviceInner::Native(d) = &self.inner {
            return d.facts.is_open() && !self.is_stopped();
        }
        self.is_wanted()
    }

    /// Whether it plays, or will as soon as there is an output.
    pub fn is_wanted(&self) -> bool {
        !matches!(self.inner, DeviceInner::Disabled) && !self.is_stopped()
    }

    /// Whether playback is currently paused.
    pub fn is_paused(&self) -> bool {
        self.state.is_paused()
    }

    /// Whether this device has been stopped and released.
    pub fn is_stopped(&self) -> bool {
        self.state.is_stopped()
    }

    /// How the sound has gone since the start, or none where it isn't counted.
    pub fn flow(&self) -> Option<SoundFlow> {
        #[cfg(all(feature = "device", windows))]
        if let DeviceInner::Native(d) = &self.inner {
            let (without_notes, without_music) = self.mixer.left_out();
            return Some(SoundFlow { without_notes, without_music, ..d.facts.counts.read() });
        }
        None
    }

    /// Has the output hold so many milliseconds, or as few as it can with 0. Each of them is one of delay. It only makes a
    /// difference on Windows, where the output is opened again for it.
    pub fn set_reserve(&self, milliseconds: u32) {
        #[cfg(all(feature = "device", windows))]
        if let DeviceInner::Native(d) = &self.inner {
            d.hold(milliseconds.min(200));
        }
        #[cfg(not(all(feature = "device", windows)))]
        let _ = milliseconds;
    }

    /// On browser targets, returns `true` if the `AudioContext` is suspended due to autoplay policy
    /// and not explicitly paused by the application.
    pub fn needs_unlock(&self) -> bool {
        #[cfg(all(feature = "device", target_arch = "wasm32"))]
        if let DeviceInner::Web(d) = &self.inner {
            return d.needs_unlock();
        }
        false
    }

    /// Attempts to resume a browser `AudioContext` suspended by autoplay policy.
    ///
    /// Safe and idempotent on native targets, offline devices, and when explicitly paused.
    pub fn unlock(&self) -> Result<(), AudioError> {
        #[cfg(all(feature = "device", target_arch = "wasm32"))]
        if let DeviceInner::Web(d) = &self.inner {
            return d.unlock();
        }
        Ok(())
    }

    pub fn pause(&self) -> Result<(), AudioError> {
        if !self.state.try_pause() {
            return Ok(());
        }
        match &self.inner {
            #[cfg(all(feature = "device", not(target_arch = "wasm32")))]
            DeviceInner::Native(d) => {
                d.play(false);
                Ok(())
            }
            #[cfg(all(feature = "device", target_arch = "wasm32"))]
            DeviceInner::Web(d) => d.pause(),
            DeviceInner::Disabled => Ok(()),
        }
    }

    pub fn resume(&self) -> Result<(), AudioError> {
        if !self.state.try_resume() {
            return Ok(());
        }
        match &self.inner {
            #[cfg(all(feature = "device", not(target_arch = "wasm32")))]
            DeviceInner::Native(d) => {
                d.play(true);
                Ok(())
            }
            #[cfg(all(feature = "device", target_arch = "wasm32"))]
            DeviceInner::Web(d) => d.resume(),
            DeviceInner::Disabled => Ok(()),
        }
    }

    pub fn stop(&mut self) -> Result<(), AudioError> {
        if !self.state.try_stop() {
            return Ok(());
        }
        let result = match &mut self.inner {
            #[cfg(all(feature = "device", not(target_arch = "wasm32")))]
            DeviceInner::Native(d) => {
                d.stop();
                Ok(())
            }
            #[cfg(all(feature = "device", target_arch = "wasm32"))]
            DeviceInner::Web(d) => d.stop(),
            DeviceInner::Disabled => Ok(()),
        };
        self.inner = DeviceInner::Disabled;
        self.mixer.stop_all();
        result
    }

    pub fn sample_rate(&self) -> Option<u32> {
        if self.is_stopped() {
            return None;
        }
        match &self.inner {
            #[cfg(all(feature = "device", not(target_arch = "wasm32")))]
            DeviceInner::Native(d) => d.facts.rate(),
            #[cfg(all(feature = "device", target_arch = "wasm32"))]
            DeviceInner::Web(d) => Some(d.sample_rate),
            DeviceInner::Disabled => None,
        }
    }

    pub fn channels(&self) -> Option<u16> {
        if self.is_stopped() {
            return None;
        }
        match &self.inner {
            #[cfg(all(feature = "device", not(target_arch = "wasm32")))]
            DeviceInner::Native(d) => d.facts.channels(),
            #[cfg(all(feature = "device", target_arch = "wasm32"))]
            DeviceInner::Web(d) => Some(d.channels),
            DeviceInner::Disabled => None,
        }
    }
}

impl Drop for AudioDevice {
    fn drop(&mut self) {
        let _ = self.stop();
    }
}

/// Fills an interleaved stereo `f32` chunk for the Web Audio worklet / fallback callback.
///
/// Returns `false` (leaving `out` zeroed) when paused, stopped, or when no voices are active,
/// matching C# `AudioDevice.Render`.
#[cfg(any(test, all(feature = "device", target_arch = "wasm32")))]
fn fill_worklet_chunk(mixer: &AudioMixer, state: &AudioDeviceState, out: &mut [f32]) -> bool {
    if state.is_paused() || state.is_stopped() {
        out.fill(0.0);
        return false;
    }
    mixer.mix(out)
}

#[cfg(any(test, all(feature = "device", not(target_arch = "wasm32"))))]
pub(crate) trait SampleFromF32: Copy {
    fn from_f32_sample(v: f32) -> Self;
}

#[cfg(any(test, all(feature = "device", not(target_arch = "wasm32"))))]
impl SampleFromF32 for f32 {
    fn from_f32_sample(v: f32) -> Self {
        v
    }
}

#[cfg(any(test, all(feature = "device", not(target_arch = "wasm32"))))]
impl SampleFromF32 for i16 {
    fn from_f32_sample(v: f32) -> Self {
        (v.clamp(-1.0, 1.0) * i16::MAX as f32) as i16
    }
}

#[cfg(any(test, all(feature = "device", not(target_arch = "wasm32"))))]
impl SampleFromF32 for u16 {
    fn from_f32_sample(v: f32) -> Self {
        let n = (v.clamp(-1.0, 1.0) * 0.5 + 0.5) * u16::MAX as f32;
        n as u16
    }
}

/// Real production output callback shared by `cpal` streams and deterministic host-lifecycle tests.
///
/// Returns `true` when active audio was mixed into `data`, or `false` when paused, stopped,
/// zero-channel, or silent (leaving `data` zeroed and mixer position untouched while paused/stopped).
#[cfg(any(test, all(feature = "device", not(target_arch = "wasm32"))))]
pub(crate) fn write_output<T: SampleFromF32>(
    data: &mut [T],
    channels: usize,
    mixer: &AudioMixer,
    state: &AudioDeviceState,
    scratch: &mut Vec<f32>,
) -> bool {
    if channels == 0 || state.is_paused() || state.is_stopped() {
        data.fill(T::from_f32_sample(0.0));
        return false;
    }
    let frames = data.len() / channels;
    let needed = frames * 2;
    if scratch.len() != needed {
        scratch.resize(needed, 0.0);
    }
    if !mixer.mix(scratch) {
        data.fill(T::from_f32_sample(0.0));
        return false;
    }
    if channels == 2 {
        for (dst, &sample) in data.iter_mut().zip(scratch.iter()) {
            *dst = T::from_f32_sample(sample.clamp(-1.0, 1.0));
        }
        return true;
    }
    for frame in 0..frames {
        let left = scratch[frame * 2].clamp(-1.0, 1.0);
        let right = scratch[frame * 2 + 1].clamp(-1.0, 1.0);
        if channels == 1 {
            // One speaker plays both sides: a sound panned hard right must not vanish on it.
            data[frame] = T::from_f32_sample((left + right) * 0.5);
            continue;
        }
        for ch in 0..channels {
            let sample = match ch {
                _ if stands_in_the_middle(ch, channels) => (left + right) * 0.5,
                _ if ch % 2 == 0 => left,
                _ => right,
            };
            data[frame * channels + ch] = T::from_f32_sample(sample);
        }
    }
    true
}

/// Whether a speaker belongs to neither side. After the front left and the front right come the one between them and the one
/// for low tones, where there are both. With three speakers the last is one of the two, and with four they are behind the
/// listener.
#[cfg(any(test, all(feature = "device", not(target_arch = "wasm32"))))]
fn stands_in_the_middle(channel: usize, channels: usize) -> bool {
    matches!((channel, channels), (2, 3) | (2 | 3, 6..))
}

#[cfg(all(feature = "device", not(target_arch = "wasm32")))]
mod native {
    use std::sync::Arc;
    use std::time::Instant;

    use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};

    use super::{AudioDeviceState, SampleFromF32, write_output};
    use crate::flow::Watch;
    use crate::keeper::{Facts, Keeper, Lost, Outputs, Pace};
    use crate::{AudioError, AudioMixer};

    /// Opens the output the system plays on. The first answer says how that went, and it's tried again either way.
    pub fn start(mixer: Arc<AudioMixer>, state: Arc<AudioDeviceState>) -> (Keeper, Result<(), AudioError>) {
        mixer.begin_reading_ahead();
        Keeper::start(System { mixer: mixer.clone(), state }, mixer, Pace::USUAL)
    }

    struct System {
        mixer: Arc<AudioMixer>,
        state: Arc<AudioDeviceState>,
    }

    impl Outputs for System {
        type Stream = cpal::Stream;

        fn chosen(&mut self) -> Option<String> {
            cpal::default_host().default_output_device()?.name().ok()
        }

        fn open(&mut self, lost: Lost, facts: &Arc<Facts>) -> Result<(cpal::Stream, u32, u16), AudioError> {
            let device = cpal::default_host()
                .default_output_device()
                .ok_or_else(|| AudioError::Unsupported("no default audio output device".into()))?;
            let supported = device
                .default_output_config()
                .map_err(|e| AudioError::Device(format!("output config: {e}")))?;
            let sample_rate = supported.sample_rate().0.max(1);
            let mut config = supported.config();
            // On other systems this would be the size of a block, and not how much is kept.
            let reserve = facts.reserve.load(std::sync::atomic::Ordering::Relaxed);
            if cfg!(windows) && reserve > 0 {
                config.buffer_size = cpal::BufferSize::Fixed(sample_rate * reserve / 1000);
            }
            let channels = config.channels;
            if channels == 0 {
                return Err(AudioError::Unsupported(
                    "audio output device reported 0 channels".into(),
                ));
            }
            self.mixer.set_sample_rate(sample_rate);
            let stream = match supported.sample_format() {
                cpal::SampleFormat::F32 => self.stream::<f32>(&device, &config, lost, facts),
                cpal::SampleFormat::I16 => self.stream::<i16>(&device, &config, lost, facts),
                cpal::SampleFormat::U16 => self.stream::<u16>(&device, &config, lost, facts),
                _ => Err(AudioError::Unsupported(
                    "unsupported output sample format".into(),
                )),
            }?;
            Ok((stream, sample_rate, channels))
        }

        fn play(&mut self, stream: &cpal::Stream, plays: bool) -> Result<(), AudioError> {
            if plays {
                stream.play().map_err(|e| AudioError::Device(format!("play: {e}")))
            } else {
                // Not every system can. The stream writes silence while the device is paused.
                _ = stream.pause();
                Ok(())
            }
        }
    }

    impl System {
        fn stream<T>(
            &self,
            device: &cpal::Device,
            config: &cpal::StreamConfig,
            lost: Lost,
            facts: &Arc<Facts>,
        ) -> Result<cpal::Stream, AudioError>
        where
            T: cpal::SizedSample + SampleFromF32 + Send + 'static,
        {
            let mut scratch = Vec::<f32>::with_capacity(4096 * 2);
            let (mixer, state, facts) = (self.mixer.clone(), self.state.clone(), facts.clone());
            let channels = config.channels as usize;
            let mut comes_first = false;
            let mut watch = Watch::new(facts.counts.clone(), config.sample_rate.0);
            device
                .build_output_stream(
                    config,
                    move |data: &mut [T], _| {
                        if !std::mem::replace(&mut comes_first, true) {
                            crate::priority::first();
                        }
                        facts.note_asked();
                        if cfg!(windows) {
                            watch.begin(data.len() / channels, Instant::now());
                        }
                        let _ = write_output(data, channels, &mixer, &state, &mut scratch);
                        if cfg!(windows) {
                            watch.end(Instant::now());
                        }
                    },
                    move |error| {
                        // On Windows a stream ends after any error, elsewhere it may only have missed a moment.
                        if cfg!(windows) || matches!(error, cpal::StreamError::DeviceNotAvailable) {
                            lost.tell();
                        }
                    },
                    None,
                )
                .map_err(|e| AudioError::Device(format!("build stream: {e}")))
        }
    }
}

#[cfg(test)]
mod lifecycle_tests {
    use super::*;
    use crate::{AudioBus, Sound};

    fn ramp(frames: usize, rate: u32) -> Sound {
        let mut samples = vec![0.0f32; frames * 2];
        for i in 0..frames {
            let v = i as f32 / 1000.0;
            samples[i * 2] = v;
            samples[i * 2 + 1] = v;
        }
        Sound::from_levels(&samples, rate, "ramp").unwrap()
    }

    fn playing(pan: f32) -> AudioMixer {
        let mixer = AudioMixer::new(48_000);
        let sound = Sound::from_levels(&vec![0.5; 9600], 48_000, "tone").unwrap();
        mixer.play(Some(&sound), AudioBus::Effects, 1.0, 1.0, pan, true);
        mixer
    }

    fn pull_f32(
        frames: usize,
        channels: usize,
        mixer: &AudioMixer,
        state: &AudioDeviceState,
    ) -> (bool, Vec<f32>) {
        let mut data = vec![9.0f32; frames * channels];
        let heard = write_output(&mut data, channels, mixer, state, &mut Vec::new());
        (heard, data)
    }

    #[test]
    fn a_mono_output_hears_a_sound_panned_to_either_side() {
        let state = AudioDeviceState::default();
        for pan in [-1.0, 1.0] {
            let (heard, out) = pull_f32(64, 1, &playing(pan), &state);
            assert!(heard);
            assert!(
                out.iter().all(|s| *s > 0.0 && *s <= 0.5 + 1.0e-4),
                "pan {pan} is not heard on mono: {:?}",
                &out[..4]
            );
        }
        // Mono is the mean of the two stereo channels the mixer made
        let (_, stereo) = pull_f32(64, 2, &playing(-0.5), &state);
        let (_, mono) = pull_f32(64, 1, &playing(-0.5), &state);
        assert!((mono[0] - (stereo[0] + stereo[1]) * 0.5).abs() < 1.0e-5);
    }

    #[test]
    fn more_than_two_channels_get_left_and_right_in_turn_and_a_paused_device_is_silent() {
        let state = AudioDeviceState::default();
        let (heard, out) = pull_f32(64, 4, &playing(-1.0), &state);
        assert!(heard);
        for frame in out.chunks(4) {
            assert!(frame[0] > 0.0 && frame[2] > 0.0, "left channels");
            assert_eq!((frame[1], frame[3]), (0.0, 0.0), "right channels");
        }
        // What is all on one side comes half as loud from the speaker in the middle, whichever side it is.
        for (pan, loud, quiet) in [(-1.0, 0, 1), (1.0, 1, 0)] {
            for channels in [3, 6, 8] {
                let (_, out) = pull_f32(64, channels, &playing(pan), &state);
                for frame in out.chunks(channels) {
                    assert!(frame[loud] > 0.0 && frame[quiet] == 0.0);
                    assert!((frame[2] - frame[loud] * 0.5).abs() < 1.0e-5, "{channels} channels, {pan}");
                    if channels >= 6 {
                        assert!((frame[3] - frame[2]).abs() < 1.0e-5);
                        assert_eq!((frame[4], frame[5]), (frame[0], frame[1]), "behind the listener");
                    }
                }
            }
        }
        assert!(state.try_pause());
        for channels in [1, 2, 6] {
            let (heard, silent) = pull_f32(64, channels, &playing(0.0), &state);
            assert!(!heard);
            assert!(
                silent.iter().all(|s| *s == 0.0),
                "{channels} channels paused"
            );
        }
        assert!(state.try_resume());
        assert!(state.try_stop());
        let (heard, late) = pull_f32(64, 2, &playing(0.0), &state);
        assert!(!heard);
        assert!(late.iter().all(|s| *s == 0.0));
    }

    #[test]
    fn callback_renders_at_negotiated_sample_rate_with_deterministic_timing() {
        let mixer = Arc::new(AudioMixer::new(48_000));
        mixer.set_sample_rate(44_100);
        assert_eq!(mixer.sample_rate(), 44_100);
        mixer.play(Some(&ramp(1000, 44_100)), AudioBus::Effects, 1.0, 1.0, 0.0, false);

        let state = AudioDeviceState::new();
        let (heard, samples) = pull_f32(16, 2, &mixer, &state);
        assert!(heard);
        assert_eq!(samples.len(), 32);
        for frame in 0..16 {
            let expected = frame as f32 / 1000.0;
            assert!((samples[frame * 2] - expected).abs() < 1.0e-4);
            assert!((samples[frame * 2 + 1] - samples[frame * 2]).abs() < 1.0e-4);
        }
    }

    #[test]
    fn nothing_playing_is_silence_and_reports_false() {
        let mixer = Arc::new(AudioMixer::new(48_000));
        let state = AudioDeviceState::new();
        let (heard, samples) = pull_f32(8, 2, &mixer, &state);
        assert!(!heard);
        assert!(samples.iter().all(|s| *s == 0.0));
    }

    #[test]
    fn paused_callback_holds_position_and_resume_continues_at_exact_frame() {
        let mixer = Arc::new(AudioMixer::new(48_000));
        let handle = mixer.play(Some(&ramp(1000, 48_000)), AudioBus::Effects, 1.0, 1.0, 0.0, true);
        let state = AudioDeviceState::new();

        let (heard, _) = pull_f32(10, 2, &mixer, &state);
        assert!(heard);

        assert!(state.try_pause());
        assert!(!state.try_pause(), "second pause must be a no-op");
        for _ in 0..5 {
            let (heard, silent) = pull_f32(32, 2, &mixer, &state);
            assert!(!heard);
            assert!(silent.iter().all(|s| *s == 0.0));
        }
        assert!(mixer.is_playing(handle));

        assert!(state.try_resume());
        assert!(!state.try_resume(), "second resume must be a no-op");
        let (heard, resumed) = pull_f32(4, 2, &mixer, &state);
        assert!(heard);
        assert!((resumed[0] - 10.0 / 1000.0).abs() < 1.0e-4);
        assert!((resumed[6] - 13.0 / 1000.0).abs() < 1.0e-4);
    }

    #[test]
    fn stop_clears_voices_prevents_further_mix_and_is_idempotent() {
        let mixer = Arc::new(AudioMixer::new(48_000));
        mixer.play(Some(&ramp(1000, 48_000)), AudioBus::Effects, 1.0, 1.0, 0.0, false);
        let mut device = AudioDevice::disabled(mixer.clone());

        assert!(device.stop().is_ok());
        assert!(device.stop().is_ok(), "second stop must be a no-op");
        assert!(device.is_stopped());
        assert_eq!(mixer.playing(), 0);
        assert!(!device.state.try_pause());
        assert!(!device.state.try_resume());

        let (heard, late) = pull_f32(16, 2, &mixer, &device.state);
        assert!(!heard);
        assert!(late.iter().all(|s| *s == 0.0));
    }

    #[test]
    fn disabled_and_says_off_keep_mixer_usable_and_track_pause_resume() {
        assert!(AudioDevice::says_off(Some("off")));
        assert!(AudioDevice::says_off(Some("OFF")));
        assert!(AudioDevice::says_off(Some(" off ")));
        assert!(!AudioDevice::says_off(Some("on")));
        assert!(!AudioDevice::says_off(Some("")));
        assert!(!AudioDevice::says_off(None));

        let mixer = Arc::new(AudioMixer::new(48_000));
        let dev = AudioDevice::open_or_disabled(mixer.clone(), false);
        assert!(!dev.is_open());
        assert_eq!(dev.sample_rate(), None);
        assert_eq!(dev.channels(), None);
        assert_eq!(dev.mixer().sample_rate(), 48_000);
        assert!(dev.pause().is_ok());
        assert!(dev.is_paused());
        assert!(dev.resume().is_ok());
        assert!(!dev.is_paused());
        assert!(!dev.needs_unlock());
        assert!(dev.unlock().is_ok());
    }

    #[test]
    fn worklet_chunk_fill_matches_paused_stopped_and_active_mixer_semantics() {
        let mixer = Arc::new(AudioMixer::new(48_000));
        let state = AudioDeviceState::new();
        let mut chunk = vec![7.0f32; WORKLET_CHUNK_FRAMES * 2];

        assert!(!fill_worklet_chunk(&mixer, &state, &mut chunk));
        assert!(chunk.iter().all(|s| *s == 0.0));

        let handle = mixer.play(Some(&ramp(2000, 48_000)), AudioBus::Effects, 1.0, 1.0, 0.0, false);
        assert!(fill_worklet_chunk(&mixer, &state, &mut chunk));
        assert!((chunk[0] - 0.0).abs() < 1.0e-5);
        assert!((chunk[2] - 1.0 / 1000.0).abs() < 1.0e-4);

        assert!(state.try_pause());
        chunk.fill(7.0);
        assert!(!fill_worklet_chunk(&mixer, &state, &mut chunk));
        assert!(chunk.iter().all(|s| *s == 0.0));
        assert!(mixer.is_playing(handle));

        assert!(state.try_resume());
        assert!(fill_worklet_chunk(&mixer, &state, &mut chunk));
        assert!(
            (chunk[0] - WORKLET_CHUNK_FRAMES as f32 / 1000.0).abs() < 1.0e-4,
            "worklet resume must continue at frame {WORKLET_CHUNK_FRAMES}, got {}",
            chunk[0]
        );

        assert!(state.try_stop());
        chunk.fill(7.0);
        assert!(!fill_worklet_chunk(&mixer, &state, &mut chunk));
        assert!(chunk.iter().all(|s| *s == 0.0));
    }
}

#[cfg(all(feature = "device", target_arch = "wasm32"))]
mod web {
    use std::cell::RefCell;
    use std::rc::Rc;
    use std::sync::Arc;

    use js_sys::{Array, Float32Array, Uint8Array};
    use wasm_bindgen::closure::Closure;
    use wasm_bindgen::{JsCast, JsValue};
    use wasm_bindgen_futures::{JsFuture, spawn_local};
    use web_sys::{
        AudioContext, AudioContextState, AudioWorkletNode, AudioWorkletNodeOptions, Blob,
        BlobPropertyBag, MessageEvent, MessagePort, ScriptProcessorNode, Url,
    };

    use super::{AudioDeviceState, WORKLET_CHUNK_FRAMES, fill_worklet_chunk};
    use crate::{AudioError, AudioMixer};

    const GESTURE_EVENTS: [&str; 4] = ["pointerdown", "mousedown", "keydown", "touchstart"];
    const WORKLET_PROCESSOR_NAME: &str = "horizon-audio-mixer-v1";
    const WORKLET_CTRL_PAUSE: i32 = -1;
    const WORKLET_CTRL_RESUME: i32 = -2;
    const WORKLET_CTRL_STOP: i32 = -3;
    const WORKLET_POOL_SIZE: usize = 3;

    // Self-contained AudioWorkletProcessor using a fixed planar ring buffer and a closed loop of
    // 3 transferred stereo interleaved Float32Array chunks (12 KiB total, zero steady-state GC).
    // Control codes from main thread: -1 = pause (hold ring position), -2 = resume, -3 = stop.
    // Data messages from main thread: [kind (0=silence, 1=audio), frames, Float32Array].
    // Refill requests to main thread: [frames, Float32Array] (transfers buffer back for reuse).
    const WORKLET_PROCESSOR_SOURCE: &str = r#"
const RING_FRAMES = 4096;
const CHUNK_FRAMES = 512;
const TARGET_FRAMES = 1024;
const POOL_SIZE = 3;

class HorizonAudioProcessor extends AudioWorkletProcessor {
  constructor() {
    super();
    this.ringL = new Float32Array(RING_FRAMES);
    this.ringR = new Float32Array(RING_FRAMES);
    this.readIdx = 0;
    this.writeIdx = 0;
    this.available = 0;
    this.requested = 0;
    this.paused = false;
    this.stopped = false;
    this.freeBufs = [];

    this.port.onmessage = (ev) => {
      const msg = ev.data;
      if (typeof msg === "number") {
        if (msg === -1) {
          this.paused = true;
        } else if (msg === -2) {
          this.paused = false;
          this.maybeRequest();
        } else if (msg === -3) {
          this.stopped = true;
          this.available = 0;
          this.requested = 0;
          this.freeBufs.length = 0;
        }
        return;
      }
      if (!Array.isArray(msg) || msg.length !== 3) {
        return;
      }
      const kind = msg[0] | 0;
      const frames = msg[1] | 0;
      const buf = msg[2];
      if (frames > 0) {
        this.requested = Math.max(0, this.requested - frames);
      }
      if (!this.stopped && frames > 0) {
        const room = RING_FRAMES - this.available;
        const count = Math.min(frames, room);
        let w = this.writeIdx;
        if (kind === 1 && buf && buf.length >= count * 2) {
          for (let i = 0; i < count; i++) {
            const l = buf[i * 2];
            const r = buf[i * 2 + 1];
            this.ringL[w] = l < -1 ? -1 : (l > 1 ? 1 : l);
            this.ringR[w] = r < -1 ? -1 : (r > 1 ? 1 : r);
            w = (w + 1) % RING_FRAMES;
          }
        } else {
          for (let i = 0; i < count; i++) {
            this.ringL[w] = 0;
            this.ringR[w] = 0;
            w = (w + 1) % RING_FRAMES;
          }
        }
        this.writeIdx = w;
        this.available += count;
      }
      if (!this.stopped && buf && this.freeBufs.length < POOL_SIZE) {
        this.freeBufs.push(buf);
      }
      if (!this.stopped && !this.paused) {
        this.maybeRequest();
      }
    };
  }

  maybeRequest() {
    while (
      !this.stopped &&
      !this.paused &&
      this.freeBufs.length > 0 &&
      this.available + this.requested < TARGET_FRAMES &&
      this.available + this.requested + CHUNK_FRAMES <= RING_FRAMES
    ) {
      const buf = this.freeBufs.pop();
      this.requested += CHUNK_FRAMES;
      try {
        this.port.postMessage([CHUNK_FRAMES, buf], [buf.buffer]);
      } catch (_) {
        this.requested = Math.max(0, this.requested - CHUNK_FRAMES);
        this.freeBufs.push(buf);
        break;
      }
    }
  }

  process(_inputs, outputs) {
    if (this.stopped) {
      return false;
    }
    const output = outputs[0];
    if (!output || output.length === 0) {
      return true;
    }
    const chCount = output.length;
    const len = output[0].length;
    if (this.paused) {
      for (let ch = 0; ch < chCount; ch++) {
        output[ch].fill(0);
      }
      return true;
    }
    const n = Math.min(len, this.available);
    let r = this.readIdx;
    if (chCount === 1) {
      const mono = output[0];
      for (let i = 0; i < n; i++) {
        mono[i] = (this.ringL[r] + this.ringR[r]) * 0.5;
        r = (r + 1) % RING_FRAMES;
      }
      if (n < len) {
        mono.fill(0, n);
      }
    } else {
      for (let i = 0; i < n; i++) {
        const l = this.ringL[r];
        const rv = this.ringR[r];
        for (let ch = 0; ch < chCount; ch++) {
          output[ch][i] = (ch & 1) === 0 ? l : rv;
        }
        r = (r + 1) % RING_FRAMES;
      }
      if (n < len) {
        for (let ch = 0; ch < chCount; ch++) {
          output[ch].fill(0, n);
        }
      }
    }
    this.readIdx = r;
    this.available -= n;
    this.maybeRequest();
    return true;
  }
}

try {
  registerProcessor("horizon-audio-mixer-v1", HorizonAudioProcessor);
} catch (_) {}
"#;

    struct WebScratch {
        interleaved: Vec<f32>,
        left: Vec<f32>,
        right: Vec<f32>,
    }

    impl WebScratch {
        fn new(frames: usize) -> Self {
            Self {
                interleaved: vec![0.0; frames * 2],
                left: vec![0.0; frames],
                right: vec![0.0; frames],
            }
        }

        fn resize(&mut self, frames: usize) {
            let needed = frames * 2;
            if self.interleaved.len() != needed {
                self.interleaved.resize(needed, 0.0);
            }
            if self.left.len() != frames {
                self.left.resize(frames, 0.0);
            }
            if self.right.len() != frames {
                self.right.resize(frames, 0.0);
            }
        }
    }

    enum WebBackend {
        Pending,
        Worklet {
            node: AudioWorkletNode,
            port: MessagePort,
            _onmessage: Closure<dyn FnMut(MessageEvent)>,
        },
        Script {
            node: ScriptProcessorNode,
            _callback: Closure<dyn FnMut(web_sys::AudioProcessingEvent)>,
        },
        Stopped,
    }

    impl WebBackend {
        fn post_control(&self, code: i32) {
            if let Self::Worklet { port, .. } = self {
                let _ = port.post_message(&JsValue::from_f64(code as f64));
            }
        }

        fn teardown(&mut self) {
            match std::mem::replace(self, Self::Stopped) {
                Self::Worklet {
                    node,
                    port,
                    _onmessage,
                } => {
                    let _ = port.post_message(&JsValue::from_f64(WORKLET_CTRL_STOP as f64));
                    port.set_onmessage(None);
                    port.close();
                    let _ = node.disconnect();
                    drop(_onmessage);
                }
                Self::Script { node, _callback } => {
                    node.set_onaudioprocess(None);
                    let _ = node.disconnect();
                    drop(_callback);
                }
                Self::Pending | Self::Stopped => {}
            }
        }
    }

    pub struct WebDevice {
        context: AudioContext,
        backend: Rc<RefCell<WebBackend>>,
        gesture_listeners: Vec<(&'static str, Closure<dyn FnMut(web_sys::Event)>)>,
        state: Arc<AudioDeviceState>,
        pub sample_rate: u32,
        pub channels: u16,
    }

    impl WebDevice {
        pub fn new(
            mixer: Arc<AudioMixer>,
            state: Arc<AudioDeviceState>,
        ) -> Result<Self, AudioError> {
            let context = AudioContext::new()
                .map_err(|e| AudioError::Device(format!("AudioContext: {e:?}")))?;
            let sample_rate = context.sample_rate().round().max(1.0) as u32;
            mixer.set_sample_rate(sample_rate);

            let backend = Rc::new(RefCell::new(WebBackend::Pending));

            // Prefer AudioWorklet (zero ScriptProcessorNode deprecation warning on modern browsers).
            // Fall back to ScriptProcessorNode only when AudioWorklet or Blob module loading is
            // unavailable or fails at runtime.
            match start_worklet_module(&context) {
                Ok((promise, blob_url)) => {
                    let ctx_async = context.clone();
                    let mixer_async = mixer.clone();
                    let state_async = state.clone();
                    let backend_async = backend.clone();
                    spawn_local(async move {
                        let loaded = JsFuture::from(promise).await;
                        let _ = Url::revoke_object_url(&blob_url);
                        if state_async.is_stopped() {
                            return;
                        }
                        match loaded {
                            Ok(_) => {
                                if let Err(err) = install_worklet_node(
                                    &ctx_async,
                                    mixer_async.clone(),
                                    state_async.clone(),
                                    &backend_async,
                                ) {
                                    warn_fallback(&format!(
                                        "AudioWorklet node init failed ({err}); falling back to ScriptProcessorNode"
                                    ));
                                    let _ = install_script_processor(
                                        &ctx_async,
                                        mixer_async,
                                        state_async,
                                        &backend_async,
                                    );
                                }
                            }
                            Err(err) => {
                                warn_fallback(&format!(
                                    "AudioWorklet module load failed ({err:?}); falling back to ScriptProcessorNode"
                                ));
                                let _ = install_script_processor(
                                    &ctx_async,
                                    mixer_async,
                                    state_async,
                                    &backend_async,
                                );
                            }
                        }
                    });
                }
                Err(reason) => {
                    warn_fallback(&format!(
                        "AudioWorklet unavailable ({reason}); falling back to ScriptProcessorNode"
                    ));
                    install_script_processor(&context, mixer.clone(), state.clone(), &backend)?;
                }
            }

            let mut gesture_listeners = Vec::new();
            if let Some(window) = web_sys::window() {
                for event_name in GESTURE_EVENTS {
                    let ctx = context.clone();
                    let st = state.clone();
                    let listener = Closure::<dyn FnMut(web_sys::Event)>::new(move |_| {
                        if !st.is_paused()
                            && !st.is_stopped()
                            && ctx.state() == AudioContextState::Suspended
                        {
                            let _ = ctx.resume();
                        }
                    });
                    if window
                        .add_event_listener_with_callback(
                            event_name,
                            listener.as_ref().unchecked_ref(),
                        )
                        .is_ok()
                    {
                        gesture_listeners.push((event_name, listener));
                    }
                }
            }

            Ok(Self {
                context,
                backend,
                gesture_listeners,
                state,
                sample_rate,
                channels: 2,
            })
        }

        pub fn needs_unlock(&self) -> bool {
            !self.state.is_paused()
                && !self.state.is_stopped()
                && self.context.state() == AudioContextState::Suspended
        }

        pub fn unlock(&self) -> Result<(), AudioError> {
            if self.needs_unlock() {
                let _ = self.context.resume();
            }
            Ok(())
        }

        pub fn pause(&self) -> Result<(), AudioError> {
            self.backend.borrow().post_control(WORKLET_CTRL_PAUSE);
            let _ = self.context.suspend();
            Ok(())
        }

        pub fn resume(&self) -> Result<(), AudioError> {
            let _ = self.context.resume();
            self.backend.borrow().post_control(WORKLET_CTRL_RESUME);
            Ok(())
        }

        pub fn stop(&mut self) -> Result<(), AudioError> {
            let _ = self.state.try_stop();
            self.backend.borrow_mut().teardown();
            if let Some(window) = web_sys::window() {
                for (name, listener) in self.gesture_listeners.drain(..) {
                    let _ = window.remove_event_listener_with_callback(
                        name,
                        listener.as_ref().unchecked_ref(),
                    );
                }
            } else {
                self.gesture_listeners.clear();
            }
            if self.context.state() != AudioContextState::Closed {
                let _ = self.context.close();
            }
            Ok(())
        }
    }

    impl Drop for WebDevice {
        fn drop(&mut self) {
            let _ = self.stop();
        }
    }

    fn warn_fallback(msg: &str) {
        web_sys::console::warn_1(&JsValue::from_str(&format!("[horizon-audio] {msg}")));
    }

    fn start_worklet_module(context: &AudioContext) -> Result<(js_sys::Promise, String), String> {
        let base: &web_sys::BaseAudioContext = context.as_ref();
        let worklet = base
            .audio_worklet()
            .map_err(|e| format!("audioWorklet property: {e:?}"))?;
        let parts = Array::new();
        let bytes = Uint8Array::from(WORKLET_PROCESSOR_SOURCE.as_bytes());
        parts.push(&bytes.into());
        let bag = BlobPropertyBag::new();
        bag.set_type("application/javascript");
        let blob = Blob::new_with_u8_array_sequence_and_options(&parts, &bag)
            .map_err(|e| format!("Blob: {e:?}"))?;
        let url =
            Url::create_object_url_with_blob(&blob).map_err(|e| format!("createObjectURL: {e:?}"))?;
        match worklet.add_module(&url) {
            Ok(promise) => Ok((promise, url)),
            Err(e) => {
                let _ = Url::revoke_object_url(&url);
                Err(format!("addModule: {e:?}"))
            }
        }
    }

    fn send_worklet_chunk(
        port: &MessagePort,
        mixer: &AudioMixer,
        state: &AudioDeviceState,
        scratch: &mut [f32],
        frames: usize,
        buf: Float32Array,
    ) {
        let kind = if frames == 0 {
            0
        } else {
            let needed = frames * 2;
            let active = fill_worklet_chunk(mixer, state, &mut scratch[..needed]);
            if active {
                buf.copy_from(&scratch[..needed]);
                1
            } else {
                0
            }
        };
        let msg = Array::new_with_length(3);
        msg.set(0, JsValue::from_f64(kind as f64));
        msg.set(1, JsValue::from_f64(frames as f64));
        let transfer = Array::new_with_length(1);
        transfer.set(0, buf.buffer().into());
        msg.set(2, buf.into());
        let _ = port.post_message_with_transferable(&msg, &transfer);
    }

    fn install_worklet_node(
        context: &AudioContext,
        mixer: Arc<AudioMixer>,
        state: Arc<AudioDeviceState>,
        backend: &Rc<RefCell<WebBackend>>,
    ) -> Result<(), AudioError> {
        let options = AudioWorkletNodeOptions::new();
        options.set_number_of_inputs(0);
        options.set_number_of_outputs(1);
        let output_channels = Array::new_with_length(1);
        output_channels.set(0, JsValue::from_f64(2.0));
        options.set_output_channel_count(&output_channels.into());

        let base: &web_sys::BaseAudioContext = context.as_ref();
        let node = AudioWorkletNode::new_with_options(base, WORKLET_PROCESSOR_NAME, &options)
            .map_err(|e| AudioError::Device(format!("AudioWorkletNode: {e:?}")))?;
        let port = node
            .port()
            .map_err(|e| AudioError::Device(format!("AudioWorkletNode.port: {e:?}")))?;

        let scratch = Rc::new(RefCell::new(vec![0.0f32; WORKLET_CHUNK_FRAMES * 2]));
        let port_cb = port.clone();
        let mixer_cb = mixer.clone();
        let state_cb = state.clone();
        let onmessage = Closure::<dyn FnMut(MessageEvent)>::new(move |event: MessageEvent| {
            if state_cb.is_stopped() {
                return;
            }
            let Ok(arr) = event.data().dyn_into::<Array>() else {
                return;
            };
            if arr.length() < 2 {
                return;
            }
            let frames = arr.get(0).as_f64().unwrap_or(0.0).max(0.0) as usize;
            let Ok(buf) = arr.get(1).dyn_into::<Float32Array>() else {
                return;
            };
            let max_frames = (buf.length() as usize) / 2;
            let clamped_frames = frames.min(max_frames);
            let mut scratch = scratch.borrow_mut();
            let needed = clamped_frames * 2;
            if scratch.len() < needed {
                scratch.resize(needed, 0.0);
            }
            send_worklet_chunk(
                &port_cb,
                &mixer_cb,
                &state_cb,
                &mut scratch,
                clamped_frames,
                buf,
            );
        });

        port.set_onmessage(Some(onmessage.as_ref().unchecked_ref()));
        let destination = context.destination();
        if let Err(e) = node.connect_with_audio_node(&destination) {
            port.set_onmessage(None);
            port.close();
            let _ = node.disconnect();
            return Err(AudioError::Device(format!("connect worklet: {e:?}")));
        }

        if state.is_stopped() {
            let _ = port.post_message(&JsValue::from_f64(WORKLET_CTRL_STOP as f64));
            port.set_onmessage(None);
            port.close();
            let _ = node.disconnect();
            return Ok(());
        }

        // Prime the worklet with a fixed closed-loop pool of 3 buffers (12 KiB total).
        let mut init_scratch = vec![0.0f32; WORKLET_CHUNK_FRAMES * 2];
        if state.is_paused() {
            let _ = port.post_message(&JsValue::from_f64(WORKLET_CTRL_PAUSE as f64));
            for _ in 0..WORKLET_POOL_SIZE {
                let buf = Float32Array::new_with_length((WORKLET_CHUNK_FRAMES * 2) as u32);
                send_worklet_chunk(&port, &mixer, &state, &mut init_scratch, 0, buf);
            }
        } else {
            for i in 0..WORKLET_POOL_SIZE {
                let buf = Float32Array::new_with_length((WORKLET_CHUNK_FRAMES * 2) as u32);
                let frames = if i < 2 { WORKLET_CHUNK_FRAMES } else { 0 };
                send_worklet_chunk(&port, &mixer, &state, &mut init_scratch, frames, buf);
            }
        }

        let mut slot = backend.borrow_mut();
        slot.teardown();
        *slot = WebBackend::Worklet {
            node,
            port,
            _onmessage: onmessage,
        };
        Ok(())
    }

    // Legacy fallback only when AudioWorklet is unsupported or fails to initialize.
    fn install_script_processor(
        context: &AudioContext,
        mixer: Arc<AudioMixer>,
        state: Arc<AudioDeviceState>,
        backend: &Rc<RefCell<WebBackend>>,
    ) -> Result<(), AudioError> {
        if state.is_stopped() {
            return Ok(());
        }
        // 1024 frames, 0 input channels, 2 output channels.
        let processor = context
            .create_script_processor_with_buffer_size_and_number_of_input_channels_and_number_of_output_channels(1024, 0, 2)
            .map_err(|e| AudioError::Device(format!("create_script_processor: {e:?}")))?;

        let scratch = Rc::new(RefCell::new(WebScratch::new(1024)));
        let mixer_cb = mixer;
        let state_cb = state.clone();
        let callback = Closure::<dyn FnMut(web_sys::AudioProcessingEvent)>::new(
            move |event: web_sys::AudioProcessingEvent| {
                let Ok(output) = event.output_buffer() else {
                    return;
                };
                let frames = output.length() as usize;
                if frames == 0 {
                    return;
                }
                let mut scratch = scratch.borrow_mut();
                scratch.resize(frames);
                let WebScratch {
                    interleaved,
                    left,
                    right,
                } = &mut *scratch;
                if fill_worklet_chunk(&mixer_cb, &state_cb, interleaved) {
                    for i in 0..frames {
                        left[i] = interleaved[i * 2];
                        right[i] = interleaved[i * 2 + 1];
                    }
                } else {
                    left.fill(0.0);
                    right.fill(0.0);
                }
                let _ = output.copy_to_channel(&scratch.left, 0);
                if output.number_of_channels() > 1 {
                    let _ = output.copy_to_channel(&scratch.right, 1);
                }
            },
        );

        processor.set_onaudioprocess(Some(callback.as_ref().unchecked_ref()));
        let destination = context.destination();
        if let Err(e) = processor.connect_with_audio_node(&destination) {
            processor.set_onaudioprocess(None);
            let _ = processor.disconnect();
            return Err(AudioError::Device(format!("connect script processor: {e:?}")));
        }

        let mut slot = backend.borrow_mut();
        slot.teardown();
        *slot = WebBackend::Script {
            node: processor,
            _callback: callback,
        };
        Ok(())
    }
}
