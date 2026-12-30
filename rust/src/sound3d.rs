//! Sounds that have a place in a 3D scene. In every frame distance, side and cone become the volume and the balance of
//! a voice of the mixer. Walls in between muffle it, and the room around the listener sends it back. Rays through the
//! colliders of the scene say where walls are, a few in each frame.
//!
//! An engine does this by itself for the scene it draws in 3D. It is heard from the first active
//! [`AudioListener3D`](crate::components3d::AudioListener3D), and without one from the camera.

use glam::Vec3;

use crate::assets3d::AssetPath;
use crate::components3d::AudioSource3D;
use crate::scene::EntityId;

#[cfg(feature = "audio")]
pub(crate) use play::{Sounds3D, Walls, sunk};

/// What should start or stop, for the engine to carry out with the next frame. Among the resources of a
/// [`World`](crate::scene::World).
#[derive(Debug, Default)]
pub struct SoundRequests3D {
    asked: Vec<(EntityId, bool)>,
    /// Sounds of their own at a place.
    placed: Vec<(AudioSource3D, Vec3)>,
    /// Files that are wanted soon.
    ready: Vec<AssetPath>,
}

impl SoundRequests3D {
    /// More are of no use, and nobody takes them from a world that isn't drawn.
    const MOST: usize = 256;

    /// Starts the [`AudioSource3D`](crate::components3d::AudioSource3D) of an entity, from the beginning if it plays
    /// already.
    pub fn play(&mut self, entity: EntityId) {
        self.ask(entity, true);
    }

    pub fn stop(&mut self, entity: EntityId) {
        self.ask(entity, false);
    }

    /// Plays a sound once at a place, such as a step or a shot, without an entity for it. `source` says how it is heard. A
    /// loop is played once too, and there is no way to stop it.
    pub fn play_at(&mut self, source: AudioSource3D, at: Vec3) {
        if self.placed.len() == Self::MOST {
            self.placed.remove(0);
        }
        self.placed.push((source, at));
    }

    /// Reads a file ahead, so that the first [`play_at`](Self::play_at) with it isn't late.
    pub fn get_ready(&mut self, file: AssetPath) {
        if self.ready.len() < Self::MOST && !self.ready.contains(&file) {
            self.ready.push(file);
        }
    }

    /// Lets go of the sounds at places that were asked for in ticks which nobody saw or heard.
    pub(crate) fn forget_placed(&mut self) {
        self.placed.clear();
    }

    #[cfg(test)]
    pub(crate) fn take_placed(&mut self) -> Vec<(AudioSource3D, Vec3)> {
        std::mem::take(&mut self.placed)
    }

    fn ask(&mut self, entity: EntityId, play: bool) {
        if self.asked.len() == Self::MOST {
            self.asked.remove(0);
        }
        self.asked.push((entity, play));
    }
}

#[cfg(feature = "audio")]
mod play {
    use std::collections::HashMap;
    use std::sync::{Arc, OnceLock};

    use glam::{Affine3, Vec2, Vec3};
    use horizon_audio::{
        AudioBus, AudioMixer, AudioRolloffMode, PlayOptions, Sound, SoundHandle, VoiceSpace, compute_spatial,
    };

    use super::SoundRequests3D;
    use crate::assets2d::SceneAssets;
    use crate::assets3d::AssetPath;
    use crate::components3d::{AudioArea3D, AudioBus3D, AudioRolloff3D, AudioSource3D};
    use crate::content::ContentStore;
    use crate::nature::Waters;
    use crate::physics3d::{BodyKind3D, CharacterBody3D, Filter, Physics3D, RigidBody3D};
    use crate::render3d::PageJobs;
    use crate::render3d::trial::{SOUND_ROOMS, SOUND_WALLS};
    use crate::scene::{ComponentId, EntityId, World};

    /// How much of a sound that is right beside the head is left out of the ear on the other side.
    const SIDE: f32 = 0.8;
    /// Nearer than this many metres a sound moves to the middle, or it would jump from ear to ear on the way through
    /// the head.
    const HEAD: f32 = 0.5;
    /// The part of a cone's half angle over which it goes down to nothing.
    const RIM: f32 = 0.25;
    /// Seconds over which a sound ends whose entity is gone or switched off. At once would click.
    const LET_GO: f32 = 0.05;
    /// Seconds for which a sound at a place waits for its file. A step that is heard later than that belongs to nothing.
    const LATE: f64 = 0.2;
    /// How many of those are heard at once at most, the newest ones.
    const PLACED: usize = 48;

    /// Metres before a source where a wall counts no more. A radio has a collider of its own, and stands on something.
    const AROUND: f32 = 0.4;
    /// Where a source is looked for, in metres to the right and up from the line to it. Somebody at the edge of a door hears half.
    const LOOKS: [(f32, f32); 5] = [(0.0, 0.0), (0.7, 0.0), (-0.7, 0.0), (0.0, 0.7), (0.0, -0.7)];
    /// The part of its volume that a thick wall takes from a sound, beside the high tones.
    const TAKEN: f32 = 0.6;
    /// How far the walls of a room can be away, in metres, and how many ways are looked for them.
    const ROOM: f32 = 60.0;
    const WAYS: usize = 13;
    /// How loud a closed room sends a sound back, against the sound right beside the listener.
    const SENT_BACK: f32 = 0.35;
    /// Seconds over which a listener comes into another room.
    const ENTER: f32 = 0.4;

    /// Metres below the surface at which somebody is wholly under water.
    const SUNK: f32 = 0.1;
    /// The part of its volume that the surface takes from a sound on the other side of it.
    const TURNED_BACK: f32 = 0.7;

    /// How far a place is under water, from 0 to 1.
    pub(crate) fn sunk(waters: Option<&Waters>, place: Vec3) -> f32 {
        waters.and_then(|waters| waters.at(place)).map_or(0.0, |water| (water.depth / SUNK).min(1.0))
    }

