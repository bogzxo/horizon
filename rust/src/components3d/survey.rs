//! The land of a world from above, read at places in rows: how high it is, how steep, what lies on it and where water stands.
//! Maps, tools that look for a place and whoever describes a level ask here.

use glam::{UVec2, Vec2, Vec3};

use super::Terrain3D;
use crate::scene::{EntityId, World};

/// The most places along each side.
const MOST: f32 = 1024.0;

/// One place of a [`Survey3D`].
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Spot3D {
    /// The entity with the [`Terrain3D`].
    pub land: EntityId,
    /// Its height in the world, without what a river digs until that has been dug.
    pub height: f32,
    /// How steep the ground is, in degrees.
    pub slope: f32,
    /// How much there is of the base, red, green and blue, 1 all together. `None` until its mask is read.
    pub shares: Option<[f32; 4]>,
}

/// The land in a rectangle that lies along x and z of the world. Of two terrains above each other the higher one counts.
pub struct Survey3D {
    low: Vec2,
    step: f32,
    size: UVec2,
    spots: Vec<Option<Spot3D>>,
}

impl Survey3D {
    /// Reads the land at every `step` metres between two corners, or all of it without them. Large ones have fewer places, see
    /// [`step`](Self::step). `None` where there is no land.
    pub fn of(world: &World, corners: Option<[Vec2; 2]>, step: f32) -> Option<Self> {
        let mut lands = Vec::new();
        for (id, terrain) in world.query::<Terrain3D>().filter(|(id, _)| world.hierarchy_enabled(*id)) {
            let Some(((area, heights), place)) = terrain.area().zip(Terrain3D::heights_of(world, id)).zip(world.world_matrix(id)) else { continue };
            let back = place.inverse();
            if back.is_finite() {
                let edge = [area.min, area.max - 1].map(|corner| corner.as_vec2() * heights.cell());
                lands.push((id, edge, heights, place, back, Terrain3D::reader(world, id)));
            }
        }
        let around = |(_, [min, max], _, place, ..): &(_, [Vec2; 2], _, glam::Affine3, _, _)| {
            let corners = [*min, Vec2::new(min.x, max.y), *max, Vec2::new(max.x, min.y)];
            corners.map(|at| flat(place.transform_point3(Vec3::new(at.x, 0.0, at.y))))
        };
        let all = lands.iter().flat_map(around);
        let all = all.fold([Vec2::INFINITY, Vec2::NEG_INFINITY], |[low, high], at| [low.min(at), high.max(at)]);
        let [low, high] = corners.map_or(all, |[one, other]| [one.min(other).max(all[0]), one.max(other).min(all[1])]);
        let wide = high - low;
        if !(wide.is_finite() && wide.min_element() > 0.0) {
            return None;
        }
        let step = step.max(wide.max_element() / MOST).max(0.01);
        // Each place is the middle of a square, so that a share of the places is a share of the ground.
        let size = (wide / step).ceil().as_uvec2().max(UVec2::ONE);
        let mut found = Self { low, step, size, spots: Vec::with_capacity((size.x * size.y) as usize) };
        for number in 0..size.x * size.y {
            let at = found.place_of(number as usize);
            let at = Vec3::new(at.x, 0.0, at.y);
            let there = lands.iter().filter_map(|(id, [min, max], heights, place, back, reader)| {
                let own = back.transform_point3(at);
                let flat = Vec2::new(own.x, own.z);
                if flat.cmplt(*min).any() || flat.cmpgt(*max).any() {
                    return None;
                }
                let ground = place.transform_point3(own.with_y(heights.height_at(flat)));
                let up = (back.matrix3.transpose() * heights.normal_at(flat)).normalize_or(Vec3::Y).y.abs();
                let shares = reader.as_ref().and_then(|reader| reader.shares(ground, Some(up)));
                Some(Spot3D { land: *id, height: ground.y, slope: up.min(1.0).acos().to_degrees(), shares })
            });
            let highest = there.max_by(|a, b| a.height.total_cmp(&b.height));
            found.spots.push(highest);
        }
        Some(found)
    }

    /// The corner with the least x and z, and the one with the most.
    pub fn corners(&self) -> [Vec2; 2] {
        [self.low, self.low + self.size.as_vec2() * self.step]
    }

