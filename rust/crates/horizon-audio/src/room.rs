//! What walls and rooms do to a voice: a wall takes the high tones from it, and a room sends it back from all sides.

use freeverb::Freeverb;

/// How the place of a voice changes it, for [`AudioMixer::set_space`](crate::AudioMixer::set_space).
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct VoiceSpace {
    /// From 0, which is heard as it is, to 1, of which only the low tones come through a wall.
    pub muffled: f32,
    /// How loud the room sends it back, against the voice itself. 0 for a voice outside, or without a place.
    pub echo: f32,
}

impl VoiceSpace {
    fn checked(self) -> Self {
        let or_none = |value: f32, most: f32| if value.is_finite() { value.clamp(0.0, most) } else { 0.0 };
        Self { muffled: or_none(self.muffled, 1.0), echo: or_none(self.echo, 4.0) }
    }
}

/// The cutoff in Hz of a voice that nothing muffles, and of one behind a thick wall.
const OPEN: f32 = 20_000.0;
const WALLED: f32 = 500.0;
/// Seconds over which a voice goes to a new space.
const GLIDE: f32 = 0.08;
/// Frames between two looks at the cutoff.
const STEP: usize = 32;

/// The space of a voice while it plays.
#[derive(Debug, Default)]
pub(crate) struct Space {
    target: VoiceSpace,
    now: VoiceSpace,
    /// Two filters one after the other, left and right.
    low: [[f32; 2]; 2],
    begun: bool,
}

impl Space {
    pub fn set(&mut self, space: VoiceSpace) {
        self.target = space.checked();
        if !self.begun {
            self.now = self.target;
        }
    }

    /// Whether the room gets something of it.
    pub fn echoes(&self) -> bool {
        self.target.echo > 0.0
    }

    pub fn is_plain(&self) -> bool {
        let none = VoiceSpace::default();
        self.now == none && self.target == none
    }

    /// Changes what a voice has given for these frames, stereo, and adds what the room gets of it to `send`, if there is one.
    pub fn go(&mut self, block: &mut [f32], send: &mut [f32], rate: u32) {
        self.begun = true;
        let rate = rate.max(1) as f32;
        let glide = STEP as f32 / (GLIDE * rate);
        let toward = |now: f32, target: f32| now + (target - now).clamp(-glide, glide);
        for (number, part) in block.chunks_mut(STEP * 2).enumerate() {
            let VoiceSpace { muffled, echo } = self.now;
            let cutoff = OPEN * (WALLED / OPEN).powf(muffled);
            let share = 1.0 - (-std::f32::consts::TAU * cutoff / rate).exp();
            // The open filter still changes the highest tones a little, so it comes in bit by bit.
            let filtered = (muffled * 8.0).min(1.0);
            let send = send.get_mut(number * STEP * 2..).unwrap_or_default();
            for (at, frame) in part.chunks_exact_mut(2).enumerate() {
                for side in 0..2 {
                    let [first, second] = &mut self.low;
                    first[side] += (frame[side] - first[side]) * share;
                    second[side] += (first[side] - second[side]) * share;
                    frame[side] += (second[side] - frame[side]) * filtered;
                    if let Some(into) = send.get_mut(at * 2 + side) {
                        *into += frame[side] * echo;
                    }
                }
            }
            self.now = VoiceSpace { muffled: toward(muffled, self.target.muffled), echo: toward(echo, self.target.echo) };
        }
    }
}

/// What makes a room ring, and the sample rate it does it for.
pub(crate) type Reverb = (u32, Freeverb<f32>);

/// The room around the listener. All voices share it.
pub(crate) struct Room {
    reverb: Option<Reverb>,
    metres: f32,
    set: f32,
    pub send: Vec<f32>,
}

impl Default for Room {
    fn default() -> Self {
        Self { reverb: None, metres: 4.0, set: 0.0, send: vec![] }
    }
}

impl Room {
    /// Below this nobody hears it any more.
    const SILENT: f32 = 1e-4;
    /// Makes a voice in a room about half as loud again as the voice alone.
    const LOUDNESS: f32 = 6.0;

