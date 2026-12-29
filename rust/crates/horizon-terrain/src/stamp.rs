//! Whole landforms that are set on the land in one go: a mountain, a crater or whatever a height map shows.

use fastnoise_lite::{FastNoiseLite, FractalType, NoiseType};
use glam::Vec2;

use crate::brush::round;
use crate::{Area, HeightMap, Heights, Patch};

/// Landforms that need no file. Each is another one for every seed.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Form {
    #[default]
    Mountain,
    Ridge,
    Plateau,
    Crater,
    Dunes,
}

/// What a stamp does with the land that is there.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Blend {
    /// It lies on top.
    #[default]
    Add,
    /// It is taken away.
    Subtract,
    /// The higher one of both, for a mountain that rises out of the hills.
    Highest,
}

/// Where a stamp goes, in metres of the terrain.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Stamp {
    pub at: Vec2,
    pub size: Vec2,
    /// In radians.
    pub turn: f32,
    /// How high white is, above the ground at `at` for [`Blend::Highest`].
    pub height: f32,
    /// The part of the way from the middle to the edge over which it ends, from 0 to 1.
    pub fade: f32,
    pub blend: Blend,
}

/// Pixels of a form along each side.
const PIXELS: u32 = 257;

fn smooth(part: f32) -> f32 {
    let part = part.clamp(0.0, 1.0);
    part * part * (3.0 - 2.0 * part)
}

impl Form {
    pub fn map(self, seed: i32) -> HeightMap {
        let noise = |frequency: f32, kind: FractalType, by: i32| {
            let mut noise = FastNoiseLite::with_seed(seed.wrapping_mul(31).wrapping_add(by));
            noise.set_noise_type(Some(NoiseType::OpenSimplex2));
            noise.set_fractal_type(Some(kind));
            noise.set_fractal_octaves(Some(5));
            noise.set_frequency(Some(frequency));
            noise
        };
        let ridges = noise(1.6, FractalType::Ridged, 0);
        let hills = noise(2.2, FractalType::FBm, 1);
        let bends = noise(0.9, FractalType::FBm, 2);
        // From -1 to 1 along both sides.
        let height = |at: Vec2| {
            let bent = at + Vec2::new(bends.get_noise_2d(at.x, at.y), bends.get_noise_2d(at.x + 9.0, at.y - 7.0)) * 0.25;
            let sharp = ridges.get_noise_2d(bent.x, bent.y) * 0.5 + 0.5;
            let soft = hills.get_noise_2d(at.x, at.y);
            let away = at.length();
            match self {
                Self::Mountain => {
                    let cone = (1.0 - away).max(0.0);
                    cone.powf(1.3) * (0.55 + 0.45 * sharp) + 0.06 * soft * smooth(cone * 3.0)
                }
                Self::Ridge => {
                    let side = (1.0 - bent.y.abs() / 0.8).max(0.0) * smooth((1.0 - at.x.abs()) * 2.5);
                    side.powf(1.4) * (0.5 + 0.5 * sharp)
                }
                Self::Plateau => smooth((0.72 + 0.16 * soft - away) / 0.16) * (0.94 + 0.06 * soft),
                Self::Crater => {
                    let rim = 0.62 + 0.05 * soft;
                    // The floor lies as low as the land around it, since a map has nothing below 0.
                    if away < rim { smooth((away / rim - 0.45) / 0.55) } else { (1.0 - (away - rim) / (1.0 - rim)).max(0.0).powi(2) }
                }
                Self::Dunes => {
                    // Up slowly on one side and down steeply on the other, as the wind leaves them.
                    let wave = (at.x * 3.0 + bends.get_noise_2d(at.x * 0.7, at.y * 0.7) * 1.6).rem_euclid(1.0);
                    let dune = if wave < 0.72 { smooth(wave / 0.72) } else { 1.0 - smooth((wave - 0.72) / 0.28) };
                    dune * (0.7 + 0.3 * soft) * smooth((1.0 - away) * 2.5)
                }
            }
        };
        let place = |number: u32| number as f32 / (PIXELS - 1) as f32 * 2.0 - 1.0;
        let mut values: Vec<f32> = (0..PIXELS * PIXELS).map(|number| height(Vec2::new(place(number % PIXELS), place(number / PIXELS))).max(0.0)).collect();
        let highest = values.iter().copied().fold(1.0e-6, f32::max);
        values.iter_mut().for_each(|value| *value /= highest);
        HeightMap { size: [PIXELS; 2], values }
    }
}

