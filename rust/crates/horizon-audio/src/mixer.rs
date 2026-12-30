use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, TryLockError, Weak};
use std::thread::Thread;

use crate::effects::Wanted;
use crate::reader::Ahead;
use crate::room::{Reverb, Room, VoiceSpace};
use crate::voices::{Fade, Settings, Switches, Voice, Voices};
use crate::{
    AudioError, AudioPeaks, AudioStream, BiquadFilter, EchoEffect, LimiterEffect, Sound,
};

/// Which mixer bus a sound routes through.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
#[derive(serde::Serialize, serde::Deserialize)]
pub enum AudioBus {
    Music,
    #[default]
    Effects,
    Interface,
}

impl AudioBus {
    pub(crate) fn index(self) -> usize {
        match self {
            Self::Music => 0,
            Self::Effects => 1,
            Self::Interface => 2,
        }
    }
}

/// Handle to a playing voice.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
#[derive(serde::Serialize, serde::Deserialize)]
pub struct SoundHandle {
    slot: u32,
    id: u32,
}

impl SoundHandle {
    pub const NONE: Self = Self { slot: 0, id: 0 };

    pub fn is_none(self) -> bool {
        self.id == 0
    }
}

/// What a sound is started with, for [`AudioMixer::play_with`]. [`AudioMixer::play`] is this with the fields it has
/// arguments for.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PlayOptions {
    pub bus: AudioBus,
    pub volume: f32,
    /// How fast it is played, 2 an octave up and twice as quick.
    pub pitch: f32,
    /// From -1 all on the left to 1 all on the right.
    pub pan: f32,
    pub looping: bool,
    /// Seconds it takes to come up from silence, none for at once.
    pub fade_in: f32,
    /// Where in the sound it starts, in seconds of the sound.
    pub start_seconds: f32,
}

impl Default for PlayOptions {
    fn default() -> Self {
        Self {
            bus: AudioBus::Effects,
            volume: 1.0,
            pitch: 1.0,
            pan: 0.0,
            looping: false,
            fade_in: 0.0,
            start_seconds: 0.0,
        }
    }
}

pub const MAX_VOICES: usize = 48;
/// How often mixing looks again for the notes when the game is writing on them, before it goes on without.
const LOOKS: usize = 64;

/// What the game knows of a voice, and what it wants of it. A voice that isn't there has no id.
#[derive(Default)]
struct Slot {
    id: u32,
    started: u64,
    /// None for a stream.
    sound: Option<Sound>,
    can_seek: bool,
    /// It is fading out, and ends then.
    stopping: bool,
    is: Settings,
    /// In seconds of itself, after the last block.
    position: f64,
    wants: Wants,
}

/// What the voices that play haven't been told yet, in the order in which it is done. A later wish takes the place of the
/// same one before it, so there is never more than this, however long nothing is mixed.
#[derive(Default)]
struct Wants {
    end: bool,
    start: Option<Voice>,
    settings: bool,
    /// In seconds.
    seek: Option<f64>,
    level: Option<f32>,
    fade: Option<Fade>,
}

/// The volume of a bus or of the master.
struct Volume {
    /// After the last block, for one that fades.
    now: f32,
    set: bool,
    /// Where to, and in how many seconds.
    fade: Option<(f32, f32)>,
}

/// What has been used up. The game throws it away, because giving memory back can take a while.
enum Spent {
    Voice(Voice),
    Ring(Vec<f32>),
    Reverb(Reverb),
}

/// All that has been used up between two calls of the game fits in here.
const SPENT: usize = MAX_VOICES * 2 + 5;

/// The notes that the game writes and that mixing reads between two blocks.
struct Notes {
    slots: Vec<Slot>,
    next_id: u32,
    started: u64,
    music: SoundHandle,
    /// The three buses, and then the master.
    volumes: [Volume; 4],
    effects: Wanted,
    metres: Option<f32>,
    under_water: Option<f32>,
    /// A room for the voices with an echo, and the rate it is made for.
    reverb: Option<Reverb>,
    reverb_rate: u32,
    spent: Vec<Spent>,
    /// See [`AudioMixer::hold_new`].
    holds_new: bool,
}

/// Mixes playing sounds and streams into interleaved stereo `f32` output.
///
/// The mixer is safe to control from multiple threads. `mix()` renders into a caller-provided
/// buffer and is intended to be called by the audio output/device host.
///
/// An output asks for its next samples a few milliseconds before they are heard, so `mix()` never waits for the game. The game
/// notes down what it wants, and mixing takes the notes before a block when nobody is writing on them, or else before the next.
pub struct AudioMixer {
    notes: Mutex<Notes>,
    /// Only who mixes takes it, for as long as a block takes.
    voices: Mutex<Voices>,
    switches: Switches,
    /// The streams that play, for the thread that reads them ahead.
    streams: Mutex<Vec<Weak<Ahead>>>,
    ahead: OnceLock<Thread>,
}

