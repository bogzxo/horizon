//! How much of one kind there is all over a surface, as a renderer reads it: what grows by itself and what is painted in one.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use glam::{IVec3, Vec3};
use rustc_hash::FxHashMap;

use crate::cells::{Cells, NEIGHBORS, around};
use crate::grow::Growth;
use crate::paint::{CELLS, Paint, Patch, SIDE, key_of};

/// A brick with one cell more on each side, as its outermost cells look there.
const WIDE: i32 = SIDE + 2;
const WIDE_CELLS: usize = (WIDE * WIDE * WIDE) as usize;
const WIDE_NEIGHBOR_STRIDES: [isize; 26] = [
    -1 - WIDE as isize - (WIDE * WIDE) as isize, -(WIDE as isize) - (WIDE * WIDE) as isize, 1 - WIDE as isize - (WIDE * WIDE) as isize,
    -1 - (WIDE * WIDE) as isize, -(WIDE * WIDE) as isize, 1 - (WIDE * WIDE) as isize,
    -1 + WIDE as isize - (WIDE * WIDE) as isize, WIDE as isize - (WIDE * WIDE) as isize, 1 + WIDE as isize - (WIDE * WIDE) as isize,
    -1 - WIDE as isize, -(WIDE as isize), 1 - WIDE as isize,
    -1, 1,
    -1 + WIDE as isize, WIDE as isize, 1 + WIDE as isize,
    -1 - WIDE as isize + (WIDE * WIDE) as isize, -(WIDE as isize) + (WIDE * WIDE) as isize, 1 - WIDE as isize + (WIDE * WIDE) as isize,
    -1 + (WIDE * WIDE) as isize, (WIDE * WIDE) as isize, 1 + (WIDE * WIDE) as isize,
    -1 + WIDE as isize + (WIDE * WIDE) as isize, WIDE as isize + (WIDE * WIDE) as isize, 1 + WIDE as isize + (WIDE * WIDE) as isize,
];

/// From 0 for nothing to 255 for a whole cover, in bricks of 8 x 8 x 8 cells. A brick that isn't there has nothing. The cells beside
/// the surface have the mean of their neighbours on it, so a value between two cells is right up to the surface.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Cover {
    bricks: BTreeMap<[i32; 3], Arc<[u8; CELLS]>>,
}

impl Cover {
    #[must_use]
    pub fn new(cells: &Cells, growth: &Growth, paint: &Paint) -> Self {
        let mut cover = Self::default();
        if cells.is_empty() {
            return cover;
        }
        let has_paint = !paint.is_empty();
        // Evaluate each occupied cell once and scatter it into the 1..8 bricks whose WIDE window sees it.
        let mut buckets: FxHashMap<IVec3, (bool, Vec<(u16, f32)>)> = FxHashMap::default();
        for (number, cell) in cells.iter() {
            let base = growth.at(cell);
            let amount = if has_paint { (base + paint.more(number)).clamp(0.0, 1.0) } else { base.clamp(0.0, 1.0) };
            let key = number.div_euclid(IVec3::splat(SIDE));
            let inside = number.rem_euclid(IVec3::splat(SIDE));
            let (dx0, dx1) = (if inside.x == 0 { -1 } else { 0 }, if inside.x == SIDE - 1 { 1 } else { 0 });
            let (dy0, dy1) = (if inside.y == 0 { -1 } else { 0 }, if inside.y == SIDE - 1 { 1 } else { 0 });
            let (dz0, dz1) = (if inside.z == 0 { -1 } else { 0 }, if inside.z == SIDE - 1 { 1 } else { 0 });
            for dz in dz0..=dz1 {
                let wz = inside.z + 1 - dz * SIDE;
                for dy in dy0..=dy1 {
                    let wy = inside.y + 1 - dy * SIDE;
                    for dx in dx0..=dx1 {
                        let wx = inside.x + 1 - dx * SIDE;
                        let idx = (wx + WIDE * (wy + WIDE * wz)) as u16;
                        let bucket = buckets.entry(key + IVec3::new(dx, dy, dz)).or_insert_with(|| (false, Vec::new()));
                        bucket.0 |= amount > 0.0;
                        bucket.1.push((idx, amount));
                    }
                }
            }
        }
        for (key, (has_positive, samples)) in buckets {
            if !has_positive {
                continue;
            }
            if let Some(brick) = Self::brick_from_samples(&samples) {
                cover.bricks.insert(key.to_array(), brick);
            }
        }
        cover
    }

    /// Brings it up to date after a stroke that has changed what `patch` has. Gives the first cell of each brick that is another one
    /// now, also of those that are gone.
    pub fn follow(&mut self, cells: &Cells, growth: &Growth, paint: &Paint, patch: &Patch) -> Vec<IVec3> {
        self.renew(cells, growth, paint, patch.keys().collect())
    }

