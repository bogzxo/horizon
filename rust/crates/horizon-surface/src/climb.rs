//! Ivy and other plants that climb. Strands go up along the surface from where they are rooted, around corners and over edges, and
//! leave room for each other.

use std::collections::BinaryHeap;

use glam::{IVec3, Quat, Vec3};

use crate::cells::{Cells, NEIGHBORS, NEIGHBORS_WITH_SELF, order};
use crate::chance::Chance;
use crate::hash::GridMap;
use crate::places::{MOST, Place};

/// How they climb. All lengths and directions are in the space of the model.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Climbing {
    /// Metres that a strand grows from its root, at most.
    pub length: f32,
    /// Metres from one leaf to the next, and between two strands.
    pub spacing: f32,
    /// How much smaller or larger than usual some of the leaves are, from 0 to 1.
    pub scale_spread: f32,
    /// Up, 1 long.
    pub up: Vec3,
    pub seed: u32,
}

impl Default for Climbing {
    fn default() -> Self {
        Self { length: 4.0, spacing: 0.12, scale_spread: 0.3, up: Vec3::Y, seed: 0 }
    }
}

/// How far a strand turns to a side by itself, and how much it keeps its way and tends upward.
const WANDERS: f32 = 0.55;
const KEEPS: f32 = 0.6;
const RISES: f32 = 0.55;
/// One in so many leaves has a strand of its own.
const BRANCHES: f32 = 0.22;
/// The cosine of the sharpest edge that a strand goes around.
const AROUND_COS: f32 = -0.4;

/// The end of a strand that goes on growing. The one that has come the shortest way goes first, so all of a plant grow at a time.
struct Tip {
    away: f32,
    number: u32,
    cell: IVec3,
    at: Vec3,
    /// The way it came.
    along: Vec3,
}

impl Ord for Tip {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        other.away.total_cmp(&self.away).then(other.number.cmp(&self.number))
    }
}
impl PartialOrd for Tip {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}
impl PartialEq for Tip {
    fn eq(&self, other: &Self) -> bool {
        self.cmp(other).is_eq()
    }
}
impl Eq for Tip {}

/// Places for the leaves of climbing plants. The up of a leaf points away from the surface and its -Z along the strand. `need` is how
/// far it is along its strand, from 0 at the root to 1, so with less of it the plant is shorter and not thinner.
///
/// A root is moved to the surface that is nearest to it. Without `roots` there are some along the foot of the model.
#[must_use]
pub fn climb(cells: &Cells, roots: &[Vec3], climbing: &Climbing) -> Vec<Place> {
    let up = climbing.up;
    let spacing = climbing.spacing.max(0.01);
    let length = climbing.length.max(spacing);
    let mut leaves: Vec<Place> = Vec::new();
    let mut taken: GridMap<Vec<usize>> = GridMap::default();
    let mut tips = BinaryHeap::new();
    for (number, cell) in rooted(cells, roots, up, length).into_iter().enumerate() {
        if let Some(root) = cells.get(cell) {
            let along = up.reject_from_normalized(root.normal).try_normalize().unwrap_or_else(|| root.normal.any_orthonormal_vector());
            tips.push(Tip { away: 0.0, number: number as u32, cell, at: root.at, along });
        }
    }
    let inv_spacing = 1.0 / spacing;
    let min_dist_sq = (0.8 * spacing).powi(2);
    let mut number = tips.len() as u32;
    while let Some(tip) = tips.pop() {
        if leaves.len() >= MOST {
            break;
        }
        let Some(here) = cells.get(tip.cell) else { continue };
        let mut chance = Chance::of(climbing.seed, 2, tip.number);
        let tip_key = (tip.at * inv_spacing).floor().as_ivec3();
        let is_near = |leaf: &usize| leaves[*leaf].at.distance_squared(tip.at) < min_dist_sq && leaves[*leaf].normal.dot(here.normal) > 0.0;
        let is_crowded = NEIGHBORS_WITH_SELF.iter().any(|beside| taken.get(&(tip_key + *beside)).is_some_and(|all| all.iter().any(is_near)));
        if is_crowded {
            continue;
        }
        let flat = |way: Vec3| way.reject_from_normalized(here.normal).normalize_or_zero();
        let spread = climbing.scale_spread.clamp(0.0, 1.0);
        taken.entry(tip_key).or_default().push(leaves.len());
        leaves.push(Place {
            at: tip.at,
            normal: here.normal,
            rotation: turned(here.normal, flat(tip.along)),
            // The young leaves at the end are smaller.
            scale: chance.between(1.0 - spread * 0.5, 1.0 + spread * 0.5) * (1.0 - 0.5 * (tip.away / length).powi(2)),
            need: (tip.away / length).min(1.0),
        });
        if tip.away >= length {
            continue;
        }
        let count = if chance.share() < BRANCHES { 2 } else { 1 };
        for branch in 0..count {
            let aside = here.normal.cross(flat(tip.along));
            let turn = chance.between(-WANDERS, WANDERS) + if branch > 0 { 0.9 * chance.between(-1.0, 1.0).signum() } else { 0.0 };
            // It holds on to walls. On a roof it goes on as it came, and over the far edge it hangs down.
            let wanted = flat(tip.along) * KEEPS + flat(up) * RISES + aside * turn;
            if let Some((cell, at, along)) = step(cells, tip.cell, tip.at, wanted.normalize_or(flat(tip.along)), spacing) {
                tips.push(Tip { away: tip.away + at.distance(tip.at).max(spacing * 0.5), number, cell, at, along });
                number += 1;
            }
        }
    }
    leaves
}