impl AudioMixer {
    pub fn new(sample_rate: u32) -> Self {
        let volume = || Volume { now: 1.0, set: false, fade: None };
        Self {
            notes: Mutex::new(Notes {
                slots: (0..MAX_VOICES).map(|_| Slot::default()).collect(),
                next_id: 1,
                started: 0,
                music: SoundHandle::NONE,
                volumes: [volume(), volume(), volume(), volume()],
                effects: Wanted::default(),
                metres: None,
                under_water: None,
                reverb: None,
                reverb_rate: 0,
                spent: Vec::with_capacity(SPENT),
                holds_new: false,
            }),
            voices: Mutex::new(Voices::new(sample_rate)),
            switches: Switches::new(sample_rate),
            streams: Mutex::default(),
            ahead: OnceLock::new(),
        }
    }

    pub fn sample_rate(&self) -> u32 {
        self.switches.rate.load(Ordering::Relaxed)
    }

    pub fn set_sample_rate(&self, new_sample_rate: u32) {
        self.switches.rate.store(new_sample_rate.max(1), Ordering::Relaxed);
    }

    pub fn master_volume(&self) -> f32 {
        self.notes().volumes[MASTER].now
    }

    pub fn set_master_volume(&self, volume: f32) {
        self.notes().volumes[MASTER].set(volume);
    }

    pub fn volume_of(&self, bus: AudioBus) -> f32 {
        self.notes().volumes[bus.index()].now
    }

    pub fn set_bus_volume(&self, bus: AudioBus, volume: f32) {
        self.notes().volumes[bus.index()].set(volume);
    }

    pub fn playing(&self) -> usize {
        self.notes().slots.iter().filter(|slot| slot.id != 0).count()
    }

    pub fn play(
        &self,
        sound: Option<&Sound>,
        bus: AudioBus,
        volume: f32,
        pitch: f32,
        pan: f32,
        looping: bool,
    ) -> SoundHandle {
        self.play_with(
            sound,
            PlayOptions {
                bus,
                volume,
                pitch,
                pan,
                looping,
                ..PlayOptions::default()
            },
        )
    }

    /// Starts a sound with everything [`PlayOptions`] has: also a fade in and a place in the sound to begin at.
    pub fn play_with(&self, sound: Option<&Sound>, options: PlayOptions) -> SoundHandle {
        let Some(sound) = sound else {
            return SoundHandle::NONE;
        };
        if sound.frames() == 0 {
            return SoundHandle::NONE;
        }
        let rate = f64::from(sound.sample_rate());
        let start = f64::from(options.start_seconds) * rate;
        let start = if start > 0.0 && start < sound.frames() as f64 { start } else { 0.0 };
        let fades = takes_time(options.fade_in);
        let mut notes = self.notes();
        let slot = notes.free_slot(Some(sound));
        let id = notes.next_id();
        notes.begin(slot, Slot {
            id,
            sound: Some(sound.clone()),
            is: Settings {
                volume: sanitize_volume(options.volume),
                pitch: sanitize_pitch(options.pitch),
                pan: sanitize_pan(options.pan),
                bus: options.bus,
                looping: options.looping,
                ..Settings::default()
            },
            position: start / rate,
            wants: Wants {
                start: Some(Voice::of_sound(id, sound.clone(), start, if fades { 0.0 } else { 1.0 })),
                fade: fades.then_some(Fade { target: 1.0, seconds: options.fade_in, whole: true, ends: false }),
                ..Wants::default()
            },
            ..Slot::default()
        })
    }

    pub fn play_music(
        &self,
        stream: Box<dyn AudioStream + Send>,
        fade_seconds: f32,
        volume: f32,
        looping: bool,
    ) -> SoundHandle {
        let fades = takes_time(fade_seconds);
        let can_seek = stream.can_seek();
        // Its buffers are made before the notes are taken.
        let rate = stream.sample_rate();
        let ahead = Arc::new(Ahead::new(stream));
        ahead.set_looping(looping);
        self.streams.lock().unwrap_or_else(|e| e.into_inner()).push(Arc::downgrade(&ahead));
        if let Some(thread) = self.ahead.get() {
            thread.unpark();
        }
        let mut voice = Voice::of_stream(rate, ahead, if fades { 0.0 } else { 1.0 });
        let mut notes = self.notes();
        let old_music = notes.music;
        notes.stop(&self.switches, old_music, fade_seconds);

        let slot = notes.free_slot(None);
        voice.id = notes.next_id();
        let music = notes.begin(slot, Slot {
            id: voice.id,
            can_seek,
            is: Settings {
                volume: sanitize_volume(volume),
                pitch: 1.0,
                bus: AudioBus::Music,
                looping,
                ..Settings::default()
            },
            wants: Wants {
                start: Some(voice),
                fade: fades.then_some(Fade { target: 1.0, seconds: fade_seconds, whole: true, ends: false }),
                ..Wants::default()
            },
            ..Slot::default()
        });
        notes.music = music;
        music
    }

    pub fn stop_music(&self, fade_seconds: f32) {
        let mut notes = self.notes();
        let music = notes.music;
        notes.stop(&self.switches, music, fade_seconds);
    }

    pub fn stop(&self, handle: SoundHandle, fade_seconds: f32) {
        self.notes().stop(&self.switches, handle, fade_seconds);
    }

    pub fn set_volume(&self, handle: SoundHandle, volume: f32) {
        self.change(handle, |voice| voice.volume = sanitize_volume(volume));
    }

