//! The sound of the [`Weather`](crate::nature::Weather): one loop of wind and four of rain, on soft ground, on hard ground, on tin
//! and on water. How loud each of them is follows from the wind at the ear and from what the rain falls on around it. Under a roof
//! and behind walls all of it is duller.
//!
//! The loops are worked out from noise once, on a thread of their own and only when they are first needed, so a game has them
//! without a file. A scene without weather does nothing here.

mod thunder;

use std::f32::consts::TAU;
use std::sync::{Arc, OnceLock};

use glam::{Affine3, Vec3};
use horizon_audio::{AudioBus, AudioMixer, PlayOptions, Sound, SoundHandle, VoiceSpace};

use crate::components3d::made_of;
use crate::nature::{SurfaceType, Waters, WeatherNow, chance};
use crate::physics3d::{Filter, Physics3D};
use crate::render3d::PageJobs;
use crate::render3d::trial::SOUND_WALLS;
use crate::scene::{EntityId, World};
use crate::sound3d::Walls;

/// The loops, in the order of [`LOOPS`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Of {
    Wind,
    Soft,
    Hard,
    Tin,
    Water,
}
const ALL: [Of; 5] = [Of::Wind, Of::Soft, Of::Hard, Of::Tin, Of::Water];
/// The same for all scenes, some 3 MB together once all of them have been heard.
static LOOPS: [OnceLock<Sound>; ALL.len()] = [const { OnceLock::new() }; ALL.len()];

/// Where the rain is listened to: right above, and metres away in a ring near by and in one farther out, four ways each.
const PLACES: usize = 9;
const RINGS: [f32; 2] = [3.0, 9.0];
/// Metres above the ear from which it is looked for what the rain falls on, and how far down.
const ABOVE: f32 = 40.0;
const DOWN: f32 = 90.0;
/// Metres at which a place is half as loud.
const HALF: f32 = 6.0;
/// How much of the rain on a roof stays above it, of a tin one, which drums, and of any other.
const THROUGH_TIN: f32 = 0.3;
const THROUGH_ROOF: f32 = 0.8;
/// The part of its volume that a wall takes from the weather, beside the high tones.
const TAKEN: f32 = 0.6;
/// Seconds over which it gets louder or quieter.
const GLIDE: f32 = 0.4;
/// Below this volume nothing is played.
const SILENT: f32 = 0.004;

/// What is known of a place.
#[derive(Clone, Copy, Debug)]
struct Place {
    on: Of,
    weight: f32,
    /// How much of it walls and roofs keep from the ear, from 0 to 1.
    hidden: f32,
}

impl Default for Place {
    /// An open field.
    fn default() -> Self {
        Self { on: Of::Soft, weight: 1.0, hidden: 0.0 }
    }
}

/// Where the ear is, and what is known of the world around it.
struct Ear<'a> {
    world: &'a World,
    walls: Option<Walls<'a>>,
    at: Vec3,
}

impl Ear<'_> {
    fn look(&self, number: usize) -> Place {
        let away = match number.checked_sub(1) {
            None => Vec3::ZERO,
            Some(at) => {
                let (ring, way) = (at / 4, at % 4);
                let turn = (way as f32 + 0.5 * ring as f32) * TAU / 4.0;
                Vec3::new(turn.cos(), 0.0, turn.sin()) * RINGS[ring]
            }
        };
        let (Some(walls), Some(physics)) = (&self.walls, self.world.resources.get::<Physics3D>()) else { return Place::default() };
        let above = self.at + away + Vec3::Y * ABOVE;
        let hit = physics.raycast(above, Vec3::NEG_Y, DOWN, Filter { exclude: walls.listener(), ..Default::default() });
        let ground = hit.as_ref().map(|hit| hit.point);
        // A lake counts from its ground up, and a bridge over it keeps the rain off.
        let lies = ground.unwrap_or(self.at + away);
        let water = self.world.resources.get::<Waters>().and_then(|waters| waters.surface(lies)).filter(|level| *level > lies.y);
        let (on, at) = match (&hit, water) {
            (_, Some(level)) => (Of::Water, lies.with_y(level)),
            (Some(hit), None) => (on(made_of(self.world, hit.entity, Some(hit.point))), hit.point),
            // It falls past the edge of the world.
            (None, None) => return Place { weight: 0.0, ..Default::default() },
        };
        let to = at + Vec3::Y * 0.3 - self.at;
        let far = to.length() / HALF;
        let weight = if number == 0 { 2.0 } else { 1.0 } / (1.0 + far * far);
        let hidden = if !SOUND_WALLS.on() {
            0.0
        } else if to.y > 1.0 {
            // A roof is heard from below, through itself.
            if on == Of::Tin { THROUGH_TIN } else { THROUGH_ROOF }
        } else {
            let way = to.length() - 0.2;
            f32::from(u8::from(way > 0.0 && walls.first(self.at, to.normalize_or_zero(), way).is_some()))
        };
        Place { on, weight, hidden }
    }
}

