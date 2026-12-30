//! Things that fall until they lie still, for whoever puts them somewhere and wants to know how they come to rest. Nothing of it
//! belongs to a [`World`](horizon_scene::World).

use std::collections::BTreeMap;

use glam::{Affine3A, Vec3};
use rapier3d::dynamics::{RigidBodyBuilder, RigidBodyHandle};
use rapier3d::geometry::ColliderBuilder;
use rapier3d::math::Vector;
use rapier3d::parry::shape::{SharedShape, TriMeshFlags};

use crate::Ground3D;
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
/// Limits the speed of contact correction when selected objects start in contact or interpenetrate.
const APART: f32 = 1.0;

#[derive(Clone, Copy)]
pub(super) enum Use {
    Editor,
    Rubble,
}

impl Use {
    pub(super) const fn surface(self) -> (f32, f32) {
        match self {
            Self::Editor => (FRICTION, 0.0),
            Self::Rubble => (0.7, 0.05),
        }
    }
}

pub(super) struct Piece {
    pub middle: Vec3,
    pub parts: Vec<ColliderBuilder>,
    pub velocity: Vec3,
    /// The step to begin falling, counted from zero.
    pub release: u32,
}

struct Thing {
    body: RigidBodyHandle,
    middle: Vec3,
    release: u32,
}

/// A few things on the ground of a scene, as they fall.
pub struct Settling {
    sim: Sim,
    /// Each thing with its middle at the beginning. One without a shape has no body.
    things: Vec<Option<Thing>>,
    delayed: BTreeMap<u32, Vec<RigidBodyHandle>>,
    lowest: f32,
    ticks: u32,
    calm: f32,
    gravity: Vec3,
    usage: Use,
}

/// The normal of a thin set of corners, using the most separated directions to tolerate small round-off.
fn flat_plane(points: &[Vec3]) -> Option<(Vec3, f32)> {
    let first = *points.first()?;
    let along = points.iter().map(|point| *point - first)
        .max_by(|a, b| a.length_squared().total_cmp(&b.length_squared()))?;
    let normal = points.iter().map(|point| along.cross(*point - first))
        .max_by(|a, b| a.length_squared().total_cmp(&b.length_squared()))?.try_normalize()?;
    let (low, high) = points.iter().map(|point| point.dot(normal))
        .fold((f32::INFINITY, f32::NEG_INFINITY), |(low, high), height| (low.min(height), high.max(height)));
    (high - low < THIN).then_some((normal, (low + high) * 0.5))
}