impl Heights {
    /// Sets a map on the land and gives what undoes it. Only corners in `within` are changed. `None` if nothing is another height.
    pub fn stamp(&mut self, map: &HeightMap, stamp: &Stamp, within: Area) -> Option<Patch> {
        let Stamp { at, size, turn, height, fade, blend } = *stamp;
        if !(at.is_finite() && size.is_finite() && turn.is_finite() && height.is_finite()) || size.min_element() <= 0.0 {
            return None;
        }
        let cell = self.cell();
        let touched = Area::around(at / cell, size.length() * 0.5 / cell).overlap(&within);
        if touched.is_empty() {
            return None;
        }
        let before = self.clone();
        let (foot, back) = (self.height_at(at), Vec2::from_angle(-turn));
        let mut heights = Vec::new();
        self.read(touched, &mut heights);
        let wide = touched.size().x;
        for (number, now) in heights.iter_mut().enumerate() {
            let corner = touched.min + glam::IVec2::new(number as i32 % wide, number as i32 / wide);
            let place = back.rotate(corner.as_vec2() * cell - at) / (size * 0.5);
            let far = place.abs().max_element();
            if far >= 1.0 {
                continue;
            }
            let edge = smooth((1.0 - far) / fade.clamp(0.001, 1.0));
            let by = map.at(place * 0.5 + 0.5) * height;
            let new = match blend {
                Blend::Add => *now + by * edge,
                Blend::Subtract => *now - by * edge,
                Blend::Highest => *now + ((foot + by).max(*now) - *now) * edge,
            };
            if new != *now {
                *now = round(new);
            }
        }
        self.write(touched, &heights);
        self.tidy(touched);
        self.patch(&before, touched)
    }
}

#[cfg(test)]
mod tests {
    use glam::IVec2;

    use super::*;

    const ALL: Area = Area { min: IVec2::new(-64, -64), max: IVec2::new(65, 65) };
    const HILL: Stamp = Stamp { at: Vec2::new(8.0, 0.0), size: Vec2::splat(80.0), turn: 0.0, height: 30.0, fade: 0.1, blend: Blend::Add };

    #[test]
    fn every_form_is_whole_and_ends_at_its_edge() {
        for form in [Form::Mountain, Form::Ridge, Form::Plateau, Form::Crater, Form::Dunes] {
            let map = form.map(3);
            assert_eq!(map, form.map(3), "the same seed is the same land");
            assert_ne!(map, form.map(4));
            let highest = map.values.iter().copied().fold(0.0, f32::max);
            assert!(map.values.iter().all(|value| (0.0..=1.0).contains(value)) && highest == 1.0, "{form:?}");
            let mut heights = Heights::new(1.0);
            let mut patch = heights.stamp(&map, &HILL, ALL).expect("something");
            assert!((heights.range(ALL).1 - 30.0).abs() < 6.0, "{form:?}: {:?}", heights.range(ALL));
            assert_eq!(heights.height_at(Vec2::new(8.0, 41.0)), 0.0);
            heights.swap(&mut patch);
            assert_eq!(heights.range(ALL), (0.0, 0.0));
        }
    }

    #[test]
    fn it_lies_on_the_land_is_cut_out_or_rises_from_it() {
        let map = HeightMap::new([2, 2], vec![1.0; 4]).expect("a map");
        for (blend, middle) in [(Blend::Add, 35.0), (Blend::Subtract, -25.0), (Blend::Highest, 35.0)] {
            let mut heights = Heights::new(1.0);
            heights.write(ALL, &vec![5.0; ALL.count()]);
            heights.stamp(&map, &Stamp { blend, ..HILL }, ALL).expect("something");
            assert_eq!(heights.height_at(HILL.at), middle, "{blend:?}");
            assert_eq!(heights.height_at(Vec2::new(-60.0, 0.0)), 5.0);
        }
    }

    #[test]
    fn it_turns() {
        // High where x is large.
        let map = HeightMap::new([2, 2], vec![0.0, 1.0, 0.0, 1.0]).expect("a map");
        let mut heights = Heights::new(1.0);
        let turned = Stamp { at: Vec2::ZERO, turn: std::f32::consts::FRAC_PI_2, ..HILL };
        heights.stamp(&map, &turned, ALL).expect("something");
        assert!(heights.height_at(Vec2::new(0.0, 20.0)) > heights.height_at(Vec2::new(0.0, -20.0)) + 10.0);
    }
}