/// The cell about `spacing` metres from `at` that is most in the direction `way`, going from one cell to the next.
fn step(cells: &Cells, mut cell: IVec3, at: Vec3, way: Vec3, spacing: f32) -> Option<(IVec3, Vec3, Vec3)> {
    let (mut here, mut way) = (at, way);
    let mut before = cell;
    let mut from = cells.get(cell)?;
    let spacing_sq = spacing * spacing;
    for _ in 0..=(spacing / cells.size()).ceil() as u32 * 2 {
        let mut best: Option<(f32, IVec3, Vec3, &crate::cells::Cell)> = None;
        for beside in NEIGHBORS {
            let number = cell + beside;
            if number == before {
                continue;
            }
            let Some(there) = cells.get(number) else { continue };
            if there.normal == Vec3::ZERO || from.normal.dot(there.normal) < AROUND_COS {
                continue;
            }
            // At a sharp turn, advancing onto the next face can be sideways from the current face's point of view.
            let continued = Quat::from_rotation_arc(from.normal, there.normal) * way;
            let between = (way + continued).normalize_or(continued);
            let toward = (there.at - here).normalize_or_zero();
            let score = toward.dot(between);
            if score > 0.2 {
                let better = best.is_none_or(|(best_score, best_num, ..)| {
                    score.total_cmp(&best_score).then_with(|| order(best_num, number)).is_gt()
                });
                if better {
                    best = Some((score, number, continued, there));
                }
            }
        }
        let Some((_, next, continued, there)) = best else { break };
        way = continued.normalize_or(way);
        (before, cell, here, from) = (cell, next, there.at, there);
        if here.distance_squared(at) >= spacing_sq {
            break;
        }
    }
    (here.distance_squared(at) >= (spacing * 0.5).powi(2)).then_some((cell, here, way))
}

/// Turns up to `normal` and -Z to `along`.
fn turned(normal: Vec3, along: Vec3) -> Quat {
    let along = along.try_normalize().unwrap_or_else(|| normal.any_orthonormal_vector());
    let right = along.cross(normal);
    Quat::from_mat3(&glam::Mat3::from_cols(right, normal, -along)).normalize()
}

