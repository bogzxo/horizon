//! The sounds that scripts ask for, by the component of an entity or with `play_sound`, which needs none, and the shaking
//! of a gamepad. Nothing here
//! belongs to the state of a game: what was heard isn't heard again when the game goes back, and a preview is silent.
use std::collections::HashSet;

use glam::Vec3;
use hidl_compiler::{Program, mir::Op};
use hidl_runtime::{Handle, Heap, Object, Trap, Value};
use horizon_scene::{EntityId, World};

use super::{
    super::{convert::as_f64, plane2d::seconds},
    GameplayHost, ScriptSource, mentions, read_vec2,
};

/// More in one tick are of no use, and nobody takes them from a host that isn't heard.
const MOST: usize = 256;

/// What scripts want to hear, for the engine to carry out.
#[derive(Clone, Debug, PartialEq)]
pub enum SoundRequest {
    /// Starts the `AudioSource2D` or `AudioSource3D` of an entity, from the beginning if it plays already.
    Play(EntityId),
    Stop(EntityId),
    /// Plays a file to its end, whatever becomes of the entity that asked for it. Without a place it is as loud
    /// everywhere. The third number of a place is 0 in 2D.
    Once { file: String, at: Option<Vec3>, volume: f32, pitch: f32, bus: SoundBus },
}

/// Which part of the mixer a sound belongs to, as the player sets their volumes.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SoundBus {
    Music,
    #[default]
    Effects,
    Interface,
}

/// What the sources of a 2D scene are playing, while the world is somewhere else for a moment. Those of a 3D scene play on
/// by themselves.
pub(in crate::gameplay) struct Voices {
    #[cfg(feature = "audio")]
    held: horizon_audio::HeldVoices2D,
}

impl Voices {
    #[cfg_attr(not(feature = "audio"), allow(unused_variables))]
    pub fn take(world: &mut World) -> Self {
        Self {
            #[cfg(feature = "audio")]
            held: horizon_audio::HeldVoices2D::take(world),
        }
    }

    #[cfg_attr(not(feature = "audio"), allow(unused_variables))]
    pub fn give_back(self, world: &mut World) {
        #[cfg(feature = "audio")]
        self.held.give_back(world);
    }
}

/// Whether the source of an entity plays on until somebody stops it.
#[cfg_attr(not(feature = "audio"), allow(unused_variables))]
fn is_loop(world: &World, entity: EntityId) -> bool {
    #[cfg(feature = "audio")]
    if let Some(source) = world.get::<horizon_audio::SceneAudioSource2D>(entity) {
        return source.source.looping;
    }
    #[cfg(all(feature = "audio", feature = "nanite"))]
    if let Some(source) = world.get::<crate::components3d::AudioSource3D>(entity) {
        return source.looping;
    }
    false
}

/// The requests that nobody has taken yet.
#[derive(Default)]
pub(in crate::gameplay) struct Sounds {
    asked: Vec<SoundRequest>,
    rumble: Option<(f32, f32)>,
    /// The files that the scripts name, if they play any by name.
    files: Vec<String>,
    /// Whether those are loaded.
    ready: bool,
}

/// Whether a text of a script names a file that can be played.
fn is_sound(text: &str) -> bool {
    let end = text.rsplit_once('.').map(|(_, end)| end);
    end.is_some_and(|end| ["ogg", "wav"].iter().any(|known| end.eq_ignore_ascii_case(known)))
}

/// The files that the scripts can play by name.
pub(in crate::gameplay) fn files(sources: &[ScriptSource], program: &Program) -> Vec<String> {
    if !sources.iter().any(|source| mentions(&source.text, "play_sound", '(')) {
        return vec![];
    }
    let mut files: Vec<String> = vec![];
    for inst in program.mir().functions.values().flat_map(|function| function.insts.values()) {
        if let Op::Str(text) = &inst.op
            && is_sound(text)
            && !files.contains(text)
        {
            files.push(text.clone());
        }
    }
    files
}

impl Sounds {
    /// Takes what the scripts can play by name. Those files are read ahead, or the first shot would come late.
    pub fn take_files(&mut self, files: Vec<String>) {
        self.files = files;
        self.ready = false;
    }

    /// What was asked for and nobody has taken yet.
    pub fn asked(&self) -> &[SoundRequest] {
        &self.asked
    }

    pub fn ask(&mut self, request: SoundRequest) {
        if self.asked.len() == MOST {
            self.asked.remove(0);
        }
        self.asked.push(request);
    }

    /// How many wait to be taken.
    pub fn count(&self) -> usize {
        self.asked.len()
    }

    /// Forgets all but the first ones, because the tick that asked for the others runs once more.
    pub fn keep(&mut self, count: usize) {
        self.asked.truncate(count);
    }

    /// The ticks that asked for these ran one after the other in a moment. What ended meanwhile isn't heard any more, and
    /// only music that goes on is. `before` were there already.
    pub fn catch_up(&mut self, world: &World, before: Vec<SoundRequest>) {
        self.rumble = None;
        let mut known = HashSet::new();
        let mut last: Vec<_> = std::mem::replace(&mut self.asked, before).into_iter().rev().filter(|one| match one {
            SoundRequest::Once { .. } => false,
            SoundRequest::Stop(entity) => known.insert(*entity),
            SoundRequest::Play(entity) => known.insert(*entity) && is_loop(world, *entity),
        }).collect();
        while let Some(one) = last.pop() {
            self.ask(one);
        }
    }