    /// Metres from one place to the next.
    pub fn step(&self) -> f32 {
        self.step
    }

    /// How many places there are along x and z.
    pub fn size(&self) -> UVec2 {
        self.size
    }

    /// The x and z of a place by its number, which goes along x first.
    pub fn place_of(&self, number: usize) -> Vec2 {
        let wide = self.size.x as usize;
        self.low + (Vec2::new((number % wide) as f32, (number / wide) as f32) + 0.5) * self.step
    }

    /// The number of the place that is nearest to an x and z, `None` outside of all.
    pub fn number_of(&self, at: Vec2) -> Option<usize> {
        let own = ((at - self.low) / self.step).floor();
        let is_there = own.cmpge(Vec2::ZERO).all() && own.cmplt(self.size.as_vec2()).all();
        is_there.then(|| own.y as usize * self.size.x as usize + own.x as usize)
    }

    /// All places by their number, `None` for one beside the land.
    pub fn spots(&self) -> &[Option<Spot3D>] {
        &self.spots
    }

    /// The lowest and the highest place.
    pub fn range(&self) -> Option<[Vec3; 2]> {
        let there = || self.spots.iter().enumerate().filter_map(|(number, spot)| Some((number, spot.as_ref()?.height)));
        let place = |(number, height): (usize, f32)| {
            let at = self.place_of(number);
            Vec3::new(at.x, height, at.y)
        };
        let lowest = there().min_by(|a, b| a.1.total_cmp(&b.1)).map(place)?;
        Some([lowest, there().max_by(|a, b| a.1.total_cmp(&b.1)).map(place)?])
    }

    /// Which part of the land is like this, from 0 to 1.
    pub fn share(&self, is_like: impl Fn(&Spot3D) -> bool) -> f32 {
        let there = self.spots.iter().flatten().count().max(1);
        self.spots.iter().flatten().filter(|spot| is_like(spot)).count() as f32 / there as f32
    }

    /// Metres from every place to the nearest one that isn't `free`, or to the edge of the land. 0 for one that isn't free itself.
    pub fn room(&self, free: impl Fn(usize, &Spot3D) -> bool) -> Vec<f32> {
        let [wide, deep] = [self.size.x as usize, self.size.y as usize];
        let is_free = |number: usize| self.spots[number].as_ref().is_some_and(|spot| free(number, spot));
        // The squares of the distances along x, then those along z on top of them.
        let mut squares: Vec<f32> = (0..wide * deep).map(|number| if is_free(number) { f32::INFINITY } else { 0.0 }).collect();
        let mut line = Vec::new();
        for row in 0..deep {
            nearest(&mut squares, row * wide, 1, wide, &mut line);
        }
        for column in 0..wide {
            nearest(&mut squares, column, wide, deep, &mut line);
        }
        squares.into_iter().map(|square| square.sqrt() * self.step).collect()
    }
}

fn flat(at: Vec3) -> Vec2 {
    Vec2::new(at.x, at.z)
}

/// Makes each number of a line the least of all numbers of it plus the square of the way there. Before and after the line is a 0.
/// After Felzenszwalb and Huttenlocher, Distance Transforms of Sampled Functions.
fn nearest(all: &mut [f32], first: usize, by: usize, count: usize, line: &mut Vec<f32>) {
    line.clear();
    line.push(0.0);
    line.extend((0..count).map(|at| all[first + at * by]));
    line.push(0.0);
    // The parabolas that are the lowest somewhere, each with where it begins to be.
    let mut lowest: Vec<(usize, f32)> = Vec::with_capacity(line.len());
    for (at, value) in line.iter().enumerate().filter(|(_, value)| value.is_finite()) {
        let mut begins = f32::NEG_INFINITY;
        while let Some(&(before, from)) = lowest.last() {
            let (own, other) = (value + (at * at) as f32, line[before] + (before * before) as f32);
            begins = (own - other) / (2 * (at - before)) as f32;
            if begins > from {
                break;
            }
            lowest.pop();
            begins = f32::NEG_INFINITY;
        }
        lowest.push((at, begins));
    }
    let mut now = 0;
    for at in 1..=count {
        while lowest.get(now + 1).is_some_and(|(_, from)| *from < at as f32) {
            now += 1;
        }
        let away = lowest[now].0.abs_diff(at) as f32;
        all[first + (at - 1) * by] = line[lowest[now].0] + away * away;
    }
}