/// The cells of the roots, each once.
fn rooted(cells: &Cells, roots: &[Vec3], up: Vec3, length: f32) -> Vec<IVec3> {
    let is_wall = |normal: Vec3| normal != Vec3::ZERO && normal.dot(up).abs() < 0.7;
    let foot = cells.iter().map(|(_, cell)| cell.at.dot(up)).fold(f32::MAX, f32::min);
    let mut found: Vec<IVec3> = if roots.is_empty() {
        let mut walls: Vec<_> =
            cells.iter().filter(|(_, cell)| is_wall(cell.normal) && cell.at.dot(up) - foot < 2.0 * cells.size()).map(|(number, cell)| (number, cell.at)).collect();
        walls.sort_by(|a, b| order(a.0, b.0));
        // Far enough from each other that each of them is seen as a plant of its own.
        let mut all: Vec<(IVec3, Vec3)> = Vec::new();
        for wall in walls {
            if all.iter().all(|(_, at)| at.distance(wall.1) > length * 0.5) {
                all.push(wall);
            }
        }
        all.into_iter().map(|(number, _)| number).collect()
    } else {
        let nearest = |root: &Vec3| {
            let by = |a: &(IVec3, f32), b: &(IVec3, f32)| a.1.total_cmp(&b.1).then_with(|| order(a.0, b.0));
            let found = cells.iter().filter(|(_, cell)| cell.normal != Vec3::ZERO);
            let distance = |(number, cell): (IVec3, &crate::cells::Cell)| (number, cell.at.distance_squared(*root));
            let closest = found.map(distance).min_by(by)?;
            // At the foot of a wall the cell on the ground can be a little closer.
            if root.dot(up) - foot < 2.0 * cells.size() && !is_wall(cells.get(closest.0)?.normal) {
                let wall = cells.iter().filter(|(_, cell)| is_wall(cell.normal)).map(distance).min_by(by);
                let max_wall = closest.1.sqrt() + cells.size() * 0.5;
                return Some(wall.filter(|wall| wall.1 <= max_wall * max_wall).unwrap_or(closest));
            }
            Some(closest)
        };
        roots.iter().filter_map(nearest).map(|(number, _)| number).collect()
    };
    found.dedup();
    found
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cells::tests::block;

    fn house() -> Cells {
        let (points, faces) = block(Vec3::new(-3.0, 0.0, -2.0), Vec3::new(3.0, 3.0, 2.0));
        Cells::new(&points, &faces, 0.08)
    }

    #[test]
    fn it_climbs_the_wall_that_it_is_planted_at() {
        let (cells, root) = (house(), Vec3::new(0.0, 0.0, 2.1));
        let climbing = Climbing { length: 2.5, seed: 3, ..Default::default() };
        let leaves = climb(&cells, &[root], &climbing);
        assert_eq!(leaves, climb(&cells, &[root], &climbing));
        let highest = leaves.iter().map(|leaf| leaf.at.y).fold(0.0, f32::max);
        println!("{} wall leaves reach {highest:.3} m", leaves.len());
        assert!(leaves.len() > 40, "{}", leaves.len());
        assert!(highest > 1.2, "{highest}");
        for (number, leaf) in leaves.iter().enumerate() {
            assert!((leaf.rotation * Vec3::Y).dot(leaf.normal) > 0.99 && leaf.rotation.is_normalized(), "{leaf:?}");
            assert!(leaf.at.distance(root) < 2.8 && leaf.normal.z > -0.5, "{leaf:?}");
            assert!(leaves[number + 1..].iter().all(|other| other.at.distance(leaf.at) > 0.09 || other.normal.dot(leaf.normal) <= 0.0));
        }
        // With half of it only the lower part is there.
        let high = |need: f32| leaves.iter().filter(|leaf| leaf.need <= need).map(|leaf| leaf.at.y).fold(0.0, f32::max);
        assert!(high(0.3) < high(1.0) * 0.7);
    }

    #[test]
    fn a_long_one_goes_over_the_roof() {
        let leaves = climb(&house(), &[Vec3::new(0.0, 0.0, 2.0)], &Climbing { length: 7.0, ..Default::default() });
        let top = leaves.iter().filter(|leaf| leaf.normal.y > 0.9).count();
        let high = leaves.iter().map(|leaf| leaf.at.y).fold(0.0, f32::max);
        println!("{} leaves, {top} on the roof, highest {high:.3} m", leaves.len());
        assert!(leaves.iter().any(|leaf| leaf.normal.y > 0.9), "{}", leaves.len());
    }

    #[test]
    fn without_roots_it_starts_at_the_foot_all_around() {
        let leaves = climb(&house(), &[], &Climbing { length: 2.0, ..Default::default() });
        for way in [Vec3::X, Vec3::NEG_X, Vec3::Z, Vec3::NEG_Z] {
            assert!(leaves.iter().any(|leaf| leaf.normal.dot(way) > 0.9), "{way}");
        }
        assert!(climb(&Cells::default(), &[], &Climbing::default()).is_empty());
    }
}
