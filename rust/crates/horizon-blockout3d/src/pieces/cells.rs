//! Points strewn in a model, and the convex cell around each.

use std::sync::Arc;

use glam::{DVec2, DVec3, Vec3};
use horizon_mesh3d::convex::{Convex, Plane};

use super::{Cutting, MOST_PIECES, Pattern, PiecesError, Run, Spread, each};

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
/// Of so many places when the pieces around a point are the smallest, as only few lie near it. Pieces right there are this much
/// of the size of those that are furthest away.
const TRIES_AT_POINT: usize = 48;
const SMALLEST: f64 = 0.12;
/// Slabs are so many times flatter than wide.
const SLABS: f64 = 4.0;
/// Triangles that have one box around them, and places that one job works out.
const TOGETHER: usize = 64;
const PLACES: usize = 16;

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

/// The triangles of the model, with boxes around those that follow each other.
pub struct Faces {
    places: Vec<DVec3>,
    indices: Vec<[u32; 3]>,
    boxes: Vec<(DVec3, DVec3)>,
    bounds: (DVec3, DVec3),
    /// Twice the area of all triangles up to each one.
    areas: Vec<f64>,
}

impl Faces {
    pub fn new(places: Vec<DVec3>, indices: Vec<[u32; 3]>) -> Self {
        let around = |some: &[[u32; 3]]| {
            let corners = some.iter().flatten().map(|corner| places[*corner as usize]);
            corners.fold((DVec3::INFINITY, DVec3::NEG_INFINITY), |(low, high), p| (low.min(p), high.max(p)))
        };
        let boxes: Vec<_> = indices.chunks(TOGETHER).map(around).collect();
        let bounds = boxes.iter().fold((DVec3::INFINITY, DVec3::NEG_INFINITY), |(low, high), (from, to)| (low.min(*from), high.max(*to)));
        let mut sum = 0.0;
        let area = |corners: &[u32; 3]| {
            let [a, b, c] = corners.map(|corner| places[corner as usize]);
            sum += (b - a).cross(c - a).length();
            sum
        };
        let areas = indices.iter().map(area).collect();
        Self { places, indices, boxes, bounds, areas }
    }

    fn corners(&self, triangle: usize) -> [DVec3; 3] {
        self.indices[triangle].map(|corner| self.places[corner as usize])
    }

    /// Tests a point against the nearest oriented crossing of a closed mesh.
    pub(super) fn contains(&self, point: DVec3) -> bool {
        if point.cmplt(self.bounds.0).any() || point.cmpgt(self.bounds.1).any() {
            return false;
        }
        let direction = DVec3::new(1.0, 0.173_628, 0.386_24);
        let (mut nearest, mut inside) = (f64::INFINITY, false);
        for (number, (low, high)) in self.boxes.iter().enumerate() {
            if !passes(point, direction, *low, *high, nearest) {
                continue;
            }
            let first = number * TOGETHER;
            for triangle in first..(first + TOGETHER).min(self.indices.len()) {
                let [a, b, c] = self.corners(triangle);
                if let Some(distance) = hit(point, direction, [a, b, c]).filter(|distance| *distance < nearest) {
                    nearest = distance;
                    inside = (b - a).cross(c - a).dot(direction) > 0.0;
                }
            }
        }
        inside
    }

    /// A place in the model, by four numbers from 0 to 1.
    fn place(&self, [along, mut u, mut v, depth]: [f64; 4]) -> DVec3 {
        let along = along * self.areas.last().copied().unwrap_or(0.0);
        let triangle = self.areas.partition_point(|area| *area <= along).min(self.indices.len() - 1);
        let [a, b, c] = self.corners(triangle);
        if u + v > 1.0 {
            (u, v) = (1.0 - u, 1.0 - v);
        }
        let on = a + (b - a) * u + (c - a) * v;
        // From the surface straight in, as far as it goes. So a point is inside also where the walls are thin.
        let Some(inward) = (c - a).cross(b - a).try_normalize() else { return on };
        let mut through = f64::INFINITY;
        for (number, (low, high)) in self.boxes.iter().enumerate() {
            if !passes(on, inward, *low, *high, through) {
                continue;
            }
            let first = number * TOGETHER;
            for other in (first..(first + TOGETHER).min(self.indices.len())).filter(|other| *other != triangle) {
                if let Some(far) = hit(on, inward, self.corners(other)) {
                    through = through.min(far);
                }
            }
        }
        if through.is_finite() { on + inward * through * depth } else { on }
    }
}

/// Whether a ray comes into a box before it has gone `most`.
fn passes(from: DVec3, along: DVec3, low: DVec3, high: DVec3, most: f64) -> bool {
    let (mut enters, mut leaves) = (0.0f64, most);
    for axis in 0..3 {
        // A little more, so that nothing on the border is lost to rounding.
        let (low, high) = (low[axis] - 1e-6 - from[axis], high[axis] + 1e-6 - from[axis]);
        if along[axis] == 0.0 {
            if low > 0.0 || high < 0.0 {
                return false;
            }
            continue;
        }
        let (a, b) = (low / along[axis], high / along[axis]);
        (enters, leaves) = (enters.max(a.min(b)), leaves.min(a.max(b)));
    }
    enters <= leaves
}