    pub fn set_metres(&mut self, metres: f32) {
        if metres.is_finite() {
            self.metres = metres.clamp(0.5, 60.0);
        }
    }

    pub fn reverb_for(rate: u32) -> Reverb {
        (rate, Freeverb::new(rate.max(8_000) as usize))
    }

    /// Takes over one that the game has made. Gives back the one that isn't needed.
    pub fn take_reverb(&mut self, made: Reverb) -> Option<Reverb> {
        if self.reverb.as_ref().is_some_and(|(rate, _)| *rate == made.0) {
            return Some(made);
        }
        self.set = 0.0;
        self.reverb.replace(made)
    }

    /// Seconds until a sound has gone down by 60 dB, with walls so far away on average.
    pub fn seconds(metres: f32) -> f32 {
        (0.25 + metres * 0.13).min(6.0)
    }

    pub fn metres_for_seconds(seconds: f32) -> f32 {
        (seconds.clamp(0.25, 6.0) - 0.25) / 0.13
    }

    /// Adds what comes back of `send` to `output`. Whether there will be more.
    pub fn ring(&mut self, send: &[f32], output: &mut [f32], rate: u32) -> bool {
        if self.reverb.as_ref().is_none_or(|(of, _)| *of != rate) {
            self.reverb = Some(Self::reverb_for(rate));
            self.set = 0.0;
        }
        let Some((_, reverb)) = &mut self.reverb else { return false };
        // A listener who goes through a door hears the next room come, and not begin.
        let wanted = if self.set == 0.0 { self.metres } else { self.set + (self.metres - self.set) * 0.1 };
        if wanted != self.set {
            self.set = wanted;
            // The crate's walls are about 30 ms apart, and send back this much each time.
            let kept = 10f32.powf(-0.09 / Self::seconds(wanted)).clamp(0.7, 0.98);
            reverb.set_room_size((kept - 0.7) / 0.28);
            // Every turn adds up, more of them in a large room.
            reverb.set_wet(Self::LOUDNESS * (1.0 - kept * kept).sqrt() / 3.0);
        }
        let mut loudest = 0.0f32;
        for (into, from) in output.chunks_exact_mut(2).zip(send.chunks_exact(2)) {
            let (left, right) = reverb.tick((from[0], from[1]));
            into[0] += left;
            into[1] += right;
            loudest = loudest.max(left.abs()).max(right.abs()).max(from[0].abs()).max(from[1].abs());
        }
        loudest > Self::SILENT
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{AudioBus, AudioMixer, PlayOptions, Sound};

    const RATE: u32 = 48_000;

    /// A tone of this many seconds, or a click with silence behind it.
    fn tone(hz: f32, seconds: f32) -> Sound {
        let frames = (RATE as f32 * seconds) as usize;
        let level = |i: usize| (i as f32 / RATE as f32 * hz * std::f32::consts::TAU).sin() * 0.5;
        Sound::from_levels(&(0..frames * 2).map(|i| level(i / 2)).collect::<Vec<_>>(), RATE, "tone").unwrap()
    }

    fn loudness(of: &[f32]) -> f32 {
        (of.iter().map(|level| level * level).sum::<f32>() / of.len() as f32).sqrt()
    }

    #[test]
    fn a_wall_takes_the_high_tones() {
        let heard = |hz: f32, muffled: f32| {
            let mixer = AudioMixer::new(RATE);
            let voice = mixer.play_with(Some(&tone(hz, 1.0)), PlayOptions::default());
            mixer.set_space(voice, VoiceSpace { muffled, echo: 0.0 });
            mixer.render_frames(4_800);
            loudness(&mixer.render_frames(9_600))
        };
        let (low, high) = (heard(80.0, 1.0) / heard(80.0, 0.0), heard(6_000.0, 1.0) / heard(6_000.0, 0.0));
        assert!(low > 0.9 && high < 0.02, "{low} of the low tone, {high} of the high one");
        let half = heard(6_000.0, 0.5) / heard(6_000.0, 0.0);
        assert!(half > high * 2.0 && half < 0.9, "{half}");
    }

    #[test]
    fn under_water_all_is_dull_but_the_interface() {
        let heard = |bus: AudioBus, under: &[f32]| {
            let mixer = AudioMixer::new(RATE);
            mixer.play_with(Some(&tone(6_000.0, 4.0)), PlayOptions { bus, ..Default::default() });
            for share in under {
                mixer.set_under_water(*share);
                mixer.render_frames(9_600);
            }
            loudness(&mixer.render_frames(9_600))
        };
        for bus in [AudioBus::Music, AudioBus::Effects, AudioBus::Interface] {
            let (air, water) = (heard(bus, &[]), heard(bus, &[1.0]));
            assert_eq!(water < air * 0.02, bus != AudioBus::Interface, "{bus:?} {water} of {air}");
            assert!((heard(bus, &[1.0, 0.0]) / air - 1.0).abs() < 1.0e-3, "{bus:?} comes up again");
        }
    }

    #[test]
    fn a_voice_goes_behind_a_wall_without_a_click() {
        let mixer = AudioMixer::new(RATE);
        let voice = mixer.play_with(Some(&tone(200.0, 2.0)), PlayOptions::default());
        let mut all = mixer.render_frames(4_800);
        for muffled in [1.0, 0.0, 0.6, 0.0] {
            mixer.set_space(voice, VoiceSpace { muffled, echo: 0.0 });
            all.extend(mixer.render_frames(9_600));
        }
        let steepest = all.windows(3).map(|w| (w[2] - w[0]).abs()).fold(0.0, f32::max);
        let of_the_tone = 0.5 * std::f32::consts::TAU * 200.0 / RATE as f32;
        assert!(steepest < of_the_tone * 1.3, "{steepest}, and the tone itself has {of_the_tone}");
    }

    #[test]
    fn a_room_goes_on_after_the_sound_and_ends() {
        let rings = |metres: f32| {
            let mixer = AudioMixer::new(RATE);
            mixer.set_room(metres);
            let voice = mixer.play_with(Some(&tone(400.0, 0.1)), PlayOptions::default());
            mixer.set_space(voice, VoiceSpace { muffled: 0.0, echo: 0.5 });
            mixer.render_frames(RATE as usize / 10);
            let tail = loudness(&mixer.render_frames(RATE as usize / 10));
            let tenths = (0..200).take_while(|_| mixer.mix(&mut vec![0.0; RATE as usize / 5])).count();
            (tail, tenths)
        };
        let (small, large) = (rings(2.0), rings(25.0));
        assert!(small.0 > 0.01 && large.0 > 0.01, "{small:?} {large:?}");
        assert!((3..20).contains(&small.1), "{} tenths of a second in a small room", small.1);
        assert!(large.1 > small.1 * 2 && large.1 < 100, "{} tenths in a hall", large.1);
    }

    #[test]
    fn a_room_rings_on_at_another_rate() {
        let mixer = AudioMixer::new(RATE);
        mixer.set_room(25.0);
        let voice = mixer.play_with(Some(&tone(400.0, 0.5)), PlayOptions { looping: true, ..PlayOptions::default() });
        let near = VoiceSpace { muffled: 0.0, echo: 0.5 };
        mixer.set_space(voice, near);
        mixer.render_frames(RATE as usize / 10);
        mixer.set_sample_rate(44_100);
        mixer.set_space(voice, near);
        mixer.render_frames(4_410);
        mixer.stop(voice, 0.0);
        // It is made for the new rate once, and what is in it stays there from block to block.
        let tails: Vec<_> = (0..4).map(|_| loudness(&mixer.render_frames(4_410))).collect();
        assert!(tails.iter().all(|tail| *tail > 0.002), "{tails:?}");
    }

    #[test]
    fn without_a_room_nothing_rings() {
        let mixer = AudioMixer::new(RATE);
        mixer.play_with(Some(&tone(400.0, 0.1)), PlayOptions::default());
        mixer.render_frames(RATE as usize / 5);
        assert!(!mixer.mix(&mut [0.0; 64]));
        assert!(Space::default().is_plain());
        let mut odd = Space::default();
        odd.set(VoiceSpace { muffled: f32::NAN, echo: f32::INFINITY });
        assert!(odd.is_plain());
    }
}
