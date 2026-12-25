use std::collections::HashMap;
use std::sync::Arc;

use glam::Vec2;
use horizon_scene::{Component, ComponentId, Context, EntityId, Resources, Transform2D, World};

use crate::{AudioListener2D, AudioMixer, AudioSource2D, Sound, SoundHandle};

/// Shared 2D listener state stored in [`horizon_scene::Resources`].
///
/// Updated automatically by [`SceneAudioListener2D`] (or explicitly by the host/camera) and read
/// by [`SceneAudioSource2D`] so spatial panning and attenuation follow the moving listener.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
#[derive(serde::Serialize, serde::Deserialize)]
pub struct ActiveAudioListener2D {
    pub position: Vec2,
    pub owner: Option<EntityId>,
}

/// The sounds that the sources of a scene have loaded, by their files. A snapshot of a source only says which file it
/// plays, and one that goes back to it has its sound from here.
#[derive(Default)]
struct Loaded(HashMap<String, Sound>);

/// Reads the loaded sounds whose file `is_changed` again, for the sources that are made afterwards and for those that go
/// back. Where `read` gives nothing the old one stays.
pub fn renew_sounds(
    resources: &mut Resources,
    is_changed: impl Fn(&str) -> bool,
    read: impl Fn(&str) -> Option<Sound>,
) {
    let Some(loaded) = resources.get_mut::<Loaded>() else { return };
    for (path, clip) in loaded.0.iter_mut().filter(|(path, _)| is_changed(path)) {
        if let Some(new) = read(path) {
            *clip = new;
        }
    }
}

/// Scene component that updates a spatial 2D source from the entity's transform and the active
/// listener position in [`Resources`].
#[derive(serde::Serialize, serde::Deserialize)]
pub struct SceneAudioSource2D {
    pub source: AudioSource2D,
    #[serde(skip)]
    pub mixer: Option<Arc<AudioMixer>>,
    pub listener_position: Vec2,
    /// Optional content path used to load `source.clip` when `content` is enabled.
    pub sound_path: String,
    /// Starts with its entity.
    pub autoplay: bool,
    last_source_pos: Vec2,
    pending_play: bool,
    enabled: bool,
    #[serde(skip)]
    listener_provider: Option<Arc<dyn Fn() -> Vec2 + Send + Sync>>,
}

impl SceneAudioSource2D {
    pub fn new(source: AudioSource2D, mixer: Option<Arc<AudioMixer>>) -> Self {
        Self {
            source,
            mixer,
            listener_position: Vec2::ZERO,
            sound_path: String::new(),
            autoplay: false,
            last_source_pos: Vec2::ZERO,
            pending_play: false,
            enabled: true,
            listener_provider: None,
        }
    }

    pub fn with_sound_path(mut self, path: impl Into<String>) -> Self {
        self.sound_path = path.into();
        self
    }

    pub fn with_listener_provider(mut self, provider: Arc<dyn Fn() -> Vec2 + Send + Sync>) -> Self {
        self.listener_provider = Some(provider);
        self
    }

    pub fn set_listener_provider(&mut self, provider: Option<Arc<dyn Fn() -> Vec2 + Send + Sync>>) {
        self.listener_provider = provider;
    }

    pub fn is_playing(&self) -> bool {
        self.mixer
            .as_ref()
            .is_some_and(|mixer| self.source.is_playing(mixer))
    }

    /// Plays at the source's last known transform position and current listener position.
    ///
    /// If no mixer is attached yet (for example before `initialize` resolves one from
    /// `Resources`), playback is queued and begins as soon as the component initializes or updates.
    pub fn play(&mut self) {
        let Some(mixer) = self
            .mixer
            .clone()
            .filter(|_| self.enabled && self.source.clip.is_some())
        else {
            self.pending_play = true;
            return;
        };
        self.pending_play = false;
        let listener_pos = self
            .listener_provider
            .as_ref()
            .map_or(self.listener_position, |f| f());
        self.listener_position = listener_pos;
        self.source.play(&mixer, self.last_source_pos, listener_pos);
    }

