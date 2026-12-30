//! Lines through the world. A river flows along one, and whoever patrols walks along one.

use std::{cell::RefCell, collections::HashMap, sync::Arc};

use glam::{Affine3, Vec2, Vec3};
use horizon_scene::{Component, Context, EntityId, World};
use serde::{Deserialize, Serialize};

use crate::water::place;

/// How a path goes through its points.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum PathCorners3D {
    /// In a curve.
    #[default]
    Smooth,
    /// Straight from one to the next, with a corner at each.
    Sharp,
}

/// A line from its first point to its last one. By itself it draws nothing.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Path3D {
    /// The places it goes through, seen from the entity.
    pub points: Vec<Vec3>,
    /// Metres from side to side at each of the points. `width` counts where nothing stands.
    pub widths: Vec<f32>,
    /// Metres from side to side where `widths` says nothing.
    pub width: f32,
    /// Whether it goes on from the last point to the first one.
    pub closed: bool,
    /// Whether it goes through its points in a curve, or straight from one to the next.
    #[serde(default)]
    pub corners: PathCorners3D,
}

impl Default for Path3D {
    fn default() -> Self {
        Self { points: vec![Vec3::new(-10.0, 0.0, 0.0), Vec3::new(10.0, 0.0, 0.0)], widths: vec![], width: 4.0, closed: false, corners: PathCorners3D::Smooth }
    }
}

impl Component for Path3D {
    fn initialize(&mut self, ctx: &mut Context<'_>) {
        place(ctx);
        ctx.resources.get_or_default::<Lines>();
    }
    fn stays_as_it_is(&self) -> bool {
        true
    }
}

impl Path3D {
    /// The line of an entity as it lies in the world now. The same one comes back as long as neither the path nor its place
    /// changes. `None` without a path, and for one that has no length.
    pub fn line(world: &World, entity: EntityId) -> Option<Arc<Line>> {
        let path = world.entity(entity)?.enabled_components::<Self>().next()?;
        let place = world.world_matrix(entity)?;
        // Only a world that never ran has none.
        let Some(lines) = world.resources.get::<Lines>() else {
            return Line::of(path, place).map(Arc::new);
        };
        let mut lines = lines.0.borrow_mut();
        if let Some(line) = lines.get(&entity).filter(|line| line.is_of(path, place)) {
            return Some(line.clone());
        }
        lines.retain(|entity, _| world.entity(*entity).is_some());
        let line = Arc::new(Line::of(path, place)?);
        lines.insert(entity, line.clone());
        Some(line)
    }
}

/// The lines somebody has asked for. They follow from the paths, so nobody saves them.
#[derive(Default)]
pub(crate) struct Lines(RefCell<HashMap<EntityId, Arc<Line>>>);

/// So many cuts a line has at most. A longer one than this many metres has them farther apart.
pub(crate) const MOST_CUTS: usize = 4_096;
/// It is nowhere narrower than this share of `width`, or the water of a river would shoot.
pub(crate) const NARROWEST: f32 = 0.05;
/// Metres up or down on each along the ground from which on a line is steep, and the most metres between two cuts there.
const STEEP: f32 = 0.35;
const FINE: f32 = 0.35;
/// Points nearer to each other than this many metres are one.
const APART: f32 = 0.01;
/// The cuts of a line that goes straight up lie up to this many metres beside each other, as numbers far from 0 aren't exact.
const UPRIGHT: f32 = 0.002;

/// A line cut through from side to side.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Cut {
    /// The middle, in the world.
    pub at: Vec3,
    /// Where it goes, along x and z of the world. 1 long, and 0 only if all of it goes straight up or down.
    pub along: Vec2,
    /// Metres from the middle to a side.
    pub half: f32,
    /// Metres from the beginning.
    pub gone: f32,
}

/// What a line is made of. All of it is finite.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct Laid {
    pub(crate) points: Vec<Vec3>,
    pub(crate) widths: Vec<f32>,
    pub(crate) width: f32,
    pub(crate) closed: bool,
    #[serde(default)]
    pub(crate) corners: PathCorners3D,
    pub(crate) place: Affine3,
}