fn on(kind: SurfaceType) -> Of {
    match kind {
        SurfaceType::Metal => Of::Tin,
        SurfaceType::Sand | SurfaceType::Earth | SurfaceType::Mud | SurfaceType::Grass | SurfaceType::Cloth | SurfaceType::Snow | SurfaceType::Flesh => Of::Soft,
        _ => Of::Hard,
    }
}

/// How loud and how dull something is heard.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Heard {
    volume: f32,
    muffled: f32,
}

/// The four of the rain in the order of [`ALL`], for one that is as loud as this. Rain on two grounds is as loud as rain on one:
/// the powers of noises add up and not their volumes.
fn rain_on(places: &[Place; PLACES], loud: f32) -> [Heard; ALL.len()] {
    let all: f32 = places.iter().map(|place| place.weight).sum();
    ALL.map(|kind| {
        let of_it = || places.iter().filter(|place| place.on == kind && place.weight > 0.0);
        let weight: f32 = of_it().map(|place| place.weight).sum();
        if weight <= 0.0 || loud <= 0.0 {
            return Heard::default();
        }
        let muffled = of_it().map(|place| place.weight * place.hidden).sum::<f32>() / weight;
        Heard { volume: loud * (weight / all).sqrt() * (1.0 - TAKEN * muffled), muffled }
    })
}

/// Of one scene.
#[derive(Default)]
pub(crate) struct WeatherSound {
    thunder: thunder::Thunder,
    places: [Place; PLACES],
    next: usize,
    known: bool,
    voices: [Option<SoundHandle>; ALL.len()],
    heard: [Heard; ALL.len()],
    told: [Heard; ALL.len()],
    /// How fast the wind is played.
    pitch: f32,
    asked: [bool; ALL.len()],
    jobs: Option<Arc<dyn PageJobs>>,
    mixer: Option<Arc<AudioMixer>>,
    /// When the last frame was, in seconds.
    last: f64,
}

impl Drop for WeatherSound {
    fn drop(&mut self) {
        self.hush();
    }
}

impl WeatherSound {
    /// `now` is in seconds.
    pub fn update(&mut self, world: &World, (listener, ears): (EntityId, Affine3), mixer: &Arc<AudioMixer>, now: f64) {
        let seconds = (now - std::mem::replace(&mut self.last, now)).clamp(0.0, 1.0) as f32;
        let Some(weather) = world.resources.get::<WeatherNow>() else {
            self.hush();
            return;
        };
        let at = Vec3::from(ears.translation);
        let (rain, air) = (weather.outside().rain, weather.wind_at(at).length());
        let volume = weather.volume().clamp(0.0, 1.0);
        let blows = ((air - 1.0) / 17.0).clamp(0.0, 1.3).powf(1.4);
        if volume * rain.max(blows) <= 0.0 && self.voices.iter().all(Option::is_none) && weather.lightning().is_empty() {
            self.known = false;
            return;
        }
        self.mixer.get_or_insert_with(|| mixer.clone());
        let ear = Ear { world, walls: Walls::new(world, listener), at };
        for _ in 0..if self.known { 1 } else { PLACES } {
            self.places[self.next] = ear.look(self.next);
            self.next = (self.next + 1) % PLACES;
        }
        // A drizzle is a third as loud as a cloudburst.
        let mut goal = rain_on(&self.places, if rain > 0.0 { volume * (0.25 + 0.75 * rain) * (rain * 20.0).min(1.0) } else { 0.0 });
        let all: f32 = self.places.iter().map(|place| place.weight).sum();
        let muffled = self.places.iter().map(|place| place.weight * place.hidden).sum::<f32>() / all.max(1.0e-6);
        goal[Of::Wind as usize] = Heard { volume: volume * blows.min(1.0) * (1.0 - TAKEN * muffled), muffled };
        let Self { thunder, jobs, .. } = self;
        thunder.update(weather.lightning(), weather.outside().seconds, &ears, (volume, muffled), mixer, || workers(jobs));
        // Under everything a gust makes the wind higher and not only louder.
        self.pitch = 0.8 + 0.5 * (air / 20.0).min(1.0);
        let part = if self.known { (seconds / GLIDE).min(1.0) } else { 1.0 };
        self.known = true;
        for (kind, goal) in ALL.into_iter().zip(goal) {
            self.go(kind, goal, part);
        }
    }

