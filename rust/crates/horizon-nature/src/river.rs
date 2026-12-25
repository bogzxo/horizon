//! Rivers: a line over the ground with water that flows along it.

use std::sync::Arc;

use glam::{Affine3, Vec2, Vec3};
use horizon_core::Color;
use horizon_scene::{Component, Context};
use serde::{Deserialize, Serialize};

use crate::water::{ask, place};

/// A river or a brook. It flows from its first point to its last one.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct River3D {
    /// The middle of its surface, seen from the entity. A smooth line goes through them.
    pub points: Vec<Vec3>,
    /// Metres from bank to bank at each of the points. `width` counts where nothing stands.
    pub widths: Vec<f32>,
    /// Metres from bank to bank where `widths` says nothing.
    pub width: f32,
    /// Metres down to its ground.
    pub depth: f32,
    /// Metres a second in the middle, where it is as wide as `width`. Where it is narrow it flows faster.
    pub speed: f32,
    /// Metres by which it is higher after minutes of the strongest rain.
    pub rise: f32,
    /// Metres one can see into it.
    pub visibility: f32,
    /// Of deep water.
    pub color: Color,
    /// How much foam there is where it is fast and around what lies in it, from 0 to 1.
    pub foam: f32,
}

impl Default for River3D {
    fn default() -> Self {
        Self {
            points: vec![Vec3::new(-10.0, 0.0, 0.0), Vec3::new(10.0, 0.0, 0.0)],
            widths: vec![],
            width: 4.0,
            depth: 1.0,
            speed: 1.0,
            rise: 0.0,
            visibility: 3.0,
            color: Color::rgba(0.19, 0.44, 0.41, 1.0),
            foam: 1.0,
        }
    }
}

impl Component for River3D {
    fn initialize(&mut self, ctx: &mut Context<'_>) {
        place(ctx);
    }
    fn fixed_update(&mut self, ctx: &mut Context<'_>, _: f32) {
        ask(ctx);
    }
    fn stays_as_it_is(&self) -> bool {
        true
    }
}

/// So many cuts a river has at most. A longer one than this many metres has them farther apart.
const MOST_CUTS: usize = 4_096;
/// It is nowhere narrower than this share of `width`, or its water would shoot.
const NARROWEST: f32 = 0.05;
/// Points nearer to each other than this many metres are one.
const APART: f32 = 0.01;
/// Metres along a river that ends in a lake over which it comes to rest, and over which its surface goes down to that of the lake.
const RESTS: f32 = 3.0;
const SINKS: f32 = 20.0;
/// Metres up or down between the end of a river and a lake that it still flows into.
const MEETS: f32 = 1.0;

/// A river cut through from bank to bank.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Cut {
    /// The middle of the surface at rest, in the world.
    pub at: Vec3,
    /// Where it flows, along x and z of the world. 1 long.
    pub along: Vec2,
    /// Metres from the middle to a bank.
    pub half: f32,
    /// Metres from the beginning.
    pub gone: f32,
}

/// What a course is made of. All of it is finite.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
struct Laid {
    points: Vec<Vec3>,
    widths: Vec<f32>,
    width: f32,
    place: Affine3,
}

/// The way a river takes through the world, cut about every metre.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(try_from = "Laid", into = "Laid")]
pub struct Course {
    laid: Laid,
    cuts: Vec<Cut>,
    /// The box around it, banks included.
    low: Vec3,
    high: Vec3,
    /// Squares over it, `across` of them in a row along x, each `cell` metres wide. `starts` says from where on in `listed` the
    /// pieces of a square stand. A piece goes from the cut with its number to the next one.
    cell: f32,
    across: usize,
    starts: Vec<u32>,
    listed: Vec<u32>,
}

/// Two are the same if they were laid the same.
impl PartialEq for Course {
    fn eq(&self, other: &Self) -> bool {
        self.laid == other.laid
    }
}
// Nothing in it is not a number.
impl Eq for Course {}

impl From<Course> for Laid {
    fn from(course: Course) -> Self {
        course.laid
    }
}

impl TryFrom<Laid> for Course {
    type Error = &'static str;
    fn try_from(laid: Laid) -> Result<Self, Self::Error> {
        Self::new(laid).ok_or("a river needs two points that are apart")
    }
}

