//! Which way hair faces and how much of the light from all around arrives at each point of a strand. Both come from the hair around the
//! point, in cells of 4 mm, so they change with each stroke of a brush. The file has them for the hair as it was made, calculated in the
//! same way by the script that makes a groom.
//!
//! [`Shading`] calculates them for the hair of the file and for the changed hair, and adds the difference to what is in the file. So hair
//! that has nothing changed around it keeps its values to the last bit.

use std::sync::Arc;

use glam::Vec3;

use super::field::{CELL, Grid, HeadField, each_part};
use super::style::{HairShade, HairStyle, follow, left};
use super::Groom;

/// Meters across a strand, for how much light it stops.
const WIDE: f32 = 7.0e-5;
/// What a cell of the head stops, as hair would in a meter. Nothing comes through it.
const HEAD: f32 = 2250.0;
/// Directions from which light comes.
const WAYS: usize = 32;
/// How far from a point the hair in its light is looked at, and how many meters each look stands for.
const REACHES: [(f32, f32); 11] = [
    (0.005, 0.004), (0.009, 0.004), (0.013, 0.004), (0.017, 0.004), (0.021, 0.004), (0.025, 0.004), (0.029, 0.004), (0.033, 0.004),
    (0.043, 0.014), (0.056, 0.014), (0.071, 0.014),
];
/// What differs by less than that has nothing changed around it.
const SAME: f32 = 1.0e-3;

/// Calculates the [`HairShade`] of changed hair. One is made for a groom and used for all changes to it.
#[derive(Debug)]
pub struct Shading {
    groom: Arc<Groom>,
    head: Arc<HeadField>,
    /// What comes out for the hair of the file.
    before: Shaded,
}

#[derive(Debug)]
struct Shaded {
    normals: Vec<Vec3>,
    openness: Vec<f32>,
}

impl Shading {
    /// Takes as long as [`shade`](Self::shade).
    pub fn new(groom: Arc<Groom>, head: Arc<HeadField>) -> Self {
        let places: Vec<_> = (0..groom.places.len()).map(|at| groom.place(at)).collect();
        let before = shaded(&groom, &head, &places, None);
        Self { groom, head, before }
    }

    pub fn head(&self) -> &Arc<HeadField> {
        &self.head
    }

    /// Takes several threads about a tenth of a second for the hair of a whole head, so a tool does it in the background when the mouse
    /// button is released. Nothing comes out for a style of another groom.
    pub fn shade(&self, style: &HairStyle) -> Option<HairShade> {
        if !style.fits(&self.groom) {
            return None;
        }
        let groom = &*self.groom;
        let now = shaded(groom, &self.head, &follow(groom, style), Some(style));
        let normals = now.normals.iter().zip(&self.before.normals).zip(&groom.normals).map(|((now, before), own)| {
            let more = *now - *before;
            // Where two opposite directions meet, the one in the file stays.
            let sum = unfold(*own) + more;
            if more.length() < SAME || sum.length() < SAME { *own } else { fold(sum) }
        });
        let openness = now.openness.iter().zip(&self.before.openness).zip(&groom.openness).map(|((now, before), own)| {
            let more = *now - *before;
            if more.abs() < SAME { *own } else { (f32::from(*own) + more * 255.0).round() as u8 }
        });
        Some(HairShade { normals: normals.collect(), openness: openness.collect() })
    }
}

/// A direction from two bytes, as in hair.wgsl.
pub(crate) fn unfold([u, v]: [u8; 2]) -> Vec3 {
    let [x, y] = [u, v].map(|value| f32::from(value) / 255.0 * 2.0 - 1.0);
    let z = 1.0 - x.abs() - y.abs();
    let under = (-z).max(0.0);
    Vec3::new(x - under.copysign(x), y - under.copysign(y), z).normalize()
}
pub(crate) fn fold(way: Vec3) -> [u8; 2] {
    let p = way / way.abs().element_sum().max(1.0e-9);
    let [x, y] = if p.z >= 0.0 { [p.x, p.y] } else { [(1.0 - p.y.abs()).copysign(p.x), (1.0 - p.x.abs()).copysign(p.y)] };
    [x, y].map(|value| ((value * 0.5 + 0.5) * 255.0).round() as u8)
}