/// The way of a [`Path3D`] through the world, cut about every metre.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(try_from = "Laid", into = "Laid")]
pub struct Line {
    pub(crate) laid: Laid,
    cuts: Vec<Cut>,
    places: Arc<[Vec3]>,
    control_cuts: Vec<usize>,
}

/// Two are the same if they were laid the same.
impl PartialEq for Line {
    fn eq(&self, other: &Self) -> bool {
        self.laid == other.laid
    }
}
// Nothing in it is not a number.
impl Eq for Line {}

impl From<Line> for Laid {
    fn from(line: Line) -> Self {
        line.laid
    }
}

impl TryFrom<Laid> for Line {
    type Error = &'static str;
    fn try_from(laid: Laid) -> Result<Self, Self::Error> {
        Self::new(laid).ok_or("a path requires at least 2 different points, a closed path at least 3")
    }
}

impl Line {
    /// Of a path whose entity stands there. `None` for one without a length.
    pub fn of(path: &Path3D, place: Affine3) -> Option<Self> {
        let Path3D { points, widths, width, closed, corners } = path.clone();
        Self::new(Laid { points, widths, width, closed, corners, place })
    }

    pub(crate) fn is_of(&self, path: &Path3D, place: Affine3) -> bool {
        let laid = &self.laid;
        laid.place == place
            && laid.width == path.width
            && laid.closed == path.closed
            && laid.corners == path.corners
            && laid.points == path.points
            && laid.widths == path.widths
    }

    fn new(laid: Laid) -> Option<Self> {
        let place = laid.place;
        let scale = place.matrix3.x_axis.length();
        let full = laid.width * scale;
        let finite = laid.points.iter().all(|point| point.is_finite()) && laid.widths.iter().all(|wide| wide.is_finite());
        if !(finite && place.is_finite() && full.is_finite()) {
            return None;
        }
        let mut points: Vec<(Vec3, f32)> = vec![];
        for (number, point) in laid.points.iter().enumerate() {
            let point = place.transform_point3(*point);
            let wide = laid.widths.get(number).copied().unwrap_or(laid.width).max(laid.width * NARROWEST).max(0.0);
            if points.last().is_none_or(|(last, _)| last.distance(point) > APART) {
                points.push((point, wide * scale * 0.5));
            }
        }
        // Who closes it by hand means the same.
        if laid.closed && points.len() > 1 && points[0].0.distance(points[points.len() - 1].0) <= APART {
            points.pop();
        }
        if points.len() < if laid.closed { 3 } else { 2 } || points.iter().any(|(at, half)| !at.is_finite() || !half.is_finite()) {
            return None;
        }
        // The first one comes again at the end of a closed line.
        let many = points.len();
        let ends = if laid.closed { many } else { many - 1 };
        let point = |number: usize| points[number % many];
        let straight: f32 = (0..ends).map(|number| point(number).0.distance(point(number + 1).0)).sum();
        // A bend of a brook is as round as one of a river.
        let least = straight * 1.5 / (MOST_CUTS - many.min(MOST_CUTS / 2)) as f32;
        let usual = (full * 0.25).clamp(0.25, 1.0);
        let is_sharp = laid.corners == PathCorners3D::Sharp;
        let mut cuts = vec![Cut { at: points[0].0, along: Vec2::ZERO, half: points[0].1, gone: 0.0 }];
        let mut control_cuts = vec![0];
        for number in 0..ends {
            let ((from, wide), (to, next)) = (point(number), point(number + 1));
            // Beyond the ends of an open line it goes straight on.
            let before = if number > 0 || laid.closed { point(number + many - 1).0 } else { from * 2.0 - to };
            let after = if number + 1 < ends || laid.closed { point(number + 2).0 } else { to * 2.0 - from };
            // One sees the bend at the top of a fall.
            let is_steep = (to.y - from.y).abs() > STEEP * Vec2::new(to.x - from.x, to.z - from.z).length();
            let step = if is_steep { usual.min(FINE) } else { usual }.max(least);
            let pieces = (from.distance(to) / step).ceil().max(1.0) as usize;
            for piece in 1..=pieces {
                let part = piece as f32 / pieces as f32;
                let mut at = match piece {
                    _ if piece == pieces => to,
                    _ if is_sharp => from.lerp(to, part),
                    _ => curve([before, from, to, after], part),
                };
                // It would swing past them and come back, and water doesn't flow up.
                let last = cuts[cuts.len() - 1];
                at.y = at.y.clamp(last.at.y.min(to.y), last.at.y.max(to.y));
                let gone = last.gone + last.at.distance(at);
                let half = wide + (next - wide) * part * part * (3.0 - 2.0 * part);
                cuts.push(Cut { at, along: Vec2::ZERO, half, gone });
            }
            control_cuts.push(cuts.len() - 1);
        }
        let flat = |at: Vec3| Vec2::new(at.x, at.z);
        let (mut last, end) = (Vec2::ZERO, cuts.len() - 1);
        for number in 0..=end {
            // The first and the last cut of a closed line are the same.
            let before = if number == 0 && laid.closed { end - 1 } else { number.saturating_sub(1) };
            let after = if number == end && laid.closed { 1 } else { (number + 1).min(end) };
            // Where it goes straight up or down it goes on as before.
            let way = if is_sharp {
                // Halfway between the two directions at a corner, however long the steps on both sides are.
                let to = |from: usize, to: usize| {
                    let way = flat(cuts[to].at) - flat(cuts[from].at);
                    if way.length() > UPRIGHT { way.normalize() } else { Vec2::ZERO }
                };
                to(before, number) + to(number, after)
            } else {
                flat(cuts[after].at) - flat(cuts[before].at)
            };
            last = if way.length() > UPRIGHT { way.normalize() } else { last };
            cuts[number].along = last;
        }
        if let Some(first) = cuts.iter().map(|cut| cut.along).find(|along| *along != Vec2::ZERO) {
            cuts.iter_mut().take_while(|cut| cut.along == Vec2::ZERO).for_each(|cut| cut.along = first);
        }
        let places = cuts.iter().map(|cut| cut.at).collect();
        Some(Self { laid, cuts, places, control_cuts })
    }