/// A place in a river.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Spot {
    /// The height of the surface at rest, in the world.
    pub level: f32,
    /// Where it flows, 1 long along x and z and with the metres that it goes down on each.
    pub along: Vec3,
    /// From -1 at the bank to the left of whoever goes with the water, over 0 in the middle, to 1 at the other one.
    pub across: f32,
    /// How wide it is here, as a share of `width`.
    pub share: f32,
    /// Metres from the beginning.
    pub gone: f32,
}

impl Course {
    /// Of a river whose entity stands there. `None` for one without a length or a width.
    pub fn of(river: &River3D, place: Affine3) -> Option<Self> {
        Self::new(Laid { points: river.points.clone(), widths: river.widths.clone(), width: river.width, place })
    }

    fn new(laid: Laid) -> Option<Self> {
        let place = laid.place;
        let scale = place.matrix3.x_axis.length();
        let full = laid.width * scale;
        let finite = laid.points.iter().all(|point| point.is_finite()) && laid.widths.iter().all(|wide| wide.is_finite());
        if !(finite && place.is_finite() && full.is_finite() && full > 0.0) {
            return None;
        }
        let mut points: Vec<(Vec3, f32)> = vec![];
        for (number, point) in laid.points.iter().enumerate() {
            let point = place.transform_point3(*point);
            let wide = laid.widths.get(number).copied().unwrap_or(laid.width).max(laid.width * NARROWEST);
            if points.last().is_none_or(|(last, _)| last.distance(point) > APART) {
                points.push((point, wide * scale * 0.5));
            }
        }
        if points.len() < 2 || points.iter().any(|(at, half)| !at.is_finite() || !half.is_finite()) {
            return None;
        }
        let straight: f32 = points.windows(2).map(|pair| pair[0].0.distance(pair[1].0)).sum();
        // A bend of a brook is as round as one of a river.
        let step = (full * 0.25).clamp(0.25, 1.0).max(straight * 1.5 / (MOST_CUTS - points.len().min(MOST_CUTS / 2)) as f32);
        let mut cuts = vec![Cut { at: points[0].0, along: Vec2::ZERO, half: points[0].1, gone: 0.0 }];
        for number in 1..points.len() {
            let [(from, wide), (to, next)] = [points[number - 1], points[number]];
            // Beyond the ends it goes straight on.
            let before = number.checked_sub(2).map_or(from * 2.0 - to, |at| points[at].0);
            let after = points.get(number + 1).map_or(to * 2.0 - from, |(at, _)| *at);
            let many = (from.distance(to) / step).ceil().max(1.0) as usize;
            for piece in 1..=many {
                let part = piece as f32 / many as f32;
                let mut at = if piece == many { to } else { curve([before, from, to, after], part) };
                // It would swing past them, and water doesn't flow up.
                at.y = at.y.clamp(from.y.min(to.y), from.y.max(to.y));
                let gone = cuts[cuts.len() - 1].gone + cuts[cuts.len() - 1].at.distance(at);
                let half = wide + (next - wide) * part * part * (3.0 - 2.0 * part);
                cuts.push(Cut { at, along: Vec2::ZERO, half, gone });
            }
        }
        let flat = |at: Vec3| Vec2::new(at.x, at.z);
        let mut last = Vec2::ZERO;
        for number in 0..cuts.len() {
            let (from, to) = (cuts[number.saturating_sub(1)].at, cuts[(number + 1).min(cuts.len() - 1)].at);
            // Where it falls straight down it goes on as before.
            last = (flat(to) - flat(from)).try_normalize().unwrap_or(last);
            cuts[number].along = last;
        }
        let first = cuts.iter().map(|cut| cut.along).find(|along| *along != Vec2::ZERO)?;
        cuts.iter_mut().take_while(|cut| cut.along == Vec2::ZERO).for_each(|cut| cut.along = first);

        let around = |cut: &Cut| (cut.at - Vec3::new(cut.half, 0.0, cut.half), cut.at + Vec3::new(cut.half, 0.0, cut.half));
        let (low, high) = cuts
            .iter()
            .map(around)
            .fold((Vec3::INFINITY, Vec3::NEG_INFINITY), |(low, high), (from, to)| (low.min(from), high.max(to)));
        let widest = cuts.iter().map(|cut| cut.half).fold(0.0, f32::max);
        let (size, mut cell) = (high - low, widest.max(4.0));
        let count = |cell: f32| [size.x, size.z].map(|metres| (metres / cell) as usize + 1);
        while count(cell).iter().product::<usize>() > (cuts.len() * 2).max(64) {
            cell *= 1.25;
        }
        let [across, rows] = count(cell);
        let mut course = Self { laid, cuts, low, high, cell, across, starts: vec![0; across * rows + 1], listed: vec![] };
        let squares = |course: &Self, piece: usize| {
            let (from, to) = (around(&course.cuts[piece]), around(&course.cuts[piece + 1]));
            let ([left, near], [right, far]) = (course.square(from.0.min(to.0)), course.square(from.1.max(to.1)));
            (near..=far).flat_map(move |row| (left..=right).map(move |column| row * across + column))
        };
        // First how many there are in each square, then from where on they stand.
        for piece in 0..course.cuts.len() - 1 {
            for square in squares(&course, piece) {
                course.starts[square + 1] += 1;
            }
        }
        for square in 1..course.starts.len() {
            course.starts[square] += course.starts[square - 1];
        }
        course.listed = vec![0; course.starts[across * rows] as usize];
        let mut next = course.starts.clone();
        for piece in 0..course.cuts.len() - 1 {
            for square in squares(&course, piece) {
                course.listed[next[square] as usize] = piece as u32;
                next[square] += 1;
            }
        }
        Some(course)
    }

