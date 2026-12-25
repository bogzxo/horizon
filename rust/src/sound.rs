//! Engine, scene, and content integration for [`horizon_audio`].
//!
//! Importing this module does not start audio or open OS hardware. Hosts activate audio
//! explicitly via [`activate_host`] (or applications opt in via [`install`] / [`install_offline`]),
//! forward visibility/gesture lifecycle via [`on_host_hidden`], [`on_user_gesture`], and
//! [`shutdown_host`], and access deterministic offline mixing via [`AudioSystem::mix_offline`].

#[cfg(not(feature = "audio"))]
use crate::GameEngine;

/// Default output and offline sample rate, matching C# `AudioDevice`.
pub const DEFAULT_SAMPLE_RATE: u32 = 48_000;

/// Controls whether audio opens a platform output device or runs offline.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum AudioMode {
    /// Open the platform audio device for `RunMode::Game` (unless `HORIZON_AUDIO=off`),
    /// and stay offline (mixer only) for `RunMode::Application` or when no device is available.
    #[default]
    Auto,
    /// Attempt to open the platform audio device regardless of `RunMode` (unless `HORIZON_AUDIO=off`),
    /// falling back to an offline mixer if no device is available.
    Device,
    /// Never open a platform audio device; keep a deterministic offline mixer only.
    Offline,
}

/// Configuration for installing audio resources on a [`GameEngine`] or [`crate::scene::Resources`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AudioConfig {
    pub mode: AudioMode,
    pub sample_rate: u32,
}

impl Default for AudioConfig {
    fn default() -> Self {
        Self {
            mode: AudioMode::Auto,
            sample_rate: DEFAULT_SAMPLE_RATE,
        }
    }
}

impl AudioConfig {
    pub fn auto() -> Self {
        Self::default()
    }

    pub fn device() -> Self {
        Self {
            mode: AudioMode::Device,
            ..Self::default()
        }
    }

    pub fn offline() -> Self {
        Self {
            mode: AudioMode::Offline,
            ..Self::default()
        }
    }

    pub fn with_sample_rate(mut self, sample_rate: u32) -> Self {
        self.sample_rate = sample_rate.max(1);
        self
    }
}

#[cfg(feature = "audio")]
mod imp {
    use std::sync::Arc;
    use std::time::{Duration, Instant};

    use glam::Vec2;
    use horizon_audio::{AudioDevice, AudioError, AudioListener2D, AudioMixer};
    use horizon_scene::{Resources, World};

    use super::{AudioConfig, AudioMode};
    use crate::core::{log_debug, log_info};
    use crate::{GameEngine, RunMode, SceneContext};

    /// Engine audio service owning the shared [`AudioMixer`] and platform [`AudioDevice`].
    pub struct AudioSystem {
        mixer: Arc<AudioMixer>,
        device: AudioDevice,
        config: AudioConfig,
        user_paused: bool,
        host_paused: bool,
        held: bool,
        offline_locked: bool,
        last_generation: Option<u64>,
        explicit_listener: Option<Vec2>,
        /// The breaks that the log knows of, and when it was told.
        told: (u64, Option<Instant>),
    }

    impl AudioSystem {
        /// Creates a new audio system according to `config`.
        pub fn new(config: AudioConfig) -> Self {
            Self::with_run_mode(config, RunMode::Game)
        }

        /// Creates a new audio system honoring `run_mode` when `config.mode == AudioMode::Auto`.
        pub fn with_run_mode(config: AudioConfig, run_mode: RunMode) -> Self {
            let sample_rate = config.sample_rate.max(1);
            let mixer = Arc::new(AudioMixer::new(sample_rate));
            let offline_locked = config.mode == AudioMode::Offline
                || (config.mode == AudioMode::Auto && run_mode == RunMode::Application);
            let device = if offline_locked {
                AudioDevice::disabled(mixer.clone())
            } else {
                AudioDevice::open_or_disabled(mixer.clone(), true)
            };
            Self {
                mixer,
                device,
                config,
                user_paused: false,
                host_paused: false,
                held: false,
                offline_locked,
                last_generation: None,
                explicit_listener: None,
                told: (0, None),
            }
        }

        /// Creates a deterministic offline audio system with no OS audio backend.
        pub fn offline(sample_rate: u32) -> Self {
            Self::new(AudioConfig::offline().with_sample_rate(sample_rate))
        }

