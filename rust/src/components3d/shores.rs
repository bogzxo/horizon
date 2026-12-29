//! Lakes and rivers as numbers: where the water ends, how high its surface is and how deep the ground lies below it. Editors, the
//! tools of an agent and whoever places things beside the water ask here.

use std::collections::HashMap;

use glam::{IVec2, Vec2, Vec3};

use super::terrain::Grounds;
use crate::nature::{Basin, Path3D, River3D, Water3D, WaterShape3D, Waters};
use crate::scatter::Cut;
use crate::scene::{EntityId, World};

/// The most squares of a lake along each side in which its edge is looked for, and how small they are at least, in metres.
const SQUARES: f32 = 200.0;
const FINEST: f32 = 0.5;

/// The edge of a lake or a river.
#[derive(Clone, Debug, PartialEq)]
pub struct Shore3D {
    /// Who has the [`Water3D`] or the [`River3D`].
    pub entity: EntityId,
    pub is_river: bool,
    /// Lines in the world at the height of the surface. That of a lake comes back to its first point, unless it ends at another
    /// water. A river has one on each side.
    pub lines: Vec<Vec<Vec3>>,
}

impl Shore3D {
    /// Its lines for whoever places things along them, see [`Shape::Shore`](crate::scatter::Shape::Shore). Those of a lake have the
    /// land to their left.
    pub fn cuts(&self) -> Vec<Vec<Cut>> {
        self.lines.iter().map(|line| cuts_of(line)).filter(|cuts| cuts.len() > 1).collect()
    }
}

/// A line cut through at equal distances. The direction is that over two of them, or each corner of the terrain would be a bend.
fn cuts_of(line: &[Vec3]) -> Vec<Cut> {
    const STEP: f32 = 1.0;
    let mut points: Vec<(Vec3, f32)> = vec![];
    let mut gone = 0.0;
    for pair in line.windows(2) {
        let length = flat(pair[0]).distance(flat(pair[1]));
        while points.len() as f32 * STEP <= gone + length && length > 0.0 {
            let there = points.len() as f32 * STEP;
            points.push((pair[0].lerp(pair[1], (there - gone) / length), there));
        }
        gone += length;
    }
    let (Some(first), Some(last)) = (line.first(), line.last()) else { return vec![] };
    if points.last().is_some_and(|(_, there)| gone - there > STEP * 0.1) {
        points.push((*last, gone));
    }
    let (is_closed, many) = (first.distance(*last) < 1.0e-3 && points.len() > 3, points.len());
    let at = |number: usize| flat(points[number].0);
    let along = |number: usize| {
        let before = if number > 0 { at(number - 1) } else if is_closed { at(many - 2) } else { at(0) };
        let after = if number + 1 < many { at(number + 1) } else if is_closed { at(1) } else { at(number) };
        (after - before).normalize_or(Vec2::X)
    };
    (0..many).map(|number| Cut { at: points[number].0, along: along(number), half: 0.0, gone: points[number].1 }).collect()
}

/// The water over a place.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Depth3D {
    pub entity: EntityId,
    /// The height of the surface in the world, without waves.
    pub surface: f32,
    /// The height of the ground below it.
    pub bed: f32,
}

/// The edge of the water that is nearest to a place.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Near3D {
    pub entity: EntityId,
    pub edge: Vec3,
    /// How far it is along the ground, below 0 in the water.
    pub metres: f32,
}

/// All waters of a world at rest, with the ground below them. It needs the heights of the terrains to be there.
pub struct Shores3D {
    basins: Vec<Basin>,
    grounds: Grounds,
    shores: Vec<Shore3D>,
}

impl Shores3D {
    pub fn of(world: &World) -> Self {
        let ids = world.query::<Water3D>().map(|(id, _)| id).chain(world.query::<River3D>().map(|(id, _)| id));
        let mut ids: Vec<EntityId> = ids.filter(|id| world.hierarchy_enabled(*id)).collect();
        ids.sort_unstable();
        ids.dedup();
        let mut waters = Waters::default();
        waters.settle(world, &ids, None);
        let mut all = Self { basins: waters.basins().to_vec(), grounds: Grounds::of(world), shores: vec![] };
        let shores = all.basins.iter().enumerate().map(|(number, basin)| Shore3D {
            entity: basin.entity,
            is_river: basin.river.is_some(),
            lines: if basin.river.is_some() { all.banks(world, number) } else { all.edge(number) },
        });
        all.shores = shores.collect();
        all
    }