    pub fn play_at(&mut self, source_pos: Vec2) {
        self.last_source_pos = source_pos;
        let Some(mixer) = self
            .mixer
            .clone()
            .filter(|_| self.enabled && self.source.clip.is_some())
        else {
            self.pending_play = true;
            return;
        };
        self.pending_play = false;
        let listener_pos = self
            .listener_provider
            .as_ref()
            .map_or(self.listener_position, |f| f());
        self.listener_position = listener_pos;
        self.source.play(&mixer, source_pos, listener_pos);
    }

    pub fn play_with_listener(&mut self, source_pos: Vec2, listener_pos: Vec2) -> SoundHandle {
        self.last_source_pos = source_pos;
        self.listener_position = listener_pos;
        let Some(mixer) = self
            .mixer
            .clone()
            .filter(|_| self.enabled && self.source.clip.is_some())
        else {
            self.pending_play = true;
            return SoundHandle::NONE;
        };
        self.pending_play = false;
        self.source.play(&mixer, source_pos, listener_pos)
    }

    /// Plays immediately using `ctx` to resolve mixer, world transform position, and listener position.
    pub fn play_in(&mut self, ctx: &mut Context<'_>) -> SoundHandle {
        self.last_source_pos = ctx.world_position();
        #[cfg(feature = "content")]
        self.ensure_clip_loaded(ctx.resources);
        let Some(mixer) = self
            .resolve_mixer(ctx.resources)
            .filter(|_| self.enabled && self.source.clip.is_some())
        else {
            self.pending_play = true;
            return SoundHandle::NONE;
        };
        let listener_pos = self.resolve_listener(ctx.resources);
        self.pending_play = false;
        self.source.play(&mixer, self.last_source_pos, listener_pos)
    }

    pub fn stop(&mut self, fade_seconds: f32) {
        self.pending_play = false;
        if let Some(mixer) = self.mixer.clone() {
            self.source.stop(&mixer, fade_seconds);
        }
    }

    /// Holds the sound where it is, for a pause menu. Says whether there was one playing.
    pub fn pause(&self) -> bool {
        self.mixer.as_ref().is_some_and(|mixer| self.source.pause(mixer))
    }

    /// Carries a paused sound on from where it was held.
    pub fn resume(&self) -> bool {
        self.mixer.as_ref().is_some_and(|mixer| self.source.resume(mixer))
    }

    pub fn is_paused(&self) -> bool {
        self.mixer.as_ref().is_some_and(|mixer| self.source.is_paused(mixer))
    }

    /// Moves the playing sound to `seconds` into the clip.
    pub fn seek(&self, seconds: f32) -> bool {
        self.mixer
            .as_ref()
            .is_some_and(|mixer| self.source.seek(mixer, seconds))
    }

    /// Where the playing sound is, in seconds of the clip.
    pub fn playback_position(&self) -> Option<f64> {
        self.mixer.as_ref().and_then(|mixer| self.source.position(mixer))
    }

    /// Sets whether the clip goes round again, for a sound that is playing and for the next one started.
    pub fn set_looping(&mut self, looping: bool) {
        match self.mixer.clone() {
            Some(mixer) => self.source.set_looping(&mixer, looping),
            None => self.source.looping = looping,
        }
    }

    fn resolve_mixer(&mut self, resources: &Resources) -> Option<Arc<AudioMixer>> {
        if let Some(mixer) = &self.mixer {
            return Some(mixer.clone());
        }
        let mixer = resources.get::<Arc<AudioMixer>>()?.clone();
        self.mixer = Some(mixer.clone());
        Some(mixer)
    }

    fn resolve_listener(&mut self, resources: &Resources) -> Vec2 {
        let pos = if let Some(provider) = &self.listener_provider {
            provider()
        } else if let Some(active) = resources.get::<ActiveAudioListener2D>() {
            active.position
        } else if let Some(listener) = resources.get::<AudioListener2D>() {
            listener.position
        } else {
            self.listener_position
        };
        self.listener_position = pos;
        pos
    }