    pub fn set_pan(&self, handle: SoundHandle, pan: f32) {
        self.change(handle, |voice| voice.pan = sanitize_pan(pan));
    }

    /// What walls and the room do to a voice that was started with a [`Sound`]. It goes there over a moment, and a voice of
    /// which nothing has been heard yet begins there.
    pub fn set_space(&self, handle: SoundHandle, space: VoiceSpace) {
        let mut notes = self.notes();
        let rate = self.sample_rate();
        if let Some(slot) = notes.slot(handle) {
            slot.is.space = space;
            slot.wants.settings = true;
            if space.echo > 0.0 && notes.reverb_rate != rate {
                notes.reverb = Some(Room::reverb_for(rate));
                notes.reverb_rate = rate;
            }
        }
    }

    /// How far the walls around the listener are away on average, in metres. Voices with an echo ring longer in a larger room.
    pub fn set_room(&self, metres: f32) {
        self.notes().metres = Some(metres);
    }

    /// Blends the automatic room size with a decay specified in seconds.
    pub fn blend_room_decay(&self, metres: f32, seconds: f32, weight: f32) {
        self.set_room(metres + (Room::metres_for_seconds(seconds) - metres) * weight.clamp(0.0, 1.0));
    }

    /// How far the head of whoever listens is under water, from 0 to 1. Everything but the interface is dull then, on top of what
    /// [`set_bus_filter`](Self::set_bus_filter) does.
    pub fn set_under_water(&self, share: f32) {
        self.notes().under_water = Some(share);
    }

    pub fn set_pitch(&self, handle: SoundHandle, pitch: f32) {
        if pitch.is_finite() {
            self.change(handle, |voice| voice.pitch = sanitize_pitch(pitch));
        }
    }

    pub fn is_playing(&self, handle: SoundHandle) -> bool {
        self.notes().slot(handle).is_some()
    }

    pub fn stop_all(&self) {
        let mut notes = self.notes();
        notes.slots.iter_mut().filter(|slot| slot.id != 0).for_each(Slot::end);
        notes.music = SoundHandle::NONE;
    }

    // ----- Playback controls -----------------------------------------------------------------------------------------

    /// Holds a sound where it is, its place, its fade and a stream's decoding kept, until [`resume`](Self::resume).
    /// Says whether there was a sound to hold.
    pub fn pause(&self, handle: SoundHandle) -> bool {
        self.change(handle, |voice| voice.paused = true)
    }

    /// Carries a paused sound on from where it was held.
    pub fn resume(&self, handle: SoundHandle) -> bool {
        self.change(handle, |voice| voice.paused = false)
    }

    /// Whether a sound is held by [`pause`](Self::pause) (not whether its bus is, see
    /// [`is_bus_paused`](Self::is_bus_paused)).
    pub fn is_paused(&self, handle: SoundHandle) -> bool {
        self.notes().slot(handle).is_some_and(|slot| slot.is.paused)
    }

    /// With `true` every sound and stream that starts from now on waits at its beginning, and whatever plays already goes on. With
    /// `false` those that waited are heard. For a game that begins behind a loading screen, see
    /// [`is_paused`](Self::is_paused) for a sound that somebody holds.
    pub fn hold_new(&self, on: bool) {
        let mut notes = self.notes();
        notes.holds_new = on;
        for slot in notes.slots.iter_mut().filter(|slot| !on && slot.id != 0 && slot.is.waits) {
            slot.is.waits = false;
            slot.wants.settings = true;
        }
    }

    /// Makes a sound play on (or stop) looping. A stream that has already read to its end does not start again.
    pub fn set_loop(&self, handle: SoundHandle, looping: bool) -> bool {
        self.change(handle, |voice| voice.looping = looping)
    }

    /// Moves a sound to `seconds` into itself. A sound that is not looped refuses a place past its end. A stream has
    /// to be able to place itself (Vorbis can, see [`AudioStream::can_seek`]) and does it when it is next read from,
    /// so what was decoded ahead is dropped and the music picks up from there a moment later.
    pub fn seek(&self, handle: SoundHandle, seconds: f32) -> bool {
        if !seconds.is_finite() || seconds < 0.0 {
            return false;
        }
        let mut notes = self.notes();
        let Some(slot) = notes.slot(handle) else {
            return false;
        };
        let mut place = f64::from(seconds);
        if let Some(sound) = &slot.sound {
            let length = sound.frames() as f64 / f64::from(sound.sample_rate());
            if place >= length {
                if !slot.is.looping {
                    return false;
                }
                place %= length;
            }
        } else if !slot.can_seek {
            return false;
        }
        slot.position = place;
        slot.wants.seek = Some(f64::from(seconds));
        true
    }

    /// Where a sound is, in seconds of itself. A looping stream starts over at 0 with each go round, as the sound of
    /// a loop does, and a stream that was moved counts from where it was moved to.
    pub fn position(&self, handle: SoundHandle) -> Option<f64> {
        self.notes().slot(handle).map(|slot| slot.position)
    }

