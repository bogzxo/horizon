//! The beds that rivers dig into terrains, and the roads that level them. The files of a terrain know nothing of them: what
//! somebody has sculpted stays as it is, and what one sees and stands on has the beds in it. So a river that moves takes its bed
//! along, and none stays behind when it goes.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use glam::{Affine3, IVec2, Vec2, Vec3};

use super::TerrainLook;
use super::holes::Opening;
use super::roads::{Grader, laid_roads, road_network};
use crate::nature::{Cut, Line, depths};
use crate::terrain::{Area, BLOCK, Heights};

/// Metres by which a bank is higher than the water it holds.
const ABOVE: f32 = 0.06;
/// Metres beside its depth by which a river may raise ground that lies too low to hold it.
const RAISES: f32 = 0.5;
/// From this share of the way to the bank on, ground that is lower than the bed goes up to it.
const RIM: f32 = 0.6;
/// The corners in a block.
const CORNERS: usize = (BLOCK * BLOCK) as usize;

/// A river at rest, as far as its bed goes by it. Everything is in metres of the world.
#[derive(Clone, Debug)]
pub(super) struct Digger {
    pub line: Arc<Line>,
    pub depth: f32,
    pub rise: f32,
    pub banks: f32,
}

impl PartialEq for Digger {
    fn eq(&self, other: &Self) -> bool {
        (self.depth, self.rise, self.banks) == (other.depth, other.rise, other.banks)
            && (Arc::ptr_eq(&self.line, &other.line) || self.line == other.line)
    }
}

/// What the beds do to one corner of a terrain.
#[derive(Clone, Copy)]
struct Corner {
    /// 0 in the middle of the river, 1 at its edge and 2 where its bank ends.
    away: f32,
    /// The height that it goes to.
    to: f32,
    /// How much of the way there it goes, from 0 to 1.
    share: f32,
    /// Metres by which it may go up.
    lift: f32,
}

impl Corner {
    const LEFT_ALONE: Self = Self { away: f32::INFINITY, to: 0.0, share: 0.0, lift: 0.0 };

    /// Where two rivers meet, the bank of one doesn't dam up the other, and the deeper bed counts.
    fn goes_before(&self, other: &Self) -> bool {
        if self.away < 1.0 && other.away < 1.0 { self.to < other.to } else { self.away < other.away }
    }
}

/// The place on the middle of a river that is nearest to a corner.
#[derive(Clone, Copy)]
struct Near {
    squared: f32,
    level: f32,
    half: f32,
    /// How deep the river is there, as a share of its `depth`.
    deep: f32,
    /// How far it is from the ends, from 0 to 1.
    within: f32,
}

/// What changes in each block, corner by corner.
type Blocks = BTreeMap<(i32, i32), Vec<(u16, Corner)>>;

/// All beds in the heights of one folder.
pub(crate) struct Beds {
    /// The roads come first, so that a river goes through a road and not the other way round.
    layers: [Blocks; 2],
    /// The cells without any ground.
    holes: BTreeSet<(i32, i32)>,
    area: Area,
}

impl Default for Beds {
    fn default() -> Self {
        Self { layers: Default::default(), holes: BTreeSet::new(), area: Area::EMPTY }
    }
}

fn smooth(part: f32) -> f32 {
    let part = part.clamp(0.0, 1.0);
    part * part * (3.0 - 2.0 * part)
}

/// The corners of a block.
fn of_block(block: IVec2) -> Area {
    Area::new(block * BLOCK, (block + 1) * BLOCK)
}

impl Beds {
    /// The corners that may be others than without the beds, as one square around them.
    pub fn area(&self) -> Area {
        self.area
    }