    #[cfg(feature = "content")]
    fn ensure_clip_loaded(&mut self, resources: &mut Resources) {
        if self.sound_path.is_empty() {
            return;
        }
        if self.source.clip.is_none() {
            let loaded = resources.get::<Loaded>().and_then(|loaded| loaded.0.get(&self.sound_path));
            if let Some(clip) = loaded {
                self.source.clip = Some(clip.clone());
                return;
            }
            self.load_clip(resources);
        }
        if let Some(clip) = &self.source.clip {
            let loaded = resources.get_or_default::<Loaded>();
            if !loaded.0.contains_key(&self.sound_path) {
                loaded.0.insert(self.sound_path.clone(), clip.clone());
            }
        }
    }

    #[cfg(feature = "content")]
    fn load_clip(&mut self, resources: &Resources) {
        if let (Some(cache), Some(store)) = (
            resources.get::<crate::SoundCache>(),
            resources.get::<Arc<horizon_content::ContentStore>>(),
        ) {
            if let Ok(clip) = cache.load_from_store(store, &self.sound_path, None) {
                self.source.clip = Some(clip);
                return;
            }
        }
        if let Some(store) = resources.get::<Arc<horizon_content::ContentStore>>() {
            if let Ok(clip) = crate::Sound::load_from_store(store, &self.sound_path) {
                self.source.clip = Some(clip);
                return;
            }
        }
        if let Some(source) = resources.get::<Arc<dyn horizon_content::ContentSource>>() {
            if let Ok(clip) = crate::Sound::load_from_source(source.as_ref(), &self.sound_path) {
                self.source.clip = Some(clip);
            }
        }
    }
}

impl SceneAudioSource2D {
    /// Gives the source on `entity` the sound of its file, which the host has loaded, and remembers it for a world that
    /// goes back.
    pub fn give_clip(world: &mut World, entity: EntityId, clip: Sound) {
        let Some(source) = world.get_mut::<Self>(entity) else { return };
        source.source.clip = Some(clip.clone());
        let path = source.sound_path.clone();
        if !path.is_empty() {
            world.resources.get_or_default::<Loaded>().0.insert(path, clip);
        }
    }
}

/// What the sources of a world are playing, taken from them while the world is somewhere else for a moment. A restored
/// source is a new one, and dropping the old one would stop its sound.
#[must_use = "the sounds play on without their sources"]
#[derive(Default)]
pub struct HeldVoices2D(Vec<Held>);

/// Lets everything that plays in a world go out over `seconds`, for a world that goes. With `ends` its sources let go of their
/// sounds, which end by themselves and need the world no more. Without it they still have them, for a world that goes on for as
/// long as the picture takes to go.
pub fn fade_sounds_out(world: &mut World, seconds: f32, ends: bool) {
    let ids: Vec<_> = world.iter().flat_map(|(_, entity)| entity.component_ids()).collect();
    for id in ids {
        let Some(source) = world.component_mut::<SceneAudioSource2D>(id) else { continue };
        if ends {
            source.stop(seconds);
        } else if let Some(mixer) = &source.mixer {
            mixer.fade_to(source.source.handle(), 0.0, seconds);
        }
    }
}

struct Held {
    source: ComponentId,
    mixer: Arc<AudioMixer>,
    handle: SoundHandle,
    clip: Option<Sound>,
    pending_play: bool,
}

impl HeldVoices2D {
    pub fn take(world: &mut World) -> Self {
        let ids: Vec<_> = world.iter().flat_map(|(_, entity)| entity.component_ids()).collect();
        let playing = |id: &ComponentId| {
            let source = world.component::<SceneAudioSource2D>(*id);
            source.is_some_and(|source| source.mixer.is_some() && !source.source.handle().is_none())
        };
        let ids: Vec<_> = ids.into_iter().filter(playing).collect();
        let take = |id| {
            let source = world.component_mut::<SceneAudioSource2D>(id)?;
            let (clip, pending_play) = (source.source.clip.clone(), source.pending_play);
            Some(Held { source: id, mixer: source.mixer.take()?, handle: source.source.take_handle(), clip, pending_play })
        };
        Self(ids.into_iter().filter_map(take).collect())
    }

