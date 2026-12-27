//! What the falls of rivers throw up: drops where the water comes down, white spray around them, and a mist that drifts away. A river
//! has them by itself, so nobody puts an emitter at its foot.

use glam::{Affine3, Quat, Vec3};

use crate::core::Color;
use crate::nature::Fall;
use crate::render3d::particles::{Emitter, Look, Shape};
use crate::scene::EntityId;

/// Splashes have the ones above, and the emitters of a scene count from 1.
const FIRST_ID: u64 = u64::MAX - 4_000;
const IDS: u64 = 500;
/// The most falls that throw something at once. The nearest ones count.
const MOST: usize = 6;
const PULL: f32 = 9.81;

/// What there is at the foot of a fall.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    Drops,
    Spray,
    Mist,
}
const KINDS: [Kind; 3] = [Kind::Drops, Kind::Spray, Kind::Mist];

impl Kind {
    /// Metres up to which all of it is there, and from which on there is none, as it would be thinner than a pixel.
    fn seen(self) -> [f32; 2] {
        match self {
            Self::Drops => [25.0, 90.0],
            Self::Spray => [60.0, 180.0],
            Self::Mist => [120.0, 400.0],
        }
    }

    /// How it is thrown by the water that comes down there. `rate` is for one that is close by.
    fn thrown(self, fall: &Fall) -> Emitter {
        let (high, wide) = ((fall.top.y - fall.foot.y).min(12.0), fall.half * 2.0);
        let of = |opacity: f32| {
            let color = Color::rgba(0.92, 0.96, 0.98, opacity).linear();
            [color.r, color.g, color.b, color.a]
        };
        // Along x it is as wide as the river, and along z it goes on with the water.
        let turn = Quat::from_rotation_y(fall.along.x.atan2(fall.along.y));
        let foot = Emitter { place: Affine3::from_rotation_translation(turn, fall.foot + Vec3::Y * 0.05), shape: Shape::Box, ..Default::default() };
        // Water that comes down slowly only flows on.
        let hard = ((fall.speed - 2.0) / 3.0).clamp(0.0, 1.0);
        match self {
            Self::Drops => {
                let speed = 0.32 * fall.speed;
                Emitter {
                    rate: 55.0 * wide * high.min(4.0) * hard,
                    size: Vec3::new(wide * 0.9, 0.1, 0.5 + 0.1 * high),
                    direction: Vec3::new(0.0, 1.0, 0.5),
                    spread: 80.0,
                    speed,
                    speed_spread: 0.6,
                    // Until it is down where it came from.
                    lifetime: 2.2 * speed / PULL,
                    lifetime_spread: 0.3,
                    pull: Vec3::NEG_Y * PULL,
                    drag: 0.4,
                    wind: 0.5,
                    look: Look::Drop,
                    start_size: 0.011,
                    end_size: 0.006,
                    size_spread: 0.6,
                    stretch: 0.02,
                    start_color: of(0.8),
                    end_color: of(0.4),
                    fade_out: 0.2,
                    softness: 0.05,
                    ..foot
                }
            }
            Self::Spray => Emitter {
                rate: 7.0 * wide * hard,
                size: Vec3::new(wide * 0.9, 0.2, 0.6 + 0.1 * high),
                direction: Vec3::new(0.0, 1.0, 0.4),
                spread: 70.0,
                speed: 0.22 * fall.speed,
                speed_spread: 0.5,
                lifetime: 0.8,
                lifetime_spread: 0.3,
                pull: Vec3::NEG_Y * 3.0,
                drag: 1.2,
                wind: 0.4,
                look: Look::Smoke,
                start_size: 0.12,
                end_size: 0.45 + 0.03 * high,
                size_spread: 0.4,
                turn: 60.0,
                start_color: of(0.22),
                end_color: of(0.1),
                fade_in: 0.15,
                fade_out: 0.6,
                softness: 0.25,
                ..foot
            },
            Self::Mist => Emitter {
                rate: 1.8 * wide * hard * (high / 3.0).min(1.5),
                size: Vec3::new(wide, 0.4, 1.0),
                direction: Vec3::new(0.0, 1.0, 0.6),
                spread: 90.0,
                speed: 0.5,
                speed_spread: 0.5,
                lifetime: 4.0,
                lifetime_spread: 0.25,
                pull: Vec3::Y * 0.05,
                drag: 0.8,
                wind: 0.5,
                turbulence: 0.35,
                turbulence_size: 1.8,
                look: Look::Smoke,
                start_size: 0.45,
                end_size: 1.2 + 0.15 * high,
                size_spread: 0.3,
                turn: 15.0,
                start_color: of(0.07),
                end_color: of(0.05),
                fade_in: 0.25,
                fade_out: 0.6,
                softness: 0.8,
                ..foot
            },
        }
    }
}

/// A fall that was there in the last frame.
struct Flow {
    of: (EntityId, usize),
    id: u64,
    /// How many of each kind were born, and for how many seconds they are.
    born: [f64; KINDS.len()],
    since: f64,
}

#[derive(Default)]
pub(super) struct Falls {
    flows: Vec<Flow>,
    count: u64,
    time: f64,
}