    /// Of rivers, roads and openings in the terrains with these heights, each with the place where it stands. As the heights are the same,
    /// each of them shows the beds of all. `base` are the heights as somebody has sculpted them.
    pub(super) fn of(terrains: &[(TerrainLook, Affine3)], (rivers, roads, openings): (&[Digger], &[Grader], &[Opening]), base: &Heights) -> Self {
        let mut levelled: BTreeMap<(i32, i32), Vec<Corner>> = BTreeMap::new();
        let graders: Vec<_> = roads.iter().collect();
        let network = road_network(&graders);
        for (look, place) in terrains.iter().filter(|_| roads.iter().any(|road| road.road.shapes_terrain)) {
            let back = place.inverse();
            if !back.is_finite() {
                continue;
            }
            let (flat, up) = (back.matrix3.x_axis.length(), back.matrix3.y_axis.length());
            let base = &base.clone().with_cell(look.cell);
            let laid = laid_roads(&graders, &network, |at| ground(base, look, (place, &back), at), false).profiles;
            for (road, (cuts, shares)) in roads.iter().zip(laid).filter(|(road, _)| road.road.shapes_terrain) {
                for (block, there) in near(look, back, flat, &Course { cuts: &cuts, deep: &shares, length: road.line.length(), banks: road.road.shoulder }) {
                    let corners = levelled.entry(block).or_insert_with(|| vec![Corner::LEFT_ALONE; CORNERS]);
                    for (corner, near) in corners.iter_mut().zip(there).filter(|(_, near)| near.squared.is_finite()) {
                        let under = level(road, &near, flat, up);
                        if under.goes_before(corner) {
                            *corner = under;
                        }
                    }
                }
            }
        }
        let mut all: BTreeMap<(i32, i32), Vec<Corner>> = BTreeMap::new();
        for (look, place) in terrains {
            let back = place.inverse();
            if !back.is_finite() {
                continue;
            }
            let (flat, up) = (back.matrix3.x_axis.length(), back.matrix3.y_axis.length());
            for river in rivers {
                let deep = depths(river.line.cuts());
                let course = Course { cuts: river.line.cuts(), deep: &deep, length: river.line.length(), banks: river.banks };
                for (block, there) in near(look, back, flat, &course) {
                    let corners = all.entry(block).or_insert_with(|| vec![Corner::LEFT_ALONE; CORNERS]);
                    for (corner, near) in corners.iter_mut().zip(there).filter(|(_, near)| near.squared.is_finite()) {
                        let bed = river.under(&near, flat, up);
                        if bed.goes_before(corner) {
                            *corner = bed;
                        }
                    }
                }
            }
        }
        let mut beds = Self::default();
        for (look, place) in terrains {
            openings.iter().for_each(|opening| opening.cells((look, place), &mut beds.holes));
        }
        for (x, z) in &beds.holes {
            let first = IVec2::new(*x, *z);
            beds.area = beds.area.join(&Area::new(first, first + 2));
        }
        for (layer, all) in beds.layers.iter_mut().zip([levelled, all]) {
            for (block, corners) in all {
                let there = corners.into_iter().enumerate().filter(|(_, corner)| corner.share > 0.0);
                let there: Vec<_> = there.map(|(number, corner)| (number as u16, corner)).collect();
                if !there.is_empty() {
                    beds.area = beds.area.join(&of_block(IVec2::new(block.0, block.1)));
                    layer.insert(block, there);
                }
            }
        }
        beds
    }

    /// Lays them into the heights that somebody has sculpted.
    pub fn dig(&self, heights: &mut Heights) {
        let mut there = Vec::new();
        for (&(x, z), corners) in self.layers.iter().flatten() {
            let area = of_block(IVec2::new(x, z));
            heights.read(area, &mut there);
            for (number, corner) in corners {
                let height = &mut there[usize::from(*number)];
                *height += corner.share * (corner.to - *height).min(corner.lift);
            }
            heights.write(area, &there);
        }
        heights.set_holes(self.holes.clone());
    }
}

/// The height of the sculpted ground at a place of the world, in the world. `None` beside the terrain.
pub(super) fn ground(base: &Heights, look: &TerrainLook, (place, back): (&Affine3, &Affine3), at: Vec3) -> Option<f32> {
    let own = back.transform_point3(at);
    let corner = (Vec2::new(own.x, own.z) / look.cell).floor().as_ivec2();
    look.area.contains(corner).then(|| place.transform_point3(Vec3::new(own.x, base.height_at(Vec2::new(own.x, own.z)), own.z)).y)
}

