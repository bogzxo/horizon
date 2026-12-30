//! Places for many things at once: where in an area, along a line or around a point each of them stands, how it is turned, and how
//! deep it is in the ground. The same recipe over the same ground gives the same places.

use std::collections::HashMap;

use glam::{Affine3A, IVec2, Quat, Vec2, Vec3};

use crate::chance::Chance;

/// Places that are tried for one item before it is left out.
const TRIES: u32 = 32;
/// The most that one group has.
pub const MOST: usize = 2_000;
/// Items to a clump.
const CLUMP: usize = 7;
/// How far the origin of a placed model can sit below the ground at its pivot, in metres at scale 1.
pub const MAX_PIVOT_SINK: f32 = 0.3;
/// Metres of the squares in which obstacles and items are looked for.
const SQUARE: f32 = 4.0;
/// The most squares from side to side of an area that was drawn.
const GRAIN: i32 = 256;

/// The ground at one place.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Spot {
    pub height: f32,
    pub normal: Vec3,
    /// Metres of water above it, 0 where it is dry.
    pub water: f32,
}

/// Whoever knows the ground. `at.y` is about where it is, for places with several floors.
pub trait Ground {
    fn at(&self, at: Vec3) -> Option<Spot>;
}

impl<F: Fn(Vec3) -> Option<Spot>> Ground for F {
    fn at(&self, at: Vec3) -> Option<Spot> {
        self(at)
    }
}

/// A line cut through from side to side.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Cut {
    pub at: Vec3,
    /// Where it goes, along x and z. 1 long.
    pub along: Vec2,
    /// Metres from the middle to a side.
    pub half: f32,
    /// Metres from the beginning.
    pub gone: f32,
}

/// The sides of a line, as somebody sees them who goes along it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Side {
    #[default]
    Both,
    Left,
    Right,
}

/// Where things go.
#[derive(Clone, Debug, PartialEq)]
pub enum Shape {
    /// Discs that a brush has drawn, as x, z and radius. One with a negative radius takes away what is below it.
    Area { discs: Vec<Vec3>, height: f32 },
    /// Beside a line, so many metres from its edge, or from its middle.
    Along { cuts: Vec<Cut>, side: Side, from_edge: bool, distance: [f32; 2] },
    /// Around a point, so many metres from it.
    Around { center: Vec3, distance: [f32; 2] },
    /// Along the edge of a water that has the land on its left, so many metres onto the land. Below 0 it is in the water. A lake with
    /// an island has more than one line.
    Shore { lines: Vec<Vec<Cut>>, distance: [f32; 2] },
}

/// Something that is placed, at a scale of 1.
#[derive(Clone, Debug, PartialEq)]
pub struct Thing {
    /// How often it comes beside the others.
    pub weight: f32,
    /// Metres from its middle to its farthest side, along the ground.
    pub radius: f32,
    pub height: f32,
    /// Points of its underside, which are all to be in the ground.
    pub low: Vec<Vec3>,
}

impl Thing {
    /// Of all points of a model, as it stands with its origin on the ground. `None` without any.
    pub fn of(points: &[Vec3], weight: f32) -> Option<Self> {
        /// Only the basal geometry touches the ground. In a tree this keeps the roots and misses the branches.
        const UNDER: f32 = 0.05;
        const FOOT_DEPTH: f32 = 0.5;
        const WAYS: usize = 8;
        let points = || points.iter().copied().filter(|point| point.is_finite());
        let (low, high) = points().map(|point| (point.y, point.y)).reduce(|a, b| (a.0.min(b.0), a.1.max(b.1)))?;
        let foot_top = low + ((high - low) * UNDER).min(FOOT_DEPTH);
        let under = || points().filter(|point| point.y <= foot_top);
        let mut lowest: Vec<Vec3> = under().min_by(|a, b| a.y.total_cmp(&b.y)).into_iter().collect();
        for way in 0..WAYS {
            let way = Vec2::from_angle(way as f32 / WAYS as f32 * std::f32::consts::TAU);
            let farthest = under().max_by(|a, b| flat(*a).dot(way).total_cmp(&flat(*b).dot(way)));
            lowest.extend(farthest.filter(|point| !lowest.contains(point)));
        }
        let radius = points().map(|point| flat(point).length()).fold(0.0, f32::max);
        Some(Self { weight, radius, height: high - low, low: lowest })
    }
}

/// What stands in the way.
#[derive(Clone, Debug, PartialEq)]
pub enum Obstacle {
    /// A box whose first side goes along `along`, from one height to another. What is far above the ground is in nobody's way.
    Block { at: Vec2, along: Vec2, half: Vec2, heights: [f32; 2] },
    /// A road, as x, z and half of its width at each point.
    Strip(Vec<Vec3>),
}

#[derive(Clone, Debug, PartialEq)]
pub struct Recipe {
    pub count: usize,
    /// Metres that are free between two of them, and between them and what stands there.
    pub spacing: f32,
    pub scale: f32,
    /// How much larger or smaller they are, from 0 to 1.
    pub scale_spread: f32,
    /// How far they are turned at most, in degrees.
    pub random_rotation: f32,
    pub random_tilt: f32,
    /// How far they lean with the ground, from 0 to 1.
    pub follow_slope: f32,
    /// The steepest ground, in degrees.
    pub slope_limit: f32,
    /// Metres above the ground, or below it.
    pub ground_offset: f32,
    /// How many of them stand in clumps, from 0 to 1.
    pub clumping: f32,
    /// The deepest water that they stand in, in metres.
    pub water_limit: f32,
    pub seed: u32,
}