    /// Another scene begins, which has files of its own.
    pub fn start_again(&mut self) {
        self.asked.clear();
        self.rumble = None;
        self.ready = false;
    }

    /// Takes what a script asked of the view of a component since the last time.
    pub fn take_from(&mut self, heap: &mut Heap, view: Handle<Object>, entity: EntityId) -> Result<(), Trap> {
        if let Some(&Value::Bool(play)) = heap.object(view)?.get("_sound") {
            heap.set_field(view, "_sound", Value::Null)?;
            self.ask(if play { SoundRequest::Play(entity) } else { SoundRequest::Stop(entity) });
        }
        Ok(())
    }
}

/// Whether a sound still matters after a scene that somebody skipped: music goes on, and what ends stays silent.
#[cfg_attr(not(feature = "audio"), allow(unused_variables))]
fn outlasts(world: &World, request: &SoundRequest) -> bool {
    match request {
        SoundRequest::Stop(_) => true,
        SoundRequest::Once { .. } => false,
        #[cfg(not(feature = "audio"))]
        SoundRequest::Play(_) => false,
        #[cfg(feature = "audio")]
        SoundRequest::Play(entity) => {
            #[cfg(feature = "nanite")]
            if let Some(source) = world.get::<crate::components3d::AudioSource3D>(*entity) {
                return source.looping;
            }
            world.get::<horizon_audio::SceneAudioSource2D>(*entity).is_some_and(|source| source.source.looping)
        }
    }
}

impl GameplayHost {
    /// Takes what the scripts said with `play_sound`, in their order.
    pub(super) fn hear_sounds(&mut self) -> Result<(), Trap> {
        let wanted = self.globals.asked.sounds;
        let Value::Object(mut last) = *self.vm.global(wanted)? else { return Ok(()) };
        self.vm.set_global(wanted, Value::Null)?;
        let (mut asked, mut nowhere) = (Vec::new(), None);
        let heap = self.vm.heap();
        loop {
            let fields = heap.object(last)?;
            let number = |name: &str| fields.get(name).and_then(as_f64).map_or(1.0, |number| number as f32);
            let at = fields.get("at").and_then(|at| match at {
                Value::Vec3(at) => Some(Vec3::from_array(*at)),
                at => read_vec2(heap, at).map(|at| at.extend(0.0)),
            });
            if let Some(Value::Text(file)) = fields.get("sound") {
                let file = file.as_str().to_owned();
                let bus = match fields.get("bus") {
                    Some(Value::Text(bus)) if bus.as_str() == "music" => SoundBus::Music,
                    Some(Value::Text(bus)) if bus.as_str() == "interface" => SoundBus::Interface,
                    _ => SoundBus::Effects,
                };
                // Without a place it would be heard everywhere.
                if at.is_some_and(|at| !at.is_finite()) {
                    nowhere = Some(file);
                } else {
                    asked.push(SoundRequest::Once { file, at, volume: number("volume"), pitch: number("pitch"), bus });
                }
            }
            let Some(&Value::Object(before)) = fields.get("before") else { break };
            last = before;
        }
        asked.into_iter().rev().for_each(|one| self.sounds.ask(one));
        if let Some(file) = nowhere {
            self.say(format!("play_sound {file}: the position isn't finite"));
        }
        Ok(())
    }

    /// Takes what the scripts said with `input.rumble`.
    pub(super) fn hear_rumble(&mut self) -> Result<(), Trap> {
        let wanted = self.globals.asked.rumble;
        let Value::Object(asked) = *self.vm.global(wanted)? else { return Ok(()) };
        self.vm.set_global(wanted, Value::Null)?;
        let fields = self.vm.heap().object(asked)?;
        let strength = fields.get("strength").and_then(as_f64).filter(|strength| strength.is_finite());
        if let (Some(strength), Some(time)) = (strength, fields.get("time").and_then(seconds)) {
            self.sounds.rumble = Some((strength.clamp(0.0, 1.0) as f32, time.max(0.0)));
        }
        Ok(())
    }

    /// How strongly the gamepad is to shake, from 0 to 1, and for how many seconds, if a script said so since the last
    /// call.
    pub fn take_rumble(&mut self) -> Option<(f32, f32)> {
        self.sounds.rumble.take().filter(|_| !self.is_unseen())
    }

    /// Puts back what was not taken yet, in the place of what a preview asked for.
    pub(in crate::gameplay) fn set_rumble(&mut self, rumble: Option<(f32, f32)>) {
        self.sounds.rumble = rumble;
    }

    /// The sounds that scripts started and stopped since the last call, in that order.
    pub fn take_sounds(&mut self) -> Vec<SoundRequest> {
        std::mem::take(&mut self.sounds.asked)
    }