    /// The cuts at authored points, including the closing cut of a closed path.
    pub fn control_cuts(&self) -> impl ExactSizeIterator<Item = &Cut> + '_ {
        self.control_cuts.iter().map(|&index| &self.cuts[index])
    }

    pub fn cuts(&self) -> &[Cut] {
        &self.cuts
    }

    /// The middles of the cuts. A closed line has its first one again at the end.
    pub fn places(&self) -> &Arc<[Vec3]> {
        &self.places
    }

    pub fn is_closed(&self) -> bool {
        self.laid.closed
    }

    /// Metres along the middle.
    pub fn length(&self) -> f32 {
        self.cuts[self.cuts.len() - 1].gone
    }

    /// The place so many metres from the beginning. An open line ends at its ends, and a closed one goes round, also backwards.
    pub fn position_at(&self, metres: f32) -> Vec3 {
        let length = self.length();
        let metres = if self.laid.closed { metres.rem_euclid(length) } else { metres.clamp(0.0, length) };
        let next = self.cuts.partition_point(|cut| cut.gone <= metres).clamp(1, self.cuts.len() - 1);
        let [from, to] = [self.cuts[next - 1], self.cuts[next]];
        from.at.lerp(to.at, ((metres - from.gone) / (to.gone - from.gone).max(1.0e-9)).clamp(0.0, 1.0))
    }

    /// How many metres from the beginning the place of the line is that lies nearest to this one.
    pub fn distance_at(&self, position: Vec3) -> f32 {
        let near = |pair: &[Cut]| {
            let way = pair[1].at - pair[0].at;
            let part = ((position - pair[0].at).dot(way) / way.length_squared().max(1.0e-12)).clamp(0.0, 1.0);
            (pair[0].at.lerp(pair[1].at, part).distance_squared(position), pair[0].gone + (pair[1].gone - pair[0].gone) * part)
        };
        self.cuts.windows(2).map(near).min_by(|a, b| a.0.total_cmp(&b.0)).map_or(0.0, |(_, gone)| gone)
    }
}