        pub fn mixer(&self) -> &Arc<AudioMixer> {
            &self.mixer
        }

        pub fn device(&self) -> &AudioDevice {
            &self.device
        }

        pub fn config(&self) -> AudioConfig {
            self.config
        }

        /// Whether a real-time OS or browser audio device is active.
        pub fn is_open(&self) -> bool {
            self.device.is_open()
        }

        /// Whether the device has been shut down and stopped.
        pub fn is_stopped(&self) -> bool {
            self.device.is_stopped()
        }

        /// Whether playback is currently paused (by either application or host occlusion).
        pub fn is_paused(&self) -> bool {
            self.user_paused || self.host_paused || self.held || self.device.is_paused()
        }

        pub fn sample_rate(&self) -> u32 {
            self.device
                .sample_rate()
                .unwrap_or_else(|| self.mixer.sample_rate())
        }

        /// Pauses playback until [`Self::resume`] is called.
        pub fn pause(&mut self) {
            self.user_paused = true;
            self.sync_pause();
        }

        /// Resumes playback if not paused by the host (e.g. minimized/occluded).
        pub fn resume(&mut self) {
            self.user_paused = false;
            self.sync_pause();
        }

        /// Host-controlled pause (occlusion, minimize, background lifecycle).
        pub fn set_host_paused(&mut self, paused: bool) {
            self.host_paused = paused;
            self.sync_pause();
        }

        /// Silent and at the same place while a script is stopped in the middle of a step.
        pub(crate) fn set_held(&mut self, held: bool) {
            if self.held != held {
                self.held = held;
                self.sync_pause();
            }
        }

        /// Unlocks browser `AudioContext` on first user gesture if not paused.
        pub fn unlock(&self) {
            if !self.user_paused && !self.host_paused && !self.held {
                let _ = self.device.unlock();
            }
        }

        /// Stops all currently playing sounds and music streams.
        pub fn stop_all(&self) {
            self.mixer.stop_all();
        }

        /// Mixes deterministically into `output` when no real-time audio device is open. While paused (by the
        /// application or the host) it writes silence and leaves the mixer where it was.
        pub fn mix_offline(&self, output: &mut [f32]) -> Result<bool, AudioError> {
            if self.device.is_wanted() {
                return Err(AudioError::Device(
                    "cannot run deterministic offline mix while an output device is open".into(),
                ));
            }
            if self.is_paused() {
                // As a paused device does: silence, and nothing moves on, so the sound is where it was on resume.
                output.fill(0.0);
                return Ok(false);
            }
            Ok(self.mixer.mix(output))
        }

        /// Renders `frames` interleaved stereo frames offline into a newly allocated buffer.
        pub fn render_offline_frames(&self, frames: usize) -> Result<Vec<f32>, AudioError> {
            let mut output = vec![0.0f32; frames.saturating_mul(2)];
            self.mix_offline(&mut output)?;
            Ok(output)
        }

        /// Says in the log when the sound has broken off, every few seconds at most.
        fn watch(&mut self) {
            #[cfg(feature = "nanite")]
            {
                // The least that an output can hold is asked for with 0.
                let reserve = crate::render3d::trial::SOUND_RESERVE.get() as u32;
                self.device.set_reserve(if reserve > 20 { reserve } else { 0 });
            }
            let quiet = self.told.1.is_none_or(|told| told.elapsed() >= Duration::from_secs(5));
            if let Some(flow) = self.device.flow().filter(|flow| quiet && flow.breaks() > self.told.0) {
                log_info!("[Sound] {flow}.");
                self.told = (flow.breaks(), Some(Instant::now()));
            }
        }

        /// Stops the device and all playing mixer voices. Safe to call multiple times.
        pub fn shutdown(&mut self) {
            if let Some(flow) = self.device.flow() {
                log_debug!("[Sound] {flow}.");
            }
            let _ = self.device.stop();
            self.mixer.stop_all();
        }

        fn activate_for_host(&mut self, run_mode: RunMode) {
            // One that waits for its output is kept, or everything that plays would end.
            if self.offline_locked || self.device.is_wanted() || self.device.is_stopped() {
                return;
            }
            let should_open = match self.config.mode {
                AudioMode::Auto => run_mode != RunMode::Application,
                AudioMode::Device => true,
                AudioMode::Offline => false,
            };
            if should_open {
                self.device = AudioDevice::open_or_disabled(self.mixer.clone(), true);
                self.sync_pause();
            }
        }

