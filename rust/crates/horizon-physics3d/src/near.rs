//! What is around a character. It is looked up once in a step, and then all sweeps, rays and contacts of that step ask
//! the same short list, instead of searching the whole world each time.
//!
//! Boxes, balls and other characters have a sweep of their own, see [`Round`]. For all the rest a sweep takes a
//! microsecond, and nearly every one of them misses. So each of those comes with planes that part it from the character.
//! As long as the character doesn't move far enough to reach the plane, it can't reach the collider, and nothing has to
//! be computed. The answers are those of [`QueryPipeline::cast_shape`].

use horizon_scene::EntityId;
use rapier3d::geometry::{Aabb, ColliderHandle, Ray, RayIntersection};
use rapier3d::math::{Pose, Vector};
use rapier3d::parry::bounding_volume::BoundingVolume;
use rapier3d::parry::query::details::closest_points_segment_segment;
use rapier3d::parry::query::{
    ClosestPoints, Contact, DefaultQueryDispatcher, QueryDispatcher, RayCast, ShapeCastHit, ShapeCastOptions,
};
use rapier3d::parry::shape::{Capsule, Shape};
use rapier3d::pipeline::QueryPipeline;

use crate::round::Round;
use crate::solver::{Sim, rapier};

/// How much nearer than its plane something may be. It covers what a sweep and a plane are off by rounding.
const SLACK: f32 = 4.0e-4;

/// Has the character on its side: `normal · position - offset` is the gap that is left.
#[derive(Clone, Copy)]
struct Plane {
    normal: Vector,
    offset: f32,
}

pub struct Thing {
    pub handle: ColliderHandle,
    pub owner: Option<EntityId>,
    bounds: Aabb,
    round: Option<Round>,
    /// Whether a plane can part it from something else.
    convex: bool,
    /// The one between the nearest points, and the one of the last hit.
    planes: [Option<Plane>; 2],
    probed: bool,
    /// No hit of the sweep that is looked for now is nearer than this.
    least: f32,
}

/// The colliders around one character.
#[derive(Default)]
pub struct Near {
    pub things: Vec<Thing>,
    covered: Option<Aabb>,
}

/// A capsule that stands upright around its position.
fn half(capsule: &Capsule) -> f32 {
    capsule.segment.b.y.abs()
}

/// Where a collider is, and its shape. One that is alone in a list is taken out of it.
fn shape_of(sim: &Sim, handle: ColliderHandle) -> Option<(Pose, &dyn Shape)> {
    let collider = sim.colliders.get(handle)?;
    match collider.shape().as_compound().map(|list| list.shapes()) {
        Some([(at, shape)]) => Some((*collider.position() * *at, &**shape)),
        _ => Some((*collider.position(), collider.shape())),
    }
}

impl Thing {
    /// The plane with this normal that touches the collider, seen from the middle of `core`.
    fn plane(&self, sim: &Sim, core: &Capsule, normal: Vector) -> Option<Plane> {
        let (at, shape) = shape_of(sim, self.handle)?;
        let furthest = at * shape.as_support_map()?.local_support_point(at.rotation.inverse() * normal);
        Some(Plane { normal, offset: normal.dot(furthest) + half(core) * normal.y.abs() + core.radius })
    }

    /// Finds the plane between the nearest points of the collider and of `core`, which is at `from`.
    fn probe(&mut self, sim: &Sim, core: &Capsule, from: Vector) {
        self.probed = true;
        let Some((at, shape)) = shape_of(sim, self.handle).filter(|_| self.convex) else {
            return;
        };
        let between = at.inv_mul(&Pose::from_translation(from));
        let segment = &core.segment;
        let nearest = match shape.as_capsule() {
            Some(capsule) => closest_points_segment_segment(&between, &capsule.segment, segment, f32::MAX),
            None => match DefaultQueryDispatcher.closest_points(&between, shape, segment, f32::MAX) {
                Ok(nearest) => nearest,
                Err(_) => return,
            },
        };
        let ClosestPoints::WithinMargin(a, b) = nearest else {
            return;
        };
        if let Some(normal) = (at.rotation * (between * b - a)).try_normalize() {
            self.planes[0] = self.plane(sim, core, normal);
        }
    }

    /// The least way after which `core` can touch it, from `from` on along `way`, and `f32::MAX` for never.
    fn after(&self, from: Vector, way: Vector, skin: f32) -> f32 {
        let mut least = 0.0f32;
        for plane in self.planes.iter().flatten() {
            let gap = plane.normal.dot(from) - plane.offset - skin - SLACK;
            let speed = -plane.normal.dot(way);
            if gap > 0.0 {
                least = least.max(if speed > 0.0 { gap / speed } else { f32::MAX });
            }
        }
        least
    }

    /// Whether a plane lies between it and `core` at `from`.
    pub fn apart(&self, from: Vector) -> bool {
        self.planes.iter().flatten().any(|plane| plane.normal.dot(from) - plane.offset > SLACK)
    }
}

impl Near {
    pub fn forget(&mut self) {
        self.covered = None;
    }