/// The hull of some corners around `middle`. Planar hulls get a small thickness in their own direction.
fn hull(corners: &[Vec3], middle: Vec3) -> Option<ColliderBuilder> {
    if !middle.is_finite() || corners.iter().any(|at| !at.is_finite()) {
        return None;
    }
    let (low, high) = corners.iter().fold((Vec3::INFINITY, Vec3::NEG_INFINITY), |(low, high), at| (low.min(*at), high.max(*at)));
    if !(low.is_finite() && high.is_finite()) {
        return None;
    }
    let size = high - low;
    let centered: Vec<Vec3> = corners.iter().map(|at| *at - middle).collect();
    let points: Vec<Vector> = if let Some((normal, plane)) = flat_plane(&centered) {
        centered.iter().flat_map(|point| {
            let on = *point + normal * (plane - point.dot(normal));
            [vector(on + normal * THIN * 0.5), vector(on - normal * THIN * 0.5)]
        }).collect()
    } else {
        centered.into_iter().map(vector).collect()
    };
    let whole = (points.len() >= 4).then(|| SharedShape::convex_hull(&points)).flatten();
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
    /// Each thing is given as the corners of its parts, which stay together. Their corners and the ground are in world space.
    /// Each part falls as its convex hull.
    pub fn new(things: &[Vec<Vec<Vec3>>], ground: &[Ground3D]) -> Result<Self, String> {
        let pieces = things.iter().map(|parts| {
            let count = parts.iter().map(Vec::len).sum::<usize>();
            let middle = parts.iter().flatten().sum::<Vec3>() / count.max(1) as f32;
            let parts: Vec<_> = parts.iter().filter_map(|corners| hull(corners, middle).map(|part| part.friction(FRICTION))).collect();
            (!parts.is_empty()).then_some(Piece { middle, parts, velocity: Vec3::ZERO, release: 0 })
        });
        Self::with_pieces(pieces, ground, GRAVITY, Use::Editor)
    }

    pub(super) fn with_pieces(
        pieces: impl IntoIterator<Item = Option<Piece>>,
        grounds: &[Ground3D],
        gravity: Vec3,
        usage: Use,
    ) -> Result<Self, String> {
        let mut sim = Sim::default();
        sim.params.dt = STEP;
        sim.params.normalized_max_corrective_velocity = APART;
        let editor = matches!(usage, Use::Editor);
        let mut lowest = f32::INFINITY;
        for ground in grounds {
            if ground.indices.is_empty() {
                continue;
            }
            let flags = if editor {
                TriMeshFlags::MERGE_DUPLICATE_VERTICES | TriMeshFlags::FIX_INTERNAL_EDGES
            } else {
                TriMeshFlags::FIX_INTERNAL_EDGES
            };
            let collider = || {
                if ground.positions.iter().any(|point| !point.is_finite()) {
                    return Err("The ground below it has a corner without a finite position.");
                }
                if ground.indices.iter().flatten().any(|at| (*at as usize) >= ground.positions.len()) {
                    return Err("A triangle of the ground below it references a missing corner.");
                }
                let positions = ground.positions.iter().copied().map(vector).collect();
                ColliderBuilder::trimesh_with_flags(positions, ground.indices.clone(), flags)
                    .map_err(|_| "The ground below it has an invalid triangle mesh.")
            };
            let mesh = match collider() {
                Ok(mesh) => mesh,
                Err(why) if editor => return Err(format!("Can't drop the selection. {why}")),
                Err(_) => continue,
            };
            lowest = ground.positions.iter().fold(lowest, |low, at| low.min(at.y));
            let (friction, bounce) = usage.surface();
            sim.colliders.insert(mesh.friction(friction).restitution(bounce));
        }
        let mut delayed = BTreeMap::<u32, Vec<_>>::new();
        let things = pieces.into_iter().map(|piece| {
            let Piece { middle, parts, velocity, release } = piece?;
            if editor && lowest.is_finite() {
                lowest = lowest.min(middle.y);
            }
            let body = RigidBodyBuilder::dynamic()
                .translation(vector(middle))
                .linvel(vector(velocity))
                .angular_damping(if editor { ROLLING } else { 0.0 })
                .ccd_enabled(true)
                .enabled(release == 0);
            let body = sim.bodies.insert(body);
            if release > 0 {
                delayed.entry(release).or_default().push(body);
            }
            for part in parts {
                sim.colliders.insert_with_parent(part, body, &mut sim.bodies);
            }
            Some(Thing { body, middle, release })
        }).collect();
        Ok(Self { sim, things, delayed, lowest, ticks: 0, calm: 0.0, gravity, usage })
    }

    /// Goes on by one sixtieth of a second.
    pub fn step(&mut self) {
        if self.is_over() {
            return;
        }
        let sim = &mut self.sim;
        if let Some(releasing) = self.delayed.remove(&self.ticks) {
            for handle in releasing {
                sim.bodies[handle].set_enabled(true);
            }
        }
        rapier(|| {
            sim.pipeline.step(
                vector(self.gravity),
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
        let editor = matches!(self.usage, Use::Editor);
        let mut still = true;
        for thing in self.things.iter().flatten() {
            let Some(body) = sim.bodies.get_mut(thing.body).filter(|body| body.is_enabled()) else { continue };
            if self.lowest == f32::INFINITY || vec3(body.translation()).y < self.lowest - BELOW {
                body.set_enabled(false);
                continue;
            }
            let speed = vec3(body.linvel()).length();
            still &= if editor {
                body.is_sleeping() || speed.max(vec3(body.angvel()).length()) < STILL
            } else {
                speed < 0.05
            };
        }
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
        let calm = if matches!(self.usage, Use::Editor) { CALM } else { 0.5 };
        self.calm >= calm && self.delayed.is_empty() || self.ticks >= (LONGEST / STEP) as u32
    }

    /// Whether nothing was below a thing, so that it still falls.
    pub fn is_lost(&self, number: usize) -> bool {
        self.things[number].as_ref().is_some_and(|thing| {
            !self.waits_to_fall(thing) && self.sim.bodies.get(thing.body).is_some_and(|body| !body.is_enabled())
        })
    }

    fn waits_to_fall(&self, thing: &Thing) -> bool {
        thing.release > 0 && self.ticks <= thing.release
    }

    /// How each thing has moved in the world since the beginning, in the order they were given.
    pub fn moves(&self) -> Vec<Option<Affine3A>> {
        let moved = |thing: &Option<Thing>| {
            let Some(thing) = thing else {
                return matches!(self.usage, Use::Editor).then_some(Affine3A::IDENTITY);
            };
            if self.waits_to_fall(thing) {
                return Some(Affine3A::IDENTITY);
            }
            let body = self.sim.bodies.get(thing.body).filter(|body| body.is_enabled())?;
            let now = Affine3A::from_rotation_translation(quat(*body.rotation()), vec3(body.translation()));
            let way = now * Affine3A::from_translation(-thing.middle);
            way.is_finite().then_some(way)
        };
        self.things.iter().map(moved).collect()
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
    fn floor(rises: f32) -> [Ground3D; 1] {
        let at = |x: i32, z: i32| Vec3::new(x as f32, x as f32 * rises, z as f32);
        let triangles: Vec<_> = (-10..10).flat_map(|x| (-10..10).flat_map(move |z| {
            [[at(x, z), at(x, z + 1), at(x + 1, z + 1)], [at(x, z), at(x + 1, z + 1), at(x + 1, z)]]
        })).collect();
        [Ground3D::from_triangles(&triangles)]
    }

    fn lowest(corners: &[Vec3], by: Affine3A) -> f32 {
        corners.iter().map(|at| by.transform_point3(*at).y).fold(f32::INFINITY, f32::min)
    }

    #[test]
    fn what_falls_lies_on_a_side_on_the_ground() {
        let tilted = cube(Vec3::new(0.3, 3.0, 0.4), Vec3::ONE, Quat::from_rotation_x(0.5));
        let mut settling = Settling::new(&[vec![tilted.clone()]], &floor(0.0)).unwrap();
        settling.run(|| true);
        let moved = settling.moves()[0].unwrap();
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
        let mut settling = Settling::new(&[vec![below.clone()], vec![above.clone()], table.to_vec()], &floor(0.0)).unwrap();
        settling.run(|| true);
        let moves: Vec<_> = settling.moves().into_iter().map(Option::unwrap).collect();
        assert!(lowest(&below, moves[0]).abs() < 0.03 && (lowest(&above, moves[1]) - 1.0).abs() < 0.05, "{moves:?}");
        assert!(lowest(&table[1], moves[2]).abs() < 0.03 && (lowest(&table[0], moves[2]) - 0.95).abs() < 0.05, "{moves:?}");
    }

    #[test]
    fn it_follows_a_slope_and_a_flat_thing_falls_too() {
        let sheet = vec![Vec3::new(0.0, 2.0, 0.0), Vec3::new(1.0, 2.0, 0.0), Vec3::new(1.0, 2.0, 1.0), Vec3::new(0.0, 2.0, 1.0)];
        let mut settling = Settling::new(&[vec![sheet]], &floor(0.2)).unwrap();
        settling.run(|| true);
        let up = settling.moves()[0].unwrap().transform_vector3(Vec3::Y);
        assert!((up.angle_between(Vec3::Y) - 0.2_f32.atan()).abs() < 0.05, "{up}");
    }

    #[test]
    fn without_a_ground_it_is_lost_and_a_lamp_stays() {
        let mut settling = Settling::new(&[vec![cube(Vec3::Y, Vec3::ONE, Quat::IDENTITY)], vec![]], &[]).unwrap();
        settling.run(|| true);
        assert!(settling.is_lost(0) && !settling.is_lost(1));
        assert_eq!(settling.moves(), [None, Some(Affine3A::IDENTITY)]);
    }

    #[test]
    fn a_sheet_thickens_along_its_normal_and_lies_flat() {
        let turn = Quat::from_rotation_z(std::f32::consts::FRAC_PI_4);
        let sheet = cube(Vec3::Y * 2.0, Vec3::new(1.0, 0.0, 1.0), turn);
        let mut settling = Settling::new(&[vec![sheet.clone()]], &floor(0.0)).unwrap();
        settling.run(|| true);
        let moved = settling.moves()[0].unwrap();
        assert!(moved.transform_vector3(turn * Vec3::Y).dot(Vec3::Y).abs() > 0.995);
        assert!(sheet.iter().all(|at| moved.transform_point3(*at).y.abs() < 0.03), "{moved:?}");
    }

    #[test]
    fn a_small_initial_overlap_does_not_launch_a_box() {
        let centres = [Vec3::new(-0.45, 0.4, 0.0), Vec3::new(0.45, 0.5, 0.0)];
        let things = centres.map(|at| vec![cube(at, Vec3::ONE, Quat::IDENTITY)]);
        let mut settling = Settling::new(&things, &floor(0.0)).unwrap();
        settling.run(|| true);
        for (at, moved) in centres.into_iter().zip(settling.moves()) {
            let to = moved.unwrap().transform_point3(at);
            assert!(to.distance(at) < 0.25 && (to.y - 0.5).abs() < 0.03, "{at:?} moved to {to:?}");
        }
    }

    #[test]
    fn malformed_ground_is_reported_before_drop_begins() {
        let ground = Ground3D { positions: vec![Vec3::NAN, Vec3::X, Vec3::Z], indices: vec![[0, 1, 2]] };
        assert!(Settling::new(&[], &[ground]).is_err());
    }
}
