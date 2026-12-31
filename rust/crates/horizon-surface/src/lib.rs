//! Painting on any mesh, and places on it for things that grow there. A wall, the underside of an arch and a column are as good as
//! level ground. It knows neither a window nor a scene, so that an editor, an agent's tool and a game get the same result.
//!
//! What is painted lies in [`Cells`] in the space of the model and not in its texture coordinates. Those of a building repeat, and a
//! model that breaks gets new triangles.

mod cells;
mod chance;
mod climb;
mod cover;
mod grow;
mod hash;
mod paint;
mod places;

pub use cells::{Cell, Cells, Reached};
pub use climb::{Climbing, climb};
pub use cover::Cover;
pub use grow::Growth;
pub use paint::{Brush, FileError, Mode, NEUTRAL, Paint, Patch, read, write};
pub use places::{MOST, Place, Sowing, places};
