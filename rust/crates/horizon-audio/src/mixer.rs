use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Mutex, MutexGuard};

use crate::effects::{Effects, peak_of};
use crate::room::{Room, Space, VoiceSpace};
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
    fn index(self) -> usize {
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

/// A volume on its way to somewhere, a bus's or the master's.
#[derive(Debug, Clone, Copy)]
struct Ramp {
    target: f32,
    per_second: f32,
}

pub const MAX_VOICES: usize = 48;
const STREAM_FRAMES: usize = 8192;

#[derive(Default)]
struct Voice {
    sound: Option<Sound>,
    stream: Option<Box<dyn AudioStream + Send>>,
    stream_sample_rate: u32,
    stream_buffer: Vec<f32>, // interleaved stereo
    buffered_frames: usize,
    stream_ended: bool,
    decoding: bool,
    dispose_stream_after_decode: bool,

    position: f64, // frame position (can be fractional)
    volume: f32,
    pitch: f32,
    pan: f32,
    bus: AudioBus,
    looping: bool,
    id: u32,
    started: u64,

    space: Space,

    fade: f32,
    fade_target: f32,
    fade_step: f32, // per frame
    stop_when_silent: bool,

    /// Held where it is: nothing is mixed and the position, the fade and a stream's decoding stay as they were.
    paused: bool,
    stream_can_seek: bool,
    /// How many frames of the stream (at its own rate) come before the first frame in `stream_buffer`.
    stream_origin: f64,
    /// Where a stream is to move to (seconds), done by whoever reads it next.
    pending_seek: Option<f64>,
    /// Where (in the stream's frames, like `stream_origin`) the current pass through the stream began, and where
    /// the looped passes after it begin, for telling where in the stream a looping track is.
    pass_start: f64,
    wraps: Vec<f64>,
}

impl Voice {
    fn is_active_source(&self) -> bool {
        self.sound.is_some() || self.stream.is_some() || self.decoding
    }
}

struct State {
    voices: Vec<Voice>,
    next_id: u32,
    started: u64,
    music: SoundHandle,
    sample_rate: u32,
    /// One voice alone, while its space changes it.
    alone: Vec<f32>,
}

/// Mixes playing sounds and streams into interleaved stereo `f32` output.
///
/// The mixer is safe to control from multiple threads. `mix()` renders into a caller-provided
/// buffer and is intended to be called by the audio output/device host.
pub struct AudioMixer {
    state: Mutex<State>,
    master_volume_bits: AtomicU32,
    bus_volume_bits: [AtomicU32; 3],
    active_voices: AtomicU32,
    master_muted: AtomicBool,
    bus_muted: [AtomicBool; 3],
    bus_solo: [AtomicBool; 3],
    bus_paused: [AtomicBool; 3],
    // Volumes that are fading, the three buses and then the master, stepped once a block
    ramps: Mutex<[Option<Ramp>; 4]>,
    ramping: AtomicBool,
    effects: Mutex<Effects>,
    // Whether a block has to go through the buses one by one: something is done to one, or the peaks are asked for
    effects_active: AtomicBool,
    echo_tail: AtomicBool,
    room: Mutex<Room>,
    // Whether a voice sends something to the room, or something still comes back from it
    room_rings: AtomicBool,
    metering: AtomicBool,
    peak_bits: [AtomicU32; 4],
}

impl AudioMixer {
    pub fn new(sample_rate: u32) -> Self {
        let mut voices = Vec::with_capacity(MAX_VOICES);
        for _ in 0..MAX_VOICES {
            voices.push(Voice::default());
        }
        Self {
            state: Mutex::new(State {
                voices,
                next_id: 1,
                started: 0,
                music: SoundHandle::NONE,
                sample_rate: sample_rate.max(1),
                alone: Vec::new(),
            }),
            master_volume_bits: AtomicU32::new(1.0f32.to_bits()),
            bus_volume_bits: [
                AtomicU32::new(1.0f32.to_bits()),
                AtomicU32::new(1.0f32.to_bits()),
                AtomicU32::new(1.0f32.to_bits()),
            ],
            active_voices: AtomicU32::new(0),
            master_muted: AtomicBool::new(false),
            bus_muted: Default::default(),
            bus_solo: Default::default(),
            bus_paused: Default::default(),
            ramps: Mutex::new([None; 4]),
            ramping: AtomicBool::new(false),
            effects: Mutex::new(Effects::default()),
            effects_active: AtomicBool::new(false),
            echo_tail: AtomicBool::new(false),
            room: Mutex::new(Room::default()),
            room_rings: AtomicBool::new(false),
            metering: AtomicBool::new(false),
            peak_bits: Default::default(),
        }
    }

    pub fn sample_rate(&self) -> u32 {
        self.lock().sample_rate
    }

    pub fn set_sample_rate(&self, new_sample_rate: u32) {
        let new_sample_rate = new_sample_rate.max(1);
        let mut state = self.lock();
        let old = state.sample_rate;
        if old == new_sample_rate {
            return;
        }
        state.sample_rate = new_sample_rate;
        let ratio = old as f32 / new_sample_rate as f32;
        for voice in &mut state.voices {
            if voice.is_active_source() && voice.fade_step > 0.0 {
                voice.fade_step *= ratio;
            }
        }
    }

    pub fn master_volume(&self) -> f32 {
        f32::from_bits(self.master_volume_bits.load(Ordering::Relaxed))
    }

    pub fn set_master_volume(&self, volume: f32) {
        let clamped = if volume.is_finite() {
            volume.clamp(0.0, 1.0)
        } else {
            0.0
        };
        self.master_volume_bits
            .store(clamped.to_bits(), Ordering::Relaxed);
        self.cancel_ramp(3);
    }

    pub fn volume_of(&self, bus: AudioBus) -> f32 {
        f32::from_bits(self.bus_volume_bits[bus.index()].load(Ordering::Relaxed))
    }

    pub fn set_bus_volume(&self, bus: AudioBus, volume: f32) {
        let clamped = if volume.is_finite() {
            volume.clamp(0.0, 1.0)
        } else {
            0.0
        };
        self.bus_volume_bits[bus.index()].store(clamped.to_bits(), Ordering::Relaxed);
        self.cancel_ramp(bus.index());
    }

    pub fn playing(&self) -> usize {
        let state = self.lock();
        state.voices.iter().filter(|v| v.is_active_source()).count()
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
        let mut state = self.lock();
        let slot = pick_free_slot(&mut state.voices, Some(sound));
        release_voice(&mut state.voices[slot], &self.active_voices);
        let id = alloc_id(&mut state);
        let started = state.started;
        state.started = state.started.wrapping_add(1);
        let fade_step = fade_step_for(options.fade_in, state.sample_rate);
        let start = if options.start_seconds.is_finite() && options.start_seconds > 0.0 {
            let frame = f64::from(options.start_seconds) * f64::from(sound.sample_rate());
            if frame < sound.frames() as f64 { frame } else { 0.0 }
        } else {
            0.0
        };

        state.voices[slot] = Voice {
            sound: Some(sound.clone()),
            position: start,
            volume: sanitize_volume(options.volume),
            pitch: sanitize_pitch(options.pitch),
            pan: sanitize_pan(options.pan),
            bus: options.bus,
            looping: options.looping,
            id,
            started,
            fade: if fade_step > 0.0 { 0.0 } else { 1.0 },
            fade_target: 1.0,
            fade_step,
            ..Voice::default()
        };
        self.active_voices.fetch_add(1, Ordering::Relaxed);
        SoundHandle {
            slot: slot as u32,
            id,
        }
    }

    pub fn play_music(
        &self,
        stream: Box<dyn AudioStream + Send>,
        fade_seconds: f32,
        volume: f32,
        looping: bool,
    ) -> SoundHandle {
        let stream_sample_rate = stream.sample_rate().max(1);
        let stream_can_seek = stream.can_seek();
        let mut state = self.lock();
        let old_music = state.music;
        stop_locked(self, &mut state, old_music, fade_seconds);

        let slot = pick_free_slot(&mut state.voices, None);
        release_voice(&mut state.voices[slot], &self.active_voices);
        let id = alloc_id(&mut state);
        let started = state.started;
        state.started = state.started.wrapping_add(1);
        let sample_rate = state.sample_rate;
        let has_fade = fade_seconds.is_finite() && fade_seconds > 0.0;
        let fade_step = if has_fade {
            let step = 1.0 / (fade_seconds * sample_rate as f32);
            if step.is_finite() && step > 0.0 {
                step
            } else {
                1.0
            }
        } else {
            0.0
        };

        state.voices[slot] = Voice {
            sound: None,
            stream: Some(stream),
            stream_sample_rate,
            stream_buffer: vec![0.0; STREAM_FRAMES * 2],
            buffered_frames: 0,
            stream_ended: false,
            decoding: false,
            dispose_stream_after_decode: false,
            position: 0.0,
            volume: sanitize_volume(volume),
            pitch: 1.0,
            pan: 0.0,
            bus: AudioBus::Music,
            looping,
            id,
            started,
            fade: if has_fade && fade_step < 1.0 {
                0.0
            } else {
                1.0
            },
            fade_target: 1.0,
            fade_step,
            stop_when_silent: false,
            paused: false,
            stream_can_seek,
            stream_origin: 0.0,
            pending_seek: None,
            pass_start: 0.0,
            wraps: Vec::new(),
            space: Space::default(),
        };
        self.active_voices.fetch_add(1, Ordering::Relaxed);
        let handle = SoundHandle {
            slot: slot as u32,
            id,
        };
        state.music = handle;
        handle
    }

    pub fn stop_music(&self, fade_seconds: f32) {
        let mut state = self.lock();
        let music = state.music;
        stop_locked(self, &mut state, music, fade_seconds);
    }

    pub fn stop(&self, handle: SoundHandle, fade_seconds: f32) {
        let mut state = self.lock();
        stop_locked(self, &mut state, handle, fade_seconds);
    }

    pub fn set_volume(&self, handle: SoundHandle, volume: f32) {
        let mut state = self.lock();
        if let Some(voice) = current_voice_mut(&mut state, handle) {
            voice.volume = sanitize_volume(volume);
        }
    }

    pub fn set_pan(&self, handle: SoundHandle, pan: f32) {
        let mut state = self.lock();
        if let Some(voice) = current_voice_mut(&mut state, handle) {
            voice.pan = sanitize_pan(pan);
        }
    }

    /// What walls and the room do to a voice that was started with a [`Sound`]. It goes there over a moment, and a voice of
    /// which nothing has been heard yet begins there.
    pub fn set_space(&self, handle: SoundHandle, space: VoiceSpace) {
        let mut state = self.lock();
        if let Some(voice) = current_voice_mut(&mut state, handle) {
            voice.space.set(space);
            if space.echo > 0.0 {
                self.room_rings.store(true, Ordering::Relaxed);
            }
        }
    }

    /// How far the walls around the listener are away on average, in metres. Voices with an echo ring longer in a larger room.
    pub fn set_room(&self, metres: f32) {
        self.room.lock().unwrap_or_else(|e| e.into_inner()).set_metres(metres);
    }

    pub fn set_pitch(&self, handle: SoundHandle, pitch: f32) {
        if !pitch.is_finite() {
            return;
        }
        let mut state = self.lock();
        if let Some(voice) = current_voice_mut(&mut state, handle) {
            voice.pitch = sanitize_pitch(pitch);
        }
    }

    pub fn is_playing(&self, handle: SoundHandle) -> bool {
        let state = self.lock();
        is_current(&state, handle)
    }

    pub fn stop_all(&self) {
        let mut state = self.lock();
        for i in 0..state.voices.len() {
            release_voice(&mut state.voices[i], &self.active_voices);
        }
        state.music = SoundHandle::NONE;
    }

    // ----- Playback controls -----------------------------------------------------------------------------------------

    /// Holds a sound where it is, its place, its fade and a stream's decoding kept, until [`resume`](Self::resume).
    /// Says whether there was a sound to hold.
    pub fn pause(&self, handle: SoundHandle) -> bool {
        let mut state = self.lock();
        current_voice_mut(&mut state, handle).is_some_and(|voice| {
            voice.paused = true;
            true
        })
    }

    /// Carries a paused sound on from where it was held.
    pub fn resume(&self, handle: SoundHandle) -> bool {
        let mut state = self.lock();
        current_voice_mut(&mut state, handle).is_some_and(|voice| {
            voice.paused = false;
            true
        })
    }

    /// Whether a sound is held by [`pause`](Self::pause) (not whether its bus is, see
    /// [`is_bus_paused`](Self::is_bus_paused)).
    pub fn is_paused(&self, handle: SoundHandle) -> bool {
        let state = self.lock();
        is_current(&state, handle) && state.voices[handle.slot as usize].paused
    }

    /// Makes a sound play on (or stop) looping. A stream that has already read to its end does not start again.
    pub fn set_loop(&self, handle: SoundHandle, looping: bool) -> bool {
        let mut state = self.lock();
        current_voice_mut(&mut state, handle).is_some_and(|voice| {
            voice.looping = looping;
            true
        })
    }

    /// Moves a sound to `seconds` into itself. A sound that is not looped refuses a place past its end. A stream has
    /// to be able to place itself (Vorbis can, see [`AudioStream::can_seek`]) and does it when it is next read from,
    /// so what was decoded ahead is dropped and the music picks up from there a moment later.
    pub fn seek(&self, handle: SoundHandle, seconds: f32) -> bool {
        if !seconds.is_finite() || seconds < 0.0 {
            return false;
        }
        let mut state = self.lock();
        let Some(voice) = current_voice_mut(&mut state, handle) else {
            return false;
        };
        if let Some(sound) = &voice.sound {
            let length = sound.frames() as f64;
            let mut frame = f64::from(seconds) * f64::from(sound.sample_rate());
            if frame >= length {
                if !voice.looping {
                    return false;
                }
                wrap_position(&mut frame, sound.frames());
            }
            voice.position = frame;
            return true;
        }
        if !voice.stream_can_seek {
            return false;
        }
        voice.pending_seek = Some(f64::from(seconds));
        voice.stream_origin = f64::from(seconds) * f64::from(voice.stream_sample_rate);
        voice.pass_start = 0.0;
        voice.wraps.clear();
        voice.stream_ended = false;
        if !voice.decoding {
            // Nothing is reading it now, what was decoded ahead is from before the move
            voice.buffered_frames = 0;
            voice.position = 0.0;
        }
        true
    }

    /// Where a sound is, in seconds of itself. A looping stream starts over at 0 with each go round, as the sound of
    /// a loop does, and a stream that was moved counts from where it was moved to.
    pub fn position(&self, handle: SoundHandle) -> Option<f64> {
        let mut state = self.lock();
        let voice = current_voice_mut(&mut state, handle)?;
        if let Some(sound) = &voice.sound {
            return Some(voice.position / f64::from(sound.sample_rate()));
        }
        let rate = f64::from(voice.stream_sample_rate.max(1));
        let at = voice.stream_origin + voice.position;
        // Each loop the stream has gone round since it started counts from its own start
        let passed = voice.wraps.iter().take_while(|w| **w <= at).count();
        if passed > 0 {
            voice.pass_start = voice.wraps[passed - 1];
            voice.wraps.drain(..passed);
        }
        Some((at - voice.pass_start) / rate)
    }

    /// Takes a sound's fade (its own level, 0 to 1, on top of its volume) to `target` over `seconds`, at once for none.
    /// It is how a sound is brought in or ducked under something. A sound that is being stopped keeps on going out.
    pub fn fade_to(&self, handle: SoundHandle, target: f32, seconds: f32) -> bool {
        if !target.is_finite() {
            return false;
        }
        let target = target.clamp(0.0, 1.0);
        let mut state = self.lock();
        let rate = state.sample_rate;
        let Some(voice) = current_voice_mut(&mut state, handle) else {
            return false;
        };
        if voice.stop_when_silent {
            return false;
        }
        let step = fade_step_for(seconds, rate);
        voice.fade_target = target;
        if step <= 0.0 {
            voice.fade = target;
            voice.fade_step = 0.0;
        } else {
            voice.fade_step = step * (target - voice.fade).abs().max(f32::EPSILON);
        }
        true
    }

    /// Takes the bus a sound is on to another (the way a sound the player turns on moves to the interface).
    pub fn set_bus(&self, handle: SoundHandle, bus: AudioBus) -> bool {
        let mut state = self.lock();
        current_voice_mut(&mut state, handle).is_some_and(|voice| {
            voice.bus = bus;
            true
        })
    }

    /// The bus a sound is on.
    pub fn bus_of(&self, handle: SoundHandle) -> Option<AudioBus> {
        let state = self.lock();
        is_current(&state, handle).then(|| state.voices[handle.slot as usize].bus)
    }

    // ----- Music -----------------------------------------------------------------------------------------------------

    /// The music that is playing, none when there is not any.
    pub fn music(&self) -> SoundHandle {
        let state = self.lock();
        if is_current(&state, state.music) {
            state.music
        } else {
            SoundHandle::NONE
        }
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
        self.bus_muted[bus.index()].store(muted, Ordering::Relaxed);
    }

    pub fn is_bus_muted(&self, bus: AudioBus) -> bool {
        self.bus_muted[bus.index()].load(Ordering::Relaxed)
    }

    /// With any bus solo only the solo ones are heard.
    pub fn set_bus_solo(&self, bus: AudioBus, solo: bool) {
        self.bus_solo[bus.index()].store(solo, Ordering::Relaxed);
    }

    pub fn is_bus_solo(&self, bus: AudioBus) -> bool {
        self.bus_solo[bus.index()].load(Ordering::Relaxed)
    }

    /// Holds every sound of a bus where it is, as [`pause`](Self::pause) does for one, music included.
    pub fn set_bus_paused(&self, bus: AudioBus, paused: bool) {
        self.bus_paused[bus.index()].store(paused, Ordering::Relaxed);
    }

    pub fn is_bus_paused(&self, bus: AudioBus) -> bool {
        self.bus_paused[bus.index()].load(Ordering::Relaxed)
    }

    pub fn set_master_muted(&self, muted: bool) {
        self.master_muted.store(muted, Ordering::Relaxed);
    }

    pub fn is_master_muted(&self) -> bool {
        self.master_muted.load(Ordering::Relaxed)
    }

    /// Stops every sound of a bus, fading them out over `fade_seconds`. Says how many it was.
    pub fn stop_bus(&self, bus: AudioBus, fade_seconds: f32) -> usize {
        let mut state = self.lock();
        let mut stopped = 0;
        for slot in 0..state.voices.len() {
            if !state.voices[slot].is_active_source() || state.voices[slot].bus != bus {
                continue;
            }
            let handle = SoundHandle {
                slot: slot as u32,
                id: state.voices[slot].id,
            };
            stop_locked(self, &mut state, handle, fade_seconds);
            stopped += 1;
        }
        stopped
    }

    /// Takes the volume of a bus to `target` (0 to 1) over `seconds`, in steps of a block of output, a duck or a
    /// swell under everything on it. A later [`set_bus_volume`](Self::set_bus_volume) ends it where it is.
    pub fn fade_bus_volume(&self, bus: AudioBus, target: f32, seconds: f32) {
        self.start_ramp(bus.index(), target, seconds);
    }

    pub fn fade_master_volume(&self, target: f32, seconds: f32) {
        self.start_ramp(3, target, seconds);
    }

    fn level(&self, index: usize) -> f32 {
        if index < 3 {
            f32::from_bits(self.bus_volume_bits[index].load(Ordering::Relaxed))
        } else {
            self.master_volume()
        }
    }

    fn store_level(&self, index: usize, level: f32) {
        let cell = if index < 3 {
            &self.bus_volume_bits[index]
        } else {
            &self.master_volume_bits
        };
        cell.store(level.to_bits(), Ordering::Relaxed);
    }

    fn cancel_ramp(&self, index: usize) {
        if self.ramping.load(Ordering::Relaxed) {
            self.ramps.lock().unwrap_or_else(|e| e.into_inner())[index] = None;
        }
    }

    fn start_ramp(&self, index: usize, target: f32, seconds: f32) {
        let target = if target.is_finite() {
            target.clamp(0.0, 1.0)
        } else {
            return;
        };
        if !seconds.is_finite() || seconds <= 0.0 {
            self.store_level(index, target);
            self.cancel_ramp(index);
            return;
        }
        let distance = (target - self.level(index)).abs();
        if distance == 0.0 {
            self.cancel_ramp(index);
            return;
        }
        self.ramps.lock().unwrap_or_else(|e| e.into_inner())[index] = Some(Ramp {
            target,
            per_second: distance / seconds,
        });
        self.ramping.store(true, Ordering::Relaxed);
    }

    /// Steps the volumes that are fading by the time `frames` of output take.
    fn advance_ramps(&self, frames: usize) {
        if !self.ramping.load(Ordering::Relaxed) {
            return;
        }
        let seconds = frames as f32 / self.sample_rate().max(1) as f32;
        let mut ramps = self.ramps.lock().unwrap_or_else(|e| e.into_inner());
        let mut any = false;
        for (index, slot) in ramps.iter_mut().enumerate() {
            let Some(ramp) = *slot else { continue };
            let now = self.level(index);
            let step = ramp.per_second * seconds;
            let next = if now < ramp.target {
                (now + step).min(ramp.target)
            } else {
                (now - step).max(ramp.target)
            };
            self.store_level(index, next);
            if next == ramp.target {
                *slot = None;
            } else {
                any = true;
            }
        }
        self.ramping.store(any, Ordering::Relaxed);
    }

    /// Whether anything of this bus is heard: not muted, and soloed if any is.
    fn is_audible(&self, bus: AudioBus) -> bool {
        let index = bus.index();
        if self.master_muted.load(Ordering::Relaxed) || self.bus_muted[index].load(Ordering::Relaxed)
        {
            return false;
        }
        !self.bus_solo.iter().any(|s| s.load(Ordering::Relaxed))
            || self.bus_solo[index].load(Ordering::Relaxed)
    }

    fn is_held(&self, voice: &Voice) -> bool {
        voice.paused || self.bus_paused[voice.bus.index()].load(Ordering::Relaxed)
    }

    // ----- Filters, echo, the limiter and the meters ----------------------------------------------------------------

    pub fn bus_filter(&self, bus: AudioBus) -> BiquadFilter {
        self.fx().buses[bus.index()].filter()
    }

    /// Filters everything of a bus. A mode of none takes the filter off.
    pub fn set_bus_filter(&self, bus: AudioBus, filter: BiquadFilter) -> Result<(), AudioError> {
        let mut fx = self.fx();
        fx.buses[bus.index()].set_filter(filter)?;
        self.refresh_effects(&fx);
        Ok(())
    }

    pub fn master_filter(&self) -> BiquadFilter {
        self.fx().master.filter()
    }

    /// Filters the whole output, after the buses are put together.
    pub fn set_master_filter(&self, filter: BiquadFilter) -> Result<(), AudioError> {
        let mut fx = self.fx();
        fx.master.set_filter(filter)?;
        self.refresh_effects(&fx);
        Ok(())
    }

    pub fn bus_echo(&self, bus: AudioBus) -> EchoEffect {
        self.fx().buses[bus.index()].echo()
    }

    /// Puts an echo on a bus (a cave for the effects, a hall for the music). Its tail goes on after the sounds stop.
    pub fn set_bus_echo(&self, bus: AudioBus, echo: EchoEffect) -> Result<(), AudioError> {
        let mut fx = self.fx();
        fx.buses[bus.index()].set_echo(echo)?;
        self.refresh_effects(&fx);
        Ok(())
    }

    pub fn master_echo(&self) -> EchoEffect {
        self.fx().master.echo()
    }

    pub fn set_master_echo(&self, echo: EchoEffect) -> Result<(), AudioError> {
        let mut fx = self.fx();
        fx.master.set_echo(echo)?;
        self.refresh_effects(&fx);
        Ok(())
    }

    pub fn master_limiter(&self) -> LimiterEffect {
        self.fx().limiter()
    }

    /// Holds the master to the limiter's threshold with a smooth release, in front of the final clipping.
    pub fn set_master_limiter(&self, limiter: LimiterEffect) -> Result<(), AudioError> {
        let mut fx = self.fx();
        fx.set_limiter(limiter)?;
        self.refresh_effects(&fx);
        Ok(())
    }

    /// The loudest level of the last block that was mixed, of each bus and of the whole. The meters are switched on
    /// by the first ask (that one reads nothing yet) and cost a little more mixing from then on, see
    /// [`set_metering`](Self::set_metering).
    pub fn peaks(&self) -> AudioPeaks {
        if !self.metering.load(Ordering::Relaxed) {
            self.set_metering(true);
        }
        let read = |i: usize| f32::from_bits(self.peak_bits[i].load(Ordering::Relaxed));
        AudioPeaks {
            music: read(0),
            effects: read(1),
            interface: read(2),
            master: read(3),
        }
    }

    /// Switches the peak meters on or off. Off, they read 0 and the mixing goes straight to the output.
    pub fn set_metering(&self, on: bool) {
        self.metering.store(on, Ordering::Relaxed);
        if !on {
            self.store_peaks([0.0; 4]);
        }
        let fx = self.fx();
        self.refresh_effects(&fx);
    }

    fn fx(&self) -> MutexGuard<'_, Effects> {
        self.effects.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn refresh_effects(&self, fx: &Effects) {
        self.effects_active.store(
            fx.any_active() || self.metering.load(Ordering::Relaxed),
            Ordering::Relaxed,
        );
        self.echo_tail.store(fx.any_echo(), Ordering::Relaxed);
    }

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
        let frames = output.len() / 2;
        self.advance_ramps(frames);
        let voices_playing = self.active_voices.load(Ordering::Relaxed) != 0;
        let effects_on = self.effects_active.load(Ordering::Relaxed);
        // An echo goes on ringing after the last sound has gone
        let in_room = self.room_rings.load(Ordering::Relaxed);
        let ringing = in_room || (effects_on && self.echo_tail.load(Ordering::Relaxed));
        if !voices_playing && !ringing {
            if self.metering.load(Ordering::Relaxed) {
                self.store_peaks([0.0; 4]);
            }
            return false;
        }

        let mut scratch = if effects_on {
            self.effects
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .take_scratch(output.len())
        } else {
            Vec::new()
        };
        let mut send = if in_room {
            let mut send = std::mem::take(&mut self.room.lock().unwrap_or_else(|e| e.into_inner()).send);
            send.clear();
            send.resize(output.len(), 0.0);
            send
        } else {
            Vec::new()
        };
        let active_any = voices_playing && self.mix_voices(output, &mut scratch, &mut send, effects_on, frames);
        if in_room {
            let rate = self.sample_rate();
            // What comes back is an effect as well, whatever bus it came from.
            let target = if effects_on { &mut scratch[AudioBus::Effects.index()][..] } else { &mut *output };
            let mut room = self.room.lock().unwrap_or_else(|e| e.into_inner());
            let more = room.ring(&send, target, rate);
            room.send = send;
            // A voice that is quiet for a while still has its echo to come.
            if !more && !self.lock().voices.iter().any(|voice| voice.is_active_source() && !voice.space.is_plain()) {
                self.room_rings.store(false, Ordering::Relaxed);
            }
        }

        let mut bus_peaks = [0.0f32; 4];
        if effects_on {
            let rate = self.sample_rate();
            let metering = self.metering.load(Ordering::Relaxed);
            let mut fx = self.effects.lock().unwrap_or_else(|e| e.into_inner());
            for (bus, block) in scratch.iter_mut().enumerate() {
                fx.buses[bus].process(block, rate);
                if metering {
                    bus_peaks[bus] = peak_of(block);
                }
                for (out, add) in output.iter_mut().zip(block.iter()) {
                    *out += *add;
                }
            }
            fx.master.process(output, rate);
            fx.limit(output, rate);
            fx.scratch = scratch;
        }

        if !active_any && !ringing {
            return false;
        }
        // Too many loud things at once is clipped rather than wrapped round into a crack
        clamp_output(output);
        if self.metering.load(Ordering::Relaxed) {
            bus_peaks[3] = peak_of(output);
            self.store_peaks(bus_peaks);
        }
        true
    }

    /// Mixes every voice that is playing into `output`, or into the buffer of its bus when `effects_on`. Says
    /// whether there was any.
    fn mix_voices(
        &self,
        output: &mut [f32],
        scratch: &mut [Vec<f32>],
        send: &mut [f32],
        effects_on: bool,
        frames: usize,
    ) -> bool {
        let mut active_any = false;
        let mut offset = 0;
        let mut i = 0usize;
        while i < MAX_VOICES {
            let mut state = self.lock();
            if i >= state.voices.len() {
                break;
            }
            if !state.voices[i].is_active_source() {
                i += 1;
                continue;
            }
            active_any = true;

            if self.is_held(&state.voices[i]) {
                i += 1;
                continue;
            }

            // Into the sound's own bus when the buses are worked on one by one, else straight into the output
            let bus_index = state.voices[i].bus.index();
            let target: &mut [f32] = if effects_on {
                &mut scratch[bus_index]
            } else {
                &mut *output
            };

            if state.voices[i].sound.is_some() {
                let rate = state.sample_rate;
                let keep = if state.voices[i].space.is_plain() {
                    mix_sound_voice(self, rate, &mut state.voices[i], target, frames)
                } else {
                    let mut alone = std::mem::take(&mut state.alone);
                    alone.clear();
                    alone.resize(frames * 2, 0.0);
                    let keep = mix_sound_voice(self, rate, &mut state.voices[i], &mut alone, frames);
                    state.voices[i].space.go(&mut alone, send, rate);
                    target.iter_mut().zip(&alone).for_each(|(into, add)| *into += *add);
                    state.alone = alone;
                    keep
                };
                if !keep {
                    release_voice(&mut state.voices[i], &self.active_voices);
                }
                i += 1;
                continue;
            }

            let action = mix_stream_voice_locked(
                self,
                &mut state,
                i,
                &mut target[offset * 2..],
                frames - offset,
            );
            let base = offset;
            offset = 0;
            match action {
                StreamAction::Done | StreamAction::Released => {
                    i += 1;
                }
                StreamAction::NeedsRefill {
                    slot,
                    id,
                    mut stream,
                    looping,
                    mut local_buf,
                    start_frame,
                    written,
                    seek,
                } => {
                    drop(state);

                    let mut added_frames = 0usize;
                    let mut ended_now = false;
                    let mut room_frames = local_buf.len() / 2 - start_frame;
                    let mut write_frame = start_frame;
                    let mut rewound_empty = false;
                    // Where in the buffer a new go round the stream starts, and whether it went back to the start
                    // because it could not be moved to where it was asked to
                    let mut loop_marks: Vec<usize> = Vec::new();
                    let mut from_start = false;

                    if let Some(seconds) = seek
                        && stream.seek(seconds).is_err()
                    {
                        if stream.rewind().is_err() {
                            ended_now = true;
                        } else {
                            from_start = true;
                        }
                    }

                    while room_frames > 0 && !ended_now {
                        let dst = &mut local_buf[write_frame * 2..(write_frame + room_frames) * 2];
                        let got = stream.read(dst).min(room_frames);
                        if got > 0 {
                            added_frames += got;
                            write_frame += got;
                            room_frames -= got;
                            rewound_empty = false;
                        } else if looping && !rewound_empty {
                            if stream.rewind().is_err() {
                                ended_now = true;
                            } else {
                                rewound_empty = true;
                                loop_marks.push(write_frame);
                            }
                        } else {
                            ended_now = true;
                        }
                    }

                    let mut state = self.lock();
                    let mut stream_opt = Some(stream);
                    let should_dispose = if slot < state.voices.len()
                        && state.voices[slot].id == id
                        && state.voices[slot].decoding
                    {
                        let dispose = state.voices[slot].dispose_stream_after_decode;
                        if dispose {
                            state.voices[slot].stream = None;
                            release_voice(&mut state.voices[slot], &self.active_voices);
                            true
                        } else {
                            let voice = &mut state.voices[slot];
                            voice.stream_buffer = local_buf;
                            if voice.pending_seek.is_some() {
                                // Moved while this was being read: it is from before the move, the next read follows it
                                voice.buffered_frames = 0;
                                voice.position = 0.0;
                                voice.stream_ended = false;
                            } else {
                                voice.buffered_frames = start_frame + added_frames;
                                voice.stream_ended = ended_now;
                                if from_start {
                                    voice.stream_origin = 0.0;
                                    voice.pass_start = 0.0;
                                    voice.wraps.clear();
                                }
                                for mark in loop_marks {
                                    let at = voice.stream_origin + mark as f64;
                                    voice.wraps.push(at);
                                }
                                // Only the latest few are kept, the older ones have gone by
                                while voice.wraps.len() > 64 {
                                    voice.pass_start = voice.wraps.remove(0);
                                }
                            }
                            voice.stream = stream_opt.take();
                            voice.decoding = false;
                            false
                        }
                    } else {
                        true
                    };
                    drop(state);
                    if should_dispose {
                        drop(stream_opt);
                        i += 1;
                    } else {
                        offset = base + written;
                    }
                    // Retry same slot so newly refilled data can be mixed.
                    continue;
                }
            }
        }

        active_any
    }

    fn store_peaks(&self, peaks: [f32; 4]) {
        for (cell, peak) in self.peak_bits.iter().zip(peaks) {
            cell.store(peak.to_bits(), Ordering::Relaxed);
        }
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }
}