    pub fn waters(&self) -> &[Shore3D] {
        &self.shores
    }

    /// The water over a place, wherever its height is. `None` where it is dry.
    pub fn at(&self, place: Vec3) -> Option<Depth3D> {
        let there = (0..self.basins.len()).filter_map(|number| self.depth(number, place));
        there.max_by(|a, b| a.surface.total_cmp(&b.surface))
    }

    pub fn nearest(&self, place: Vec3) -> Option<Near3D> {
        let own = flat(place);
        let lines = self.shores.iter().flat_map(|shore| shore.lines.iter().map(|line| (shore.entity, line)));
        let pairs = lines.flat_map(|(entity, line)| line.windows(2).map(move |pair| (entity, pair[0], pair[1])));
        let near = pairs.map(|(entity, from, to)| {
            let way = flat(to) - flat(from);
            let part = ((own - flat(from)).dot(way) / way.length_squared().max(1.0e-9)).clamp(0.0, 1.0);
            let edge = from.lerp(to, part);
            Near3D { entity, edge, metres: flat(edge).distance(own) }
        });
        let near = near.min_by(|a, b| a.metres.total_cmp(&b.metres))?;
        let sign = if self.at(place).is_some() { -1.0 } else { 1.0 };
        Some(Near3D { metres: near.metres * sign, ..near })
    }

    fn depth(&self, number: usize, place: Vec3) -> Option<Depth3D> {
        let basin = &self.basins[number];
        let place = place.with_y(basin.middle.y);
        let surface = basin.over(place)?;
        let bed = self.bed(basin, place, surface);
        (surface > bed).then_some(Depth3D { entity: basin.entity, surface, bed })
    }

    /// The ground below the water, or its own where there is no terrain.
    fn bed(&self, basin: &Basin, place: Vec3, surface: f32) -> f32 {
        let own = basin.river.as_ref().map_or(basin.bottom(), |river| surface - river.depth);
        self.grounds.height_at(place).unwrap_or(own)
    }

    fn is_in_another(&self, number: usize, place: Vec3) -> bool {
        (0..self.basins.len()).any(|other| other != number && self.depth(other, place).is_some())
    }

    /// Both sides of a river. Where it flows into a lake it has none.
    fn banks(&self, world: &World, number: usize) -> Vec<Vec<Vec3>> {
        let basin = &self.basins[number];
        let Some(line) = Path3D::line(world, basin.entity) else { return vec![] };
        let mut lines = vec![];
        for side in [-1.0, 1.0] {
            let mut now = vec![];
            for cut in line.cuts() {
                let level = basin.over(cut.at.with_y(basin.middle.y)).unwrap_or(cut.at.y);
                let right = Vec2::new(-cut.along.y, cut.along.x) * side * cut.half;
                let edge = Vec3::new(cut.at.x + right.x, level, cut.at.z + right.y);
                if self.is_in_another(number, edge) {
                    lines.push(std::mem::take(&mut now));
                } else {
                    now.push(edge);
                }
            }
            lines.push(now);
        }
        lines.retain(|line| line.len() > 1);
        lines
    }