    /// Takes a sound's fade (its own level, 0 to 1, on top of its volume) to `target` over `seconds`, at once for none.
    /// It is how a sound is brought in or ducked under something. A sound that is being stopped keeps on going out.
    pub fn fade_to(&self, handle: SoundHandle, target: f32, seconds: f32) -> bool {
        if !target.is_finite() {
            return false;
        }
        let target = target.clamp(0.0, 1.0);
        let mut notes = self.notes();
        let Some(slot) = notes.slot(handle).filter(|slot| !slot.stopping) else {
            return false;
        };
        if takes_time(seconds) {
            slot.wants.fade = Some(Fade { target, seconds, whole: false, ends: false });
        } else {
            (slot.wants.level, slot.wants.fade) = (Some(target), None);
        }
        true
    }

    /// Takes the bus a sound is on to another (the way a sound the player turns on moves to the interface).
    pub fn set_bus(&self, handle: SoundHandle, bus: AudioBus) -> bool {
        self.change(handle, |voice| voice.bus = bus)
    }

    /// The bus a sound is on.
    pub fn bus_of(&self, handle: SoundHandle) -> Option<AudioBus> {
        self.notes().slot(handle).map(|slot| slot.is.bus)
    }

    // ----- Music -----------------------------------------------------------------------------------------------------

    /// The music that is playing, none when there is not any.
    pub fn music(&self) -> SoundHandle {
        let mut notes = self.notes();
        let music = notes.music;
        if notes.slot(music).is_some() { music } else { SoundHandle::NONE }
    }

    pub fn is_music_playing(&self) -> bool {
        !self.music().is_none()
    }

    pub fn is_music_paused(&self) -> bool {
        self.is_paused(self.music())
    }

    pub fn pause_music(&self) -> bool {
        self.pause(self.music())
    }

    pub fn resume_music(&self) -> bool {
        self.resume(self.music())
    }

    pub fn set_music_volume(&self, volume: f32) -> bool {
        let music = self.music();
        !music.is_none() && {
            self.set_volume(music, volume);
            true
        }
    }

    pub fn set_music_pitch(&self, pitch: f32) -> bool {
        let music = self.music();
        pitch.is_finite() && !music.is_none() && {
            self.set_pitch(music, pitch);
            true
        }
    }

    pub fn set_music_loop(&self, looping: bool) -> bool {
        self.set_loop(self.music(), looping)
    }

    // ----- Buses and the master --------------------------------------------------------------------------------------

    /// Silences a bus while its sounds go on playing underneath (they keep their places and run out).
    pub fn set_bus_muted(&self, bus: AudioBus, muted: bool) {
        self.switches.bus_muted[bus.index()].store(muted, Ordering::Relaxed);
    }

    pub fn is_bus_muted(&self, bus: AudioBus) -> bool {
        self.switches.bus_muted[bus.index()].load(Ordering::Relaxed)
    }

    /// With any bus solo only the solo ones are heard.
    pub fn set_bus_solo(&self, bus: AudioBus, solo: bool) {
        self.switches.bus_solo[bus.index()].store(solo, Ordering::Relaxed);
    }

    pub fn is_bus_solo(&self, bus: AudioBus) -> bool {
        self.switches.bus_solo[bus.index()].load(Ordering::Relaxed)
    }

    /// Holds every sound of a bus where it is, as [`pause`](Self::pause) does for one, music included.
    pub fn set_bus_paused(&self, bus: AudioBus, paused: bool) {
        self.switches.bus_paused[bus.index()].store(paused, Ordering::Relaxed);
    }

    pub fn is_bus_paused(&self, bus: AudioBus) -> bool {
        self.switches.bus_paused[bus.index()].load(Ordering::Relaxed)
    }

    pub fn set_master_muted(&self, muted: bool) {
        self.switches.master_muted.store(muted, Ordering::Relaxed);
    }

    pub fn is_master_muted(&self) -> bool {
        self.switches.master_muted.load(Ordering::Relaxed)
    }

    /// Stops every sound of a bus, fading them out over `fade_seconds`. Says how many it was.
    pub fn stop_bus(&self, bus: AudioBus, fade_seconds: f32) -> usize {
        let mut notes = self.notes();
        let on_bus: Vec<_> = notes.handles().filter(|(_, slot)| slot.is.bus == bus).map(|(handle, _)| handle).collect();
        on_bus.iter().for_each(|handle| notes.stop(&self.switches, *handle, fade_seconds));
        on_bus.len()
    }

    /// Takes the volume of a bus to `target` (0 to 1) over `seconds`, in steps of a block of output, a duck or a
    /// swell under everything on it. A later [`set_bus_volume`](Self::set_bus_volume) ends it where it is.
    pub fn fade_bus_volume(&self, bus: AudioBus, target: f32, seconds: f32) {
        self.notes().volumes[bus.index()].fade(target, seconds);
    }

    pub fn fade_master_volume(&self, target: f32, seconds: f32) {
        self.notes().volumes[MASTER].fade(target, seconds);
    }

    // ----- Filters, echo, the limiter and the meters ----------------------------------------------------------------

    pub fn bus_filter(&self, bus: AudioBus) -> BiquadFilter {
        self.notes().effects.buses[bus.index()].filter()
    }

    /// Filters everything of a bus. A mode of none takes the filter off.
    pub fn set_bus_filter(&self, bus: AudioBus, filter: BiquadFilter) -> Result<(), AudioError> {
        self.notes().effects.buses[bus.index()].set_filter(filter)
    }