    fn renew(&mut self, cells: &Cells, growth: &Growth, paint: &Paint, touched: BTreeSet<[i32; 3]>) -> Vec<IVec3> {
        // The cells at the edge of a brick count for those beside it.
        let beside = |key: &[i32; 3]| NEIGHBORS.into_iter().chain([IVec3::ZERO]).map(|beside| (IVec3::from_array(*key) + beside).to_array()).collect::<Vec<_>>();
        let keys: BTreeSet<_> = touched.iter().flat_map(beside).collect();
        let mut changed = Vec::new();
        for key in keys {
            let first = IVec3::from_array(key) * SIDE;
            let brick = Self::brick(first, cells, growth, paint);
            let is_other = self.bricks.get(&key) != brick.as_ref();
            if is_other {
                changed.push(first);
                match brick {
                    Some(brick) => self.bricks.insert(key, brick),
                    None => self.bricks.remove(&key),
                };
            }
        }
        changed
    }

    fn brick(first: IVec3, cells: &Cells, growth: &Growth, paint: &Paint) -> Option<Arc<[u8; CELLS]>> {
        let has_paint = !paint.is_empty();
        let mut samples = Vec::new();
        let mut has_positive = false;
        for z in 0..WIDE {
            for y in 0..WIDE {
                for x in 0..WIDE {
                    let cell = first + IVec3::new(x - 1, y - 1, z - 1);
                    if let Some(surface) = cells.get(cell) {
                        let base = growth.at(surface);
                        let amount = if has_paint { (base + paint.more(cell)).clamp(0.0, 1.0) } else { base.clamp(0.0, 1.0) };
                        has_positive |= amount > 0.0;
                        samples.push(((x + WIDE * (y + WIDE * z)) as u16, amount));
                    }
                }
            }
        }
        if !has_positive {
            return None;
        }
        Self::brick_from_samples(&samples)
    }

    fn brick_from_samples(samples: &[(u16, f32)]) -> Option<Arc<[u8; CELLS]>> {
        let mut on_surface = [f32::NAN; WIDE_CELLS];
        let mut near = [false; CELLS];
        for &(idx, amount) in samples {
            on_surface[idx as usize] = amount;
            let at = i32::from(idx);
            let wx = at % WIDE;
            let wy = (at / WIDE) % WIDE;
            let wz = at / (WIDE * WIDE);
            let x0 = (wx - 2).max(0);
            let x1 = wx.min(SIDE - 1);
            let y0 = (wy - 2).max(0);
            let y1 = wy.min(SIDE - 1);
            let z0 = (wz - 2).max(0);
            let z1 = wz.min(SIDE - 1);
            for iz in z0..=z1 {
                for iy in y0..=y1 {
                    let row = (SIDE * (iy + SIDE * iz)) as usize;
                    for ix in x0..=x1 {
                        near[row + ix as usize] = true;
                    }
                }
            }
        }
        let mut brick = [0u8; CELLS];
        let mut any = false;
        for iz in 0..SIDE {
            for iy in 0..SIDE {
                let row = (SIDE * (iy + SIDE * iz)) as usize;
                let wide_row = (WIDE * ((iy + 1) + WIDE * (iz + 1))) as usize;
                for ix in 0..SIDE {
                    let inner = row + ix as usize;
                    if !near[inner] {
                        continue;
                    }
                    let p = wide_row + (ix + 1) as usize;
                    let own = on_surface[p];
                    let amount = if !own.is_nan() {
                        own
                    } else {
                        let (mut sum, mut count) = (0.0f32, 0.0f32);
                        for stride in WIDE_NEIGHBOR_STRIDES {
                            let neighbor = on_surface[(p as isize + stride) as usize];
                            if !neighbor.is_nan() {
                                sum += neighbor;
                                count += 1.0;
                            }
                        }
                        if count == 0.0 { 0.0 } else { sum / count }
                    };
                    let value = (amount * 255.0).round() as u8;
                    brick[inner] = value;
                    any |= value != 0;
                }
            }
        }
        any.then(|| Arc::new(brick))
    }

    /// Cells along a side of a brick, and with one more on each side.
    pub const SIDE: i32 = SIDE;
    pub const WIDE: i32 = WIDE;

