//! What lies above each place around the camera: under a roof it neither rains nor gets wet.
//!
//! A map of heights in two levels of [`SIDE`] cells each way. The finer one has cells of half a metre, the other one goes
//! four times as far. A cell stays with its place in the world: its place in the map is its number without the higher bits. So
//! when the map goes along with the camera nothing in it moves, and only the cells at the edge change what they stand for.
//!
//! It follows the camera, so it is for the picture and for sound. Whatever changes the game asks the physics.
//!
//! Who has the rays calls [`follow`](Cover::follow) once a tick, takes cells from [`next_cell`](Cover::next_cell) as long as there is time,
//! and gives back what lies highest there with [`tell`](Cover::tell).
//!
//! Water has a height of its own in each cell. A roof keeps off the rain only from some way below it, or every bump of the ground
//! would be one for what lies beside it. Water is level and needs no such margin, so a bed is dry a hand's breadth below the surface.

use std::collections::VecDeque;
use std::sync::LazyLock;

use glam::{IVec2, Vec2, Vec3};

/// Cells of a level each way.
pub const SIDE: usize = 128;
/// Metres of a cell, by level.
pub const CELLS: [f32; LEVELS] = [0.5, 2.0];
pub const LEVELS: usize = 2;
/// The height of a cell that nobody has asked about yet. It covers nothing.
pub const UNKNOWN: f32 = -1.0e9;
/// Metres from the middle up to which the finer level is used. Its last cells come in behind that, so that there is time to
/// ask about them. The other level goes as many times further as its cells are larger.
pub const REACH: f32 = 30.0;
/// Metres below what covers a place where it begins to be dry, and over how many more it gets so.
const BELOW: f32 = 0.3;
const SOFT: f32 = 0.3;
/// Metres below the surface of a water over which it gets dry.
const WATER: f32 = 0.1;

/// So many cells that begin to wait at once are put in order. With fewer all are asked about within half a second.
const LARGE: usize = 3_000;

/// All cells by level, as steps from the lowest one of it, in the order in which they are asked about when nothing is known.
static NEAREST: LazyLock<Vec<(usize, IVec2)>> = LazyLock::new(|| {
    let side = SIDE as i32;
    let turn = |(level, from): &(usize, IVec2)| {
        let away = (*from * 2 + 1 - side).abs().max_element();
        // The coarser level is there for what the finer one doesn't reach, so its middle comes last.
        if *level == 1 && away < side / 6 { 4 * side } else { away + *level as i32 * side / 4 }
    };
    let of = |level: usize| (0..side * side).map(move |at| (level, IVec2::new(at % side, at / side)));
    let mut cells: Vec<(usize, IVec2)> = (0..LEVELS).flat_map(of).collect();
    cells.sort_by_key(turn);
    cells
});

/// What lies highest in a cell, in metres of the world, and [`UNKNOWN`] for what isn't there. A texel of the map.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, bytemuck::Pod, bytemuck::Zeroable)]
pub struct Above {
    /// Of all that stands still, the ground too.
    pub solid: f32,
    /// The surface of a water at rest.
    pub water: f32,
}

impl Default for Above {
    fn default() -> Self {
        Self { solid: UNKNOWN, water: UNKNOWN }
    }
}

impl Above {
    /// Where something ends that falls here.
    pub fn highest(self) -> f32 {
        self.solid.max(self.water)
    }
}

/// A cell to ask about.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Cell {
    pub level: usize,
    pub number: IVec2,
}

impl Cell {
    /// Its middle, along X and Z.
    pub fn place(self) -> Vec2 {
        (self.number.as_vec2() + 0.5) * CELLS[self.level]
    }

    /// Where it lies in [`Cover::heights`].
    fn at(self) -> usize {
        let part = |v: i32| v.rem_euclid(SIDE as i32) as usize;
        (self.level * SIDE + part(self.number.y)) * SIDE + part(self.number.x)
    }
}

