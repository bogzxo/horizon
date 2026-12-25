//! Where on the card each emitter has its particles, and how many are born in a frame. What becomes of them only the card
//! knows.

use std::collections::{HashMap, HashSet};
use std::ops::Range;

use bytemuck::{Pod, Zeroable};
use glam::{Affine3, Vec3};

use super::{Emitter, Lands};

/// Particles of a chunk, as `cs_particles_move` has invocations.
pub const CHUNK: u32 = 64;
/// Emitters in a frame, `MOST_EMITTERS` in shared.wgsl. With more the nearest ones win.
pub const MOST_EMITTERS: usize = 128;
/// Particles of all emitters together, 12 MB.
pub const MOST_PLACES: u32 = 262_144;
const FIRST_PLACES: u32 = 4_096;
/// Seconds after which nobody can say any more what happened to them, so an emitter starts anew.
const LOST: f64 = 2.0;
/// Metres in a frame from which on an emitter was put somewhere else and draws no line to there.
const JUMPED: f32 = 4.0;

/// `Emitter` in shared.wgsl.
#[repr(C)]
#[derive(Clone, Copy, Debug, Pod, Zeroable)]
pub struct GpuEmitter {
    place: [[f32; 4]; 3],
    before: [[f32; 4]; 3],
    pub first: u32,
    pub count: u32,
    pub start: u32,
    pub born: u32,
    pub seconds: f32,
    pub span: f32,
    life: f32,
    life_spread: f32,
    size: [f32; 3],
    shape: u32,
    direction: [f32; 3],
    narrow: f32,
    speed: f32,
    speed_spread: f32,
    drag: f32,
    turbulence: f32,
    pull: [f32; 3],
    swirls: f32,
    wind: [f32; 3],
    time: f32,
    start_size: f32,
    end_size: f32,
    size_spread: f32,
    stretch: f32,
    start_color: [f32; 4],
    end_color: [f32; 4],
    start_glow: f32,
    end_glow: f32,
    lit: f32,
    covers: f32,
    fade_in: f32,
    fade_out: f32,
    soft: f32,
    turn: f32,
    look: u32,
    lands: u32,
    bounce: f32,
    flags: u32,
    pub floor_first: u32,
    pub floor_side: u32,
    floor_cell: f32,
    pub material: u32,
    floor_low: [i32; 2],
    seed: u32,
    pub serial: u32,
}

const EMITTER_LOCAL: u32 = 1;
const EMITTER_OUTSIDE: u32 = 2;

fn rows(place: &Affine3) -> [[f32; 4]; 3] {
    let turned = place.matrix3.transpose();
    let t = place.translation;
    [turned.x_axis.extend(t.x), turned.y_axis.extend(t.y), turned.z_axis.extend(t.z)].map(Into::into)
}