    /// A brick with one cell more on each side, so that a value between two cells never needs another brick. `None` where all of it
    /// is nothing. A brick that has nothing itself may have some beside a neighbour.
    #[must_use]
    pub fn texels(&self, first: IVec3) -> Option<Vec<u8>> {
        let key = key_of(first).0;
        // Most are alone in the air or have nothing around them.
        let (own, is_alone) = (self.bricks.get(&key), !around().any(|beside| self.bricks.contains_key(&(IVec3::from_array(key) + beside).to_array())));
        if own.is_none() && is_alone {
            return None;
        }
        let mut texels = vec![0; (WIDE * WIDE * WIDE) as usize];
        for (at, texel) in texels.iter_mut().enumerate() {
            let at = at as i32;
            let cell = IVec3::new(at % WIDE, at / WIDE % WIDE, at / WIDE / WIDE) - 1;
            let is_inside = cell.min_element() >= 0 && cell.max_element() < SIDE;
            *texel = if is_inside {
                own.map_or(0, |brick| brick[key_of(cell).1])
            } else {
                let (key, inside) = key_of(first + cell);
                self.bricks.get(&key).map_or(0, |brick| brick[inside])
            };
        }
        texels.iter().any(|texel| *texel != 0).then_some(texels)
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.bricks.is_empty()
    }

    /// The first cell of each brick with the values of its cells, x the fastest and z the slowest.
    pub fn bricks(&self) -> impl Iterator<Item = (IVec3, &[u8; CELLS])> {
        self.bricks.iter().map(|(key, brick)| (IVec3::from_array(*key) * SIDE, &**brick))
    }

    /// The values of the brick with this first cell.
    #[must_use]
    pub fn brick_at(&self, first: IVec3) -> Option<&[u8; CELLS]> {
        self.bricks.get(&key_of(first).0).map(|brick| &**brick)
    }

    /// How much there is in a cell, from 0 to 1.
    #[must_use]
    pub fn get(&self, cell: IVec3) -> f32 {
        let (key, inside) = key_of(cell);
        self.bricks.get(&key).map_or(0.0, |brick| f32::from(brick[inside]) / 255.0)
    }

