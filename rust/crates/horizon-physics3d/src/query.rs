//! Ray casts, sweeps and overlaps, on rapier's query pipeline.

use glam::Vec3;
use horizon_scene::EntityId;
use rapier3d::geometry::{Collider, ColliderHandle, Ray};
use rapier3d::math::{Pose, Vector};
use rapier3d::parry::query::ShapeCastOptions;
use rapier3d::parry::shape::{Ball, Capsule, Shape};
use rapier3d::pipeline::QueryFilter;

use crate::convert::{vec3, vector};
use crate::solver::{State, rapier};
use crate::{Filter, Hit3D};

pub fn ball(radius: f32) -> Ball {
    Ball::new(radius.max(0.0))
}

pub fn capsule(radius: f32, height: f32) -> Capsule {
    let radius = radius.max(0.0);
    Capsule::new_y((height * 0.5 - radius).max(0.0), radius)
}

impl State {
    fn allows(&self, filter: Filter, handle: ColliderHandle, collider: &Collider) -> bool {
        (collider.collision_groups().memberships.bits() & filter.mask) != 0
            && (filter.sensors || !collider.is_sensor())
            && filter.exclude.is_none_or(|top| !self.belongs_to(handle, top))
    }

    /// Whether the collider's entity is `top` or anywhere below it.
    pub fn belongs_to(&self, handle: ColliderHandle, top: EntityId) -> bool {
        self.owner(handle).is_some_and(|owner| {
            owner == top
                || self.records.get(&owner).is_some_and(|r| r.ancestors.contains(&top))
                || self.ragdolls.get(&owner).is_some_and(|ragdoll| ragdoll.carrier == Some(top))
        })
    }

    pub fn raycast(&self, from: Vec3, direction: Vec3, distance: f32, filter: Filter) -> Option<Hit3D> {
        let direction = direction.try_normalize()?;
        let test = |handle: ColliderHandle, collider: &Collider| self.allows(filter, handle, collider);
        let queries = self.sim.queries(QueryFilter::default().predicate(&test));
        let ray = Ray::new(vector(from), vector(direction));
        let (handle, hit) = rapier(|| queries.cast_ray_and_get_normal(&ray, distance, true))?;
        Some(Hit3D {
            point: from + direction * hit.time_of_impact,
            // Zero when the ray starts inside.
            normal: vec3(hit.normal).try_normalize().unwrap_or(-direction),
            distance: hit.time_of_impact,
            entity: self.owner(handle)?,
        })
    }

    pub fn shapecast(
        &self,
        from: Vec3,
        direction: Vec3,
        distance: f32,
        shape: &dyn Shape,
        filter: Filter,
    ) -> Option<Hit3D> {
        let direction = direction.try_normalize()?;
        let test = |handle: ColliderHandle, collider: &Collider| self.allows(filter, handle, collider);
        let queries = self.sim.queries(QueryFilter::default().predicate(&test));
        let options = ShapeCastOptions::with_max_time_of_impact(distance);
        let (handle, hit) =
            rapier(|| queries.cast_shape(&Pose::from_translation(vector(from)), vector(direction), shape, options))?;
        Some(Hit3D {
            point: vec3(hit.witness1),
            normal: vec3(hit.normal1).try_normalize().unwrap_or(-direction),
            distance: hit.time_of_impact,
            entity: self.owner(handle)?,
        })
    }

    pub fn overlap(&self, at: Vec3, radius: f32, filter: Filter, into: &mut Vec<EntityId>) {
        let test = |handle: ColliderHandle, collider: &Collider| self.allows(filter, handle, collider);
        let queries = self.sim.queries(QueryFilter::default().predicate(&test));
        let first = into.len();
        let ball = ball(radius);
        let at = Pose::from_translation(Vector::from_array(at.to_array()));
        into.extend(queries.intersect_shape(at, &ball).filter_map(|(handle, _)| self.owner(handle)));
        into[first..].sort_unstable();
        // `dedup` for the part this call added.
        let mut kept = first;
        for i in first..into.len() {
            if i == first || into[i] != into[kept - 1] {
                into[kept] = into[i];
                kept += 1;
            }
        }
        into.truncate(kept);
    }
}