        /// Nobody but the frames of a film mixes from now on.
        fn leave_device(&mut self) {
            if !self.offline_locked {
                self.offline_locked = true;
                let _ = self.device.stop();
                self.device = AudioDevice::disabled(self.mixer.clone());
            }
        }

        fn sync_pause(&self) {
            let want_paused = self.user_paused || self.host_paused || self.held;
            if want_paused {
                let _ = self.device.pause();
            } else {
                let _ = self.device.resume();
            }
        }
    }

    impl Drop for AudioSystem {
        fn drop(&mut self) {
            self.shutdown();
        }
    }

    /// Installs [`AudioSystem`], `Arc<AudioMixer>`, and [`AudioListener2D`] into `resources`.
    pub fn install_resources(resources: &mut Resources, config: AudioConfig) -> &mut AudioSystem {
        if resources.get::<AudioSystem>().is_none() {
            let system = AudioSystem::new(config);
            let mixer = system.mixer().clone();
            resources.insert(system);
            resources.insert(mixer);
        } else if let Some(mixer) = resources.get::<AudioSystem>().map(|s| s.mixer().clone()) {
            resources.insert(mixer);
        }
        if resources.get::<AudioListener2D>().is_none() {
            resources.insert(AudioListener2D::default());
        }
        resources
            .get_mut::<AudioSystem>()
            .expect("AudioSystem inserted")
    }

    /// Installs a deterministic offline [`AudioSystem`] into `resources` without opening OS audio.
    pub fn install_offline_resources(
        resources: &mut Resources,
        sample_rate: u32,
    ) -> &mut AudioSystem {
        install_resources(
            resources,
            AudioConfig::offline().with_sample_rate(sample_rate),
        )
    }

    /// Installs or configures audio on `engine`, respecting `engine.config.mode` and sharing the
    /// mixer with any active scene world.
    pub fn install(engine: &mut GameEngine, config: AudioConfig) -> &mut AudioSystem {
        if engine.resources.get::<AudioSystem>().is_none() {
            let config = if engine.films_sound() { AudioConfig { mode: AudioMode::Offline, ..config } } else { config };
            let system = AudioSystem::with_run_mode(config, engine.config.mode);
            let mixer = system.mixer().clone();
            engine.resources.insert(system);
            engine.resources.insert(mixer);
        } else if let Some(mixer) = engine
            .resources
            .get::<AudioSystem>()
            .map(|s| s.mixer().clone())
        {
            engine.resources.insert(mixer);
        }
        if engine.resources.get::<AudioListener2D>().is_none() {
            engine.resources.insert(AudioListener2D::default());
        }
        sync_scene_audio(engine);
        engine
            .resources
            .get_mut::<AudioSystem>()
            .expect("AudioSystem inserted")
    }

    /// Installs a deterministic offline mixer on `engine` (no OS device opened, even on `run()`).
    pub fn install_offline(engine: &mut GameEngine, sample_rate: u32) -> &mut AudioSystem {
        install(engine, AudioConfig::offline().with_sample_rate(sample_rate))
    }

    /// Host hook: called once the platform window/presenter is ready (`Host::ready`).
    ///
    /// Installs or activates [`AudioSystem`] in `engine.resources` according to `engine.config.mode`
    /// and `HORIZON_AUDIO`, preserving any pre-installed offline mixer.
    pub fn activate_host(engine: &mut GameEngine) {
        let run_mode = engine.config.mode;
        let films = engine.films_sound();
        if let Some(system) = engine.resources.get_mut::<AudioSystem>() {
            if films {
                system.leave_device();
            }
            system.activate_for_host(run_mode);
            let mixer = system.mixer().clone();
            engine.resources.insert(mixer);
        } else {
            let config = if films { AudioConfig { mode: AudioMode::Offline, ..AudioConfig::auto() } } else { AudioConfig::auto() };
            let system = AudioSystem::with_run_mode(config, run_mode);
            let mixer = system.mixer().clone();
            engine.resources.insert(system);
            engine.resources.insert(mixer);
        }
        if engine.resources.get::<AudioListener2D>().is_none() {
            engine.resources.insert(AudioListener2D::default());
        }
        sync_scene_audio(engine);
    }

