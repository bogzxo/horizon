//! Rivers: water that flows along a [`Path3D`].

use std::sync::Arc;

use glam::{Affine3, Vec2, Vec3};
use horizon_core::Color;
use horizon_scene::{Component, Context};
use serde::{Deserialize, Serialize};

use crate::flow::{Lanes, Section, between_lanes, lanes};
use crate::path::{Cut, Line, Path3D};
use crate::water::{ask, place};

/// A river or a brook. It flows along the [`Path3D`] of its entity, from the first point to the last one, and the path is the
/// middle of its surface. Without one, or with a closed one, there is no water.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct River3D {
    /// Metres down to its ground.
    pub depth: f32,
    /// Metres a second in the middle, where it is as wide as the `width` of the path. Where it is narrow it flows faster.
    pub speed: f32,
    /// How wild its water is. 1 is a usual brook, 0 a smooth sheet without ripples, and 3 white water that breaks where it hardly
    /// goes down.
    pub turbulence: f32,
    /// Metres by which it is higher after minutes of the strongest rain.
    pub rise: f32,
    /// Metres one can see into it.
    pub visibility: f32,
    /// Of deep water.
    pub color: Color,
    /// How much foam there is where it is fast and around what lies in it, from 0 to 1.
    pub foam: f32,
    /// Whether it digs its bed into the terrains that it flows through.
    pub carves_terrain: bool,
    /// Metres beside the water over which the ground goes from the edge of its bed to where it was.
    pub bank_width: f32,
}

