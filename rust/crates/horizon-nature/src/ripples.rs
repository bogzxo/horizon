//! Waves that something has made: a body that falls in, swims or stands in a current. They run over the water, meet, and come back
//! from its banks. What carries a boat and what one sees are the same heights.
//!
//! The water is laid out in tiles of cells, and only those are there in which something moves. Between two cells is a pipe, whose water
//! is pushed by the difference of the two levels and slowed down by the ground. Steps are of a fixed length, and each value is made in
//! one way only, so a replay gives the same waves.

use glam::{IVec2, Vec2};
use horizon_scene::EntityId;
use serde::{Deserialize, Serialize};

use crate::Happening;

/// Cells of a tile each way, and metres of a cell.
pub const SIDE: usize = 32;
pub const CELL: f32 = 0.25;
const CELLS: usize = SIDE * SIDE;
const TILE: f32 = SIDE as f32 * CELL;

const STEPS_A_SECOND: f64 = 60.0;
const STEP: f32 = 1.0 / 60.0;
/// The most steps of a tick. After a longer one the waves are a little behind.
const MOST_STEPS: i64 = 4;
/// The most tiles at once. Of more the calmest ones go.
pub const MOST_TILES: usize = 64;

const PULL: f32 = 9.81;
/// Waves of a few metres don't feel the ground further down than this, and go no faster however deep the water is.
const FELT: f32 = 0.3;
/// The share of its speed that the water of a pipe loses in a second, and what rough ground takes of it in thin water.
const TIRES: f32 = 0.8;
const RUBS: f32 = 0.012;
/// Metres a second in a pipe at most. Four of them can't empty a cell in a step.
const FASTEST: f32 = 3.5;
/// Metres that a wave has at the side of a tile to go on in the next one, and below which a tile has come to rest.
const GOES_ON: f32 = 1.0e-3;
const RESTS: f32 = 5.0e-4;
/// Metres of a wave that a body doesn't feel. Without this it would keep itself awake with the last of the waves that it makes.
const UNFELT: f32 = 3.0e-3;
/// Metres of a hollow at most, and its size at least.
const DEEPEST: f32 = 0.6;
const SMALLEST: f32 = 1.5 * CELL;
/// Height of the ground over the water at rest where nothing gets in.
const WALL: f32 = 1.0e3;

/// Something that has come into the water or moves in it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Hollow {
    pub place: Vec2,
    /// Metres from its middle to its side, and those that it pushes into the surface.
    pub size: f32,
    pub depth: f32,
}

/// Kilograms in a cubic metre of water.
const WATER: f32 = 1_000.0;

impl Hollow {
    /// The one that a blow makes. It gives its force to about as much water as four cubes of its own size have.
    pub fn of(splash: &Happening) -> Self {
        let size = splash.size.max(0.02);
        let speed = splash.strength / (WATER * 4.0 * size * size * size);
        Self { place: Vec2::new(splash.place.x, splash.place.z), size, depth: (speed * 0.25).min(size * 0.8) }
    }
}

/// Which tile of which water, counted from the middle of the world.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct Key {
    pub water: EntityId,
    pub x: i32,
    pub z: i32,
}

impl Key {
    fn of(water: EntityId, place: Vec2) -> Self {
        let at = (place / TILE).floor().as_ivec2();
        Self { water, x: at.x, z: at.y }
    }

    fn beside(self, by: IVec2) -> Self {
        Self { x: self.x + by.x, z: self.z + by.y, ..self }
    }

    /// The middle of a cell in the world.
    fn cell(self, x: usize, z: usize) -> Vec2 {
        Vec2::new(self.x as f32, self.z as f32) * TILE + (Vec2::new(x as f32, z as f32) + 0.5) * CELL
    }
}

/// One row of cells after the other. Those of `along` and `down` lie on the sides of the cells towards smaller x and smaller z.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Tile {
    pub key: Key,
    /// Metres of the surface over the water at rest. On dry ground it is the ground.
    pub height: Box<[f32]>,
    along: Box<[f32]>,
    down: Box<[f32]>,
    /// Metres of the ground over the water at rest, less than 0 below it.
    ground: Box<[f32]>,
    /// The most that its surface is off its rest.
    pub highest: f32,
}