    /// Host hook: pauses audio when the window is occluded or minimized, and resumes on restore.
    pub fn on_host_hidden(engine: &mut GameEngine, hidden: bool) {
        if let Some(system) = engine.resources.get_mut::<AudioSystem>() {
            system.set_host_paused(hidden);
        }
    }

    /// Host hook: pauses or resumes audio on platform suspend/resume events.
    pub fn on_host_suspended(engine: &mut GameEngine, suspended: bool) {
        on_host_hidden(engine, suspended);
    }

    /// Host hook: unlocks browser `AudioContext` on user input gestures.
    pub fn on_user_gesture(engine: &GameEngine) {
        if let Some(system) = engine.resources.get::<AudioSystem>() {
            system.unlock();
        }
    }

    /// Shares `engine.resources`'s mixer (and content/sound cache when `assets` is enabled) into
    /// the active scene `World` and keeps the 2D listener position synchronized.
    pub fn sync_scene_audio(engine: &mut GameEngine) {
        let generation = engine.scenes.generation;
        let held = engine.scenes.is_held();
        let (scene_changed, explicit_listener) = match engine.resources.get_mut::<AudioSystem>() {
            Some(system) => {
                system.set_held(held);
                system.watch();
                let changed = system.last_generation != Some(generation);
                system.last_generation = Some(generation);
                (changed, system.explicit_listener)
            }
            None => (false, None),
        };
        if scene_changed && explicit_listener.is_none() {
            engine.resources.insert(AudioListener2D::default());
        }

        let mixer = engine
            .resources
            .get::<Arc<AudioMixer>>()
            .cloned()
            .or_else(|| {
                engine
                    .resources
                    .get::<AudioSystem>()
                    .map(|s| s.mixer().clone())
            });
        let engine_listener = engine.resources.get::<AudioListener2D>().copied();
        #[cfg(feature = "assets")]
        let store = engine
            .resources
            .get::<Arc<crate::content::ContentStore>>()
            .cloned();
        #[cfg(feature = "assets")]
        let library = engine.resources.get::<SoundLibrary>().cloned();

        let mut world_listener = None;
        let mut owned_by_scene = false;
        if let Some(world) = engine.scenes.world_mut() {
            if let Some(mixer) = mixer
                && world.resources.get::<Arc<AudioMixer>>().is_none()
            {
                world.resources.insert(mixer);
            }
            if let Some(active) = world
                .resources
                .get::<horizon_audio::ActiveAudioListener2D>()
                .copied()
            {
                world_listener = Some(AudioListener2D {
                    position: active.position,
                });
                owned_by_scene = active.owner.is_some();
            } else if let Some(listener) = world.resources.get::<AudioListener2D>().copied() {
                world_listener = Some(listener);
            } else if let Some(listener) = explicit_listener
                .map(|position| AudioListener2D { position })
                .or(engine_listener)
            {
                world.resources.insert(listener);
            }
            #[cfg(feature = "assets")]
            {
                if let Some(store) = store
                    && world
                        .resources
                        .get::<Arc<crate::content::ContentStore>>()
                        .is_none()
                {
                    world.resources.insert(store);
                }
                if let Some(library) = library
                    && world.resources.get::<SoundLibrary>().is_none()
                {
                    world.resources.insert(library);
                }
            }
        }
        if let Some(listener) = world_listener {
            engine.resources.insert(listener);
            if owned_by_scene && let Some(system) = engine.resources.get_mut::<AudioSystem>() {
                system.explicit_listener = None;
            }
        }
    }

    /// Updates the 2D spatial listener position in both `engine.resources` and the active `World`.
    pub fn set_listener_position(engine: &mut GameEngine, position: Vec2) {
        let listener = AudioListener2D { position };
        engine.resources.insert(listener);
        if let Some(system) = engine.resources.get_mut::<AudioSystem>() {
            system.explicit_listener = Some(position);
        }
        if let Some(world) = engine.scenes.world_mut() {
            publish_world_listener(&mut world.resources, position);
        }
    }