/// What a road does to a corner.
fn level(road: &Grader, near: &Near, flat: f32, up: f32) -> Corner {
    let away = near.squared.sqrt();
    let share = road.share(away / flat, near.half / flat) * near.deep;
    let shoulder = (away - near.half) / (road.road.shoulder * flat).max(1.0e-6);
    let part = if away < near.half { away / near.half } else { 1.0 + shoulder };
    // Leave clearance below a separate road surface. Terrain-only roads retain their grade.
    let clearance = if road.road.surface.is_empty() { 0.0 } else { 0.05 * up };
    Corner { away: part, to: near.level - clearance, share, lift: f32::INFINITY }
}

/// What digs along a line.
struct Course<'a> {
    cuts: &'a [Cut],
    /// How deep it is at each of the cuts, as a share.
    deep: &'a [f32],
    length: f32,
    /// Metres beside it that go along.
    banks: f32,
}

/// For each corner that something along a line reaches, banks included, what is nearest to it of the middle.
fn near(look: &TerrainLook, back: Affine3, flat: f32, course: &Course) -> BTreeMap<(i32, i32), Vec<Near>> {
    const FAR: Near = Near { squared: f32::INFINITY, level: 0.0, half: 0.0, deep: 0.0, within: 0.0 };
    let (cuts, length, cell) = (course.cuts, course.length, look.cell);
    let widest = cuts.iter().map(|cut| cut.half).fold(0.0, f32::max);
    let over = |at: Vec3| Vec2::new(at.x, at.z);
    let mut all: BTreeMap<(i32, i32), Vec<Near>> = BTreeMap::new();
    for (pair, deep) in cuts.windows(2).zip(course.deep.windows(2)) {
        let [from, to] = [0, 1].map(|end| back.transform_point3(pair[end].at));
        // A brook between two rows of corners would leave no bed at all.
        let halves = [0, 1].map(|end| (pair[end].half * flat).max(cell * 0.75));
        let reach = halves[0].max(halves[1]) + course.banks * flat;
        let (start, way) = (over(from), over(to) - over(from));
        let low = ((start.min(over(to)) - reach) / cell).floor().as_ivec2();
        let high = ((start.max(over(to)) + reach) / cell).ceil().as_ivec2() + 1;
        let area = Area::new(low, high).overlap(&look.area);
        if area.is_empty() {
            continue;
        }
        let long = way.length_squared().max(1.0e-9);
        for block in area.squares(BLOCK) {
            let there = all.entry((block.x, block.y)).or_insert_with(|| vec![FAR; CORNERS]);
            let (own, first) = (area.overlap(&of_block(block)), block * BLOCK);
            for z in own.min.y..own.max.y {
                for x in own.min.x..own.max.x {
                    let at = IVec2::new(x, z).as_vec2() * cell;
                    let part = ((at - start).dot(way) / long).clamp(0.0, 1.0);
                    let squared = at.distance_squared(start + way * part);
                    let known = &mut there[((z - first.y) * BLOCK + x - first.x) as usize];
                    if squared < known.squared && squared < reach * reach {
                        let gone = pair[0].gone + (pair[1].gone - pair[0].gone) * part;
                        *known = Near {
                            squared,
                            level: from.y + (to.y - from.y) * part,
                            half: halves[0] + (halves[1] - halves[0]) * part,
                            deep: deep[0] + (deep[1] - deep[0]) * part,
                            within: smooth(gone.min(length - gone) / (widest * 2.0).min(length * 0.5)),
                        };
                    }
                }
            }
        }
    }
    all
}