/// What a tile sees of its four neighbours: levels and ground beyond its sides, and the pipes that belong to them. `None` where no
/// tile is.
struct Around {
    left: Option<[[f32; 2]; SIDE]>,
    right: Option<[[f32; 2]; SIDE]>,
    back: Option<[[f32; 2]; SIDE]>,
    front: Option<[[f32; 2]; SIDE]>,
}

/// Which tiles lie around one: to smaller x, larger x, smaller z and larger z.
const SIDES: [IVec2; 4] = [IVec2::NEG_X, IVec2::X, IVec2::NEG_Y, IVec2::Y];

/// `f32::max` and `f32::min` ask for numbers that are none as well, which there aren't any of here. Without that the processor takes
/// several cells at once.
#[inline(always)]
fn larger(a: f32, b: f32) -> f32 {
    if a > b { a } else { b }
}

#[inline(always)]
fn smaller(a: f32, b: f32) -> f32 {
    if a < b { a } else { b }
}

/// The speed in a pipe after a step. `a` and `b` are the level and the ground before and behind it.
#[inline(always)]
fn pushed(speed: f32, a: [f32; 2], b: [f32; 2]) -> f32 {
    let deep = larger(a[0], b[0]) - larger(a[1], b[1]);
    let felt = smaller(larger(deep, 1.0e-3), FELT);
    let pushed = speed + (a[0] - b[0]) * (PULL * STEP / CELL);
    // As water between stones is slowed down, more where it is thin. A share is taken away, so it never turns round by that.
    let slowed = pushed / (1.0 + STEP * (TIRES + RUBS * pushed.abs() / (felt * felt)));
    if deep > 1.0e-3 { smaller(larger(slowed, -FASTEST), FASTEST) } else { 0.0 }
}

/// Square metres a second that go through a pipe. It has only what there is in the cell that they come from.
#[inline(always)]
fn carries(speed: f32, a: [f32; 2], b: [f32; 2]) -> f32 {
    let deep = larger(a[0], b[0]) - larger(a[1], b[1]);
    let from = if speed > 0.0 { a[0] - a[1] } else { b[0] - b[1] };
    speed * smaller(larger(smaller(deep, from), 0.0), FELT)
}

/// [`pushed`] for pipes beside each other, with the levels and the ground before and behind them.
fn push_row(speeds: &mut [f32], [height_a, ground_a]: [&[f32]; 2], [height_b, ground_b]: [&[f32]; 2]) {
    let cells = height_a.iter().zip(ground_a).zip(height_b.iter().zip(ground_b));
    for (speed, ((ha, ga), (hb, gb))) in speeds.iter_mut().zip(cells) {
        *speed = pushed(*speed, [*ha, *ga], [*hb, *gb]);
    }
}

fn carry_row(through: &mut [f32], speeds: &[f32], [height_a, ground_a]: [&[f32]; 2], [height_b, ground_b]: [&[f32]; 2]) {
    let cells = height_a.iter().zip(ground_a).zip(height_b.iter().zip(ground_b));
    for ((through, speed), ((ha, ga), (hb, gb))) in through.iter_mut().zip(speeds).zip(cells) {
        *through = carries(*speed, [*ha, *ga], [*hb, *gb]);
    }
}

/// A wave that comes to a side without a tile behind it goes on out of it.
#[inline(always)]
fn leaves(cell: [f32; 2]) -> f32 {
    let deep = (cell[0] - cell[1]).clamp(1.0e-3, FELT);
    if cell[1] >= 0.0 { 0.0 } else { (cell[0] * (PULL / deep).sqrt()).clamp(-FASTEST, FASTEST) }
}

impl Tile {
    fn new(key: Key, deep: &impl Fn(EntityId, Vec2) -> Option<f32>) -> Self {
        let ground: Box<[f32]> = (0..CELLS).map(|i| deep(key.water, key.cell(i % SIDE, i / SIDE)).map_or(WALL, |deep| -deep)).collect();
        let flat = || vec![0.0; CELLS].into_boxed_slice();
        Self { key, height: ground.iter().map(|ground| ground.max(0.0)).collect(), along: flat(), down: flat(), ground, highest: 0.0 }
    }

    fn is_wet(&self) -> bool {
        self.ground.iter().any(|ground| *ground < 0.0)
    }

    fn cell(&self, x: usize, z: usize) -> [f32; 2] {
        let i = z * SIDE + x;
        [self.height[i], self.ground[i]]
    }

