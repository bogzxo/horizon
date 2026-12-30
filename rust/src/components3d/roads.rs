//! Roads along a path: they shape the ground below them and paint it. The files of the terrain know nothing of them, as with the
//! beds of rivers, so a road that moves or goes leaves the old ground behind.

use std::collections::HashMap;
use std::ops::Range;
use std::sync::Arc;

use glam::{Vec2, Vec3};
use horizon_paths::{Crossing, JunctionPlan, RoadEdge, crossings, edge_at, junction_plans, road_edges};
use serde::{Deserialize, Serialize};

use super::{AssetPath, GroundFrame, GroundPart3D, place};
use crate::nature::{Cut, Line, Waters};
use crate::scene::{Component, Context};

/// Metres along a road over which bumps of the ground are smoothed out, as a multiple of its width.
const SMOOTHS: f32 = 1.5;
/// Metres beside a road over which its paint ends, at most.
const FADES: f32 = 0.8;
/// Metres before water at which a road goes back to the ground as it is.
const SHORE: f32 = 2.0;

/// A road along the [`Path3D`](crate::nature::Path3D) of the same entity, as wide as that.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Road3D {
    /// Metres on each side between the road and the ground as it was.
    pub shoulder: f32,
    /// The name of the `TerrainLayer3D` that the road is painted with. Empty for a road that isn't painted.
    pub terrain_layer: String,
    /// Whether terrains are levelled below it.
    pub shapes_terrain: bool,
    /// Whether it is as high as the ground, smoothed out. Otherwise it is as high as the points of its path, for a dam or a cutting.
    pub follows_terrain: bool,
    /// How steep it is at most, in degrees.
    pub slope_limit: f32,
    /// Material for the generated road surface. Empty leaves terrain grading and paint.
    #[serde(default)]
    pub surface: AssetPath,
    /// Length of one surface repeat in meters.
    #[serde(default = "usual_surface_length")]
    pub surface_length: f32,
    /// Material for junctions. Empty uses the road surface material.
    #[serde(default)]
    pub junction_surface: AssetPath,
    /// Junction corner radius in meters.
    #[serde(default = "usual_corner_radius")]
    pub corner_radius: f32,
}

fn usual_surface_length() -> f32 {
    1.0
}

fn usual_corner_radius() -> f32 {
    2.0
}

impl Default for Road3D {
    fn default() -> Self {
        Self {
            shoulder: 1.5,
            terrain_layer: String::new(),
            shapes_terrain: true,
            follows_terrain: true,
            slope_limit: 10.0,
            surface: AssetPath::default(),
            surface_length: usual_surface_length(),
            junction_surface: AssetPath::default(),
            corner_radius: usual_corner_radius(),
        }
    }
}

impl Component for Road3D {
    fn initialize(&mut self, ctx: &mut Context<'_>) {
        place(ctx);
    }
    fn stays_as_it_is(&self) -> bool {
        true
    }
}

/// A road at rest, as far as the ground goes by it. Everything is in metres of the world.
#[derive(Clone, Debug)]
pub(super) struct Grader {
    pub line: Arc<Line>,
    pub road: Road3D,
    /// The surface of the water over or under each of the cuts.
    pub waters: Vec<Option<f32>>,
}

impl PartialEq for Grader {
    fn eq(&self, other: &Self) -> bool {
        (&self.road, &self.waters) == (&other.road, &other.waters) && (Arc::ptr_eq(&self.line, &other.line) || self.line == other.line)
    }
}

impl Grader {
    pub fn new(line: Arc<Line>, road: Road3D, waters: &Waters) -> Self {
        let waters = line.cuts().iter().map(|cut| waters.surface(cut.at)).collect();
        Self { line, road, waters }
    }

    /// The cuts of the road as high as it lies, and how much of it there is at each: 1 on land and 0 in water. `ground` gives the height of
    /// the ground as somebody has sculpted it.
    pub fn laid(&self, ground: impl Fn(Vec3) -> Option<f32>) -> (Vec<Cut>, Vec<f32>) {
        let mut cuts = self.line.cuts().to_vec();
        let heights: Vec<f32> = cuts.iter().map(|cut| ground(cut.at).unwrap_or(cut.at.y)).collect();
        let is_wet = |number: usize| self.waters.get(number).copied().flatten().is_some_and(|level| level > heights[number]);
        let wet: Vec<f32> = (0..cuts.len()).filter(|number| is_wet(*number)).map(|number| cuts[number].gone).collect();
        let dry = |gone: f32| {
            // The nearest place in water before and behind.
            let next = wet.partition_point(|wet| *wet < gone);
            let near = wet[next.saturating_sub(1)..(next + 1).min(wet.len())].iter().map(|wet| (wet - gone).abs()).fold(f32::MAX, f32::min);
            (near / SHORE).min(1.0)
        };
        let shares = cuts.iter().map(|cut| if wet.is_empty() { 1.0 } else { dry(cut.gone) }).collect();
        if self.road.follows_terrain {
            let gone: Vec<f32> = cuts.iter().map(|cut| cut.gone).collect();
            let widest = cuts.iter().map(|cut| cut.half).fold(0.0, f32::max) * 2.0;
            let steep = self.road.slope_limit.clamp(0.1, 80.0).to_radians().tan();
            for (cut, height) in cuts.iter_mut().zip(profile(&gone, &heights, widest * SMOOTHS, steep)) {
                cut.at.y = height;
            }
        }
        (cuts, shares)
    }

