//! What grows on a model by itself.

use glam::{IVec3, Vec3};

use crate::cells::{Cell, Cells};
use crate::chance::Chance;
use crate::paint::Paint;

/// Where something grows, and how much of it. All lengths and directions are in the space of the model.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Growth {
    /// How much of the surface it covers where it likes to be, from 0 to 1.
    pub amount: f32,
    /// The most metres above `foot` that it climbs on the sides, in tongues of different height. Infinite for everywhere.
    pub max_height: f32,
    /// The height of the ground.
    pub foot: f32,
    /// Up, 1 long. A model may lie on its side.
    pub up: Vec3,
    /// How much it likes what faces up, from 0 to 1.
    pub top_faces: f32,
    /// How much more of it there is on the side that faces `damp`, from 0 to 1.
    pub damp_side: f32,
    /// Away from the sun, 1 long.
    pub damp: Vec3,
    /// Metres from one patch to the next. 0 for a cover without patches.
    pub patch_size: f32,
    pub seed: u32,
}

impl Default for Growth {
    fn default() -> Self {
        Self {
            amount: 0.0,
            max_height: 2.0,
            foot: 0.0,
            up: Vec3::Y,
            top_faces: 0.5,
            damp_side: 0.5,
            damp: Vec3::NEG_Z,
            patch_size: 0.8,
            seed: 0,
        }
    }
}

impl Growth {
    /// How much grows at a place of the surface, from 0 to 1.
    #[must_use]
    pub fn at(&self, cell: &Cell) -> f32 {
        let amount = self.amount.clamp(0.0, 1.0);
        if amount == 0.0 {
            return 0.0;
        }
        let rises = cell.normal.dot(self.up);
        let low = if self.max_height.is_finite() {
            let up_dot = cell.at.dot(self.up);
            let height = up_dot - self.foot;
            // It climbs higher in some places than in others, and highest where it is damp. The upper half of that gets thinner. So
            // it ends in no line around a house.
            let beside = (cell.at - self.up * (0.6 * up_dot)) / (1.5 * self.patch_size.max(0.4));
            let tongue = smooth(0.2, 0.8, 0.7 * noise(beside, self.seed ^ 0x9d) + 0.3 * noise(beside * 3.1, self.seed ^ 0x2f));
            let highest = self.max_height.max(1e-3) * (0.3 + 0.7 * tongue.max(cell.nook));
            1.0 - ((height / highest - 0.5) * 2.0).clamp(0.0, 1.0)
        } else {
            1.0
        };
        let top = smooth(0.3, 0.8, rises) * self.top_faces.clamp(0.0, 1.0);
        // Nothing falls on what faces down.
        let likes = low.max(top) * (1.0 - 0.7 * smooth(0.3, 0.9, -rises));
        let likes = likes + (1.0 - likes) * 0.6 * cell.nook * low.sqrt();
        let away = 1.0 - self.damp_side.clamp(0.0, 1.0) * (0.5 - 0.5 * cell.normal.dot(self.damp));
        // With the full amount everything is covered where it likes to be, with little of it only the best places are.
        let wants = likes * away;
        if wants <= 0.0 {
            return 0.0;
        }
        let patches = if self.patch_size > 0.0 {
            let at = cell.at / self.patch_size;
            0.65 * noise(at, self.seed) + 0.35 * noise(at * 2.7, self.seed ^ 0x51)
        } else {
            0.5
        };
        smooth(-0.12, 0.12, patches * 0.76 + 0.12 - (1.0 - amount * wants.sqrt()))
    }

    /// The same with what somebody has painted.
    #[must_use]
    pub fn with(&self, cells: &Cells, number: IVec3, paint: &Paint) -> f32 {
        let amount = cells.get(number).map_or(0.0, |cell| self.at(cell));
        (amount + paint.more(number)).clamp(0.0, 1.0)
    }
}

