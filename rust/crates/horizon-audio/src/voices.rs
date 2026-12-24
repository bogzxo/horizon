//! What plays: the voices, the room, the effects and the volumes that are fading. Only the thread that mixes has it. What the
//! game wants of it comes through [`AudioMixer`](crate::AudioMixer) between two blocks, so nothing in here waits for the game.

use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};

use crate::effects::{Effects, peak_of};
use crate::mixer::{AudioBus, MAX_VOICES, clamp_output};
use crate::room::{Room, Space, VoiceSpace};
use crate::{AudioStream, Sound};

/// How much of a stream is read at once.
pub(crate) const STREAM_FRAMES: usize = 8192;
/// Frames of a block that there is room for from the start. An output asks for far less.
const USUAL_FRAMES: usize = 4096;
/// How many starts of a looping stream are remembered.
const WRAPS: usize = 64;

/// What both sides read and write in one step, without waiting.
pub(crate) struct Switches {
    pub rate: AtomicU32,
    pub master_muted: AtomicBool,
    pub bus_muted: [AtomicBool; 3],
    pub bus_solo: [AtomicBool; 3],
    pub bus_paused: [AtomicBool; 3],
    pub metering: AtomicBool,
    pub peaks: [AtomicU32; 4],
}

impl Switches {
    pub fn new(rate: u32) -> Self {
        Self {
            rate: AtomicU32::new(rate.max(1)),
            master_muted: Default::default(),
            bus_muted: Default::default(),
            bus_solo: Default::default(),
            bus_paused: Default::default(),
            metering: Default::default(),
            peaks: Default::default(),
        }
    }

    /// Whether anything of this bus is heard: not muted, and soloed if any is.
    fn is_audible(&self, bus: usize) -> bool {
        let on = |switch: &AtomicBool| switch.load(Ordering::Relaxed);
        !on(&self.master_muted) && !on(&self.bus_muted[bus]) && (on(&self.bus_solo[bus]) || !self.bus_solo.iter().any(on))
    }

    pub fn is_held(&self, voice: &Settings) -> bool {
        voice.paused || self.bus_paused[voice.bus.index()].load(Ordering::Relaxed)
    }

    pub fn store_peaks(&self, peaks: [f32; 4]) {
        for (cell, peak) in self.peaks.iter().zip(peaks) {
            cell.store(peak.to_bits(), Ordering::Relaxed);
        }
    }
}

/// What of a voice can be changed at any time. The last one counts.
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct Settings {
    pub volume: f32,
    pub pitch: f32,
    pub pan: f32,
    pub bus: AudioBus,
    pub looping: bool,
    /// Held where it is: nothing is mixed, and the position, the fade and a stream stay as they were.
    pub paused: bool,
    pub space: VoiceSpace,
}

/// A way for the level of a voice to go.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Fade {
    pub target: f32,
    pub seconds: f32,
    /// The seconds are for the whole way from 0 to 1, and not for what is left of it.
    pub whole: bool,
    /// The voice ends when it gets there.
    pub ends: bool,
}

/// The level of a voice, on top of its volume.
#[derive(Default)]
struct Level {
    now: f32,
    target: f32,
    /// How much it moves with each frame.
    step: f32,
}

impl Level {
    fn at(level: f32) -> Self {
        Self { now: level, target: level, step: 0.0 }
    }

    fn go(&mut self) -> f32 {
        if self.step > 0.0 {
            if self.now < self.target {
                self.now = (self.now + self.step).min(self.target);
            } else if self.now > self.target {
                self.now = (self.now - self.step).max(self.target);
            }
            if self.now == self.target {
                self.step = 0.0;
            }
        }
        self.now
    }
}

/// A stream and the last that was read of it. The first frame of a block is the last one of the block before, so that a
/// voice at another pitch goes from one to the next without a step.
struct Reader {
    stream: Box<dyn AudioStream + Send>,
    samples: Vec<f32>,
    frames: usize,
    /// Where in the block the stream begins again.
    starts: Vec<usize>,
    ended: bool,
    /// It couldn't go where it was to, and went back to its start.
    from_start: bool,
    seek: Option<f64>,
}