    /// How much of the road there is so far from its middle, seen from above, where it is `half` wide on each side.
    pub fn share(&self, away: f32, half: f32) -> f32 {
        fading((away - half) / self.road.shoulder.max(1.0e-3))
    }
}

/// The plan view does not change when a terrain or its road heights change. Beds use this same
/// network for every terrain, and the mesh generator carries the crossings to the graded edges.
pub(super) struct RoadNetwork {
    crossings: Vec<Crossing>,
    warnings: Vec<(usize, String)>,
}

pub(super) fn road_network(roads: &[&Grader]) -> RoadNetwork {
    let mut warnings = Vec::new();
    let edges = roads.iter().enumerate().map(|(index, road)| {
        if road.road.surface.is_empty() { return Vec::new(); }
        if !road.road.surface_length.is_finite() || road.road.surface_length <= 0.0 {
            warnings.push((index, "Road surface needs a positive repeat length".into()));
            return Vec::new();
        }
        road_edges(road.line.cuts()).unwrap_or_else(|why| {
            warnings.push((index, format!("Road surface: {why}")));
            Vec::new()
        })
    }).collect::<Vec<_>>();
    RoadNetwork { crossings: crossings(&edges), warnings }
}

pub(super) struct LaidRoads {
    pub profiles: Vec<(Vec<Cut>, Vec<f32>)>,
    pub edges: Vec<Vec<RoadEdge>>,
    pub junctions: Vec<JunctionPlan>,
    pub warnings: Vec<(usize, String)>,
    pub shallow: Vec<usize>,
}