fn smooth(low: f32, high: f32, value: f32) -> f32 {
    let t = ((value - low) / (high - low)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// Soft noise from 0 to 1, the same on every computer.
fn noise(at: Vec3, seed: u32) -> f32 {
    let low = at.floor();
    let part = at - low;
    let part = part * part * (3.0 - 2.0 * part);
    let base = low.as_ivec3();
    let x = [(base.x as u32).wrapping_mul(0x9e37_79b1), (base.x.wrapping_add(1) as u32).wrapping_mul(0x9e37_79b1)];
    let y = [(base.y as u32).wrapping_mul(0x85eb_ca77), (base.y.wrapping_add(1) as u32).wrapping_mul(0x85eb_ca77)];
    let z = [(base.z as u32).wrapping_mul(0xc2b2_ae3d), (base.z.wrapping_add(1) as u32).wrapping_mul(0xc2b2_ae3d)];
    let corner = |ix: usize, iy: usize, iz: usize| Chance::of(seed, 7, x[ix] ^ y[iy] ^ z[iz]).share();
    let along = |iy: usize, iz: usize| corner(0, iy, iz) + (corner(1, iy, iz) - corner(0, iy, iz)) * part.x;
    let level = |iz: usize| along(0, iz) + (along(1, iz) - along(0, iz)) * part.y;
    level(0) + (level(1) - level(0)) * part.z
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cells::tests::block;

    fn share(growth: &Growth, is_counted: impl Fn(&Cell) -> bool) -> f32 {
        let (points, faces) = block(Vec3::new(-3.0, 0.0, -2.0), Vec3::new(3.0, 5.0, 2.0));
        let cells = Cells::new(&points, &faces, 0.1);
        let counted: Vec<_> = cells.iter().filter(|(_, cell)| is_counted(cell)).map(|(_, cell)| growth.at(cell)).collect();
        assert!(counted.len() > 100);
        counted.iter().sum::<f32>() / counted.len() as f32
    }

    #[test]
    fn the_amount_goes_from_nothing_to_a_whole_cover() {
        let cover = |amount| {
            let growth = Growth { amount, max_height: f32::INFINITY, damp_side: 0.0, ..Default::default() };
            share(&growth, |cell| cell.normal.y.abs() < 0.1)
        };
        let shares = [0.0, 0.25, 0.5, 0.75, 1.0].map(cover);
        assert!(shares[0] == 0.0 && shares[4] > 0.99 && shares.is_sorted(), "{shares:?}");
        assert!((0.2..0.8).contains(&shares[2]), "{shares:?}");
    }

    #[test]
    fn it_likes_the_foot_the_top_and_the_damp_side() {
        let growth = Growth { amount: 0.7, ..Default::default() };
        let side = |cell: &Cell| cell.normal.y.abs() < 0.1;
        let low = share(&growth, |cell| side(cell) && cell.at.y < 1.0);
        let high = share(&growth, |cell| side(cell) && cell.at.y > 2.1);
        let top = share(&growth, |cell| cell.normal.y > 0.9);
        assert!(low > 0.2 && high == 0.0 && top > 0.1, "{low} {high} {top}");
        let [damp, dry] = [-1.0, 1.0].map(|way| share(&growth, |cell| cell.normal.z * way > 0.9 && cell.at.y < 1.0));
        assert!(damp > dry * 1.3, "{damp} and {dry}");
    }

    #[test]
    fn it_ends_in_no_line_around_a_house() {
        let growth = Growth { amount: 1.0, damp_side: 0.0, ..Default::default() };
        let (points, faces) = block(Vec3::ZERO, Vec3::new(20.0, 4.0, 2.0));
        let cells = Cells::new(&points, &faces, 0.1);
        let ends: Vec<f32> = (0..20)
            .map(|x| {
                let on_wall = |cell: &&Cell| cell.normal.z > 0.9 && cell.at.x as i32 == x && growth.at(cell) > 0.5;
                cells.iter().map(|(_, cell)| cell).filter(on_wall).map(|cell| cell.at.y).fold(0.0, f32::max)
            })
            .collect();
        let (low, high) = ends.iter().fold((f32::MAX, 0.0_f32), |(low, high), end| (low.min(*end), high.max(*end)));
        assert!(high - low > 0.5 && high < 2.0, "{ends:?}");
    }

    #[test]
    fn another_seed_gives_other_patches_and_the_same_one_the_same() {
        let (points, faces) = block(Vec3::ZERO, Vec3::splat(2.0));
        let cells = Cells::new(&points, &faces, 0.1);
        let grown = |seed| {
            let growth = Growth { amount: 0.6, seed, ..Default::default() };
            let mut all: Vec<_> = cells.iter().map(|(number, cell)| (number.to_array(), growth.at(cell))).collect();
            all.sort_by_key(|(number, _)| *number);
            all
        };
        assert!(grown(1) == grown(1) && grown(1) != grown(2));
    }
}