impl Default for River3D {
    fn default() -> Self {
        Self {
            depth: 1.0,
            speed: 1.0,
            turbulence: 1.0,
            rise: 0.0,
            // The water of the valleys, which is dark by itself and gets its color from the sky and the ground.
            visibility: 1.25,
            color: Color::rgba(0.063, 0.103, 0.089, 1.0),
            foam: 1.0,
            carves_terrain: true,
            bank_width: 2.0,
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

/// The most that the `turbulence` of a river counts for.
pub const WILDEST: f32 = 3.0;
/// How far wild water pushes what floats to the side, as a share of its speed for each 1 of `turbulence` over that of a usual brook.
const SWAYS: f32 = 0.2;
/// Metres along a river that ends in a lake over which it comes to rest, and over which its surface goes down to that of the lake.
const RESTS: f32 = 3.0;
const SINKS: f32 = 20.0;
/// Metres up or down between the end of a river and a lake that it still flows into.
const MEETS: f32 = 1.0;
/// The steepest that a surface counts as for whoever swims in it, in metres down on each along the ground.
const STEEPEST: f32 = 2.0;
/// What pulls the water down, in metres a second in every second.
const PULL: f32 = 9.81;
/// So steep a brook may be without getting faster on its way, in metres down on each of it.
const EVEN: f32 = 0.07;
/// What each metre takes of the height that has made the water faster, in a fall and where it runs level again.
const LOSES: [f32; 2] = [0.2, 0.6];
/// So steep the surface of a fall is, in metres down on each along the ground, and as high it has to be to count as one.
const FALLS: f32 = 0.35;
const LOWEST_FALL: f32 = 0.4;
/// Metres that water has to fall until it is 1.4 times as fast as a usual river.
const THINS: f32 = 0.3;

/// The way a river takes through the world, cut about every metre.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(try_from = "Line", into = "Line")]
pub struct Course {
    line: Line,
    /// The box around it, banks included.
    low: Vec3,
    high: Vec3,
    /// Squares over it, `across` of them in a row along x, each `cell` metres wide. `starts` says from where on in `listed` the
    /// pieces of a square stand. A piece goes from the cut with its number to the next one.
    cell: f32,
    across: usize,
    starts: Vec<u32>,
    listed: Vec<u32>,
    /// For each cut the metres that the water has fallen and that are still in its speed.
    fallen: Vec<f32>,
    /// For each cut how fast the water is from bank to bank.
    lanes: Vec<Lanes>,
}

/// Two are the same if they were laid the same.
impl PartialEq for Course {
    fn eq(&self, other: &Self) -> bool {
        self.line == other.line
    }
}
impl Eq for Course {}

impl From<Course> for Line {
    fn from(course: Course) -> Self {
        course.line
    }
}

impl TryFrom<Line> for Course {
    type Error = &'static str;
    fn try_from(line: Line) -> Result<Self, Self::Error> {
        Self::new(line).ok_or("a river requires an open path with a width that isn't vertical")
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
    /// Metres that the water has fallen and that are still in its speed.
    pub fallen: f32,
    /// How fast the water is here along the river and to its right, as shares of its speed in the middle of an even stretch.
    pub runs: [f32; 2],
}

impl Course {
    /// Of a river whose entity stands there. `None` for a path that no water could flow along.
    pub fn of(path: &Path3D, place: Affine3) -> Option<Self> {
        Self::new(Line::of(path, place)?)
    }

    fn new(line: Line) -> Option<Self> {
        let cuts = line.cuts();
        if line.is_closed() || cuts.iter().any(|cut| cut.half <= 0.0 || cut.along == Vec2::ZERO) {
            return None;
        }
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
        let fallen = fallen(line.cuts());
        let sections: Vec<_> = cuts.iter().map(|cut| Section { gone: cut.gone, half: cut.half, wet: 1.0, along: cut.along }).collect();
        let lanes = lanes(&sections);
        let mut course = Self { line, low, high, cell, across, starts: vec![0; across * rows + 1], listed: vec![], fallen, lanes };
        let squares = |course: &Self, piece: usize| {
            let (from, to) = (around(&course.cuts()[piece]), around(&course.cuts()[piece + 1]));
            let ([left, near], [right, far]) = (course.square(from.0.min(to.0)), course.square(from.1.max(to.1)));
            (near..=far).flat_map(move |row| (left..=right).map(move |column| row * across + column))
        };
        // First how many there are in each square, then from where on they stand.
        for piece in 0..course.cuts().len() - 1 {
            for square in squares(&course, piece) {
                course.starts[square + 1] += 1;
            }
        }
        for square in 1..course.starts.len() {
            course.starts[square] += course.starts[square - 1];
        }
        course.listed = vec![0; course.starts[across * rows] as usize];
        let mut next = course.starts.clone();
        for piece in 0..course.cuts().len() - 1 {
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
        self.line.cuts()
    }

    /// Metres along the middle.
    pub fn length(&self) -> f32 {
        self.line.length()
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
            let [from, to] = [0, 1].map(|next| self.cuts()[piece as usize + next].at);
            let (start, way) = (Vec2::new(from.x, from.z), Vec2::new(to.x - from.x, to.z - from.z));
            let part = (place - start).dot(way) / way.length_squared().max(1.0e-9);
            let away = place - (start + way * part.clamp(0.0, 1.0));
            (away.length_squared(), part, piece as usize)
        };
        let (_, part, piece) = pieces.iter().map(|piece| near(*piece)).min_by(|a, b| a.0.total_cmp(&b.0))?;
        // It ends straight and not round.
        if (piece == 0 && part < 0.0) || (piece + 2 == self.cuts().len() && part > 1.0) {
            return None;
        }
        let ([from, to], part) = ([self.cuts()[piece], self.cuts()[piece + 1]], part.clamp(0.0, 1.0));
        let (at, half) = (from.at.lerp(to.at, part), from.half + (to.half - from.half) * part);
        let along = from.along.lerp(to.along, part).normalize_or(from.along);
        let away = place - Vec2::new(at.x, at.z);
        let across = away.length() / half;
        if across > 1.0 {
            return None;
        }
        let across = across * along.perp_dot(away).signum();
        let [before, after] = [0, 1].map(|next| between_lanes(&self.lanes[piece + next], across));
        Some(Spot {
            level: at.y,
            along: Vec3::new(along.x, self.slope(piece), along.y),
            across,
            runs: [0, 1].map(|axis| before[axis] + (after[axis] - before[axis]) * part),
            share: self.share(half),
            gone: from.gone + (to.gone - from.gone) * part,
            fallen: self.fallen[piece] + (self.fallen[piece + 1] - self.fallen[piece]) * part,
        })
    }

    /// The middle of each cut, in their order.
    pub fn middles(&self) -> impl Iterator<Item = Spot> {
        self.cuts().iter().enumerate().map(|(number, cut)| {
            let slope = self.slope(number.min(self.cuts().len() - 2));
            let along = Vec3::new(cut.along.x, slope, cut.along.y);
            Spot { level: cut.at.y, along, across: 0.0, share: self.share(cut.half), gone: cut.gone, fallen: self.fallen[number], runs: [1.0, 0.0] }
        })
    }

    /// Metres down for each metre on a piece. A fall has none that its water could take along.
    fn slope(&self, piece: usize) -> f32 {
        let down = self.cuts()[piece + 1].at - self.cuts()[piece].at;
        (down.y / Vec2::new(down.x, down.z).length().max(1.0e-3)).clamp(-STEEPEST, STEEPEST)
    }

    fn share(&self, half: f32) -> f32 {
        half * 2.0 / (self.line.laid.width * self.line.laid.place.matrix3.x_axis.length())
    }
}

/// The metres that the water has fallen before each cut and that are still in its speed. What a brook goes down all the time only
/// keeps it going. In a fall it gets faster, and slower again in the pool below.
fn fallen(cuts: &[Cut]) -> Vec<f32> {
    let mut metres = 0.0_f32;
    let next = cuts.windows(2).map(|pair| {
        let long = pair[0].at.distance(pair[1].at).max(1.0e-6);
        let steep = ((pair[0].at.y - pair[1].at.y) / long - EVEN).max(0.0);
        let loses = LOSES[1] + (LOSES[0] - LOSES[1]) * (steep / 0.3).min(1.0);
        // As if the piece were cut into many short ones.
        let ends = steep / loses;
        metres = ends + (metres - ends) * (-loses * long).exp();
        metres
    });
    std::iter::once(0.0).chain(next).collect()
}

/// How deep a river is at each cut, as a share of its `depth`. As much water goes through each of them, so where it falls and gets
/// faster it is thin, and the rock lies close behind it.
pub fn depths(cuts: &[Cut]) -> Vec<f32> {
    let share = |(number, fallen): (usize, f32)| {
        let [before, after] = [cuts[number.saturating_sub(1)].at, cuts[(number + 1).min(cuts.len() - 1)].at];
        let slope = (before.y - after.y) / Vec2::new(after.x - before.x, after.z - before.z).length().max(1.0e-2);
        let part = ((slope - FALLS) / FALLS).clamp(0.0, 1.0);
        // Depth is measured straight down, which is a long way through something steep.
        let thin = ((1.0 + fallen / THINS).sqrt().recip() * Vec2::new(1.0, slope).length()).clamp(0.0, 1.0);
        1.0 + (thin - 1.0) * part * part * (3.0 - 2.0 * part)
    };
    fallen(cuts).into_iter().enumerate().map(share).collect()
}

/// A cut through a river as it flows now, for whoever draws it.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Stretch {
    /// The middle of its surface, in the world.
    pub middle: Vec3,
    /// Metres from there to a bank.
    pub half: f32,
    /// Where it flows, 1 long along x and z of the world.
    pub along: Vec2,
    /// Metres a second in the middle.
    pub speed: f32,
    /// Metres that it goes up on each. Less than 0, as water goes down.
    pub slope: f32,
    /// Metres from the beginning.
    pub gone: f32,
    /// 1 where it is a river, and 0 where it has become the lake that it ends in or comes from.
    pub own: f32,
    /// Metres that the water has fallen and that are still in its speed.
    pub fallen: f32,
    /// How wild it is, from 0 over 1 for a usual brook to [`WILDEST`].
    pub turbulence: f32,
    /// The share of `half` that is under water. The rest lies below the ground beside it.
    pub wet: f32,
    /// How fast the water is from bank to bank, as shares of `speed`.
    pub lanes: Lanes,
}

/// Shares out the water of a river that was laid cut by cut.
pub fn share_out(river: &mut [Stretch]) {
    let sections: Vec<_> = river.iter().map(|cut| Section { gone: cut.gone, half: cut.half, wet: cut.wet, along: cut.along }).collect();
    for (cut, lanes) in river.iter_mut().zip(lanes(&sections)) {
        cut.lanes = lanes;
    }
}

impl Stretch {
    /// Metres a second along the surface, which is more than along the ground where it goes down.
    pub fn runs(&self) -> f32 {
        self.speed * self.steepness()
    }

    /// Metres along the surface on each along the ground, as far as whoever swims in it notices.
    fn steepness(&self) -> f32 {
        Vec2::new(1.0, self.slope.clamp(-STEEPEST, STEEPEST)).length()
    }
}

/// A part of a river where its water falls.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Fall {
    /// The middle of the surface where it begins, and where it has come down.
    pub top: Vec3,
    pub foot: Vec3,
    /// Where it flows there, 1 long along x and z.
    pub along: Vec2,
    /// Metres from the middle to a bank there.
    pub half: f32,
    /// Metres a second with which it comes down.
    pub speed: f32,
}

/// The falls of a river, from its beginning to its end. A short level piece doesn't end one.
pub fn falls(river: &[Stretch]) -> Vec<Fall> {
    let mut found = vec![];
    let mut open: Option<(usize, usize)> = None;
    let mut close = |(first, last): (usize, usize)| {
        // The steepness of a cut is that around it, so the water is down one cut further.
        let (top, foot) = (&river[first.saturating_sub(1)], &river[(last + 1).min(river.len() - 1)]);
        if top.middle.y - foot.middle.y >= LOWEST_FALL {
            let speed = river[last].runs().max(foot.runs());
            found.push(Fall { top: top.middle, foot: foot.middle, along: foot.along, half: foot.half, speed });
        }
    };
    for (number, cut) in river.iter().enumerate().filter(|(_, cut)| -cut.slope > FALLS) {
        open = match open {
            Some((first, last)) if cut.gone - river[last].gone < 1.0 => Some((first, number)),
            before => {
                before.into_iter().for_each(&mut close);
                Some((number, number))
            }
        };
    }
    open.into_iter().for_each(&mut close);
    found
}

/// The river of a tick.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct River {
    pub course: Arc<Course>,
    /// Metres down from the surface at rest.
    pub depth: f32,
    speed: f32,
    turbulence: f32,
    /// Metres by which it is higher than at rest now.
    risen: f32,
    /// Whether it comes out of a lake, and whether it ends in one.
    mouths: [bool; 2],
}

impl River {
    /// `before` are the rivers of the last tick. A course that is there already isn't made again. `rained` goes from 0 to 1.
    pub(crate) fn new<'a>(
        water: &River3D,
        path: &Path3D,
        place: Affine3,
        rained: f32,
        before: impl IntoIterator<Item = &'a River>,
    ) -> Option<Self> {
        let scale = place.matrix3.y_axis.length();
        let (depth, rise) = (water.depth * scale, water.rise * scale);
        if !(depth.is_finite() && depth > 0.0 && rise.is_finite() && water.speed.is_finite()) {
            return None;
        }
        let known = before.into_iter().find(|river| river.course.line.is_of(path, place)).map(|river| river.course.clone());
        let course = known.or_else(|| Course::of(path, place).map(Arc::new))?;
        // Whole millimetres, so that what lies in it is woken by a few of them and not in every tick.
        let risen = (rise.max(0.0) * rained * 1_000.0).round() * 0.001;
        let turbulence = if water.turbulence.is_finite() { water.turbulence.clamp(0.0, WILDEST) } else { 1.0 };
        Some(Self { course, depth, speed: water.speed, turbulence, risen, mouths: [false; 2] })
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
        // As much water goes through each cut. One that rain has filled is faster, as less of its water touches the ground.
        let fuller = libm::cbrtf(1.0 + self.risen / self.depth);
        let even = self.speed / spot.share * fuller * fuller;
        // What it has fallen makes it faster along its surface, as it does a stone.
        let fast = if even > 0.0 { (even * even + 2.0 * PULL * spot.fallen).sqrt() } else { even };
        let speed = fast / Vec2::new(1.0, spot.along.y).length() * self.before_mouths(spot.gone, RESTS);
        let aside = Vec3::new(-spot.along.z, 0.0, spot.along.x);
        let mut flow = (spot.along * spot.runs[0] + aside * spot.runs[1]) * speed;
        let speed = speed * spot.runs[0];
        // Water wilder than usual goes from side to side on its way. The places where it turns stay where they are, as behind stones, so
        // every machine has the same without telling the others.
        let sways = SWAYS * (self.turbulence - 1.0).max(0.0) * speed;
        if sways != 0.0 {
            let turn = (spot.gone * 1.7 + 2.0 * (spot.gone * 0.43).sin()).sin();
            flow += aside * sways * turn;
        }
        (level, flow)
    }