    /// Column and row of the square with a place of the box.
    fn square(&self, place: Vec3) -> [usize; 2] {
        let rows = (self.starts.len() - 1) / self.across;
        let away = (place - self.low) / self.cell;
        [(away.x as usize).min(self.across - 1), (away.z as usize).min(rows - 1)]
    }

    pub fn cuts(&self) -> &[Cut] {
        &self.cuts
    }

    /// Metres along the middle.
    pub fn length(&self) -> f32 {
        self.cuts[self.cuts.len() - 1].gone
    }

    /// The place of the river over or under this one. `None` beside it.
    pub fn at(&self, place: Vec3) -> Option<Spot> {
        let inside = |at: f32, low: f32, high: f32| (low..=high).contains(&at);
        if !(inside(place.x, self.low.x, self.high.x) && inside(place.z, self.low.z, self.high.z)) {
            return None;
        }
        let [column, row] = self.square(place);
        let square = row * self.across + column;
        let pieces = &self.listed[self.starts[square] as usize..self.starts[square + 1] as usize];
        let place = Vec2::new(place.x, place.z);
        let near = |piece: u32| {
            let [from, to] = [0, 1].map(|next| self.cuts[piece as usize + next].at);
            let (start, way) = (Vec2::new(from.x, from.z), Vec2::new(to.x - from.x, to.z - from.z));
            let part = (place - start).dot(way) / way.length_squared().max(1.0e-9);
            let away = place - (start + way * part.clamp(0.0, 1.0));
            (away.length_squared(), part, piece as usize)
        };
        let (_, part, piece) = pieces.iter().map(|piece| near(*piece)).min_by(|a, b| a.0.total_cmp(&b.0))?;
        // It ends straight and not round.
        if (piece == 0 && part < 0.0) || (piece + 2 == self.cuts.len() && part > 1.0) {
            return None;
        }
        let ([from, to], part) = ([self.cuts[piece], self.cuts[piece + 1]], part.clamp(0.0, 1.0));
        let (at, half) = (from.at.lerp(to.at, part), from.half + (to.half - from.half) * part);
        let along = from.along.lerp(to.along, part).normalize_or(from.along);
        let away = place - Vec2::new(at.x, at.z);
        let across = away.length() / half;
        if across > 1.0 {
            return None;
        }
        Some(Spot {
            level: at.y,
            along: Vec3::new(along.x, self.slope(piece), along.y),
            across: across * along.perp_dot(away).signum(),
            share: self.share(half),
            gone: from.gone + (to.gone - from.gone) * part,
        })
    }

    /// The middle of each cut, in their order.
    pub fn middles(&self) -> impl Iterator<Item = Spot> {
        self.cuts.iter().enumerate().map(|(number, cut)| {
            let slope = self.slope(number.min(self.cuts.len() - 2));
            let along = Vec3::new(cut.along.x, slope, cut.along.y);
            Spot { level: cut.at.y, along, across: 0.0, share: self.share(cut.half), gone: cut.gone }
        })
    }