impl Default for Recipe {
    fn default() -> Self {
        Self {
            count: 20,
            spacing: 0.2,
            scale: 1.0,
            scale_spread: 0.3,
            random_rotation: 360.0,
            random_tilt: 5.0,
            follow_slope: 1.0,
            slope_limit: 40.0,
            ground_offset: 0.0,
            clumping: 0.5,
            water_limit: 0.0,
            seed: 1,
        }
    }
}

/// Why something was left out.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Why {
    NoGround,
    TooSteep,
    InWater,
    /// The obstacle with this number is there.
    InTheWay(usize),
    /// The others leave no room.
    Crowded,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Placed {
    /// Which of the things.
    pub thing: usize,
    pub at: Vec3,
    pub rotation: Quat,
    pub scale: f32,
}

impl Placed {
    pub fn matrix(&self) -> Affine3A {
        Affine3A::from_scale_rotation_translation(Vec3::splat(self.scale), self.rotation, self.at)
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Answer {
    pub placed: Vec<Placed>,
    pub left_out: Vec<(Vec3, Why)>,
    /// Square metres that the shape covers.
    pub area: f32,
}

fn flat(at: Vec3) -> Vec2 {
    Vec2::new(at.x, at.z)
}

/// The piece of a line that is so many metres from its beginning, and how much of that piece is gone.
fn piece_at(cuts: &[Cut], gone: f32) -> Option<(&Cut, &Cut, f32)> {
    let last = cuts.len().checked_sub(1).filter(|last| *last > 0)?;
    let next = cuts.partition_point(|cut| cut.gone <= gone).clamp(1, last);
    let (from, to) = (&cuts[next - 1], &cuts[next]);
    Some((from, to, (gone - from.gone) / (to.gone - from.gone).max(1.0e-6)))
}

/// To the left of whoever goes there. With y up, x is to the right and z towards the viewer.
fn left_of(from: &Cut, to: &Cut, part: f32) -> Vec2 {
    let along = from.along.lerp(to.along, part).normalize_or(from.along);
    Vec2::new(along.y, -along.x)
}

fn length(cuts: &[Cut]) -> f32 {
    cuts.last().map_or(0.0, |last| last.gone)
}

/// How far a place is from a line of points with a width, below 0 inside.
fn beside(at: Vec2, from: Vec3, to: Vec3) -> f32 {
    let (start, way) = (from.truncate(), to.truncate() - from.truncate());
    let part = ((at - start).dot(way) / way.length_squared().max(1.0e-9)).clamp(0.0, 1.0);
    at.distance(start + way * part) - (from.z + (to.z - from.z) * part)
}

impl Obstacle {
    /// Whether something so high on the ground there could meet it at all.
    fn reaches(&self, ground: f32, height: f32) -> bool {
        const FLUSH: f32 = 0.02;
        match self {
            Self::Block { heights: [low, high], .. } => *low < ground + height && *high > ground + FLUSH,
            Self::Strip(_) => true,
        }
    }

    /// Metres to it, 0 or less inside.
    fn distance(&self, at: Vec2) -> f32 {
        match self {
            Self::Block { at: middle, along, half, .. } => {
                let by = at - *middle;
                let out = Vec2::new(by.dot(*along).abs(), by.dot(along.perp()).abs()) - *half;
                out.max(Vec2::ZERO).length() + out.max_element().min(0.0)
            }
            Self::Strip(points) => points.windows(2).map(|pair| beside(at, pair[0], pair[1])).fold(f32::INFINITY, f32::min),
        }
    }

    /// Boxes around it and around each of its pieces.
    fn bounds(&self) -> Vec<(Vec2, Vec2)> {
        match self {
            Self::Block { at, along, half, .. } => {
                let reach = along.abs() * half.x + along.perp().abs() * half.y;
                vec![(*at - reach, *at + reach)]
            }
            Self::Strip(points) => {
                let piece = |pair: &[Vec3]| {
                    let wide = pair[0].z.max(pair[1].z);
                    let (a, b) = (pair[0].truncate(), pair[1].truncate());
                    (a.min(b) - wide, a.max(b) + wide)
                };
                points.windows(2).map(piece).collect()
            }
        }
    }
}

/// What is in each square of the ground.
#[derive(Default)]
struct Squares(HashMap<IVec2, Vec<usize>>);

impl Squares {
    fn over(low: Vec2, high: Vec2) -> impl Iterator<Item = IVec2> {
        let (low, high) = ((low / SQUARE).floor().as_ivec2(), (high / SQUARE).floor().as_ivec2());
        (low.y..=high.y).flat_map(move |y| (low.x..=high.x).map(move |x| IVec2::new(x, y)))
    }

    fn put(&mut self, low: Vec2, high: Vec2, which: usize) {
        for square in Self::over(low, high) {
            let there = self.0.entry(square).or_default();
            if there.last() != Some(&which) {
                there.push(which);
            }
        }
    }

    fn near(&self, at: Vec2, reach: f32) -> impl Iterator<Item = usize> {
        Self::over(at - reach, at + reach).filter_map(|square| self.0.get(&square)).flatten().copied()
    }
}

/// A shape that is ready to give places.
struct Field<'a> {
    shape: &'a Shape,
    /// The squares of a drawn area and how wide they are.
    grains: Vec<Vec2>,
    grain: f32,
}

impl<'a> Field<'a> {
    fn new(shape: &'a Shape) -> Self {
        let mut field = Self { shape, grains: vec![], grain: 0.0 };
        if let Shape::Area { discs, .. } = shape {
            let drawn = discs.iter().filter(|disc| disc.z > 0.0 && disc.is_finite());
            let bounds = drawn.map(|disc| (disc.truncate() - disc.z, disc.truncate() + disc.z));
            let Some((low, high)) = bounds.reduce(|a, b| (a.0.min(b.0), a.1.max(b.1))) else { return field };
            field.grain = ((high - low).max_element() / GRAIN as f32).max(0.25);
            let many = ((high - low) / field.grain).ceil().as_ivec2();
            let middle = |x, y| low + (IVec2::new(x, y).as_vec2() + 0.5) * field.grain;
            let all = (0..many.y).flat_map(|y| (0..many.x).map(move |x| (x, y)));
            field.grains = all.map(|(x, y)| middle(x, y)).filter(|at| is_drawn(discs, *at)).collect();
        }
        field
    }