impl Digger {
    /// The bed at a corner, in metres of the terrain, which has `flat` of them to one of the world along the ground and `up`
    /// of them upwards.
    fn under(&self, near: &Near, flat: f32, up: f32) -> Corner {
        let away = near.squared.sqrt();
        let edge = near.level + (self.rise.max(0.0) + ABOVE) * up;
        // No dam stands in the lake that it flows into, and none around its spring.
        let lift = (self.depth + RAISES) * up * near.within;
        if away < near.half {
            let part = away / near.half;
            let bottom = near.level - self.depth * near.deep * up;
            // Along the bank the water is shallow, so that one sees the ground come up to it.
            let shallow = 1.0 - part * part;
            let to = edge - (edge - bottom) * shallow * shallow.sqrt();
            return Corner { away: part, to, share: 1.0, lift: lift * smooth((part - RIM) / (1.0 - RIM)) };
        }
        let part = (away - near.half) / (self.banks * flat).max(1.0e-6);
        if part >= 1.0 {
            return Corner::LEFT_ALONE;
        }
        Corner { away: 1.0 + part, to: edge, share: 1.0 - smooth(part), lift }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::assets2d::ComponentNames;
    use crate::components3d::{AssetPath, GroundMasks3D, GroundPaint, GroundPart3D, HoleShape3D, Road3D, Terrain3D, TerrainHeights3D, TerrainHole3D, TerrainLayer3D};
    use crate::nature::{Path3D, River3D};
    use crate::physics3d::{Filter, Physics3D};
    use crate::scene::{EntityId, Spatial, Transform3D, World};

    fn folder() -> AssetPath {
        AssetPath::new("terrain/Vale")
    }

    fn at(z: f32) -> Spatial {
        Spatial::D3(Transform3D { position: Vec3::new(0.0, 0.0, z), ..Default::default() })
    }

    /// Level ground 2 m up, with a river from left to right whose surface is 10 cm lower.
    fn vale(river: River3D) -> (World, EntityId) {
        let mut world = World::new();
        let ground = world.spawn("Vale");
        world.add(ground, Terrain3D { heights: folder(), size: Vec2::splat(128.0), ..Terrain3D::default() });
        let brook = world.spawn("Brook");
        world.set_spatial(brook, at(0.0));
        let points = vec![Vec3::new(-40.0, 1.9, 0.0), Vec3::new(40.0, 1.9, 0.0)];
        world.add(brook, Path3D { points, width: 4.0, ..Default::default() });
        world.add(brook, river);
        world.resources.get_or_default::<TerrainHeights3D>().sculpt(&folder(), &level(2.0), None);
        world.fixed_update(1.0 / 60.0);
        (world, brook)
    }

    fn level(height: f32) -> Heights {
        let area = Terrain3D { heights: folder(), size: Vec2::splat(128.0), ..Terrain3D::default() }.area().unwrap();
        let mut heights = Heights::new(0.5);
        heights.write(area, &vec![height; area.count()]);
        heights
    }

    /// What one sees there and what one stands on, which are the same.
    fn ground(world: &World, x: f32, z: f32) -> f32 {
        let seen = world.resources.get::<TerrainHeights3D>().unwrap().get(&folder()).unwrap().height_at(Vec2::new(x, z));
        let physics = world.resources.get::<Physics3D>().unwrap();
        let stands = physics.raycast(Vec3::new(x, 50.0, z), Vec3::NEG_Y, 100.0, Filter::default()).unwrap().point.y;
        assert!((seen - stands).abs() < 2.0e-3, "one sees {seen} and stands on {stands} at {x}, {z}");
        seen
    }

    #[test]
    fn a_hole_has_no_ground_and_leaves_none_behind() {
        let mut world = World::new();
        let ground = world.spawn("Vale");
        world.add(ground, Terrain3D { heights: folder(), size: Vec2::splat(128.0), ..Terrain3D::default() });
        let cellar = world.spawn("Cellar");
        world.set_spatial(cellar, at(10.0));
        world.add(cellar, TerrainHole3D { size: Vec2::new(4.0, 6.0), ..Default::default() });
        world.resources.get_or_default::<TerrainHeights3D>().sculpt(&folder(), &level(2.0), None);
        world.fixed_update(1.0 / 60.0);
        let is_open = |world: &World, x: f32, z: f32| {
            let from = Vec3::new(x, 50.0, z);
            let stands = world.resources.get::<Physics3D>().unwrap().raycast(from, Vec3::NEG_Y, 100.0, Filter::default()).is_none();
            let heights = world.resources.get::<TerrainHeights3D>().unwrap().get(&folder()).unwrap();
            let area = level(0.0).corner(Vec2::splat(64.0));
            let seen = heights.ray(from, Vec3::NEG_Y, 100.0, Area::new(-area, area + 1)).is_none();
            assert_eq!(stands, seen, "at {x}, {z}");
            seen
        };
        for (x, z, open) in [(0.3, 10.2, true), (1.8, 12.8, true), (2.3, 10.2, false), (0.3, 13.3, false), (0.3, -10.2, false)] {
            assert_eq!(is_open(&world, x, z), open, "at {x}, {z}");
        }
        world.get_mut::<TerrainHole3D>(cellar).unwrap().shape = HoleShape3D::Disc;
        world.fixed_update(1.0 / 60.0);
        assert!(is_open(&world, 0.3, 10.2) && !is_open(&world, 1.8, 12.8), "a disc has no corners");
        world.set_spatial(cellar, at(-10.0));
        world.fixed_update(1.0 / 60.0);
        assert!(is_open(&world, 0.3, -10.2) && !is_open(&world, 0.3, 10.2), "it went along");
        world.destroy(cellar);
        world.fixed_update(1.0 / 60.0);
        assert!(!is_open(&world, 0.3, -10.2));
    }

    #[test]
    fn a_river_has_a_bed_that_goes_along_with_it() {
        let (mut world, brook) = vale(River3D { depth: 0.8, ..Default::default() });
        assert!((ground(&world, 0.0, 0.0) - 1.1).abs() < 0.01, "{} in the middle", ground(&world, 0.0, 0.0));
        let across: Vec<f32> = (0..12).map(|half| ground(&world, 3.0, half as f32 * 0.5)).collect();
        assert!(across.windows(2).all(|pair| pair[1] >= pair[0] - 1.0e-4), "it goes up to its bank: {across:?}");
        assert!((ground(&world, 0.0, 2.0) - 1.96).abs() < 0.01, "the bank holds the water");
        let near = 1.9 - ground(&world, 0.0, 1.5);
        assert!((0.05..0.25).contains(&near), "it is shallow at its bank, {near} m");
        assert_eq!(ground(&world, 0.0, 4.5), 2.0, "beyond the bank nothing changes");

        world.set_spatial(brook, at(20.0));
        world.fixed_update(1.0 / 60.0);
        assert_eq!(ground(&world, 0.0, 0.0), 2.0, "nothing stays behind");
        assert!((ground(&world, 0.0, 20.0) - 1.1).abs() < 0.01);

        world.get_mut::<River3D>(brook).unwrap().carves_terrain = false;
        world.fixed_update(1.0 / 60.0);
        assert_eq!(ground(&world, 0.0, 20.0), 2.0);
        world.get_mut::<River3D>(brook).unwrap().carves_terrain = true;
        world.fixed_update(1.0 / 60.0);
        assert!((ground(&world, 0.0, 20.0) - 1.1).abs() < 0.01);
        world.destroy(brook);
        world.fixed_update(1.0 / 60.0);
        assert_eq!(ground(&world, 0.0, 20.0), 2.0);
    }

    /// A valley with a step of 2 m in it, a mask, and a road from left to right over it.
    fn with_a_road(road: Road3D) -> (World, EntityId, AssetPath) {
        let mut world = World::new();
        let mask = AssetPath::new("terrain/Vale.png");
        let ground = world.spawn("Vale");
        world.add(ground, Terrain3D { heights: folder(), mask: mask.clone(), size: Vec2::splat(128.0), ..Terrain3D::default() });
        world.add(ground, TerrainLayer3D::default());
        world.add(ground, TerrainLayer3D { paint: GroundPart3D::Green, ..TerrainLayer3D::default() });
        let entries = ["grass", "earth"].map(|name| (name.to_owned(), "TerrainLayer3D".to_owned())).into();
        world.add(ground, ComponentNames { entries });
        let way = world.spawn("Road");
        world.set_spatial(way, at(0.0));
        world.add(way, Path3D { points: vec![Vec3::new(-50.0, 9.0, 0.0), Vec3::new(50.0, 9.0, 0.0)], width: 4.0, ..Default::default() });
        world.add(way, road);
        let mut heights = level(2.0);
        let area = Terrain3D { heights: folder(), size: Vec2::splat(128.0), ..Terrain3D::default() }.area().unwrap();
        let steps: Vec<f32> = (area.min.y..area.max.y).flat_map(|_| (area.min.x..area.max.x).map(|x| if x < 0 { 2.0 } else { 4.0 })).collect();
        heights.write(area, &steps);
        world.resources.get_or_default::<TerrainHeights3D>().sculpt(&folder(), &heights, None);
        world.resources.get_or_default::<GroundMasks3D>().paint(&mask, &GroundPaint::new([256, 256], Vec2::splat(128.0)), None);
        world.fixed_update(1.0 / 60.0);
        (world, way, mask)
    }

    fn earth(world: &World, mask: &AssetPath, x: f32, z: f32) -> f32 {
        world.resources.get::<GroundMasks3D>().unwrap().get(mask).unwrap().at(Vec2::new(x, z))[GroundPart3D::Green as usize]
    }

    #[test]
    fn terrain_is_five_centimeters_below_the_grade_under_a_road_surface() {
        let (painted, _, _) = with_a_road(Road3D::default());
        let (surface, _, _) = with_a_road(Road3D {
            surface: AssetPath::new("asphalt.material.hor"),
            ..Road3D::default()
        });
        for x in [-20.0, 0.0, 20.0] {
            assert!((ground(&painted, x, 0.0) - ground(&surface, x, 0.0) - 0.05).abs() < 0.001);
            assert_eq!(ground(&painted, x, 6.0), ground(&surface, x, 6.0));
        }
    }

    #[test]
    fn a_road_levels_and_paints_the_ground_and_leaves_nothing_behind() {
        let (mut world, way, mask) = with_a_road(Road3D { terrain_layer: "earth".into(), ..Road3D::default() });
        let along: Vec<f32> = (-40..=40).map(|x| ground(&world, x as f32, 0.0)).collect();
        assert!(along.windows(2).all(|pair| (pair[1] - pair[0]).abs() < 0.2), "it goes up the step slowly: {along:?}");
        assert!((along[0] - 2.0).abs() < 0.05 && (along[80] - 4.0).abs() < 0.05);
        assert!((ground(&world, 2.0, 1.5) - ground(&world, 2.0, -1.5)).abs() < 0.02, "it is level from side to side");
        assert_eq!((ground(&world, -3.0, 6.0), ground(&world, 3.0, 6.0)), (2.0, 4.0), "beside it nothing changes");
        assert!(earth(&world, &mask, 10.0, 0.0) > 0.98 && earth(&world, &mask, 10.0, 6.0) == 0.0);
        let hand = world.resources.get::<GroundMasks3D>().unwrap().painted(&mask).unwrap().at(Vec2::new(10.0, 0.0));
        assert_eq!(hand[GroundPart3D::Green as usize], 0.0, "what is saved doesn't have the road");

        world.set_spatial(way, at(20.0));
        world.fixed_update(1.0 / 60.0);
        assert_eq!((ground(&world, -1.0, 0.0), ground(&world, 1.0, 0.0)), (2.0, 4.0));
        assert!(earth(&world, &mask, 10.0, 20.0) > 0.98 && earth(&world, &mask, 10.0, 0.0) == 0.0, "the paint goes along");
        world.destroy(way);
        world.fixed_update(1.0 / 60.0);
        assert_eq!((ground(&world, -1.0, 20.0), earth(&world, &mask, 10.0, 20.0)), (2.0, 0.0));
    }

    /// The river has the last word where a road goes through it.
    #[test]
    fn a_road_ends_at_the_water() {
        let (mut world, _) = vale(River3D { depth: 0.8, ..Default::default() });
        let before = ground(&world, 0.0, 0.0);
        let way = world.spawn("Road");
        world.set_spatial(way, at(0.0));
        world.add(way, Path3D { points: vec![Vec3::new(0.0, 2.0, -40.0), Vec3::new(0.0, 2.0, 40.0)], width: 4.0, ..Default::default() });
        world.add(way, Road3D::default());
        world.fixed_update(1.0 / 60.0);
        assert!((ground(&world, 0.0, 0.0) - before).abs() < 0.01, "{} in the river", ground(&world, 0.0, 0.0));
        assert!((ground(&world, 0.0, 20.0) - 2.0).abs() < 0.01);
    }

    /// Whoever sculpts changes the land and not the bed in it.
    #[test]
    fn a_bed_stays_where_somebody_sculpts() {
        let (mut world, _) = vale(River3D { depth: 0.8, ..Default::default() });
        world.resources.get_or_default::<TerrainHeights3D>().sculpt(&folder(), &level(5.0), None);
        world.fixed_update(1.0 / 60.0);
        assert!((ground(&world, 0.0, 0.0) - 1.1).abs() < 0.01);
        assert_eq!(ground(&world, 0.0, 6.0), 5.0);
        let slope = ground(&world, 0.0, 3.0);
        assert!((2.5..4.5).contains(&slope), "the bank goes up over its whole width, {slope} in its middle");
    }

    /// Land that is a little too low gets banks, and a valley isn't filled up.
    #[test]
    fn low_ground_is_raised_only_as_far_as_a_bank_goes() {
        let (mut world, _) = vale(River3D { depth: 0.8, ..Default::default() });
        world.resources.get_or_default::<TerrainHeights3D>().sculpt(&folder(), &level(1.5), None);
        world.fixed_update(1.0 / 60.0);
        assert!((ground(&world, 0.0, 2.0) - 1.96).abs() < 0.01, "{}", ground(&world, 0.0, 2.0));
        assert!((ground(&world, 0.0, 0.0) - 1.1).abs() < 0.01);
        world.resources.get_or_default::<TerrainHeights3D>().sculpt(&folder(), &level(-8.0), None);
        world.fixed_update(1.0 / 60.0);
        assert_eq!(ground(&world, 0.0, 0.0), -8.0);
        assert!((ground(&world, 0.0, 2.0) + 8.0 - 1.3).abs() < 0.01, "{}", ground(&world, 0.0, 2.0));
    }

    /// The bank of a brook would dam up the river that it flows into.
    #[test]
    fn a_brook_opens_into_the_river() {
        let (mut world, _) = vale(River3D { depth: 0.8, ..Default::default() });
        let brook = world.spawn("Side");
        world.set_spatial(brook, at(0.0));
        world.add(brook, Path3D { points: vec![Vec3::new(5.0, 2.3, -30.0), Vec3::new(5.0, 1.9, 0.0)], width: 2.0, ..Default::default() });
        world.add(brook, River3D { depth: 0.3, ..Default::default() });
        world.fixed_update(1.0 / 60.0);
        for z in 0..24 {
            let there = ground(&world, 5.0, z as f32 * -0.5);
            assert!(there < 2.0, "{there} in the way at {}", z as f32 * -0.5);
        }
        assert!((ground(&world, 5.0, 0.0) - 1.1).abs() < 0.02, "the deeper bed counts");
    }

    /// A long river costs what lies along it and not the land around it.
    #[test]
    fn only_the_blocks_along_a_river_are_touched() {
        let line = Arc::new(Line::of(&Path3D { points: vec![Vec3::ZERO, Vec3::new(900.0, 0.0, 900.0)], ..Default::default() }, Affine3::IDENTITY).unwrap());
        let look = TerrainLook { path: folder(), cell: 0.5, area: Area::new(IVec2::ZERO, IVec2::splat(2048)), stack: None };
        let beds = Beds::of(&[(look, Affine3::IDENTITY)], (&[Digger { line, depth: 1.0, rise: 0.0, banks: 2.0 }], &[], &[]), &Heights::new(0.5));
        let blocks = beds.layers[1].len();
        assert!((58..64 * 3).contains(&blocks), "{blocks} of {} blocks", 64 * 64);
    }
}
