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

// Distance up the side of a fold, from zero in the valley to one at the crest.
fn flank(turns: f32) -> f32 {
    1.0 - 2.0 * (turns - turns.floor() - 0.5).abs()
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
    hollow: f32,
    fold: Vec2,
    mountain: Mountain,
}

// Height above the drainage surface, the loose apron below a cliff,
// and water running down a cleft. All three use the same cut.
#[derive(Default)]
struct Mountain {
    rise: f32,
    scree: f32,
    runoff: f32,
}

impl Mountain {
    fn at_bank(&self, distance: f32) -> f32 {
        self.rise * smooth(24.0, super::water::VALLEY, distance)
    }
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
        let r = flank(fold.y / 1792.0 + self.phase);
        let uplift = 121.0 + 292.0 * noise(fold, 1420.0, s ^ 37);
        let base = 255.0 * (noise(p, 2660.0, s ^ 123) - 0.5);
        let shoulder = noise(fold, 482.0, s ^ 373);
        // Shorter spurs cross the main range at an angle. A saddle in
        // one range can reveal the crest of the other behind it.
        let across = 0.86 * fold.x - 0.51 * fold.y + 310.0 * (shoulder - 0.5);
        let spur = flank(across / 1064.0 - 1.73 * self.phase);
        let rise = (37.0 + 129.0 * shoulder) * smooth(0.03, 0.58, r);
        let foothills = 69.0 * (shoulder - 0.5) + rise * (smooth(0.0, 1.0, spur) - 0.34);
        // Expose a hard bed on parts of the flank. Its upper lip wanders
        // across the contour and ends where the bed thins out.
        let bed = noise(q, 276.0, s ^ 211);
        let lip = 0.43 + 0.25 * shoulder + 0.10 * (bed - 0.5);
        let thickness = 0.20 * uplift * smooth(0.35, 0.81, bed);
        let cliff = smooth(lip - 0.042, lip + 0.042, r);
        let wall = (uplift - thickness) * smooth(0.0, 1.0, r) + thickness * cliff;
        let elevation = base + foothills + wall - 93.0;
        // The population pass only needs a broad measure of exposure.
        // Collision, rock and tree limits use the actual carved slope.
        let grade = (uplift - thickness) * 6.0 * r * (1.0 - r) / 896.0
            + rise * 3.0 * spur * (1.0 - spur) / 532.0;
        // Smaller cuts share the main channel at the foot. Higher on the
        // flank their paths diverge. Fade the incision out on the valley floor
        // where the water network takes over, and at the watershed.
        let bend = noise(fold * Vec2::new(1.0, 0.62), 102.0, s ^ 407);
        let flow = fold.x + 84.0 * (bend - 0.5);
        let main = noise(Vec2::new(flow, fold.y * 0.28), 121.0, s ^ 89) - 0.5;
        let cut = noise(Vec2::new(flow, fold.y * 0.31), 54.0, s ^ 409) - 0.5;
        let split = smooth(0.08, 0.74, r);
        let trunk = 1.0 - smooth(0.0, 0.21, (main + 0.19 * cut).abs());
        let feeder = 1.0 - smooth(0.0, 0.165, (main + (0.19 + 1.26 * split) * cut).abs());
        let depth = smooth(0.015, 0.27, r) * (1.0 - smooth(0.59, 0.99, r));
        let hollow = depth * trunk.max(feeder * (1.0 - 0.47 * split));
        let elevation = elevation - hollow * (7.0 + 19.0 * grade) * (1.21 - 0.72 * r);
        let rain = noise(p, 356.0, s ^ 53);
        let wetness = (0.65 - 0.48 * r + 0.56 * (rain - 0.5)).clamp(0.0, 1.0);
        // A resistant cap connects the high parts of each divide. The
        // cross folds continue below the main crest as overlapping spurs.
        let high = smooth(136.0, 276.0, elevation) * smooth(0.42, 0.85, r);
        let mut mountain = Mountain::default();
        if high > 0.0 {
            let offset = 136.0 * (bed - 0.5) + 65.0 * (spur - 0.5) + 161.0 * (shoulder - 0.5);
            let tooth = flank((fold.x + offset) / 442.0 + self.phase);
            let rib = flank((across + 93.0 * (bed - 0.5)) / 656.0 + self.phase);
            let crest = ((r - 0.64) / 0.36).max(0.0);
            let cross = ((rib - 0.55) / 0.45).max(0.0) * smooth(0.58, 0.93, r);
            let ridge = crest.max(0.84 * cross);
            let notch = noise(fold * Vec2::new(1.0, 0.45), 76.0, s ^ 238) - 0.5;
            let cap = (0.48 * uplift + 48.0 + 40.0 * spur) * (0.25 + 0.75 * r);
            let top = (51.0 + 83.0 * tooth + 68.0 * shoulder + 63.0 * notch) * ridge * (0.37 + 0.63 * ridge);
            // Beds dip across the ridge. The mouths of the gullies widen
            // downslope as fallen rock spreads across the foot of the wall.
            let band = 0.94 * r + 0.12 * (bed - 0.5) + 0.04 * notch;
            let strata = smooth(0.645, 0.68, band) + smooth(0.74, 0.76, band) + smooth(0.856, 0.882, band);
            let ledges = 22.0 * (strata - 3.0 * smooth(0.57, 0.96, band));
            let cleft = 1.0 - smooth(0.0, 0.43, tooth + 0.23 * notch);
            let incision = cleft * (0.37 + 0.47 * rib) + hollow * 0.72;
            let foot = 0.735 + 0.11 * (bed - 0.5);
            let fan = smooth(foot - 0.15, foot, r) * (1.0 - smooth(foot, foot + 0.05, r))
                * smooth(0.0, 0.8, incision + 1.9 * (foot - r));
            mountain.rise = high * (cap + top + ledges - 35.0 * incision + 19.0 * fan);
            mountain.scree = high * fan;
            mountain.runoff = high * incision.min(1.0);
        }
        // The same fault breaks the lower flanks into shelves. A gradual
        // tread and a short riser meet with matching slopes at each join.
        let flank = smooth(0.42, 0.53, grade) * smooth(0.26, 0.36, r);
        if flank > 0.0 {
            let seam = noise(Vec2::new(flow, fold.y * 0.21), 23.0, s ^ 448) - 0.5;
            let bed_level = (elevation + 28.0 * (bed - 0.5) + 8.0 * cut + 4.0 * seam) / 15.0;
            let layer = bed_level - bed_level.floor();
            let shelf = 9.7 * (smooth(0.39, 0.67, layer) - layer);
            let groove = 1.0 - smooth(0.0, 0.18, (seam + 0.29 * cut).abs());
            mountain.rise += flank * (shelf - groove * (3.0 + 4.6 * hollow));
            mountain.runoff = mountain.runoff.max(flank * groove);
        }
        Hillside { p, seed: s, rain, elevation, grade, wetness, hollow, fold, mountain }
    }

    /// Rise per meter along world X and Z, before carving channels and banks.
    pub fn slope(&self, p: Vec2) -> Vec2 {
        let diff = |d| self.height(p + d) - self.height(p - d);
        Vec2::new(diff(Vec2::X), diff(Vec2::Y)) * 0.5
    }

    // Route and level the water on the valley before adding resistant
    // beds. The bed of a river must not move when the cap erodes.
    pub(super) fn watershed(&self, p: Vec2) -> f32 {
        self.hillside(p).watershed()
    }

    pub fn height(&self, p: Vec2) -> f32 {
        self.hillside(p).height(f32::INFINITY)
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
    pub(super) fn height(&self, bank: f32) -> f32 {
        self.watershed() + self.mountain.at_bank(bank)
    }

    pub(super) fn deposits(&self, bank: f32) -> (f32, f32) {
        let strength = smooth(24.0, super::water::VALLEY, bank);
        (strength * self.mountain.scree, strength * self.mountain.runoff)
    }

    fn watershed(&self) -> f32 {
        let p = self.p;
        self.elevation
            + 10.0 * (noise(self.fold, 104.0, self.seed ^ 61) - 0.5)
            + 2.1 * (noise(p, 34.0, self.seed ^ 73) - 0.5)
    }

    pub(super) fn density(&self) -> f32 {
        let p = self.p;
        let s = self.seed;
        // A clearing follows the long axis of the hill. Break its rim
        // into fingers of trees and gaps a few crowns wide.
        let hillside = noise(self.fold * Vec2::new(0.78, 1.23), 201.0, s);
        let stand = noise(p, 84.0, s ^ 72);
        let grove = noise(self.fold, 29.0, s ^ 74);
        let fringe = noise(p, 11.0, s ^ 75);
        let shelter = 0.15 * (self.wetness - 0.4) + 0.055 * smooth(0.14, 0.36, self.grade)
            - 0.12 * smooth(250.0, 435.0, self.elevation);
        let border = 0.57 * hillside + 0.26 * stand + 0.17 * grove + shelter + 0.105 * self.hollow;
        let rim = border + 0.10 * (fringe - 0.5);
        let wood = smooth(0.43, 0.546, rim);
        let hollow = smooth(0.74, 0.93, 1.0 - grove + 0.16 * (0.5 - fringe));
        let island = smooth(0.80, 0.97, grove + 0.15 * (fringe - 0.5)) * smooth(0.29, 0.46, border);
        let density = (wood * (1.0 - hollow)).max(island);
        // A thin fringe leaves room for isolated trees without scattering
        // the same number through the centre of every meadow.
        let lone = 0.024 * smooth(0.27, 0.44, rim) * smooth(0.35, 0.8, fringe);
        density + (1.0 - density) * lone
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
    fn small_gaps_and_wide_meadows_break_up_the_same_wood() {
        let land = Land::new(112, 4831);
        let mut gaps = 0;
        let mut meadows = 0;
        for z in -12..12 {
            let mut width = None;
            for x in -384..384 {
                let p = Vec2::new(8.0 * x as f32, 131.0 * z as f32);
                if land.density(p) < 0.18 {
                    if let Some(metres) = &mut width {
                        *metres += 8;
                    }
                } else {
                    // Exclude openings clipped by either end of the transect.
                    gaps += usize::from(matches!(width, Some(16..=48)));
                    meadows += usize::from(matches!(width, Some(120..)));
                    width = Some(0);
                }
            }
        }
        assert!(gaps > 10 && meadows > 10, "{gaps} gaps, {meadows} meadows");
    }

    #[test]
    fn upper_beds_do_not_move_channels_or_low_openings() {
        let land = Land::new(112, 4831);
        let mut raised = 0;
        for z in -32..32 {
            for x in -32..32 {
                let p = 128.0 * Vec2::new(x as f32, z as f32);
                let side = land.hillside(p);
                let bed = land.watershed(p);
                let top = land.height(p);
                raised += usize::from(top > bed + 90.0);
                assert_eq!(side.height(-5.0), bed);
                assert_eq!(side.height(24.0), bed);
                assert_eq!(side.deposits(24.0), (0.0, 0.0));
                assert_eq!(side.height(super::super::water::VALLEY), top);
                assert!((side.height(60.0) - (top + bed) * 0.5).abs() < 0.0001);
            }
        }
        assert!(raised > 10);
        for center in [Vec2::new(224.0, -736.0), Vec2::new(480.0, 288.0), Vec2::new(151.0, 315.0)] {
            for offset in [Vec2::ZERO, Vec2::X, Vec2::Y, -Vec2::X, -Vec2::Y] {
                let p = center + offset;
                assert_eq!(land.height(p), land.watershed(p));
            }
        }
    }

    #[test]
    fn extending_the_world_keeps_the_same_heights() {
        for seed in [0, 73, 4831, u32::MAX] {
            let small = Land::new(112, seed);
            let large = Land::new(352, seed);
            let mut min = f32::INFINITY;
            let mut max = f32::NEG_INFINITY;
            let mut scarps = 0;
            let mut meadow = 0;
            let mut forest = 0;
            for x in -32..32 {
                for z in -32..32 {
                    let p = Vec2::new(x as f32, z as f32) * 128.0;
                    let y = small.height(p);
                    assert_eq!(y.to_bits(), large.height(p).to_bits());
                    min = min.min(y);
                    max = max.max(y);
                    let slope = small.slope(p);
                    assert!(slope.is_finite());
                    scarps += usize::from(slope.length() > 0.85);
                    let d = small.density(p);
                    assert!((0.0..=1.0).contains(&d));
                    assert!((0.0..=1.0).contains(&small.biome(p)));
                    meadow += usize::from(d < 0.08);
                    forest += usize::from(d > 0.85);
                }
            }
            assert!(max - min > 300.0 && meadow > 120 && forest > 600);
            // The connected crests expose more rock than the former
            // rounded hills. Leave at least 72% of the world below the
            // rock threshold while retaining the meadow and bank checks.
            assert!(scarps > 5 && scarps * 100 <= 28 * 4096, "seed {seed}, {scarps} steep samples");
        }
    }
}