    /// Square metres.
    fn size(&self) -> f32 {
        match self.shape {
            Shape::Area { .. } => self.grains.len() as f32 * self.grain * self.grain,
            Shape::Along { cuts, side, distance: [near, far], .. } => {
                let sides = if *side == Side::Both { 2.0 } else { 1.0 };
                length(cuts) * (far - near).max(0.0) * sides
            }
            Shape::Around { distance: [near, far], .. } => std::f32::consts::PI * (far * far - near * near).max(0.0),
            Shape::Shore { lines, distance: [near, far] } => lines.iter().map(|line| length(line)).sum::<f32>() * (far - near).max(0.0),
        }
    }

    /// A place in it. `y` is about where the ground is.
    fn draw(&self, chance: &mut Chance) -> Option<Vec3> {
        match self.shape {
            Shape::Area { height, .. } => {
                let grain = self.grains.get((chance.share() * self.grains.len() as f32) as usize)?;
                let at = grain + Vec2::new(chance.between(-0.5, 0.5), chance.between(-0.5, 0.5)) * self.grain;
                Some(Vec3::new(at.x, *height, at.y))
            }
            Shape::Along { cuts, side, from_edge, distance: [near, far] } => {
                let (from, to, part) = piece_at(cuts, chance.share() * length(cuts))?;
                let is_left = match side {
                    Side::Both => chance.share() < 0.5,
                    Side::Left => true,
                    Side::Right => false,
                };
                let edge = if *from_edge { from.half + (to.half - from.half) * part } else { 0.0 };
                let by = left_of(from, to, part) * (edge + chance.between(*near, *far)) * if is_left { 1.0 } else { -1.0 };
                Some(from.at.lerp(to.at, part) + Vec3::new(by.x, 0.0, by.y))
            }
            Shape::Around { center, distance: [near, far] } => {
                let (turn, share) = (chance.share() * std::f32::consts::TAU, chance.share());
                let away = (near * near + (far * far - near * near) * share).max(0.0).sqrt();
                Some(*center + Vec3::new(turn.cos(), 0.0, turn.sin()) * away)
            }
            Shape::Shore { lines, distance: [near, far] } => {
                let mut gone = chance.share() * lines.iter().map(|line| length(line)).sum::<f32>();
                let line = lines.iter().find(|line| {
                    let is_here = gone <= length(line);
                    gone -= if is_here { 0.0 } else { length(line) };
                    is_here
                });
                let (from, to, part) = piece_at(line.or(lines.last())?, gone)?;
                let by = left_of(from, to, part) * chance.between(*near, *far);
                Some(from.at.lerp(to.at, part) + Vec3::new(by.x, 0.0, by.y))
            }
        }
    }