/// A smooth line through the middle two of four points, after Barry and Goldman. The way from one point to the next counts with
/// the root of its length, so that it makes no loops where points are near each other.
fn curve(points: [Vec3; 4], part: f32) -> Vec3 {
    let mut times = [0.0; 4];
    for next in 1..4 {
        times[next] = times[next - 1] + points[next].distance(points[next - 1]).sqrt().max(1.0e-3);
    }
    let time = times[1] + (times[2] - times[1]) * part;
    let mix = |a: Vec3, b: Vec3, from: usize, to: usize| a.lerp(b, (time - times[from]) / (times[to] - times[from]));
    let [a, b, c] = [0, 1, 2].map(|at| mix(points[at], points[at + 1], at, at + 1));
    mix(mix(a, b, 0, 2), mix(b, c, 1, 3), 1, 2)
}

#[cfg(test)]
mod tests {
    use horizon_scene::{Spatial, Transform3D};

    use super::*;

    fn round() -> Path3D {
        let points = vec![Vec3::ZERO, Vec3::new(10.0, 0.0, 0.0), Vec3::new(10.0, 2.0, 10.0), Vec3::new(0.0, 0.0, 10.0)];
        Path3D { points, closed: true, ..Default::default() }
    }

    #[test]
    fn a_place_and_its_metres_belong_together() {
        for closed in [false, true] {
            let line = Line::of(&Path3D { closed, ..round() }, Affine3::IDENTITY).unwrap();
            for step in 0..50 {
                let metres = line.length() * (step as f32 + 0.5) / 50.0;
                let back = line.distance_at(line.position_at(metres));
                assert!((back - metres).abs() < 1.0e-2, "{back} for {metres}, closed {closed}");
            }
            // Beside it the nearest place counts, and the line goes through each of its points.
            for point in round().points {
                assert!(line.position_at(line.distance_at(point)).distance(point) < 1.0e-3);
                assert!(line.position_at(line.distance_at(point + Vec3::Y * 0.5)).distance(point) < 0.5);
            }
        }
    }

    #[test]
    fn an_open_line_ends_and_a_closed_one_goes_round() {
        let open = Line::of(&Path3D { closed: false, ..round() }, Affine3::IDENTITY).unwrap();
        let (first, last) = (round().points[0], round().points[3]);
        assert_eq!([open.position_at(-5.0), open.position_at(1.0e6)], [first, last]);
        assert!(!open.is_closed() && open.places()[open.places().len() - 1] == last);

        let closed = Line::of(&round(), Affine3::IDENTITY).unwrap();
        let length = closed.length();
        assert!(length > open.length() + 9.0 && closed.places()[0] == closed.places()[closed.places().len() - 1]);
        for metres in [1.0, 7.5, length - 0.5] {
            for turns in [-2.0, -1.0, 1.0, 3.0] {
                let away = closed.position_at(metres).distance(closed.position_at(metres + turns * length));
                assert!(away < 0.02, "{away} m after {turns} turns");
            }
        }
        // It has no corner where it closes.
        let cuts = closed.cuts();
        assert_eq!(cuts[0].along, cuts[cuts.len() - 1].along);
        assert!(cuts.windows(2).all(|pair| pair[0].along.dot(pair[1].along) > 0.9));
        // The first point once more at the end changes nothing.
        let mut twice = round();
        twice.points.push(twice.points[0]);
        assert_eq!(Line::of(&twice, Affine3::IDENTITY).unwrap().places(), closed.places());
    }