    /// Host hook: stops the audio device and all mixer voices during shutdown/exit.
    pub fn shutdown_host(engine: &mut GameEngine) {
        if let Some(system) = engine.resources.get_mut::<AudioSystem>() {
            system.shutdown();
        }
    }

    fn publish_world_listener(resources: &mut Resources, position: Vec2) {
        resources.insert(AudioListener2D { position });
        if let Some(active) = resources.get_mut::<horizon_audio::ActiveAudioListener2D>() {
            active.position = position;
        } else {
            resources.insert(horizon_audio::ActiveAudioListener2D {
                position,
                owner: None,
            });
        }
    }

    /// Ergonomic opt-in audio methods on [`GameEngine`].
    pub trait GameEngineAudioExt {
        fn install_audio(&mut self, config: AudioConfig) -> &mut AudioSystem;
        fn install_offline_audio(&mut self, sample_rate: u32) -> &mut AudioSystem;
        fn audio(&self) -> Option<&AudioSystem>;
        fn audio_mut(&mut self) -> Option<&mut AudioSystem>;
        fn audio_mixer(&self) -> Option<Arc<AudioMixer>>;
        fn set_audio_listener(&mut self, position: Vec2);
        fn audio_listener(&self) -> Vec2;
        fn sync_audio_world(&mut self);
        fn stop_audio(&mut self);
    }

    impl GameEngineAudioExt for GameEngine {
        fn install_audio(&mut self, config: AudioConfig) -> &mut AudioSystem {
            install(self, config)
        }

        fn install_offline_audio(&mut self, sample_rate: u32) -> &mut AudioSystem {
            install_offline(self, sample_rate)
        }

        fn audio(&self) -> Option<&AudioSystem> {
            self.resources.get::<AudioSystem>()
        }

        fn audio_mut(&mut self) -> Option<&mut AudioSystem> {
            self.resources.get_mut::<AudioSystem>()
        }

        fn audio_mixer(&self) -> Option<Arc<AudioMixer>> {
            self.resources
                .get::<Arc<AudioMixer>>()
                .cloned()
                .or_else(|| self.audio().map(|s| s.mixer().clone()))
        }

        fn set_audio_listener(&mut self, position: Vec2) {
            set_listener_position(self, position);
        }

        fn audio_listener(&self) -> Vec2 {
            self.resources
                .get::<AudioListener2D>()
                .map_or(Vec2::ZERO, |l| l.position)
        }

        fn sync_audio_world(&mut self) {
            sync_scene_audio(self);
        }

        fn stop_audio(&mut self) {
            if let Some(system) = self.audio() {
                system.stop_all();
            } else if let Some(mixer) = self.audio_mixer() {
                mixer.stop_all();
            }
        }
    }

    /// Ergonomic audio helpers for [`SceneContext`].
    pub trait SceneAudioExt {
        fn install_audio(&mut self, config: AudioConfig) -> &mut AudioSystem;
        fn install_offline_audio(&mut self, sample_rate: u32) -> &mut AudioSystem;
        fn audio(&self) -> Option<&AudioSystem>;
        fn audio_mut(&mut self) -> Option<&mut AudioSystem>;
        fn audio_mixer(&self) -> Option<Arc<AudioMixer>>;
        fn sync_world_audio(&mut self);
        fn set_audio_listener(&mut self, position: Vec2);
        fn audio_listener(&self) -> Vec2;
        fn stop_audio(&mut self);
    }

    impl SceneAudioExt for SceneContext<'_> {
        fn install_audio(&mut self, config: AudioConfig) -> &mut AudioSystem {
            let system = install_resources(self.resources, config);
            let mixer = system.mixer().clone();
            self.world.resources.insert(mixer);
            self.resources
                .get_mut::<AudioSystem>()
                .expect("AudioSystem inserted")
        }

        fn install_offline_audio(&mut self, sample_rate: u32) -> &mut AudioSystem {
            self.install_audio(AudioConfig::offline().with_sample_rate(sample_rate))
        }

        fn audio(&self) -> Option<&AudioSystem> {
            self.resources.get::<AudioSystem>()
        }

        fn audio_mut(&mut self) -> Option<&mut AudioSystem> {
            self.resources.get_mut::<AudioSystem>()
        }

        fn audio_mixer(&self) -> Option<Arc<AudioMixer>> {
            self.resources
                .get::<Arc<AudioMixer>>()
                .cloned()
                .or_else(|| self.audio().map(|s| s.mixer().clone()))
                .or_else(|| self.world.resources.get::<Arc<AudioMixer>>().cloned())
        }