    pub fn master_filter(&self) -> BiquadFilter {
        self.notes().effects.master.filter()
    }

    /// Filters the whole output, after the buses are put together.
    pub fn set_master_filter(&self, filter: BiquadFilter) -> Result<(), AudioError> {
        self.notes().effects.master.set_filter(filter)
    }

    pub fn bus_echo(&self, bus: AudioBus) -> EchoEffect {
        self.notes().effects.buses[bus.index()].echo()
    }

    /// Puts an echo on a bus (a cave for the effects, a hall for the music). Its tail goes on after the sounds stop.
    pub fn set_bus_echo(&self, bus: AudioBus, echo: EchoEffect) -> Result<(), AudioError> {
        self.notes().effects.buses[bus.index()].set_echo(echo, self.sample_rate())
    }

    pub fn master_echo(&self) -> EchoEffect {
        self.notes().effects.master.echo()
    }

    pub fn set_master_echo(&self, echo: EchoEffect) -> Result<(), AudioError> {
        self.notes().effects.master.set_echo(echo, self.sample_rate())
    }

    pub fn master_limiter(&self) -> LimiterEffect {
        self.notes().effects.limiter()
    }

    /// Holds the master to the limiter's threshold with a smooth release, in front of the final clipping.
    pub fn set_master_limiter(&self, limiter: LimiterEffect) -> Result<(), AudioError> {
        self.notes().effects.set_limiter(limiter)
    }

    /// The loudest level of the last block that was mixed, of each bus and of the whole. The meters are switched on
    /// by the first ask (that one reads nothing yet) and cost a little more mixing from then on, see
    /// [`set_metering`](Self::set_metering).
    pub fn peaks(&self) -> AudioPeaks {
        self.switches.metering.store(true, Ordering::Relaxed);
        let read = |i: usize| f32::from_bits(self.switches.peaks[i].load(Ordering::Relaxed));
        AudioPeaks {
            music: read(0),
            effects: read(1),
            interface: read(2),
            master: read(3),
        }
    }

    /// Switches the peak meters on or off. Off, they read 0 and the mixing goes straight to the output.
    pub fn set_metering(&self, on: bool) {
        self.switches.metering.store(on, Ordering::Relaxed);
        if !on {
            self.switches.store_peaks([0.0; 4]);
        }
    }

    // ----- Mixing ----------------------------------------------------------------------------------------------------

    /// Renders `frames` interleaved stereo frames into a newly allocated buffer (useful for
    /// deterministic offline mixing in tests or headless runs).
    pub fn render_frames(&self, frames: usize) -> Vec<f32> {
        let mut output = vec![0.0f32; frames.saturating_mul(2)];
        self.mix(&mut output);
        output
    }

    /// Mixes interleaved stereo frames into `output` (clearing it first).
    /// Returns `true` if any voice was active.
    pub fn mix(&self, output: &mut [f32]) -> bool {
        output.fill(0.0);
        let mut voices = self.voices.lock().unwrap_or_else(|e| e.into_inner());
        voices.set_rate(self.sample_rate());
        if !self.pass_notes(&mut voices) {
            self.switches.without_notes.fetch_add(1, Ordering::Relaxed);
        }
        let heard = voices.mix(&self.switches, output);
        self.pass_notes(&mut voices);
        heard
    }

    /// Does what the game has noted down, and notes for it where everything is. Without waiting: while the game is writing,
    /// and it may be put aside in the middle of that when the computer is busy, all goes on as it was until the next block.
    /// Whether it could look at the notes.
    fn pass_notes(&self, voices: &mut Voices) -> bool {
        let look = || match self.notes.try_lock() {
            Ok(notes) => Some(notes),
            Err(TryLockError::Poisoned(notes)) => Some(notes.into_inner()),
            Err(TryLockError::WouldBlock) => {
                std::hint::spin_loop();
                None
            }
        };
        let Some(mut notes) = (0..LOOKS).find_map(|_| look()) else { return false };
        let Notes { slots, volumes, effects, metres, under_water, reverb, spent, .. } = &mut *notes;
        let rate = voices.rate();

        for (at, slot) in slots.iter_mut().enumerate() {
            let voice = &mut voices.voices[at];
            if voice.over && voice.id == slot.id {
                *slot = Slot::default();
            }
            let wants = &mut slot.wants;
            let start = wants.start.take();
            if voice.over || std::mem::take(&mut wants.end) || start.is_some() {
                let old = std::mem::replace(voice, start.unwrap_or_default());
                if old.id != 0 {
                    spent.push(Spent::Voice(old));
                }
            }
            if voice.id == 0 || voice.id != slot.id {
                continue;
            }
            if std::mem::take(&mut wants.settings) {
                voices.set_voice(at, slot.is);
            }
            let voice = &mut voices.voices[at];
            if let Some(seconds) = wants.seek.take() {
                voice.seek(seconds);
            }
            if let Some(level) = wants.level.take() {
                voice.set_level(level);
            }
            if let Some(fade) = wants.fade.take() {
                voice.fade(fade, rate);
            }
            slot.position = voice.seconds();
        }

        for (at, volume) in volumes.iter_mut().enumerate() {
            if std::mem::take(&mut volume.set) {
                voices.set_level(at, volume.now);
            }
            if let Some((target, seconds)) = volume.fade.take() {
                voices.fade_level(at, target, seconds);
            }
            volume.now = voices.level(at);
        }
        voices.effects.take(effects, |ring| spent.push(Spent::Ring(ring)));
        if let Some(metres) = metres.take() {
            voices.room.set_metres(metres);
        }
        if let Some(share) = under_water.take() {
            voices.set_under_water(share);
        }
        if let Some(old) = reverb.take().and_then(|made| voices.room.take_reverb(made)) {
            spent.push(Spent::Reverb(old));
        }
        true
    }