impl Falls {
    /// `falls` are those of all rivers, each with the entity of its river, its number there and how much foam that has.
    pub fn look<'a>(&mut self, falls: impl Iterator<Item = (EntityId, usize, f32, &'a Fall)>, eye: Option<Vec3>, time: f64, cut: bool, out: &mut Vec<Emitter>) {
        let mut step = time - self.time;
        self.time = time;
        if cut || !(0.0..=1.0).contains(&step) {
            self.flows.clear();
            // Nobody saw the seconds in between, and what fell in them would come out all at once.
            step = 0.0;
        }
        let away = |fall: &Fall| eye.map_or(0.0, |eye| (eye - fall.foot).length());
        let mut near: Vec<_> = falls.filter(|(_, _, foam, _)| *foam > 0.0).map(|(river, number, foam, fall)| (away(fall), (river, number), foam, fall)).collect();
        near.retain(|(away, ..)| *away < Kind::Mist.seen()[1]);
        near.sort_by(|a, b| a.0.total_cmp(&b.0));
        near.truncate(MOST);
        self.flows.retain(|flow| near.iter().any(|(_, of, ..)| *of == flow.of));
        for (away, of, foam, fall) in near {
            let at = self.flows.iter().position(|flow| flow.of == of).unwrap_or_else(|| {
                // It has always been falling, also before anybody looked.
                let id = FIRST_ID + self.count % IDS * KINDS.len() as u64;
                self.count += 1;
                self.flows.push(Flow { of, id, born: [0.0; KINDS.len()], since: f64::INFINITY });
                self.flows.len() - 1
            });
            let flow = &mut self.flows[at];
            flow.since += step;
            for (number, kind) in KINDS.into_iter().enumerate() {
                let [all, none] = kind.seen();
                let share = ((none - away) / (none - all)).clamp(0.0, 1.0);
                let thrown = kind.thrown(fall);
                let rate = thrown.rate * foam * share;
                if rate <= 0.0 {
                    continue;
                }
                flow.born[number] += f64::from(rate) * step;
                let most = thrown.rate * thrown.lifetime * (1.0 + thrown.lifetime_spread);
                out.push(Emitter {
                    id: flow.id + number as u64,
                    time,
                    born: flow.born[number],
                    since: flow.since as f32,
                    rate,
                    maximum: most as u32 + 16,
                    seed: flow.id as u32 ^ number as u32,
                    ..thrown
                });
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use glam::Vec2;

    use super::*;
    use crate::scene::World;

    fn fall(height: f32, speed: f32) -> Fall {
        Fall { top: Vec3::new(3.0, height, 0.0), foot: Vec3::new(5.0, 0.0, 0.0), along: Vec2::X, half: 2.0, speed }
    }

    fn river() -> EntityId {
        World::new().spawn("River")
    }

    #[test]
    fn a_high_fall_throws_drops_and_a_step_hardly_any() {
        let [low, high] = [fall(0.5, 2.2), fall(4.0, 6.0)].map(|fall| KINDS.map(|kind| kind.thrown(&fall)));
        for (low, high) in low.iter().zip(&high) {
            assert!(high.rate > 8.0 * low.rate && low.rate > 0.0, "{} and {}", low.rate, high.rate);
        }
        // They fly on with the water and not back at the rock.
        let [drops, ..] = &high;
        let way = drops.place.transform_vector3(drops.direction);
        assert!(way.x > 0.4 && way.z.abs() < 1.0e-5 && way.y > 0.9, "{way}");
        let across = drops.place.transform_vector3(Vec3::X * drops.size.x);
        assert!(across.z.abs() > 3.5 && across.x.abs() < 1.0e-5, "{across}");
    }

    #[test]
    fn it_goes_on_from_frame_to_frame_and_has_always_been_there() {
        let (mut falls, river, fall) = (Falls::default(), river(), fall(4.0, 6.0));
        let mut look = |time: f64, away: f32, cut: bool| {
            let mut out = vec![];
            falls.look([(river, 0, 1.0, &fall)].into_iter(), Some(Vec3::X * (5.0 + away)), time, cut, &mut out);
            out
        };
        let first = look(100.0, 10.0, true);
        assert_eq!((first.len(), first[0].since, first[0].born), (3, f32::INFINITY, 0.0));
        let next = look(100.5, 10.0, false);
        assert!((next[0].born - f64::from(next[0].rate) * 0.5).abs() < 1.0e-3 && next[0].id == first[0].id);
        let mut ids: Vec<_> = next.iter().map(|one| one.id).collect();
        ids.dedup();
        assert_eq!(ids.len(), 3);
        // From afar only the mist is left, and then nothing.
        assert_eq!((look(100.6, 200.0, false).len(), look(100.7, 500.0, false).len()), (1, 0));
    }

    #[test]
    fn the_nearest_ones_count_and_calm_water_throws_nothing() {
        let river = river();
        let all: Vec<_> = (0..10).map(|at| Fall { foot: Vec3::X * (at as f32 * 5.0), ..fall(4.0, 6.0) }).collect();
        let look = |foam: f32| {
            let mut out = vec![];
            Falls::default().look(all.iter().enumerate().map(|(number, fall)| (river, number, foam, fall)), Some(Vec3::ZERO), 0.0, true, &mut out);
            out
        };
        let out = look(1.0);
        assert_eq!(out.len(), MOST * KINDS.len());
        assert!(out.iter().all(|one| one.place.translation.x < 5.0 * MOST as f32));
        assert!(look(0.0).is_empty());
    }
}