#[cfg(test)]
mod tests {
    use glam::IVec2;

    use super::*;
    use crate::components3d::{AssetPath, TerrainHeights3D};
    use crate::scene::{Spatial, Transform3D};
    use crate::terrain::Heights;

    /// 128 m of ground at 10 m that goes up by 45° beyond x = 20.
    fn slope() -> World {
        let mut world = World::new();
        let folder = AssetPath::new("terrain/Slope");
        let terrain = Terrain3D { heights: folder.clone(), size: Vec2::splat(128.0), ..Terrain3D::default() };
        let mut heights = Heights::new(terrain.cell);
        let area = terrain.area().unwrap();
        let all = (area.min.y..area.max.y).flat_map(|z| (area.min.x..area.max.x).map(move |x| IVec2::new(x, z)));
        let all: Vec<f32> = all.map(|corner| (corner.x as f32 * terrain.cell - 20.0).max(0.0)).collect();
        heights.write(area, &all);
        let ground = world.spawn("Slope");
        world.set_spatial(ground, Spatial::D3(Transform3D::at(Vec3::Y * 10.0)));
        world.add(ground, terrain);
        world.resources.get_or_default::<TerrainHeights3D>().sculpt(&folder, &heights, None);
        world
    }

    #[test]
    fn heights_and_slopes_are_those_of_the_ground() {
        let world = slope();
        let survey = Survey3D::of(&world, None, 1.0).unwrap();
        assert_eq!((survey.size(), survey.corners()), (UVec2::splat(128), [Vec2::splat(-64.0), Vec2::splat(64.0)]));
        let steep = survey.share(|spot| spot.slope > 40.0);
        assert!((steep - 44.0 / 128.0).abs() < 0.01, "{steep}");
        let [lowest, highest] = survey.range().unwrap();
        assert!(lowest.y == 10.0 && (highest.y - 53.5).abs() < 0.01 && highest.x == 63.5, "{lowest} {highest}");
        let spot = survey.spots()[survey.number_of(Vec2::new(30.2, 5.0)).unwrap()].unwrap();
        assert!((spot.slope - 45.0).abs() < 0.1 && (spot.height - 20.5).abs() < 0.01, "{spot:?}");
        assert_eq!(spot.shares, Some([1.0, 0.0, 0.0, 0.0]));
        assert!(survey.number_of(Vec2::splat(64.5)).is_none());
        let part = Survey3D::of(&world, Some([Vec2::new(70.0, 4.0), Vec2::new(60.0, -4.0)]), 1.0).unwrap();
        assert_eq!(part.corners(), [Vec2::new(60.0, -4.0), Vec2::new(64.0, 4.0)]);
        assert!(Survey3D::of(&world, Some([Vec2::splat(70.0), Vec2::splat(90.0)]), 1.0).is_none());
        assert!(Survey3D::of(&World::new(), None, 1.0).is_none());
    }

    #[test]
    fn room_is_how_far_the_next_obstacle_is() {
        let survey = Survey3D::of(&slope(), None, 1.0).unwrap();
        let tree = survey.number_of(Vec2::new(0.5, 0.5)).unwrap();
        let room = survey.room(|number, spot| spot.slope < 10.0 && number != tree);
        let at = |x: f32, z: f32| room[survey.number_of(Vec2::new(x, z)).unwrap()];
        assert_eq!((at(0.5, 0.5), at(3.5, 4.5), at(17.5, 0.5), at(-63.5, 9.5)), (0.0, 5.0, 3.0, 1.0));
        // The same by asking every obstacle.
        let blocked: Vec<Vec2> = (0..room.len()).filter(|number| room[*number] == 0.0).map(|number| survey.place_of(number)).collect();
        for number in (0..room.len()).step_by(97) {
            let place = survey.place_of(number);
            let edge = (64.5 - place.abs()).min_element();
            let near = blocked.iter().map(|at| at.distance(place)).fold(edge, f32::min);
            assert!((near - room[number]).abs() < 1e-3, "{place}: {near} and {}", room[number]);
        }
    }
}