    /// Has the next block of every stream ready. Whether there is any.
    #[cfg(any(test, all(feature = "device", not(target_arch = "wasm32"))))]
    pub(crate) fn read_ahead(&self) -> bool {
        let streams: Vec<_> = {
            let mut streams = self.streams.lock().unwrap_or_else(|e| e.into_inner());
            streams.retain(|stream| stream.strong_count() > 0);
            streams.iter().filter_map(Weak::upgrade).collect()
        };
        streams.iter().for_each(|stream| stream.read());
        !streams.is_empty()
    }

    /// Reads the streams ahead on a thread of its own from now on, as long as there is this mixer.
    #[cfg(all(feature = "device", not(target_arch = "wasm32")))]
    pub(crate) fn begin_reading_ahead(self: &Arc<Self>) {
        use std::time::Duration;

        // A block lasts about 170 ms, and the next one is read as soon as it begins.
        const PACE: Duration = Duration::from_millis(40);
        const IDLE: Duration = Duration::from_secs(1);
        self.ahead.get_or_init(|| {
            let mixer = Arc::downgrade(self);
            let reads = move || {
                crate::priority::early();
                while let Some(reads) = mixer.upgrade().map(|mixer| mixer.read_ahead()) {
                    std::thread::park_timeout(if reads { PACE } else { IDLE });
                }
            };
            // Without it, each block is read when it is needed.
            let begun = std::thread::Builder::new().name("music".into()).spawn(reads);
            begun.map_or_else(|_| std::thread::current(), |handle| handle.thread().clone())
        });
    }

    /// How many blocks went without the newest notes, and how many without music that was just being read.
    #[cfg(all(feature = "device", windows))]
    pub(crate) fn left_out(&self) -> (u64, u64) {
        (self.switches.without_notes.load(Ordering::Relaxed), self.switches.without_music.load(Ordering::Relaxed))
    }

    /// The notes, for the game.
    fn notes(&self) -> MutexGuard<'_, Notes> {
        let lock = || self.notes.lock().unwrap_or_else(|e| e.into_inner());
        let mut notes = lock();
        if notes.spent.is_empty() {
            return notes;
        }
        let spent = std::mem::replace(&mut notes.spent, Vec::with_capacity(SPENT));
        drop(notes);
        for spent in spent {
            match spent {
                Spent::Voice(voice) => drop(voice),
                Spent::Ring(ring) => drop(ring),
                Spent::Reverb(reverb) => drop(reverb),
            }
        }
        lock()
    }

    /// Changes what a voice is set to. Whether it is there.
    fn change(&self, handle: SoundHandle, how: impl FnOnce(&mut Settings)) -> bool {
        self.notes().slot(handle).is_some_and(|slot| {
            how(&mut slot.is);
            slot.wants.settings = true;
            true
        })
    }
}

/// The place of the master behind the buses.
const MASTER: usize = 3;

impl Volume {
    fn set(&mut self, volume: f32) {
        (self.now, self.set, self.fade) = (sanitize_volume(volume).min(1.0), true, None);
    }

    fn fade(&mut self, target: f32, seconds: f32) {
        if !target.is_finite() {
            return;
        }
        if takes_time(seconds) {
            self.fade = Some((target.clamp(0.0, 1.0), seconds));
        } else {
            self.set(target);
        }
    }
}

impl Slot {
    fn end(&mut self) {
        *self = Self { wants: Wants { end: true, ..Wants::default() }, ..Self::default() };
    }
}

impl Notes {
    fn next_id(&mut self) -> u32 {
        let id = self.next_id;
        self.next_id = id.checked_add(1).unwrap_or(1);
        id
    }

    /// The voice of a handle, unless it has ended.
    fn slot(&mut self, handle: SoundHandle) -> Option<&mut Slot> {
        self.slots.get_mut(handle.slot as usize).filter(|slot| !handle.is_none() && slot.id == handle.id)
    }

    fn handles(&self) -> impl Iterator<Item = (SoundHandle, &Slot)> {
        let playing = self.slots.iter().enumerate().filter(|(_, slot)| slot.id != 0);
        playing.map(|(at, slot)| (SoundHandle { slot: at as u32, id: slot.id }, slot))
    }

    fn begin(&mut self, at: usize, mut slot: Slot) -> SoundHandle {
        slot.started = self.started;
        slot.is.waits = self.holds_new;
        slot.wants.settings = true;
        self.started = self.started.wrapping_add(1);
        let handle = SoundHandle { slot: at as u32, id: slot.id };
        self.slots[at] = slot;
        handle
    }