impl Reader {
    fn new(stream: Box<dyn AudioStream + Send>) -> Self {
        Self {
            stream,
            samples: vec![0.0; (STREAM_FRAMES + 1) * 2],
            frames: 1,
            starts: Vec::with_capacity(WRAPS),
            ended: false,
            from_start: false,
            seek: None,
        }
    }

    fn read(&mut self, looping: bool) {
        (self.frames, self.ended, self.from_start) = (1, false, false);
        self.starts.clear();
        if let Some(seconds) = self.seek.take()
            && self.stream.seek(seconds).is_err()
        {
            self.ended = self.stream.rewind().is_err();
            self.from_start = !self.ended;
        }
        let mut rewound_empty = false;
        while self.frames <= STREAM_FRAMES && !self.ended {
            let got = self.stream.read(&mut self.samples[self.frames * 2..]).min(STREAM_FRAMES + 1 - self.frames);
            if got > 0 {
                self.frames += got;
                rewound_empty = false;
            } else if looping && !rewound_empty {
                self.ended = self.stream.rewind().is_err();
                if !self.ended {
                    rewound_empty = true;
                    self.starts.push(self.frames);
                }
            } else {
                self.ended = true;
            }
        }
    }
}

/// The part of a stream that is being played. Places in it count in frames of the stream.
struct Playing {
    reader: Reader,
    rate: u32,
    samples: Vec<f32>,
    frames: usize,
    ended: bool,
    /// How many frames of the stream come before the first one in `samples`.
    origin: f64,
    /// Where the stream began last, and where it begins again after that, to tell where in it a looping one is.
    pass_start: f64,
    wraps: Vec<f64>,
}

impl Playing {
    /// Makes the next block of the stream the one that is played. Gives how many frames the place in the block goes back.
    fn next(&mut self, looping: bool) -> f64 {
        self.reader.read(looping);
        let back = self.frames - 1;
        let last = [self.samples[back * 2], self.samples[back * 2 + 1]];
        std::mem::swap(&mut self.samples, &mut self.reader.samples);
        self.samples[..2].copy_from_slice(&last);
        (self.frames, self.ended) = (self.reader.frames, self.reader.ended);
        self.origin += back as f64;
        if self.reader.from_start {
            self.origin = -1.0;
            self.pass_start = 0.0;
            self.wraps.clear();
        }
        for start in self.reader.starts.drain(..) {
            // Only the latest are kept, the older ones have gone by.
            if self.wraps.len() == WRAPS {
                self.pass_start = self.wraps.remove(0);
            }
            self.wraps.push(self.origin + start as f64);
        }
        back as f64
    }
}

enum Source {
    Sound(Sound),
    Stream(Box<Playing>),
}

/// A sound or a stream that plays. Without a source nothing does.
#[derive(Default)]
pub(crate) struct Voice {
    pub id: u32,
    /// It has come to its end, and the game doesn't know yet.
    pub over: bool,
    source: Option<Source>,
    /// In frames, and between two of them at another pitch.
    position: f64,
    is: Settings,
    space: Space,
    level: Level,
    stop_when_silent: bool,
}

impl Voice {
    pub fn of_sound(id: u32, sound: Sound, frame: f64, level: f32) -> Self {
        Self { id, source: Some(Source::Sound(sound)), position: frame, level: Level::at(level), ..Self::default() }
    }

    pub fn of_stream(id: u32, stream: Box<dyn AudioStream + Send>, level: f32) -> Self {
        let playing = Playing {
            rate: stream.sample_rate().max(1),
            reader: Reader::new(stream),
            samples: vec![0.0; (STREAM_FRAMES + 1) * 2],
            frames: 1,
            ended: false,
            origin: -1.0,
            pass_start: 0.0,
            wraps: Vec::with_capacity(WRAPS),
        };
        Self {
            id,
            source: Some(Source::Stream(Box::new(playing))),
            position: 1.0,
            level: Level::at(level),
            ..Self::default()
        }
    }

    pub fn plays(&self) -> bool {
        self.source.is_some() && !self.over
    }