impl GpuEmitter {
    fn new(from: &Emitter, before: &Affine3, wind: Vec3) -> Self {
        // What pulls and blows does so in the world, and the particles of a local one don't know the world.
        let turned = |v: Vec3| {
            if !from.local {
                return v;
            }
            let back = from.place.matrix3.inverse();
            if back.is_finite() { (back * v).normalize_or_zero() * v.length() } else { v }
        };
        let half = (from.spread.clamp(0.0, 360.0) * 0.5).to_radians();
        Self {
            place: rows(&from.place),
            before: rows(before),
            first: 0,
            count: 0,
            start: 0,
            born: 0,
            seconds: 0.0,
            span: 0.0,
            life: from.lifetime.max(0.01),
            life_spread: from.lifetime_spread.clamp(0.0, 1.0),
            size: from.size.into(),
            shape: from.shape as u32,
            direction: from.direction.try_normalize().unwrap_or(Vec3::Y).into(),
            narrow: half.cos(),
            speed: from.speed,
            speed_spread: from.speed_spread.clamp(0.0, 1.0),
            drag: from.drag.max(0.0),
            turbulence: from.turbulence.max(0.0),
            pull: turned(from.pull).into(),
            // A whole turn takes 2 pi.
            swirls: std::f32::consts::TAU / from.turbulence_size.max(0.05),
            wind: turned(wind * from.wind.clamp(0.0, 1.0)).into(),
            // The turning air may start again after an hour, and its steps stay fine until then.
            time: (from.time % 3600.0) as f32,
            start_size: from.start_size.max(0.0),
            end_size: from.end_size.max(0.0),
            size_spread: from.size_spread.clamp(0.0, 1.0),
            stretch: from.stretch.max(0.0),
            start_color: from.start_color,
            end_color: from.end_color,
            start_glow: from.start_glow.max(0.0),
            end_glow: from.end_glow.max(0.0),
            lit: from.lit.clamp(0.0, 1.0),
            covers: if from.additive { 0.0 } else { 1.0 },
            fade_in: from.fade_in.clamp(0.0, 1.0),
            fade_out: from.fade_out.clamp(0.0, 1.0),
            soft: from.softness.max(0.0),
            turn: from.turn.to_radians(),
            look: from.look as u32,
            lands: if from.floor.is_some() { from.lands } else { Lands::Passes } as u32,
            bounce: from.bounce.clamp(0.0, 1.0),
            flags: if from.local { EMITTER_LOCAL } else { 0 } | if from.outside { EMITTER_OUTSIDE } else { 0 },
            floor_first: 0,
            floor_side: 0,
            floor_cell: from.floor.as_ref().map_or(1.0, |floor| floor.cell),
            material: from.material.map_or(0xffff, |at| at.min(0xffff)),
            floor_low: from.floor.as_ref().map_or([0; 2], |floor| floor.low.into()),
            seed: from.seed,
            serial: 0,
        }
    }
}

/// What the card has to do before particles are moved.
#[derive(Debug, PartialEq)]
pub enum Task {
    /// A buffer with so many places takes the place of the old one, and these ranges of the old one go to these places of it.
    Grow(u32, Vec<(Range<u32>, u32)>),
    /// Nobody lives in these places any more.
    Clear(Range<u32>),
}

struct Kept {
    room: Range<u32>,
    /// Where the next one is born.
    next: u32,
    /// How many were born so far.
    serial: u32,
    /// Of the last frame.
    born: f64,
    time: f64,
    place: Affine3,
    /// When the last of them is gone.
    until: f64,
    seen: bool,
}

/// Emitters and the places that their particles have.
#[derive(Default)]
pub struct Pool {
    kept: HashMap<u64, Kept>,
    pub places: u32,
}

/// What a frame does.
#[derive(Default)]
pub struct Plan {
    pub tasks: Vec<Task>,
    pub emitters: Vec<GpuEmitter>,
    /// The emitter in `emitters`, and the first of its places in the chunk.
    pub chunks: Vec<[u32; 2]>,
    /// The emitters of the world in `emitters`.
    pub from: Vec<usize>,
}

/// The longest that one of them lives.
fn longest(from: &Emitter) -> f32 {
    from.lifetime.max(0.01) * (1.0 + from.lifetime_spread.clamp(0.0, 1.0))
}

/// Places that an emitter needs when `born` come at once.
fn wanted(from: &Emitter, born: u32) -> u32 {
    let steady = f64::from(from.rate.max(0.0)) * f64::from(longest(from)) * 1.05;
    // Two bursts can overlap.
    let all = steady.min(f64::from(MOST_PLACES)) as u32 + born.saturating_mul(2) + 1;
    all.next_power_of_two().min(from.maximum.max(1)).min(MOST_PLACES)
}

impl Pool {
    /// Nobody has any particles any more. The places in the buffer stay and are cleared when somebody gets them.
    pub fn forget(&mut self) {
        self.kept.clear();
    }

