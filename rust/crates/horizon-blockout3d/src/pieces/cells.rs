//! Points strewn in a model, and the convex cell around each.

use glam::{DVec2, DVec3};
use horizon_mesh3d::convex::{Convex, Plane};

use super::{Cutting, MOST_PIECES, Pattern};

/// Pieces of wood are so many times longer along the grain.
const GRAIN: f64 = 4.0;
/// Something is flat when it is this much thinner than it is wide.
const FLAT: f64 = 0.12;
/// Of so many places the one that is furthest from all others is taken, for each point. More make the pieces more alike.
const TRIES: usize = 12;
/// One in so many splinters is a long board, and the others lie close around the places where the wood breaks, one of them for so
/// many splinters. They are at least this much of the usual distance apart.
const BOARDS: usize = 3;
const BREAKS: usize = 24;
const CLOSEST: f64 = 0.3;

/// Numbers that are the same everywhere, for one seed.
pub struct Dice(u64);

impl Dice {
    pub fn new(seed: u32) -> Self {
        Self(u64::from(seed).wrapping_mul(0x9e37_79b9_7f4a_7c15) ^ 0x5851_f42d_4c95_7f2d)
    }

    pub fn bits(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        mix(self.0)
    }

    /// From 0 to just below 1.
    pub fn roll(&mut self) -> f64 {
        (self.bits() >> 11) as f64 / (1u64 << 53) as f64
    }
}

pub fn mix(mut z: u64) -> u64 {
    z = (z ^ z >> 30).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    z = (z ^ z >> 27).wrapping_mul(0x94d0_49bb_1331_11eb);
    z ^ z >> 31
}

/// The room of one piece.
#[derive(Clone, Debug)]
pub struct Cell {
    pub body: Convex,
    /// What is behind each side it was made with: the number of another cell, or the end of all.
    pub tags: Vec<u32>,
}

impl Cell {
    /// Whether a side is one of the box around everything.
    pub fn is_rim(tag: u32) -> bool {
        Convex::BOX.contains(&tag)
    }

    /// The part of it below a plane, for something that takes up only that much.
    pub fn with(&self, plane: Plane) -> Self {
        let mut cell = self.clone();
        cell.body.cut(plane, u32::MAX);
        cell
    }
}

pub struct Strewn {
    points: Vec<DVec3>,
    /// How far apart two points count along each axis. Along the grain it is less.
    metric: DVec3,
    /// The axis of the grain, for wood.
    pub grain: Option<DVec3>,
    /// Metres across for a usual piece.
    pub usual: f64,
}

/// The axis along which something is longest and the one along which it is thinnest.
fn axes(size: DVec3) -> [usize; 2] {
    let sizes = size.to_array();
    let mut order = [0, 1, 2];
    // What stands has its grain upright if nothing else says so.
    order.sort_by(|a, b| sizes[*b].total_cmp(&sizes[*a]).then((*a != 1).cmp(&(*b != 1))));
    [order[0], order[2]]
}

pub fn strew(
    places: &[DVec3],
    indices: &[[u32; 3]],
    (low, high): (DVec3, DVec3),
    wanted: usize,
    cutting: &Cutting,
) -> Strewn {
    let size = high - low;
    let [long, thin] = axes(size);
    let middle_size = size.element_sum() - size[long] - size[thin];
    let mut dice = Dice::new(cutting.seed);
    let mut metric = DVec3::ONE;
    let mut grain = None;
    if cutting.pattern == Pattern::Splinters {
        metric[long] = 1.0 / GRAIN;
        grain = Some(DVec3::AXES[long]);
    }
    let points = if cutting.pattern == Pattern::Shards && size[thin] < middle_size * FLAT {
        rings(low, size, thin, wanted, &mut dice)
    } else {
        lumps(places, indices, wanted, metric, cutting.pattern, &mut dice)
    };
    let usual = usual(&points, metric, size);
    Strewn { points, metric, grain, usual }
}

