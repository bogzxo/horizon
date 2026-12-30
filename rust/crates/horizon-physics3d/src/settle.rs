//! Things that fall until they lie still, for whoever puts them somewhere and wants to know how they come to rest. Nothing of it
//! belongs to a [`World`](horizon_scene::World).

use glam::{Affine3A, Vec3};
use rapier3d::dynamics::{RigidBodyBuilder, RigidBodyHandle};
use rapier3d::geometry::ColliderBuilder;
use rapier3d::math::Vector;
use rapier3d::parry::shape::{SharedShape, TriMeshFlags};

use crate::convert::{quat, vec3, vector};
use crate::solver::{Sim, rapier};

/// Seconds in one step.
const STEP: f32 = 1.0 / 60.0;
const GRAVITY: Vec3 = Vec3::new(0.0, -9.81, 0.0);
/// It is over once nothing has moved for so many seconds, and at the latest after so many.
const CALM: f32 = 0.4;
const LONGEST: f32 = 20.0;
/// Metres and radians a second below which something lies still.
const STILL: f32 = 0.03;
/// Metres below everything after which nothing is met any more.
const BELOW: f32 = 5.0;
/// What is thinner than that falls as if it were as thick, in metres.
const THIN: f32 = 0.01;
/// Rough enough that a pile stays one, and what is round stops rolling some time.
const FRICTION: f32 = 0.8;
const ROLLING: f32 = 0.8;

/// A few things on the ground of a scene, as they fall.
pub struct Settling {
    sim: Sim,
    /// Each thing with its middle at the beginning. One without a shape has no body.
    things: Vec<Option<(RigidBodyHandle, Vec3)>>,
    lowest: f32,
    ticks: u32,
    calm: f32,
}

/// The hull of some corners around `middle`, and a box for what is flat.
fn hull(corners: &[Vec3], middle: Vec3) -> Option<ColliderBuilder> {
    let (low, high) = corners.iter().fold((Vec3::INFINITY, Vec3::NEG_INFINITY), |(low, high), at| (low.min(*at), high.max(*at)));
    if !(low.is_finite() && high.is_finite()) {
        return None;
    }
    let size = high - low;
    let points: Vec<Vector> = corners.iter().map(|at| vector(*at - middle)).collect();
    let whole = if points.len() < 4 || size.min_element() < THIN { None } else { SharedShape::convex_hull(&points) };
    Some(whole.map_or_else(
        || {
            let half = size.max(Vec3::splat(THIN)) * 0.5;
            let at = (low + high) * 0.5 - middle;
            ColliderBuilder::cuboid(half.x, half.y, half.z).translation(vector(at))
        },
        ColliderBuilder::new,
    ))
}

impl Settling {
    /// Each thing is given as the corners of its parts, which stay together, and the ground as triangles, all of them in the
    /// world. Each part falls as its convex hull.
    pub fn new(things: &[Vec<Vec<Vec3>>], ground: &[[Vec3; 3]]) -> Self {
        let mut sim = Sim::default();
        sim.params.dt = STEP;
        let corners: Vec<Vector> = ground.iter().flatten().map(|at| vector(*at)).collect();
        let triangles = (0..ground.len() as u32).map(|at| [at * 3, at * 3 + 1, at * 3 + 2]).collect();
        // Edges inside of a floor would stop what slides over it.
        let flags = TriMeshFlags::MERGE_DUPLICATE_VERTICES | TriMeshFlags::FIX_INTERNAL_EDGES;
        if !ground.is_empty()
            && let Ok(mesh) = ColliderBuilder::trimesh_with_flags(corners, triangles, flags)
        {
            sim.colliders.insert(mesh.friction(FRICTION));
        }
        let mut lowest = ground.iter().flatten().map(|at| at.y).fold(f32::INFINITY, f32::min);
        let things = things.iter().map(|parts| {
            let count = parts.iter().map(Vec::len).sum::<usize>();
            let middle = parts.iter().flatten().sum::<Vec3>() / count.max(1) as f32;
            let parts: Vec<_> = parts.iter().filter_map(|corners| hull(corners, middle)).collect();
            if parts.is_empty() {
                return None;
            }
            lowest = lowest.min(middle.y);
            let body = RigidBodyBuilder::dynamic().translation(vector(middle)).angular_damping(ROLLING).ccd_enabled(true);
            let body = sim.bodies.insert(body);
            for part in parts {
                sim.colliders.insert_with_parent(part.friction(FRICTION), body, &mut sim.bodies);
            }
            Some((body, middle))
        });
        let things = things.collect();
        Self { sim, things, lowest, ticks: 0, calm: 0.0 }
    }

    /// Goes on by one sixtieth of a second.
    pub fn step(&mut self) {
        if self.is_over() {
            return;
        }
        let sim = &mut self.sim;
        rapier(|| {
            sim.pipeline.step(
                vector(GRAVITY),
                &sim.params,
                &mut sim.islands,
                &mut sim.broad,
                &mut sim.narrow,
                &mut sim.bodies,
                &mut sim.colliders,
                &mut sim.joints,
                &mut sim.multibodies,
                &mut sim.soft,
                &mut sim.ccd,
                &(),
                &(),
            );
        });
        self.ticks += 1;
        let lies = |number: usize| self.is_lost(number) || self.speed(number) < STILL;
        let still = (0..self.things.len()).all(lies);
        self.calm = if still { self.calm + STEP } else { 0.0 };
    }

    /// Goes on until everything lies still. `goes_on` is asked before each step.
    pub fn run(&mut self, mut goes_on: impl FnMut() -> bool) {
        while !self.is_over() && goes_on() {
            self.step();
        }
    }