    /// Puts back what was not taken yet, in the place of what a preview asked for.
    pub(in crate::gameplay) fn set_sounds(&mut self, sounds: Vec<SoundRequest>) {
        self.sounds.asked = sounds;
    }

    /// See [`Sounds::catch_up`].
    pub(in crate::gameplay) fn catch_up_sounds(&mut self, world: &World, before: Vec<SoundRequest>) {
        self.sounds.catch_up(world, before);
    }

    /// Lets the scripts be heard. Whoever draws `world` calls it after each tick.
    pub fn play_sounds(&mut self, world: &mut World) {
        #[cfg(feature = "audio")]
        if !self.sounds.ready {
            self.sounds.ready = true;
            for file in std::mem::take(&mut self.sounds.files) {
                self.read_ahead(world, &file);
                self.sounds.files.push(file);
            }
        }
        for request in self.take_sounds() {
            if !self.is_unseen() || outlasts(world, &request) {
                self.play(world, request);
            }
        }
    }

    #[cfg(feature = "audio")]
    fn read_ahead(&self, world: &mut World, file: &str) {
        #[cfg(feature = "nanite")]
        if self.is_3d {
            let requests = world.resources.get_or_default::<crate::sound3d::SoundRequests3D>();
            requests.get_ready(crate::assets3d::AssetPath::new(file));
            return;
        }
        // One that isn't there is said when it is to be heard.
        if let Some(assets) = world.resources.get::<crate::assets2d::SceneAssets>() {
            let _ = assets.sound(file);
        }
    }

    #[cfg(not(feature = "audio"))]
    fn play(&mut self, _world: &mut World, _request: SoundRequest) {}

    #[cfg(feature = "audio")]
    fn play(&mut self, world: &mut World, request: SoundRequest) {
        #[cfg(feature = "nanite")]
        if self.is_3d {
            let requests = world.resources.get_or_default::<crate::sound3d::SoundRequests3D>();
            match request {
                SoundRequest::Play(entity) => requests.play(entity),
                SoundRequest::Stop(entity) => requests.stop(entity),
                SoundRequest::Once { file, at, volume, pitch, bus } => {
                    use crate::components3d::AudioBus3D;
                    let source = crate::components3d::AudioSource3D {
                        clip: crate::assets3d::AssetPath::new(&file),
                        volume,
                        pitch,
                        bus: match bus {
                            SoundBus::Music => AudioBus3D::Music,
                            SoundBus::Effects => AudioBus3D::Effects,
                            SoundBus::Interface => AudioBus3D::Interface,
                        },
                        spatialize: at.is_some(),
                        ..Default::default()
                    };
                    requests.play_at(source, at.unwrap_or_default());
                }
            }
            return;
        }
        use horizon_audio::{ActiveAudioListener2D, AudioBus, AudioMixer, AudioSource2D, SceneAudioSource2D};
        match request {
            SoundRequest::Play(entity) => {
                // A script may have given it another file, and one that went back has none loaded.
                if let Some(source) = world.get::<SceneAudioSource2D>(entity)
                    && source.source.clip.is_none()
                    && !source.sound_path.is_empty()
                    && let Some(assets) = world.resources.get::<crate::assets2d::SceneAssets>()
                {
                    match assets.sound(&source.sound_path) {
                        Ok(clip) => SceneAudioSource2D::give_clip(world, entity, clip),
                        Err(error) => {
                            let problem = format!("AudioSource2D {}: {error}", source.sound_path);
                            return self.say(problem);
                        }
                    }
                }
                if let Some(source) = world.get_mut::<SceneAudioSource2D>(entity) {
                    source.play();
                }
            }
            SoundRequest::Stop(entity) => {
                if let Some(source) = world.get_mut::<SceneAudioSource2D>(entity) {
                    source.stop(0.0);
                }
            }
            SoundRequest::Once { file, at, volume, pitch, bus } => {
                let resources = &world.resources;
                let Some(assets) = resources.get::<crate::assets2d::SceneAssets>() else { return };
                let clip = match assets.sound(&file) {
                    Ok(clip) => clip,
                    Err(error) => return self.say(format!("play_sound {file}: {error}")),
                };
                let Some(mixer) = resources.get::<std::sync::Arc<AudioMixer>>() else { return };
                let ears = resources.get::<ActiveAudioListener2D>().map(|ears| ears.position).unwrap_or_default();
                let mut source = AudioSource2D::default();
                (source.spatialize, source.volume, source.pitch) = (at.is_some(), volume, pitch);
                source.bus = match bus {
                    SoundBus::Music => AudioBus::Music,
                    SoundBus::Effects => AudioBus::Effects,
                    SoundBus::Interface => AudioBus::Interface,
                };
                source.clip = Some(clip);
                // The voice belongs to nobody, so it plays to its end.
                source.play(mixer, at.unwrap_or_default().truncate(), ears);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn only_what_can_be_played_is_a_sound() {
        let sounds = ["shot.ogg", "sounds/Rain.WAV", "theme.mp3", "theme.flac", "ogg"].map(super::is_sound);
        assert_eq!(sounds, [true, true, false, false, false]);
    }
}
