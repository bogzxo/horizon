//! How much of one kind there is all over a surface, as a renderer reads it: what grows by itself and what is painted in one.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use glam::{IVec3, Vec3};

use crate::cells::{Cells, around};
use crate::grow::Growth;
use crate::paint::{CELLS, Paint, Patch, SIDE, key_of};

/// A brick with one cell more on each side, as its outermost cells look there.
const WIDE: i32 = SIDE + 2;

/// From 0 for nothing to 255 for a whole cover, in bricks of 8 x 8 x 8 cells. A brick that isn't there has nothing. The cells beside
/// the surface have the mean of their neighbours on it, so a value between two cells is right up to the surface.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Cover {
    bricks: BTreeMap<[i32; 3], Arc<[u8; CELLS]>>,
}

fn place(at: IVec3) -> usize {
    (at.x + WIDE * (at.y + WIDE * at.z)) as usize
}

impl Cover {
    #[must_use]
    pub fn new(cells: &Cells, growth: &Growth, paint: &Paint) -> Self {
        let mut cover = Self::default();
        let touched: BTreeSet<_> = cells.iter().map(|(cell, _)| key_of(cell).0).collect();
        cover.renew(cells, growth, paint, touched);
        cover
    }

    /// Brings it up to date after a stroke that has changed what `patch` has. Gives the first cell of each brick that is another one
    /// now, also of those that are gone.
    pub fn follow(&mut self, cells: &Cells, growth: &Growth, paint: &Paint, patch: &Patch) -> Vec<IVec3> {
        self.renew(cells, growth, paint, patch.keys().collect())
    }

    fn renew(&mut self, cells: &Cells, growth: &Growth, paint: &Paint, touched: BTreeSet<[i32; 3]>) -> Vec<IVec3> {
        // The cells at the edge of a brick count for those beside it.
        let beside = |key: &[i32; 3]| around().chain([IVec3::ZERO]).map(|beside| (IVec3::from_array(*key) + beside).to_array()).collect::<Vec<_>>();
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
        let mut on_surface = [None; (WIDE * WIDE * WIDE) as usize];
        let mut is_empty = true;
        let all = |side: i32| (0..side * side * side).map(move |at| IVec3::new(at % side, at / side % side, at / side / side));
        for at in all(WIDE) {
            let cell = first + at - 1;
            if cells.get(cell).is_some() {
                let amount = growth.with(cells, cell, paint);
                is_empty &= amount <= 0.0;
                on_surface[place(at)] = Some(amount);
            }
        }
        if is_empty {
            return None;
        }
        let mut brick = [0; CELLS];
        for (at, value) in all(SIDE).zip(brick.iter_mut()) {
            let at = at + 1;
            let amount = on_surface[place(at)].unwrap_or_else(|| {
                let there = around().filter_map(|beside| on_surface[place(at + beside)]);
                let (sum, count) = there.fold((0.0, 0.0), |(sum, count), amount| (sum + amount, count + 1.0));
                if count == 0.0 { 0.0 } else { sum / count }
            });
            *value = (amount * 255.0).round() as u8;
        }
        brick.iter().any(|value| *value != 0).then(|| Arc::new(brick))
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
}