    fn stop(&mut self, switches: &Switches, handle: SoundHandle, fade_seconds: f32) {
        let Some(slot) = self.slot(handle) else { return };
        // A sound that is held, on its own or on a paused bus, cannot fade out, it would hang there until it is let go.
        // Nothing of it is heard either way, so it ends at once.
        if takes_time(fade_seconds) && !switches.is_held(&slot.is) {
            slot.stopping = true;
            slot.wants.fade = Some(Fade { target: 0.0, seconds: fade_seconds, whole: true, ends: true });
        } else {
            slot.end();
        }
    }

    /// Where a new voice goes: a free place, or that of the oldest one when there is none. A sound that plays as often as it
    /// may takes the place of its own oldest.
    fn free_slot(&self, sound: Option<&Sound>) -> usize {
        let oldest = |of: &dyn Fn(&Slot) -> bool| {
            let those = self.slots.iter().enumerate().filter(|(_, slot)| slot.id != 0 && of(slot));
            those.min_by_key(|(_, slot)| slot.started).map(|(at, _)| at)
        };
        if let Some(sound) = sound {
            let same = |slot: &Slot| slot.sound.as_ref().is_some_and(|other| same_sound(other, sound));
            if self.slots.iter().filter(|slot| same(slot)).count() >= sound.max_playing().max(1) {
                return oldest(&same).unwrap_or(0);
            }
        }
        let free = self.slots.iter().position(|slot| slot.id == 0);
        // Music goes on.
        free.or_else(|| oldest(&|slot| slot.sound.is_some())).unwrap_or(0)
    }
}

/// Whether a fade over so many seconds is one, and not at once.
fn takes_time(seconds: f32) -> bool {
    seconds.is_finite() && seconds > 0.0
}

fn sanitize_pitch(pitch: f32) -> f32 {
    if pitch.is_finite() {
        pitch.max(0.01)
    } else {
        1.0
    }
}

fn sanitize_volume(volume: f32) -> f32 {
    if volume.is_finite() {
        volume.max(0.0)
    } else {
        0.0
    }
}

fn sanitize_pan(pan: f32) -> f32 {
    if pan.is_finite() {
        pan.clamp(-1.0, 1.0)
    } else {
        0.0
    }
}

fn same_sound(a: &Sound, b: &Sound) -> bool {
    a.shares_buffer(b) && a.sample_rate() == b.sample_rate()
}

pub fn clamp_output(output: &mut [f32]) {
    for sample in output.iter_mut() {
        *sample = if sample.is_nan() {
            0.0
        } else {
            sample.clamp(-1.0, 1.0)
        };
    }
}

#[cfg(test)]
mod refill_tests {
    use super::*;
    use crate::reader::STREAM_FRAMES;
    struct Pattern(usize);
    impl AudioStream for Pattern {
        fn sample_rate(&self) -> u32 {
            48000
        }
        fn read(&mut self, out: &mut [f32]) -> usize {
            for pair in out.chunks_exact_mut(2) {
                let v = (self.0 % 31) as f32 / 64.;
                pair.copy_from_slice(&[v, -v]);
                self.0 += 1;
            }
            out.len() / 2
        }
        fn rewind(&mut self) -> Result<(), crate::AudioError> {
            self.0 = 0;
            Ok(())
        }
    }
    #[test]
    fn an_output_block_can_span_multiple_refills() {
        let mixer = AudioMixer::new(48000);
        mixer.play_music(Box::new(Pattern(0)), 0., 1., false);
        let output = mixer.render_frames(STREAM_FRAMES * 3 + 17);
        for (i, pair) in output.chunks_exact(2).enumerate() {
            let v = (i % 31) as f32 / 64.;
            assert_eq!(pair, [v, -v]);
        }
    }
    #[test]
    fn resampling_interpolates_between_stream_blocks() {
        let mixer = AudioMixer::new(96000);
        mixer.play_music(Box::new(Pattern(0)), 0., 1., false);
        let output = mixer.render_frames(STREAM_FRAMES * 2 + 1);
        let want = ((STREAM_FRAMES - 1) % 31 + STREAM_FRAMES % 31) as f32 / 128.;
        assert_eq!(output[STREAM_FRAMES * 4 - 2], want);
    }
}

#[cfg(test)]
mod note_tests {
    use std::sync::mpsc::channel;
    use std::sync::{Arc, Mutex};
    use std::thread::{self, ThreadId};
    use std::time::Duration;

    use super::*;

    fn tone(level: f32, frames: usize) -> Sound {
        Sound::from_levels(&vec![level; frames * 2], 48_000, "tone").unwrap()
    }

    fn looping(mixer: &AudioMixer) -> SoundHandle {
        mixer.play_with(Some(&tone(0.5, 480)), PlayOptions { looping: true, ..PlayOptions::default() })
    }