    fn press(&mut self, hollow: &Hollow) {
        let size = hollow.size.max(SMALLEST);
        // A smaller one is spread over more than it has, and gets flatter for it.
        let share = (hollow.size / SMALLEST).min(1.0);
        let depth = (hollow.depth * share * share).min(DEEPEST);
        for i in 0..CELLS {
            let away = self.key.cell(i % SIDE, i / SIDE).distance_squared(hollow.place) / (size * size);
            if away < 9.0 && self.ground[i] < 0.0 {
                // With the water that was in it as a wall around it, together as much as there was.
                self.height[i] = (self.height[i] - depth * (1.0 - away) * libm::expf(-away)).max(self.ground[i]);
            }
        }
    }

    /// The first half of a step: how fast the water of its pipes goes.
    fn push(&mut self, around: &Around) {
        for z in 0..SIDE {
            let row = z * SIDE;
            self.along[row] = match &around.left {
                Some(left) => pushed(self.along[row], left[z], self.cell(0, z)),
                None => -leaves(self.cell(0, z)),
            };
            let (height, ground) = (&self.height[row..row + SIDE], &self.ground[row..row + SIDE]);
            push_row(&mut self.along[row + 1..row + SIDE], [&height[..SIDE - 1], &ground[..SIDE - 1]], [&height[1..], &ground[1..]]);
        }
        for x in 0..SIDE {
            self.down[x] = match &around.back {
                Some(back) => pushed(self.down[x], back[x], self.cell(x, 0)),
                None => -leaves(self.cell(x, 0)),
            };
        }
        for z in 1..SIDE {
            let row = z * SIDE;
            let (before, here) = self.height[row - SIDE..row + SIDE].split_at(SIDE);
            let (ground_before, ground_here) = self.ground[row - SIDE..row + SIDE].split_at(SIDE);
            push_row(&mut self.down[row..row + SIDE], [before, ground_before], [here, ground_here]);
        }
    }

    /// The second half: what goes through them. `right` and `front` are the speeds of the pipes that belong to the next tiles.
    fn flow(&mut self, around: &Around, right: &[f32; SIDE], front: &[f32; SIDE]) {
        let mut gets = [0.0_f32; CELLS];
        for z in 0..SIDE {
            let row = z * SIDE;
            let mut through = [0.0_f32; SIDE + 1];
            let first = self.cell(0, z);
            through[0] = carries(self.along[row], around.left.as_ref().map_or(first, |left| left[z]), first);
            let (height, ground) = (&self.height[row..row + SIDE], &self.ground[row..row + SIDE]);
            let [a, b] = [[&height[..SIDE - 1], &ground[..SIDE - 1]], [&height[1..], &ground[1..]]];
            carry_row(&mut through[1..SIDE], &self.along[row + 1..row + SIDE], a, b);
            let last = self.cell(SIDE - 1, z);
            through[SIDE] = carries(right[z], last, around.right.as_ref().map_or(last, |right| right[z]));
            for (gets, pair) in gets[row..row + SIDE].iter_mut().zip(through.windows(2)) {
                *gets = pair[0] - pair[1];
            }
        }
        for x in 0..SIDE {
            let first = self.cell(x, 0);
            gets[x] += carries(self.down[x], around.back.as_ref().map_or(first, |back| back[x]), first);
            let last = self.cell(x, SIDE - 1);
            gets[CELLS - SIDE + x] -= carries(front[x], last, around.front.as_ref().map_or(last, |front| front[x]));
        }
        for z in 1..SIDE {
            let row = z * SIDE;
            let mut through = [0.0_f32; SIDE];
            let (before, here) = self.height[row - SIDE..row + SIDE].split_at(SIDE);
            let (ground_before, ground_here) = self.ground[row - SIDE..row + SIDE].split_at(SIDE);
            carry_row(&mut through, &self.down[row..row + SIDE], [before, ground_before], [here, ground_here]);
            let (gets_before, gets_here) = gets[row - SIDE..row + SIDE].split_at_mut(SIDE);
            for ((before, here), through) in gets_before.iter_mut().zip(gets_here).zip(through) {
                *before -= through;
                *here += through;
            }
        }
        // The largest of each of eight columns first, which the processor finds side by side.
        let mut highest = [0.0_f32; 8];
        for ((height, ground), gets) in self.height.chunks_exact_mut(8).zip(self.ground.chunks_exact(8)).zip(gets.chunks_exact(8)) {
            for lane in 0..8 {
                height[lane] = larger(height[lane] + gets[lane] * (STEP / CELL), ground[lane]);
                // Water that ran up a dry bank is off its rest as well.
                highest[lane] = larger(highest[lane], (height[lane] - larger(ground[lane], 0.0)).abs());
            }
        }
        self.highest = highest.into_iter().fold(0.0, larger);
    }