    /// Whether a place that was drawn or moved is in it.
    fn has(&self, at: Vec2) -> bool {
        const NEARLY: f32 = 0.01;
        match self.shape {
            Shape::Area { discs, .. } => is_drawn(discs, at),
            Shape::Along { cuts, side, from_edge, distance: [near, far] } => {
                let wide = |cut: &Cut| flat(cut.at).extend(if *from_edge { cut.half } else { 0.0 });
                let pairs = cuts.windows(2).map(|pair| (beside(at, wide(&pair[0]), wide(&pair[1])), pair));
                let Some((away, pair)) = pairs.min_by(|a, b| a.0.total_cmp(&b.0)) else { return false };
                let is_left = pair[0].along.perp().dot(at - flat(pair[0].at)) < 0.0;
                let is_right_side = match side {
                    Side::Both => true,
                    Side::Left => is_left,
                    Side::Right => !is_left,
                };
                is_right_side && away >= near - NEARLY && away <= far + NEARLY
            }
            Shape::Around { center, distance: [near, far] } => {
                let away = at.distance(flat(*center));
                away >= near - NEARLY && away <= far + NEARLY
            }
            Shape::Shore { lines, distance: [near, far] } => {
                let edge = |cut: &Cut| flat(cut.at).extend(0.0);
                let pairs = lines.iter().flat_map(|line| line.windows(2)).map(|pair| (beside(at, edge(&pair[0]), edge(&pair[1])), pair));
                let Some((away, pair)) = pairs.min_by(|a, b| a.0.total_cmp(&b.0)) else { return false };
                let is_land = left_of(&pair[0], &pair[1], 0.5).dot(at - flat(pair[0].at)) >= 0.0;
                let away = if is_land { away } else { -away };
                away >= near - NEARLY && away <= far + NEARLY
            }
        }
    }
}

pub(crate) fn is_drawn(discs: &[Vec3], at: Vec2) -> bool {
    // The last one that somebody drew there counts.
    discs.iter().rfind(|disc| disc.truncate().distance_squared(at) <= disc.z * disc.z).is_some_and(|disc| disc.z > 0.0)
}

pub(crate) fn size_of(shape: &Shape) -> f32 {
    Field::new(shape).size()
}

/// Which thing each of the items is, so that a few of them have each in its share too.
fn picks(things: &[Thing], count: usize, seed: u32) -> Vec<usize> {
    let weight = |thing: &Thing| if thing.weight.is_finite() { thing.weight.max(0.0) } else { 0.0 };
    let whole: f32 = things.iter().map(weight).sum();
    if whole <= 0.0 {
        return vec![];
    }
    let start = Chance::of(seed, 1, 0).share();
    let pick = |item: usize| {
        // Steps of the golden ratio lie evenly, however many there are.
        let mut left = (start + item as f32 * 0.618_034).fract() * whole;
        let found = things.iter().position(|thing| {
            left -= weight(thing);
            left < 0.0
        });
        found.unwrap_or_else(|| things.iter().rposition(|thing| weight(thing) > 0.0).unwrap_or(0))
    };
    (0..count).map(pick).collect()
}

/// Finds a place for each item. Large ones come first, and smaller ones go between them.
pub fn scatter(shape: &Shape, things: &[Thing], recipe: &Recipe, obstacles: &[Obstacle], ground: &impl Ground) -> Answer {
    let field = Field::new(shape);
    let mut answer = Answer { area: field.size(), ..Answer::default() };
    let count = recipe.count.min(MOST);
    let mut items: Vec<Item> = picks(things, count, recipe.seed).into_iter().enumerate().map(|(number, thing)| Item::of(number, thing, recipe)).collect();
    items.sort_by(|a, b| (things[b.thing].radius * b.scale).total_cmp(&(things[a.thing].radius * a.scale)).then(a.number.cmp(&b.number)));
    let mut ways = Squares::default();
    for (which, obstacle) in obstacles.iter().enumerate() {
        for (low, high) in obstacle.bounds() {
            ways.put(low, high, which);
        }
    }
    let clumps = Clumps::of(&field, count, recipe);
    let (mut taken, mut there, mut widest): (Squares, Vec<(Vec2, f32)>, f32) = (Squares::default(), vec![], 0.0);
    let mut placed = Vec::new();
    for item in items {
        let thing = &things[item.thing];
        let radius = thing.radius * item.scale;
        let mut chance = Chance::of(recipe.seed, 2, item.number as u32);
        let mut refused: Vec<(Vec3, Why)> = Vec::new();
        let found = (0..TRIES).find_map(|_| {
            let at = clumps.draw(&field, &mut chance)?;
            let stands = (|| {
                let spot = ground.at(at).filter(|spot| spot.height.is_finite()).ok_or(Why::NoGround)?;
                let over = flat(at);
                let high = thing.height * item.scale;
                let near = ways.near(over, radius + recipe.spacing).find(|which| {
                    let obstacle = &obstacles[*which];
                    obstacle.reaches(spot.height, high) && obstacle.distance(over) < radius + recipe.spacing
                });
                if let Some(which) = near {
                    return Err(Why::InTheWay(which));
                }
                if spot.water > recipe.water_limit {
                    return Err(Why::InWater);
                }
                if spot.normal.y < recipe.slope_limit.clamp(0.0, 90.0).to_radians().cos() {
                    return Err(Why::TooSteep);
                }
                let mut others = taken.near(over, radius + widest + recipe.spacing).map(|other| there[other]);
                if others.any(|(other, wide)| other.distance(over) < radius + wide + recipe.spacing) {
                    return Err(Why::Crowded);
                }
                item.stands(at, &spot, thing, recipe, ground)
            })();
            stands.map_err(|why| refused.push((at, why))).ok()
        });
        match found {
            Some(at) => {
                let over = flat(at.at);
                taken.put(over, over, there.len());
                there.push((over, radius));
                widest = widest.max(radius);
                placed.push((item.number, at));
            }
            None => answer.left_out.extend(most_often(&refused)),
        }
    }
    placed.sort_by_key(|(number, _)| *number);
    answer.placed = placed.into_iter().map(|(_, at)| at).collect();
    answer
}

/// The reason that came most often, with the first place that it was for.
fn most_often(refused: &[(Vec3, Why)]) -> Option<(Vec3, Why)> {
    let mut times: Vec<(usize, (Vec3, Why))> = Vec::new();
    for (at, why) in refused {
        match times.iter_mut().find(|(_, (_, known))| known == why) {
            Some((many, _)) => *many += 1,
            None => times.push((1, (*at, *why))),
        }
    }
    let most = times.iter().map(|(many, _)| *many).max()?;
    times.into_iter().find(|(many, _)| *many == most).map(|(_, first)| first)
}

/// Places around which the items of a clump stand.
struct Clumps {
    middles: Vec<Vec3>,
    reach: f32,
    share: f32,
}

impl Clumps {
    fn of(field: &Field<'_>, count: usize, recipe: &Recipe) -> Self {
        let share = if recipe.clumping.is_finite() { recipe.clumping.clamp(0.0, 1.0) } else { 0.0 };
        let many = if share > 0.0 { count.div_ceil(CLUMP) } else { 0 };
        let middles: Vec<_> = (0..many).filter_map(|clump| field.draw(&mut Chance::of(recipe.seed, 3, clump as u32))).collect();
        Self { reach: (field.size() / many.max(1) as f32).sqrt() * 0.35, middles, share }
    }

    fn draw(&self, field: &Field<'_>, chance: &mut Chance) -> Option<Vec3> {
        let (alone, which) = (chance.share() >= self.share, chance.share());
        if !alone && let Some(middle) = self.middles.get((which * self.middles.len() as f32) as usize) {
            // Nearer to the middle more of them.
            let (turn, away) = (chance.share() * std::f32::consts::TAU, chance.share() * self.reach);
            let at = *middle + Vec3::new(turn.cos(), 0.0, turn.sin()) * away;
            if field.has(flat(at)) {
                return Some(at);
            }
        }
        // In a bend a place beside one piece of a line can lie on another one.
        (0..8).find_map(|_| field.draw(chance).filter(|at| field.has(flat(*at)))).or_else(|| field.draw(chance).filter(|at| field.has(flat(*at))))
    }
}

#[derive(Clone, Copy)]
struct Item {
    number: usize,
    thing: usize,
    scale: f32,
    /// How it is turned and leans, without the ground.
    turn: Quat,
}

impl Item {
    fn of(number: usize, thing: usize, recipe: &Recipe) -> Self {
        let mut chance = Chance::of(recipe.seed, 4, number as u32);
        let spread = recipe.scale_spread.clamp(0.0, 0.95);
        let scale = (recipe.scale * (1.0 + spread * chance.between(-1.0, 1.0))).max(0.001);
        let around = (recipe.random_rotation * chance.between(-0.5, 0.5)).to_radians();
        let towards = chance.share() * std::f32::consts::TAU;
        let lean = (recipe.random_tilt * chance.share().sqrt()).to_radians();
        let turn = Quat::from_axis_angle(Vec3::new(towards.cos(), 0.0, towards.sin()), lean) * Quat::from_rotation_y(around);
        Self { number, thing, scale, turn }
    }