    fn go(&mut self, kind: Of, goal: Heard, part: f32) {
        let at = kind as usize;
        let heard = &mut self.heard[at];
        heard.volume += (goal.volume - heard.volume) * part;
        // What was silent begins as it is, and what gets silent stays as dull as it was.
        if goal.volume > 0.0 {
            heard.muffled = if self.voices[at].is_none() { goal.muffled } else { heard.muffled + (goal.muffled - heard.muffled) * part };
        }
        let heard = *heard;
        let Some(mixer) = self.mixer.clone() else { return };
        if heard.volume.max(goal.volume) < SILENT {
            if let Some(voice) = self.voices[at].take() {
                mixer.stop(voice, GLIDE);
            }
            return;
        }
        let Some(sound) = LOOPS[at].get() else {
            self.make(kind);
            return;
        };
        let space = VoiceSpace { muffled: heard.muffled, echo: 0.0 };
        let pitch = if kind == Of::Wind { self.pitch } else { 1.0 };
        let Some(voice) = self.voices[at].filter(|voice| mixer.is_playing(*voice)) else {
            // Somewhere in the loop, so that two scenes and two showers don't begin alike.
            let start_seconds = sound.duration() * chance(self.last.to_bits() ^ at as u64) as f32;
            let options = PlayOptions {
                bus: AudioBus::Effects,
                volume: heard.volume,
                pitch,
                looping: true,
                fade_in: GLIDE,
                start_seconds,
                ..Default::default()
            };
            let voice = mixer.play_with(Some(sound), options);
            mixer.set_space(voice, space);
            (self.voices[at], self.told[at]) = (Some(voice), heard);
            return;
        };
        let told = self.told[at];
        if (told.volume - heard.volume).abs() > 0.002 {
            mixer.set_volume(voice, heard.volume);
            self.told[at].volume = heard.volume;
        }
        if (told.muffled - heard.muffled).abs() > 0.005 {
            mixer.set_space(voice, space);
            self.told[at].muffled = heard.muffled;
        }
        if kind == Of::Wind {
            mixer.set_pitch(voice, pitch);
        }
    }

    /// Has a loop worked out. It takes some hundredths of a second.
    fn make(&mut self, kind: Of) {
        if std::mem::replace(&mut self.asked[kind as usize], true) {
            return;
        }
        workers(&mut self.jobs).start(Box::new(move || _ = LOOPS[kind as usize].get_or_init(|| made(kind))));
    }

    /// Ends all of it.
    fn hush(&mut self) {
        if let Some(mixer) = &self.mixer {
            self.voices.iter_mut().filter_map(Option::take).for_each(|voice| mixer.stop(voice, GLIDE));
            self.thunder.hush(mixer);
        }
        (self.heard, self.known) = Default::default();
    }
}

/// The thread that works the sounds out.
fn workers(jobs: &mut Option<Arc<dyn PageJobs>>) -> Arc<dyn PageJobs> {
    let made = jobs.get_or_insert_with(|| {
        #[cfg(target_arch = "wasm32")]
        return Arc::new(crate::render3d::InlineJobs);
        #[cfg(not(target_arch = "wasm32"))]
        Arc::new(crate::core::threading::WorkScheduler::new(1))
    });
    made.clone()
}

/// The loops and the thunder that are there by now.
pub(crate) fn decoded<'a>() -> impl Iterator<Item = &'a Sound> {
    LOOPS.iter().filter_map(OnceLock::get).chain(thunder::sounds())
}

/// Frames in a second of a loop. Nothing of rain is missed above 12 kHz, and nothing of wind above 6.
const RATE: u32 = 24_000;
const WIND_RATE: u32 = 12_000;