#[derive(Clone, Debug)]
pub struct Cover {
    heights: Vec<Above>,
    /// Where the camera is, along X and Z.
    eye: Vec2,
    /// The lowest cell of each level.
    first: Option<[IVec2; LEVELS]>,
    /// Places in `heights` to ask about, the nearest first after a jump, and for each place whether it is among them. So the list
    /// never gets longer than the map, however often something moves there.
    asks: VecDeque<u32>,
    waits: Vec<bool>,
}

impl Default for Cover {
    fn default() -> Self {
        Self { heights: vec![Above::default(); LEVELS * SIDE * SIDE], eye: Vec2::ZERO, first: None, asks: VecDeque::new(), waits: vec![false; LEVELS * SIDE * SIDE] }
    }
}

impl Cover {
    /// The heights, row by row, the finer level first. A texture of [`SIDE`] by twice as much.
    pub fn heights(&self) -> &[Above] {
        &self.heights
    }

    /// From where the reach is measured, along X and Z. That is the camera and not the middle of the map, which goes from cell to
    /// cell and would have what lies far away change in steps. Each level has its middle at most half a cell off.
    pub fn middle(&self) -> Vec2 {
        self.eye
    }

    /// The cell with the lowest numbers of a level. `None` before the first [`follow`](Self::follow).
    pub fn lowest(&self, level: usize) -> Option<IVec2> {
        self.first?.get(level).copied()
    }

    fn holds(&self, cell: Cell) -> bool {
        self.first.is_some_and(|first| {
            let from = cell.number - first[cell.level];
            from.cmpge(IVec2::ZERO).all() && from.cmplt(IVec2::splat(SIDE as i32)).all()
        })
    }

    /// Goes along with the camera. What comes in at the edge is unknown until somebody has asked about it.
    pub fn follow(&mut self, eye: Vec2) {
        if !eye.is_finite() {
            return;
        }
        self.eye = eye;
        let half = SIDE as i32 / 2;
        let first = CELLS.map(|cell| (eye / cell).round().as_ivec2() - half);
        let Some(before) = self.first.replace(first) else {
            return self.ask_all();
        };
        let step = |level: usize| (first[level] - before[level]).abs().max_element();
        if (0..LEVELS).any(|level| step(level) >= SIDE as i32) {
            return self.ask_all();
        }
        for level in (0..LEVELS).filter(|level| step(*level) > 0) {
            for y in 0..SIDE as i32 {
                for x in 0..SIDE as i32 {
                    let number = first[level] + IVec2::new(x, y);
                    let from = number - before[level];
                    if from.cmplt(IVec2::ZERO).any() || from.cmpge(IVec2::splat(SIDE as i32)).any() {
                        let cell = Cell { level, number };
                        self.heights[cell.at()] = Above::default();
                        self.ask(cell);
                    }
                }
            }
        }
    }

    fn ask(&mut self, cell: Cell) {
        let at = cell.at();
        if !std::mem::replace(&mut self.waits[at], true) {
            self.asks.push_back(at as u32);
        }
    }

    /// After a jump of the camera, and at the start.
    fn ask_all(&mut self) {
        self.heights.fill(Above::default());
        self.waits.fill(true);
        self.nearest_first();
    }

    /// Puts all cells that wait in the order of [`NEAREST`].
    fn nearest_first(&mut self) {
        let Some(first) = self.first else { return };
        self.asks.clear();
        let places = NEAREST.iter().map(|(level, from)| Cell { level: *level, number: first[*level] + *from }.at());
        self.asks.extend(places.filter(|at| self.waits[*at]).map(|at| at as u32));
    }