    /// The most that the surface is off its rest along a side, in the order of [`SIDES`].
    fn at_side(&self, side: usize) -> f32 {
        let off = |[height, ground]: [f32; 2]| if ground < 0.0 { height.abs() } else { 0.0 };
        (0..SIDE).map(|n| off(self.beside(side, n))).fold(0.0, f32::max)
    }

    fn beside(&self, side: usize, n: usize) -> [f32; 2] {
        match side {
            0 => self.cell(0, n),
            1 => self.cell(SIDE - 1, n),
            2 => self.cell(n, 0),
            _ => self.cell(n, SIDE - 1),
        }
    }

    /// Metres that its surface is off its rest, one row of cells after the other.
    pub fn off_rest(&self) -> impl Iterator<Item = f32> {
        (0..CELLS).map(|i| self.at(i % SIDE, i / SIDE))
    }

    fn at(&self, x: usize, z: usize) -> f32 {
        let i = z * SIDE + x;
        if self.ground[i] >= WALL { 0.0 } else { self.height[i] - self.ground[i].max(0.0) }
    }
}

/// The number of the last step until then. A tick is no exact part of a second.
fn step_at(seconds: f64) -> i64 {
    (seconds * STEPS_A_SECOND + 1.0e-3).floor() as i64
}

/// The waves of all waters of a world. Nothing of it is there while no water is touched.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Ripples {
    /// In the order of their keys.
    tiles: Vec<Tile>,
    /// The number of the last step since the world began.
    step: i64,
}

impl Ripples {
    pub fn tiles(&self) -> &[Tile] {
        &self.tiles
    }

    pub fn is_calm(&self) -> bool {
        self.tiles.is_empty()
    }

    /// The most that the surface of a water is off its rest by them.
    pub fn highest(&self, water: EntityId) -> f32 {
        self.tiles.iter().filter(|tile| tile.key.water == water).map(|tile| tile.highest).fold(0.0, f32::max)
    }

    fn find(&self, key: Key) -> Result<usize, usize> {
        self.tiles.binary_search_by_key(&key, |tile| tile.key)
    }

    fn wake(&mut self, key: Key, deep: &impl Fn(EntityId, Vec2) -> Option<f32>) {
        if let Err(at) = self.find(key) {
            let tile = Tile::new(key, deep);
            if tile.is_wet() {
                self.tiles.insert(at, tile);
            }
        }
    }

    /// Something pushes the water aside. `deep` says for a place of a water how many metres down its ground is, and `None` beside it.
    pub fn press(&mut self, water: EntityId, hollow: &Hollow, deep: impl Fn(EntityId, Vec2) -> Option<f32>) {
        if !(hollow.place.is_finite() && hollow.size > 0.0 && hollow.depth > RESTS && hollow.size.is_finite()) {
            return;
        }
        let reach = Vec2::splat(3.0 * hollow.size.clamp(SMALLEST, TILE));
        let [low, high] = [hollow.place - reach, hollow.place + reach].map(|corner| Key::of(water, corner));
        for z in low.z..=high.z {
            for x in low.x..=high.x {
                let key = Key { water, x, z };
                self.wake(key, &deep);
                if let Ok(at) = self.find(key) {
                    let tile = &mut self.tiles[at];
                    tile.press(hollow);
                    tile.highest = tile.highest.max(hollow.depth);
                }
            }
        }
    }

    /// Goes on to so many seconds since the world began.
    pub fn go_on(&mut self, seconds: f64, deep: impl Fn(EntityId, Vec2) -> Option<f32>) {
        let now = step_at(seconds);
        let steps = (now - self.step).clamp(0, MOST_STEPS);
        self.step = now;
        for _ in 0..steps {
            if self.tiles.is_empty() {
                return;
            }
            self.spread(&deep);
            self.once();
            self.tiles.retain(|tile| tile.highest >= RESTS);
        }
    }

