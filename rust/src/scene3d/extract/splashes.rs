//! What is seen where something comes into the water: rings that run over it, and drops that fly up. Physics tells of it, and
//! nothing in the game goes by what is made here.

use std::collections::VecDeque;

use glam::{Affine3, Vec3};

use crate::core::Color;
use crate::nature::{Happening, Happenings, What};
use crate::render3d::particles::{Emitter, Look, Shape};
use crate::render3d::water::Splash;
use crate::scene::World;

/// The rain has the last ones, and the emitters of a scene count from 1.
const FIRST_ID: u64 = u64::MAX - 2_000;
const IDS: u64 = 1_000;
/// The most sprays that are in the air at once.
const MOST_SPRAYS: usize = 12;
/// Kilograms in a cubic metre of water.
const WATER: f32 = 1_000.0;
const PULL: f32 = 9.81;
/// Metres of a hollow from which on drops fly out of it.
const SPRAYS_FROM: f32 = 0.04;

/// The hollow that a blow makes. It gives its force to about as much water as four cubes of its own size have.
fn hollow(one: &Happening) -> Splash {
    let size = one.size.max(0.02);
    let speed = one.strength / (WATER * 4.0 * size.powi(3));
    Splash { place: one.place, size, depth: (speed * 0.25).min(size * 0.8) }
}

struct Spray {
    emitter: Emitter,
    until: f64,
}

/// The splashes of the last frame, and the drops that are still in the air.
#[derive(Default)]
pub(super) struct Splashes {
    /// How many happenings were looked at.
    seen: u64,
    count: u64,
    pub out: Vec<Splash>,
    sprays: VecDeque<Spray>,
}

impl Splashes {
    pub fn look(&mut self, world: &World, time: f64, cut: bool, emitters: &mut Vec<Emitter>) {
        self.out.clear();
        if let Some(all) = world.resources.get::<Happenings>() {
            let splashes = all.since(&mut self.seen).filter(|one| one.what == What::Splash);
            self.out.extend(splashes.map(hollow));
        }
        // Nothing of another place, or of a time that is no more.
        self.sprays.retain(|spray| !cut && (spray.emitter.time..=spray.until).contains(&time));
        for splash in self.out.iter().filter(|splash| splash.depth > SPRAYS_FROM) {
            if self.sprays.len() == MOST_SPRAYS {
                self.sprays.pop_front();
            }
            let emitter = spray(splash, FIRST_ID + self.count % IDS, self.count as u32, time);
            self.sprays.push_back(Spray { until: time + f64::from(emitter.lifetime * (1.0 + emitter.lifetime_spread)), emitter });
            self.count += 1;
        }
        for spray in &mut self.sprays {
            spray.emitter.time = time;
            emitters.push(spray.emitter.clone());
        }
    }
}

fn spray(splash: &Splash, id: u64, seed: u32, time: f64) -> Emitter {
    let drops = (splash.depth * 400.0).clamp(12.0, 120.0) as u32;
    let speed = (1.0 + 10.0 * splash.depth).min(5.0);
    let of = |opacity: f32| {
        let color = Color::rgba(0.86, 0.92, 0.95, opacity).linear();
        [color.r, color.g, color.b, color.a]
    };
    Emitter {
        id,
        place: Affine3::from_translation(splash.place),
        time,
        born: f64::from(drops),
        thrown: drops,
        maximum: drops,
        seed,
        shape: Shape::Disc,
        size: Vec3::new(splash.size * 2.0, 0.0, splash.size * 2.0),
        direction: Vec3::Y,
        spread: 70.0,
        speed,
        speed_spread: 0.5,
        // Until it is down where it came from.
        lifetime: 2.0 * speed / PULL,
        lifetime_spread: 0.3,
        pull: Vec3::NEG_Y * PULL,
        drag: 0.4,
        wind: 0.5,
        look: Look::Drop,
        start_size: 0.012,
        end_size: 0.006,
        size_spread: 0.6,
        stretch: 0.02,
        start_color: of(0.8),
        end_color: of(0.4),
        lit: 1.0,
        fade_out: 0.2,
        softness: 0.05,
        ..Default::default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::nature::{SurfaceType, Water3D};

    fn fallen(strength: f32, size: f32) -> Happening {
        Happening { what: What::Splash, place: Vec3::X, size, strength, made_of: SurfaceType::Wood, on: None, by: None }
    }

    #[test]
    fn a_crate_makes_a_hollow_and_a_leaf_none_to_speak_of() {
        // 90 kg at 5 m/s, a stone of 1 kg at 8 m/s, and a leaf.
        let [crate_, stone, leaf] = [(450.0, 0.5), (8.0, 0.06), (0.002, 0.05)].map(|(strength, size)| hollow(&fallen(strength, size)).depth);
        assert!((0.1..0.4).contains(&crate_) && (0.02..0.05).contains(&stone) && leaf < 0.002, "{crate_} {stone} {leaf}");
    }

    #[test]
    fn a_splash_is_drawn_once_and_its_drops_come_down() {
        let mut world = World::new();
        let id = world.spawn("Lake");
        world.add(id, Water3D::default());
        world.fixed_update(1.0 / 60.0);
        let mut splashes = Splashes::default();
        let mut look = |world: &World, time: f64| {
            let mut drops = vec![];
            splashes.look(world, time, false, &mut drops);
            (splashes.out.len(), drops)
        };
        assert_eq!(look(&world, 0.0).0, 0);
        world.resources.get_mut::<Happenings>().expect("water listens").tell(fallen(450.0, 0.5));
        assert_eq!(look(&world, 0.0).0, 0, "the tick isn't over");
        world.fixed_update(1.0 / 60.0);
        let (count, drops) = look(&world, 0.02);
        assert_eq!((count, drops.len()), (1, 1));
        assert_eq!((drops[0].thrown, drops[0].born), (drops[0].maximum, f64::from(drops[0].maximum)));
        let (count, later) = look(&world, 0.5);
        assert_eq!((count, later.len(), later[0].id), (0, 1, drops[0].id));
        assert!(look(&world, 5.0).1.is_empty());
    }
}
