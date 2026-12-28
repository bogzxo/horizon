//! The heights of a terrain that somebody sculpts: a grid in tiles, brushes that change it, what a stroke needs to be undone, and
//! the files that it is kept in. It knows nothing of a scene, of physics or of a renderer.

mod brush;
mod files;
mod heights;
mod shape;
mod surface;

pub use brush::{Brush, Falloff, Stroke, Tool};
pub use files::{FileError, read_tile, tile_name, tile_of_name, write_tile};
pub use heights::{Area, BLOCK, Heights, Hit, PIECE, Patch, TILE, Tile, diagonal, on_cell};
pub use shape::{Reach, Shape};
pub use surface::{Part, Surface};
