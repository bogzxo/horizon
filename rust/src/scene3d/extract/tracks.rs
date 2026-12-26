//! What presses on grass and snow: steps, things that fall, explosions, and characters without feet that are heard. Only the
//! picture goes by it. What a script asks about the snow comes from the weather.

use std::collections::HashMap;

use glam::{Vec2, Vec3};

use crate::components3d::Footsteps3D;
use crate::nature::{Happening, Happenings, Outside, What};
use crate::physics3d::Physics3D;
use crate::render3d::tracks::{Ground, Press};
use crate::scene::{EntityId, World};

/// Metres of snow that keep a print.
const LIES: f32 = 0.01;
/// How far somebody who walks sinks into deep snow, in metres, and how much of the grass under a foot lies then.
const SINKS: f32 = 0.25;
const TREADS: f32 = 0.85;
/// Newton seconds of a blow that leaves nothing, and of one that has most of the effect there can be.
const SOFT: f32 = 0.5;
const HARD: f32 = 10.0;
/// Metres between two prints of a character that has no [`Footsteps3D`], and how wide each is from its middle.
const APART: f32 = 0.3;
const WIDE: f32 = 0.25;

#[derive(Default)]
pub(super) struct Tracks {
    /// How many happenings were looked at.
    seen: u64,
    /// The characters that this frame has come by.
    pub listed: Vec<EntityId>,
    /// Where each of them pressed last.
    walks: HashMap<EntityId, Vec2>,
    pub out: Ground,
}

/// How a happening presses. `depth` is that of the snow.
fn press(one: &Happening, depth: f32) -> Option<Press> {
    // How much of the grass lies after it, and how many metres it goes into the snow.
    let (size, grass, sinks) = match one.what {
        What::Step => (one.size, TREADS, SINKS),
        What::Blow if one.strength > SOFT => {
            let hard = 1.0 - (-one.strength / HARD).exp();
            (one.size, hard, 0.4 * hard)
        }
        What::Explosion => (one.size * 0.7, 1.0, 0.6),
        What::Blow | What::Splash | What::Break => return None,
    };
    Some(Press { place: one.place, size, grass, snow: into(sinks, depth) })
}

/// The share of the snow that something goes into.
fn into(sinks: f32, depth: f32) -> f32 {
    if depth < LIES { 0.0 } else { (sinks / depth).min(1.0) }
}

