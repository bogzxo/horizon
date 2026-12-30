//! Where many things stand that somebody places in one go: copies in a row or around a point, the mirror image of what is there, and
//! rocks, plants and props scattered over an area, along a line or around a point. It knows neither a window nor a scene, so that an editor, an agent's tool and a game get the same places.

mod chance;
mod outline;
mod place;
mod repeat;

pub use outline::dab;
pub use place::{Answer, Cut, Ground, MAX_PIVOT_SINK, MOST, Obstacle, Placed, Recipe, Shape, Side, Spot, Thing, Why, scatter};
pub use repeat::{Repeat, mirrored};