    /// Goes on by a frame. `eyes` are where the cameras are.
    pub fn plan(&mut self, emitters: &[Emitter], eyes: &[Vec3], wind: Vec3) -> Plan {
        let mut plan = Plan::default();
        // Those that are gone make room first.
        let there: HashSet<_> = emitters.iter().map(|from| from.id).collect();
        self.kept.retain(|id, _| there.contains(id));
        let order = crate::nearest::first(emitters.len(), MOST_EMITTERS, |at| {
            let from = &emitters[at];
            let far = crate::nearest::to_nearest(eyes, |eye| eye.distance(from.place.translation.into()));
            let has = self.kept.get(&from.id).is_some_and(|kept| !kept.room.is_empty());
            (if from.follows { 0.0 } else { far - from.size.max_element() }, has)
        });
        for kept in self.kept.values_mut() {
            kept.seen = false;
        }
        for number in order {
            let from = &emitters[number];
            if plan.emitters.len() == MOST_EMITTERS {
                break;
            }
            let fresh = !self.kept.contains_key(&from.id);
            let kept = self.kept.entry(from.id).or_insert_with(|| Kept {
                room: 0..0,
                next: 0,
                serial: 0,
                born: from.born,
                time: from.time,
                place: from.place,
                until: f64::MIN,
                seen: false,
            });
            if std::mem::replace(&mut kept.seen, true) {
                continue;
            }
            let gap = from.time - kept.time;
            let way = Vec3::from(from.place.translation).distance(kept.place.translation.into());
            let anew = fresh || !(-1.0e-6..=LOST).contains(&gap) || from.follows && way > from.size.max_element() * 0.5;
            let (born, span) = if anew {
                // As many as there would be if it had been watched all the time.
                let since = from.since.clamp(0.0, longest(from));
                let steady = f64::from(from.rate.max(0.0) * since);
                let thrown = if fresh { from.thrown } else { 0 };
                (steady as u32 + thrown, since)
            } else {
                // More than all places are born into places that are taken again at once.
                ((from.born.floor() - kept.born.floor()).clamp(0.0, 1.0e9) as u32, gap as f32)
            };
            let count = wanted(from, born);
            if (kept.room.len() as u32) < count.next_multiple_of(CHUNK) {
                let old = kept.room.clone();
                let has = self.find_room(from.id, count.next_multiple_of(CHUNK), &mut plan.tasks);
                let kept = self.kept.get_mut(&from.id).expect("it was there a line ago");
                kept.next = if has && !anew { old.len() as u32 } else { kept.next };
            }
            let kept = self.kept.get_mut(&from.id).expect("it was there a line ago");
            // With less than it wants it makes do, and one that wants fewer again keeps them, as the ring goes round all.
            let count = kept.room.len() as u32;
            if count == 0 {
                (kept.born, kept.time, kept.place) = (from.born, from.time, from.place);
                continue;
            }
            if anew && !fresh {
                plan.tasks.push(Task::Clear(kept.room.clone()));
            }
            let born = born.min(count);
            let before = if anew || way > JUMPED { from.place } else { kept.place };
            if born > 0 {
                kept.until = from.time + f64::from(longest(from));
            }
            if from.time <= kept.until {
                let at = plan.emitters.len() as u32;
                plan.emitters.push(GpuEmitter {
                    first: kept.room.start,
                    count,
                    start: kept.next % count,
                    born,
                    seconds: if anew { 0.0 } else { gap.max(0.0) as f32 },
                    span,
                    serial: kept.serial,
                    ..GpuEmitter::new(from, &before, wind)
                });
                plan.from.push(number);
                plan.chunks.extend((0..count.div_ceil(CHUNK)).map(|chunk| [at, chunk * CHUNK]));
            }
            kept.next = (kept.next % count + born) % count;
            kept.serial = kept.serial.wrapping_add(born);
            (kept.born, kept.time, kept.place) = (from.born, from.time, from.place);
        }
        // Those that got too far away give their places to others. What they have thrown is remembered, so no burst comes twice.
        for kept in self.kept.values_mut().filter(|kept| !kept.seen) {
            (kept.room, kept.next) = (0..0, 0);
        }
        plan
    }