/// Grade the roads together so terrain and generated surfaces use the same junction height.
pub(super) fn laid_roads(
    roads: &[&Grader],
    network: &RoadNetwork,
    ground: impl Fn(Vec3) -> Option<f32>,
    meshes: bool,
) -> LaidRoads {
    let mut profiles: Vec<_> = roads.iter().map(|road| road.laid(&ground)).collect();
    for ((cuts, _), road) in profiles.iter_mut().zip(roads) {
        if !road.road.surface.is_empty() && road.line.is_closed()
            && let Some(last) = cuts.last()
            && cuts[0].at.y != last.at.y
        {
            // The two cuts at the seam are the same place. Keep the slope limit as they meet.
            let (length, seam) = (last.gone, (cuts[0].at.y + last.at.y) * 0.5);
            let steep = road.road.slope_limit.clamp(0.1, 80.0).to_radians().tan();
            for cut in cuts {
                let rise = cut.gone.min(length - cut.gone) * steep;
                cut.at.y = cut.at.y.clamp(seam - rise, seam + rise);
            }
        }
    }
    let mut warnings = network.warnings.clone();
    let read_edges = |profiles: &[(Vec<Cut>, Vec<f32>)], warnings: &mut Vec<(usize, String)>| {
        profiles.iter().zip(roads).enumerate().map(|(index, ((cuts, _), road))| {
            if road.road.surface.is_empty() || network.warnings.iter().any(|(road, _)| *road == index) {
                return Vec::new();
            }
            road_edges(cuts).unwrap_or_else(|why| {
                warnings.push((index, format!("Road surface: {why}")));
                Vec::new()
            })
        }).collect::<Vec<_>>()
    };
    let edges = read_edges(&profiles, &mut warnings);
    let carry = |edges: &[Vec<RoadEdge>]| {
        network.crossings.iter().cloned().filter_map(|mut crossing| {
            for mouth in &mut crossing.mouths {
                let road = &edges[mouth.road];
                let a = road.get(mouth.segment)?;
                let b = road.get(mouth.segment + 1)?;
                mouth.distance = a.distance + (b.distance - a.distance) * mouth.fraction;
            }
            Some(crossing)
        }).collect::<Vec<_>>()
    };
    let radii = roads.iter().map(|road| road.road.corner_radius).collect::<Vec<_>>();
    let mark = carry(&edges);
    let junctions = junction_plans(&mark, &edges, &radii);
    let mut ramps: Vec<_> = roads.iter().map(|_| Vec::new()).collect();
    for junction in &junctions {
        let wide = &edges[junction.winner];
        let (station, _) = wide.iter().enumerate().min_by(|(_, a), (_, b)| {
            let distance = |edge: &RoadEdge| {
                let middle = (edge.left + edge.right) * 0.5;
                Vec2::new(middle.x, middle.z).distance_squared(junction.at)
            };
            distance(a).total_cmp(&distance(b))
        }).unwrap();
        let level = profiles[junction.winner].0[station].at.y;
        // A split range at a closed seam still belongs to one junction and shares one fade.
        for mouths in junction.ranges.chunk_by(|a, b| a.0 == b.0) {
            let road = mouths[0].0;
            let width = mouths.iter().map(|(_, range)| {
                let edge = edge_at(&edges[road], (range.start + range.end) * 0.5);
                (edge.right - edge.left).length()
            }).fold(1.0_f32, f32::max);
            let ranges = mouths.iter().map(|(_, range)| range.clone()).collect();
            ramps[road].push(JunctionRamp { ranges, fade: width * 2.0, level });
        }
    }
    let mut regrade = false;
    for (((profile, edges), ramps), road) in profiles.iter_mut().zip(&edges).zip(&ramps).zip(roads) {
        if ramps.is_empty() {
            continue;
        }
        let level = ramps[0].level;
        if ramps.iter().all(|ramp| ramp.level == level) && profile.0.iter().all(|cut| cut.at.y == level) {
            continue;
        }
        let circumference = road.line.is_closed().then(|| edges.last().map_or(0.0, |edge| edge.distance));
        for (cut, edge) in profile.0.iter_mut().zip(edges) {
            let height = blend_ramps(cut.at.y, edge.distance, circumference, ramps);
            regrade |= height != cut.at.y;
            cut.at.y = height;
        }
    }
    let (edges, junctions) = if !meshes {
        (Vec::new(), Vec::new())
    } else if regrade {
        let edges = read_edges(&profiles, &mut warnings);
        let junctions = junction_plans(&carry(&edges), &edges, &radii);
        (edges, junctions)
    } else {
        (edges, junctions)
    };
    let shallow = mark.into_iter().filter(|crossing| crossing.angle() < 20.0_f32.to_radians())
        .flat_map(|crossing| crossing.mouths.map(|mouth| mouth.road)).collect();
    LaidRoads { profiles, edges, junctions, warnings, shallow }
}

struct JunctionRamp {
    ranges: Vec<Range<f32>>,
    fade: f32,
    level: f32,
}

impl JunctionRamp {
    fn share(&self, station: f32, circumference: Option<f32>) -> f32 {
        let outside = |range: &Range<f32>, station: f32| (range.start - station).max(station - range.end).max(0.0);
        let distance = self.ranges.iter().map(|range| match circumference {
            Some(length) => {
                let station = if station == length { 0.0 } else { station };
                outside(range, station).min(outside(range, station - length)).min(outside(range, station + length))
            }
            None => outside(range, station),
        }).fold(f32::INFINITY, f32::min);
        fading(distance / self.fade)
    }
}

fn blend_ramps(grade: f32, station: f32, circumference: Option<f32>, ramps: &[JunctionRamp]) -> f32 {
    let (mut base, mut weight, mut change) = (1.0, 0.0, 0.0);
    for ramp in ramps {
        let share = ramp.share(station, circumference);
        if share >= 1.0 {
            return ramp.level;
        }
        let remainder = 1.0 - share;
        base *= remainder;
        // These are the weights for exactly one ramp to apply, divided by their shared base.
        let contribution = share / remainder;
        weight += contribution;
        change += contribution * (ramp.level - grade);
    }
    if weight > 0.0 { grade + (1.0 - base) * change / weight } else { grade }
}

/// A road over the mask of a terrain.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Strip {
    pub frame: GroundFrame,
    /// Metres that the mask covers.
    pub size: Vec2,
    pub layer: GroundPart3D,
    /// Metres over which it ends at its sides.
    pub fades: f32,
    /// The middle of the road in metres of the mask, half its width and how much of it there is.
    pub spots: Vec<(Vec2, f32, f32)>,
}

/// A pixel of a mask that lies under a road.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Covered {
    pub pixel: u32,
    pub layer: GroundPart3D,
    pub share: f32,
}