    /// Whether everything has come to rest, or it has gone on for 20 seconds.
    pub fn is_over(&self) -> bool {
        self.calm >= CALM || self.ticks as f32 * STEP >= LONGEST
    }

    /// Whether nothing was below a thing, so that it still falls.
    pub fn is_lost(&self, number: usize) -> bool {
        let body = self.things[number].and_then(|(body, _)| self.sim.bodies.get(body));
        body.is_some_and(|body| !(body.translation().y > self.lowest - BELOW))
    }

    fn speed(&self, number: usize) -> f32 {
        let body = self.things[number].and_then(|(body, _)| self.sim.bodies.get(body));
        body.map_or(0.0, |body| if body.is_sleeping() { 0.0 } else { vec3(body.linvel()).length().max(vec3(body.angvel()).length()) })
    }

    /// How each thing has moved in the world since the beginning, in the order they were given.
    pub fn moves(&self) -> Vec<Affine3A> {
        let moved = |thing: &Option<(RigidBodyHandle, Vec3)>| {
            let (body, middle) = (*thing)?;
            let body = self.sim.bodies.get(body)?;
            let now = Affine3A::from_rotation_translation(quat(*body.rotation()), vec3(body.translation()));
            Some(now * Affine3A::from_translation(-middle))
        };
        self.things.iter().map(|thing| moved(thing).unwrap_or(Affine3A::IDENTITY)).collect()
    }
}

#[cfg(test)]
mod tests {
    use glam::Quat;

    use super::*;

    /// The corners of a box around a place.
    fn cube(at: Vec3, size: Vec3, turn: Quat) -> Vec<Vec3> {
        let corner = |n: u32| Vec3::new((n & 1) as f32, (n >> 1 & 1) as f32, (n >> 2) as f32) - 0.5;
        (0..8).map(|n| at + turn * (corner(n) * size)).collect()
    }

    /// A square floor of many triangles, that rises by so much for each metre.
    fn floor(rises: f32) -> Vec<[Vec3; 3]> {
        let at = |x: i32, z: i32| Vec3::new(x as f32, x as f32 * rises, z as f32);
        (-10..10).flat_map(|x| (-10..10).flat_map(move |z| [[at(x, z), at(x, z + 1), at(x + 1, z + 1)], [at(x, z), at(x + 1, z + 1), at(x + 1, z)]])).collect()
    }

    fn lowest(corners: &[Vec3], by: Affine3A) -> f32 {
        corners.iter().map(|at| by.transform_point3(*at).y).fold(f32::INFINITY, f32::min)
    }

    #[test]
    fn what_falls_lies_on_a_side_on_the_ground() {
        let tilted = cube(Vec3::new(0.3, 3.0, 0.4), Vec3::ONE, Quat::from_rotation_x(0.5));
        let mut settling = Settling::new(&[vec![tilted.clone()]], &floor(0.0));
        settling.run(|| true);
        let moved = settling.moves()[0];
        assert!(settling.is_over() && !settling.is_lost(0));
        assert!(lowest(&tilted, moved).abs() < 0.02, "{}", lowest(&tilted, moved));
        let highest = tilted.iter().map(|at| moved.transform_point3(*at).y).fold(0.0, f32::max);
        assert!((highest - 1.0).abs() < 0.03, "it lies on a side and not on an edge: {highest}");
    }

    #[test]
    fn a_pile_lies_on_itself_and_parts_stay_together() {
        let below = cube(Vec3::new(0.0, 1.0, 0.0), Vec3::ONE, Quat::IDENTITY);
        let above = cube(Vec3::new(0.0, 2.5, 0.0), Vec3::ONE, Quat::IDENTITY);
        // A table of a top and a leg that is no box by itself.
        let table = [cube(Vec3::new(5.0, 2.0, 0.0), Vec3::new(2.0, 0.1, 2.0), Quat::IDENTITY), cube(Vec3::new(5.0, 1.5, 0.0), Vec3::new(1.0, 1.0, 1.0), Quat::IDENTITY)];
        let mut settling = Settling::new(&[vec![below.clone()], vec![above.clone()], table.to_vec()], &floor(0.0));
        settling.run(|| true);
        let moves = settling.moves();
        assert!(lowest(&below, moves[0]).abs() < 0.03 && (lowest(&above, moves[1]) - 1.0).abs() < 0.05, "{moves:?}");
        assert!(lowest(&table[1], moves[2]).abs() < 0.03 && (lowest(&table[0], moves[2]) - 0.95).abs() < 0.05, "{moves:?}");
    }

    #[test]
    fn it_follows_a_slope_and_a_flat_thing_falls_too() {
        let sheet = vec![Vec3::new(0.0, 2.0, 0.0), Vec3::new(1.0, 2.0, 0.0), Vec3::new(1.0, 2.0, 1.0), Vec3::new(0.0, 2.0, 1.0)];
        let mut settling = Settling::new(&[vec![sheet]], &floor(0.2));
        settling.run(|| true);
        let up = settling.moves()[0].transform_vector3(Vec3::Y);
        assert!((up.angle_between(Vec3::Y) - 0.2_f32.atan()).abs() < 0.05, "{up}");
    }

    #[test]
    fn without_a_ground_it_is_lost_and_a_lamp_stays() {
        let mut settling = Settling::new(&[vec![cube(Vec3::Y, Vec3::ONE, Quat::IDENTITY)], vec![]], &[]);
        settling.run(|| true);
        assert!(settling.is_lost(0) && !settling.is_lost(1));
        assert_eq!(settling.moves()[1], Affine3A::IDENTITY);
    }
}
