//! Shapes that are given in metres: a hill so high, a floor at a level, a slope from here to there. A brush is for a hand that
//! sees what it does, and this is for whoever knows the numbers, such as a tool or a generator.

use glam::{Vec2, Vec3};

use crate::brush::round;
use crate::erode::{erode_with_progress, thermal_with_progress};
use crate::{Area, BLOCK, Brush, Falloff, Heights, Patch, Stroke, Tool};

/// What happens to the land along a line.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Shape {
    /// It goes up by so many metres, or down by less than nothing.
    Raise(f32),
    /// It goes to the height that the line has there.
    Reach,
    /// It loses what stands out from the ground around it, a little at 0 and almost everything at 1.
    Smooth(f32),
    /// It becomes steps of so many metres, level on top and steep between them.
    Terrace(f32),
    /// Rain washes it out, a little at 0 and as after a long time at 1. The same number is the same rain.
    Erode(f32, u64),
    /// Scree settles on slopes of `talus` degrees or less. `amount` is from 0 to 1.
    Thermal { amount: f32, talus: f32 },
}

/// The part of a step that is level.
const LEVEL: f32 = 0.7;

pub(crate) fn terrace(height: f32, step: f32) -> f32 {
    let steps = height / step;
    let up = ((steps - steps.floor() - LEVEL) / (1.0 - LEVEL)).clamp(0.0, 1.0);
    (steps.floor() + up * up * (3.0 - 2.0 * up)) * step
}

/// How far from the line it goes, in metres.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Reach {
    /// Up to here all of it happens.
    pub full: f32,
    /// From there on less and less, until nothing happens after so many metres more.
    pub fade: f32,
}

impl Reach {
    fn weight(&self, away: f32) -> f32 {
        if away <= self.full { 1.0 } else { Falloff::Soft.weight((away - self.full) / self.fade.max(1e-6)) }
    }
}

/// How often a brush goes over a place for a Smooth of 1.
const PASSES: f32 = 12.0;
/// The seconds that it rests at each step.
const REST: f32 = 0.1;

impl Heights {
    /// Shapes the land along a `line`, or around the one place in it, and gives what undoes it. Only corners in `within` are
    /// changed. `None` if nothing is another height.
    pub fn shape(&mut self, shape: Shape, line: &[Vec3], reach: Reach, within: Area) -> Option<Patch> {
        self.shape_with_progress(shape, line, reach, within, &mut |_| true)
    }

    /// The same operation, with progress from 0 to 1 for erosion. Returning false cancels erosion before it writes.
    pub fn shape_with_progress(&mut self, shape: Shape, line: &[Vec3], reach: Reach, within: Area, progress: &mut dyn FnMut(f32) -> bool) -> Option<Patch> {
        let numbers = [reach.full, reach.fade].into_iter().chain(line.iter().flat_map(|at| at.to_array()));
        if line.is_empty() || !numbers.into_iter().all(f32::is_finite) {
            return None;
        }
        let far = (reach.full + reach.fade).max(1.5 * self.cell());
        if let Shape::Smooth(amount) = shape {
            return self.smooth(line, far, amount.clamp(0.0, 1.0), within);
        }
        if let Shape::Erode(amount, seed) = shape {
            if !amount.is_finite() { return None; }
            return self.wash_out(line, reach, within, progress, |heights, size, cell, weight, progress| {
                erode_with_progress(heights, size, cell, amount, seed, weight, progress)
            });
        }
        if let Shape::Thermal { amount, talus } = shape {
            if !amount.is_finite() { return None; }
            return self.wash_out(line, reach, within, progress, |heights, size, cell, weight, progress| {
                thermal_with_progress(heights, size, cell, talus, amount.clamp(0.0, 1.0) * PASSES, &mut Vec::new(), weight, progress)
            });
        }
        if matches!(shape, Shape::Terrace(step) if !(step >= 0.01)) {
            return None;
        }
        let before = self.clone();
        let cell = self.cell();
        let around = |at: &Vec3| Area::around(Vec2::new(at.x, at.z) / cell, far / cell);
        let touched = line.iter().map(around).fold(Area::EMPTY, |all, one| all.join(&one)).overlap(&within);
        let mut heights = Vec::new();
        for block in touched.squares(BLOCK) {
            let area = Area::new(block * BLOCK, (block + 1) * BLOCK).overlap(&touched);
            // Most of the blocks around a long line are far away from it.
            let (low, high) = (area.min.as_vec2() * cell, (area.max - 1).as_vec2() * cell);
            let middle = (low + high) * 0.5;
            if area.is_empty() || nearest(line, middle).0 > far + low.distance(high) * 0.5 {
                continue;
            }
            self.read(area, &mut heights);
            let wide = area.size().x as usize;
            for (number, height) in heights.iter_mut().enumerate() {
                let corner = area.min + glam::IVec2::new((number % wide) as i32, (number / wide) as i32);
                let (away, level) = nearest(line, corner.as_vec2() * cell);
                let weight = reach.weight(away);
                let new = match shape {
                    Shape::Raise(by) => *height + by * weight,
                    Shape::Terrace(step) => *height + (terrace(*height, step) - *height) * weight,
                    _ => *height + (level - *height) * weight,
                };
                if weight > 0.0 && new != *height {
                    *height = round(new);
                }
            }
            self.write(area, &heights);
        }
        self.tidy(touched);
        self.patch(&before, touched)
    }