        fn sync_world_audio(&mut self) {
            if let Some(mixer) = self.audio_mixer()
                && self.world.resources.get::<Arc<AudioMixer>>().is_none()
            {
                self.world.resources.insert(mixer);
            }
            if let Some(listener) = self.world.resources.get::<AudioListener2D>().copied() {
                self.resources.insert(listener);
            } else if let Some(listener) = self.resources.get::<AudioListener2D>().copied() {
                publish_world_listener(&mut self.world.resources, listener.position);
            }
        }

        fn set_audio_listener(&mut self, position: Vec2) {
            self.resources.insert(AudioListener2D { position });
            publish_world_listener(&mut self.world.resources, position);
        }

        fn audio_listener(&self) -> Vec2 {
            self.world
                .resources
                .get::<horizon_audio::ActiveAudioListener2D>()
                .map(|l| l.position)
                .or_else(|| {
                    self.world
                        .resources
                        .get::<AudioListener2D>()
                        .map(|l| l.position)
                })
                .or_else(|| self.resources.get::<AudioListener2D>().map(|l| l.position))
                .unwrap_or(Vec2::ZERO)
        }

        fn stop_audio(&mut self) {
            if let Some(mixer) = self.audio_mixer() {
                mixer.stop_all();
            }
        }
    }

    /// Ergonomic audio helpers directly on a [`World`].
    pub trait WorldAudioExt {
        fn install_audio_mixer(&mut self, mixer: Arc<AudioMixer>);
        fn audio_mixer(&self) -> Option<Arc<AudioMixer>>;
        fn set_audio_listener(&mut self, position: Vec2);
        fn audio_listener(&self) -> Vec2;
        fn stop_audio(&mut self);
    }

    impl WorldAudioExt for World {
        fn install_audio_mixer(&mut self, mixer: Arc<AudioMixer>) {
            self.resources.insert(mixer);
        }

        fn audio_mixer(&self) -> Option<Arc<AudioMixer>> {
            self.resources.get::<Arc<AudioMixer>>().cloned()
        }

        fn set_audio_listener(&mut self, position: Vec2) {
            publish_world_listener(&mut self.resources, position);
        }

        fn audio_listener(&self) -> Vec2 {
            self.resources
                .get::<horizon_audio::ActiveAudioListener2D>()
                .map(|l| l.position)
                .or_else(|| self.resources.get::<AudioListener2D>().map(|l| l.position))
                .unwrap_or(Vec2::ZERO)
        }

        fn stop_audio(&mut self) {
            if let Some(mixer) = self.audio_mixer() {
                mixer.stop_all();
            }
        }
    }

    #[cfg(feature = "assets")]
    mod assets_support {
        use std::io::Cursor;
        use std::sync::Arc;

        use horizon_audio::{AudioError, OggStream, Sound};

        use crate::content::source::ListenerId;
        use crate::content::{AssetCache, AssetScope, ContentSource, ContentStore, ReadAll};

        /// Decodes a WAV or Ogg Vorbis [`Sound`] directly from a [`ContentSource`].
        pub fn load_sound_from_source(
            source: &dyn ContentSource,
            path: &str,
        ) -> Result<Sound, AudioError> {
            let resolved = source.resolve_path(path);
            let bytes = source
                .read_bytes(&resolved)
                .map_err(|e| AudioError::Decode(format!("couldn't read '{path}': {e}")))?;
            Sound::from_bytes(&bytes, resolved)
        }

        /// Decodes a WAV or Ogg Vorbis [`Sound`] directly from a [`ContentStore`].
        pub fn load_sound(store: &ContentStore, path: &str) -> Result<Sound, AudioError> {
            let found = store.find(path);
            let bytes = found
                .read_bytes()
                .map_err(|e| AudioError::Decode(format!("couldn't read '{path}': {e}")))?;
            Sound::from_bytes(&bytes, found.path)
        }

        /// Opens a streaming [`OggStream`] from a [`ContentSource`].
        pub fn open_ogg_stream_from_source(
            source: &dyn ContentSource,
            path: &str,
        ) -> Result<OggStream<Cursor<Vec<u8>>>, AudioError> {
            let resolved = source.resolve_path(path);
            let cursor = source
                .open_seekable(&resolved)
                .map_err(|e| AudioError::Decode(format!("couldn't read '{path}': {e}")))?;
            OggStream::new(cursor, resolved)
        }

        /// Opens a streaming [`OggStream`] from a [`ContentStore`].
        pub fn open_ogg_stream(
            store: &ContentStore,
            path: &str,
        ) -> Result<OggStream<Cursor<Vec<u8>>>, AudioError> {
            let resolved = store.resolve_path(path);
            let cursor = store
                .open_seekable(&resolved)
                .map_err(|e| AudioError::Decode(format!("couldn't read '{path}': {e}")))?;
            OggStream::new(cursor, resolved)
        }

        /// Scoped cache of decoded [`Sound`] assets backed by [`ContentStore`] / [`AssetCache`].
        #[derive(Debug, Clone, Default)]
        pub struct SoundLibrary {
            cache: Arc<AssetCache<Sound>>,
        }

        impl SoundLibrary {
            pub fn new() -> Self {
                Self {
                    cache: Arc::new(AssetCache::new()),
                }
            }

            pub fn cache(&self) -> &Arc<AssetCache<Sound>> {
                &self.cache
            }

            pub fn load(&self, store: &ContentStore, path: &str) -> Result<Sound, AudioError> {
                self.load_in_scope(store, path, None)
            }

            pub fn load_in_scope(
                &self,
                store: &ContentStore,
                path: &str,
                scope: Option<&AssetScope>,
            ) -> Result<Sound, AudioError> {
                let found = store.find(path);
                let handle = self.cache.get_or_load(found.key.clone(), scope, |_| {
                    let bytes = found
                        .read_bytes()
                        .map_err(|e| AudioError::Decode(format!("couldn't read '{path}': {e}")))?;
                    Sound::from_bytes(&bytes, found.path.clone())
                })?;
                Ok((*handle.value).clone())
            }

            pub fn load_from_source(
                &self,
                source: &dyn ContentSource,
                path: &str,
                scope: Option<&AssetScope>,
            ) -> Result<Sound, AudioError> {
                let resolved = source.resolve_path(path);
                let handle = self.cache.get_or_load(resolved.clone(), scope, |_| {
                    load_sound_from_source(source, &resolved)
                })?;
                Ok((*handle.value).clone())
            }

            pub fn load_from_assets(
                &self,
                assets: &crate::assets2d::Assets2D,
                path: &str,
                scope: Option<&AssetScope>,
            ) -> Result<Sound, AudioError> {
                self.load_in_scope(assets.store(), path, scope)
            }

            pub fn invalidate(&self, store: &ContentStore, path: &str) -> usize {
                self.cache.invalidate_path(&store.resolve_path(path))
            }

            pub fn forget(&self) {
                self.cache.clear();
            }

            pub fn release_scope(&self, scope: &AssetScope) -> usize {
                self.cache.release_scope(scope)
            }

            pub fn attach_reload(&self, store: &Arc<ContentStore>) -> ListenerId {
                self.cache.invalidate_on_reload(store)
            }
        }
    }

    #[cfg(feature = "assets")]
    pub use assets_support::{
        SoundLibrary, load_sound, load_sound_from_source, open_ogg_stream,
        open_ogg_stream_from_source,
    };
}

#[cfg(feature = "audio")]
pub use imp::*;

#[cfg(not(feature = "audio"))]
pub fn activate_host(_engine: &mut GameEngine) {}

#[cfg(not(feature = "audio"))]
pub fn on_host_hidden(_engine: &mut GameEngine, _hidden: bool) {}

#[cfg(not(feature = "audio"))]
pub fn on_host_suspended(_engine: &mut GameEngine, _suspended: bool) {}

#[cfg(not(feature = "audio"))]
pub fn on_user_gesture(_engine: &GameEngine) {}

#[cfg(not(feature = "audio"))]
pub fn sync_scene_audio(_engine: &mut GameEngine) {}

#[cfg(not(feature = "audio"))]
pub fn shutdown_host(_engine: &mut GameEngine) {}

/// Returns whether the `audio` feature is compiled into `horizon`.
pub const fn is_audio_enabled() -> bool {
    cfg!(feature = "audio")
}