    /// Metres down for each metre on a piece. A fall has none that its water could take along.
    fn slope(&self, piece: usize) -> f32 {
        let down = self.cuts[piece + 1].at - self.cuts[piece].at;
        (down.y / Vec2::new(down.x, down.z).length().max(1.0e-3)).clamp(-2.0, 2.0)
    }

    fn share(&self, half: f32) -> f32 {
        half * 2.0 / (self.laid.width * self.laid.place.matrix3.x_axis.length())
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

/// The river of a tick.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct River {
    pub course: Arc<Course>,
    /// Metres down from the surface at rest.
    pub depth: f32,
    speed: f32,
    /// Metres by which it is higher than at rest now.
    risen: f32,
    /// Whether it comes out of a lake, and whether it ends in one.
    mouths: [bool; 2],
}

impl River {
    /// `before` are the rivers of the last tick. A course that is there already isn't made again. `rained` goes from 0 to 1.
    pub(crate) fn new<'a>(
        water: &River3D,
        place: Affine3,
        rained: f32,
        before: impl IntoIterator<Item = &'a River>,
    ) -> Option<Self> {
        let scale = place.matrix3.y_axis.length();
        let (depth, rise) = (water.depth * scale, water.rise * scale);
        if !(depth.is_finite() && depth > 0.0 && rise.is_finite() && water.speed.is_finite()) {
            return None;
        }
        let same = |laid: &Laid| {
            laid.place == place && laid.width == water.width && laid.points == water.points && laid.widths == water.widths
        };
        let known = before.into_iter().find(|river| same(&river.course.laid)).map(|river| river.course.clone());
        let course = known.or_else(|| Course::of(water, place).map(Arc::new))?;
        // Whole millimetres, so that what lies in it is woken by a few of them and not in every tick.
        let risen = (rise.max(0.0) * rained * 1_000.0).round() * 0.001;
        Some(Self { course, depth, speed: water.speed, risen, mouths: [false; 2] })
    }

    /// Where it would have to meet a lake to flow into it, at its beginning and at its end.
    pub(crate) fn meet(&mut self, lake: impl Fn(Vec3) -> Option<f32>) {
        let cuts = self.course.cuts();
        let meets = |cut: &Cut| lake(cut.at).is_some_and(|level| (level - cut.at.y).abs() <= MEETS);
        self.mouths = [meets(&cuts[0]), meets(&cuts[cuts.len() - 1])];
    }

    /// From 0 at a mouth to 1 so many metres before it.
    fn before_mouths(&self, gone: f32, metres: f32) -> f32 {
        let length = self.course.length();
        let part = |there: bool, away: f32| if there { (away / metres.min(length * 0.5)).clamp(0.0, 1.0) } else { 1.0 };
        let part = part(self.mouths[0], gone).min(part(self.mouths[1], length - gone));
        part * part * (3.0 - 2.0 * part)
    }

    /// The height of its surface there now, and the metres a second in which it flows, both in the world.
    pub fn flows(&self, spot: &Spot) -> (f32, Vec3) {
        let level = spot.level + self.risen * self.before_mouths(spot.gone, SINKS);
        // As much water goes through each cut. In the middle it is fastest, and at the bank it stands.
        let speed = self.speed / spot.share * (1.0 - spot.across * spot.across) * self.before_mouths(spot.gone, RESTS);
        (level, spot.along * speed)
    }

    /// Whether its surface goes on.
    pub fn moves(&self) -> bool {
        self.speed != 0.0
    }

    /// The box around its surface at rest.
    pub(crate) fn around(&self) -> (Vec3, Vec3) {
        (self.course.low, self.course.high.with_y(self.course.high.y + self.risen))
    }
}

#[cfg(test)]
mod tests {
    use horizon_scene::{EntityId, SnapshotCodecs, Spatial, Transform3D, World, decode_snapshot_state, encode_snapshot_state};

    use super::*;
    use crate::{Water3D, Waters, Weather, WeatherNow};

    const DT: f32 = 1.0 / 60.0;

    fn brook() -> River3D {
        River3D {
            points: vec![
                Vec3::new(0.0, 4.0, 0.0),
                Vec3::new(12.0, 3.6, 5.0),
                Vec3::new(30.0, 3.0, 2.0),
                Vec3::new(45.0, 3.0, 20.0),
            ],
            widths: vec![4.0, 2.0, 6.0],
            width: 4.0,
            depth: 0.8,
            speed: 1.2,
            rise: 0.4,
            ..Default::default()
        }
    }