    /// The edge of a lake: where the ground comes out of the water, or where the water itself ends.
    fn edge(&self, number: usize) -> Vec<Vec<Vec3>> {
        let basin = &self.basins[number];
        let (wide, level) = (Vec2::new(basin.size.x, basin.size.z), basin.middle.y);
        let count = (wide / FINEST).ceil().clamp(Vec2::splat(4.0), Vec2::splat(SQUARES)).as_ivec2();
        // One more on each side, where it is always dry.
        let (many, step) = (count + 3, wide / count.as_vec2());
        let place = |own: Vec2| {
            let at = flat(basin.middle) + basin.along * own.x + basin.along.perp() * own.y;
            Vec3::new(at.x, level, at.y)
        };
        let own = |corner: IVec2| (corner - 1).as_vec2() * step - wide * 0.5;
        // Metres of water, and never more than it is to the end of the water.
        let wet = |corner: IVec2| {
            let own = own(corner);
            let inside = match basin.shape {
                WaterShape3D::Box => (wide * 0.5 - own.abs()).min_element(),
                WaterShape3D::Disc => (1.0 - (own * 2.0 / wide).length()) * wide.min_element() * 0.5,
            };
            if inside <= 0.0 { inside.min(-1.0e-4) } else { inside.min(level - self.bed(basin, place(own), level)) }
        };
        let depths: Vec<f32> = (0..many.y).flat_map(|z| (0..many.x).map(move |x| IVec2::new(x, z))).map(wet).collect();
        let depth = |corner: IVec2| depths[(corner.y * many.x + corner.x) as usize];
        // Between which two corners the edge passes, and where.
        let mut next: HashMap<(IVec2, IVec2), (IVec2, IVec2)> = HashMap::new();
        let cross = |(wet, dry): (IVec2, IVec2)| {
            let (a, b) = (depth(wet), depth(dry));
            place(own(wet).lerp(own(dry), (a / (a - b).max(1.0e-9)).clamp(0.0, 1.0)))
        };
        for z in 0..many.y - 1 {
            for x in 0..many.x - 1 {
                // Two triangles to a square, so that no square is in doubt.
                let [a, b, c, d] = [IVec2::ZERO, IVec2::X, IVec2::ONE, IVec2::Y].map(|to| IVec2::new(x, z) + to);
                for corners in [[a, b, c], [a, c, d]] {
                    let is_wet = corners.map(|corner| depth(corner) > 0.0);
                    let many = is_wet.iter().filter(|wet| **wet).count();
                    if many == 0 || many == 3 {
                        continue;
                    }
                    // The one that is unlike the other two, and those in their order after it.
                    let one = (0..3).find(|at| is_wet[*at] == (many == 1)).unwrap_or(0);
                    let [one, first, last] = [0, 1, 2].map(|more| corners[(one + more) % 3]);
                    let (from, to) = if many == 1 { ((one, first), (one, last)) } else { ((last, one), (first, one)) };
                    next.insert(from, to);
                }
            }
        }
        let mut lines = vec![];
        while let Some(start) = next.keys().min_by_key(|(a, b)| (a.y, a.x, b.y, b.x)).copied() {
            let mut line = vec![cross(start)];
            let mut at = start;
            while let Some(to) = next.remove(&at) {
                line.push(cross(to));
                at = to;
            }
            // Where a river flows in or out there is no edge.
            let mut now = vec![];
            for edge in line {
                if self.is_in_another(number, edge) {
                    lines.push(std::mem::take(&mut now));
                } else {
                    now.push(edge);
                }
            }
            lines.push(now);
        }
        lines.retain(|line| line.len() > 1);
        lines
    }
}