impl Strip {
    pub fn new(road: &Grader, layer: GroundPart3D, frame: GroundFrame, size: Vec2, ground: impl Fn(Vec3) -> Option<f32>) -> Self {
        let (cuts, shares) = road.laid(ground);
        let spots = cuts.iter().zip(shares).map(|(cut, share)| (frame.place(cut.at), cut.half, share)).collect();
        Self { frame, size, layer, fades: road.road.shoulder.clamp(0.1, FADES), spots }
    }

    /// What they cover of a mask with so many pixels, in the order of its pixels. The later ones lie over the others.
    pub fn cover(strips: &[Self], pixels: [u32; 2]) -> Vec<Covered> {
        let side = Vec2::new(pixels[0] as f32, pixels[1] as f32);
        let mut all = Vec::new();
        for strip in strips.iter().filter(|_| pixels[0] > 0 && pixels[1] > 0) {
            // Where the pixel is nearest to the middle: how far that is, squared, and how much of the road is there.
            let mut near: HashMap<u32, (f32, f32)> = HashMap::new();
            let metres = strip.size / side;
            for pair in strip.spots.windows(2) {
                let ((from, wide, much), (to, wide_then, much_then)) = (pair[0], pair[1]);
                let reach = wide.max(wide_then) + strip.fades;
                let pixel = |at: Vec2| (at / strip.size + 0.5) * side;
                let (low, high) = (pixel(from.min(to) - reach), pixel(from.max(to) + reach));
                if !(low.is_finite() && high.is_finite()) {
                    continue;
                }
                let way = to - from;
                for y in low.y.max(0.0) as u32..(high.y.ceil().max(0.0) as u32).min(pixels[1]) {
                    for x in low.x.max(0.0) as u32..(high.x.ceil().max(0.0) as u32).min(pixels[0]) {
                        let at = (Vec2::new(x as f32, y as f32) + 0.5) * metres - strip.size * 0.5;
                        let part = ((at - from).dot(way) / way.length_squared().max(1.0e-9)).clamp(0.0, 1.0);
                        let squared = at.distance_squared(from + way * part);
                        if squared > reach * reach {
                            continue;
                        }
                        let one = near.entry(y * pixels[0] + x).or_insert((f32::INFINITY, 0.0));
                        if squared < one.0 {
                            let edge = (squared.sqrt() - (wide + (wide_then - wide) * part)) / strip.fades;
                            *one = (squared, (much + (much_then - much) * part) * fading(edge));
                        }
                    }
                }
            }
            let layer = strip.layer;
            all.extend(near.into_iter().filter(|(_, (_, share))| *share > 0.0).map(|(pixel, (_, share))| Covered { pixel, layer, share }));
        }
        // Whoever comes later stays behind the earlier ones of the same pixel.
        all.sort_by_key(|one| one.pixel);
        all
    }
}

/// From 1 to 0 over a way from 0 to 1, without a corner at its ends.
fn fading(part: f32) -> f32 {
    let part = part.clamp(0.0, 1.0);
    1.0 - part * part * (3.0 - 2.0 * part)
}