    fn wash_out(&mut self, line: &[Vec3], reach: Reach, within: Area, progress: &mut dyn FnMut(f32) -> bool,
        weather: impl FnOnce(&mut [f32], glam::IVec2, f32, &dyn Fn(usize) -> f32, &mut dyn FnMut(f32) -> bool) -> bool) -> Option<Patch> {
        let cell = self.cell();
        let far = (reach.full + reach.fade).max(1.5 * cell);
        let around = |at: &Vec3| Area::around(Vec2::new(at.x, at.z) / cell, far / cell);
        let touched = line.iter().map(around).fold(Area::EMPTY, |all, one| all.join(&one)).overlap(&within);
        if touched.is_empty() || !progress(0.0) {
            return None;
        }
        let (before, size) = (self.clone(), touched.size());
        let mut heights = Vec::new();
        self.read(touched, &mut heights);
        let mut washed = heights.clone();
        let weight = |number: usize| {
            let corner = touched.min + glam::IVec2::new(number as i32 % size.x, number as i32 / size.x);
            reach.weight(nearest(line, corner.as_vec2() * cell).0)
        };
        if !weather(&mut washed, size, cell, &weight, &mut |at| progress(0.1 + at * 0.8)) { return None; }
        for (height, new) in heights.iter_mut().zip(washed) {
            if new.is_finite() && new != *height {
                *height = round(new);
            }
        }
        if !progress(1.0) { return None; }
        self.write(touched, &heights);
        self.tidy(touched);
        self.patch(&before, touched)
    }

    fn smooth(&mut self, line: &[Vec3], radius: f32, amount: f32, within: Area) -> Option<Patch> {
        let flat: Vec<Vec2> = line.iter().map(|at| Vec2::new(at.x, at.z)).collect();
        let brush = Brush { tool: Tool::Smooth, radius, strength: 1.0, ..Default::default() };
        let mut stroke = Stroke::begin(self, brush, within, flat[0], 0);
        for _ in 0..(amount * PASSES).ceil().max(1.0) as u32 {
            stroke.go(self, flat[0], REST);
            for ends in flat.windows(2) {
                let steps = (ends[0].distance(ends[1]) / (radius * 0.25)).ceil().clamp(1.0, 4096.0);
                for step in 1..=steps as i32 {
                    stroke.go(self, ends[0].lerp(ends[1], step as f32 / steps), REST);
                }
            }
        }
        stroke.end(self)
    }
}

/// How far a place is from a line, and how high the line is there.
fn nearest(line: &[Vec3], place: Vec2) -> (f32, f32) {
    let flat = |at: Vec3| Vec2::new(at.x, at.z);
    let mut best = (flat(line[0]).distance(place), line[0].y);
    for ends in line.windows(2) {
        let (from, along) = (flat(ends[0]), flat(ends[1]) - flat(ends[0]));
        let share = ((place - from).dot(along) / along.length_squared().max(1e-12)).clamp(0.0, 1.0);
        let away = (from + along * share).distance(place);
        if away < best.0 {
            best = (away, ends[0].y + (ends[1].y - ends[0].y) * share);
        }
    }
    best
}