pub fn strew(
    model: &Arc<Faces>,
    (low, high): (DVec3, DVec3),
    wanted: usize,
    cutting: &Cutting,
    scale: Vec3,
    run: &Run,
) -> Result<Strewn, PiecesError> {
    let size = high - low;
    let [long, thin] = axes(size);
    let middle_size = size.element_sum() - size[long] - size[thin];
    let mut dice = Dice::new(cutting.seed);
    let mut metric = DVec3::ONE;
    let mut grain = None;
    let splinters = cutting.pattern == Pattern::Splinters;
    if splinters {
        grain = Some(DVec3::AXES[long]);
    }
    let is_flat = size[thin] < middle_size * FLAT;
    match cutting.spread {
        Spread::Auto if splinters => metric[long] = 1.0 / GRAIN,
        Spread::Grain => metric[long] = 1.0 / GRAIN,
        Spread::Slabs => metric[if is_flat && thin == 1 { long } else { 1 }] = SLABS,
        _ => {}
    }
    let center = (cutting.spread == Spread::Point).then(|| (cutting.center * scale).as_dvec3().clamp(low, high));
    let in_rings = matches!(cutting.spread, Spread::Auto | Spread::Point);
    let points = if in_rings && cutting.pattern == Pattern::Shards && is_flat {
        rings(low, size, thin, wanted, center, &mut dice)
    } else {
        let sizes = center.map(|center| (center, size.length() * 0.5));
        let how = How { metric, sizes, pattern: cutting.pattern, boards: splinters && matches!(cutting.spread, Spread::Auto | Spread::Grain) };
        lumps(model, wanted, &how, &mut dice, run)?
    };
    let usual = usual(&points, metric, size);
    Ok(Strewn { points, metric, grain, usual })
}

/// How points are strewn.
struct How {
    metric: DVec3,
    /// Where the pieces are the smallest, and how far away they are as large as they get.
    sizes: Option<(DVec3, f64)>,
    pattern: Pattern,
    /// Some long boards, and splinters around the places where they break.
    boards: bool,
}

impl How {
    /// How large pieces are at a place, compared to the largest.
    fn size_at(&self, p: DVec3) -> f64 {
        self.sizes.map_or(1.0, |(center, reach)| (SMALLEST + p.distance(center) / reach).min(1.0))
    }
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

/// Rays that run out from `center`, or from a place near the middle, and rings around it.
fn rings(low: DVec3, size: DVec3, thin: usize, wanted: usize, center: Option<DVec3>, dice: &mut Dice) -> Vec<DVec3> {
    let (across, up) = ((thin + 1) % 3, (thin + 2) % 3);
    let half = DVec2::new(size[across], size[up]) * 0.5;
    let from = DVec2::new(dice.roll() - 0.5, dice.roll() - 0.5) * half * 0.5;
    let from = center.map_or(from, |center| {
        let at = center - low - size * 0.5;
        // Right on the edge half of the pane would have no point of its own.
        DVec2::new(at[across], at[up]).clamp(half * -0.95, half * 0.95)
    });
    let reach = half.length() + if center.is_some() { from.length() } else { 0.0 };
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
fn lumps(model: &Arc<Faces>, wanted: usize, how: &How, dice: &mut Dice, run: &Run) -> Result<Vec<DVec3>, PiecesError> {
    let metric = how.metric;
    // The dice are thrown in one order, and only then the places are worked out on many threads.
    let mut places = |count: usize| -> Result<Vec<DVec3>, PiecesError> {
        let rolls: Vec<[f64; 4]> = (0..count).map(|_| std::array::from_fn(|_| dice.roll())).collect();
        let model = model.clone();
        let some = each(run, count.div_ceil(PLACES), move |at| {
            rolls.iter().skip(at * PLACES).take(PLACES).map(|rolls| model.place(*rolls)).collect::<Vec<_>>()
        })?;
        Ok(some.into_iter().flatten().collect())
    };
    // Crumbs are strewn without care, so some are large and some small.
    let tries = match how.sizes {
        Some(_) => TRIES_AT_POINT,
        None if how.pattern == Pattern::Crumbs => 2,
        None => TRIES,
    };
    let mut points: Vec<DVec3> = Vec::with_capacity(wanted);
    let boards = if how.boards { wanted.div_ceil(BOARDS) } else { wanted };
    if how.sizes.is_some() {
        // One lies right there, or as near as the model comes to it.
        let near = |p: &DVec3| how.size_at(*p);
        points.extend(places(TRIES_AT_POINT * 4)?.into_iter().min_by(|a, b| near(a).total_cmp(&near(b))));
    }
    for tried in places(boards * tries)?.chunks(tries) {
        if points.len() >= boards {
            break;
        }
        let far = |p: DVec3| {
            let nearest = points.iter().map(|q| ((*q - p) * metric).length_squared()).fold(f64::INFINITY, f64::min);
            nearest / how.size_at(p).powi(2)
        };
        let mut best = tried[0];
        let mut distance = far(best);
        for other in &tried[1..] {
            let (other, is) = (*other, far(*other));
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
        return Ok(points);
    }
    let (low, high) = model.places.iter().fold((DVec3::INFINITY, DVec3::NEG_INFINITY), |(low, high), p| (low.min(*p), high.max(*p)));
    let apart = usual(&points, metric, high - low) * CLOSEST;
    let away = |from: &[DVec3], p: DVec3| from.iter().map(|q| ((*q - p) * metric).length()).fold(f64::INFINITY, f64::min);
    // It breaks near its middle first, like a pane.
    let mut breaks = vec![(low + high) * 0.5];
    breaks.extend(points.iter().copied().take(wanted / BREAKS));
    for tried in places((wanted - points.len()) * TRIES)?.chunks(TRIES) {
        let mut best: Option<(f64, DVec3)> = None;
        for p in tried.iter().copied().filter(|p| away(&points, *p) > apart) {
            let is = away(&breaks, p);
            if best.is_none_or(|(least, _)| is < least) {
                best = Some((is, p));
            }
        }
        // Where there is no more room, there are fewer.
        let Some((_, best)) = best else { break };
        points.push(best);
    }
    Ok(points)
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
