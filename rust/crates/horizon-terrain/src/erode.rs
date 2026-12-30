//! Rain that washes a piece of land out: drops run down, take ground along where it is steep and lay it down where it is level. The way
//! a drop goes and what it carries follow Hans Theobald Beyer, "Implementation of a method for hydraulic erosion" (2015).

use glam::{IVec2, Vec2};

/// How much of its way a drop keeps where the ground would turn it.
const KEEPS: f32 = 0.1;
/// How much ground a drop carries, for its speed, its water and the slope.
const CARRIES: f32 = 6.0;
const LEAST_SLOPE: f32 = 0.01;
const TAKES: f32 = 0.3;
const LAYS: f32 = 0.3;
const DRIES: f32 = 0.02;
const FALLS: f32 = 4.0;
const STEPS: u32 = 48;
/// Cells to each side from which a drop takes ground. With fewer it would cut lines into the land.
const WIDE: i32 = 3;
/// Drops for each cell at an amount of 1, and never more than so many.
const DROPS: f32 = 0.9;
const MOST: usize = 400_000;
/// Land with more corners than this is washed out with half as many along each side, which leaves wider valleys and takes no longer.
const FINE: usize = 300_000;
/// How far a newly formed peak or hollow may stand out from all its neighbouring corners, in cells.
const CORNER_ALLOWANCE: f32 = 0.08;

/// Moves loose material down slopes steeper than `talus` degrees. Each pair exchanges material at most once per pass.
/// `weight` is that of `erode`.
pub(crate) fn thermal(heights: &mut [f32], size: IVec2, cell: f32, talus: f32, passes: f32, changes: &mut Vec<f32>, weight: &dyn Fn(usize) -> f32) {
    thermal_with_progress(heights, size, cell, talus, passes, changes, weight, &mut |_| true);
}

pub(crate) fn thermal_with_progress(heights: &mut [f32], size: IVec2, cell: f32, talus: f32, passes: f32, changes: &mut Vec<f32>, weight: &dyn Fn(usize) -> f32, progress: &mut dyn FnMut(f32) -> bool) -> bool {
    if !talus.is_finite() || !(0.0..90.0).contains(&talus) || !(passes > 0.0) || size.min_element() < 2 {
        return true;
    }
    if heights.len() > FINE && passes > 1.0 {
        return coarse(heights, size, cell, weight, |lower, size, cell| thermal_with_progress(lower, size, cell, talus, passes, changes, &|_| 1.0, &mut |at| progress(at * 0.85)))
            && progress(1.0);
    }
    let (wide, deep) = (size.x as usize, size.y as usize);
    let level = talus.to_radians().tan() * cell;
    let diagonal = level * std::f32::consts::SQRT_2;
    let before = heights.to_vec();
    changes.resize(heights.len(), 0.0);
    let count = passes.ceil() as usize;
    for pass in 0..count {
        if !progress(pass as f32 / count as f32) { return false; }
        let share = (passes - pass as f32).min(1.0) / 16.0;
        changes.fill(0.0);
        let mut move_ground = |from: usize, to: usize, limit: f32| {
            let rise = heights[from] - heights[to];
            let amount = (rise.abs() - limit).max(0.0).copysign(rise) * share;
            changes[from] -= amount;
            changes[to] += amount;
        };
        for z in 0..deep {
            for x in 0..wide {
                let from = z * wide + x;
                if x + 1 < wide { move_ground(from, from + 1, level); }
                if z + 1 == deep { continue; }
                move_ground(from, from + wide, level);
                if x > 0 { move_ground(from, from + wide - 1, diagonal); }
                if x + 1 < wide { move_ground(from, from + wide + 1, diagonal); }
            }
        }
        for (height, &change) in heights.iter_mut().zip(changes.iter()) {
            *height += change;
        }
    }
    for (index, (height, before)) in heights.iter_mut().zip(before).enumerate() {
        *height = before + (*height - before) * weight(index);
    }
    progress(1.0)
}

/// Numbers that look random and are the same on every system.
struct Dice(u64);

