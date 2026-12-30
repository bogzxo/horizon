//! What the whole world shares: the weather with its wind, the waters with their waves, what things are made of, and what
//! has just happened to them.
//!
//! Each value has one writer, and everybody else reads it. Physics, sound, scripts and the picture take the wind, the rain
//! and the wetness from here and have none of their own. Nothing here knows of a graphics card or of physics.
//!
//! What stands here is worked out in the tick, so two runs with the same input have the same weather to the last bit, and a
//! world that goes back to a snapshot goes on with the wind it had then.

mod clouds;
mod flow;
mod gusts;
mod happenings;
mod kinds;
mod lightning;
mod path;
mod ripples;
mod river;
mod water;
mod waves;
mod weather;

pub use clouds::{CLOUD, Clouds, EDGE as CLOUD_EDGE, HEIGHT as CLOUD_HEIGHT, REPEATS as CLOUDS_REPEAT, SOFT as CLOUD_SOFT, THIN as CLOUD_THIN};
pub use flow::{LANES, Lanes, across_at, between_lanes};
pub use gusts::{CELLS, FULL, GUSTY, Gusts, IN_A_GUST, TURN, USUAL, Wind, chance, grain};
pub use happenings::{Happening, Happenings, MOST_HAPPENINGS, What};
pub use kinds::{Breaks, Facts, SurfaceType, RisesFrom};
pub use lightning::{Ground, Lightning, PIECES as BOLT_PIECES, Piece as BoltPiece, SOUND, Strike};
pub use path::{Cut, Line, Path3D, PathCorners3D};
pub use ripples::{CELL as RIPPLE_CELL, Hollow, Key as RippleKey, MOST_TILES as MOST_RIPPLES, Ripples, SIDE as RIPPLE_SIDE, Tile as RippleTile};
pub use river::{Course, Fall, River, River3D, Spot, Stretch, WILDEST, depths, falls, share_out};
pub use water::{Basin, LakeWaves, Water3D, WaterAt, WaterShape3D, Waters, leave_alone};
pub use waves::{MOST_FOLDED, POINTS, WaveTable};
pub use weather::{Change, ChangeState, NoWeather, Outside, Weather, WeatherNow, change, strike, weather_owner};

/// The order at the end of a fixed tick, for `Commands::every_fixed`. Whoever comes later sees what those before have done.
pub mod turns {
    pub const WEATHER: u32 = 100;
    pub const WATERS: u32 = 200;
    pub const PHYSICS: u32 = 300;
    /// What has come into the water makes waves on it.
    pub const RIPPLES: u32 = 350;
    /// Steps, fire, breaking and sound.
    pub const READERS: u32 = 400;
    /// What has happened in the tick is forgotten.
    pub const OVER: u32 = 1000;
}
