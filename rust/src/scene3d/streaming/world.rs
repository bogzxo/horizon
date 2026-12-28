//! Canonical world samples used by the cell builder, vegetation and terrain queries.
use super::{Detail, ground::Land, plants::noise};
use glam::Vec2;

pub struct World {
    pub seed: u32,
    pub land: Land,
}

#[derive(Clone, Copy, Debug)]
pub struct Site {
    pub height: f32,
    pub slope: Vec2,
    pub wetness: f32,
    pub water: Option<f32>,
    /// Signed distance to the nearest shore in metres, positive on land.
    pub bank: f32,
    pub trees: f32,
    pub bushes: f32,
    pub biome: f32,
}

impl World {
    pub fn new(side: i32, seed: u32) -> Self {
        Self { seed, land: Land::new(side, seed) }
    }

    pub fn height(&self, p: Vec2) -> f32 {
        self.land.height(p)
    }

    pub fn surface(&self, p: Vec2, detail: Detail) -> (f32, Vec2) {
        self.land.surface(p, detail, |q| self.height(q))
    }

    pub fn sample(&self, p: Vec2) -> Site {
        let slope = self.land.slope(p);
        let grade = slope.length();
        let wetness = noise(p, 356.0, self.seed ^ 53) * (1.0 - grade).max(0.0);
        let trees = self.land.density(p) * ((0.85 - grade) * 4.0).clamp(0.0, 1.0);
        let edge = (1.0 - (trees - 0.43).abs() * 1.7).max(0.03);
        let bushes = edge * noise(p, 82.0, self.seed ^ 88) * ((0.96 - grade) * 5.0).clamp(0.0, 1.0);
        Site {
            height: self.height(p),
            slope,
            wetness,
            water: None,
            bank: f32::INFINITY,
            trees,
            bushes,
            biome: self.land.biome(p),
        }
    }
}