    #[test]
    fn the_sound_goes_on_while_the_game_is_put_aside() {
        let mixer = Arc::new(AudioMixer::new(48_000));
        let voice = looping(&mixer);
        mixer.render_frames(480);
        mixer.set_volume(voice, 0.5);

        // The game's thread is put aside in the middle of a call.
        let game = mixer.notes.lock().unwrap();
        let (tell, heard) = channel();
        let other = mixer.clone();
        let output = thread::spawn(move || tell.send(other.render_frames(4_800)).unwrap());
        let block = heard.recv_timeout(Duration::from_secs(20)).expect("mixing waited for the game");
        assert!(block.iter().all(|level| (level - 0.5).abs() < 0.001), "it went on as it was");
        assert_eq!(mixer.switches.without_notes.load(Ordering::Relaxed), 1);
        drop(game);
        output.join().unwrap();

        let next = mixer.render_frames(480);
        assert!(next.iter().all(|level| (level - 0.25).abs() < 0.001), "and does what was wanted after that");
    }

    #[test]
    fn what_has_ended_is_thrown_away_by_the_game() {
        struct Short(Arc<Mutex<Option<ThreadId>>>);
        impl AudioStream for Short {
            fn sample_rate(&self) -> u32 {
                48_000
            }
            fn read(&mut self, _: &mut [f32]) -> usize {
                0
            }
            fn rewind(&mut self) -> Result<(), AudioError> {
                Ok(())
            }
        }
        impl Drop for Short {
            fn drop(&mut self) {
                *self.0.lock().unwrap() = Some(thread::current().id());
            }
        }
        let thrown = Arc::new(Mutex::new(None));
        let mixer = Arc::new(AudioMixer::new(48_000));
        mixer.play_music(Box::new(Short(thrown.clone())), 0.0, 1.0, false);
        let other = mixer.clone();
        thread::spawn(move || drop(other.render_frames(480))).join().unwrap();
        assert_eq!(*thrown.lock().unwrap(), None);
        assert_eq!(mixer.playing(), 0);
        assert_eq!(*thrown.lock().unwrap(), Some(thread::current().id()));
    }

    #[test]
    fn what_is_wanted_between_two_blocks_is_done_in_order() {
        let mixer = AudioMixer::new(48_000);
        let steps: Vec<f32> = (0..960).map(|at| (at / 2) as f32 / 1000.0).collect();
        let steps = Sound::from_levels(&steps, 48_000, "steps").unwrap();
        let voice = mixer.play(Some(&steps), AudioBus::Effects, 1.0, 1.0, 0.0, false);
        assert!(mixer.seek(voice, 0.005));
        assert_eq!(mixer.position(voice), Some(f64::from(0.005f32)));
        assert!(mixer.fade_to(voice, 0.5, 0.0));
        mixer.set_volume(voice, 0.5);
        let block = mixer.render_frames(2);
        assert!((block[0] - 0.06).abs() < 0.001, "{} is a quarter of the 240th frame", block[0]);

        // A voice that is stopped before anything of it was heard never plays, and leaves its place to the next.
        let never = looping(&mixer);
        mixer.stop_all();
        assert!(!mixer.is_playing(voice) && !mixer.is_playing(never));
        let next = mixer.play(Some(&tone(0.25, 480)), AudioBus::Effects, 1.0, 1.0, 0.0, false);
        assert!(mixer.render_frames(480).iter().all(|level| (level - 0.25).abs() < 0.001));
        assert!(!mixer.is_playing(next), "it has come to its end");
        assert!(mixer.render_frames(480).iter().all(|level| *level == 0.0));
    }

    #[test]
    fn new_sounds_wait_at_their_beginning_until_they_are_let_go() {
        let mixer = AudioMixer::new(48_000);
        let hum = looping(&mixer);
        mixer.hold_new(true);
        let new = mixer.play(Some(&tone(0.25, 4_800)), AudioBus::Effects, 1.0, 1.0, 0.0, false);
        let held = mixer.play(Some(&tone(0.125, 4_800)), AudioBus::Effects, 1.0, 1.0, 0.0, false);
        mixer.pause(held);
        // Much longer than they last. What plays already goes on.
        assert!(mixer.render_frames(48_000).iter().all(|level| (level - 0.5).abs() < 0.001));
        assert!(mixer.position(new) == Some(0.0) && !mixer.is_paused(new));
        mixer.hold_new(false);
        assert!(mixer.render_frames(480).iter().all(|level| (level - 0.75).abs() < 0.001));
        // Who was paused as well stays so.
        assert!(mixer.is_paused(held) && mixer.position(held) == Some(0.0));
        mixer.stop(hum, 0.0);
        mixer.render_frames(4_800);
        assert!(!mixer.is_playing(new) && mixer.is_playing(held));
    }

    #[test]
    fn wishes_that_nobody_hears_dont_pile_up() {
        let mixer = AudioMixer::new(48_000);
        for _ in 0..1_000 {
            let voice = looping(&mixer);
            mixer.set_volume(voice, 0.5);
            mixer.stop(voice, 0.0);
        }
        let last = looping(&mixer);
        assert_eq!(mixer.playing(), 1);
        assert!(mixer.render_frames(480).iter().all(|level| (level - 0.5).abs() < 0.001));
        mixer.fade_bus_volume(AudioBus::Effects, 0.0, 0.005);
        mixer.render_frames(480);
        assert_eq!(mixer.volume_of(AudioBus::Effects), 0.0);
        assert!(mixer.is_playing(last));
    }
}
