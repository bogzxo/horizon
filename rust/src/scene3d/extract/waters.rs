//! Lakes and pools as the picture needs them. Where ticks go, the world has worked them out. An editor has no ticks, so there
//! they are as the weather of the scene would have them after a while.

use crate::nature::{Basin, Water3D, WaterShape3D, Waters, Weather, WeatherNow};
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
}

impl Seen {
    /// `weather` is what the scene asks for, with the seconds that its world has run.
    pub fn look(&mut self, world: &World, weather: Option<(&Weather, f64)>, interpolation: f32) {
        self.out.clear();
        let (waters, share) = match world.resources.get::<Waters>() {
            Some(waters) => (waters, interpolation.clamp(0.0, 1.0)),
            None if self.listed.is_empty() => {
                self.move_on = false;
                return;
            }
            None => {
                let weather = weather.map(|(weather, seconds)| WeatherNow::settled(weather, seconds));
                self.settled.settle(world, &self.listed, weather.as_ref());
                (&self.settled, 1.0)
            }
        };
        self.move_on = waters.move_on();
        self.out.extend(waters.basins().iter().filter_map(|basin| seen(world, waters, basin, share)));
    }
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
    })
}
