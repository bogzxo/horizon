//! The head and what is worn around it, as a field of distances. Brushes keep hair out of it, and hair behind it gets no light from there.

use glam::Vec3;
use horizon_nanite::Near;

use super::Groom;

/// Meters from one place of the field to the next.
pub(crate) const CELL: f32 = 0.004;
/// Meters around the hair that the field goes on.
const ROOM: f32 = 0.08;
/// Outside of the head the distance is known up to so many cells from it, and inside everywhere.
const NEAR: usize = 4;
/// A field has at most so many places along an axis. That is 2 m.
const MOST: f32 = 512.0;

/// Values on a regular grid, with `z` next to each other.
#[derive(Clone, Debug)]
pub(crate) struct Grid<T> {
    pub low: Vec3,
    pub size: [usize; 3],
    pub all: Vec<T>,
}

impl<T: Copy + Default> Grid<T> {
    /// One around the hair with room for everything that light passes on its way to it. The cells of all of them lie on each other.
    pub fn around(groom: &Groom, more: &[Vec3]) -> Self {
        let low = ((more.iter().fold(groom.low, |low, place| low.min(*place)) - ROOM) / CELL).floor() * CELL;
        let high = more.iter().fold(groom.high, |high, place| high.max(*place)) + ROOM;
        let size = ((high - low) / CELL).ceil().clamp(Vec3::ONE, Vec3::splat(MOST)).to_array().map(|size| size as usize + 1);
        Self { low, size, all: vec![T::default(); size.iter().product()] }
    }

    pub fn like(&self) -> Self {
        Self { low: self.low, size: self.size, all: vec![T::default(); self.all.len()] }
    }

    pub fn at(&self, [x, y, z]: [usize; 3]) -> usize {
        (x * self.size[1] + y) * self.size[2] + z
    }

    /// The cell a place lies in, if it is in the grid.
    pub fn cell(&self, place: Vec3) -> Option<[usize; 3]> {
        let at = (place - self.low) / CELL;
        let is_in = at.cmpge(Vec3::ZERO).all() && (0..3).all(|axis| at[axis] < self.size[axis] as f32);
        is_in.then(|| at.to_array().map(|at| at as usize))
    }

    /// The cell nearest to a place.
    pub fn nearest(&self, place: Vec3) -> [usize; 3] {
        let at = (place - self.low) / CELL;
        std::array::from_fn(|axis| (at[axis].max(0.0) as usize).min(self.size[axis] - 1))
    }

    /// How far it is in `all` to the next cell along each axis.
    pub fn steps(&self) -> [usize; 3] {
        [self.size[1] * self.size[2], self.size[2], 1]
    }
}

/// Gives each of the parts of `long` values to a thread, together with its number.
pub(crate) fn each_part<T: Send>(all: &mut [T], long: usize, work: impl Fn(usize, &mut [T]) + Sync) {
    let long = long.max(1);
    let threads = std::thread::available_parallelism().map_or(1, |cores| cores.get().saturating_sub(2).clamp(1, 12));
    let share = all.len().div_ceil(long).div_ceil(threads).max(1);
    std::thread::scope(|scope| {
        for (thread, parts) in all.chunks_mut(share * long).enumerate() {
            let work = &work;
            scope.spawn(move || parts.chunks_mut(long).enumerate().for_each(|(at, part)| work(thread * share + at, part)));
        }
    });
}

/// How far every place around a head is from it.
#[derive(Clone, Debug)]
pub struct HeadField {
    /// In meters, less than 0 inside.
    away: Grid<f32>,
    /// Whether a cell is in the head or on its surface.
    pub(crate) solid: Grid<bool>,
}

impl HeadField {
    pub(super) const DISTANCE_LIMIT: f32 = NEAR as f32 * CELL;

    /// From the triangles of the skin and of what is worn, on the figure at rest, whose fronts show outward. Those that are far from the
    /// hair don't count.
    pub fn new(groom: &Groom, triangles: &[[Vec3; 3]]) -> Self {
        let mut shell = Grid::<bool>::around(groom, &[]);
        let high = shell.low + Vec3::from(shell.size.map(|size| size as f32)) * CELL;
        let is_near = |[a, b, c]: &&[Vec3; 3]| a.min(*b).min(*c).cmple(high).all() && a.max(*b).max(*c).cmpge(shell.low).all();
        let near: Vec<_> = triangles.iter().filter(|corners| corners.iter().all(|corner| corner.is_finite())).filter(is_near).copied().collect();
        for [a, b, c] in &near {
            // Two places on it are never further apart than half a cell. A triangle from one end of the grid to the other has a limit too.
            let long = a.distance(*b).max(b.distance(*c)).max(c.distance(*a));
            let parts = ((long / (CELL * 0.5)).ceil() as usize).clamp(1, 1024);
            for (i, j) in (0..=parts).flat_map(|i| (0..=parts - i).map(move |j| (i, j))) {
                let place = *a + (*b - *a) * (i as f32 / parts as f32) + (*c - *a) * (j as f32 / parts as f32);
                if let Some(cell) = shell.cell(place) {
                    let at = shell.at(cell);
                    shell.all[at] = true;
                }
            }
        }
        let solid = filled(&shell);
        let mut away = Grid::<f32> { low: shell.low, size: shell.size, all: vec![0.0; shell.all.len()] };
        let far = Self::DISTANCE_LIMIT;
        let find = Near::new(&near);
        let band = near_to(&shell);
        let (size, steps) = (away.size, away.steps());
        each_part(&mut away.all, steps[0], |x, slab| {
            for (at, away) in slab.iter_mut().enumerate() {
                let cell = x * steps[0] + at;
                *away = far;
                if !band.all[cell] && !solid.all[cell] {
                    continue;
                }
                let place = shell.low + (Vec3::new(x as f32, (at / size[2]) as f32, (at % size[2]) as f32) + 0.5) * CELL;
                let Some(found) = find.as_ref().map(|find| find.find(place, f32::MAX)) else { continue };
                let ([a, b, c], distance) = (near[found.face as usize], found.away as f32);
                // In a cell of the surface its middle can be on either side, and the triangle knows which.
                let is_inside = if distance < CELL { (place - a).dot((b - a).cross(c - a)) < 0.0 } else { solid.all[cell] };
                *away = if is_inside { -distance } else { distance.min(far) };
            }
        });
        Self { away, solid }
    }