    fn put(world: &mut World, name: &str, at: Vec3) -> EntityId {
        let id = world.spawn(name);
        world.set_spatial(id, Spatial::D3(Transform3D { position: at, ..Default::default() }));
        id
    }

    fn land(river: River3D) -> World {
        let mut world = World::new();
        let id = put(&mut world, "Brook", Vec3::new(100.0, 0.0, -7.0));
        world.add(id, river);
        world.fixed_update(DT);
        world
    }

    fn waters(world: &World) -> &Waters {
        world.resources.get::<Waters>().expect("there is water")
    }

    fn river(world: &World) -> &River {
        waters(world).basins()[0].river.as_ref().expect("it is a river")
    }

    #[test]
    fn it_goes_through_its_points_and_never_up() {
        let world = land(brook());
        let cuts = river(&world).course.cuts();
        for point in brook().points {
            let near = cuts.iter().map(|cut| cut.at.distance(point + Vec3::new(100.0, 0.0, -7.0))).fold(f32::MAX, f32::min);
            assert!(near < 1.0e-3, "{near} m beside {point}");
        }
        assert!(cuts.windows(2).all(|pair| pair[1].at.y <= pair[0].at.y && pair[0].at.distance(pair[1].at) < 1.5));
        // Metres at each point, and as wide as `width` at the last one, for which nothing stands.
        let wide = |point: Vec3| {
            let there = point + Vec3::new(100.0, 0.0, -7.0);
            cuts.iter().find(|cut| cut.at.distance(there) < 1.0e-3).map(|cut| (cut.half * 2.0 * 1_000.0).round() / 1_000.0)
        };
        assert_eq!(brook().points.into_iter().map(wide).collect::<Vec<_>>(), [Some(4.0), Some(2.0), Some(6.0), Some(4.0)]);
        // No bend is sharp.
        assert!(cuts.windows(2).all(|pair| pair[0].along.dot(pair[1].along) > 0.95));
        assert!((40.0..75.0).contains(&river(&world).course.length()));
    }

    /// What draws the surface goes by these, and whoever swims in it by the other.
    #[test]
    fn the_middle_of_a_cut_is_what_a_place_there_finds() {
        let world = land(brook());
        let course = &river(&world).course;
        assert_eq!(course.middles().count(), course.cuts().len());
        for (cut, middle) in course.cuts().iter().zip(course.middles()).skip(1).take(course.cuts().len() - 2) {
            let found = course.at(cut.at).unwrap();
            let same = [(found.level, middle.level), (found.share, middle.share), (found.gone, middle.gone), (found.across, 0.0)];
            assert!(same.iter().all(|(a, b)| (a - b).abs() < 1.0e-2), "{found:?} {middle:?}");
        }
    }

    /// Whatever way a place is looked up, it is the same as asking every piece.
    #[test]
    fn a_place_finds_the_piece_it_is_in() {
        let world = land(brook());
        let (waters, cuts) = (waters(&world), river(&world).course.cuts());
        for (number, pair) in cuts.windows(2).enumerate() {
            let middle = pair[0].at.lerp(pair[1].at, 0.5);
            let side = Vec3::new(pair[0].along.perp().x, 0.0, pair[0].along.perp().y) * pair[0].half;
            let in_it = |place: Vec3| waters.at(place - Vec3::Y * 0.2).is_some();
            assert!(in_it(middle) && in_it(middle + side * 0.9) && in_it(middle - side * 0.9), "piece {number}");
            assert!(!in_it(middle + side * 1.1) && !in_it(middle - side * 1.1), "beside piece {number}");
            let depth = waters.at(middle - Vec3::Y * 0.2).unwrap().depth;
            assert!((depth - 0.2).abs() < 0.01, "{depth}");
        }
        let start = cuts[0];
        let back = Vec3::new(start.along.x, 0.0, start.along.y);
        assert!(
            waters.surface(start.at + back * 0.1).is_some() && waters.surface(start.at - back * 0.1).is_none(),
            "it ends straight"
        );
        assert!(waters.at(start.at + back * 0.1 - Vec3::Y * 0.9).is_none(), "under its ground");
    }