    /// Something changed between these corners, along X and Z. Its cells keep what they have until they are asked about again, so
    /// that nothing under a roof gets wet for a moment. After a large change, such as the ground of a scene that has just been
    /// loaded, the nearest come first again.
    pub fn changed(&mut self, low: Vec2, high: Vec2) {
        let Some(first) = self.first else { return };
        let before = self.asks.len();
        for (level, first) in first.into_iter().enumerate() {
            let last = first + (SIDE as i32 - 1);
            let from = (low / CELLS[level]).floor().as_ivec2().max(first);
            let to = (high / CELLS[level]).floor().as_ivec2().min(last);
            for y in from.y..=to.y {
                (from.x..=to.x).for_each(|x| self.ask(Cell { level, number: IVec2::new(x, y) }));
            }
        }
        if self.asks.len() - before > LARGE {
            self.nearest_first();
        }
    }

    /// The next cell to ask about, or `None` if all is known.
    pub fn next_cell(&mut self) -> Option<Cell> {
        let first = self.first?;
        let at = self.asks.pop_front()? as usize;
        self.waits[at] = false;
        let level = at / (SIDE * SIDE);
        let part = IVec2::new((at % SIDE) as i32, (at / SIDE % SIDE) as i32);
        // The only cell of the level that has this place now.
        Some(Cell { level, number: first[level] + (part - first[level]).rem_euclid(IVec2::splat(SIDE as i32)) })
    }

    /// The highest thing that stands still in the middle of a cell, the ground too, in metres of the world. `None` if there is
    /// nothing at all. The answer is whether that is new.
    pub fn tell(&mut self, cell: Cell, height: Option<f32>) -> bool {
        self.holds(cell) && put(&mut self.heights[cell.at()].solid, height)
    }

    /// The same for the surface at rest of the highest water in the middle of a cell.
    pub fn tell_water(&mut self, cell: Cell, height: Option<f32>) -> bool {
        self.holds(cell) && put(&mut self.heights[cell.at()].water, height)
    }

    /// How many cells are still to be asked about.
    pub fn waiting(&self) -> usize {
        self.asks.len()
    }

    /// The map as it is now, for whoever only wants to know what is in it. It can't go on by itself.
    pub fn shared(&self) -> Self {
        Self { heights: self.heights.clone(), eye: self.eye, first: self.first, asks: VecDeque::new(), waits: vec![] }
    }

    /// Whether everything around has been asked about.
    pub fn is_known(&self) -> bool {
        self.first.is_some() && self.asks.is_empty()
    }

    /// 1 for a place in the world with the sky above it, 0 for one under a roof or in water, and in between at the edge. `open_to_sky`
    /// in `cover.wgsl` says the same for the picture.
    pub fn open(&self, place: Vec3) -> f32 {
        if self.first.is_none() {
            return 1.0;
        }
        let far = (Vec2::new(place.x, place.z) - self.middle()).abs().max_element() / REACH;
        let coarse = smoothstep(0.75, 1.0, far);
        let gone = smoothstep(0.75, 1.0, far * CELLS[0] / CELLS[1]);
        let mut open = gone;
        if coarse < 1.0 {
            open += (1.0 - coarse) * self.open_on(place, 0);
        }
        if coarse > 0.0 && gone < 1.0 {
            open += (coarse - gone) * self.open_on(place, 1);
        }
        open
    }

    fn open_on(&self, place: Vec3, level: usize) -> f32 {
        let at = Vec2::new(place.x, place.z) / CELLS[level] - 0.5;
        let low = at.floor();
        let f = at - low;
        let open = |x: i32, y: i32| {
            let cell = Cell { level, number: low.as_ivec2() + IVec2::new(x, y) };
            let above = self.heights[cell.at()];
            (1.0 - smoothstep(BELOW, BELOW + SOFT, above.solid - place.y)).min(1.0 - smoothstep(0.0, WATER, above.water - place.y))
        };
        let mix = |a: f32, b: f32, t: f32| a * (1.0 - t) + b * t;
        mix(mix(open(0, 0), open(1, 0), f.x), mix(open(0, 1), open(1, 1), f.x), f.y)
    }
}

/// Whether this height is a new one.
fn put(old: &mut f32, height: Option<f32>) -> bool {
    let height = height.filter(|height| height.is_finite()).unwrap_or(UNKNOWN);
    std::mem::replace(old, height) != height
}