#[cfg(test)]
mod tests {
    use super::*;

    const ALL: Area = Area { min: glam::IVec2::new(-256, -256), max: glam::IVec2::new(257, 257) };

    fn at(heights: &Heights, x: f32, z: f32) -> f32 {
        heights.height_at(Vec2::new(x, z))
    }

    #[test]
    fn a_hill_is_as_high_as_it_was_asked_for_and_undone_in_one() {
        let mut heights = Heights::new(0.5);
        let reach = Reach { full: 0.0, fade: 20.0 };
        let mut patch = heights.shape(Shape::Raise(4.0), &[Vec3::new(10.0, 0.0, -5.0)], reach, ALL).expect("a hill");
        assert_eq!(at(&heights, 10.0, -5.0), 4.0);
        assert!(at(&heights, 20.0, -5.0) > 1.0 && at(&heights, 20.0, -5.0) < 4.0);
        assert_eq!((at(&heights, 31.0, -5.0), at(&heights, 10.0, 16.0)), (0.0, 0.0));
        heights.swap(&mut patch);
        assert_eq!(heights.range(ALL), (0.0, 0.0));
    }

    #[test]
    fn a_slope_goes_evenly_from_one_height_to_the_other() {
        let mut heights = Heights::new(1.0);
        let line = [Vec3::new(0.0, 2.0, 0.0), Vec3::new(40.0, 10.0, 0.0)];
        heights.shape(Shape::Reach, &line, Reach { full: 3.0, fade: 4.0 }, ALL).expect("a slope");
        for (x, height) in [(0.0, 2.0), (10.0, 4.0), (20.0, 6.0), (40.0, 10.0)] {
            assert!((at(&heights, x, 0.0) - height).abs() < 0.01, "{x}: {}", at(&heights, x, 0.0));
            assert!((at(&heights, x, 3.0) - height).abs() < 0.01, "beside {x}: {}", at(&heights, x, 3.0));
        }
        assert_eq!(at(&heights, 20.0, 8.0), 0.0);
        // The same once more changes nothing.
        assert!(heights.shape(Shape::Reach, &line, Reach { full: 3.0, fade: 0.0 }, ALL).is_none());
    }

    #[test]
    fn what_stands_out_goes_away_and_the_rest_stays() {
        let mut heights = Heights::new(1.0);
        heights.shape(Shape::Raise(5.0), &[Vec3::ZERO], Reach { full: 0.0, fade: 3.0 }, ALL);
        heights.shape(Shape::Raise(5.0), &[Vec3::new(60.0, 0.0, 0.0)], Reach { full: 0.0, fade: 3.0 }, ALL);
        let whole = Reach { full: 0.0, fade: 20.0 };
        heights.shape(Shape::Smooth(1.0), &[Vec3::ZERO], whole, ALL).expect("something smoother");
        assert!(at(&heights, 0.0, 0.0) < 1.5, "{}", at(&heights, 0.0, 0.0));
        assert_eq!(at(&heights, 60.0, 0.0), 5.0);
    }

    #[test]
    fn a_hill_becomes_steps() {
        let mut heights = Heights::new(0.5);
        let whole = Reach { full: 40.0, fade: 0.0 };
        heights.shape(Shape::Raise(12.0), &[Vec3::ZERO], Reach { full: 0.0, fade: 30.0 }, ALL);
        heights.shape(Shape::Terrace(3.0), &[Vec3::ZERO], whole, ALL).expect("steps");
        let mut all = Vec::new();
        heights.read(Area::new(glam::IVec2::splat(-50), glam::IVec2::splat(51)), &mut all);
        let level = all.iter().filter(|height| (**height / 3.0 - (**height / 3.0).round()).abs() < 0.01).count();
        assert!(level * 2 > all.len(), "{level} of {} are level", all.len());
        assert!(heights.shape(Shape::Terrace(0.0), &[Vec3::ZERO], whole, ALL).is_none());
    }