    #[test]
    fn as_much_water_goes_through_each_place() {
        let world = land(brook());
        let waters = waters(&world);
        let through = |cut: &Cut| {
            let side = Vec3::new(cut.along.perp().x, 0.0, cut.along.perp().y) * cut.half;
            let steps = 200;
            let sum: f32 = (0..steps)
                .filter_map(|step| {
                    let part = (step as f32 + 0.5) / steps as f32 * 2.0 - 1.0;
                    let flow = waters.at(cut.at + side * part - Vec3::Y * 0.3)?.flow;
                    Some(Vec2::new(flow.x, flow.z).dot(cut.along))
                })
                .sum();
            sum * cut.half * 2.0 / steps as f32
        };
        let cuts = river(&world).course.cuts();
        let all: Vec<f32> = cuts[2..cuts.len() - 2].iter().step_by(3).map(through).collect();
        let usual = 1.2 * 4.0 * 2.0 / 3.0;
        assert!(all.iter().all(|one| (one / usual - 1.0).abs() < 0.03), "{usual} everywhere, but {all:?}");
    }

    /// A leaf that is carried by what `flow` says stays in the river, and needs the time that its speed says.
    #[test]
    fn a_leaf_goes_down_the_river() {
        let straight = River3D { points: vec![Vec3::ZERO, Vec3::new(30.0, -1.0, 0.0)], speed: 1.5, ..Default::default() };
        let world = land(straight);
        let waters = waters(&world);
        let mut leaf = Vec3::new(105.0, 0.0, -7.0);
        for _ in 0..600 {
            leaf.y = waters.surface(leaf).expect("it is on the river") - 0.01;
            leaf += waters.at(leaf).unwrap().flow * DT;
        }
        assert!((leaf.x - 120.0).abs() < 0.75 && (leaf.z + 7.0).abs() < 0.01, "{leaf}");

        let world = land(brook());
        let waters = self::waters(&world);
        let (mut leaf, mut ticks) = (river(&world).course.cuts()[1].at, 0);
        while let Some(level) = waters.surface(leaf) {
            leaf.y = level - 0.01;
            leaf += waters.at(leaf).unwrap().flow * DT;
            ticks += 1;
            assert!(ticks < 10_000, "it stopped at {leaf}");
        }
        let end = river(&world).course.cuts().last().unwrap().at;
        assert!(leaf.distance(end) < 1.0, "it left the river at {leaf}");
    }

    #[test]
    fn it_rises_in_long_rain_and_sinks_again() {
        let mut world = land(brook());
        let place = river(&world).course.cuts()[20].at - Vec3::Y * 0.1;
        let level = |world: &World| waters(world).surface(place).unwrap();
        let dry = level(&world);
        let sky = world.spawn("Sky");
        world.add(sky, Weather::default());
        world.fixed_update(0.25);
        assert_eq!(level(&world), dry);
        world.get_mut::<Weather>(sky).unwrap().rain = 1.0;
        let mut last = dry;
        for _ in 0..1_600 {
            world.fixed_update(0.25);
            let now = level(&world);
            assert!(now >= last && now - last < 0.003, "{now} after {last}");
            last = now;
        }
        assert!((last - dry - 0.4).abs() < 1.0e-3, "{last} after {dry}");
        world.get_mut::<Weather>(sky).unwrap().rain = 0.0;
        (0..1_600).for_each(|_| world.fixed_update(0.25));
        assert_eq!(level(&world), dry);
    }

    #[test]
    fn it_comes_to_rest_in_a_lake() {
        let river = River3D { points: vec![Vec3::ZERO, Vec3::new(40.0, -1.0, 0.0)], rise: 0.5, ..Default::default() };
        let mut world = World::new();
        let id = put(&mut world, "River", Vec3::ZERO);
        world.add(id, river);
        let sky = put(&mut world, "Sky", Vec3::ZERO);
        world.add(sky, Weather { rain: 1.0, ..Default::default() });
        let lake = put(&mut world, "Lake", Vec3::new(50.0, -1.0, 0.0));
        world.add(lake, Water3D { size: Vec3::new(24.0, 3.0, 30.0), waves: 0.0, ..Default::default() });
        world.fixed_update(DT);
        let waters = waters(&world);
        let mut last = waters.at(Vec3::new(20.0, -0.6, 0.0)).unwrap();
        assert!(last.flow.x > 0.9);
        let mut level = waters.surface(Vec3::new(20.0, -0.6, 0.0)).unwrap();
        for step in 1..300 {
            let place = Vec3::new(20.0 + step as f32 * 0.1, -1.5, 0.0);
            let (at, now) = (waters.at(place).unwrap(), waters.surface(place).unwrap());
            assert!((at.flow.x - last.flow.x).abs() < 0.08 && (now - level).abs() < 0.02, "at {place}, {now} after {level}");
            (last, level) = (at, now);
        }
        assert!(last.entity == lake && last.flow == Vec3::ZERO && level == -1.0);
    }