    /// Lets the sources of the restored world play on what they had. A sound whose source is gone ends.
    pub fn give_back(self, world: &mut World) {
        for held in self.0 {
            let Some(source) = world.component_mut::<SceneAudioSource2D>(held.source) else {
                held.mixer.stop(held.handle, 0.0);
                continue;
            };
            source.source.set_handle(held.handle);
            source.source.clip = held.clip;
            source.mixer = Some(held.mixer);
            // A loop that played was to begin anew.
            source.pending_play = held.pending_play;
        }
    }
}

impl Drop for SceneAudioSource2D {
    fn drop(&mut self) {
        self.pending_play = false;
        if let Some(mixer) = self.mixer.take() {
            self.source.stop(&mixer, 0.0);
        }
    }
}

impl Component for SceneAudioSource2D {
    fn active_changed(&mut self, _owner: EntityId, _resources: &mut Resources, active: bool) {
        self.enabled = active;
        if !active {
            let resume = self.pending_play || (self.source.looping && self.is_playing());
            self.stop(0.);
            self.pending_play = resume;
        }
    }
    fn initialize(&mut self, ctx: &mut Context<'_>) {
        self.pending_play |= self.autoplay;
        self.last_source_pos = ctx.world_position();
        #[cfg(feature = "content")]
        self.ensure_clip_loaded(ctx.resources);
        let mixer = self.resolve_mixer(ctx.resources);
        let listener_pos = self.resolve_listener(ctx.resources);
        if self.pending_play
            && let Some(mixer) = mixer
            && self.source.clip.is_some()
        {
            self.pending_play = false;
            self.source.play(&mixer, self.last_source_pos, listener_pos);
        }
    }

    fn update(&mut self, ctx: &mut Context<'_>, _dt: f32) {
        self.last_source_pos = ctx.world_position();
        let Some(mixer) = self.resolve_mixer(ctx.resources) else {
            return;
        };
        let listener_pos = self.resolve_listener(ctx.resources);
        if self.pending_play {
            #[cfg(feature = "content")]
            self.ensure_clip_loaded(ctx.resources);
            if self.source.clip.is_some() {
                self.pending_play = false;
                self.source.play(&mixer, self.last_source_pos, listener_pos);
            }
            return;
        }
        self.source
            .update(&mixer, self.last_source_pos, listener_pos);
    }

    fn removed(&mut self, _owner: EntityId, resources: &mut Resources) {
        self.pending_play = false;
        if let Some(mixer) = self.resolve_mixer(resources) {
            self.source.stop(&mixer, 0.0);
        }
    }
}

/// Scene marker/component for the active 2D audio listener position.
///
/// Mirrors C#'s `AudioListener2D`: initializing or calling [`Self::activate`] marks this
/// component as the active listener and publishes its position to [`ActiveAudioListener2D`] and
/// [`AudioListener2D`] in [`Resources`].
#[derive(serde::Serialize, serde::Deserialize)]
pub struct SceneAudioListener2D {
    id: Option<horizon_scene::ComponentId>,
    pub listener: AudioListener2D,
    active: bool,
}

impl SceneAudioListener2D {
    pub fn new(position: Vec2) -> Self {
        Self {
            id: None,
            listener: AudioListener2D { position },
            active: true,
        }
    }

    pub fn sync_from_transform(&mut self, transform: &Transform2D) {
        self.listener.position = transform.position;
    }

    /// Explicitly sets this listener as the active 2D listener in `resources`.
    pub fn activate(&mut self, resources: &mut Resources, owner: Option<EntityId>) {
        self.active = true;
        publish_listener(resources, self.listener.position, owner, self.id);
    }