    /// The same at a place between the middles of eight cells that are `size` metres wide, as a renderer has it.
    #[must_use]
    pub fn at(&self, place: Vec3, size: f32) -> f32 {
        let place = place / size - 0.5;
        let (low, part) = (place.floor(), place - place.floor());
        (0..8)
            .map(|corner| {
                let up = IVec3::new(corner & 1, corner >> 1 & 1, corner >> 2);
                let share = Vec3::select(up.cmpeq(IVec3::ONE), part, 1.0 - part);
                self.get(low.as_ivec3() + up) * share.element_product()
            })
            .sum()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cells::tests::block;
    use crate::paint::{Brush, Mode};

    fn house() -> Cells {
        let (points, faces) = block(Vec3::new(-2.0, 0.0, -1.0), Vec3::new(2.0, 3.0, 1.0));
        Cells::new(&points, &faces, 0.08)
    }

    #[test]
    fn a_whole_cover_is_whole_everywhere_on_the_surface() {
        let growth = Growth { amount: 1.0, max_height: f32::INFINITY, patch_size: 0.0, damp_side: 0.0, ..Default::default() };
        let cells = house();
        let cover = Cover::new(&cells, &growth, &Paint::default());
        // Not below it, where less grows.
        for (_, cell) in cells.iter().filter(|(_, cell)| cell.at.y > 0.2) {
            let amount = cover.at(cell.at, cells.size());
            assert!(amount > 0.95, "{amount} at {}", cell.at);
        }
        assert!(Cover::new(&cells, &Growth::default(), &Paint::default()).is_empty());
    }

    #[test]
    fn a_stroke_changes_only_the_bricks_around_it() {
        let (cells, growth) = (house(), Growth { amount: 0.6, ..Default::default() });
        let mut paint = Paint::default();
        let mut cover = Cover::new(&cells, &growth, &paint);
        let whole = cover.bricks().count();
        let reached = cells.reach(Vec3::new(0.0, 2.5, 1.0), Vec3::Z, 0.4);
        let mut patch = Patch::default();
        let mut brush = Brush { strength: 0.8, radius: 0.4, ..Default::default() };
        for mode in [Mode::Add, Mode::Remove] {
            brush.mode = mode;
            for _ in 0..4 {
                paint.dab(&reached, &brush, &mut patch);
            }
            let changed = cover.follow(&cells, &growth, &paint, &patch);
            assert!(!changed.is_empty() && changed.len() < whole / 2, "{} of {whole}", changed.len());
            assert_eq!(cover, Cover::new(&cells, &growth, &paint));
            let amount = cover.at(Vec3::new(0.0, 2.5, 1.0), cells.size());
            assert!(if mode == Mode::Add { amount > 0.9 } else { amount < 0.1 }, "{mode:?} {amount}");
        }
        paint.swap(&mut patch);
        cover.follow(&cells, &growth, &paint, &patch);
        assert_eq!(cover, Cover::new(&cells, &growth, &Paint::default()));
    }

    #[test]
    fn scattered_cover_matches_brick_by_brick_renew() {
        let cells = house();
        let growth = Growth { amount: 0.72, max_height: 2.3, damp_side: 0.4, seed: 11, ..Default::default() };
        let mut paint = Paint::default();
        let reached = cells.reach(Vec3::new(0.0, 1.8, 1.0), Vec3::Z, 0.5);
        paint.dab(&reached, &Brush { mode: Mode::Add, strength: 0.7, radius: 0.5, ..Default::default() }, &mut Patch::default());
        let touched: BTreeSet<_> = cells.iter().map(|(cell, _)| key_of(cell).0).collect();
        let mut expected = Cover::default();
        expected.renew(&cells, &growth, &paint, touched);
        assert_eq!(Cover::new(&cells, &growth, &paint), expected);
    }

    #[test]
    fn house_of_750_triangles_grows_moss_and_ivy_fast() {
        use std::time::Instant;
        use crate::climb::{Climbing, climb};
        use crate::places::{Sowing, places};

        // 10 m x 8 m x 6 m house subdivided into ~750 triangles.
        let (mut points, mut faces) = (Vec::new(), Vec::new());
        let (w, d, h) = (10.0f32, 8.0f32, 6.0f32);
        let divs = 8u32;
        let mut add_quad_grid = |origin: Vec3, u_axis: Vec3, v_axis: Vec3| {
            let base = points.len() as u32;
            for iy in 0..=divs {
                for ix in 0..=divs {
                    points.push(origin + u_axis * (ix as f32 / divs as f32) + v_axis * (iy as f32 / divs as f32));
                }
            }
            let stride = divs + 1;
            for iy in 0..divs {
                for ix in 0..divs {
                    let a = base + iy * stride + ix;
                    let b = a + 1;
                    let c = a + stride;
                    let d = c + 1;
                    faces.push([a, b, d]);
                    faces.push([a, d, c]);
                }
            }
        };
        add_quad_grid(Vec3::new(0.0, 0.0, 0.0), Vec3::new(w, 0.0, 0.0), Vec3::new(0.0, h, 0.0));
        add_quad_grid(Vec3::new(w, 0.0, d), Vec3::new(-w, 0.0, 0.0), Vec3::new(0.0, h, 0.0));
        add_quad_grid(Vec3::new(0.0, 0.0, d), Vec3::new(0.0, 0.0, -d), Vec3::new(0.0, h, 0.0));
        add_quad_grid(Vec3::new(w, 0.0, 0.0), Vec3::new(0.0, 0.0, d), Vec3::new(0.0, h, 0.0));
        add_quad_grid(Vec3::new(0.0, h, 0.0), Vec3::new(w, 0.0, 0.0), Vec3::new(0.0, 0.0, d));
        add_quad_grid(Vec3::new(0.0, 0.0, d), Vec3::new(w, 0.0, 0.0), Vec3::new(0.0, 0.0, -d));
        assert_eq!(faces.len(), 768);

        let t0 = Instant::now();
        let cells = Cells::new(&points, &faces, 0.08);
        let t_cells = t0.elapsed();
        let moss = Growth { amount: 0.7, max_height: 3.0, seed: 1, ..Default::default() };
        let ivy = Growth { amount: 0.65, max_height: 5.5, seed: 2, ..Default::default() };
        let t1 = Instant::now();
        let moss_cover = Cover::new(&cells, &moss, &Paint::default());
        let ivy_cover = Cover::new(&cells, &ivy, &Paint::default());
        let t_covers = t1.elapsed();
        let t2 = Instant::now();
        let tufts = places(&points, &faces, &Sowing { spacing: 0.16, seed: 1, ..Default::default() });
        let t_places = t2.elapsed();
        let t3 = Instant::now();
        let strands = climb(&cells, &[], &Climbing { length: 4.0, spacing: 0.11, seed: 2, ..Default::default() });
        let t_climb = t3.elapsed();
        let total = t0.elapsed();
        println!(
            "768-tri house ({} cells): cells={:.1} ms, 2x cover={:.1} ms, places({} pts)={:.1} ms, climb({} pts)={:.1} ms, total={:.1} ms",
            cells.len(),
            t_cells.as_secs_f64() * 1000.0,
            t_covers.as_secs_f64() * 1000.0,
            tufts.len(),
            t_places.as_secs_f64() * 1000.0,
            strands.len(),
            t_climb.as_secs_f64() * 1000.0,
            total.as_secs_f64() * 1000.0,
        );
        assert!(!moss_cover.is_empty() && !ivy_cover.is_empty() && !tufts.is_empty() && !strands.is_empty());
        assert!(total < std::time::Duration::from_secs(2), "768-tri house growth took {:.1} ms (limit 2000 ms)", total.as_secs_f64() * 1000.0);
    }
}