    /// Wakes the tiles that a wave comes to, and lets go of the calmest where there are too many.
    fn spread(&mut self, deep: &impl Fn(EntityId, Vec2) -> Option<f32>) {
        let mut next = vec![];
        for tile in &self.tiles {
            for (side, by) in SIDES.into_iter().enumerate() {
                if tile.at_side(side) > GOES_ON {
                    next.push(tile.key.beside(by));
                }
            }
        }
        next.sort_unstable();
        next.dedup();
        for key in next {
            if self.tiles.len() < MOST_TILES {
                self.wake(key, deep);
            }
        }
        while self.tiles.len() > MOST_TILES {
            let calmest = (0..self.tiles.len()).min_by(|a, b| self.tiles[*a].highest.total_cmp(&self.tiles[*b].highest));
            self.tiles.remove(calmest.unwrap_or(0));
        }
    }

    fn once(&mut self) {
        let found: Vec<[Option<usize>; 4]> =
            self.tiles.iter().map(|tile| SIDES.map(|by| self.find(tile.key.beside(by)).ok())).collect();
        let all: Vec<Around> = found
            .iter()
            .map(|beside| {
                // The side of the neighbour that lies here is the opposite one.
                let row = |side: usize| beside[side].map(|at| std::array::from_fn(|n| self.tiles[at].beside(side ^ 1, n)));
                Around { left: row(0), right: row(1), back: row(2), front: row(3) }
            })
            .collect();
        for (tile, around) in self.tiles.iter_mut().zip(&all) {
            tile.push(around);
        }
        let ends: Vec<[[f32; SIDE]; 2]> = self
            .tiles
            .iter()
            .zip(&found)
            .map(|(tile, beside)| {
                let right = |n: usize| beside[1].map_or_else(|| leaves(tile.cell(SIDE - 1, n)), |at| self.tiles[at].along[n * SIDE]);
                let front = |n: usize| beside[3].map_or_else(|| leaves(tile.cell(n, SIDE - 1)), |at| self.tiles[at].down[n]);
                [std::array::from_fn(right), std::array::from_fn(front)]
            })
            .collect();
        for ((tile, around), [right, front]) in self.tiles.iter_mut().zip(&all).zip(&ends) {
            tile.flow(around, right, front);
        }
    }

    /// The most of them that a body feels, 0 where it may come to rest.
    pub fn most_felt(&self, water: EntityId) -> f32 {
        (self.highest(water) - UNFELT).max(0.0)
    }

    /// Metres of the surface over its rest that carry a body: all but the last few millimetres.
    pub fn felt(&self, water: EntityId, place: Vec2) -> f32 {
        let height = self.at(water, place).0;
        height - height.clamp(-UNFELT, UNFELT)
    }