/// How far a point is from the nearest other one, in the middle over all.
fn usual(points: &[DVec3], metric: DVec3, size: DVec3) -> f64 {
    let nearest = |at: usize| {
        let others = points.iter().enumerate().filter(|(other, _)| *other != at);
        others.map(|(_, p)| ((*p - points[at]) * metric).length()).fold(f64::INFINITY, f64::min)
    };
    let sum: f64 = (0..points.len()).map(nearest).filter(|d| d.is_finite()).sum();
    if sum > 0.0 { sum / points.len() as f64 } else { size.max_element() }
}

/// Rays that run out from a place near the middle, and rings around it.
fn rings(low: DVec3, size: DVec3, thin: usize, wanted: usize, dice: &mut Dice) -> Vec<DVec3> {
    let (across, up) = ((thin + 1) % 3, (thin + 2) % 3);
    let half = DVec2::new(size[across], size[up]) * 0.5;
    let from = DVec2::new(dice.roll() - 0.5, dice.roll() - 0.5) * half * 0.5;
    let reach = half.length();
    let turn = dice.roll();
    let strewn = |rays: usize, count: usize| {
        let mut dice = Dice(dice.0);
        let mut points = vec![from];
        for ring in 1..=count {
            // Each ring is wider than the one inside of it.
            let part = ring as f64 / count as f64;
            let radius = reach * part * (0.35 + 0.65 * part);
            for ray in 0..rays {
                let [a, b] = [dice.roll(), dice.roll()];
                let shift = 0.5 * (ring % 2) as f64;
                let angle = (ray as f64 + turn + shift + (a - 0.5) * 0.6) / rays as f64 * std::f64::consts::TAU;
                let at = from + DVec2::new(libm::cos(angle), libm::sin(angle)) * radius * (0.85 + 0.3 * b);
                if at.abs().cmplt(half).all() {
                    points.push(at);
                }
            }
        }
        points
    };
    // Many rays that go on outside of a pane are lost, so more of them are tried until there are enough.
    let mut best = vec![from];
    for rays in 5..=24usize {
        let points = strewn(rays, rays.div_ceil(3).max(2));
        let better = |points: &[DVec2]| points.len().abs_diff(wanted);
        if better(&points) < better(&best) {
            best = points;
        }
    }
    best.truncate(MOST_PIECES);
    let middle = low + size * 0.5;
    let place = |at: DVec2| {
        let mut place = middle;
        place[across] += at.x;
        place[up] += at.y;
        place
    };
    best.into_iter().map(place).collect()
}