    /// Explicitly sets this listener as the active 2D listener for `ctx`.
    pub fn activate_in(&mut self, ctx: &mut Context<'_>) {
        self.listener.position = ctx.world_position();
        self.activate(ctx.resources, Some(ctx.entity));
    }

    fn sync_resources(&mut self, ctx: &mut Context<'_>) {
        self.listener.position = ctx.world_position();
        let is_owner = ctx
            .resources
            .get::<ActiveAudioListener2D>()
            .is_none_or(|state| {
                (state.owner == Some(ctx.entity)
                    && ctx
                        .resources
                        .get::<Publisher>()
                        .is_none_or(|p| p.0 == self.id))
                    || (state.owner.is_none() && self.active)
            });
        if is_owner {
            publish_listener(
                ctx.resources,
                self.listener.position,
                Some(ctx.entity),
                Some(ctx.component),
            );
        }
    }
}

impl Component for SceneAudioListener2D {
    fn active_changed(&mut self, owner: EntityId, resources: &mut Resources, active: bool) {
        if active {
            self.activate(resources, Some(owner));
        } else {
            self.removed(owner, resources);
        }
    }
    fn initialize(&mut self, ctx: &mut Context<'_>) {
        self.id = Some(ctx.component);
        self.listener.position = ctx.world_position();
        self.active = true;
        publish_listener(
            ctx.resources,
            self.listener.position,
            Some(ctx.entity),
            Some(ctx.component),
        );
    }

    fn fixed_update(&mut self, ctx: &mut Context<'_>, _dt: f32) {
        self.sync_resources(ctx);
    }

    fn update(&mut self, ctx: &mut Context<'_>, _dt: f32) {
        self.sync_resources(ctx);
    }

    fn removed(&mut self, owner: EntityId, resources: &mut Resources) {
        self.active = false;
        if resources
            .get::<ActiveAudioListener2D>()
            .is_some_and(|state| state.owner == Some(owner))
            && resources.get::<Publisher>().is_some_and(|p| p.0 == self.id)
        {
            resources.remove::<Publisher>();
            resources.remove::<ActiveAudioListener2D>();
            resources.remove::<AudioListener2D>();
        }
    }
}

#[derive(serde::Serialize, serde::Deserialize)]
struct Publisher(Option<horizon_scene::ComponentId>);
fn publish_listener(
    resources: &mut Resources,
    position: Vec2,
    owner: Option<EntityId>,
    id: Option<horizon_scene::ComponentId>,
) {
    resources.insert(Publisher(id));
    resources.insert(ActiveAudioListener2D { position, owner });
    resources.insert(AudioListener2D { position });
}

#[cfg(test)]
mod tests {
    use super::*;
    use horizon_scene::World;
    #[test]
    fn disabled_loop_and_shared_listener_owner() {
        let mut world = World::new();
        let id = world.spawn("rig");
        let old = world
            .add(id, SceneAudioListener2D::new(Vec2::ZERO))
            .unwrap();
        let current = world
            .add(id, SceneAudioListener2D::new(Vec2::ZERO))
            .unwrap();
        let mixer = Arc::new(AudioMixer::new(48000));
        let mut source = SceneAudioSource2D::new(AudioSource2D::default(), Some(mixer.clone()));
        source.source.looping = true;
        source.play();
        source.source.clip = Some(crate::Sound::from_levels(&[0.5, -0.5], 48000, "loop").unwrap());
        let sound = world.add(id, source).unwrap();
        world.initialize_all();
        world.remove(old);
        assert!(world.resources.contains::<ActiveAudioListener2D>());
        assert_eq!(mixer.playing(), 1);
        world.set_enabled(current, false);
        assert!(!world.resources.contains::<ActiveAudioListener2D>());
        world.set_enabled(sound, false);
        assert_eq!(mixer.playing(), 0);
        world.set_enabled(sound, true);
        world.update(0.01);
        assert_eq!(mixer.playing(), 1);
        world.clear();
        assert_eq!(mixer.playing(), 0);
    }

