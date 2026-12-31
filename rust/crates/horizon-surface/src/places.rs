//! Places for plants all over a surface. They are worked out from the mesh alone, and which of them have a plant is decided afterwards
//! by what grows there. So a stroke of a brush adds plants and takes them away, and leaves all others where they stand.

use glam::{IVec3, Quat, Vec3};

use crate::cells::{NEIGHBORS_WITH_SELF, area, triangles};
use crate::chance::Chance;
use crate::hash::{GridBuildHasher, GridMap};

/// The most places on one model.
pub const MOST: usize = 200_000;
/// Proposals per square of the spacing in the first pass, and in the gaps it leaves.
const TRIES: f32 = 3.0;
const REFILL: f32 = 9.0;

/// How places are found.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Sowing {
    /// Metres from one plant to the next.
    pub spacing: f32,
    /// How much smaller or larger than usual some of them are, from 0 to 1.
    pub scale_spread: f32,
    /// How far they turn from the surface towards the light, from 0 to 1.
    pub rises: f32,
    /// Up, 1 long, in the space of the model.
    pub up: Vec3,
    pub seed: u32,
}

impl Default for Sowing {
    fn default() -> Self {
        Self { spacing: 0.15, scale_spread: 0.3, rises: 0.3, up: Vec3::Y, seed: 0 }
    }
}

/// Where a plant can stand.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Place {
    pub at: Vec3,
    /// Of the surface.
    pub normal: Vec3,
    /// Turns the up of a plant away from the surface, and each of them another way around.
    pub rotation: Quat,
    pub scale: f32,
    /// From 0 to 1. A plant stands here where more than that grows.
    pub need: f32,
}

/// Places on a mesh that are at least `spacing` apart, on all of its sides. The same mesh and seed give the same ones.
#[must_use]
pub fn places(points: &[Vec3], faces: &[[u32; 3]], sowing: &Sowing) -> Vec<Place> {
    let whole: f32 = triangles(points, faces).map(|(_, corners)| area(corners)).sum();
    let spacing = sowing.spacing.max(0.01).max((whole / MOST as f32).sqrt());
    let square = spacing * spacing;
    let inv_spacing = 1.0 / spacing;
    let estimated = ((whole / square).min(MOST as f32)) as usize;
    let mut tried = Vec::with_capacity(((whole / square) * TRIES) as usize);
    for (number, corners) in triangles(points, faces) {
        proposals(corners, area(corners) / square * TRIES, Chance::of(sowing.seed, 0, number as u32), |item, at, normal, priority| {
            tried.push((priority, number, item, at, normal));
        });
    }
    // Give the first proposals a shared order across all triangles.
    tried.sort_by(|a, b| a.0.total_cmp(&b.0).then((a.1, a.2).cmp(&(b.1, b.2))));
    let mut taken: GridMap<Vec<usize>> = GridMap::with_capacity_and_hasher(estimated, GridBuildHasher);
    let mut places: Vec<Place> = Vec::with_capacity(estimated);
    let mut plant = |number: usize, item: u32, at: Vec3, normal: Vec3, stream| {
        let cell = (at * inv_spacing).floor().as_ivec3();
        // Those on the other side of a thin wall don't stand in the way.
        let is_near = |other: &usize| places[*other].at.distance_squared(at) < square && places[*other].normal.dot(normal) > -0.5;
        if NEIGHBORS_WITH_SELF.iter().any(|beside| taken.get(&(cell + *beside)).is_some_and(|others| others.iter().any(is_near))) {
            return;
        }
        let mut chance = Chance::of(sowing.seed, stream, (number as u32).wrapping_mul(0x9e37_79b1).wrapping_add(item));
        let away = normal.lerp(sowing.up, sowing.rises.clamp(0.0, 1.0) * 0.7).normalize_or(normal);
        let turned = Quat::from_rotation_y(chance.between(0.0, std::f32::consts::TAU));
        let spread = sowing.scale_spread.clamp(0.0, 1.0);
        taken.entry(cell).or_default().push(places.len());
        places.push(Place {
            at,
            normal,
            rotation: Quat::from_rotation_arc(Vec3::Y, away) * turned,
            scale: chance.between(1.0 - spread * 0.5, 1.0 + spread * 0.5),
            need: chance.share(),
        });
    };
    for (_, number, item, at, normal) in tried {
        plant(number, item, at, normal, 1);
    }
    // Fill gaps without moving any plant from the first pass or keeping a second list of proposals.
    for (number, corners) in triangles(points, faces) {
        proposals(corners, area(corners) / square * REFILL, Chance::of(sowing.seed, 3, number as u32), |item, at, normal, _| {
            plant(number, item, at, normal, 4);
        });
    }
    places
}

