//! Thunder. It is heard when its way through the air is over, near by as a crack and from far away as a low roll. Both are worked
//! out from noise like the loops, once and when the first lightning strikes.

use std::collections::VecDeque;
use std::sync::OnceLock;

use super::*;
use crate::nature::{Lightning, chance};

const CRACK: usize = 0;
const ROLL: usize = 1;
static CLAPS: [OnceLock<Sound>; 2] = [const { OnceLock::new() }; 2];

/// Metres at which nothing of the crack is left, and at which the roll is half as loud.
const CRACKS: f32 = 1_300.0;
const ROLLS: f32 = 1_600.0;
/// Metres at which the air has taken the high tones.
const DULL: f32 = 4_000.0;
/// Seconds of the weather that may pass between two frames. After more the game was somewhere else in time.
const GAP: f64 = 2.0;
/// Seconds that are heard after all when nobody knows what was heard before, because lightning right beside the ear has no way to go.
const JUST_NOW: f64 = 0.1;

/// The thunder of one scene.
#[derive(Default)]
pub(super) struct Thunder {
    /// The seconds of the weather up to which all of it was heard.
    heard: Option<f64>,
    asked: bool,
    voices: VecDeque<SoundHandle>,
}

/// How a strike sounds this far away: how loud its two parts are, and how dull.
fn parts(away: f32) -> ([f32; 2], f32) {
    let near = (1.0 - away / CRACKS).max(0.0);
    ([near * near, 1.0 / (1.0 + away / ROLLS)], (away / DULL).min(0.8))
}

impl Thunder {
    /// `volume` is that of the weather, and `muffled` what walls and roofs keep from the ear.
    pub fn update(&mut self, lightning: &Lightning, now: f64, ears: &Affine3, (volume, muffled): (f32, f32), mixer: &AudioMixer, jobs: impl FnOnce() -> Arc<dyn PageJobs>) {
        if lightning.strikes().next().is_none() {
            self.heard = Some(now);
            return;
        }
        let from = self.heard.filter(|from| (0.0..GAP).contains(&(now - from))).unwrap_or(now - JUST_NOW);
        let Some(sounds) = CLAPS[CRACK].get().zip(CLAPS[ROLL].get()) else {
            // What should have been heard until they are there comes a moment later.
            self.heard = Some(from);
            if !std::mem::replace(&mut self.asked, true) {
                jobs().start(Box::new(prepare));
            }
            return;
        };
        self.heard = Some(now);
        for strike in lightning.strikes() {
            let way = strike.ground.seen_from(ears.translation.into()) - Vec3::from(ears.translation);
            let away = strike.away(ears.translation.into());
            let at = strike.heard(away);
            if at <= from || at > now {
                continue;
            }
            let (loud, dull) = parts(away);
            // To the side it comes from, and never from one ear alone.
            let pan = way.normalize_or_zero().dot(ears.matrix3.x_axis.into()) * 0.6;
            let pitch = 0.85 + 0.3 * chance(strike.number) as f32;
            for (sound, loud) in [sounds.0, sounds.1].into_iter().zip(loud) {
                let volume = volume * loud * (1.0 - TAKEN * muffled);
                if volume < SILENT {
                    continue;
                }
                let voice = mixer.play_with(Some(sound), PlayOptions { bus: AudioBus::Effects, volume, pitch, pan, ..Default::default() });
                mixer.set_space(voice, VoiceSpace { muffled: muffled.max(dull), echo: 0.0 });
                self.voices.push_back(voice);
            }
            while self.voices.len() > 8 {
                self.voices.pop_front();
            }
        }
    }

    /// The scene has ended.
    pub fn hush(&mut self, mixer: &AudioMixer) {
        self.voices.drain(..).for_each(|voice| mixer.stop(voice, GLIDE));
        self.heard = None;
    }
}

pub(super) fn sounds<'a>() -> impl Iterator<Item = &'a Sound> {
    CLAPS.iter().filter_map(OnceLock::get)
}

pub(super) fn prepare() {
    for (at, sound) in CLAPS.iter().enumerate() {
        sound.get_or_init(|| made(at));
    }
}