    /// Going back and coming here again restores the world twice.
    #[test]
    fn held_voices_play_on_where_they_were() {
        let mut codecs = horizon_scene::SnapshotCodecs::new();
        register_snapshot_codecs(&mut codecs).unwrap();
        let mut world = World::new();
        let mixer = Arc::new(AudioMixer::new(48000));
        world.resources.insert(mixer.clone());
        codecs.host_resource::<Arc<AudioMixer>>();
        let clip = crate::Sound::from_levels(&[0.5; 48000], 48000, "long").unwrap();
        let add = |world: &mut World, looping: bool| {
            let owner = world.spawn("sound");
            let mut source = SceneAudioSource2D::new(AudioSource2D::new(Some(clip.clone())), None);
            source.source.looping = looping;
            source.autoplay = true;
            world.add(owner, source).unwrap()
        };
        let all = [true, false].map(|looping| add(&mut world, looping));
        world.initialize_all();
        world.update(0.01);
        mixer.render_frames(4800);
        let handles = |world: &World| all.map(|id| world.component::<SceneAudioSource2D>(id).unwrap().source.handle());
        let before = handles(&world);
        let place = mixer.position(before[0]).unwrap();
        assert!(place > 0.0 && mixer.playing() == 2);

        let snapshot = world.snapshot(&codecs).unwrap();
        let held = HeldVoices2D::take(&mut world);
        world.restore(&snapshot, &codecs).unwrap();
        held.give_back(&mut world);
        world.update(0.01);
        assert_eq!(handles(&world), before);
        assert_eq!((mixer.playing(), mixer.position(before[0]).unwrap()), (2, place));

        // One whose source is gone has nobody to stop it.
        let held = HeldVoices2D::take(&mut world);
        world.remove(all[1]);
        held.give_back(&mut world);
        assert_eq!(mixer.playing(), 1);
    }
}


/// Registers scene audio state. What sounds is outside of the simulation: a snapshot keeps the file of a source and not
/// its samples, and whether a loop was playing, which then begins anew. Other sounds are not heard twice.
pub fn register_snapshot_codecs(
    codecs: &mut horizon_scene::SnapshotCodecs,
) -> Result<(), horizon_scene::SnapshotError> {
    use horizon_scene::{decode_snapshot_state, encode_snapshot_state};
    codecs.component("horizon.audio-source-2d/1", |value: &SceneAudioSource2D| {
        if value.listener_provider.is_some() {
            return Err("audio source has an external listener provider".into());
        }
        let clip = value.source.clip.as_ref().filter(|_| value.sound_path.is_empty());
        encode_snapshot_state(&SceneAudioSource2D {
            source: value.source.silent(clip.cloned()),
            mixer: None,
            listener_position: value.listener_position,
            sound_path: value.sound_path.clone(),
            autoplay: value.autoplay,
            last_source_pos: value.last_source_pos,
            pending_play: value.pending_play || value.source.looping && value.is_playing(),
            enabled: value.enabled,
            listener_provider: None,
        })
    }, |bytes| {
        let value: SceneAudioSource2D = decode_snapshot_state(bytes)?;
        if !value.source.handle().is_none() {
            return Err("audio snapshot references an external mixer voice".into());
        }
        Ok(value)
    })?;
    codecs.host_resource::<Loaded>();
    codecs.component("horizon.audio-listener-2d/1", encode_snapshot_state::<SceneAudioListener2D>,
        decode_snapshot_state::<SceneAudioListener2D>)?;
    codecs.resource("horizon.active-audio-listener-2d/1", encode_snapshot_state::<ActiveAudioListener2D>,
        decode_snapshot_state::<ActiveAudioListener2D>)?;
    codecs.resource("horizon.audio-listener-publisher/1", encode_snapshot_state::<Publisher>,
        decode_snapshot_state::<Publisher>)?;
    codecs.resource("horizon.audio-listener-position/1", encode_snapshot_state::<AudioListener2D>,
        decode_snapshot_state::<AudioListener2D>)?;
    Ok(())
}