    /// Puts it so deep that no point of its underside is in the air.
    fn stands(&self, at: Vec3, spot: &Spot, thing: &Thing, recipe: &Recipe, ground: &impl Ground) -> Result<Placed, Why> {
        let up = Vec3::Y.lerp(spot.normal, recipe.follow_slope.clamp(0.0, 1.0)).normalize_or(Vec3::Y);
        let rotation = Quat::from_rotation_arc(Vec3::Y, up) * self.turn;
        let at = at.with_y(spot.height);
        let mut lowest = f32::INFINITY;
        for point in &thing.low {
            let by = rotation * (*point * self.scale);
            let below = ground.at(at + by).ok_or(Why::NoGround)?.height - by.y;
            lowest = lowest.min(below);
        }
        if thing.low.is_empty() {
            lowest = spot.height;
        }
        let pivot = lowest + recipe.ground_offset;
        // Raising an unsupported foot back up to the limit would leave it floating. Try another place instead.
        if spot.height - pivot > MAX_PIVOT_SINK * self.scale {
            return Err(Why::TooSteep);
        }
        Ok(Placed { thing: self.thing, at: at.with_y(pivot), rotation, scale: self.scale })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn even(at: Vec3) -> Option<Spot> {
        (at.x.abs() < 200.0 && at.z.abs() < 200.0).then_some(Spot { height: 1.0, normal: Vec3::Y, water: 0.0 })
    }

    /// Ground that goes up by half a metre on each along x.
    fn hill(at: Vec3) -> Option<Spot> {
        Some(Spot { height: at.x * 0.5, normal: Vec3::new(-0.5, 1.0, 0.0).normalize(), water: 0.0 })
    }

    fn rock(radius: f32, weight: f32) -> Thing {
        let corner = |x: f32, z: f32| Vec3::new(x, 0.0, z) * radius * 0.7;
        Thing { weight, radius, height: radius, low: vec![corner(1.0, 1.0), corner(-1.0, 1.0), corner(1.0, -1.0), corner(-1.0, -1.0)] }
    }

    fn rocks() -> [Thing; 3] {
        [rock(1.5, 0.2), rock(0.6, 0.5), rock(0.15, 0.3)]
    }

    /// A river 4 m wide with a bend of a quarter.
    fn river() -> Vec<Cut> {
        let mut cuts: Vec<Cut> = vec![];
        for step in 0..=60 {
            let turn = (step as f32 / 60.0 * 90.0).to_radians();
            let at = Vec3::new(turn.sin(), 0.0, 1.0 - turn.cos()) * 40.0;
            let gone = cuts.last().map_or(0.0, |last| last.gone + last.at.distance(at));
            cuts.push(Cut { at, along: Vec2::new(turn.cos(), turn.sin()), half: 2.0, gone });
        }
        cuts
    }

    fn away(cuts: &[Cut], at: Vec3) -> f32 {
        cuts.windows(2).map(|pair| beside(flat(at), flat(pair[0].at).extend(2.0), flat(pair[1].at).extend(2.0))).fold(f32::INFINITY, f32::min)
    }

    fn no_two_touch(answer: &Answer, things: &[Thing], spacing: f32) {
        for (number, one) in answer.placed.iter().enumerate() {
            for other in &answer.placed[..number] {
                let free = flat(one.at).distance(flat(other.at)) - things[one.thing].radius * one.scale - things[other.thing].radius * other.scale;
                assert!(free >= spacing - 1.0e-3, "{free} m between {one:?} and {other:?}");
            }
        }
    }

    #[test]
    fn rocks_lie_along_the_banks_and_none_in_the_river_or_on_the_road() {
        let (things, cuts) = (rocks(), river());
        let road = Obstacle::Strip(vec![Vec3::new(20.0, -30.0, 2.0), Vec3::new(20.0, 40.0, 2.0)]);
        let recipe = Recipe { count: 60, ..Recipe::default() };
        let shape = |side| Shape::Along { cuts: cuts.clone(), side, from_edge: true, distance: [0.3, 5.0] };
        let answer = scatter(&shape(Side::Both), &things, &recipe, std::slice::from_ref(&road), &even);
        assert_eq!(answer.placed.len() + answer.left_out.len(), 60);
        assert!(answer.placed.len() > 40, "{} placed", answer.placed.len());
        no_two_touch(&answer, &things, recipe.spacing);
        for rock in &answer.placed {
            let away = away(&cuts, rock.at);
            assert!((0.28..5.02).contains(&away), "{away} m from the water");
            assert!(road.distance(flat(rock.at)) >= things[rock.thing].radius * rock.scale + recipe.spacing - 1.0e-3);
        }
        assert!((answer.area - cuts[60].gone * 4.7 * 2.0).abs() < 1.0);

        // It bends towards +z, which is to the right of somebody who goes along it, so the middle of the bend is there.
        let center = Vec2::new(0.0, 40.0);
        for (side, is_outside) in [(Side::Left, true), (Side::Right, false)] {
            let answer = scatter(&shape(side), &things, &recipe, &[], &even);
            assert!(answer.placed.len() > 10 && answer.placed.iter().all(|rock| (flat(rock.at).distance(center) > 40.0) == is_outside), "{side:?}");
        }
    }

    /// A lake of 20 m with an island of 4 m, whose edges have the land to their left.
    #[test]
    fn stones_lie_on_the_shore_and_reeds_in_the_water() {
        let ring = |radius: f32, way: f32| {
            let at = |step: i32| {
                let turn = step as f32 / 90.0 * std::f32::consts::TAU * way;
                let (sin, cos) = turn.sin_cos();
                Cut { at: Vec3::new(cos * radius, 0.0, sin * radius), along: Vec2::new(-sin, cos) * way, half: 0.0, gone: turn.abs() * radius }
            };
            (0..=90).map(at).collect::<Vec<_>>()
        };
        let shape = |distance| Shape::Shore { lines: vec![ring(20.0, 1.0), ring(4.0, -1.0)], distance };
        let recipe = Recipe { count: 80, spacing: 0.0, ..Recipe::default() };
        let away = |answer: &Answer| answer.placed.iter().map(|one| flat(one.at).length()).collect::<Vec<_>>();
        let stones = away(&scatter(&shape([0.5, 3.0]), &[rock(0.2, 1.0)], &recipe, &[], &even));
        assert!(stones.len() > 70 && stones.iter().all(|away| (20.4..23.1).contains(away) || (0.9..3.6).contains(away)), "{stones:?}");
        assert!(stones.iter().any(|away| *away < 4.0), "some are on the island");
        let reeds = away(&scatter(&shape([-2.0, 0.0]), &[rock(0.2, 1.0)], &recipe, &[], &even));
        assert!(reeds.len() > 70 && reeds.iter().all(|away| (17.9..20.1).contains(away) || (3.9..6.1).contains(away)), "{reeds:?}");
        assert_eq!(shape([0.5, 3.0]).outline().len(), 4);
        assert!((shape([0.0, 1.0]).size() - 24.0 * std::f32::consts::TAU).abs() < 0.5);
    }

    #[test]
    fn the_same_recipe_gives_the_same_places_and_one_more_leaves_the_others() {
        let shape = Shape::Around { center: Vec3::ZERO, distance: [5.0, 60.0] };
        let things = [rock(0.5, 1.0)];
        let recipe = Recipe { count: 30, clumping: 0.0, scale_spread: 0.0, ..Recipe::default() };
        let first = scatter(&shape, &things, &recipe, &[], &even);
        assert_eq!(first, scatter(&shape, &things, &recipe, &[], &even));
        let more = scatter(&shape, &things, &Recipe { count: 31, ..recipe.clone() }, &[], &even);
        assert_eq!(more.placed[..30], first.placed);
        assert_ne!(scatter(&shape, &things, &Recipe { seed: 2, ..recipe }, &[], &even).placed, first.placed);
        assert!(first.placed.iter().all(|rock| (5.0..60.1).contains(&flat(rock.at).length())));
    }

    #[test]
    fn a_model_is_known_by_its_underside() {
        // A tree whose origin is half a metre above the end of its trunk.
        let ring = |radius: f32, y: f32| (0..16).map(move |at| Vec2::from_angle(at as f32 * 0.4) * radius).map(move |at| Vec3::new(at.x, y, at.y));
        let tree: Vec<_> = ring(0.2, -0.5).chain(ring(3.0, 4.0)).chain([Vec3::Y * 7.5]).collect();
        let thing = Thing::of(&tree, 1.0).unwrap();
        assert!((thing.radius - 3.0).abs() < 1.0e-4 && thing.height == 8.0);
        assert!((4..=9).contains(&thing.low.len()) && thing.low.iter().all(|point| point.y == -0.5), "{:?}", thing.low);
        let shape = Shape::Around { center: Vec3::ZERO, distance: [0.0, 50.0] };
        let answer = scatter(&shape, &[thing], &Recipe { count: 5, scale_spread: 0.0, random_tilt: 0.0, ..Recipe::default() }, &[], &even);
        assert!(answer.placed.len() == 5 && answer.placed.iter().all(|tree| (tree.at.y - 1.5).abs() < 1.0e-4));
        assert!(Thing::of(&[], 1.0).is_none());
    }

    #[test]
    fn weights_are_kept_also_by_a_few() {
        let picked = picks(&rocks(), 20, 7);
        let of = |thing| picked.iter().filter(|picked| **picked == thing).count();
        assert!((3..=5).contains(&of(0)) && (9..=11).contains(&of(1)) && (5..=7).contains(&of(2)), "{picked:?}");
        assert!(picks(&[rock(1.0, 0.0)], 5, 1).is_empty() && picks(&[], 5, 1).is_empty());
    }

    #[test]
    fn nothing_floats_on_a_slope() {
        let shape = Shape::Around { center: Vec3::ZERO, distance: [0.0, 30.0] };
        for follow_slope in [0.0, 0.5, 1.0] {
            let recipe = Recipe { follow_slope, random_tilt: 15.0, ..Recipe::default() };
            let things = [Thing { height: 2.0, ..rock(0.25, 1.0) }];
            let answer = scatter(&shape, &things, &recipe, &[], &hill);
            assert!(answer.placed.len() > 15, "{follow_slope}: {:?}", answer.left_out);
            for rock in &answer.placed {
                let corners = things[0].low.iter().map(|point| rock.matrix().transform_point3(*point));
                let above: Vec<f32> = corners.map(|corner| corner.y - corner.x * 0.5).collect();
                assert!(above.iter().all(|above| *above < 1.0e-3) && above.iter().any(|above| *above > -1.0e-3), "{above:?}");
            }
        }
    }

    // The extremal foot vertices of Young3 from the grading scene. The higher and wider points establish the
    // original model height and exercise the canopy exclusion without carrying the full mesh into a unit test.
    fn village_fir() -> Thing {
        let points = [
            [-0.268030, -0.142579, 0.537961], [0.920047, 0.145102, -1.029741],
            [-0.266982, -0.129616, 0.539150], [-0.569192, 0.040111, 0.569100],
            [-0.591780, 0.021712, 0.439436], [-0.382204, 0.057466, 0.127460],
            [0.839538, 0.095444, -1.042315], [0.919736, 0.144712, -1.032888],
            [1.472383, 0.530766, -1.055721], [0.097751, 0.634733, 2.411314],
            [-0.313007, 0.685184, 2.443425], [-2.439308, 0.657119, 0.031058],
            [0.288642, 0.737851, -1.519519], [0.057701, 5.754568, 0.751353],
        ].map(Vec3::from_array);
        Thing::of(&points, 1.0).unwrap()
    }

    fn village_ground(at: Vec3) -> Option<Spot> {
        // The 0.5 m corners surrounding the pivot and feet, from the Village_Terrain height tile.
        const HEIGHTS: [[f32; 8]; 8] = [
            [5.245, 5.479, 5.331, 5.351, 5.749, 5.662, 5.700, 5.790],
            [5.594, 5.232, 5.306, 5.109, 5.296, 5.158, 5.646, 5.398],
            [5.362, 5.531, 5.024, 5.159, 5.076, 5.018, 6.072, 5.536],
            [4.505, 4.976, 5.083, 5.025, 4.882, 5.043, 4.702, 6.730],
            [4.464, 4.897, 5.515, 4.992, 5.041, 5.782, 5.270, 4.538],
            [4.423, 4.349, 5.159, 5.279, 4.209, 4.521, 4.473, 3.740],
            [3.967, 4.693, 4.791, 4.088, 3.703, 3.869, 3.718, 3.890],
            [3.872, 4.198, 3.750, 3.839, 3.821, 3.894, 4.245, 3.308],
        ];
        let place = flat(at) * 2.0 + Vec2::new(26.0, 94.0);
        let corner = place.floor();
        let [x, z] = corner.as_ivec2().to_array().map(|number| number as usize);
        let [u, v] = (place - corner).to_array();
        let [a, b, c, d] = [*HEIGHTS.get(z)?.get(x)?, *HEIGHTS.get(z)?.get(x + 1)?,
                           *HEIGHTS.get(z + 1)?.get(x)?, *HEIGHTS.get(z + 1)?.get(x + 1)?];
        // The terrain chooses the diagonal with the smaller height difference.
        let height = if (a - d).abs() < (b - c).abs() {
            if u >= v { a + (b - a) * u + (d - b) * v } else { a + (d - c) * u + (c - a) * v }
        } else if u + v <= 1.0 {
            a + (b - a) * u + (c - a) * v
        } else {
            d + (d - c) * (u - 1.0) + (d - b) * (v - 1.0)
        };
        Some(Spot { height, normal: Vec3::new(0.285708, 1.0, -0.165527).normalize(), water: 0.0 })
    }

    #[test]
    fn the_village_fir_can_stand_on_its_foot_without_sinking() {
        let fir = village_fir();
        assert!(fir.radius > 2.4 && fir.low.iter().all(|at| at.y < 0.16));
        let at = Vec3::new(-11.445, 2.716, -45.129);
        let spot = village_ground(at).unwrap();
        assert!((spot.height - 5.006).abs() < 0.01, "{spot:?}");
        let recipe = Recipe { follow_slope: 0.0, ..Recipe::default() };
        let attitude = |turn| Item { number: 0, thing: 0, scale: 1.155, turn };
        let old = Quat::from_euler(glam::EulerRot::YXZ, 165.5_f32.to_radians(), 12.3_f32.to_radians(), 15.2_f32.to_radians());
        assert_eq!(attitude(old).stands(at, &spot, &fir, &recipe, &village_ground), Err(Why::TooSteep));
        let seated = attitude(Quat::IDENTITY).stands(at, &spot, &fir, &recipe, &village_ground).unwrap();
        assert!((seated.at.y - 4.926).abs() < 0.01, "{seated:?}");
        assert!(spot.height - seated.at.y <= MAX_PIVOT_SINK * seated.scale);
        no_foot_floats(seated, &fir, &village_ground);
    }

    #[test]
    fn a_broad_rock_tilts_with_the_slope_or_is_left_out() {
        let rock = rock(2.0, 1.0);
        let at = Vec3::ZERO;
        let spot = hill(at).unwrap();
        let item = Item { number: 0, thing: 0, scale: 1.0, turn: Quat::IDENTITY };
        let upright = Recipe { follow_slope: 0.0, ..Recipe::default() };
        assert_eq!(item.stands(at, &spot, &rock, &upright, &hill), Err(Why::TooSteep));
        let fitted = item.stands(at, &spot, &rock, &Recipe::default(), &hill).unwrap();
        assert!(spot.height - fitted.at.y < 0.01);
        no_foot_floats(fitted, &rock, &hill);
    }

    #[test]
    fn a_thousand_bank_placements_touch_the_foot_without_sinking() {
        let cuts = vec![
            Cut { at: Vec3::ZERO, along: Vec2::Y, half: 2.0, gone: 0.0 },
            Cut { at: Vec3::Z * 1300.0, along: Vec2::Y, half: 2.0, gone: 1300.0 },
        ];
        let shape = Shape::Along { cuts, side: Side::Both, from_edge: true, distance: [0.5, 15.0] };
        let things = [village_fir(), rock(0.45, 1.0)];
        let bank = |at: Vec3| {
            let rise = 0.2 + 0.07 * (at.z * 0.04).sin();
            let height = (at.x.abs() - 2.0) * rise;
            let along = (at.x.abs() - 2.0) * 0.0028 * (at.z * 0.04).cos();
            let normal = Vec3::new(-at.x.signum() * rise, 1.0, -along).normalize();
            Some(Spot { height, normal, water: (-height).max(0.0) })
        };
        let recipe = Recipe { count: 1000, ..Recipe::default() };
        let answer = scatter(&shape, &things, &recipe, &[], &bank);
        assert_eq!(answer.placed.len(), 1000, "{:?}", answer.left_out);
        for placed in answer.placed {
            let below = bank(placed.at).unwrap().height;
            assert!(below - placed.at.y <= MAX_PIVOT_SINK * placed.scale + 1e-5);
            no_foot_floats(placed, &things[placed.thing], &bank);
        }
    }

    fn no_foot_floats(placed: Placed, thing: &Thing, ground: &impl Ground) {
        let clearances = thing.low.iter().map(|at| {
            let foot = placed.matrix().transform_point3(*at);
            foot.y - ground.at(foot).unwrap().height
        }).collect::<Vec<_>>();
        assert!(clearances.iter().any(|clear| clear.abs() <= 0.02), "the foot does not touch the ground");
        assert!(clearances.iter().all(|clear| *clear <= 0.02), "the foot floats: {clearances:?}");
    }

    #[test]
    fn what_is_left_out_says_why() {
        let shape = Shape::Around { center: Vec3::ZERO, distance: [0.0, 5.0] };
        let why = |recipe: &Recipe, things: &[Thing], obstacles: &[Obstacle], ground: &dyn Fn(Vec3) -> Option<Spot>| {
            let answer = scatter(&shape, things, recipe, obstacles, &|at: Vec3| ground(at));
            answer.left_out.last().map(|(_, why)| *why)
        };
        let (usual, one) = (Recipe::default(), [rock(0.3, 1.0)]);
        assert_eq!(why(&usual, &one, &[], &even), None);
        assert_eq!(why(&usual, &one, &[], &|_| None), Some(Why::NoGround));
        assert_eq!(why(&Recipe { slope_limit: 10.0, ..usual.clone() }, &one, &[], &hill), Some(Why::TooSteep));
        assert_eq!(why(&usual, &one, &[], &|at| even(at).map(|spot| Spot { water: 0.5, ..spot })), Some(Why::InWater));
        assert_eq!(why(&usual, &[rock(3.0, 1.0)], &[], &even), Some(Why::Crowded));
        let house = |heights| Obstacle::Block { at: Vec2::ZERO, along: Vec2::new(0.6, 0.8), half: Vec2::splat(9.0), heights };
        assert_eq!(why(&usual, &one, &[house([0.0, 4.0])], &even), Some(Why::InTheWay(0)));
        assert_eq!(why(&usual, &one, &[house([6.0, 9.0])], &even), None, "a bridge above them");
    }

    #[test]
    fn a_drawn_area_has_holes_where_somebody_took_it_away() {
        let discs = vec![Vec3::new(0.0, 0.0, 10.0), Vec3::new(12.0, 0.0, 10.0), Vec3::new(0.0, 0.0, -4.0)];
        let shape = Shape::Area { discs, height: 1.0 };
        let answer = scatter(&shape, &[rock(0.2, 1.0)], &Recipe { count: 200, ..Recipe::default() }, &[], &even);
        assert!(answer.placed.len() > 190);
        for rock in &answer.placed {
            let at = flat(rock.at);
            assert!(at.length() >= 4.0 && (at.length() <= 10.0 || at.distance(Vec2::new(12.0, 0.0)) <= 10.0), "{at}");
        }
        // Two discs of 314 m² that share 89 m², without the hole of 50 m².
        assert!((answer.area - 488.6).abs() < 5.0, "{}", answer.area);
        let nothing = scatter(&Shape::Area { discs: vec![], height: 0.0 }, &[rock(0.2, 1.0)], &Recipe::default(), &[], &even);
        assert_eq!((nothing.placed.len(), nothing.area), (0, 0.0));
    }

    #[test]
    fn clumps_stand_closer_together() {
        let shape = Shape::Around { center: Vec3::ZERO, distance: [0.0, 60.0] };
        let nearest = |clumping: f32| {
            let answer = scatter(&shape, &[rock(0.2, 1.0)], &Recipe { count: 80, clumping, ..Recipe::default() }, &[], &even);
            let to_next = |at: &Placed| answer.placed.iter().filter(|other| *other != at).map(|other| other.at.distance(at.at)).fold(f32::INFINITY, f32::min);
            answer.placed.iter().map(to_next).sum::<f32>() / answer.placed.len() as f32
        };
        assert!(nearest(1.0) < nearest(0.0) * 0.75, "{} and {}", nearest(1.0), nearest(0.0));
    }

    /// While somebody moves a slider all of them are placed anew in each frame.
    #[test]
    fn a_full_group_among_many_trees_is_placed_in_a_moment() {
        let shape = Shape::Around { center: Vec3::ZERO, distance: [0.0, 150.0] };
        let tree = |number: usize| {
            let mut chance = Chance::of(9, 9, number as u32);
            Obstacle::Block { at: Vec2::new(chance.between(-150.0, 150.0), chance.between(-150.0, 150.0)), along: Vec2::X, half: Vec2::splat(0.4), heights: [0.0, 9.0] }
        };
        let trees: Vec<_> = (0..5_000).map(tree).collect();
        let began = std::time::Instant::now();
        let answer = scatter(&shape, &rocks(), &Recipe { count: MOST, ..Recipe::default() }, &trees, &even);
        assert!(answer.placed.len() > 1_500, "{} placed", answer.placed.len());
        assert!(began.elapsed().as_millis() < 1_500, "{:?} without optimisation", began.elapsed());
    }
}