    /// Makes sure that everything in `space` is on the list. `owner` gives `None` for what doesn't belong there.
    pub fn cover(
        &mut self,
        sim: &Sim,
        queries: &QueryPipeline<'_>,
        owner: impl Fn(ColliderHandle) -> Option<Option<EntityId>>,
        space: Aabb,
    ) {
        if self.covered.is_some_and(|covered| covered.contains(&space)) {
            return;
        }
        let space = self.covered.map_or(space, |covered| covered.merged(&space));
        self.covered = Some(space);
        self.things.clear();
        for (handle, collider) in queries.intersect_aabb_conservative(space) {
            let bounds = collider.compute_aabb();
            if bounds.intersects(&space)
                && let Some(owner) = owner(handle)
            {
                let shape = shape_of(sim, handle);
                let convex = shape.is_some_and(|(_, shape)| shape.as_support_map().is_some());
                let round = shape.and_then(|(at, shape)| Round::new(&at, shape));
                let planes = [None; 2];
                self.things.push(Thing { handle, owner, bounds, round, convex, planes, probed: false, least: 0.0 });
            }
        }
        // The same order, however the tree of the world has grown.
        self.things.sort_unstable_by_key(|thing| thing.handle.into_raw_parts());
    }

    /// The first thing `shape` hits on its way. It is `core` itself or fits into it, and `space` is covered.
    pub fn cast(
        &mut self,
        sim: &Sim,
        (core, shape): (&Capsule, &Capsule),
        skip: Option<EntityId>,
        (from, way): (Vector, Vector),
        options: ShapeCastOptions,
    ) -> Option<(ColliderHandle, ShapeCastHit)> {
        let at = Pose::from_translation(from);
        let size = Vector::new(core.radius, half(core) + core.radius, core.radius)
            + Vector::splat(options.target_distance + SLACK);
        let ray = Ray::new(from, way);
        let mut reach = options.max_time_of_impact;
        let mut best = None;
        for thing in &mut self.things {
            if skip.is_some() && thing.owner == skip {
                thing.least = f32::MAX;
                continue;
            }
            if let Some(round) = &thing.round
                && let Ok(hit) = round.cast(shape, (from, way), reach, options.target_distance)
            {
                thing.least = f32::MAX;
                if let Some(hit) = hit.filter(|hit| hit.time_of_impact < reach) {
                    reach = hit.time_of_impact;
                    best = Some((thing.handle, hit));
                }
                continue;
            }
            thing.least = thing.after(from, way, options.target_distance);
            if thing.least < reach {
                let around = Aabb::new(thing.bounds.mins - size, thing.bounds.maxs + size);
                let enters = around.cast_local_ray(&ray, reach, true).unwrap_or(f32::MAX);
                thing.least = thing.least.max(enters);
            }
        }
        while let Some(thing) =
            self.things.iter_mut().filter(|t| t.least < reach).min_by(|a, b| a.least.total_cmp(&b.least))
        {
            if !thing.probed {
                thing.probe(sim, core, from);
                let after = thing.after(from, way, options.target_distance);
                if after > thing.least {
                    thing.least = after;
                    continue;
                }
            }
            thing.least = f32::MAX;
            let Some((place, other)) = shape_of(sim, thing.handle) else {
                continue;
            };
            let (between, along) = (place.inv_mul(&at), place.rotation.inverse() * way);
            let hit = rapier(|| DefaultQueryDispatcher.cast_shapes(&between, along, other, shape, options));
            let Some(hit) = hit.ok().flatten().map(|hit| hit.transform1_by(&place)) else {
                continue;
            };
            if thing.convex {
                thing.planes[1] = thing.plane(sim, core, hit.normal1);
            }
            if hit.time_of_impact < reach {
                reach = hit.time_of_impact;
                best = Some((thing.handle, hit));
            }
        }
        best
    }

    /// The first thing on a ray.
    pub fn ray(&self, sim: &Sim, ray: &Ray, reach: f32) -> Option<(ColliderHandle, RayIntersection)> {
        let mut best: Option<(ColliderHandle, RayIntersection)> = None;
        for thing in &self.things {
            let reach = best.map_or(reach, |(_, hit)| hit.time_of_impact);
            if !thing.bounds.intersects_local_ray(ray, reach) {
                continue;
            }
            let Some((place, shape)) = shape_of(sim, thing.handle) else {
                continue;
            };
            let hit = rapier(|| shape.cast_ray_and_get_normal(&place, ray, reach, true));
            if let Some(hit) = hit.filter(|hit| hit.time_of_impact < reach) {
                best = Some((thing.handle, hit));
            }
        }
        best
    }

    /// How deep `core` is in the thing, if it is.
    pub fn contact(&mut self, index: usize, sim: &Sim, core: &Capsule, from: Vector) -> Option<Contact> {
        let thing = self.things.get_mut(index)?;
        if let Some(Ok(contact)) = thing.round.map(|round| round.contact(core, from)) {
            return contact;
        }
        if !thing.probed {
            thing.probe(sim, core, from);
        }
        if thing.apart(from) {
            return None;
        }
        let (place, shape) = shape_of(sim, thing.handle)?;
        let between = Pose::from_translation(from).inv_mul(&place);
        rapier(|| DefaultQueryDispatcher.contact(&between, core, shape, 0.0)).ok().flatten()
    }

    pub fn meets(&self, index: usize, around: &Aabb) -> bool {
        self.things[index].bounds.intersects(around)
    }
}