    /// Where it is, in seconds of itself.
    pub fn seconds(&mut self) -> f64 {
        match &mut self.source {
            None => 0.0,
            Some(Source::Sound(sound)) => self.position / f64::from(sound.sample_rate()),
            Some(Source::Stream(playing)) => {
                let at = playing.origin + self.position;
                // Each time a looping stream has begun again counts from its own start.
                let passed = playing.wraps.iter().take_while(|start| **start <= at).count();
                if passed > 0 {
                    playing.pass_start = playing.wraps[passed - 1];
                    playing.wraps.drain(..passed);
                }
                (at - playing.pass_start) / f64::from(playing.rate)
            }
        }
    }

    pub fn seek(&mut self, seconds: f64) {
        match &mut self.source {
            None => {}
            Some(Source::Sound(sound)) => {
                self.position = seconds * f64::from(sound.sample_rate());
                wrap_position(&mut self.position, sound.frames());
            }
            Some(Source::Stream(playing)) => {
                // What was read ahead is from before the move.
                (playing.frames, playing.ended) = (1, false);
                playing.origin = seconds * f64::from(playing.rate) - 1.0;
                playing.pass_start = 0.0;
                playing.wraps.clear();
                playing.reader.seek = Some(seconds);
                self.position = 1.0;
            }
        }
    }

    pub fn set_level(&mut self, level: f32) {
        self.level = Level::at(level);
    }

    pub fn fade(&mut self, fade: Fade, rate: u32) {
        self.stop_when_silent |= fade.ends;
        self.level.target = fade.target;
        let way = if fade.whole { 1.0 } else { (fade.target - self.level.now).abs().max(f32::EPSILON) };
        let step = way / (fade.seconds * rate as f32);
        self.level.step = if step.is_finite() && step > 0.0 { step } else { 1.0 };
    }

    /// Adds its next frames to `output`. Whether there will be more.
    fn mix(&mut self, rate: u32, volume: f32, output: &mut [f32]) -> bool {
        let volume = volume * self.is.volume;
        let gains = [volume * (1.0 - self.is.pan).min(1.0), volume * (1.0 + self.is.pan).min(1.0)];
        match self.source {
            None => false,
            Some(Source::Sound(_)) => self.mix_sound(rate, gains.map(|gain| gain * Sound::SCALE), output),
            Some(Source::Stream(_)) => self.mix_stream(rate, gains, output),
        }
    }

    fn mix_sound(&mut self, rate: u32, gains: [f32; 2], output: &mut [f32]) -> bool {
        let Some(Source::Sound(sound)) = &self.source else { return false };
        let (samples, length, looping) = (sound.samples(), sound.frames(), self.is.looping);
        let position = &mut self.position;
        if length == 0 {
            return false;
        }
        let step = f64::from(self.is.pitch) * f64::from(sound.sample_rate()) / f64::from(rate);
        let frames = output.len() / 2;

        // At its own speed, with a level that stands still, whole runs are added.
        if (step - 1.0).abs() < f64::EPSILON && self.level.step == 0.0 && position.fract() == 0.0 {
            if self.stop_when_silent && self.level.now <= 0.0 {
                return false;
            }
            let gains = gains.map(|gain| gain * self.level.now);
            let mut frame = 0;
            while frame < frames {
                if *position >= length as f64 {
                    if !looping {
                        return false;
                    }
                    wrap_position(position, length);
                }
                let at = *position as usize;
                let run = (frames - frame).min(length - at);
                add(samples[at * 2..(at + run) * 2].iter().map(|s| f32::from(*s)), &mut output[frame * 2..], gains);
                frame += run;
                *position += run as f64;
            }
            return looping || *position < length as f64;
        }

        for into in output.chunks_exact_mut(2) {
            if *position >= length as f64 {
                if !looping {
                    return false;
                }
                wrap_position(position, length);
            }
            let at = *position as usize;
            let next = if at + 1 < length { at + 1 } else if looping { 0 } else { at };
            let part = (*position - at as f64) as f32;
            let level = self.level.go();
            for side in 0..2 {
                let (from, to) = (f32::from(samples[at * 2 + side]), f32::from(samples[next * 2 + side]));
                into[side] += (from + (to - from) * part) * gains[side] * level;
            }
            *position += step;
            if self.stop_when_silent && self.level.now <= 0.0 {
                return false;
            }
        }
        looping || *position < length as f64
    }