    /// All of its cuts from the beginning to the end, as [`flows`](Self::flows) has them.
    pub fn stretches(&self) -> impl Iterator<Item = Stretch> {
        let cuts = self.course.cuts();
        cuts.iter().zip(self.course.middles()).enumerate().map(|(number, (cut, spot))| {
            let (level, flow) = self.flows(&spot);
            let [before, after] = [&cuts[number.saturating_sub(1)], &cuts[(number + 1).min(cuts.len() - 1)]];
            let way = Vec2::new(after.at.x - before.at.x, after.at.z - before.at.z).length();
            Stretch {
                middle: cut.at.with_y(level),
                half: cut.half,
                along: cut.along,
                speed: Vec2::new(flow.x, flow.z).dot(cut.along),
                slope: (after.at.y - before.at.y) / way.max(1.0e-2),
                gone: cut.gone,
                own: self.before_mouths(cut.gone, RESTS),
                fallen: spot.fallen,
                turbulence: self.turbulence,
                wet: 1.0,
                lanes: self.course.lanes[number],
            }
        })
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
    use crate::path::{MOST_CUTS, NARROWEST};
    use crate::{Water3D, Waters, Weather, WeatherNow};

    const DT: f32 = 1.0 / 60.0;

    fn brook() -> (Path3D, River3D) {
        let points =
            vec![Vec3::new(0.0, 4.0, 0.0), Vec3::new(12.0, 3.6, 5.0), Vec3::new(30.0, 3.0, 2.0), Vec3::new(45.0, 3.0, 20.0)];
        let path = Path3D { points, widths: vec![4.0, 2.0, 6.0], width: 4.0, closed: false, corners: Default::default() };
        (path, River3D { depth: 0.8, speed: 1.2, rise: 0.4, ..Default::default() })
    }

    fn straight(to: Vec3) -> Path3D {
        Path3D { points: vec![Vec3::ZERO, to], ..Default::default() }
    }

    fn put(world: &mut World, name: &str, at: Vec3) -> EntityId {
        let id = world.spawn(name);
        world.set_spatial(id, Spatial::D3(Transform3D { position: at, ..Default::default() }));
        id
    }

    fn land((path, river): (Path3D, River3D)) -> World {
        let mut world = World::new();
        let id = put(&mut world, "Brook", Vec3::new(100.0, 0.0, -7.0));
        world.add(id, path);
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
        for point in brook().0.points {
            let near = cuts.iter().map(|cut| cut.at.distance(point + Vec3::new(100.0, 0.0, -7.0))).fold(f32::MAX, f32::min);
            assert!(near < 1.0e-3, "{near} m beside {point}");
        }
        assert!(cuts.windows(2).all(|pair| pair[1].at.y <= pair[0].at.y && pair[0].at.distance(pair[1].at) < 1.5));
        // Metres at each point, and as wide as `width` at the last one, for which nothing stands.
        let wide = |point: Vec3| {
            let there = point + Vec3::new(100.0, 0.0, -7.0);
            cuts.iter().find(|cut| cut.at.distance(there) < 1.0e-3).map(|cut| (cut.half * 2.0 * 1_000.0).round() / 1_000.0)
        };
        assert_eq!(brook().0.points.into_iter().map(wide).collect::<Vec<_>>(), [Some(4.0), Some(2.0), Some(6.0), Some(4.0)]);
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

    /// Wild water pushes what floats from side to side, and is as high and as fast as before. A usual brook and a calm one flow straight.
    #[test]
    fn wild_water_sways_what_floats() {
        let flows = |turbulence: f32| {
            let (path, water) = brook();
            let world = land((path, River3D { turbulence, ..water }));
            let river = river(&world);
            assert!(river.stretches().all(|cut| (0.0..=WILDEST).contains(&cut.turbulence)));
            river.course.middles().map(|spot| (spot.along, river.flows(&spot))).collect::<Vec<_>>()
        };
        let usual = flows(1.0);
        assert!(usual == flows(0.0) && usual == flows(f32::NAN) && flows(3.0) == flows(80.0));
        let aside = |all: &[(Vec3, (f32, Vec3))]| all.iter().map(|(along, (_, flow))| along.x * flow.z - along.z * flow.x).collect::<Vec<_>>();
        let (straight, sways) = (aside(&usual), aside(&flows(3.0)));
        assert!(straight.iter().all(|metres| metres.abs() < 1.0e-5), "{straight:?}");
        assert!(sways.iter().any(|metres| *metres > 0.2) && sways.iter().any(|metres| *metres < -0.2), "{sways:?}");
        for ((along, (level, flow)), (_, (wild_level, wild))) in usual.iter().zip(flows(3.0)) {
            assert!(*level == wild_level && (flow.dot(*along) - wild.dot(*along)).abs() < 1.0e-4);
        }
    }

    /// The river that is drawn is the one that carries things.
    #[test]
    fn what_is_drawn_flows_as_what_carries() {
        let world = land(brook());
        let river = river(&world);
        let stretches: Vec<_> = river.stretches().collect();
        assert_eq!(stretches.len(), river.course.cuts().len());
        for one in &stretches[1..stretches.len() - 1] {
            for across in [-0.5, 0.0, 0.5] {
                let right = one.along.perp();
                let place = one.middle + Vec3::new(right.x, 0.0, right.y) * (one.half * across);
                let (level, flow) = river.flows(&river.course.at(place).unwrap());
                let drawn = between_lanes(&one.lanes, across).map(|share| share * one.speed);
                let flow = Vec2::new(flow.x, flow.z);
                let carries = Vec2::new(flow.dot(one.along), flow.dot(right));
                assert!((level - one.middle.y).abs() < 1.0e-2, "{one:?}: {level}");
                assert!(carries.distance(drawn.into()) < 3.0e-2, "{one:?} at {across}: {carries} and {drawn:?}");
            }
            assert!((-0.2..=0.0).contains(&one.slope) && one.own == 1.0, "{one:?}");
        }
    }

    /// Goes level, down 3.4 m in 2 m and a bit further while it bends, and level again.
    fn cascade() -> (Path3D, River3D) {
        let points = [(0.0, 5.0), (10.0, 4.9), (12.0, 1.5), (40.0, 1.2)].map(|(x, y)| Vec3::new(x, y, 0.0)).to_vec();
        (Path3D { points, ..Default::default() }, River3D { speed: 1.5, ..Default::default() })
    }

    #[test]
    fn water_gets_faster_in_a_fall_and_slower_in_the_pool() {
        let world = land(cascade());
        let river: Vec<_> = river(&world).stretches().collect();
        let runs = |x: f32| river.iter().min_by(|a, b| (a.middle.x - 100.0 - x).abs().total_cmp(&(b.middle.x - 100.0 - x).abs())).unwrap().runs();
        // Without any friction it would come down with 8.3 m/s.
        assert!((1.4..1.6).contains(&runs(9.0)) && (5.0..8.3).contains(&runs(12.0)), "{} and {}", runs(9.0), runs(12.0));
        assert!(runs(13.0) < runs(12.0) && runs(16.0) < 3.0 && (1.4..1.6).contains(&runs(25.0)), "{} {} {}", runs(13.0), runs(16.0), runs(25.0));
        assert!(river.windows(2).all(|pair| pair[1].middle.y <= pair[0].middle.y), "water flows up");
        // One sees the bend at its top.
        let steep = river.windows(2).filter(|pair| pair[0].middle.y - pair[1].middle.y > 0.45);
        assert!(steep.clone().count() == 0, "{:?}", steep.collect::<Vec<_>>());
        // A leaf goes down it with the water.
        let waters = waters(&world);
        let mut leaf = Vec3::new(105.0, 4.9, -7.0);
        let mut fastest = 0.0_f32;
        for _ in 0..600 {
            leaf.y = waters.surface(leaf).expect("it is on the river") - 0.01;
            let flow = waters.at(leaf).unwrap().flow;
            fastest = fastest.max(flow.length());
            leaf += flow * DT;
        }
        assert!((5.0..8.3).contains(&fastest) && leaf.x > 113.0, "{fastest} {leaf}");
    }

    #[test]
    fn a_fall_is_thinner_than_the_river() {
        let world = land(cascade());
        let cuts = river(&world).course.cuts();
        let depths = depths(cuts);
        let at = |x: f32| depths[cuts.iter().position(|cut| cut.at.x >= 100.0 + x).unwrap()];
        assert!(at(5.0) == 1.0 && at(20.0) == 1.0 && (0.4..0.9).contains(&at(11.5)), "{} {} {}", at(5.0), at(11.5), at(20.0));
        // The rock under it never goes up again, and nowhere it has a step that the water hasn't.
        let bed: Vec<f32> = cuts.iter().zip(&depths).map(|(cut, deep)| cut.at.y - deep).collect();
        assert!(bed.windows(2).all(|pair| (-1.0e-3..0.75).contains(&(pair[0] - pair[1]))), "{bed:?}");
    }

    #[test]
    fn a_river_knows_its_falls() {
        let found = |water: (Path3D, River3D)| falls(&river(&land(water)).stretches().collect::<Vec<_>>());
        let all = found(cascade());
        assert_eq!(all.len(), 1, "{all:?}");
        let fall = all[0];
        assert!((109.0..110.5).contains(&fall.top.x) && (111.5..113.0).contains(&fall.foot.x), "{fall:?}");
        assert!((3.4..3.8).contains(&(fall.top.y - fall.foot.y)) && fall.along.x > 0.99 && fall.speed > 5.0, "{fall:?}");
        assert!(found(brook()).is_empty() && falls(&[]).is_empty());
        // Two with a pool between them, and none for a step that one hardly sees.
        let points = [(0.0, 9.0), (6.0, 9.0), (7.5, 6.0), (12.0, 5.9), (13.5, 3.0), (20.0, 2.9), (20.3, 2.7), (30.0, 2.6)];
        let points = points.map(|(x, y)| Vec3::new(x, y, 0.0)).to_vec();
        let all = found((Path3D { points, ..Default::default() }, River3D::default()));
        assert_eq!(all.len(), 2, "{all:?}");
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
        let world = land((straight(Vec3::new(30.0, -1.0, 0.0)), River3D { speed: 1.5, ..Default::default() }));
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
        let mut world = World::new();
        let id = put(&mut world, "River", Vec3::ZERO);
        world.add(id, straight(Vec3::new(40.0, -1.0, 0.0)));
        world.add(id, River3D { rise: 0.5, ..Default::default() });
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
            (Path3D { points: vec![], ..Default::default() }, River3D::default()),
            (Path3D { points: vec![Vec3::ONE], widths: vec![2.0, 3.0], ..Default::default() }, River3D::default()),
            (straight(Vec3::Y * 9.0), River3D::default()),
            (straight(Vec3::splat(f32::NAN)), River3D::default()),
            (Path3D { width: 0.0, ..Default::default() }, River3D::default()),
            (Path3D { points: vec![Vec3::ZERO, Vec3::X * 9.0, Vec3::Z * 9.0], closed: true, ..Default::default() }, River3D::default()),
            (Path3D::default(), River3D { depth: f32::INFINITY, ..Default::default() }),
        ];
        for river in bad {
            assert!(!land(river.clone()).resources.contains::<Waters>(), "{river:?}");
        }
        let mut world = World::new();
        let id = put(&mut world, "Brook", Vec3::ZERO);
        world.add(id, River3D::default());
        world.fixed_update(DT);
        assert!(!world.resources.contains::<Waters>(), "it has no path");
        // A script can set more widths than there are points, and some that no river has.
        let odd = land((Path3D { widths: vec![-3.0, 0.0, 9.0, 1.0], ..Default::default() }, River3D::default()));
        assert!(river(&odd).course.cuts().iter().all(|cut| (cut.half * 2.0 - 4.0 * NARROWEST).abs() < 1.0e-4));
        // A long one doesn't take more room than a short one, and points at one place are one.
        let mut points: Vec<Vec3> = (0..200).map(|at| Vec3::new(at as f32 * 100.0, 0.0, (at % 2) as f32 * 80.0)).collect();
        points.insert(1, points[0]);
        let world = land((Path3D { points, width: 30.0, ..Default::default() }, River3D::default()));
        let course = &river(&world).course;
        assert!(course.cuts().len() <= MOST_CUTS && course.starts.len() <= MOST_CUTS * 2 + 1, "{}", course.cuts().len());
        assert!(course.listed.len() < MOST_CUTS * 40, "{}", course.listed.len());
    }

    /// Two runs are the same to the last bit, and a river that stays as it is isn't laid again.
    #[test]
    fn a_world_that_goes_back_has_the_river_it_had() {
        let mut codecs = SnapshotCodecs::new();
        codecs.component("weather/1", encode_snapshot_state::<Weather>, decode_snapshot_state::<Weather>).unwrap();
        codecs.component("path/1", encode_snapshot_state::<Path3D>, decode_snapshot_state::<Path3D>).unwrap();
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
        world.get_mut::<Path3D>(id).unwrap().points[1].z += 3.0;
        world.fixed_update(DT);
        assert!(river(&world).course != course);
    }
}