impl Dice {
    fn next(&mut self) -> f32 {
        // SplitMix64, by Sebastiano Vigna, in the public domain.
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut mixed = self.0;
        mixed = (mixed ^ (mixed >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        mixed = (mixed ^ (mixed >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        ((mixed ^ (mixed >> 31)) >> 40) as f32 / (1_u32 << 24) as f32
    }
}

/// Heights in cells, row after row.
struct Land<'a> {
    heights: &'a mut [f32],
    size: IVec2,
}

impl Land<'_> {
    fn number(&self, at: IVec2) -> usize {
        (at.y * self.size.x + at.x) as usize
    }

    /// The height at a place between four corners, and how it goes up along x and z.
    fn at(&self, place: Vec2) -> (f32, Vec2) {
        let corner = place.floor().as_ivec2();
        let (part, first) = (place - corner.as_vec2(), self.number(corner));
        let wide = self.size.x as usize;
        let [a, b, c, d] = [first, first + 1, first + wide, first + wide + 1].map(|number| self.heights[number]);
        let height = (a * (1.0 - part.x) + b * part.x) * (1.0 - part.y) + (c * (1.0 - part.x) + d * part.x) * part.y;
        (height, Vec2::new((b - a) * (1.0 - part.y) + (d - c) * part.y, (c - a) * (1.0 - part.x) + (d - b) * part.x))
    }

    fn is_in(&self, place: Vec2) -> bool {
        place.x >= 0.0 && place.y >= 0.0 && place.x < (self.size.x - 1) as f32 && place.y < (self.size.y - 1) as f32
    }

    fn lay(&mut self, place: Vec2, much: f32) {
        let corner = place.floor().as_ivec2();
        let part = place - corner.as_vec2();
        for (by, share) in [
            (IVec2::ZERO, (1.0 - part.x) * (1.0 - part.y)),
            (IVec2::X, part.x * (1.0 - part.y)),
            (IVec2::Y, (1.0 - part.x) * part.y),
            (IVec2::ONE, part.x * part.y),
        ] {
            let number = self.number(corner + by);
            self.heights[number] += much * share;
        }
    }

    fn take(&mut self, place: Vec2, much: f32) {
        let middle = place.floor().as_ivec2();
        let share = |at: IVec2| (WIDE as f32 - (at.as_vec2() - place).length()).max(0.0);
        let around = || (-WIDE..=WIDE).flat_map(|y| (-WIDE..=WIDE).map(move |x| IVec2::new(x, y)));
        let is_there = |at: &IVec2| at.x >= 0 && at.y >= 0 && at.x < self.size.x && at.y < self.size.y;
        let all: f32 = around().map(|by| middle + by).filter(is_there).map(share).sum();
        if all > 0.0 {
            for at in around().map(|by| middle + by) {
                if at.x >= 0 && at.y >= 0 && at.x < self.size.x && at.y < self.size.y {
                    let number = self.number(at);
                    self.heights[number] -= much * share(at) / all;
                }
            }
        }
    }

    fn drop(&mut self, mut place: Vec2) {
        let (mut along, mut speed, mut water, mut carried) = (Vec2::ZERO, 1.0_f32, 1.0_f32, 0.0_f32);
        for _ in 0..STEPS {
            let (height, up) = self.at(place);
            along = (along * KEEPS - up * (1.0 - KEEPS)).normalize_or_zero();
            let next = place + along;
            if !self.is_in(next) {
                // It takes along what it carries, or there would be a wall at the edge.
                return;
            }
            if along == Vec2::ZERO {
                break;
            }
            let by = self.at(next).0 - height;
            let most = (-by).max(LEAST_SLOPE) * speed * water * CARRIES;
            if by > 0.0 || carried > most {
                // Uphill it fills the hollow behind it.
                let laid = if by > 0.0 { by.min(carried) } else { (carried - most) * LAYS };
                carried -= laid;
                self.lay(place, laid);
            } else {
                // Never deeper than where it goes to, or it would dig a hole.
                let taken = ((most - carried) * TAKES).min(-by);
                carried += taken;
                self.take(place, taken);
            }
            speed = (speed * speed - by * FALLS).max(0.0).sqrt();
            water *= 1.0 - DRIES;
            place = next;
        }
        // What it still has stays where it dries up.
        self.lay(place, carried);
    }
}

/// Lets it rain on heights in metres, `size` corners along x and z. `amount` goes from 0 to 1. The same `seed` gives the same land.
/// `weight` says how much of the change each corner gets, and one with 0 stays as it is.
pub(crate) fn erode(heights: &mut [f32], size: IVec2, cell: f32, amount: f32, seed: u64, weight: &dyn Fn(usize) -> f32) {
    erode_with_progress(heights, size, cell, amount, seed, weight, &mut |_| true);
}

pub(crate) fn erode_with_progress(heights: &mut [f32], size: IVec2, cell: f32, amount: f32, seed: u64, weight: &dyn Fn(usize) -> f32, progress: &mut dyn FnMut(f32) -> bool) -> bool {
    if size.x < 4 || size.y < 4 || heights.len() != (size.x * size.y) as usize {
        return true;
    }
    if heights.len() > FINE {
        return coarse(heights, size, cell, weight, |lower, size, cell| erode_with_progress(lower, size, cell, amount, seed, &|_| 1.0, &mut |at| progress(at * 0.85)))
            && progress(1.0);
    }
    let (mut dice, within) = (Dice(seed), (size - 2).as_vec2());
    // A small brush has less than one drop in a frame, so the dice say whether there is one.
    let drops = ((heights.len() as f32 * DROPS * amount.clamp(0.0, 1.0) + dice.next()) as usize).min(MOST);
    if drops == 0 {
        return true;
    }
    let mut washed: Vec<f32> = heights.iter().map(|height| height / cell).collect();
    let mut land = Land { heights: &mut washed, size };
    for at in 0..drops {
        if at % 256 == 0 && !progress(at as f32 / drops as f32 * 0.9) { return false; }
        let place = Vec2::new(dice.next(), dice.next()) * within;
        land.drop(place);
    }
    if !progress(0.9) { return false; }
    apply_pass(heights, size, cell, weight, |corner, height| (washed[corner] - height / cell) * cell);
    progress(1.0)
}

/// Spreads sediment displacement, then limits isolated peaks and hollows caused by the rain. A channel whose
/// neighbouring corners washed out together can keep its depth. The original terrain's peaks and hollows are allowed.
/// The weight comes before the limit, because a change that fades out over a slope makes new peaks.
fn apply_pass(heights: &mut [f32], size: IVec2, cell: f32, weight: &dyn Fn(usize) -> f32, displacement: impl Fn(usize, f32) -> f32) {
    let width = size.x as usize;
    let length = heights.len();
    let beside = |index: usize| {
        let x = index % width;
        let left = if x > 0 { index - 1 } else { index };
        let right = if x + 1 < width { index + 1 } else { index };
        let top = index.checked_sub(width).unwrap_or(index);
        let bottom = if index + width < length { index + width } else { index };
        [left, right, top, bottom]
    };
    let changes: Vec<_> = heights.iter().enumerate().map(|(index, &height)| displacement(index, height)).collect();
    let washed: Vec<_> = heights.iter().enumerate().map(|(index, height)| {
        let around: f32 = beside(index).into_iter().map(|other| changes[other]).sum();
        height + (changes[index] * 4.0 + around) * 0.125 * weight(index)
    }).collect();
    let allowance = cell * CORNER_ALLOWANCE;
    let bounds = |corners: &[f32], neighbors: [usize; 4], index: usize| {
        neighbors.into_iter().filter(|&other| other != index).map(|other| corners[other])
            .fold((f32::INFINITY, f32::NEG_INFINITY), |(low, high), height| (low.min(height), high.max(height)))
    };
    let room: Vec<_> = heights.iter().enumerate().map(|(index, &height)| {
        let (low, high) = bounds(heights, beside(index), index);
        ((low - height).max(allowance), (height - high).max(allowance))
    }).collect();
    for (index, &(hollow, peak)) in room.iter().enumerate() {
        if weight(index) > 0.0 {
            let (low, high) = bounds(&washed, beside(index), index);
            heights[index] = washed[index].clamp(low - hollow, high + peak);
        }
    }
}

fn coarse(heights: &mut [f32], size: IVec2, cell: f32, weight: &dyn Fn(usize) -> f32, erode: impl FnOnce(&mut [f32], IVec2, f32) -> bool) -> bool {
    let half = (size + 1) / 2;
    let corner = |x: i32, y: i32| heights[(y * size.x + x) as usize];
    let before: Vec<f32> = (0..half.y).flat_map(|y| (0..half.x).map(move |x| (x, y))).map(|(x, y)| corner(x * 2, y * 2)).collect();
    let mut washed = before.clone();
    if !erode(&mut washed, half, cell * 2.0) { return false; }
    // What is finer than that stays, and only the difference goes over it.
    let by = |x: i32, y: i32| {
        let number = (y.min(half.y - 1) * half.x + x.min(half.x - 1)) as usize;
        washed[number] - before[number]
    };
    apply_pass(heights, size, cell, weight, |number, _| {
        let (x, y) = (number as i32 % size.x, number as i32 / size.x);
        let (left, top) = (x / 2, y / 2);
        let (right, bottom) = (left + x % 2, top + y % 2);
        (by(left, top) + by(right, top) + by(left, bottom) + by(right, bottom)) * 0.25
    });
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scree_rolls_off_steep_slopes_and_stops_on_shallow_ones() {
        let size = IVec2::splat(9);
        let mut changes = vec![];
        let mut peak = vec![0.0; 81];
        peak[40] = 10.0;
        let mut steep_angle = peak.clone();
        thermal(&mut peak, size, 1.0, 35.0, 12.0, &mut changes, &|_| 1.0);
        thermal(&mut steep_angle, size, 1.0, 80.0, 12.0, &mut changes, &|_| 1.0);
        assert!(peak[40] < steep_angle[40] && steep_angle[40] < 10.0);
        assert!(peak[39] > 0.0);
        assert!((peak[41] - peak[39]).abs() < 1e-6 && (peak[31] - peak[39]).abs() < 1e-6);
        assert!((peak.iter().sum::<f32>() - 10.0).abs() < 1e-4);

        let slope: Vec<_> = (0..81).map(|i| (i % 9) as f32 * 0.25).collect();
        let mut stable = slope.clone();
        thermal(&mut stable, size, 1.0, 35.0, 12.0, &mut changes, &|_| 1.0);
        assert_eq!(stable, slope);
    }
}