enum StreamAction {
    Done,
    Released,
    NeedsRefill {
        slot: usize,
        id: u32,
        stream: Box<dyn AudioStream + Send>,
        looping: bool,
        local_buf: Vec<f32>,
        start_frame: usize,
        written: usize,
        seek: Option<f64>,
    },
}

fn alloc_id(state: &mut State) -> u32 {
    let id = state.next_id;
    state.next_id = state.next_id.wrapping_add(1);
    if state.next_id == 0 {
        state.next_id = 1;
    }
    if id == 0 { 1 } else { id }
}

/// How much a fade moves a frame to take `seconds` to go the whole way, none (0) for at once.
fn fade_step_for(seconds: f32, sample_rate: u32) -> f32 {
    if !seconds.is_finite() || seconds <= 0.0 {
        return 0.0;
    }
    let step = 1.0 / (seconds * sample_rate.max(1) as f32);
    if step.is_finite() && step > 0.0 { step } else { 1.0 }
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

fn is_current(state: &State, handle: SoundHandle) -> bool {
    if handle.is_none() {
        return false;
    }
    let slot = handle.slot as usize;
    slot < state.voices.len()
        && state.voices[slot].id == handle.id
        && state.voices[slot].is_active_source()
}

fn current_voice_mut(state: &mut State, handle: SoundHandle) -> Option<&mut Voice> {
    if handle.is_none() {
        return None;
    }
    let slot = handle.slot as usize;
    if slot >= state.voices.len() {
        return None;
    }
    let v = &mut state.voices[slot];
    if v.id == handle.id && v.is_active_source() {
        Some(v)
    } else {
        None
    }
}

fn gains(mixer: &AudioMixer, voice: &Voice) -> (f32, f32) {
    if !mixer.is_audible(voice.bus) {
        return (0.0, 0.0);
    }
    let volume = voice.volume * mixer.volume_of(voice.bus) * mixer.master_volume();
    let left = volume * (1.0 - voice.pan).min(1.0);
    let right = volume * (1.0 + voice.pan).min(1.0);
    (left, right)
}

fn step_fade(voice: &mut Voice) -> f32 {
    if voice.fade_step > 0.0 {
        if voice.fade < voice.fade_target {
            voice.fade = (voice.fade + voice.fade_step).min(voice.fade_target);
        } else if voice.fade > voice.fade_target {
            voice.fade = (voice.fade - voice.fade_step).max(voice.fade_target);
        }
        if voice.fade == voice.fade_target {
            voice.fade_step = 0.0;
        }
    }
    voice.fade
}

fn step_fade_values(fade: &mut f32, fade_target: f32, fade_step: &mut f32) -> f32 {
    if *fade_step > 0.0 {
        if *fade < fade_target {
            *fade = (*fade + *fade_step).min(fade_target);
        } else if *fade > fade_target {
            *fade = (*fade - *fade_step).max(fade_target);
        }
        if *fade == fade_target {
            *fade_step = 0.0;
        }
    }
    *fade
}

fn release_voice(voice: &mut Voice, active_voices: &AtomicU32) {
    if !voice.is_active_source() {
        *voice = Voice::default();
        return;
    }
    *voice = Voice::default();
    dec_active(active_voices);
}

fn dec_active(active_voices: &AtomicU32) {
    let mut cur = active_voices.load(Ordering::Relaxed);
    loop {
        let next = cur.saturating_sub(1);
        match active_voices.compare_exchange_weak(cur, next, Ordering::Relaxed, Ordering::Relaxed) {
            Ok(_) => break,
            Err(v) => cur = v,
        }
    }
}

fn stop_locked(mixer: &AudioMixer, state: &mut State, handle: SoundHandle, fade_seconds: f32) {
    let active_voices = &mixer.active_voices;
    if !is_current(state, handle) {
        return;
    }
    let slot = handle.slot as usize;
    // A sound that is held, on its own or on a paused bus, cannot fade out, it would hang there until it is let go.
    // Nothing of it is heard either way, so it ends at once
    let fade_seconds = if mixer.is_held(&state.voices[slot]) { 0.0 } else { fade_seconds };
    if !fade_seconds.is_finite() || fade_seconds <= 0.0 {
        let voice = &mut state.voices[slot];
        if voice.decoding {
            voice.dispose_stream_after_decode = true;
            voice.stop_when_silent = true;
            voice.fade = 0.0;
            voice.fade_target = 0.0;
            voice.fade_step = 0.0;
            voice.stream_ended = true;
            return;
        }
        release_voice(voice, active_voices);
        return;
    }
    let sample_rate = state.sample_rate.max(1);
    let voice = &mut state.voices[slot];
    voice.fade_target = 0.0;
    voice.fade_step = 1.0 / (fade_seconds * sample_rate as f32);
    if !voice.fade_step.is_finite() || voice.fade_step <= 0.0 {
        voice.fade_step = 1.0;
    }
    voice.stop_when_silent = true;
}

fn pick_free_slot(voices: &mut [Voice], sound: Option<&Sound>) -> usize {
    let mut free: Option<usize> = None;
    let mut same_count: usize = 0;
    let mut oldest_same: Option<usize> = None;
    let mut oldest_non_music: Option<usize> = None;

    for (i, voice) in voices.iter().enumerate() {
        if !voice.is_active_source() {
            if free.is_none() {
                free = Some(i);
            }
            continue;
        }

        if let Some(sound) = sound {
            if let Some(vs) = &voice.sound {
                if same_sound(vs, sound) {
                    same_count += 1;
                    if oldest_same.is_none_or(|o| voice.started < voices[o].started) {
                        oldest_same = Some(i);
                    }
                }
            }
        }

        let is_music_stream = voice.sound.is_none() && (voice.stream.is_some() || voice.decoding);
        if !is_music_stream && oldest_non_music.is_none_or(|o| voice.started < voices[o].started) {
            oldest_non_music = Some(i);
        }
    }

    if let Some(sound) = sound {
        if same_count >= sound.max_playing().max(1) {
            if let Some(oldest_same) = oldest_same {
                return oldest_same;
            }
        }
    }

    if let Some(free) = free {
        return free;
    }
    if let Some(oldest) = oldest_non_music {
        return oldest;
    }
    0
}

fn same_sound(a: &Sound, b: &Sound) -> bool {
    a.shares_buffer(b) && a.sample_rate() == b.sample_rate()
}

fn wrap_position(position: &mut f64, length: usize) {
    if length == 0 {
        *position = 0.0;
        return;
    }
    let len = length as f64;
    *position %= len;
    if *position < 0.0 {
        *position += len;
    }
    if *position >= len {
        *position = 0.0;
    }
}

fn mix_sound_voice(
    mixer: &AudioMixer,
    output_rate: u32,
    voice: &mut Voice,
    output: &mut [f32],
    frames: usize,
) -> bool {
    let Some(sound) = voice.sound.as_ref() else {
        return false;
    };
    let length = sound.frames();
    if length == 0 {
        return false;
    }
    let sample_rate = sound.sample_rate();
    let step = voice.pitch as f64 * sample_rate as f64 / output_rate as f64;
    let (mut left, mut right) = gains(mixer, voice);
    left *= Sound::SCALE;
    right *= Sound::SCALE;

    // Fast path for 1:1 pitch/rate, no fade stepping, frame-aligned.
    if (step - 1.0).abs() < f64::EPSILON && voice.fade_step == 0.0 && voice.position.fract() == 0.0
    {
        if voice.stop_when_silent && voice.fade <= 0.0 {
            return frames == 0;
        }
        let gain_l = left * voice.fade;
        let gain_r = right * voice.fade;
        let mut frame = 0usize;
        while frame < frames {
            if voice.position < 0.0 || (voice.position as usize) >= length {
                if !voice.looping {
                    return false;
                }
                wrap_position(&mut voice.position, length);
            }
            let at = voice.position as usize;
            if at >= length {
                if !voice.looping {
                    return false;
                }
                wrap_position(&mut voice.position, length);
                continue;
            }
            let chunk = (frames - frame).min(length - at);
            let sound = voice.sound.as_ref().unwrap();
            let samples = sound.samples();
            mix_i16_stereo_1to1(
                &samples[at * 2..(at + chunk) * 2],
                &mut output[frame * 2..(frame + chunk) * 2],
                gain_l,
                gain_r,
            );
            frame += chunk;
            voice.position += chunk as f64;
        }
        return voice.looping || voice.position < length as f64;
    }

    for frame in 0..frames {
        if voice.position < 0.0 || voice.position >= length as f64 {
            if !voice.looping {
                return false;
            }
            wrap_position(&mut voice.position, length);
            if voice.position >= length as f64 {
                voice.position = 0.0;
            }
        }

        let at = voice.position as usize;
        if at >= length {
            if !voice.looping {
                return false;
            }
            wrap_position(&mut voice.position, length);
            continue;
        }
        let next = if at + 1 < length {
            at + 1
        } else if voice.looping {
            0
        } else {
            at
        };
        let t = (voice.position - at as f64) as f32;
        let fade = step_fade_values(&mut voice.fade, voice.fade_target, &mut voice.fade_step);
        let sound = voice.sound.as_ref().unwrap();
        let samples = sound.samples();
        let l0 = samples[at * 2] as f32;
        let l1 = samples[next * 2] as f32;
        let r0 = samples[at * 2 + 1] as f32;
        let r1 = samples[next * 2 + 1] as f32;
        output[frame * 2] += (l0 + (l1 - l0) * t) * left * fade;
        output[frame * 2 + 1] += (r0 + (r1 - r0) * t) * right * fade;
        voice.position += step;

        if voice.stop_when_silent && voice.fade <= 0.0 {
            return false;
        }
    }
    voice.looping || voice.position < length as f64
}

fn mix_i16_stereo_1to1(src: &[i16], dst: &mut [f32], gain_l: f32, gain_r: f32) {
    let mut i = 0usize;
    while i + 1 < src.len() && i + 1 < dst.len() {
        dst[i] += src[i] as f32 * gain_l;
        dst[i + 1] += src[i + 1] as f32 * gain_r;
        i += 2;
    }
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

fn mix_stream_voice_locked(
    mixer: &AudioMixer,
    state: &mut State,
    slot: usize,
    output: &mut [f32],
    frames: usize,
) -> StreamAction {
    let sample_rate = state.sample_rate.max(1) as f64;
    let mut frame = 0usize;

    while frame < frames {
        if !state.voices[slot].is_active_source() {
            return StreamAction::Released;
        }
        if state.voices[slot].stop_when_silent && state.voices[slot].fade <= 0.0 {
            if state.voices[slot].decoding {
                state.voices[slot].dispose_stream_after_decode = true;
                return StreamAction::Done;
            }
            release_voice(&mut state.voices[slot], &mixer.active_voices);
            return StreamAction::Released;
        }

        let at = state.voices[slot].position.floor() as isize;
        let buffered = state.voices[slot].buffered_frames as isize;
        if state.voices[slot].decoding {
            return StreamAction::Done;
        }
        let needs_next = state.voices[slot].position.fract() != 0. && at + 1 >= buffered;
        if (at >= buffered || needs_next) && !state.voices[slot].stream_ended {
            // Need refill: compact and request decode outside lock.
            let Some(stream) = state.voices[slot].stream.take() else {
                if state.voices[slot].decoding {
                    return StreamAction::Done;
                }
                release_voice(&mut state.voices[slot], &mixer.active_voices);
                return StreamAction::Released;
            };
            let id = state.voices[slot].id;
            let looping = state.voices[slot].looping;
            let seek = state.voices[slot].pending_seek.take();
            let from = (state.voices[slot].position.floor().max(0.0) as usize)
                .min(state.voices[slot].buffered_frames);
            let keep = state.voices[slot].buffered_frames.saturating_sub(from);
            if keep > 0 && from > 0 {
                state.voices[slot]
                    .stream_buffer
                    .copy_within(from * 2..(from + keep) * 2, 0);
            }
            state.voices[slot].position -= from as f64;
            state.voices[slot].stream_origin += from as f64;
            state.voices[slot].buffered_frames = keep;
            state.voices[slot].decoding = true;
            state.voices[slot].dispose_stream_after_decode = false;

            let capacity_frames = state.voices[slot].stream_buffer.len() / 2;
            let start_frame = keep;
            let room_frames = capacity_frames.saturating_sub(start_frame);
            if room_frames == 0 {
                // No room; put stream back and avoid infinite loop.
                state.voices[slot].stream = Some(stream);
                state.voices[slot].decoding = false;
                return StreamAction::Done;
            }
            let local_buf = std::mem::take(&mut state.voices[slot].stream_buffer);
            return StreamAction::NeedsRefill {
                slot,
                id,
                stream,
                looping,
                local_buf,
                start_frame,
                written: frame,
                seek,
            };
        }

        let at_usize = state.voices[slot].position.floor() as usize;
        let buffered_now = state.voices[slot].buffered_frames;
        if at_usize >= buffered_now {
            if state.voices[slot].decoding {
                return StreamAction::Done;
            }
            release_voice(&mut state.voices[slot], &mixer.active_voices);
            return StreamAction::Released;
        }

        let stream_rate = state.voices[slot].stream_sample_rate.max(1) as f64;
        let step = state.voices[slot].pitch as f64 * stream_rate / sample_rate;
        let (left, right) = gains(mixer, &state.voices[slot]);

        // Fast path 1:1, no fade step, frame aligned.
        if (step - 1.0).abs() < f64::EPSILON
            && state.voices[slot].fade_step == 0.0
            && state.voices[slot].position.fract() == 0.0
        {
            let gain_l = left * state.voices[slot].fade;
            let gain_r = right * state.voices[slot].fade;
            while frame < frames {
                let at = state.voices[slot].position.floor() as usize;
                let buffered = state.voices[slot].buffered_frames;
                if at >= buffered {
                    if !state.voices[slot].stream_ended {
                        break;
                    }
                    if state.voices[slot].decoding {
                        return StreamAction::Done;
                    }
                    release_voice(&mut state.voices[slot], &mixer.active_voices);
                    return StreamAction::Released;
                }
                let chunk = (frames - frame).min(buffered - at);
                let src_start = at * 2;
                let src_end = (at + chunk) * 2;
                let dst_start = frame * 2;
                let dst_end = (frame + chunk) * 2;
                let src = &state.voices[slot].stream_buffer[src_start..src_end];
                mix_f32_stereo_1to1(src, &mut output[dst_start..dst_end], gain_l, gain_r);
                frame += chunk;
                state.voices[slot].position += chunk as f64;

                if state.voices[slot].stop_when_silent && state.voices[slot].fade <= 0.0 {
                    if state.voices[slot].decoding {
                        state.voices[slot].dispose_stream_after_decode = true;
                        return StreamAction::Done;
                    }
                    release_voice(&mut state.voices[slot], &mixer.active_voices);
                    return StreamAction::Released;
                }

                let at2 = state.voices[slot].position.floor() as usize;
                let buffered2 = state.voices[slot].buffered_frames;
                let ended2 = state.voices[slot].stream_ended;
                if at2 >= buffered2 && !ended2 {
                    break;
                }
            }
            if frame >= frames {
                return StreamAction::Done;
            }
            continue;
        }

        // General path.
        let at_usize = state.voices[slot].position.floor() as usize;
        let buffered_now = state.voices[slot].buffered_frames;
        if at_usize >= buffered_now {
            if state.voices[slot].decoding {
                return StreamAction::Done;
            }
            release_voice(&mut state.voices[slot], &mixer.active_voices);
            return StreamAction::Released;
        }
        let next = if at_usize + 1 < buffered_now {
            at_usize + 1
        } else {
            at_usize
        };
        let t = (state.voices[slot].position - at_usize as f64) as f32;
        let fade = step_fade(&mut state.voices[slot]);
        let l0 = state.voices[slot].stream_buffer[at_usize * 2];
        let l1 = state.voices[slot].stream_buffer[next * 2];
        let r0 = state.voices[slot].stream_buffer[at_usize * 2 + 1];
        let r1 = state.voices[slot].stream_buffer[next * 2 + 1];
        output[frame * 2] += (l0 + (l1 - l0) * t) * left * fade;
        output[frame * 2 + 1] += (r0 + (r1 - r0) * t) * right * fade;

        let step = state.voices[slot].pitch as f64 * stream_rate / sample_rate;
        state.voices[slot].position += step;
        frame += 1;

        if state.voices[slot].stop_when_silent && state.voices[slot].fade <= 0.0 {
            if state.voices[slot].decoding {
                state.voices[slot].dispose_stream_after_decode = true;
                return StreamAction::Done;
            }
            release_voice(&mut state.voices[slot], &mixer.active_voices);
            return StreamAction::Released;
        }
    }

    StreamAction::Done
}

fn mix_f32_stereo_1to1(src: &[f32], dst: &mut [f32], gain_l: f32, gain_r: f32) {
    let mut i = 0usize;
    while i + 1 < src.len() && i + 1 < dst.len() {
        dst[i] += src[i] * gain_l;
        dst[i + 1] += src[i + 1] * gain_r;
        i += 2;
    }
}

#[cfg(test)]
mod refill_tests {
    use super::*;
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