    /// What stands still and is no part of whoever listens.
    pub(crate) struct Walls<'a> {
        world: &'a World,
        physics: &'a Physics3D,
        listener: Option<EntityId>,
    }

    impl<'a> Walls<'a> {
        /// `None` without physics, as in an editor.
        pub fn new(world: &'a World, ears: EntityId) -> Option<Self> {
            let physics = world.resources.get::<Physics3D>()?;
            let up = std::iter::successors(Some(ears), |id| world.parent_of(*id).flatten());
            let is_body = |id: &EntityId| world.get::<CharacterBody3D>(*id).is_some() || world.get::<RigidBody3D>(*id).is_some();
            // The camera may hang behind the player, whose back is no wall.
            let listener = up.take(32).find(is_body);
            Some(Self { world, physics, listener })
        }

        /// The body of whoever listens.
        pub fn listener(&self) -> Option<EntityId> {
            self.listener
        }

        /// Metres to the first wall, and the way it faces.
        pub fn first(&self, from: Vec3, direction: Vec3, distance: f32) -> Option<(f32, Vec3)> {
            let filter = Filter { exclude: self.listener, ..Default::default() };
            let hit = self.physics.raycast(from, direction, distance, filter)?;
            // A crate that rolls by or somebody who walks past would make a sound flutter.
            let falls = |body: &RigidBody3D| body.kind == BodyKind3D::Dynamic;
            let moves = self.world.get::<CharacterBody3D>(hit.entity).is_some()
                || self.world.get::<RigidBody3D>(hit.entity).is_some_and(falls);
            (!moves).then_some((hit.distance, hit.normal))
        }

        fn away(&self, from: Vec3, direction: Vec3, distance: f32) -> Option<f32> {
            self.first(from, direction, distance).map(|(away, _)| away)
        }

        /// Whether a wall is between somebody and one of [`LOOKS`].
        fn hide(&self, ears: Vec3, source: Vec3, look: usize) -> bool {
            let ahead = (source - ears).normalize_or_zero();
            let right = ahead.any_orthonormal_vector();
            let (x, y) = LOOKS[look % LOOKS.len()];
            let to = source + right * x + ahead.cross(right) * y - ears;
            let (way, reach) = (to.normalize_or_zero(), to.length() - AROUND);
            if reach <= 0.0 || ahead == Vec3::ZERO {
                return false;
            }
            // A look beside a radio at a wall ends in that wall, which stands behind the radio and not before it.
            let is_behind = |(away, faces): (f32, Vec3)| (ears + way * away - source).dot(faces) > AROUND;
            self.first(ears, way, reach).is_some_and(is_behind)
        }
    }

    /// The room around the listener, found bit by bit.
    #[derive(Default)]
    struct Around {
        /// Metres to the wall on each way. More than [`ROOM`] where there is none.
        walls: [f32; WAYS],
        next: usize,
        known: bool,
        metres: f32,
        /// From 0 outside to 1 in a closed room.
        closed: f32,
    }

    impl Around {
        /// Eight ways around, four halfway up, and up. The ground says nothing, because it is outside as well.
        fn way(number: usize) -> Vec3 {
            let turn = |share: f32| Vec3::new((share * std::f32::consts::TAU).cos(), 0.0, (share * std::f32::consts::TAU).sin());
            match number % WAYS {
                around @ 0..8 => turn(around as f32 / 8.0),
                up @ 8..12 => (turn((up as f32 + 0.5) / 4.0) + Vec3::Y).normalize(),
                _ => Vec3::Y,
            }
        }

        fn look(&mut self, walls: &Walls, ears: Vec3, seconds: f32) {
            let looks = if self.known { 2 } else { WAYS };
            for _ in 0..looks {
                let found = walls.away(ears, Self::way(self.next), ROOM);
                self.walls[self.next] = found.unwrap_or(ROOM * 2.0);
                self.next = (self.next + 1) % WAYS;
            }
            let there = || self.walls.iter().filter(|wall| **wall <= ROOM);
            let count = there().count() as f32;
            // A street between houses has most of its walls, but no roof.
            let share = ((count / WAYS as f32 - 0.5) / 0.4).clamp(0.0, 1.0);
            let closed = share * share * (3.0 - 2.0 * share);
            let metres = if count > 0.0 { there().sum::<f32>() / count } else { self.metres };
            let step = if self.known { (seconds / ENTER).clamp(0.0, 1.0) } else { 1.0 };
            self.closed += (closed - self.closed) * step;
            self.metres += (metres - self.metres) * step;
            self.known = true;
        }
    }

    /// The volume and the balance of a source at `place`, as somebody at `ears` hears it.
    fn heard(source: &AudioSource3D, place: &Affine3, ears: &Affine3) -> (f32, f32) {
        if !source.spatialize {
            return (source.volume, 0.0);
        }
        let to = Vec3::from(place.translation - ears.translation);
        let away = to.length();
        let rolloff = match source.rolloff {
            AudioRolloff3D::Linear => AudioRolloffMode::Linear,
            AudioRolloff3D::Logarithmic => AudioRolloffMode::Logarithmic,
        };
        let (near, far) = (source.min_distance, source.max_distance);
        let (volume, _) = compute_spatial(Vec2::X * away, Vec2::ZERO, source.volume, near, far, 0.0, rolloff, true);
        let direction = to.normalize_or_zero();
        let right = Vec3::from(ears.matrix3.x_axis).normalize_or(Vec3::X);
        let side = direction.dot(right) * SIDE * (away / HEAD).min(1.0);
        let half = source.cone_angle.clamp(0.0, 360.0) * 0.5;
        let cone = if half >= 180.0 || away < 1e-3 {
            1.0
        } else {
            let ahead = Vec3::from(-place.matrix3.z_axis).normalize_or(Vec3::NEG_Z);
            let angle = ahead.dot(-direction).clamp(-1.0, 1.0).acos().to_degrees();
            ((half - angle) / (half * RIM).max(0.01)).clamp(0.0, 1.0)
        };
        (volume * cone, side)
    }

    /// Where the files of a scene are read from.
    #[derive(Clone)]
    enum Files {
        Scene(SceneAssets),
        Store(Arc<ContentStore>),
        Global,
    }

    impl Files {
        fn of(world: &World) -> Self {
            if let Some(assets) = world.resources.get::<SceneAssets>() {
                return Self::Scene(assets.clone());
            }
            world.resources.get::<Arc<ContentStore>>().map_or(Self::Global, |store| Self::Store(store.clone()))
        }

        fn load(&self, path: &str) -> Option<Sound> {
            let store = match self {
                Self::Scene(assets) => assets.assets().store(),
                Self::Store(store) => store,
                Self::Global => ContentStore::global(),
            };
            let loaded = Sound::load_from_store(store, path);
            loaded.map_err(|error| crate::core::log_warning!("{path} can't be played: {error}")).ok()
        }
    }

    /// Read and decoded on a thread of its own, because a minute of music takes many frames. `None` in it for a file
    /// that can't be played.
    type Clip = Arc<OnceLock<Option<Sound>>>;

    /// A sound that was started and is not over.
    struct Voice {
        sound: Sound,
        /// Nothing while it is out of earshot, so that a hundred torches don't take the voices of the mixer. It goes on
        /// all the same.
        handle: Option<SoundHandle>,
        /// How far it was in seconds, and when that was, for the time without a handle.
        at: f64,
        when: f64,
        /// What the mixer was told last.
        told: Told,
    }

    #[derive(Clone, Copy, Default, PartialEq)]
    struct Told {
        volume: f32,
        side: f32,
        pitch: f32,
        looping: bool,
        space: VoiceSpace,
        bus: AudioBus,
    }

    /// Which of [`LOOKS`] end at a wall.
    #[derive(Default)]
    struct Hidden {
        looks: [bool; LOOKS.len()],
        next: usize,
        known: bool,
    }

    impl Hidden {
        /// The part of a source that is behind walls.
        fn look(&mut self, walls: &Walls, ears: Vec3, source: Vec3) -> f32 {
            let looks = if self.known { 1 } else { LOOKS.len() };
            for _ in 0..looks {
                self.looks[self.next] = walls.hide(ears, source, self.next);
                self.next = (self.next + 1) % LOOKS.len();
            }
            self.known = true;
            self.looks.iter().filter(|hidden| **hidden).count() as f32 / LOOKS.len() as f32
        }
    }

    /// Belongs to one component.
    struct Source {
        path: AssetPath,
        clip: Clip,
        /// It should start, and does as soon as its clip is there.
        wanted: bool,
        voice: Option<Voice>,
        hidden: Hidden,
        /// The frame that last came by.
        seen: u32,
        /// Whether the listener was within the last audible boundary of an audio area.
        in_area: bool,
    }

    /// A sound at a place that belongs to nobody.
    struct Placed {
        from: AudioSource3D,
        place: Affine3,
        source: Source,
        since: f64,
    }

    /// What all sounds of a frame have in common.
    struct Hearing<'a> {
        walls: Option<Walls<'a>>,
        waters: Option<&'a Waters>,
        ears: Affine3,
        /// How far they are under water.
        sunk: f32,
        /// How loud the room sends a sound back.
        closed: f32,
        area_wet: f32,
        mixer: &'a AudioMixer,
        now: f64,
    }

    impl Source {
        /// Starts it if it is time, and tells the mixer how it is heard now.
        fn hear(&mut self, from: &AudioSource3D, place: &Affine3, hearing: &Hearing) {
            let &Hearing { ref walls, waters, ref ears, sunk: under, closed, area_wet, mixer, now } = hearing;
            let (mut volume, side) = heard(from, place, ears);
            let mut space = VoiceSpace { echo: area_wet * from.reverb.clamp(0.0, 1.0), ..VoiceSpace::default() };
            if from.spatialize && volume > 0.0 && (self.wanted || self.voice.is_some()) {
                if let Some(walls) = walls.as_ref().filter(|_| from.occlusion > 0.0 && SOUND_WALLS.on()) {
                    let hidden = self.hidden.look(walls, ears.translation.into(), place.translation.into());
                    space.muffled = hidden * from.occlusion.min(1.0);
                }
                // A room is full of a sound also where its source is far or behind a corner, so the echo goes down with the
                // root of the distance only.
                let reflected = closed * from.reverb.clamp(0.0, 1.0) * (from.volume / volume).clamp(1.0, 16.0).sqrt();
                space.echo = space.echo.max(reflected);
                volume *= 1.0 - TAKEN * space.muffled;
                // What is dull for ears under water is so for all sounds together, see `AudioMixer::set_under_water`.
                let below = sunk(waters, place.translation.into());
                space.muffled = space.muffled.max(below - under);
                volume *= 1.0 - TURNED_BACK * (below - under).abs();
            } else {
                // By the time it is heard again it may be somewhere else.
                self.hidden.known = false;
            }
            if self.wanted
                && let Some(sound) = self.clip.get()
            {
                self.wanted = false;
                self.voice = sound.clone().map(|sound| Voice::new(sound, now));
            }
            if let Some(voice) = &mut self.voice
                && !voice.go_on(mixer, from, (volume, side, space), now)
            {
                self.voice = None;
            }
        }

        fn stop(&mut self, mixer: &AudioMixer, seconds: f32) {
            self.wanted = false;
            if let Some(handle) = self.voice.take().and_then(|voice| voice.handle) {
                mixer.stop(handle, seconds);
            }
        }
    }

    /// The sounds of one scene.
    #[derive(Default)]
    pub(crate) struct Sounds3D {
        sources: HashMap<ComponentId, Source>,
        placed: Vec<Placed>,
        clips: HashMap<AssetPath, Clip>,
        jobs: Option<Arc<dyn PageJobs>>,
        mixer: Option<Arc<AudioMixer>>,
        around: Around,
        /// When the last frame was, in seconds.
        last: f64,
        frames: u32,
    }

    impl Drop for Sounds3D {
        fn drop(&mut self) {
            if let Some(mixer) = &self.mixer {
                let placed = self.placed.iter_mut().map(|one| &mut one.source);
                self.sources.values_mut().chain(placed).for_each(|source| source.stop(mixer, LET_GO));
            }
        }
    }

    impl Sounds3D {
        /// See `Layer::fade_sounds_out` of the engine.
        pub fn fade_out(&mut self, seconds: f32, ends: bool) {
            let Some(mixer) = &self.mixer else { return };
            let placed = self.placed.iter_mut().map(|one| &mut one.source);
            for source in self.sources.values_mut().chain(placed) {
                if ends {
                    source.stop(mixer, seconds);
                } else if let Some(handle) = source.voice.as_ref().and_then(|voice| voice.handle) {
                    mixer.fade_to(handle, 0.0, seconds);
                }
            }
        }

        /// `places` has every source that is switched on, with its pose in this frame. `now` is in seconds.
        pub fn update(
            &mut self,
            world: &mut World,
            places: &[(ComponentId, Affine3)],
            (listener, ears): (EntityId, Affine3),
            mixer: &Arc<AudioMixer>,
            now: f64,
        ) {
            self.take_placed(world, now);
            if places.is_empty() && self.sources.is_empty() && self.placed.is_empty() {
                return;
            }
            if self.mixer.is_none() {
                self.mixer = Some(mixer.clone());
            }
            self.frames = self.frames.wrapping_add(1);
            for (id, _) in places {
                if let Some(from) = world.component::<AudioSource3D>(*id) {
                    self.meet(world, *id, mixer, &from.clip, from.autoplay);
                } else if let Some(area) = world.component::<AudioArea3D>(*id) {
                    self.meet(world, *id, mixer, &area.sound, false);
                }
            }
            let frames = self.frames;
            self.sources.retain(|id, source| {
                if source.seen != frames {
                    // A loop that is only switched off goes on when it is switched on again.
                    let loops = source.wanted || source.voice.as_ref().is_some_and(|voice| voice.told.looping);
                    source.stop(mixer, LET_GO);
                    source.wanted = loops;
                    source.in_area = false;
                }
                source.seen == frames || world.component::<AudioSource3D>(*id).is_some() || world.component::<AudioArea3D>(*id).is_some()
            });
            let requests = world.resources.get_mut::<SoundRequests3D>().map_or_else(Vec::new, |requests| std::mem::take(&mut requests.asked));
            for (entity, play) in requests {
                let Some((id, _)) = places.iter().find(|(id, _)| id.owner == entity && world.component::<AudioSource3D>(*id).is_some()) else { continue };
                let Some(source) = self.sources.get_mut(id) else { continue };
                source.stop(mixer, 0.0);
                source.wanted = play;
            }
            let seconds = (now - std::mem::replace(&mut self.last, now)).clamp(0.0, 1.0) as f32;
            let walls = Walls::new(world, listener);
            let head = Vec3::from(ears.translation);
            let mut closed = 0.0;
            if let Some(walls) = walls.as_ref().filter(|_| SOUND_ROOMS.on()) {
                self.around.look(walls, head, seconds);
                closed = self.around.closed * SENT_BACK;
            }
            let areas: Vec<_> = places.iter().filter_map(|(id, place)| {
                let area = world.component::<AudioArea3D>(*id)?;
                Some((*id, area, area.weight(*place, head)))
            }).collect();
            let (wet, decay, covers) = areas.iter().fold((0.0_f32, 0.0_f32, 0.0_f32), |(wet, decay, covers), (_, area, weight)| {
                let preset = area.reverb.preset.decay();
                if preset == 0.0 || !area.reverb.wet.is_finite() {
                    return (wet, decay, covers);
                }
                let share = weight * area.reverb.wet.clamp(0.0, 1.0);
                if share == 0.0 {
                    return (wet, decay, covers);
                }
                let seconds = if area.reverb.decay.is_finite() && area.reverb.decay > 0.0 {
                    area.reverb.decay.clamp(0.25, 6.0)
                } else {
                    preset
                };
                (wet + share, decay + seconds * share, covers.max(*weight))
            });
            if wet > 0.0 {
                mixer.blend_room_decay(self.around.metres, decay / wet, covers);
                closed *= 1.0 - covers;
            } else {
                mixer.set_room(self.around.metres);
            }
            let waters = world.resources.get::<Waters>();
            let hearing = Hearing { walls, waters, ears, sunk: sunk(waters, head), closed, area_wet: wet.min(1.0), mixer, now };
            for (id, place) in places {
                if let (Some(from), Some(source)) = (world.component::<AudioSource3D>(*id), self.sources.get_mut(id)) {
                    source.hear(from, place, &hearing);
                }
            }
            for (id, area, weight) in areas {
                let Some(source) = self.sources.get_mut(&id) else { continue };
                let inside = weight > 0.0;
                if inside && !source.in_area {
                    source.wanted = true;
                } else if !inside && source.in_area {
                    source.stop(mixer, LET_GO);
                }
                source.in_area = inside;
                if inside {
                    let from = AudioSource3D {
                        volume: area.volume * weight,
                        looping: area.looping,
                        bus: area.bus,
                        spatialize: false,
                        ..Default::default()
                    };
                    source.hear(&from, &ears, &hearing);
                }
            }
            for one in &mut self.placed {
                one.source.hear(&one.from, &one.place, &hearing);
            }
            self.placed.retain(|one| one.source.voice.is_some() || one.source.wanted && now - one.since < LATE);
        }

        /// Takes the sounds that were asked for at a place, and reads files ahead.
        fn take_placed(&mut self, world: &mut World, now: f64) {
            let Some(requests) = world.resources.get_mut::<SoundRequests3D>() else { return };
            if requests.placed.is_empty() && requests.ready.is_empty() {
                return;
            }
            let (placed, ready) = (std::mem::take(&mut requests.placed), std::mem::take(&mut requests.ready));
            for file in ready {
                self.clip(world, &file);
            }
            for (from, at) in placed {
                let clip = self.clip(world, &from.clip);
                let from = AudioSource3D { looping: false, ..from };
                let source = Source {
                    path: from.clip.clone(),
                    clip,
                    wanted: true,
                    voice: None,
                    hidden: Hidden::default(),
                    seen: 0,
                    in_area: false,
                };
                self.placed.push(Placed { from, place: Affine3::from_translation(at), source, since: now });
            }
            let old = self.placed.len().saturating_sub(PLACED);
            // Their voices end by themselves in a moment.
            self.placed.drain(..old);
        }

        /// The file of a clip was written. Whoever has it takes the new one, and what plays begins again with it.
        pub fn changed(&mut self, file: &AssetPath) -> bool {
            let known = self.clips.remove(file).is_some();
            // The next frame meets a source with another file, and takes its clip anew.
            for source in self.sources.values_mut().filter(|source| source.path == *file) {
                source.path = AssetPath::default();
            }
            known
        }

        /// The sounds that are decoded now.
        pub fn decoded(&self) -> impl Iterator<Item = &Sound> {
            self.clips.values().filter_map(|clip| clip.get()?.as_ref())
        }

        /// Makes sure that a source is known, and that its clip is on its way.
        fn meet(&mut self, world: &World, id: ComponentId, mixer: &AudioMixer, path: &AssetPath, autoplay: bool) {
            if let Some(source) = self.sources.get_mut(&id)
                && source.path == *path
            {
                source.seen = self.frames;
                return;
            }
            let clip = self.clip(world, path);
            let source = self.sources.entry(id).or_insert_with(|| Source {
                path: path.clone(),
                clip: clip.clone(),
                wanted: autoplay,
                voice: None,
                hidden: Hidden::default(),
                seen: 0,
                in_area: false,
            });
            source.seen = self.frames;
            if source.path != *path {
                // Somebody chose another file while it played.
                let plays = source.wanted || source.voice.is_some();
                source.stop(mixer, LET_GO);
                (source.path, source.clip, source.wanted) = (path.clone(), clip, plays);
            }
        }

        fn clip(&mut self, world: &World, path: &AssetPath) -> Clip {
            if let Some(clip) = self.clips.get(path) {
                return clip.clone();
            }
            let clip = Clip::default();
            self.clips.insert(path.clone(), clip.clone());
            if path.as_str().is_empty() {
                let _ = clip.set(None);
                return clip;
            }
            let jobs = self.jobs.get_or_insert_with(|| {
                #[cfg(target_arch = "wasm32")]
                return Arc::new(crate::render3d::InlineJobs);
                #[cfg(not(target_arch = "wasm32"))]
                Arc::new(crate::core::threading::WorkScheduler::new(1))
            });
            let (files, path, into) = (Files::of(world), path.clone(), clip.clone());
            jobs.start(Box::new(move || {
                let _ = into.set(files.load(path.as_str()));
            }));
            clip
        }

        #[cfg(test)]
        fn give(&mut self, path: &str, sound: Sound) {
            self.clips.insert(AssetPath::new(path), Arc::new(OnceLock::from(Some(sound))));
        }
    }

    impl Voice {
        fn new(sound: Sound, now: f64) -> Self {
            Self { sound, handle: None, at: 0.0, when: now, told: Told::default() }
        }

        /// Tells the mixer what is new. Whether it isn't over yet.
        fn go_on(&mut self, mixer: &AudioMixer, from: &AudioSource3D, (volume, side, space): (f32, f32, VoiceSpace), now: f64) -> bool {
            let (audible, pitch, looping) = (volume > 0.0, from.pitch, from.looping);
            let bus = match from.bus {
                AudioBus3D::Music => AudioBus::Music,
                AudioBus3D::Effects => AudioBus::Effects,
                AudioBus3D::Interface => AudioBus::Interface,
            };
            if let Some(handle) = self.handle {
                let Some(at) = mixer.position(handle) else { return false };
                if !audible {
                    mixer.stop(handle, 0.0);
                    (self.handle, self.at, self.when) = (None, at, now);
                    self.told.looping = looping;
                    return true;
                }
                let told = std::mem::replace(&mut self.told, Told { volume, side, pitch, looping, space, bus });
                if told.volume != volume {
                    mixer.set_volume(handle, volume);
                }
                if told.side != side {
                    mixer.set_pan(handle, side);
                }
                if told.pitch != pitch {
                    mixer.set_pitch(handle, pitch);
                }
                if told.looping != looping {
                    mixer.set_loop(handle, looping);
                }
                if told.bus != bus {
                    mixer.set_bus(handle, bus);
                }
                if told.space != space {
                    mixer.set_space(handle, space);
                }
                return true;
            }
            let length = f64::from(self.sound.duration());
            let mut at = self.at + (now - self.when) * f64::from(pitch.max(0.0));
            if at >= length {
                if !looping || length <= 0.0 {
                    return false;
                }
                at %= length;
            }
            (self.at, self.when) = (at, now);
            self.told = Told { volume, side, pitch, looping, space, bus };
            if audible {
                let fade_in = if at == 0.0 { from.fade_in } else { 0.0 };
                let start_seconds = at as f32;
                let options = PlayOptions { bus, volume, pitch, pan: side, looping, fade_in, start_seconds };
                let handle = mixer.play_with(Some(&self.sound), options);
                if space != VoiceSpace::default() {
                    mixer.set_space(handle, space);
                }
                self.handle = Some(handle);
            }
            true
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        use crate::components3d::{AudioListener3D, Camera3D};
        use crate::nature::Water3D;
        use crate::physics3d::{Collider3D, SpringArm3D};
        use crate::scene::Transform3D;
        use crate::scene3d::{Extractor3D, ViewRequest3D};

        const RATE: u32 = 48_000;

        fn at(x: f32, y: f32, z: f32) -> Affine3 {
            Affine3::from_translation(Vec3::new(x, y, z))
        }

        #[test]
        fn distance_side_and_cone_are_heard() {
            let source = AudioSource3D { min_distance: 2.0, max_distance: 12.0, ..Default::default() };
            let ears = at(0.0, 0.0, 0.0);
            let near = |a: (f32, f32), b: (f32, f32)| {
                assert!((a.0 - b.0).abs() < 1e-4 && (a.1 - b.1).abs() < 1e-4, "{a:?} and not {b:?}");
            };
            near(heard(&source, &at(0.0, 0.0, -1.0), &ears), (1.0, 0.0));
            near(heard(&source, &at(0.0, 0.0, -7.0), &ears), (0.5, 0.0));
            near(heard(&source, &at(7.0, 0.0, 0.0), &ears), (0.5, SIDE));
            near(heard(&source, &at(-7.0, 0.0, 0.0), &ears), (0.5, -SIDE));
            near(heard(&source, &at(0.0, 12.0, 0.0), &ears), (0.0, 0.0));
            // Whoever turns round has it on the other side.
            let turned = Affine3::from_rotation_y(std::f32::consts::PI);
            near(heard(&source, &at(7.0, 0.0, 0.0), &turned), (0.5, -SIDE));
            // Right through the head.
            near(heard(&source, &at(0.0, 0.0, 0.0), &ears), (1.0, 0.0));

            // It looks along -Z, so away from somebody behind it.
            let cone = AudioSource3D { cone_angle: 90.0, ..source.clone() };
            near(heard(&cone, &at(0.0, 0.0, 1.0), &ears), (1.0, 0.0));
            near(heard(&cone, &at(0.0, 0.0, -1.0), &ears), (0.0, 0.0));
            let flat = AudioSource3D { spatialize: false, volume: 0.3, ..cone };
            near(heard(&flat, &at(99.0, 0.0, 0.0), &ears), (0.3, 0.0));
        }

        /// A world with a camera on an arm of 4 m, and a horn of one second to the left of the player.
        struct Stage {
            world: World,
            extractor: Extractor3D,
            sounds: Sounds3D,
            mixer: Arc<AudioMixer>,
            horn: EntityId,
            now: f64,
        }

        impl Stage {
            fn new(horn: AudioSource3D) -> Self {
                let mut world = World::new();
                let place = |world: &mut World, at: Vec3| {
                    let id = world.spawn("");
                    let pose = Transform3D { position: at, ..Default::default() };
                    world.set_spatial(id, crate::scene::Spatial::D3(pose));
                    id
                };
                let player = place(&mut world, Vec3::ZERO);
                world.add(player, SpringArm3D { length: 4.0, ..Default::default() });
                let camera = place(&mut world, Vec3::ZERO);
                world.set_parent(camera, Some(player));
                world.add(camera, Camera3D::default());
                let id = place(&mut world, Vec3::new(-3.0, 0.0, 4.0));
                world.add(id, AudioSource3D { clip: AssetPath::new("horn.ogg"), ..horn });
                let mut sounds = Sounds3D::default();
                sounds.give("horn.ogg", Sound::from_levels(&vec![0.5; RATE as usize * 2], RATE, "horn").unwrap());
                let mixer = Arc::new(AudioMixer::new(RATE));
                Self { world, extractor: Extractor3D::default(), sounds, mixer, horn: id, now: 0.0 }
            }

            /// A frame of a tenth of a second, and what is heard left and right in its last moment.
            fn frame(&mut self) -> [f32; 2] {
                self.extractor.extract(&self.world, 1.0, &[ViewRequest3D::default()]);
                let ears = self.extractor.ears(&self.world, 1.0).unwrap();
                self.sounds.update(&mut self.world, self.extractor.sounds(), ears, &self.mixer, self.now);
                self.now += 0.1;
                let out = self.mixer.render_frames(RATE as usize / 10);
                [out[out.len() - 2], out[out.len() - 1]]
            }

            fn ask(&mut self, play: bool) {
                self.world.resources.get_or_default::<SoundRequests3D>().ask(self.horn, play);
            }

            fn put(&mut self, x: f32) {
                let entity = self.world.entity_mut(self.horn).unwrap();
                entity.transform3d_mut().unwrap().position.x = x;
            }
        }

        #[test]
        fn a_script_starts_and_stops_a_sound_with_a_place() {
            let mut stage = Stage::new(AudioSource3D { min_distance: 4.0, ..Default::default() });
            assert_eq!(stage.frame(), [0.0; 2]);
            stage.ask(true);
            // Heard from the end of the arm, so exactly from the left.
            let [left, right] = stage.frame();
            assert!((left - 0.5).abs() < 1e-3 && (right - 0.1).abs() < 1e-3, "{left} {right}");
            stage.put(3.0);
            let [left, right] = stage.frame();
            assert!((left - 0.1).abs() < 1e-3 && (right - 0.5).abs() < 1e-3, "{left} {right}");
            stage.ask(false);
            assert_eq!(stage.frame(), [0.0; 2]);
            stage.ask(true);
            let heard = (0..20).take_while(|_| stage.frame() != [0.0; 2]).count();
            assert!((9..=11).contains(&heard), "a second of sound was heard for {heard} tenths");
        }

        #[test]
        fn an_audio_area_starts_and_fades_without_a_script() {
            let mut stage = Stage::new(AudioSource3D::default());
            let area = stage.world.spawn("Wind");
            stage.world.set_spatial(area, crate::scene::Spatial::D3(Transform3D {
                position: Vec3::new(8.0, 0.0, 4.0),
                ..Default::default()
            }));
            stage.world.add(area, AudioArea3D {
                size: Vec3::splat(2.0),
                sound: AssetPath::new("horn.ogg"),
                fade: 2.0,
                ..Default::default()
            });
            assert_eq!(stage.frame(), [0.0; 2]);
            let mut hears_at = |x| {
                stage.world.entity_mut(area).unwrap().transform3d_mut().unwrap().position.x = x;
                let _ = stage.frame();
                stage.frame()
            };
            let full = hears_at(0.0);
            let half = hears_at(2.0);
            let silent = hears_at(3.5);
            assert!(full.iter().all(|sample| (*sample - 0.5).abs() < 0.01), "{full:?}");
            assert!(half.iter().all(|sample| (*sample - 0.25).abs() < 0.01), "{half:?}");
            assert_eq!(silent, [0.0; 2]);
        }

        /// The sounds of a scene that goes, first while it still draws and then without it.
        #[test]
        fn a_sound_goes_out_with_its_scene() {
            let mut stage = Stage::new(AudioSource3D { min_distance: 4.0, ..Default::default() });
            stage.frame();
            stage.ask(true);
            let full = stage.frame()[0];
            stage.sounds.fade_out(1.0, false);
            for _ in 0..4 {
                stage.frame();
            }
            let half = stage.frame()[0] / full;
            assert!((half - 0.5).abs() < 0.05, "{half}");
            stage.sounds.fade_out(1.0, true);
            stage.sounds = Sounds3D::default();
            let out = stage.mixer.render_frames(RATE as usize / 4);
            let quarter = out[out.len() - 2] / full;
            assert!((quarter - 0.25).abs() < 0.05, "{quarter}");
            stage.mixer.render_frames(RATE as usize * 3 / 10);
            assert_eq!(stage.mixer.playing(), 0);
        }

        #[test]
        fn a_sound_that_plays_goes_to_another_bus() {
            let mut stage = Stage::new(AudioSource3D { min_distance: 9.0, looping: true, autoplay: true, ..Default::default() });
            stage.mixer.set_bus_muted(AudioBus::Music, true);
            stage.frame();
            assert!(stage.frame()[0] > 0.1);
            let mut turn_to = |bus: AudioBus3D| {
                stage.world.get_mut::<AudioSource3D>(stage.horn).unwrap().bus = bus;
                (0..3).for_each(|_| _ = stage.frame());
                stage.frame()[0]
            };
            assert_eq!(turn_to(AudioBus3D::Music), 0.0, "the bus of music is silent");
            assert!(turn_to(AudioBus3D::Effects) > 0.1);
        }

        #[test]
        fn a_sound_at_a_place_needs_no_entity() {
            let mut stage = Stage::new(AudioSource3D::default());
            let ask = |stage: &mut Stage, clip: &str| {
                let from = AudioSource3D { clip: AssetPath::new(clip), min_distance: 4.0, looping: true, ..Default::default() };
                stage.world.resources.get_or_default::<SoundRequests3D>().play_at(from, Vec3::new(3.0, 0.0, 4.0));
            };
            ask(&mut stage, "horn.ogg");
            let [left, right] = stage.frame();
            assert!((left - 0.1).abs() < 1e-3 && (right - 0.5).abs() < 1e-3, "{left} {right}");
            let heard = (0..20).take_while(|_| stage.frame() != [0.0; 2]).count();
            assert!((8..=10).contains(&heard), "once, although it says it is a loop: {heard}");
            assert!(stage.sounds.placed.is_empty());
            // A file that comes too late isn't heard any more.
            stage.sounds.clips.insert(AssetPath::new("late.ogg"), Clip::default());
            ask(&mut stage, "late.ogg");
            stage.frame();
            assert_eq!(stage.sounds.placed.len(), 1);
            (0..3).for_each(|_| _ = stage.frame());
            assert!(stage.sounds.placed.is_empty());
            // A crowd doesn't take all voices of the mixer.
            (0..100).for_each(|_| ask(&mut stage, "horn.ogg"));
            stage.frame();
            assert_eq!(stage.sounds.placed.len(), PLACED);
        }

        #[test]
        fn a_file_that_is_saved_is_heard_at_once() {
            let mut stage = Stage::new(AudioSource3D { min_distance: 9.0, looping: true, autoplay: true, ..Default::default() });
            stage.frame();
            let before = stage.frame()[0];
            assert!(!stage.sounds.changed(&AssetPath::new("drum.ogg")));
            assert!(stage.sounds.changed(&AssetPath::new("horn.ogg")));
            stage.sounds.give("horn.ogg", Sound::from_levels(&vec![0.25; RATE as usize * 2], RATE, "horn").unwrap());
            // The old one fades out meanwhile.
            stage.frame();
            stage.frame();
            let now = stage.frame()[0];
            assert!((now - before * 0.5).abs() < 1e-2, "{now} after {before}");
        }

        #[test]
        fn what_comes_out_of_the_mixer_on_the_way_past_a_sound() {
            let horn = AudioSource3D { min_distance: 1.0, max_distance: 20.0, looping: true, autoplay: true, ..Default::default() };
            let mut stage = Stage::new(horn);
            let mut last = [0.0; 2];
            println!("metres to the right, left, right");
            for x in [-20.0, -15.0, -10.0, -5.0, -1.0, 0.0, 1.0, 5.0, 10.0, 15.0, 20.0] {
                stage.put(x);
                // The mixer goes to a new volume over a moment.
                stage.frame();
                let [left, right] = stage.frame();
                println!("{x:>6} {left:.3} {right:.3}");
                match x {
                    _ if x <= -20.0 || x >= 20.0 => assert_eq!([left, right], [0.0; 2]),
                    _ if x < 0.0 => assert!(left > right && left > last[0], "{x} m: {left} {right}"),
                    _ if x > 1.0 => assert!(right > left && right < last[1], "{x} m: {left} {right}"),
                    _ => {}
                }
                last = [left, right];
            }
        }

        #[test]
        fn a_loop_starts_with_the_scene_and_takes_no_voice_when_it_is_far() {
            let source = AudioSource3D { autoplay: true, looping: true, ..Default::default() };
            let mut stage = Stage::new(source);
            assert!(stage.frame()[0] > 0.1);
            stage.put(500.0);
            assert_eq!(stage.frame(), [0.0; 2]);
            assert_eq!(stage.mixer.playing(), 0);
            for _ in 0..15 {
                stage.frame();
            }
            stage.put(-3.0);
            assert!(stage.frame()[0] > 0.1);
            // It went on while nobody heard it: 1.8 seconds have passed, and the last tenth of them was heard.
            let voice = stage.sounds.sources.values().next().unwrap().voice.as_ref().unwrap();
            let at = stage.mixer.position(voice.handle.unwrap()).unwrap();
            assert!((at - 0.8).abs() < 0.01, "{at}");

            // Switched off it is silent, and goes on afterwards.
            stage.world.set_entity_enabled(stage.horn, false);
            stage.frame();
            assert_eq!(stage.frame(), [0.0; 2]);
            stage.world.set_entity_enabled(stage.horn, true);
            assert!(stage.frame()[0] > 0.1);
            stage.world.destroy(stage.horn);
            stage.frame();
            assert!(stage.sounds.sources.is_empty() && stage.mixer.playing() == 0);
        }

        /// A box in the world, as physics knows it. `extents` are its whole sides.
        fn wall(world: &mut World, at: Vec3, extents: Vec3) -> EntityId {
            let id = world.spawn("");
            world.set_spatial(id, crate::scene::Spatial::D3(Transform3D { position: at, ..Default::default() }));
            world.add(id, Collider3D { size: extents, ..Default::default() });
            id
        }

        fn settle(world: &mut World) {
            let mut physics = world.resources.remove::<Physics3D>().unwrap_or_default();
            physics.sync(world);
            world.resources.insert(physics);
        }

        #[test]
        fn a_wall_muffles_and_a_gap_lets_half_through() {
            let mut world = World::new();
            let ears = world.spawn("");
            // It ends right at the line between the two.
            let id = wall(&mut world, Vec3::new(-5.0, 0.0, -5.0), Vec3::new(10.0, 10.0, 0.2));
            settle(&mut world);
            let hidden = |world: &World, source: Vec3| {
                let walls = Walls::new(world, ears).unwrap();
                Hidden::default().look(&walls, Vec3::ZERO, source)
            };
            assert_eq!(hidden(&world, Vec3::new(-4.0, 0.0, -10.0)), 1.0);
            assert_eq!(hidden(&world, Vec3::new(4.0, 0.0, -10.0)), 0.0);
            let edge = hidden(&world, Vec3::new(0.05, 0.0, -10.0));
            assert!(edge > 0.0 && edge < 1.0, "{edge}");
            // What stands right behind the source is no wall before it.
            assert_eq!(hidden(&world, Vec3::new(-4.0, 0.0, -4.95)), 0.0);
            // Somebody who runs past.
            world.add(id, CharacterBody3D::default());
            settle(&mut world);
            assert_eq!(hidden(&world, Vec3::new(-4.0, 0.0, -10.0)), 0.0);
        }

        #[test]
        fn a_room_is_closed_and_a_field_is_not() {
            let mut world = World::new();
            let ears = world.spawn("");
            wall(&mut world, Vec3::new(0.0, -1.1, 0.0), Vec3::new(100.0, 0.2, 100.0));
            settle(&mut world);
            let around = |world: &World| {
                let mut around = Around::default();
                around.look(&Walls::new(world, ears).unwrap(), Vec3::ZERO, 0.1);
                (around.closed, around.metres)
            };
            assert_eq!(around(&world).0, 0.0);
            for (at, extents) in [
                (Vec3::new(3.1, 0.0, 0.0), Vec3::new(0.2, 6.0, 6.4)),
                (Vec3::new(-3.1, 0.0, 0.0), Vec3::new(0.2, 6.0, 6.4)),
                (Vec3::new(0.0, 0.0, 3.1), Vec3::new(6.4, 6.0, 0.2)),
                (Vec3::new(0.0, 0.0, -3.1), Vec3::new(6.4, 6.0, 0.2)),
            ] {
                wall(&mut world, at, extents);
            }
            settle(&mut world);
            let court = around(&world);
            wall(&mut world, Vec3::new(0.0, 2.1, 0.0), Vec3::new(6.4, 0.2, 6.4));
            settle(&mut world);
            let room = around(&world);
            assert!(room.0 > 0.99 && court.0 < 1.0, "{court:?} {room:?}");
            assert!((2.0..5.0).contains(&room.1), "{room:?}");
        }

        #[test]
        fn a_sound_behind_a_wall_is_quieter_and_comes_back_when_the_wall_is_gone() {
            let horn = AudioSource3D { min_distance: 9.0, looping: true, autoplay: true, reverb: 0.0, ..Default::default() };
            let mut stage = Stage::new(horn);
            let door = wall(&mut stage.world, Vec3::new(-1.5, 0.0, 4.0), Vec3::new(0.2, 8.0, 8.0));
            settle(&mut stage.world);
            stage.frame();
            let behind = stage.frame()[0];
            stage.world.destroy(door);
            settle(&mut stage.world);
            (0..8).for_each(|_| _ = stage.frame());
            let open = stage.frame()[0];
            assert!(behind > 0.01 && behind < open * 0.6, "{behind} behind the door, {open} without it");
        }

        /// A lake around the sound, and then around the listener as well.
        #[test]
        fn the_surface_keeps_a_sound_on_its_side() {
            let horn = AudioSource3D { min_distance: 9.0, looping: true, autoplay: true, reverb: 0.0, ..Default::default() };
            let mut stage = Stage::new(horn);
            let heard = |stage: &mut Stage| {
                (0..4).for_each(|_| _ = stage.frame());
                stage.frame()[0]
            };
            let air = heard(&mut stage);
            let lake = stage.world.spawn("Lake");
            // The horn is 3 m to the left of whoever listens.
            let pose = Transform3D { position: Vec3::new(-3.0, 1.0, 4.0), ..Default::default() };
            stage.world.set_spatial(lake, crate::scene::Spatial::D3(pose));
            stage.world.add(lake, Water3D { size: Vec3::new(2.0, 4.0, 2.0), waves: 0.0, ..Default::default() });
            stage.world.fixed_update(1.0 / 60.0);
            let below = heard(&mut stage);
            stage.world.get_mut::<Water3D>(lake).unwrap().size = Vec3::new(40.0, 4.0, 40.0);
            stage.world.fixed_update(1.0 / 60.0);
            let ears = stage.extractor.ears(&stage.world, 1.0).unwrap().1.translation;
            assert_eq!(sunk(stage.world.resources.get::<Waters>(), ears.into()), 1.0);
            let both = heard(&mut stage);
            assert!(below > 0.01 && below < air * 0.4, "{below} from below, {air} in the air");
            assert!((both / air - 1.0).abs() < 0.01, "{both}, only the mixer makes that dull");
        }

        #[test]
        fn a_listener_of_its_own_comes_before_the_camera() {
            let mut stage = Stage::new(AudioSource3D { autoplay: true, min_distance: 1.0, ..Default::default() });
            stage.world.add(stage.horn, AudioListener3D::default());
            let [left, right] = stage.frame();
            assert!((left - 0.5).abs() < 1e-3 && (right - 0.5).abs() < 1e-3, "{left} {right}");
        }
    }
}