/// Heights along a way without the bumps of the ground, and nowhere steeper than `steep`, in metres up for one along.
fn profile(gone: &[f32], heights: &[f32], smooths: f32, steep: f32) -> Vec<f32> {
    let count = gone.len();
    let mut smooth = heights.to_vec();
    if heights.windows(2).all(|pair| pair[0] == pair[1]) {
        return smooth;
    }
    let mut sums = Vec::with_capacity(count + 1);
    // Both limits of a window move forward, even as it narrows toward the end of the road.
    for _ in 0..3 {
        sums.clear();
        sums.push(0.0_f64);
        for &height in &smooth {
            sums.push(sums.last().unwrap() + f64::from(height));
        }
        let (mut from, mut to) = (0, 0);
        for (height, &at) in smooth.iter_mut().zip(gone) {
            let reach = smooths.min(at - gone[0]).min(gone[count - 1] - at) + 1e-3;
            while gone[from] < at - reach {
                from += 1;
            }
            while to < count && gone[to] <= at + reach {
                to += 1;
            }
            *height = ((sums[to] - sums[from]) / (to - from) as f64) as f32;
        }
    }
    // The highest way below the ground that isn't too steep, and the lowest above it. Halfway between them as much is cut as filled.
    let limited = |sign: f32| {
        let mut way: Vec<f32> = smooth.iter().map(|height| height * sign).collect();
        for number in 1..count {
            way[number] = way[number].min(way[number - 1] + steep * (gone[number] - gone[number - 1]));
        }
        for number in (1..count).rev() {
            way[number - 1] = way[number - 1].min(way[number] + steep * (gone[number] - gone[number - 1]));
        }
        way
    };
    limited(1.0).into_iter().zip(limited(-1.0)).map(|(below, above)| (below - above) * 0.5).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn grader(points: Vec<Vec3>, width: f32, closed: bool) -> Grader {
        let path = crate::nature::Path3D {
            points,
            width,
            closed,
            corners: crate::nature::PathCorners3D::Sharp,
            ..Default::default()
        };
        let line = Arc::new(Line::of(&path, glam::Affine3::IDENTITY).unwrap());
        Grader::new(line, Road3D { surface: AssetPath::new("asphalt.material.hor"), ..Default::default() }, &Waters::default())
    }

    #[test]
    fn two_near_junctions_on_a_slope_have_one_continuous_grade_between_them() {
        let run = grader(vec![Vec3::ZERO, Vec3::X * 60.0], 8.0, false);
        let [a, b] = [20.0, 40.0].map(|x| grader(vec![Vec3::new(x, 0.0, -20.0), Vec3::new(x, 0.0, 20.0)], 6.0, false));
        let roads = [&run, &a, &b];
        let network = road_network(&roads);
        let laid = laid_roads(&roads, &network, |at| Some(at.x * 0.1), true);
        assert_eq!(laid.junctions.len(), 2);
        let steepest = laid.profiles[0].0.windows(2)
            .map(|pair| (pair[1].at.y - pair[0].at.y).abs() / (pair[1].gone - pair[0].gone))
            .fold(0.0, f32::max);
        assert!(steepest < 0.55, "the grade jumped by {steepest:.2} m per metre");
    }

    #[test]
    fn a_junction_on_level_ground_does_not_raise_the_road_twice() {
        let main = grader(vec![-Vec3::X * 20.0, Vec3::X * 20.0], 6.0, false);
        let side = grader(vec![-Vec3::Z * 20.0, Vec3::Z * 20.0], 4.0, false);
        let roads = [&main, &side];
        let laid = laid_roads(&roads, &road_network(&roads), |_| Some(2.0), true);
        assert_eq!(laid.junctions.len(), 1);
        assert!(laid.profiles.iter().flat_map(|(cuts, _)| cuts).all(|cut| cut.at.y == 2.0));
        let surface = 2.0 + horizon_paths::SURFACE_RISE;
        assert!(laid.edges.iter().flatten().all(|edge| edge.left.y == surface && edge.right.y == surface));
    }

    #[test]
    fn the_fade_from_a_junction_reaches_both_cuts_at_a_closed_seam() {
        let ring = grader(vec![Vec3::ZERO, Vec3::X * 35.0, Vec3::new(35.0, 0.0, 20.0), Vec3::Z * 20.0], 5.0, true);
        let side = grader(vec![Vec3::new(9.0, 0.0, -15.0), Vec3::new(9.0, 0.0, 11.0)], 4.0, false);
        let roads = [&ring, &side];
        let network = road_network(&roads);
        let laid = laid_roads(&roads, &network, |at| Some(at.x * 0.1 + at.z * 0.03), true);
        assert_eq!(laid.junctions.len(), 1);
        let cuts = &laid.profiles[0].0;
        assert!(cuts[0].at.y > 0.05, "the junction should lift the seam");
        assert_eq!(cuts[0].at.y, cuts.last().unwrap().at.y);
        assert_eq!(laid.edges[0][0].left, laid.edges[0].last().unwrap().left);
    }

    #[test]
    fn a_road_has_no_bumps_and_is_never_too_steep() {
        let gone: Vec<f32> = (0..=100).map(|metre| metre as f32).collect();
        let bumpy: Vec<f32> = gone.iter().map(|at| (at * 2.0).sin() * 0.3).collect();
        let smooth = profile(&gone, &bumpy, 6.0, 0.2);
        assert!(smooth[10..90].iter().all(|height| height.abs() < 0.06), "{smooth:?}");
        assert_eq!((smooth[0], smooth[100]), (bumpy[0], bumpy[100]), "it ends on the ground");

        let cliff: Vec<f32> = gone.iter().map(|at| if *at < 50.0 { 0.0 } else { 10.0 }).collect();
        let road = profile(&gone, &cliff, 6.0, 0.2);
        assert!(road.windows(2).all(|pair| (pair[1] - pair[0]).abs() <= 0.2 + 1.0e-4), "{road:?}");
        assert!(road[50] > 4.0 && road[50] < 6.0, "as much is cut as filled, {}", road[50]);
        assert!((road[0] - 0.0).abs() < 1.0e-3 && (road[100] - 10.0).abs() < 1.0e-3);
    }
}
