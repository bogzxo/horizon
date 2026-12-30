//! Lakes, pools and rivers as the picture needs them. Where ticks go, the world has worked them out. An editor has no ticks, so there
//! they are as the weather of the scene would have them after a while.

use std::sync::Arc;

use crate::nature::{Basin, Fall, River, River3D, Stretch, Water3D, WaterShape3D, Waters, Weather, WeatherNow, falls};
use crate::render3d::water::{Patch, Water};
use crate::scene::{EntityId, World};

use super::rgb;

/// The waters of the last frame.
#[derive(Default)]
pub struct Seen {
    pub out: Vec<Water>,
    /// The entities with water that this frame came by.
    pub listed: Vec<EntityId>,
    /// Whether their surfaces go on, so that a picture of them doesn't stay as it is.
    pub move_on: bool,
    /// Of a world without ticks.
    settled: Waters,
    #[cfg(not(target_arch = "wasm32"))]
    lakes: [crate::nature::LakeWaves; 3],
    /// The rivers of the last frame. The renderer keeps those whose cuts it has seen before.
    rivers: Vec<Drawn>,
}

struct Drawn {
    entity: EntityId,
    river: River,
    cuts: Arc<[Stretch]>,
    falls: Vec<Fall>,
    foam: f32,
}

impl Drawn {
    fn new(entity: EntityId, river: &River) -> Self {
        let _slow = crate::core::diagnostics::SlowRender::scope("a river", "cut into stretches");
        let cuts: Arc<[Stretch]> = river.stretches().collect();
        Self { entity, river: river.clone(), falls: falls(&cuts), cuts, foam: 0.0 }
    }
}

impl Seen {
    /// `weather` is what the scene asks for, with the seconds that its world has run.
    pub fn look(&mut self, world: &World, weather: Option<(&Weather, f64)>, interpolation: f32) {
        self.out.clear();
        let (waters, share) = match world.resources.get::<Waters>() {
            Some(waters) => (waters, interpolation.clamp(0.0, 1.0)),
            None if self.listed.is_empty() => {
                self.move_on = false;
                self.rivers.clear();
                return;
            }
            None => {
                let weather = weather.map(|(weather, seconds)| WeatherNow::settled(weather, seconds));
                self.settled.settle(world, &self.listed, weather.as_ref());
                (&self.settled, 1.0)
            }
        };
        self.move_on = waters.move_on();
        let mut rivers = std::mem::take(&mut self.rivers);
        for basin in waters.basins() {
            let Some(river) = &basin.river else {
                self.out.extend(seen(world, waters, basin, share));
                continue;
            };
            let known = rivers.iter().position(|old| old.entity == basin.entity && old.river == *river).map(|at| rivers.swap_remove(at));
            let mut known = known.unwrap_or_else(|| Drawn::new(basin.entity, river));
            let water = flowing(world, basin, &known.cuts);
            // Water that falls as a smooth sheet throws up no more than that.
            let calm = known.cuts.first().map_or(1.0, |cut| cut.turbulence.min(1.0));
            known.foam = water.as_ref().map_or(0.0, |water| water.foam) * calm;
            self.out.extend(water);
            self.rivers.push(known);
        }
    }

    /// The cells publish immutable lakes. Only the displacement field and the
    /// accumulated wind change with the frame, shared across lakes of similar size.
    #[cfg(not(target_arch = "wasm32"))]
    pub(super) fn stream(&mut self, cells: impl Iterator<Item = Water>, wind: glam::Vec3, seconds: f64) {
        let air = glam::Vec2::new(wind.x, wind.z);
        for mut water in cells {
            if water.river.is_none() {
                let length = water.size.x.max(water.size.z);
                let bin = usize::from(length > 362.0) + usize::from(length > 724.0);
                let fetch = [256.0, 512.0, 1024.0][bin];
                (water.waves, water.share, water.wind_gone) = self.lakes[bin].sample(seconds, air, fetch);
            }
            self.move_on |= water.river.is_some() || water.waves.is_some();
            self.out.push(water);
        }
    }

    /// The waves that something has made in this tick and before.
    pub fn ripples(&self, world: &World) -> impl Iterator<Item = Patch> {
        let tiles = world.resources.get::<Waters>().map_or(&[][..], |waters| waters.ripples().tiles());
        tiles.iter().map(|tile| Patch { at: glam::IVec2::new(tile.key.x, tile.key.z), heights: tile.off_rest().collect() })
    }

    /// The falls of all rivers: the river, the number there, how much foam that river has, and the fall.
    pub fn falls(&self) -> impl Iterator<Item = (EntityId, usize, f32, &Fall)> {
        self.rivers.iter().flat_map(|one| one.falls.iter().enumerate().map(|(number, fall)| (one.entity, number, one.foam, fall)))
    }
}

fn flowing(world: &World, basin: &Basin, cuts: &Arc<[Stretch]>) -> Option<Water> {
    let look = world.entity(basin.entity)?.enabled_components::<River3D>().next()?;
    Some(Water {
        position: basin.middle,
        size: basin.size,
        color: rgb(look.color, 1.0).into(),
        clear: look.visibility,
        foam: look.foam.clamp(0.0, 1.0),
        river: Some(cuts.clone()),
        ..Default::default()
    })
}

fn seen(world: &World, waters: &Waters, basin: &Basin, share: f32) -> Option<Water> {
    let look = world.entity(basin.entity)?.enabled_components::<Water3D>().next()?;
    Some(Water {
        position: basin.middle,
        turn: basin.turn(),
        size: basin.size,
        is_disc: basin.shape == WaterShape3D::Disc,
        shore: None,
        color: rgb(look.color, 1.0).into(),
        clear: look.visibility,
        foam: look.foam.clamp(0.0, 1.0),
        waves: waters.table(basin).cloned(),
        share,
        wind_gone: waters.wind_gone(share),
        river: None,
    })
}