fn flat(at: Vec3) -> Vec2 {
    Vec2::new(at.x, at.z)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::components3d::{AssetPath, Terrain3D, TerrainHeights3D};
    use crate::scene::{Spatial, Transform3D};
    use crate::terrain::Heights;

    /// A bowl that is as deep as a tenth of the distance from its rim at 40 m, with a lake whose surface is 2 m below the rim.
    fn bowl(shape: WaterShape3D) -> (World, EntityId) {
        let mut world = World::new();
        let folder = AssetPath::new("terrain/Bowl");
        let terrain = Terrain3D { heights: folder.clone(), size: Vec2::splat(128.0), ..Terrain3D::default() };
        let mut heights = Heights::new(terrain.cell);
        let area = terrain.area().unwrap();
        let (low, high) = (area.min, area.max);
        let all: Vec<f32> = (low.y..high.y)
            .flat_map(|z| (low.x..high.x).map(move |x| IVec2::new(x, z).as_vec2().length()))
            .map(|away| (away * terrain.cell - 40.0) * 0.1)
            .collect();
        heights.write(area, &all);
        let ground = world.spawn("Bowl");
        world.set_spatial(ground, Spatial::D3(Transform3D::default()));
        world.add(ground, terrain);
        world.resources.get_or_default::<TerrainHeights3D>().sculpt(&folder, &heights, None);
        let lake = world.spawn("Lake");
        world.set_spatial(lake, Spatial::D3(Transform3D::at(Vec3::Y * -2.0)));
        world.add(lake, Water3D { size: Vec3::new(100.0, 8.0, 100.0), shape, ..Water3D::default() });
        (world, lake)
    }

    #[test]
    fn a_lake_ends_where_the_ground_comes_out_of_it() {
        for shape in [WaterShape3D::Box, WaterShape3D::Disc] {
            let (world, lake) = bowl(shape);
            let shores = Shores3D::of(&world);
            let [shore] = shores.waters() else { panic!("one lake") };
            assert!(shore.entity == lake && !shore.is_river && shore.lines.len() == 1, "{} lines", shore.lines.len());
            let line = &shore.lines[0];
            assert!(line.iter().all(|at| (flat(*at).length() - 20.0).abs() < 0.2 && at.y == -2.0));
            assert_eq!(line[0], line[line.len() - 1], "it comes back");
            let cuts = &shore.cuts()[0];
            assert!((cuts[cuts.len() - 1].gone - 40.0 * std::f32::consts::PI).abs() < 2.0);
            let is_out = |cut: &Cut| Vec2::new(cut.along.y, -cut.along.x).dot(flat(cut.at).normalize()) > 0.95;
            assert!(cuts.iter().all(is_out), "the land is on the left");

            let middle = shores.at(Vec3::Y * 50.0).unwrap();
            assert!(middle.surface == -2.0 && (middle.bed + 4.0).abs() < 0.05, "{middle:?}");
            assert_eq!(shores.at(Vec3::X * 21.0), None);
            let near = |x: f32| shores.nearest(Vec3::X * x).unwrap().metres;
            assert!((near(25.0) - 5.0).abs() < 0.2 && (near(17.0) + 3.0).abs() < 0.2, "{} {}", near(25.0), near(17.0));
        }
    }

    #[test]
    fn a_river_has_two_banks_until_it_reaches_the_lake() {
        let (mut world, _) = bowl(WaterShape3D::Disc);
        let brook = world.spawn("Brook");
        world.set_spatial(brook, Spatial::D3(Transform3D::default()));
        world.add(brook, Path3D { points: vec![Vec3::new(50.0, 1.2, 0.0), Vec3::new(10.0, -2.0, 0.0)], width: 4.0, ..Default::default() });
        world.add(brook, River3D::default());
        // The bed isn't dug without a tick, and a river is never drier than its bed.
        world.fixed_update(1.0 / 60.0);
        let shores = Shores3D::of(&world);
        let banks = shores.waters().iter().find(|shore| shore.is_river).unwrap();
        assert!(banks.entity == brook && banks.lines.len() == 2, "{} lines", banks.lines.len());
        // The bed brings its banks along, so they go on into the lake for as long as they are higher than its surface.
        let ground = Grounds::of(&world);
        let is_bank = |at: &&Vec3| (at.z.abs() - 2.0).abs() < 0.05 && ground.height_at(**at).is_some_and(|ground| ground > -2.01);
        let odd: Vec<_> = banks.lines.iter().flatten().filter(|at| !is_bank(at)).map(|at| (*at, ground.height_at(*at))).collect();
        assert!(odd.is_empty(), "{odd:?}");
        let ends: Vec<f32> = banks.lines.iter().map(|line| line.iter().map(|at| at.x).fold(f32::INFINITY, f32::min)).collect();
        assert!(ends.iter().all(|end| (10.0..21.0).contains(end)), "{ends:?}");
        assert!(shores.at(Vec3::X * 40.0).is_some_and(|water| water.entity == brook && water.surface > water.bed));
    }

    #[test]
    fn a_pool_without_a_terrain_ends_where_its_water_does() {
        let mut world = World::new();
        let pool = world.spawn("Pool");
        world.set_spatial(pool, Spatial::D3(Transform3D::at(Vec3::new(5.0, 1.0, 0.0))));
        world.add(pool, Water3D { size: Vec3::new(10.0, 2.0, 6.0), ..Water3D::default() });
        let shores = Shores3D::of(&world);
        let line = &shores.waters()[0].lines[0];
        assert!(line.iter().all(|at| (at.x - 5.0).abs() < 5.01 && at.z.abs() < 3.01));
        assert!((shores.nearest(Vec3::new(12.0, 0.0, 0.0)).unwrap().metres - 2.0).abs() < 0.05);
        assert_eq!(shores.at(Vec3::X * 5.0).unwrap().bed, -1.0);
        assert!(Shores3D::of(&World::new()).nearest(Vec3::ZERO).is_none());
    }
}