    fn mix_stream(&mut self, rate: u32, gains: [f32; 2], output: &mut [f32]) -> bool {
        let Some(Source::Stream(playing)) = &mut self.source else { return false };
        let position = &mut self.position;
        let step = f64::from(self.is.pitch) * f64::from(playing.rate) / f64::from(rate);
        let frames = output.len() / 2;
        let mut frame = 0;
        while frame < frames {
            if self.stop_when_silent && self.level.now <= 0.0 {
                return false;
            }
            let at = *position as usize;
            let between = position.fract() != 0.0;
            if (at >= playing.frames || (between && at + 1 >= playing.frames)) && !playing.ended {
                *position -= playing.next(self.is.looping);
                continue;
            }
            if at >= playing.frames {
                return false;
            }

            // At its own speed, with a level that stands still, whole runs are added.
            if (step - 1.0).abs() < f64::EPSILON && self.level.step == 0.0 && !between {
                let run = (frames - frame).min(playing.frames - at);
                let from = playing.samples[at * 2..(at + run) * 2].iter().copied();
                add(from, &mut output[frame * 2..], gains.map(|gain| gain * self.level.now));
                frame += run;
                *position += run as f64;
                continue;
            }

            let next = if at + 1 < playing.frames { at + 1 } else { at };
            let part = (*position - at as f64) as f32;
            let level = self.level.go();
            for side in 0..2 {
                let (from, to) = (playing.samples[at * 2 + side], playing.samples[next * 2 + side]);
                output[frame * 2 + side] += (from + (to - from) * part) * gains[side] * level;
            }
            *position += step;
            frame += 1;
        }
        !(self.stop_when_silent && self.level.now <= 0.0)
    }
}

/// Adds interleaved stereo to `output`, left and right as loud as `gains` says.
fn add(from: impl Iterator<Item = f32>, output: &mut [f32], gains: [f32; 2]) {
    for ((into, sample), gain) in output.iter_mut().zip(from).zip(gains.into_iter().cycle()) {
        *into += sample * gain;
    }
}

fn wrap_position(position: &mut f64, length: usize) {
    *position = position.rem_euclid(length.max(1) as f64);
    if *position >= length as f64 {
        *position = 0.0;
    }
}

/// A volume on its way to somewhere, a bus's or the master's.
#[derive(Debug, Clone, Copy)]
struct Ramp {
    target: f32,
    per_second: f32,
}

/// Everything that plays.
pub(crate) struct Voices {
    pub voices: Vec<Voice>,
    rate: u32,
    /// The three buses, and then the master. Those that are fading go one step with each block.
    levels: [f32; 4],
    ramps: [Option<Ramp>; 4],
    pub effects: Effects,
    pub room: Room,
    /// Whether a voice sends something to the room, or something still comes back from it.
    room_rings: bool,
    /// One voice alone, while its space changes it.
    alone: Vec<f32>,
}

impl Voices {
    pub fn new(rate: u32) -> Self {
        let mut room = Room::default();
        room.send.reserve(USUAL_FRAMES * 2);
        Self {
            voices: (0..MAX_VOICES).map(|_| Voice::default()).collect(),
            rate: rate.max(1),
            levels: [1.0; 4],
            ramps: [None; 4],
            effects: Effects::with_room_for(USUAL_FRAMES * 2),
            room,
            room_rings: false,
            alone: Vec::with_capacity(USUAL_FRAMES * 2),
        }
    }

    pub fn rate(&self) -> u32 {
        self.rate
    }

    /// Fades that have begun still take the seconds they were given.
    pub fn set_rate(&mut self, rate: u32) {
        let slower = self.rate as f32 / rate as f32;
        if self.rate != rate {
            self.rate = rate;
            self.voices.iter_mut().for_each(|voice| voice.level.step *= slower);
        }
    }

    pub fn set_voice(&mut self, slot: usize, settings: Settings) {
        let voice = &mut self.voices[slot];
        voice.is = settings;
        voice.space.set(settings.space);
        self.room_rings |= voice.space.echoes();
    }

    pub fn level(&self, index: usize) -> f32 {
        self.levels[index]
    }