/// Works out a loop. Everything in it goes round: a drop that falls at the end is heard on at the beginning, and the filters have
/// already gone through the noise once, so the end fits the beginning.
fn made(kind: Of) -> Sound {
    // No two are as long, so what they play together doesn't come back soon.
    let (name, seconds, rate) = match kind {
        Of::Wind => ("wind", 17.0, WIND_RATE),
        Of::Soft => ("rain on soft ground", 5.3, RATE),
        Of::Hard => ("rain on hard ground", 6.1, RATE),
        Of::Tin => ("rain on tin", 7.0, RATE),
        Of::Water => ("rain on water", 5.7, RATE),
    };
    let mut tape = Tape { sides: [const { Vec::new() }; 2], rate: rate as f32, seed: (kind as u64) << 32 };
    tape.sides.iter_mut().for_each(|side| side.resize((seconds * rate as f32) as usize, 0.0));
    match kind {
        Of::Wind => {
            tape.gale();
            tape.hiss(30.0, 140.0, 4.0);
        }
        Of::Soft => {
            tape.hiss(500.0, 3_200.0, 1.0);
            tape.drops(500.0, [250.0, 700.0], 0.006, 0.0, 0.5);
        }
        Of::Hard => {
            tape.hiss(1_400.0, 9_000.0, 1.0);
            tape.drops(700.0, [1_800.0, 6_500.0], 0.003, 0.0, 0.9);
        }
        Of::Tin => {
            tape.hiss(900.0, 6_000.0, 0.5);
            tape.drops(260.0, [650.0, 3_400.0], 0.045, 0.0, 0.7);
        }
        Of::Water => {
            tape.hiss(700.0, 5_500.0, 0.6);
            // The bubble that a drop leaves gets smaller, and its tone higher.
            tape.drops(320.0, [900.0, 2_600.0], 0.018, 0.6, 0.6);
        }
    }
    let levels = tape.levels();
    // An odd number of samples is what it can refuse, and there are two sides.
    Sound::from_levels(&levels, rate, name).expect("a loop has a left and a right side")
}

struct Tape {
    sides: [Vec<f32>; 2],
    rate: f32,
    seed: u64,
}

impl Tape {
    /// From 0 to 1.
    fn any(&mut self) -> f32 {
        self.seed += 1;
        chance(self.seed) as f32
    }

    /// Noise between two heights of tone in Hz. What is higher goes out twice, or wind and soft ground hiss.
    fn hiss(&mut self, low: f32, high: f32, loud: f32) {
        let [low, high] = [low, high].map(|hz| 1.0 - (-TAU * hz / self.rate).exp());
        for side in 0..2 {
            let noise: Vec<f32> = (0..self.sides[side].len()).map(|_| self.any() * 2.0 - 1.0).collect();
            let (mut first, mut fast, mut slow) = (0.0, 0.0, 0.0);
            for round in 0..2 {
                for (at, noise) in noise.iter().enumerate() {
                    first += (noise - first) * high;
                    fast += (first - fast) * high;
                    slow += (fast - slow) * low;
                    if round == 1 {
                        self.sides[side][at] += (fast - slow) * loud;
                    }
                }
            }
        }
    }

    /// Air that howls around corners: noise through a filter whose tone wanders, a whole number of times in a loop.
    fn gale(&mut self) {
        for (side, shift) in [(0, 0.0), (1, 0.7)] {
            let noise: Vec<f32> = (0..self.sides[side].len()).map(|_| self.any() * 2.0 - 1.0).collect();
            let step = TAU / noise.len() as f32;
            let (mut low, mut band) = (0.0, 0.0);
            for round in 0..2 {
                for (at, noise) in noise.iter().enumerate() {
                    let turn = at as f32 * step;
                    let hz = 340.0 * (1.0 + 0.3 * (turn * 3.0 + shift).sin() + 0.2 * (turn * 7.0 + 1.0).sin());
                    let tune = 2.0 * (std::f32::consts::PI * hz / self.rate).sin();
                    low += tune * band;
                    band += tune * (noise - low - 0.35 * band);
                    if round == 1 {
                        self.sides[side][at] += band * (0.7 + 0.2 * (turn * 5.0 + shift).sin() + 0.1 * (turn * 11.0).sin());
                    }
                }
            }
        }
    }