fn proposals(corners: [Vec3; 3], count: f32, mut chance: Chance, mut each: impl FnMut(u32, Vec3, Vec3, f32)) {
    // A triangle that is too small for one has one now and then.
    let count = count as u32 + u32::from(chance.share() < count.fract());
    let [a, b, c] = corners;
    let (ab, ac) = (b - a, c - a);
    let normal = ab.cross(ac).normalize_or_zero();
    for item in 0..count {
        let (u, v) = (chance.share(), chance.share());
        let (u, v) = if u + v > 1.0 { (1.0 - u, 1.0 - v) } else { (u, v) };
        each(item, a + ab * u + ac * v, normal, chance.share());
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cells::tests::block;
    use std::time::Instant;

    fn gap(places: &[Place], size: Vec3, step: f32) -> f32 {
        let mut worst = 0.0f32;
        for axis in 0..3 {
            let (u, v) = ((axis + 1) % 3, (axis + 2) % 3);
            for upper in [false, true] {
                for y in 0..=(size[v] / step).round() as u32 {
                    for x in 0..=(size[u] / step).round() as u32 {
                        let mut at = Vec3::ZERO;
                        at[axis] = if upper { size[axis] } else { 0.0 };
                        at[u] = x as f32 * step;
                        at[v] = y as f32 * step;
                        let nearest = places.iter().map(|plant| plant.at.distance_squared(at)).fold(f32::INFINITY, f32::min);
                        worst = worst.max(nearest);
                    }
                }
            }
        }
        worst.sqrt()
    }

    #[test]
    fn plants_stand_on_all_sides_and_apart() {
        let size = Vec3::new(3.0, 2.0, 1.0);
        let (points, faces) = block(Vec3::ZERO, size);
        let sowing = Sowing { spacing: 0.2, ..Default::default() };
        let all = places(&points, &faces, &sowing);
        let gap = gap(&all, size, sowing.spacing * 0.5);
        println!("{} plants, largest sampled gap across all faces {gap:.3} m", all.len());
        assert_eq!(all, places(&points, &faces, &sowing));
        // 22 square metres. No arrangement has more than 1.16 to a square of the spacing.
        assert!((300..640).contains(&all.len()), "{}", all.len());
        assert!(gap <= sowing.spacing * 1.5, "{gap:.3} m");
        for way in [Vec3::X, Vec3::NEG_X, Vec3::Y, Vec3::NEG_Y, Vec3::Z, Vec3::NEG_Z] {
            assert!(all.iter().filter(|place| place.normal.dot(way) > 0.99).count() > 15, "{way}");
        }
        for (number, place) in all.iter().enumerate() {
            let grows = place.rotation * Vec3::Y;
            assert!(place.rotation.is_normalized() && (place.normal.y < -0.5 || grows.dot(place.normal) > 0.5), "{place:?}");
            assert!(all[number + 1..].iter().all(|other| other.at.distance(place.at) >= 0.2 || other.normal.dot(place.normal) <= -0.5));
        }
    }

    #[test]
    fn small_triangles_have_as_many_as_large_ones() {
        let flat = |parts: u32| {
            let side = parts + 1;
            let points: Vec<_> = (0..side * side).map(|at| Vec3::new((at % side) as f32, 0.0, (at / side) as f32) * 4.0 / parts as f32).collect();
            let faces: Vec<_> = (0..parts * parts)
                .flat_map(|at| {
                    let corner = at / parts * side + at % parts;
                    [[corner, corner + side, corner + 1], [corner + 1, corner + side, corner + side + 1]]
                })
                .collect();
            places(&points, &faces, &Sowing { spacing: 0.2, ..Default::default() }).len() as f32
        };
        let (large, small) = (flat(1), flat(100));
        assert!((large / small - 1.0).abs() < 0.12, "{large} and {small}");
    }

    #[test]
    fn a_large_model_has_no_more_than_there_is_room_for() {
        let (points, faces) = block(Vec3::ZERO, Vec3::splat(60.0));
        let start = Instant::now();
        let count = places(&points, &faces, &Sowing { spacing: 0.02, ..Default::default() }).len();
        println!("{count} plants on the large model in {:.3} s", start.elapsed().as_secs_f64());
        assert!(count > MOST / 2 && count <= MOST * 6 / 5, "{count}");
    }
}