    #[test]
    fn sharp_corners_are_joined_by_straight_lines() {
        for closed in [false, true] {
            let path = Path3D { closed, corners: PathCorners3D::Sharp, ..round() };
            let line = Line::of(&path, Affine3::IDENTITY).unwrap();
            let count = path.points.len();
            let ends = if closed { count } else { count - 1 };
            let long: f32 = (0..ends).map(|at| path.points[at].distance(path.points[(at + 1) % count])).sum();
            assert!((line.length() - long).abs() < 1.0e-3, "{} for {long}, closed {closed}", line.length());
            for point in &path.points {
                assert!(line.places().iter().any(|at| at.distance(*point) < 1.0e-4), "{point}");
            }
            // A corner looks halfway, and next to it the line goes straight.
            let at = |point: Vec3| line.cuts().iter().position(|cut| cut.at.distance(point) < 1.0e-4).unwrap();
            let corner = at(Vec3::new(10.0, 0.0, 0.0));
            let along = |number: usize| line.cuts()[number].along;
            assert!(along(corner).distance(Vec2::ONE.normalize()) < 1.0e-4, "{}", along(corner));
            assert!(along(corner - 1).distance(Vec2::X) < 1.0e-4 && along(corner + 1).distance(Vec2::Y) < 1.0e-4);
        }
        assert!(Line::of(&round(), Affine3::IDENTITY).unwrap().length() > 40.5, "a curve is longer than the way straight on");
    }

    #[test]
    fn a_path_without_a_length_has_no_line() {
        let bad = [
            Path3D { points: vec![], ..Default::default() },
            Path3D { points: vec![Vec3::ONE; 5], ..Default::default() },
            Path3D { points: vec![Vec3::ZERO, Vec3::X], closed: true, ..Default::default() },
            Path3D { points: vec![Vec3::ZERO, Vec3::splat(f32::NAN)], ..Default::default() },
            Path3D { width: f32::INFINITY, ..Default::default() },
        ];
        for path in bad {
            assert!(Line::of(&path, Affine3::IDENTITY).is_none(), "{path:?}");
        }
        // A lift goes straight up, and nobody needs a width to walk.
        let lift = Path3D { points: vec![Vec3::ZERO, Vec3::Y * 9.0], width: 0.0, ..Default::default() };
        let lift = Line::of(&lift, Affine3::IDENTITY).unwrap();
        assert!((lift.length() - 9.0).abs() < 1.0e-4 && lift.position_at(4.0).distance(Vec3::Y * 4.0) < 1.0e-4);
        // Also far away, where its cuts don't lie exactly above each other.
        let far = Path3D { points: vec![Vec3::ZERO, Vec3::Y * 9.0], ..Default::default() };
        let far = Line::of(&far, Affine3::from_translation(Vec3::new(1_000.3, 0.0, -777.7))).unwrap();
        assert!(far.cuts().iter().all(|cut| cut.along == Vec2::ZERO));
    }

    /// Whoever walks along it goes by the pointer to see that it is another one.
    #[test]
    fn the_same_line_stays_until_its_path_or_its_place_changes() {
        let mut world = World::new();
        let id = world.spawn("Round");
        world.set_spatial(id, Spatial::D3(Transform3D { position: Vec3::new(100.0, 0.0, 0.0), ..Default::default() }));
        assert!(Path3D::line(&world, id).is_none());
        world.add(id, round());
        world.fixed_update(1.0 / 60.0);
        let line = Path3D::line(&world, id).unwrap();
        assert_eq!(line.places()[0], Vec3::new(100.0, 0.0, 0.0));
        world.fixed_update(1.0 / 60.0);
        assert!(Arc::ptr_eq(&line, &Path3D::line(&world, id).unwrap()));
        world.get_mut::<Path3D>(id).unwrap().points[1].z += 3.0;
        let pulled = Path3D::line(&world, id).unwrap();
        assert!(!Arc::ptr_eq(&line, &pulled) && *line != *pulled);
        world.set_spatial(id, Spatial::D3(Transform3D::default()));
        assert_eq!(Path3D::line(&world, id).unwrap().places()[0], Vec3::ZERO);
    }
}