fn smoothstep(from: f32, to: f32, x: f32) -> f32 {
    let t = ((x - from) / (to - from)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Level ground at 0, and a roof at 3 m over 4 to 10 m along X.
    fn told(cover: &mut Cover) {
        while let Some(cell) = cover.next_cell() {
            let roofed = (4.0..10.0).contains(&cell.place().x);
            cover.tell(cell, Some(if roofed { 3.0 } else { 0.0 }));
        }
    }

    #[test]
    fn below_a_roof_it_is_dry_with_a_soft_edge() {
        let mut cover = Cover::default();
        assert_eq!(cover.open(Vec3::ZERO), 1.0, "nobody knows of a roof yet");
        cover.follow(Vec2::ZERO);
        assert!(!cover.is_known());
        told(&mut cover);
        assert!(cover.is_known());
        assert_eq!(cover.open(Vec3::new(0.0, 0.0, 5.0)), 1.0);
        assert_eq!(cover.open(Vec3::new(7.0, 0.0, 5.0)), 0.0);
        assert_eq!(cover.open(Vec3::new(7.0, 3.0, 5.0)), 1.0, "the roof itself gets wet");
        let edge: Vec<f32> = (0..=20).map(|i| cover.open(Vec3::new(3.5 + i as f32 * 0.05, 0.0, 5.0))).collect();
        assert!(edge.windows(2).all(|two| two[1] <= two[0] && two[0] - two[1] < 0.11), "{edge:?}");
    }

    /// A lake that is only half a metre deep has a dry bed, and a slope beside it that lies as low below a roof stays wet.
    #[test]
    fn the_bed_of_shallow_water_is_dry() {
        let mut cover = Cover::default();
        cover.follow(Vec2::ZERO);
        while let Some(cell) = cover.next_cell() {
            let x = cell.place().x;
            cover.tell(cell, Some(if x > 10.0 { 0.2 } else { -0.4 }));
            cover.tell_water(cell, (x.abs() < 6.0).then_some(0.0));
        }
        let open = [(0.0, -0.4), (0.0, -0.1), (0.0, -0.05), (0.0, 0.0), (0.0, 0.3), (8.0, -0.4), (12.0, 0.0)].map(|(x, y)| cover.open(Vec3::new(x, y, 1.0)));
        assert_eq!(open, [0.0, 0.0, 0.5, 1.0, 1.0, 1.0, 1.0], "three depths, the surface, a boat, beside the lake and in a hollow");
        assert_eq!(cover.heights()[Cell { level: 0, number: IVec2::ZERO }.at()].highest(), 0.0, "drops end on the water");
        assert!(!cover.tell_water(Cell { level: 0, number: IVec2::ZERO }, Some(0.0)) && cover.tell_water(Cell { level: 0, number: IVec2::ZERO }, None));
    }

    /// The map moves with the camera, and what a place gets must not: neither in a step of a cell nor from one level to the other.
    #[test]
    fn a_place_stays_as_it_is_while_the_camera_walks() {
        let mut cover = Cover::default();
        let places: Vec<Vec3> = (0..400).map(|i| Vec3::new(3.0 + i as f32 * 0.02, 0.0, (i % 40) as f32 * 0.37 - 7.0)).collect();
        let mut last: Option<Vec<f32>> = None;
        let mut most: f32 = 0.0;
        for step in 0..700 {
            // 1.5 m a second at 60 frames, and as many rays in each as there are today.
            cover.follow(Vec2::new(step as f32 * 0.025 - 9.0, step as f32 * 0.011));
            if step == 0 {
                told(&mut cover);
            }
            for _ in 0..512 {
                let Some(cell) = cover.next_cell() else { break };
                let roofed = (4.0..10.0).contains(&cell.place().x);
                cover.tell(cell, Some(if roofed { 3.0 } else { 0.0 }));
            }
            let now: Vec<f32> = places.iter().map(|place| cover.open(*place)).collect();
            if let Some(last) = last.replace(now.clone()) {
                most = last.iter().zip(&now).map(|(a, b)| (a - b).abs()).fold(most, f32::max);
            }
        }
        assert_eq!(most, 0.0, "all of them are nearer than 22 m the whole time");
    }

    #[test]
    fn a_roof_far_away_comes_nearer_without_a_step() {
        let mut cover = Cover::default();
        let place = Vec3::new(7.0, 0.0, 0.0);
        let mut last = None;
        for step in 0..6_000 {
            cover.follow(Vec2::new(step as f32 * 0.025 - 143.0, 0.0));
            if step == 0 {
                told(&mut cover);
            }
            for _ in 0..512 {
                let Some(cell) = cover.next_cell() else { break };
                cover.tell(cell, Some(if (4.0..10.0).contains(&cell.place().x) { 3.0 } else { 0.0 }));
            }
            let now = cover.open(place);
            let before = last.replace(now).unwrap_or(now);
            assert!((before - now).abs() < 0.005, "step {step}: {before} and then {now}");
        }
        assert_eq!(last, Some(0.0));
    }

    #[test]
    fn a_jump_asks_about_the_nearest_first_and_a_change_keeps_what_was() {
        let mut cover = Cover::default();
        cover.follow(Vec2::ZERO);
        told(&mut cover);
        // A door that moves in every frame waits only once.
        (0..100).for_each(|_| cover.changed(Vec2::new(5.0, 0.0), Vec2::new(6.0, 1.0)));
        assert_eq!(cover.waiting(), 11);
        assert_eq!(cover.open(Vec3::new(7.0, 0.0, 0.5)), 0.0);
        let asked: Vec<Cell> = std::iter::from_fn(|| cover.next_cell()).collect();
        assert_eq!(asked.iter().filter(|cell| cell.level == 0).count(), 9);
        assert_eq!(asked.iter().filter(|cell| cell.level == 1).count(), 2);

        // The ground of a scene comes a few frames after its camera, when some cells have been asked about already.
        cover.changed(Vec2::MIN, Vec2::MAX);
        assert_eq!(cover.waiting(), LEVELS * SIDE * SIDE);
        let near: Vec<Cell> = std::iter::from_fn(|| cover.next_cell()).take(1_000).collect();
        assert!(near.iter().all(|cell| cell.place().abs().max_element() < 9.0), "far cells come before near ones");
        assert_eq!(cover.open(Vec3::new(7.0, 0.0, 0.5)), 0.0, "it keeps what it knows");

        let there = Vec2::new(-5_000.25, 900.0);
        cover.follow(there);
        assert!(cover.heights().iter().all(|above| *above == Above::default()));
        let first: Vec<Cell> = std::iter::from_fn(|| cover.next_cell()).take(1_000).collect();
        let far = first.iter().map(|cell| (cell.place() - there).abs().max_element()).fold(0.0, f32::max);
        assert!(far < 9.0, "a thousand cells reach {far} m");
        cover.tell(Cell { level: 0, number: IVec2::ZERO }, Some(8.0));
        assert!(cover.heights().iter().all(|above| *above == Above::default()), "an answer that comes too late says nothing");

        // To and fro over the edge of a cell, with nobody who answers.
        for step in 0..1_000 {
            cover.follow(there + Vec2::splat((step % 2) as f32 * 0.6));
            assert!(cover.waiting() <= SIDE * SIDE * LEVELS);
        }
        first.into_iter().for_each(|cell| _ = cover.tell(cell, Some(1.0)));
        while let Some(cell) = cover.next_cell() {
            assert!(cover.holds(cell) && (cell.place() - there).abs().max_element() < 131.0);
            cover.tell(cell, Some(1.0));
        }
        assert!(cover.heights().iter().all(|above| above.solid == 1.0) && cover.is_known());
    }
}
