//! Seeded relief and vegetation in world coordinates. Changing the extent only adds cells.
mod active;
mod cover;
mod mesh;
#[cfg(test)]
mod tests;
mod tile;
pub use active::ActiveGround;
pub use cover::Cover;
pub use tile::Tile;

use super::plants::noise;
use glam::Vec2;

#[derive(Clone, Copy)]
pub struct Land {
    seed: u32,
    phase: f32,
}

fn smooth(low: f32, high: f32, x: f32) -> f32 {
    let t = ((x - low) / (high - low)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

pub(super) struct Hillside {
    p: Vec2,
    seed: u32,
    pub(super) rain: f32,
    elevation: f32,
    grade: f32,
    wetness: f32,
    fold: Vec2,
}

impl Land {
    pub fn new(_side: i32, seed: u32) -> Self {
        Self { seed, phase: noise(Vec2::ZERO, 1.0, seed ^ 141) }
    }

    // Bend a succession of divides along strike. The broad valley floor rises
    // independently of the peaks, so water can drain along a valley.
    pub(super) fn hillside(&self, p: Vec2) -> Hillside {
        let s = self.seed;
        let q = Vec2::new(0.88 * p.x - 0.475 * p.y, 0.475 * p.x + 0.88 * p.y);
        let fold = q + Vec2::new(
            590.0 * (noise(p, 1170.0, s ^ 91) - 0.5),
            1140.0 * (noise(p, 1370.0, s ^ 79) - 0.5) + 202.0 * (noise(q, 384.0, s ^ 65) - 0.5),
        );
        let band = fold.y / 1792.0 + self.phase;
        let r = 1.0 - 2.0 * (band - band.floor() - 0.5).abs();
        let uplift = 58.0 + 315.0 * noise(fold, 1420.0, s ^ 37);
        let base = 255.0 * (noise(p, 2660.0, s ^ 123) - 0.5);
        let foothills = 83.0 * (noise(fold, 482.0, s ^ 373) - 0.5);
        let elevation = base + foothills + uplift * r * r * (3.0 - 2.0 * r) - 76.0;
        // Analytic cross-strike slope keeps the population pass to one sample per site.
        let grade = uplift * 6.0 * r * (1.0 - r) / 896.0;
        let rain = noise(p, 356.0, s ^ 53);
        let wetness = (0.65 - 0.48 * r + 0.56 * (rain - 0.5)).clamp(0.0, 1.0);
        Hillside { p, seed: s, rain, elevation, grade, wetness, fold }
    }

    /// Rise per meter along world X and Z, before carving channels and banks.
    pub fn slope(&self, p: Vec2) -> Vec2 {
        let diff = |d| self.height(p + d) - self.height(p - d);
        Vec2::new(diff(Vec2::X), diff(Vec2::Y)) * 0.5
    }

    pub fn height(&self, p: Vec2) -> f32 {
        self.hillside(p).height()
    }

    pub fn density(&self, p: Vec2) -> f32 {
        self.hillside(p).density()
    }

    pub fn biome(&self, p: Vec2) -> f32 {
        self.hillside(p).biome()
    }
}

// A full world sample needs the same warped coordinates and uplift for
// elevation, moisture, forest density and species.
impl Hillside {
    pub(super) fn height(&self) -> f32 {
        let p = self.p;
        // Narrow tributary gullies cut across the flanks and taper at the divides.
        let drainage = self.fold * Vec2::new(1.0, 0.39);
        let bent = drainage + Vec2::X * (65.0 * (noise(p, 146.0, self.seed ^ 407) - 0.5));
        let channel = (noise(bent, 166.0, self.seed ^ 89) - 0.5).abs();
        let incised = 1.0 - smooth(0.0, 0.27, channel);
        self.elevation - 29.0 * self.grade * incised
            + 10.0 * (noise(self.fold, 104.0, self.seed ^ 61) - 0.5)
            + 2.1 * (noise(p, 34.0, self.seed ^ 73) - 0.5)
    }

    pub(super) fn density(&self) -> f32 {
        let p = self.p;
        let s = self.seed;
        let opening = noise(self.fold * Vec2::new(0.7, 1.3), 215.0, s) * 0.53
            + noise(p, 85.0, s ^ 72) * 0.26
            + noise(self.fold, 31.0, s ^ 74) * 0.14
            + noise(p, 12.0, s ^ 75) * 0.07;
        let shelter = 0.15 * (self.wetness - 0.4) + 0.09 * smooth(0.12, 0.34, self.grade) - 0.11 * smooth(195.0, 335.0, self.elevation);
        // Leave occasional isolated trees in meadows. The continuous transition
        // provides a band of intermediate densities for shrubs along the edge.
        0.004 + 0.996 * smooth(0.36, 0.57, opening + shelter)
    }

    pub(super) fn biome(&self) -> f32 {
        let p = self.p;
        (0.57 * noise(p, 378.0, self.seed ^ 13)
            + 0.24 * noise(self.fold, 93.0, self.seed ^ 9)
            + 0.33 * smooth(-60.0, 235.0, self.elevation)
            - 0.14 * self.wetness)
            .clamp(0.0, 1.0)
    }
}

#[cfg(test)]
mod relief_tests {
    use super::*;

    #[test]
    fn drainage_and_cells_share_the_same_heights() {
        for seed in [0, 73, 4831, u32::MAX] {
            let small = Land::new(112, seed);
            let large = Land::new(352, seed);
            let mut min = f32::INFINITY;
            let mut max = f32::NEG_INFINITY;
            let mut meadow = 0;
            let mut forest = 0;
            for x in -32..32 {
                for z in -32..32 {
                    let p = Vec2::new(x as f32, z as f32) * 128.0;
                    let y = small.height(p);
                    assert_eq!(y.to_bits(), large.height(p).to_bits());
                    min = min.min(y);
                    max = max.max(y);
                    assert!(small.slope(p).is_finite());
                    let d = small.density(p);
                    assert!((0.0..=1.0).contains(&d));
                    assert!((0.0..=1.0).contains(&small.biome(p)));
                    meadow += usize::from(d < 0.08);
                    forest += usize::from(d > 0.85);
                }
            }
            assert!(max - min > 200.0 && meadow > 120 && forest > 600);
        }
    }
}