/// Points in the model, as far from each other as chance and a few tries make them.
fn lumps(
    places: &[DVec3],
    indices: &[[u32; 3]],
    wanted: usize,
    metric: DVec3,
    pattern: Pattern,
    dice: &mut Dice,
) -> Vec<DVec3> {
    let corners = |triangle: usize| indices[triangle].map(|corner| places[corner as usize]);
    let mut sum = 0.0;
    let areas: Vec<f64> = (0..indices.len())
        .map(|triangle| {
            let [a, b, c] = corners(triangle);
            sum += (b - a).cross(c - a).length();
            sum
        })
        .collect();
    let mut place = || {
        let along = dice.roll() * sum;
        let triangle = areas.partition_point(|area| *area <= along).min(indices.len() - 1);
        let [a, b, c] = corners(triangle);
        let (mut u, mut v) = (dice.roll(), dice.roll());
        if u + v > 1.0 {
            (u, v) = (1.0 - u, 1.0 - v);
        }
        let on = a + (b - a) * u + (c - a) * v;
        let depth = dice.roll();
        // From the surface straight in, as far as it goes. So a point is inside also where the walls are thin.
        let Some(inward) = (c - a).cross(b - a).try_normalize() else { return on };
        let through = (0..indices.len())
            .filter(|other| *other != triangle)
            .filter_map(|other| hit(on, inward, corners(other)))
            .fold(f64::INFINITY, f64::min);
        if through.is_finite() { on + inward * through * depth } else { on }
    };
    // Crumbs are strewn without care, so some are large and some small.
    let tries = if pattern == Pattern::Crumbs { 2 } else { TRIES };
    let mut points: Vec<DVec3> = Vec::with_capacity(wanted);
    let boards = if pattern == Pattern::Splinters { wanted.div_ceil(BOARDS) } else { wanted };
    while points.len() < boards {
        let far = |p: DVec3| points.iter().map(|q| ((*q - p) * metric).length_squared()).fold(f64::INFINITY, f64::min);
        let mut best = place();
        let mut distance = far(best);
        for _ in 1..tries {
            let other = place();
            let is = far(other);
            if is > distance {
                (best, distance) = (other, is);
            }
        }
        if distance <= 0.0 {
            break;
        }
        points.push(best);
    }
    if points.len() < 2 || points.len() == wanted {
        return points;
    }
    let (low, high) = places.iter().fold((DVec3::INFINITY, DVec3::NEG_INFINITY), |(low, high), p| (low.min(*p), high.max(*p)));
    let apart = usual(&points, metric, high - low) * CLOSEST;
    let away = |from: &[DVec3], p: DVec3| from.iter().map(|q| ((*q - p) * metric).length()).fold(f64::INFINITY, f64::min);
    // It breaks near its middle first, like a pane.
    let mut breaks = vec![(low + high) * 0.5];
    breaks.extend(points.iter().copied().take(wanted / BREAKS));
    while points.len() < wanted {
        let tried: [DVec3; TRIES] = std::array::from_fn(|_| place());
        let mut best: Option<(f64, DVec3)> = None;
        for p in tried.into_iter().filter(|p| away(&points, *p) > apart) {
            let is = away(&breaks, p);
            if best.is_none_or(|(least, _)| is < least) {
                best = Some((is, p));
            }
        }
        // Where there is no more room, there are fewer.
        let Some((_, best)) = best else { break };
        points.push(best);
    }
    points
}

/// How far a ray goes until it meets a triangle from either side.
fn hit(from: DVec3, along: DVec3, [a, b, c]: [DVec3; 3]) -> Option<f64> {
    let (ab, ac) = (b - a, c - a);
    let p = along.cross(ac);
    let volume = ab.dot(p);
    if volume.abs() < 1e-14 {
        return None;
    }
    let t = from - a;
    let u = t.dot(p) / volume;
    let q = t.cross(ab);
    let v = along.dot(q) / volume;
    let far = ac.dot(q) / volume;
    (u >= 0.0 && v >= 0.0 && u + v <= 1.0 && far > 1e-6).then_some(far)
}

impl Strewn {
    pub fn len(&self) -> usize {
        self.points.len()
    }

    /// What is nearer to each point than to any other, in a box that is `reach` larger than the model all around.
    pub fn cells(&self, (low, high): (DVec3, DVec3), reach: f64) -> Vec<Cell> {
        let around = DVec3::splat(reach);
        let whole = Convex::block(low - around, high + around);
        let square = self.metric * self.metric;
        let cell = |at: usize| {
            let here = self.points[at];
            let mut others: Vec<(f64, usize)> = (0..self.points.len())
                .filter(|other| *other != at)
                .map(|other| (((self.points[other] - here) * self.metric).length_squared(), other))
                .collect();
            others.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));
            let mut body = whole.clone();
            for (distance, other) in others {
                // Whoever is twice as far as the furthest corner cuts nothing off, and neither does anybody after them.
                let far = |p: &DVec3| ((*p - here) * self.metric).length_squared();
                if distance > 4.0 * body.points.iter().map(far).fold(0.0, f64::max) {
                    break;
                }
                // The same plane for both, whichever of them asks, so that the two sides of a crack agree.
                let (first, second) = (at.min(other), at.max(other));
                let [a, b] = [self.points[first], self.points[second]];
                let normal = (b - a) * square;
                let Some(plane) = Plane::through((a + b) * 0.5, normal) else { continue };
                let plane = if at == first {
                    plane
                } else {
                    Plane { normal: -plane.normal, distance: -plane.distance }
                };
                body.cut(plane, other as u32);
            }
            Cell { tags: body.sides.iter().map(|side| side.tag).collect(), body }
        };
        (0..self.points.len()).map(cell).collect()
    }
}