impl Tracks {
    /// `has_grass` says whether any is there that could be trodden down, and `sky` what the weather is.
    pub fn look(&mut self, world: &World, sky: Option<&Outside>, has_grass: bool, is_on: bool) {
        self.out.clear();
        let depth = sky.map_or(0.0, |sky| sky.snow_depth);
        self.out.remembers = is_on && (has_grass || depth >= LIES);
        let new = world.resources.get::<Happenings>().map(|all| all.since(&mut self.seen));
        if !self.out.remembers {
            self.walks.clear();
            return;
        }
        self.out.fills = sky.map_or(0.0, Outside::fills);
        for one in new.into_iter().flatten().filter_map(|one| press(one, depth)) {
            // Both of two that hit each other tell of it.
            if self.out.presses.last() != Some(&one) {
                self.out.presses.push(one);
            }
        }
        let Self { listed, walks, out, .. } = self;
        walks.retain(|id, _| listed.contains(id));
        let Some(physics) = world.resources.get::<Physics3D>() else { return };
        for &id in listed.iter() {
            // The steps of one that is heard are among what has happened.
            let is_heard = world.get::<Footsteps3D>(id).is_some();
            let stands = physics.character(id).is_some_and(|body| body.on_floor);
            let Some(matrix) = world.world_matrix(id).filter(|_| stands && !is_heard) else {
                walks.remove(&id);
                continue;
            };
            let place = Vec3::from(matrix.translation);
            let at = Vec2::new(place.x, place.z);
            if walks.get(&id).is_none_or(|last| last.distance(at) >= APART) {
                walks.insert(id, at);
                out.presses.push(Press { place, size: WIDE, grass: TREADS, snow: into(SINKS, depth) });
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::components3d::{CharacterBody3D, Collider3D, PlantField3D};
    use crate::nature::{SurfaceType, Weather, WeatherNow};
    use crate::scene::{Spatial, Transform3D};

    const DT: f32 = 1.0 / 60.0;

    fn told(what: What, strength: f32, size: f32) -> Happening {
        Happening { what, place: Vec3::X, size, strength, made_of: SurfaceType::Grass, on: None, by: None }
    }

    #[test]
    fn a_foot_goes_through_thin_snow_and_into_deep_snow() {
        let step = told(What::Step, 1.0, 0.15);
        let of = |depth: f32| press(&step, depth).unwrap();
        assert_eq!((of(0.0).snow, of(0.1).snow, of(0.5).snow), (0.0, 1.0, 0.5));
        assert_eq!(of(0.0).grass, TREADS);
        // A leaf, a stone of 1 kg and a crate of 90 kg that fall.
        let blow = |strength: f32| press(&told(What::Blow, strength, 0.3), 1.0);
        assert!(blow(0.01).is_none());
        let [stone, crate_] = [5.0, 450.0].map(|strength| blow(strength).unwrap());
        assert!((0.2..0.6).contains(&stone.grass) && crate_.grass > 0.99, "{stone:?} {crate_:?}");
        assert!(stone.snow < crate_.snow && crate_.snow <= 0.4);
        assert!(press(&told(What::Splash, 9.0, 1.0), 1.0).is_none(), "water keeps no print");
    }

    /// Somebody walks over a meadow, with nothing that is heard.
    #[test]
    fn a_character_leaves_a_print_every_few_steps_and_none_in_the_air() {
        let mut world = World::new();
        let mut put = |at: Vec3| {
            let id = world.spawn("thing");
            world.set_spatial(id, Spatial::D3(Transform3D::position(at)));
            id
        };
        let (floor, walker) = (put(Vec3::NEG_Y * 0.5), put(Vec3::Y * 0.02));
        world.add(floor, Collider3D { size: Vec3::new(40.0, 1.0, 40.0), ..Default::default() });
        // Nobody steers it, so it has to fall by itself.
        world.add(walker, CharacterBody3D { velocity: Vec3::NEG_Y, ..Default::default() });
        world.add(walker, Collider3D { offset: Vec3::Y * 0.5, ..Default::default() });
        for _ in 0..30 {
            world.fixed_update(DT);
        }
        let physics = world.resources.get::<Physics3D>().unwrap();
        assert!(physics.character(walker).is_some_and(|body| body.on_floor));
        let mut tracks = Tracks { listed: vec![walker], ..Default::default() };
        let mut go = |world: &mut World, x: f32| {
            world.entity_mut(walker).unwrap().transform3d_mut().unwrap().position.x = x;
            tracks.look(world, None, true, true);
            tracks.out.presses.len()
        };
        let prints: usize = (0..=20).map(|step| go(&mut world, step as f32 * 0.1)).sum();
        assert!((6..=8).contains(&prints), "{prints} prints on 2 m");
        assert_eq!(go(&mut world, 2.0), 0, "it stands still");
        tracks.look(&world, None, false, true);
        assert!(!tracks.out.remembers && tracks.out.presses.is_empty(), "neither grass nor snow");
        tracks.look(&world, None, true, false);
        assert!(!tracks.out.remembers, "the switch is off");
    }

    #[test]
    fn whoever_grows_grass_or_lets_it_snow_wants_to_know_who_steps_there() {
        for sort in 0..3 {
            let mut world = World::new();
            let id = world.spawn("thing");
            match sort {
                0 => world.add(id, PlantField3D::default()),
                1 => world.add(id, Weather { snow: 1.0, temperature: -5.0, ..Default::default() }),
                _ => world.add(id, Weather { rain: 1.0, ..Default::default() }),
            };
            world.fixed_update(DT);
            assert_eq!(world.resources.contains::<Happenings>(), sort < 2, "{sort}");
            let sky = world.resources.get::<WeatherNow>().map(WeatherNow::outside);
            let mut tracks = Tracks::default();
            tracks.look(&world, sky.as_ref(), sort == 0, true);
            assert_eq!((tracks.out.remembers, tracks.out.fills > 0.0), (sort < 2, sort == 1), "{sort}");
        }
    }
}