fn shaded(groom: &Groom, head: &HeadField, places: &[Vec3], style: Option<&HairStyle>) -> Shaded {
    let mut hair = Grid::<f32>::around(groom, places);
    deposit(groom, places, style, &mut hair);
    let mut hair = blurred(&hair, 1);
    let share = WIDE / CELL.powi(3);
    let (steps, size, low) = (hair.steps(), hair.size, hair.low);
    let mut solid = hair.like();
    // The head has a grid of its own, whose cells lie on these.
    let is_head = |x: usize, at: usize| {
        let place = low + (Vec3::new(x as f32, (at / size[2]) as f32, (at % size[2]) as f32) + 0.5) * CELL;
        head.solid.cell(place).is_some_and(|cell| head.solid.all[head.solid.at(cell)])
    };
    each_part(&mut hair.all, steps[0], |_, slab| slab.iter_mut().for_each(|hair| *hair *= share));
    each_part(&mut solid.all, steps[0], |x, slab| {
        for (at, solid) in slab.iter_mut().enumerate() {
            *solid = (hair.all[x * steps[0] + at] / 40.0).min(1.0) + if is_head(x, at) { 1.5 } else { 0.0 };
        }
    });
    each_part(&mut hair.all, steps[0], |x, slab| slab.iter_mut().enumerate().filter(|(at, _)| is_head(x, *at)).for_each(|(_, hair)| *hair = HEAD));
    for _ in 0..3 {
        solid = blurred(&solid, 3);
    }

    let ways: [Vec3; WAYS] = std::array::from_fn(|at| {
        let k = at as f32 + 0.5;
        let z = 1.0 - 2.0 * k / WAYS as f32;
        let (sin, cos) = (k * 2.39996).sin_cos();
        Vec3::new(cos, sin, 0.0) * (1.0 - z * z).sqrt() + Vec3::Z * z
    });
    let mut all = vec![(Vec3::ZERO, 0.0); places.len()];
    each_part(&mut all, groom.points as usize, |strand, points| {
        for (at, (normal, open)) in points.iter_mut().enumerate() {
            let place = places[strand * groom.points as usize + at];
            *normal = -slope(&solid, place).normalize_or(Vec3::NEG_Y);
            let (mut light, mut whole) = (0.0, 0.0);
            for way in ways {
                let share = (normal.dot(way) * 0.5 + 0.5).clamp(0.0, 1.0);
                let depth: f32 = REACHES.iter().map(|(reach, wide)| hair.all[hair.at(hair.nearest(place + way * *reach))] * wide).sum();
                light += share * (-0.55 * depth).exp();
                whole += share;
            }
            *open = light / whole;
        }
    });
    let (normals, openness) = all.into_iter().unzip();
    Shaded { normals, openness }
}

/// Meters of strand in each cell. What is cut off isn't there any more, and what has grown beyond the tip in the file isn't counted.
fn deposit(groom: &Groom, places: &[Vec3], style: Option<&HairStyle>, hair: &mut Grid<f32>) {
    /// A segment is longer than a cell.
    const PARTS: usize = 3;
    let long = groom.points as usize;
    for (strand, points) in places.chunks_exact(long).enumerate() {
        let (end, density) = style.map_or((1.0, 1.0), |style| left(&groom.follows[strand], style));
        let end = end * (long - 1) as f32;
        for (at, ends) in points.windows(2).enumerate() {
            let meters = ends[0].distance(ends[1]) * density / PARTS as f32;
            for part in 0..PARTS {
                let share = (part as f32 + 0.5) / PARTS as f32;
                if at as f32 + share <= end
                    && let Some(cell) = hair.cell(ends[0].lerp(ends[1], share))
                {
                    let cell = hair.at(cell);
                    hair.all[cell] += meters;
                }
            }
        }
    }
}

/// The mean of each cell and `reach` more to both sides, along each axis. Around the grid there is nothing.
fn blurred(grid: &Grid<f32>, reach: usize) -> Grid<f32> {
    let [_, y, z] = grid.size;
    let (steps, share) = (grid.steps(), 1.0 / (2 * reach + 1) as f32);
    let mut from = grid.clone();
    for axis in 0..3 {
        let mut to = from.like();
        each_part(&mut to.all, steps[0], |x, slab| {
            for shift in 0..=2 * reach {
                // A piece without a break along the axis, moved by `shift - reach` cells.
                let mut add = |into: usize, first: usize, long: usize| {
                    let from = &from.all[first..first + long];
                    slab[into..into + long].iter_mut().zip(from).for_each(|(to, from)| *to += from * share);
                };
                let (back, on) = (reach.saturating_sub(shift), shift.saturating_sub(reach));
                let here = x * steps[0];
                match axis {
                    0 if x >= back && x + on < grid.size[0] => add(0, (x + on - back) * steps[0], steps[0]),
                    0 => {}
                    1 if back + on < y => add(back * z, here + on * z, (y - back - on) * z),
                    2 if back + on < z => (0..y).for_each(|row| add(row * z + back, here + row * z + on, z - back - on)),
                    _ => {}
                }
            }
        });
        from = to;
    }
    from
}

/// How the values grow around the cell of a place.
fn slope(grid: &Grid<f32>, place: Vec3) -> Vec3 {
    let cell = grid.nearest(place);
    let (at, steps) = (grid.at(cell), grid.steps());
    Vec3::from(std::array::from_fn(|axis| {
        let before = if cell[axis] > 0 { at - steps[axis] } else { at };
        let after = if cell[axis] + 1 < grid.size[axis] { at + steps[axis] } else { at };
        grid.all[after] - grid.all[before]
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A row of cells of which one has something, blurred by hand.
    #[test]
    fn a_blur_spreads_evenly_along_each_axis() {
        let mut grid = Grid::<f32> { low: Vec3::ZERO, size: [5, 6, 7], all: vec![0.0; 210] };
        let middle = grid.at([2, 0, 3]);
        grid.all[middle] = 27.0;
        let blurred = blurred(&grid, 1);
        for (x, y, z) in (0..5).flat_map(|x| (0..6).flat_map(move |y| (0..7).map(move |z| (x, y, z)))) {
            let is_near = (1..=3).contains(&x) && y <= 1 && (2..=4).contains(&z);
            let value = blurred.all[blurred.at([x, y, z])];
            assert!((value - if is_near { 1.0 } else { 0.0 }).abs() < 1e-5, "{value} at {x} {y} {z}");
        }
    }

    #[test]
    fn two_bytes_hold_a_direction() {
        for at in 0..=255u8 {
            for other in 0..=255u8 {
                let way = unfold([at, other]);
                assert!(unfold(fold(way)).dot(way) > 0.999, "{at} {other}");
            }
        }
        assert!(unfold(fold(Vec3::NEG_Z)).dot(Vec3::NEG_Z) > 0.99);
    }
}