    #[test]
    fn what_is_no_river_is_none() {
        let bad = [
            River3D { points: vec![], ..Default::default() },
            River3D { points: vec![Vec3::ONE], widths: vec![2.0, 3.0], ..Default::default() },
            River3D { points: vec![Vec3::ONE; 5], ..Default::default() },
            River3D { points: vec![Vec3::ZERO, Vec3::Y * 9.0], ..Default::default() },
            River3D { points: vec![Vec3::ZERO, Vec3::splat(f32::NAN)], ..Default::default() },
            River3D { width: 0.0, ..Default::default() },
            River3D { depth: f32::INFINITY, ..Default::default() },
        ];
        for river in bad {
            assert!(!land(river.clone()).resources.contains::<Waters>(), "{river:?}");
        }
        // A script can set more widths than there are points, and some that no river has.
        let odd = land(River3D { widths: vec![-3.0, 0.0, 9.0, 1.0], ..Default::default() });
        assert!(river(&odd).course.cuts().iter().all(|cut| (cut.half * 2.0 - 4.0 * NARROWEST).abs() < 1.0e-4));
        // A long one doesn't take more room than a short one, and points at one place are one.
        let mut points: Vec<Vec3> = (0..200).map(|at| Vec3::new(at as f32 * 100.0, 0.0, (at % 2) as f32 * 80.0)).collect();
        points.insert(1, points[0]);
        let world = land(River3D { points, width: 30.0, ..Default::default() });
        let course = &river(&world).course;
        assert!(course.cuts().len() <= MOST_CUTS && course.starts.len() <= MOST_CUTS * 2 + 1, "{}", course.cuts().len());
        assert!(course.listed.len() < MOST_CUTS * 40, "{}", course.listed.len());
    }

    /// Two runs are the same to the last bit, and a river that stays as it is isn't laid again.
    #[test]
    fn a_world_that_goes_back_has_the_river_it_had() {
        let mut codecs = SnapshotCodecs::new();
        codecs.component("weather/1", encode_snapshot_state::<Weather>, decode_snapshot_state::<Weather>).unwrap();
        codecs.component("river/1", encode_snapshot_state::<River3D>, decode_snapshot_state::<River3D>).unwrap();
        codecs.resource("weather-now/1", encode_snapshot_state::<WeatherNow>, decode_snapshot_state::<WeatherNow>).unwrap();
        codecs.resource("waters/1", encode_snapshot_state::<Waters>, decode_snapshot_state::<Waters>).unwrap();
        crate::leave_alone(&mut codecs);
        let mut world = land(brook());
        let sky = world.spawn("Sky");
        world.add(sky, Weather { rain: 0.6, ..Default::default() });
        let course = river(&world).course.clone();
        (0..60).for_each(|_| world.fixed_update(DT));
        assert!(Arc::ptr_eq(&course, &river(&world).course));
        let there = world.snapshot(&codecs).unwrap();
        let place = course.cuts()[20].at + Vec3::new(0.3, -0.1, 0.2);
        let look = |world: &World| waters(world).at(place).map(|at| (at.depth.to_bits(), at.flow.to_array().map(f32::to_bits)));
        let then = look(&world);
        (0..600).for_each(|_| world.fixed_update(DT));
        let first = look(&world);
        assert!(first.is_some());
        world.restore(&there, &codecs).unwrap();
        assert_eq!(look(&world), then, "before the next tick too");
        (0..600).for_each(|_| world.fixed_update(DT));
        assert_eq!(look(&world), first);
        // Somebody pulls a point.
        let id = world.find("Brook").unwrap();
        world.get_mut::<River3D>(id).unwrap().points[1].z += 3.0;
        world.fixed_update(DT);
        assert!(river(&world).course != course);
    }
}