    pub fn set_level(&mut self, index: usize, level: f32) {
        (self.levels[index], self.ramps[index]) = (level, None);
    }

    pub fn fade_level(&mut self, index: usize, target: f32, seconds: f32) {
        let way = (target - self.levels[index]).abs();
        self.ramps[index] = (way > 0.0).then(|| Ramp { target, per_second: way / seconds });
    }

    fn advance_ramps(&mut self, frames: usize) {
        let seconds = frames as f32 / self.rate as f32;
        for (level, slot) in self.levels.iter_mut().zip(&mut self.ramps) {
            let Some(ramp) = *slot else { continue };
            let step = ramp.per_second * seconds;
            *level = if *level < ramp.target { (*level + step).min(ramp.target) } else { (*level - step).max(ramp.target) };
            if *level == ramp.target {
                *slot = None;
            }
        }
    }

    /// Mixes the next frames into `output`, which is silent. Whether there was anything to hear.
    pub fn mix(&mut self, switches: &Switches, output: &mut [f32]) -> bool {
        self.advance_ramps(output.len() / 2);
        let metering = switches.metering.load(Ordering::Relaxed);
        let plays = self.voices.iter().any(Voice::plays);
        let effects_on = metering || self.effects.any_active();
        let in_room = self.room_rings;
        // An echo goes on ringing after the last sound has gone.
        let ringing = in_room || self.effects.any_echo();
        if !plays && !ringing {
            if metering {
                switches.store_peaks([0.0; 4]);
            }
            return false;
        }

        // Each bus has its own buffer while they are worked on one by one, otherwise everything goes straight to the output.
        let mut buses = if effects_on { self.effects.take_scratch(output.len()) } else { Vec::new() };
        let mut send = std::mem::take(&mut self.room.send);
        send.clear();
        if in_room {
            send.resize(output.len(), 0.0);
        }
        self.mix_voices(switches, output, &mut buses, &mut send);
        if in_room {
            // What comes back is an effect as well, whatever bus it came from.
            let target = if effects_on { &mut buses[AudioBus::Effects.index()][..] } else { &mut *output };
            let more = self.room.ring(&send, target, self.rate);
            // A voice that is quiet for a while still has its echo to come.
            self.room_rings = more || self.voices.iter().any(|voice| voice.plays() && !voice.space.is_plain());
        }
        self.room.send = send;

        let mut peaks = [0.0; 4];
        if effects_on {
            for (bus, block) in buses.iter_mut().enumerate() {
                self.effects.buses[bus].process(block, self.rate);
                if metering {
                    peaks[bus] = peak_of(block);
                }
                output.iter_mut().zip(block.iter()).for_each(|(into, add)| *into += *add);
            }
            self.effects.master.process(output, self.rate);
            self.effects.limit(output, self.rate);
            self.effects.scratch = buses;
        }
        // Too many loud things at once is clipped rather than wrapped round into a crack.
        clamp_output(output);
        if metering {
            peaks[3] = peak_of(output);
            switches.store_peaks(peaks);
        }
        true
    }

    fn mix_voices(&mut self, switches: &Switches, output: &mut [f32], buses: &mut [Vec<f32>], send: &mut [f32]) {
        let (rate, levels) = (self.rate, self.levels);
        let volumes = [0, 1, 2].map(|bus| if switches.is_audible(bus) { levels[bus] * levels[3] } else { 0.0 });
        for voice in self.voices.iter_mut() {
            if !voice.plays() || switches.is_held(&voice.is) {
                continue;
            }
            let bus = voice.is.bus.index();
            let target = buses.get_mut(bus).map_or(&mut *output, |bus| &mut bus[..]);
            let more = if voice.space.is_plain() || matches!(voice.source, Some(Source::Stream(_))) {
                voice.mix(rate, volumes[bus], target)
            } else {
                self.alone.clear();
                self.alone.resize(target.len(), 0.0);
                let more = voice.mix(rate, volumes[bus], &mut self.alone);
                voice.space.go(&mut self.alone, send, rate);
                target.iter_mut().zip(&self.alone).for_each(|(into, add)| *into += *add);
                more
            };
            voice.over = !more;
        }
    }
}