fn made(which: usize) -> Sound {
    let (name, seconds, rate) = if which == CRACK { ("thunder near by", 3.0, RATE) } else { ("thunder", 10.0, WIND_RATE) };
    let mut tape = Tape { sides: [const { Vec::new() }; 2], rate: rate as f32, seed: (7 + which as u64) << 32 };
    tape.sides.iter_mut().for_each(|side| side.resize((seconds * rate as f32) as usize, 0.0));
    if which == CRACK {
        tape.hiss(180.0, 5_000.0, 1.0);
        // It tears first, piece by piece of the bolt.
        tape.claps(9, 0.45, 0.002, 0.07);
    } else {
        tape.hiss(22.0, 130.0, 1.0);
        tape.claps(16, 5.5, 0.03, 0.75);
    }
    let levels = tape.levels();
    Sound::from_levels(&levels, rate, name).expect("thunder has a left and a right side")
}

impl Tape {
    /// Makes single claps out of the noise that is there: the first and loudest one at once, and the others over so many seconds,
    /// weaker the later they come. Each rises within `rises` seconds and is down to a third after `fades`.
    fn claps(&mut self, many: usize, seconds: f32, rises: f32, fades: f32) {
        let frames = self.sides[0].len();
        for side in 0..2 {
            let mut loud = vec![0.0_f32; frames];
            for clap in 0..many {
                // The sides differ a little, so that it is wide.
                let (when, size) = if clap == 0 { (0.01 * side as f32, 1.0) } else { (self.any() * seconds, 0.3 + 0.6 * self.any()) };
                let size = size * (1.0 - 0.8 * when / (seconds + 1.0));
                let first = (when * self.rate) as usize;
                let keeps = (-1.0 / (fades * (0.6 + 0.8 * self.any()) * self.rate)).exp();
                let (mut left, up) = (size, 1.0 / (rises * self.rate).max(1.0));
                for (at, loud) in loud.iter_mut().skip(first).enumerate() {
                    *loud += left * (at as f32 * up).min(1.0);
                    left *= keeps;
                }
            }
            let end = (0.5 * self.rate) as usize;
            for (at, (level, loud)) in self.sides[side].iter_mut().zip(loud).enumerate() {
                *level *= loud * ((frames - at) as f32 / end as f32).min(1.0);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::nature::{Weather, WeatherNow};
    use crate::scene::World;

    fn loud(levels: &[f32]) -> f32 {
        (levels.iter().map(|level| level * level).sum::<f32>() / levels.len().max(1) as f32).sqrt()
    }

    #[test]
    fn it_begins_loud_and_dies_away_without_a_step() {
        for which in [CRACK, ROLL] {
            let sound = made(which);
            let levels: Vec<f32> = (0..sound.frames() * 2).map(|at| sound.level(at)).collect();
            let part = levels.len() / 8;
            let [begin, end] = [&levels[..part], &levels[levels.len() - part..]].map(loud);
            assert!(begin > 0.05 && begin > 4.0 * end, "{which}: {begin} at first and {end} at last");
            assert!(levels[levels.len() - 8..].iter().all(|level| level.abs() < 0.001));
        }
    }

    #[test]
    fn it_is_heard_after_its_way_and_only_once() {
        prepare();
        let mixer = AudioMixer::new(48_000);
        let mut world = World::new();
        let sky = world.spawn("Sky");
        world.add(sky, Weather::default());
        world.fixed_update(1.0 / 60.0);
        // Two seconds away, to the right.
        crate::nature::strike(&mut world, Some(Vec3::new(686.0, 0.0, 0.0))).unwrap();
        let mut thunder = Thunder::default();
        let mut began = None;
        for tick in 1..=240 {
            world.fixed_update(1.0 / 60.0);
            let now = world.resources.get::<WeatherNow>().unwrap();
            thunder.update(now.lightning(), now.outside().seconds, &Affine3::IDENTITY, (1.0, 0.0), &mixer, || unreachable!("they are there"));
            if mixer.playing() > 0 && began.is_none() {
                began = Some(tick);
            }
            mixer.render_frames(800);
        }
        assert!(began.is_some_and(|tick| (118..=123).contains(&tick)), "{began:?}");
        assert_eq!(thunder.voices.len(), 2, "a crack and a roll");
        thunder.hush(&mixer);
        mixer.render_frames(48_000);
        assert_eq!(mixer.playing(), 0);
    }

    #[test]
    fn far_thunder_is_dull_and_has_no_crack() {
        let (near, clear) = parts(200.0);
        let (far, dull) = parts(3_000.0);
        assert!(near[CRACK] > 0.6 && far[CRACK] == 0.0);
        assert!(near[ROLL] > 2.0 * far[ROLL] && far[ROLL] > 0.2 && dull > 5.0 * clear);
    }
}
