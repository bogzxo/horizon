//! Lakes and pools of a show, the list `waters` in its file.

use std::sync::Arc;

use glam::{DVec2, Vec3};
use horizon::render3d::water::{Water, swell};
use serde::Deserialize;

/// Between two states of the waves, as the physics of a game has it.
const TICK: f32 = 1.0 / 50.0;

/// A body of water, whose waves are a fixed sum of sines.
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Lake {
    /// The middle of the surface at rest.
    pub at: Vec3,
    /// Degrees around the vertical. The waves come from its -X.
    #[serde(default)]
    pub turn: f32,
    pub size: Vec3,
    #[serde(default)]
    pub disc: bool,
    /// The share of light that deep water sends back.
    pub color: Vec3,
    /// Metres one can see into it.
    pub clear: f32,
    #[serde(default)]
    pub foam: f32,
    /// How high the highest waves are, in metres, and after how many metres they repeat. Without them it is calm.
    #[serde(default)]
    pub waves: [f32; 2],
    /// The waves stay as they are, so that what the processor needs for them isn't in the times.
    #[serde(default)]
    pub still: bool,
}

impl Lake {
    /// As it is after so many seconds.
    pub fn drawn(&self, seconds: f32) -> Water {
        let [highest, metres] = self.waves;
        let seconds = if self.still { 0.0 } else { seconds };
        let ticks = seconds / TICK;
        let waves = highest > 0.0 && metres > 0.0;
        let turn = self.turn.to_radians();
        Water {
            position: self.at,
            turn,
            size: self.size,
            is_disc: self.disc,
            shore: None,
            color: self.color,
            clear: self.clear,
            foam: self.foam,
            waves: waves.then(|| Arc::new(swell(metres, highest, ticks.ceil() * TICK, TICK))),
            share: if ticks.fract() > 0.0 { ticks.fract() } else { 1.0 },
            // A light wind the way the waves go.
            wind_gone: DVec2::new(f64::from(turn.cos()), -f64::from(turn.sin())) * f64::from(seconds) * 4.0,
            river: None,
        }
    }

    pub fn moves(&self) -> bool {
        !self.still && self.waves[0] > 0.0
    }
}
