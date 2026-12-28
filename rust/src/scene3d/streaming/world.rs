//! Canonical world samples used by the cell builder, vegetation and terrain queries.
use super::{Detail, ground::Land, plants::noise, water::Network};
use glam::Vec2;

pub struct World {
    pub seed: u32,
    pub land: Land,
    pub(super) network: Network,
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
        let land = Land::new(side, seed);
        Self { seed, land, network: Network::new(&land, side, seed) }
    }

    pub fn height(&self, p: Vec2) -> f32 {
        self.network.bank(p, self.seed).carve(self.land.height(p))
    }

    pub fn surface(&self, p: Vec2, detail: Detail) -> (f32, Vec2) {
        self.land.surface(p, detail, |q| self.height(q))
    }

    pub fn sample(&self, p: Vec2) -> Site {
        let shore = self.network.bank(p, self.seed);
        let slope = if shore.distance < super::water::VALLEY + 1.0 {
            let diff = |d| self.height(p + d) - self.height(p - d);
            Vec2::new(diff(Vec2::X), diff(Vec2::Y)) * 0.5
        } else {
            self.land.slope(p)
        };
        let hillside = self.land.hillside(p);
        let grade = slope.length();
        let wet = (1.0 - shore.distance / 28.0).clamp(0.0, 1.0);
        let wetness = wet.max(hillside.rain * (1.0 - grade).max(0.0));
        let trees = ((shore.distance - 15.0) / 14.0).clamp(0.0, 1.0) * hillside.density() * ((0.85 - grade) * 4.0).clamp(0.0, 1.0);
        let edge = (1.0 - (trees - 0.43).abs() * 1.7).max(0.03);
        let bushes = ((shore.distance - 1.0) / 3.0).clamp(0.0, 1.0)
            * (wet * 0.85 + edge * noise(p, 82.0, self.seed ^ 88)).min(1.0)
            * ((0.96 - grade) * 5.0).clamp(0.0, 1.0);
        Site {
            height: shore.carve(hillside.height()),
            slope,
            wetness,
            water: (shore.distance <= 0.0).then_some(shore.level),
            bank: shore.distance,
            trees,
            bushes,
            biome: hillside.biome(),
        }
    }
}