    #[test]
    fn rain_does_not_leave_single_corner_spikes_on_the_village_hill() {
        // Replays the first world-tools grade on its 256 m terrain at half-metre spacing.
        let ridge = [Vec3::new(-60.0, 0.0, -70.0), Vec3::new(40.0, 0.0, -80.0)];
        let mut before = Heights::new(0.5);
        before.shape(Shape::Raise(14.0), &ridge, Reach { full: 0.0, fade: 45.0 }, ALL).unwrap();
        before.shape(Shape::Raise(-5.0), &[Vec3::new(70.0, 0.0, 50.0)], Reach { full: 0.0, fade: 28.0 }, ALL).unwrap();
        let old = {
            let mut heights = vec![];
            before.read(ALL, &mut heights);
            heights
        };
        let reach = Reach { full: 35.0, fade: 15.0 };
        let width = ALL.size().x as usize;
        for seed in [1, 17, 101] {
            let mut heights = before.clone();
            let mut patch = heights.shape(Shape::Erode(0.6, seed), &ridge, reach, ALL).unwrap();
            let mut washed = vec![];
            heights.read(ALL, &mut washed);
            let changed = old.iter().zip(&washed).filter(|(old, new)| (*old - *new).abs() > 0.01).count();
            let spike = |index: usize| {
                let (low, high) = [index - 1, index + 1, index - width, index + width].into_iter()
                    .map(|other| washed[other]).fold((f32::MAX, f32::MIN), |(low, high), height| (low.min(height), high.max(height)));
                (washed[index] - high).max(low - washed[index]).max(0.0)
            };
            let highest = (1..width - 1).flat_map(|z| (1..width - 1).map(move |x| z * width + x)).map(spike).fold(0.0, f32::max);
            eprintln!("Village hill, seed {seed}: {changed} corners changed by over 1 cm, largest isolated spike {highest:.3} m");
            assert!(changed > 2048, "the hill still erodes");
            assert!(highest < 0.09, "isolated spike of {highest:.3} m");
            heights.swap(&mut patch);
            assert_eq!(heights, before);
        }
    }

    #[test]
    fn rain_cuts_valleys_and_keeps_the_ground_that_there_is() {
        let hill = || {
            let mut heights = Heights::new(1.0);
            heights.shape(Shape::Raise(30.0), &[Vec3::ZERO], Reach { full: 0.0, fade: 60.0 }, ALL);
            heights
        };
        let rain = |heights: &mut Heights, seed| heights.shape(Shape::Erode(1.0, seed), &[Vec3::ZERO], Reach { full: 90.0, fade: 10.0 }, ALL);
        let (mut heights, mut again) = (hill(), hill());
        let mut patch = rain(&mut heights, 1).expect("another land");
        rain(&mut again, 1);
        assert_eq!(heights, again, "the same rain");
        let sum = |heights: &Heights| {
            let mut all = Vec::new();
            heights.read(ALL, &mut all);
            all.iter().map(|height| f64::from(*height)).sum::<f64>()
        };
        let (was, is) = (sum(&hill()), sum(&heights));
        assert!((is / was - 1.0).abs() < 0.02, "{was} and {is}");
        let round: Vec<f32> = (0..72).map(|number| Vec2::from_angle(number as f32 * 5.0_f32.to_radians()) * 30.0).map(|place| heights.height_at(place)).collect();
        let (low, high) = round.iter().fold((f32::MAX, f32::MIN), |(low, high), height| (low.min(*height), high.max(*height)));
        eprintln!("Rain cut {:.3} m of relief around the hill and kept {:.2}% of the ground", high - low, 100.0 * is / was);
        assert!(high - low > 0.5, "it is still as round as before, {low} to {high}");
        heights.swap(&mut patch);
        assert_eq!(heights, hill());
    }

    #[test]
    fn nothing_beyond_the_terrain_and_nothing_that_is_no_number() {
        let mut heights = Heights::new(1.0);
        let small = Area::new(glam::IVec2::splat(-4), glam::IVec2::splat(5));
        heights.shape(Shape::Raise(1.0), &[Vec3::ZERO], Reach { full: 50.0, fade: 1.0 }, small).expect("all of it");
        assert_eq!((at(&heights, 4.0, 4.0), at(&heights, 6.0, 0.0)), (1.0, 0.0));
        assert!(heights.shape(Shape::Raise(1.0), &[], Reach { full: 1.0, fade: 1.0 }, small).is_none());
        assert!(heights.shape(Shape::Raise(1.0), &[Vec3::NAN], Reach { full: 1.0, fade: 1.0 }, small).is_none());
    }
}