    /// Single drops, so many in a second, with a tone between these two that dies away over `fades` seconds and gets higher by
    /// `rises` meanwhile. Few of them are loud.
    fn drops(&mut self, many: f32, tone: [f32; 2], fades: f32, rises: f32, loud: f32) {
        let frames = self.sides[0].len();
        for _ in 0..(many * frames as f32 / self.rate) as usize {
            let start = (self.any() * frames as f32) as usize;
            let step = TAU * tone[0] * (tone[1] / tone[0]).powf(self.any()) / self.rate;
            let fade = fades * self.rate * (0.5 + self.any());
            let (size, side) = (self.any(), self.any());
            let loud = loud * size * size * size;
            for at in 0..(fade * 6.0) as usize {
                let part = at as f32 / fade;
                let level = (at as f32 * step * (1.0 + 0.5 * rises * part)).sin() * (-part).exp() * loud;
                let place = (start + at) % frames;
                self.sides[0][place] += level * (1.0 - side).sqrt();
                self.sides[1][place] += level * side.sqrt();
            }
        }
    }

    /// Both sides one after the other in each frame, all loops as loud as each other. The few highest points are rounded off.
    fn levels(self) -> Vec<f32> {
        let all = || self.sides.iter().flatten();
        let power = all().map(|level| level * level).sum::<f32>() / all().count().max(1) as f32;
        let loud = 0.16 / power.sqrt().max(1.0e-6);
        let [left, right] = &self.sides;
        left.iter().zip(right).flat_map(|(left, right)| [left, right]).map(|level| (level * loud).tanh()).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::nature::{Water3D, Weather};
    use crate::physics3d::Collider3D;
    use crate::scene::{Spatial, Transform3D};

    #[test]
    fn the_loops_have_no_seam_and_sound_different() {
        let mut crossings = vec![];
        for kind in ALL {
            let sound = made(kind);
            let samples = sound.samples();
            let left: Vec<f32> = samples.iter().step_by(2).map(|sample| f32::from(*sample) * Sound::SCALE).collect();
            let power = (left.iter().map(|level| level * level).sum::<f32>() / left.len() as f32).sqrt();
            assert!((0.08..0.25).contains(&power), "{kind:?} is as loud as {power}");
            // From the end to the beginning is no larger a step than anywhere else.
            let largest = left.windows(2).map(|pair| (pair[1] - pair[0]).abs()).fold(0.0, f32::max);
            let seam = (left[0] - left[left.len() - 1]).abs();
            assert!(seam <= largest, "{kind:?} steps by {seam} where it begins again, and by {largest} at most elsewhere");
            let across = left.windows(2).filter(|pair| (pair[0] < 0.0) != (pair[1] < 0.0)).count();
            crossings.push(across as f32 / sound.duration());
        }
        let of = |kind: Of| crossings[kind as usize];
        assert!(of(Of::Wind) < 0.5 * of(Of::Soft) && of(Of::Soft) < 0.7 * of(Of::Hard), "{crossings:?}");
    }

    fn block(world: &mut World, at: Vec3, size: Vec3, made_of: SurfaceType) {
        let id = world.spawn("");
        world.set_spatial(id, Spatial::D3(Transform3D { position: at, ..Default::default() }));
        world.add(id, Collider3D { size, surface: made_of, ..Default::default() });
    }

    fn settle(world: &mut World) {
        let mut physics = world.resources.remove::<Physics3D>().unwrap_or_default();
        physics.sync(world);
        world.resources.insert(physics);
    }

    /// A field of earth with an ear 1.6 m above it.
    fn field() -> (World, EntityId, Affine3) {
        let mut world = World::new();
        let ears = world.spawn("");
        block(&mut world, Vec3::new(0.0, -0.5, 0.0), Vec3::new(100.0, 1.0, 100.0), SurfaceType::Earth);
        settle(&mut world);
        (world, ears, Affine3::from_translation(Vec3::Y * 1.6))
    }

    fn rain(world: &World, ears: EntityId, at: Vec3) -> [Heard; ALL.len()] {
        let ear = Ear { world, walls: Walls::new(world, ears), at };
        rain_on(&std::array::from_fn(|number| ear.look(number)), 1.0)
    }

    #[test]
    fn rain_sounds_like_what_it_falls_on() {
        let (mut world, ears, at) = field();
        let at = Vec3::from(at.translation);
        let open = rain(&world, ears, at);
        assert_eq!(open[Of::Soft as usize], Heard { volume: 1.0, muffled: 0.0 });
        assert!([Of::Hard, Of::Tin, Of::Water].iter().all(|kind| open[*kind as usize].volume == 0.0), "{open:?}");

        // A tin roof over the head drums, and the rain on the earth around it is still heard past its edge.
        block(&mut world, Vec3::new(0.0, 3.0, 0.0), Vec3::new(4.0, 0.1, 4.0), SurfaceType::Metal);
        settle(&mut world);
        let roof = rain(&world, ears, at);
        let [soft, tin] = [Of::Soft, Of::Tin].map(|kind| roof[kind as usize]);
        assert!(tin.volume > 0.4 && (tin.muffled - THROUGH_TIN).abs() < 1.0e-5, "{roof:?}");
        assert!(soft.volume > 0.3 && soft.volume < 1.0 && soft.muffled == 0.0, "{roof:?}");

        // With walls around it all of what is outside comes through them.
        for (x, z) in [(2.0, 0.0), (-2.0, 0.0), (0.0, 2.0), (0.0, -2.0)] {
            let size = if x == 0.0 { Vec3::new(4.2, 3.0, 0.1) } else { Vec3::new(0.1, 3.0, 4.2) };
            block(&mut world, Vec3::new(x, 1.5, z), size, SurfaceType::Wood);
        }
        settle(&mut world);
        let hut = rain(&world, ears, at)[Of::Soft as usize];
        assert!(hut.muffled == 1.0 && hut.volume < 0.5 * soft.volume, "{hut:?} in the hut, {soft:?} below the roof");
    }

    #[test]
    fn rain_on_a_lake_is_rain_on_water() {
        let (mut world, ears, at) = field();
        let lake = world.spawn("");
        world.set_spatial(lake, Spatial::D3(Transform3D { position: Vec3::Y * 0.5, ..Default::default() }));
        world.add(lake, Water3D { size: Vec3::new(60.0, 1.0, 60.0), ..Default::default() });
        let mut waters = Waters::default();
        waters.settle(&world, &[lake], None);
        world.resources.insert(waters);
        let heard = rain(&world, ears, at.translation.into());
        assert!(heard[Of::Water as usize].volume == 1.0 && heard[Of::Soft as usize].volume == 0.0, "{heard:?}");
    }

    #[test]
    fn it_begins_and_ends_with_the_weather() {
        ALL.into_iter().for_each(|kind| _ = LOOPS[kind as usize].get_or_init(|| made(kind)));
        let (mut world, ears, at) = field();
        let mixer = Arc::new(AudioMixer::new(48_000));
        let mut sound = WeatherSound::default();
        let mut now = 0.0;
        let mut go = |world: &World, frames: usize| {
            for _ in 0..frames {
                now += 0.1;
                sound.update(world, (ears, at), &mixer, now);
                mixer.render_frames(4_800);
            }
            let out = mixer.render_frames(4_800);
            (mixer.playing(), (out.iter().map(|level| level * level).sum::<f32>() / out.len() as f32).sqrt())
        };
        assert_eq!(go(&world, 5), (0, 0.0));
        let show = |world: &mut World, weather: Weather| world.resources.insert(WeatherNow::settled(&weather, 0.0));
        show(&mut world, Weather { rain: 1.0, ..Default::default() });
        let (voices, loud) = go(&world, 20);
        assert!(voices == 1 && loud > 0.05, "{voices} voices, {loud}");
        show(&mut world, Weather { rain: 0.1, ..Default::default() });
        let (_, drizzle) = go(&world, 20);
        assert!(drizzle > 0.01 && drizzle < 0.6 * loud, "{drizzle} after {loud}");
        show(&mut world, Weather { rain: 1.0, wind: 1.0, ..Default::default() });
        assert_eq!(go(&world, 20).0, 2);
        // A game with sounds of its own.
        show(&mut world, Weather { rain: 1.0, wind: 1.0, volume: 0.0, ..Default::default() });
        assert_eq!(go(&world, 40), (0, 0.0));
        show(&mut world, Weather { wind: 1.0, ..Default::default() });
        assert_eq!(go(&world, 20).0, 1);
        world.resources.remove::<WeatherNow>();
        assert_eq!(go(&world, 20), (0, 0.0));
    }
}
