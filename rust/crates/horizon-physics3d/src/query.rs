//! Ray casts, sweeps and overlaps, on rapier's query pipeline.

use glam::Vec3;
use horizon_scene::EntityId;
use rapier3d::geometry::{Collider, ColliderHandle, Ray};
use rapier3d::math::{Pose, Vector};
use rapier3d::parry::bounding_volume::Aabb;
use rapier3d::parry::query::{RayCast, RayIntersection, ShapeCastOptions};
use rapier3d::parry::shape::{Ball, Capsule, HeightField, Shape};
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

// Rounding to a heightfield column can put a vertical ray just outside
// both triangles in it. Test the actual triangles next to the cut without
// moving the ray or extending its reach.
fn seam_hit(field: &HeightField, ray: &Ray, distance: f32) -> Option<RayIntersection> {
    let (i, j) = field.closest_cell_at_point(ray.origin);
    let mut best = None;
    for row in i.saturating_sub(1)..=(i + 1).min(field.nrows() - 1) {
        for col in j.saturating_sub(1)..=(j + 1).min(field.ncols() - 1) {
            let (a, b) = field.triangles_at(row, col);
            for triangle in [a, b].into_iter().flatten() {
                if let Some(hit) = triangle.cast_local_ray_and_get_normal(ray, distance, true)
                    && best
                        .as_ref()
                        .is_none_or(|old: &RayIntersection| hit.time_of_impact < old.time_of_impact)
                {
                    best = Some(hit);
                }
            }
        }
    }
    best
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
        let physical = self.physical_ray(from, direction, distance, filter);
        if filter.mask & 1 == 0 {
            return physical;
        }
        let Some((owner, landscape)) = &self.landscape else { return physical };
        if filter.exclude.is_some_and(|top| top == *owner || self.records.get(owner).is_some_and(|r| r.ancestors.contains(&top))) {
            return physical;
        }
        let limit = physical.as_ref().map_or(distance, |hit| hit.distance);
        if let Some((distance, normal)) = landscape.cast(from, direction, limit)
            && (physical.is_none() || distance < limit)
        {
            return Some(Hit3D { point: from + direction * distance, normal, distance, entity: *owner });
        }
        physical
    }

    fn physical_ray(&self, from: Vec3, direction: Vec3, distance: f32, filter: Filter) -> Option<Hit3D> {
        let test = |handle: ColliderHandle, collider: &Collider| self.allows(filter, handle, collider);
        let queries = self.sim.queries(QueryFilter::default().predicate(&test));
        let ray = Ray::new(vector(from), vector(direction));
        let (handle, hit) = rapier(|| {
            queries
                .cast_ray_and_get_normal(&ray, distance, true)
                .or_else(|| {
                    if direction.x != 0.0 || direction.z != 0.0 || !distance.is_finite() {
                        return None;
                    }
                    let end = ray.point_at(distance);
                    let bounds = Aabb::new(ray.origin.min(end), ray.origin.max(end));
                    queries
                        .intersect_aabb_conservative(bounds)
                        .filter_map(|(handle, collider)| {
                            let field = collider.shape().as_heightfield()?;
                            let at = collider.position();
                            let local = ray.inverse_transform_by(at);
                            if local.dir.x != 0.0 || local.dir.z != 0.0 {
                                return None;
                            }
                            Some((handle, seam_hit(field, &local, distance)?.transform_by(at)))
                        })
                        .min_by(|a, b| a.1.time_of_impact.total_cmp(&b.1.time_of_impact))
                })
        })?;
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

#[cfg(test)]
mod tests {
    use super::*;
    use rapier3d::parry::query::cast_shapes;
    use rapier3d::parry::shape::HeightFieldFlags;
    use rapier3d::parry::utils::Array2;

    // Standalone Parry reproduction. In 0.31.1 the exact ray selects
    // column 33 while its point is in 32. Both offset rays and the
    // character core hit. Keep the regression valid if Parry fixes it.
    fn grid_edge() -> (HeightField, Ray) {
        let field = HeightField::with_flags(
            Array2::new(65, 65, vec![0.0; 65 * 65]),
            Vector::new(128.0, 1.0, 128.0),
            HeightFieldFlags::FIX_INTERNAL_EDGES,
        );
        let origin = Vector::new(-62.000004 + 64.0, 100.0, 12.0 - 64.0);
        let ray = Ray::new(origin, -Vector::Y);
        eprintln!(
            "cell {:?}, hit {:?}",
            field.cell_at_point(origin),
            field.cast_local_ray(&ray, 200.0, true)
        );
        for dx in [-0.01, 0.01] {
            let beside = Ray::new(origin + dx * Vector::X, -Vector::Y);
            assert_eq!(field.cast_local_ray(&beside, 200.0, true), Some(100.0));
        }
        let core = Capsule::new_y(0.5096, 0.4704);
        let options = ShapeCastOptions::with_max_time_of_impact(200.0);
        let hit = cast_shapes(
            &Pose::IDENTITY,
            Vector::ZERO,
            &field,
            &Pose::from_translation(origin),
            ray.dir,
            &core,
            options,
        )
        .unwrap()
        .unwrap();
        assert!((hit.time_of_impact - 99.02).abs() < 0.001);
        (field, ray)
    }

    #[test]
    fn ground_ray_on_a_rounded_column_edge() {
        let (field, ray) = grid_edge();
        let hit = seam_hit(&field, &ray, 200.0).unwrap();
        assert_eq!(hit.time_of_impact, 100.0);
        assert_eq!(hit.normal, Vector::Y);
        assert!(seam_hit(&field, &ray, 99.0).is_none());
        let outside = Ray::new(ray.origin + Vector::X * 64.0, ray.dir);
        assert!(seam_hit(&field, &outside, 200.0).is_none());
    }
}
