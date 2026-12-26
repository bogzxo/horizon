//! Lakes, pools and rivers as the picture needs them. Where ticks go, the world has worked them out. An editor has no ticks, so there
//! they are as the weather of the scene would have them after a while.

use std::sync::Arc;

use crate::nature::{Basin, River, River3D, Stretch, Water3D, WaterShape3D, Waters, Weather, WeatherNow};
use crate::render3d::water::Water;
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
    /// The cuts of each river of the last frame. The renderer keeps those that it has seen before.
    rivers: Vec<(EntityId, River, Arc<[Stretch]>)>,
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
            let known = rivers.iter().position(|(id, old, _)| *id == basin.entity && old == river).map(|at| rivers.swap_remove(at));
            let known = known.unwrap_or_else(|| (basin.entity, river.clone(), river.stretches().collect()));
            self.out.extend(flowing(world, basin, &known.2));
            self.rivers.push(known);
        }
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
        color: rgb(look.color, 1.0).into(),
        clear: look.visibility,
        foam: look.foam.clamp(0.0, 1.0),
        waves: waters.table(basin).cloned(),
        share,
        wind_gone: waters.wind_gone(share),
        river: None,
    })
}