    /// Metres of the surface of a water over its rest at a place, and how it leans along x and z.
    pub fn at(&self, water: EntityId, place: Vec2) -> (f32, Vec2) {
        if self.tiles.is_empty() || !place.is_finite() {
            return (0.0, Vec2::ZERO);
        }
        let at = place / CELL - 0.5;
        let (cell, part) = (at.floor(), at - at.floor());
        let level = |x: i32, z: i32| {
            let cell = cell.as_ivec2() + IVec2::new(x, z);
            let side = SIDE as i32;
            let key = Key { water, x: cell.x.div_euclid(side), z: cell.y.div_euclid(side) };
            self.find(key).map_or(0.0, |at| self.tiles[at].at(cell.x.rem_euclid(side) as usize, cell.y.rem_euclid(side) as usize))
        };
        let [a, b, c, d] = [level(0, 0), level(1, 0), level(0, 1), level(1, 1)];
        let [near, far] = [a + (b - a) * part.x, c + (d - c) * part.x];
        let leans = Vec2::new((b - a) + ((d - c) - (b - a)) * part.y, far - near) / CELL;
        (near + (far - near) * part.y, leans)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const STONE: Hollow = Hollow { place: Vec2::new(3.9, 0.1), size: 0.5, depth: 0.1 };

    fn water() -> EntityId {
        horizon_scene::World::new().spawn("Lake")
    }

    fn after(ripples: &mut Ripples, ticks: std::ops::Range<u32>, deep: impl Fn(EntityId, Vec2) -> Option<f32>) {
        for tick in ticks {
            ripples.go_on(f64::from(tick + 1) / 60.0, &deep);
        }
    }

    fn volume(ripples: &Ripples) -> f32 {
        ripples.tiles.iter().flat_map(|tile| (0..CELLS).map(|i| tile.at(i % SIDE, i / SIDE))).sum::<f32>() * CELL * CELL
    }

    #[test]
    fn a_ring_runs_out_evenly_over_the_sides_of_the_tiles_and_ends() {
        let (id, deep) = (water(), |_, _: Vec2| Some(4.0));
        let mut ripples = Ripples::default();
        ripples.press(id, &STONE, deep);
        assert!(ripples.at(id, STONE.place).0 < -0.05);
        after(&mut ripples, 0..120, deep);
        let heights: Vec<f32> = (0..16)
            .map(|n| ripples.at(id, STONE.place + Vec2::from_angle(n as f32 * std::f32::consts::TAU / 16.0) * 3.4).0)
            .collect();
        let (low, high) = heights.iter().fold((f32::MAX, f32::MIN), |(low, high), one| (low.min(*one), high.max(*one)));
        assert!(high.abs().max(low.abs()) > 1.0e-3 && high - low < 4.0e-3, "{heights:?}");
        assert!(ripples.tiles.len() > 1);
        after(&mut ripples, 120..1800, deep);
        assert!(ripples.is_calm(), "{} tiles after 30 s", ripples.tiles.len());
    }

    #[test]
    fn a_wall_sends_a_wave_back_and_no_water_is_lost() {
        let id = water();
        // A basin of 6 m by 6 m whose sides are no sides of tiles.
        let deep = |_, place: Vec2| (place.x.abs() < 3.0 && place.y.abs() < 3.0).then_some(1.0);
        let mut ripples = Ripples::default();
        ripples.press(id, &Hollow { place: Vec2::ZERO, ..STONE }, deep);
        let before = volume(&ripples);
        after(&mut ripples, 0..60, deep);
        assert!((volume(&ripples) - before).abs() < 1.0e-3, "{before} {}", volume(&ripples));
        assert_eq!(ripples.at(id, Vec2::new(3.6, 0.0)).0, 0.0);
        after(&mut ripples, 60..240, deep);
        // Without sides nothing would be left in the middle after four seconds.
        assert!(ripples.tiles.iter().map(|tile| tile.highest).fold(0.0, f32::max) > 2.0e-3);
    }

    #[test]
    fn water_that_runs_up_a_beach_comes_back_and_none_goes_below_the_ground() {
        let id = water();
        let deep = |_, place: Vec2| Some(0.12 * (4.0 - place.x));
        let mut ripples = Ripples::default();
        ripples.press(id, &Hollow { place: Vec2::new(0.0, 0.0), size: 1.2, depth: 0.4 }, deep);
        for tick in 0..600 {
            after(&mut ripples, tick..tick + 1, deep);
            for tile in &ripples.tiles {
                assert!(tile.height.iter().zip(&tile.ground).all(|(height, ground)| height.is_finite() && height >= ground));
                assert!(tile.highest < 1.0, "{} at {tick}", tile.highest);
            }
        }
    }

    #[test]
    fn the_same_things_make_the_same_waves_and_there_are_never_too_many_tiles() {
        let (id, deep) = (water(), |_, _: Vec2| Some(2.0));
        let run = || {
            let mut ripples = Ripples::default();
            for tick in 0..240_u32 {
                let place = Vec2::new((tick * 37 % 101) as f32, (tick * 53 % 89) as f32);
                ripples.press(id, &Hollow { place, size: 0.6, depth: 0.2 }, deep);
                after(&mut ripples, tick..tick + 1, deep);
                assert!(ripples.tiles.len() <= MOST_TILES + 9);
            }
            ripples
        };
        assert!(run() == run());
    }

    /// `cargo test --release ripples -- --ignored --nocapture`
    #[test]
    #[ignore = "measures"]
    fn time_of_all_tiles() {
        let (id, deep) = (water(), |_, _: Vec2| Some(2.0));
        let mut ripples = Ripples::default();
        for n in 0..64 {
            let place = Vec2::new((n % 8) as f32, (n / 8) as f32) * TILE + 4.0;
            ripples.press(id, &Hollow { place, size: 0.8, depth: 0.3 }, deep);
        }
        let mut all: Vec<f64> = (0..200)
            .map(|tick| {
                let start = std::time::Instant::now();
                after(&mut ripples, tick..tick + 1, deep);
                start.elapsed().as_secs_f64() * 1.0e3
            })
            .collect();
        all.sort_by(f64::total_cmp);
        println!("{} tiles, median {:.3} ms, P95 {:.3} ms, most {:.3} ms", ripples.tiles.len(), all[100], all[190], all[199]);
    }
}
