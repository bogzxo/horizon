//! Canonical world samples used by the cell builder, vegetation and terrain queries.
use super::{Detail, ground::{Hillside, Land, Rock}, plants::noise, water::{Bank, Network}};
use glam::Vec2;

pub struct World {
    pub seed: u32,
    pub land: Land,
    pub(super) network: Network,
}

#[derive(Clone, Copy, Debug)]
pub struct Site {
    pub height: f32,
    /// Slope of the carved hillside before the upper rock breaks into ledges.
    pub slope: Vec2,
    pub wetness: f32,
    /// Fallen rock and streaks of water from the same eroded gully.
    pub scree: f32,
    pub runoff: f32,
    pub water: Option<f32>,
    /// Signed distance to the nearest shore in metres, positive on land.
    pub bank: f32,
    /// Metres above the water surface on the carved shelf, eight on dry uplands.
    pub bank_height: f32,
    pub trees: f32,
    pub bushes: f32,
    /// Moisture and light available to tall grass and shrubs on dry ground.
    pub understory: f32,
    pub biome: f32,
}

impl World {
    pub fn new(side: i32, seed: u32) -> Self {
        let land = Land::new(side, seed);
        Self { seed, land, network: Network::new(&land, side, seed) }
    }

    fn carved(&self, p: Vec2, shore: Bank, hillside: &Hillside) -> f32 {
        let bed = shore.carve(hillside.height(shore.distance));
        self.land.outcrop(p, shore.distance, bed)
    }

    pub(super) fn bed_height(&self, p: Vec2) -> f32 {
        self.carved(p, self.network.bank(p, self.seed), &self.land.hillside(p))
    }

    fn bed_slope(&self, p: Vec2, distance: f32) -> Vec2 {
        if distance < super::water::VALLEY + 1.0 {
            let diff = |d| self.bed_height(p + d) - self.bed_height(p - d);
            Vec2::new(diff(Vec2::X), diff(Vec2::Y)) * 0.5
        } else {
            self.land.bed_slope(p)
        }
    }

    pub fn height(&self, p: Vec2) -> f32 {
        let shore = self.network.bank(p, self.seed);
        let bed = self.carved(p, shore, &self.land.hillside(p));
        self.land.relief(p, shore.distance, bed, || self.bed_slope(p, shore.distance)).0
    }

    pub fn surface(&self, p: Vec2, detail: Detail) -> (f32, Vec2) {
        self.land.surface(p, detail, |q| self.height(q))
    }

    pub fn sample(&self, p: Vec2) -> Site {
        self.sample_rock(p).0
    }

    pub(super) fn sample_rock(&self, p: Vec2) -> (Site, Rock) {
        let shore = self.network.bank(p, self.seed);
        let slope = self.bed_slope(p, shore.distance);
        let hillside = self.land.hillside(p);
        let grade = slope.length();
        let wet = (1.0 - shore.distance / 28.0).clamp(0.0, 1.0);
        let (scree, runoff) = hillside.deposits(shore.distance);
        let wetness = wet.max(hillside.rain * (1.0 - grade).max(0.0)).max(runoff * hillside.rain);
        let trees = ((shore.distance - 15.0) / 14.0).clamp(0.0, 1.0) * hillside.density()
            * ((0.85 - grade) * 4.0).clamp(0.0, 1.0)
            * (1.0 - scree);
        let light = 1.0 - 0.93 * trees * trees;
        let soil = ((0.87 - grade) * 4.5).clamp(0.0, 1.0);
        let understory = (shore.distance / 1.8).clamp(0.0, 1.0) * light * soil * (0.38 + 0.62 * wetness);
        let edge = (1.0 - (trees - 0.33).abs() * 2.9).max(0.0);
        let scrub = 0.61 * noise(p, 77.0, self.seed ^ 88) + 0.39 * noise(p, 24.0, self.seed ^ 422);
        let thicket = ((scrub - 0.43) * 3.8).clamp(0.0, 1.0);
        let bushes = ((shore.distance - 1.2) / 2.0).clamp(0.0, 1.0)
            * understory
            * (0.024 + 0.95 * wet + 0.88 * edge + 0.63 * thicket * thicket).min(1.0);
        let bed = self.carved(p, shore, &hillside);
        let (height, rock) = self.land.relief(p, shore.distance, bed, || slope);
        let site = Site {
            height,
            bank_height: shore.bank_height(height),
            slope,
            wetness,
            scree,
            runoff,
            water: (shore.distance <= 0.0).then_some(shore.level),
            bank: shore.distance,
            trees,
            bushes,
            understory,
            biome: hillside.biome(),
        };
        (site, rock)
    }
}