    /// Meters from a place to the surface, less than 0 inside. What is further out than 1.6 cm counts as 1.6 cm away.
    pub fn distance(&self, place: Vec3) -> f32 {
        let grid = &self.away;
        let at = (place - grid.low) / CELL - 0.5;
        let most = Vec3::from(grid.size.map(|size| size as f32 - 1.0));
        if !at.is_finite() || at.cmplt(Vec3::ZERO).any() || at.cmpge(most).any() {
            return Self::DISTANCE_LIMIT;
        }
        let whole = at.floor();
        let part = at - whole;
        let first = grid.at(whole.to_array().map(|at| at as usize));
        let [x, y, z] = grid.steps();
        let along = |at: usize| grid.all[at] + (grid.all[at + z] - grid.all[at]) * part.z;
        let across = |at: usize| along(at) + (along(at + y) - along(at)) * part.y;
        across(first) + (across(first + x) - across(first)) * part.x
    }

    /// Whether the scalp hides a sample looked at from the given rest-space direction.
    pub fn hides(&self, place: Vec3, towards: Vec3) -> bool {
        let Some(towards) = towards.try_normalize() else { return false };
        let mut at = place + towards * CELL;
        // The field has no more than 513 cells on an axis. Even its diagonal fits in a thousand steps.
        for _ in 0..1024 {
            if self.away.cell(at).is_none() {
                return false;
            }
            let away = self.distance(at);
            if away < -CELL * 0.5 {
                return true;
            }
            at += towards * away.max(CELL);
        }
        false
    }

    /// The way out of the head, or nothing where there is none near.
    pub fn out(&self, place: Vec3) -> Vec3 {
        let step = CELL * 0.5;
        let along = |axis: Vec3| self.distance(place + axis * step) - self.distance(place - axis * step);
        Vec3::new(along(Vec3::X), along(Vec3::Y), along(Vec3::Z)).normalize_or_zero()
    }

    /// The place itself, or the nearest one that is `least` meters outside of the head.
    pub fn pushed(&self, mut place: Vec3, least: f32) -> Vec3 {
        for _ in 0..4 {
            let missing = least - self.distance(place);
            if missing <= 1.0e-5 {
                break;
            }
            let out = self.out(place);
            // In the middle of a head all ways are as far, and up is one of them.
            place += if out == Vec3::ZERO { Vec3::Y } else { out } * missing;
        }
        place
    }
}

/// The cells within [`NEAR`] of a surface.
fn near_to(shell: &Grid<bool>) -> Grid<bool> {
    let mut all = shell.clone();
    let [x, y, z] = shell.size;
    for (axis, step) in shell.steps().into_iter().enumerate() {
        let from = all.clone();
        for cell in (0..from.all.len()).filter(|cell| from.all[*cell]) {
            let along = [cell / (y * z), cell / z % y, cell % z][axis];
            let long = [x, y, z][axis];
            for to in along.saturating_sub(NEAR)..(along + NEAR + 1).min(long) {
                all.all[cell + to * step - along * step] = true;
            }
        }
    }
    all
}

/// The surface and what it encloses: the cells with surface on both sides along two of the three axes. A head is open at the neck, so it
/// can't be all three.
fn filled(shell: &Grid<bool>) -> Grid<bool> {
    let size = shell.size;
    let mut votes = vec![0u8; shell.all.len()];
    for (axis, step) in shell.steps().into_iter().enumerate() {
        let others = [(axis + 1) % 3, (axis + 2) % 3];
        for (i, j) in (0..size[others[0]]).flat_map(|i| (0..size[others[1]]).map(move |j| (i, j))) {
            let mut first = [0; 3];
            (first[others[0]], first[others[1]]) = (i, j);
            let line = |along: usize| shell.at(first) + along * step;
            let is_shell = |along: &usize| shell.all[line(*along)];
            let (Some(from), Some(to)) = ((0..size[axis]).find(is_shell), (0..size[axis]).rev().find(is_shell)) else { continue };
            (from..=to).for_each(|along| votes[line(along)] += 1);
        }
    }
    Grid { low: shell.low, size, all: votes.iter().zip(&shell.all).map(|(votes, is_shell)| *votes >= 2 || *is_shell).collect() }
}