    /// Gives an emitter `count` places in a row, with what it had in the first of them. `false` if there is no room for
    /// that many, and then it keeps what it has.
    fn find_room(&mut self, id: u64, count: u32, tasks: &mut Vec<Task>) -> bool {
        let mut taken: Vec<_> = self.kept.iter().filter(|(_, kept)| !kept.room.is_empty()).map(|(id, kept)| (*id, kept.room.clone())).collect();
        taken.sort_unstable_by_key(|(_, room)| room.start);
        let old = self.kept[&id].room.clone();
        // Behind one of the others, if it has nothing yet. What it had would have to be copied within the buffer, which can't be.
        if old.is_empty() {
            let mut from = 0;
            for room in taken.iter().map(|(_, room)| room.clone()).chain([self.places..self.places]) {
                if room.start - from >= count {
                    self.kept.get_mut(&id).expect("asked for by its owner").room = from..from + count;
                    tasks.push(Task::Clear(from..from + count));
                    return true;
                }
                from = room.end;
            }
        }
        let others: u32 = taken.iter().filter(|(other, _)| *other != id).map(|(_, room)| room.len() as u32).sum();
        if others + count > MOST_PLACES {
            return false;
        }
        let places = (others + count).max(FIRST_PLACES).next_power_of_two().max(self.places).min(MOST_PLACES);
        let mut moves = vec![];
        let mut next = 0;
        for (other, room) in &taken {
            let to = next;
            moves.push((room.clone(), to));
            let len = if *other == id { count } else { room.len() as u32 };
            self.kept.get_mut(other).expect("listed from it").room = to..to + len;
            next += len;
        }
        if old.is_empty() {
            self.kept.get_mut(&id).expect("asked for by its owner").room = next..next + count;
        }
        self.places = places;
        tasks.push(Task::Grow(places, moves));
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn emitter(id: u64, rate: f32, time: f64) -> Emitter {
        Emitter { id, rate, time, born: f64::from(rate) * time, since: time as f32, lifetime: 1.0, maximum: 100_000, ..Default::default() }
    }

    #[test]
    fn as_many_are_born_as_the_rate_says_whatever_the_frames() {
        for frames in [7.0, 60.0, 144.0] {
            let mut pool = Pool::default();
            let mut born = 0;
            for frame in 0..=(3.0 * frames) as u32 {
                let plan = pool.plan(&[emitter(1, 50.0, f64::from(frame) / frames)], &[], Vec3::ZERO);
                born += plan.emitters.iter().map(|e| e.born).sum::<u32>();
                if let [e] = plan.emitters[..] {
                    assert!(e.start < e.count && e.count >= 50);
                }
            }
            assert!((149..=150).contains(&born), "{born} at {frames} frames a second");
        }
    }

    /// Smoke that has been there for long is there in the first picture, and a pause adds nothing.
    #[test]
    fn one_that_is_seen_late_has_its_particles_already() {
        let mut pool = Pool::default();
        let warm = |time: f64| Emitter { since: f32::INFINITY, ..emitter(1, 40.0, time) };
        let first = pool.plan(&[warm(100.0)], &[], Vec3::ZERO);
        assert_eq!((first.emitters[0].born, first.emitters[0].span), (40, 1.0));
        let paused = pool.plan(&[warm(100.0)], &[], Vec3::ZERO);
        assert_eq!((paused.emitters[0].born, paused.emitters[0].seconds), (0, 0.0));
        // Somebody went back to an earlier moment.
        let back = pool.plan(&[warm(50.0)], &[], Vec3::ZERO);
        assert_eq!(back.emitters[0].born, 40);
        assert!(matches!(back.tasks[..], [Task::Clear(_)]));
    }

    /// The emitter of another scene may have the same number and the same time.
    #[test]
    fn another_scene_begins_without_the_particles_of_the_last_one() {
        let mut pool = Pool::default();
        for frame in 0..30 {
            pool.plan(&[emitter(1, 40.0, f64::from(frame) / 60.0)], &[], Vec3::ZERO);
        }
        pool.forget();
        let plan = pool.plan(&[emitter(1, 40.0, 0.5)], &[], Vec3::ZERO);
        assert!(matches!(plan.tasks[..], [Task::Clear(_)]), "{:?}", plan.tasks.len());
        assert_eq!(plan.emitters[0].serial, 0);
    }

    #[test]
    fn a_burst_is_over_when_the_last_of_it_is_gone() {
        let mut pool = Pool::default();
        let burst = |time: f64, thrown: u32| Emitter { born: thrown.into(), thrown, rate: 0.0, ..emitter(1, 0.0, time) };
        assert_eq!(pool.plan(&[burst(0.0, 30)], &[], Vec3::ZERO).emitters[0].born, 30);
        assert!(!pool.plan(&[burst(0.9, 30)], &[], Vec3::ZERO).chunks.is_empty());
        assert!(pool.plan(&[burst(1.1, 30)], &[], Vec3::ZERO).chunks.is_empty());
        assert_eq!(pool.plan(&[burst(1.2, 45)], &[], Vec3::ZERO).emitters[0].born, 15);
        assert!(pool.plan(&[], &[], Vec3::ZERO).emitters.is_empty() && pool.kept.is_empty());
    }

    /// Nobody gets places that somebody else has, whatever comes and goes.
    #[test]
    fn everybody_has_places_of_their_own() {
        let mut pool = Pool::default();
        let mut there = vec![1u64, 2, 3];
        for round in 0..200u64 {
            if round % 3 == 0 {
                there.push(round + 10);
            }
            if round % 5 == 0 {
                there.remove((round * 7) as usize % there.len());
            }
            let all: Vec<_> = there.iter().map(|id| emitter(*id, (*id * 37 % 900) as f32 + round as f32, round as f64 / 60.0)).collect();
            let places = pool.places;
            let plan = pool.plan(&all, &[], Vec3::ZERO);
            for task in &plan.tasks {
                if let Task::Grow(now, moves) = task {
                    assert!(*now >= places);
                    assert!(moves.windows(2).all(|pair| pair[0].1 + pair[0].0.len() as u32 <= pair[1].1), "{moves:?}");
                }
            }
            let mut rooms: Vec<_> = pool.kept.values().map(|kept| kept.room.clone()).filter(|room| !room.is_empty()).collect();
            rooms.sort_unstable_by_key(|room| room.start);
            assert!(rooms.windows(2).all(|pair| pair[0].end <= pair[1].start), "{rooms:?}");
            assert!(rooms.last().is_none_or(|room| room.end <= pool.places));
            assert!(plan.emitters.iter().all(|e| e.first % CHUNK == 0 && e.first + e.count <= pool.places));
        }
    }

    #[test]
    fn there_is_an_end_to_how_many_there_can_be() {
        let mut pool = Pool::default();
        let many: Vec<_> = (0..200).map(|id| Emitter { since: f32::INFINITY, ..emitter(id, 90_000.0, 1.0) }).collect();
        let plan = pool.plan(&many, &[], Vec3::ZERO);
        assert!(pool.places <= MOST_PLACES && plan.emitters.len() <= MOST_EMITTERS);
        assert!(plan.chunks.len() as u32 * CHUNK <= MOST_PLACES);
        let one = pool.plan(&[Emitter { maximum: 100, since: f32::INFINITY, ..emitter(900, 90_000.0, 1.0) }], &[], Vec3::ZERO);
        assert!(one.emitters[0].count <= 128);
    }

    /// Two hundred torches along a road, and whoever walks along it sees those around.
    #[test]
    fn of_too_many_the_nearest_are_there() {
        let mut pool = Pool::default();
        let torches = |time: f64| -> Vec<_> {
            let place = |id: u64| Affine3::from_translation((Vec3::X * id as f32 * 3.0).into());
            (0..200).map(|id| Emitter { place: place(id), ..emitter(id, 10.0, time) }).collect()
        };
        let mut seen = |time: f64, x: f32| {
            let mut from = pool.plan(&torches(time), &[Vec3::X * x], Vec3::ZERO).from;
            from.sort_unstable();
            from
        };
        assert_eq!(seen(1.0, 0.0), (0..128).collect::<Vec<_>>());
        assert_eq!(seen(1.1, 600.0), (72..200).collect::<Vec<_>>());
        assert_eq!(seen(1.2, 600.0).len(), MOST_EMITTERS);
        assert_eq!(seen(1.3, 0.0), (0..128).collect::<Vec<_>>());
        assert_eq!(pool.kept.values().filter(|kept| !kept.room.is_empty()).count(), MOST_EMITTERS);
    }
}
