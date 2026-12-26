//! One collision mesh for a model at every scale.
//!
//! The triangles of a large cliff take 60 MB with their tree and everything else that parry keeps of them. A level sets up the same
//! cliff at forty scales, and each of them had a mesh of its own. [`Scaled`] only has a pointer to the one at scale 1. Whoever asks for
//! a contact, a sweep or a ray asks in the space of that mesh, where everything else is smaller or larger by as much, and gets the
//! answer in metres of the world. That is right as long as all three axes have the same scale.
//!
//! Parry doesn't know this shape, so every question between two shapes goes through [`Shapes`].

use std::ops::RangeInclusive;
use std::sync::Arc;

use rapier3d::geometry::Aabb;
use rapier3d::math::{Pose, Vector};
use rapier3d::parry::bounding_volume::BoundingSphere;
use rapier3d::parry::mass_properties::MassProperties;
use rapier3d::parry::query::details::NormalConstraints;
use rapier3d::parry::query::{
    ClosestPoints, Contact, ContactManifold, ContactManifoldsWorkspace, DefaultQueryDispatcher, NonlinearRigidMotion,
    PersistentQueryDispatcher, PointProjection, PointQuery, QueryDispatcher, Ray, RayCast, RayIntersection, ShapeCastHit,
    ShapeCastOptions, ShapeDistance, ShapeIntersection, Unsupported,
};
use rapier3d::parry::shape::{FeatureId, Shape, ShapeType, SubShapeId, TriMesh, TypedShape};

/// Parry's own limits are in metres, such as the millimetre that a contact may move before it is looked for again. Beyond these scales
/// they would be centimetres, and a mesh gets one of its own.
const SHARES: RangeInclusive<f32> = 0.25..=4.0;

/// Sides that a round shape gets if it can't stay round. With the same scale on every axis it always does.
const SIDES: u32 = 16;

/// A mesh that others share, at a scale of its own.
#[derive(Clone)]
pub(crate) struct Scaled {
    mesh: Arc<TriMesh>,
    scale: f32,
}

impl Scaled {
    /// `None` for a scale at which the mesh can't be shared.
    pub fn new(mesh: Arc<TriMesh>, scale: f32) -> Option<Self> {
        SHARES.contains(&scale).then_some(Self { mesh, scale })
    }

    /// The shared mesh, and how much larger this is.
    pub fn parts(&self) -> (&Arc<TriMesh>, f32) {
        (&self.mesh, self.scale)
    }

    /// The same as a mesh that nobody shares.
    pub fn alone(&self) -> TriMesh {
        TriMesh::clone(&self.mesh).scaled(Vector::splat(self.scale))
    }

    fn ray(&self, ray: &Ray) -> Ray {
        // The way is shorter by as much, so the times are those of the world.
        Ray::new(ray.origin / self.scale, ray.dir / self.scale)
    }

    fn larger(&self, found: PointProjection) -> PointProjection {
        PointProjection { point: found.point * self.scale, ..found }
    }
}

impl RayCast for Scaled {
    fn cast_local_ray(&self, ray: &Ray, reach: f32, solid: bool) -> Option<f32> {
        self.mesh.cast_local_ray(&self.ray(ray), reach, solid)
    }
    fn cast_local_ray_and_get_normal(&self, ray: &Ray, reach: f32, solid: bool) -> Option<RayIntersection> {
        self.mesh.cast_local_ray_and_get_normal(&self.ray(ray), reach, solid)
    }
}

impl PointQuery for Scaled {
    fn project_local_point_with_max_dist(&self, point: Vector, solid: bool, reach: f32) -> Option<PointProjection> {
        let found = self.mesh.project_local_point_with_max_dist(point / self.scale, solid, reach / self.scale)?;
        Some(self.larger(found))
    }
    fn project_local_point(&self, point: Vector, solid: bool) -> PointProjection {
        self.larger(self.mesh.project_local_point(point / self.scale, solid))
    }
    fn project_local_point_and_get_feature(&self, point: Vector) -> (PointProjection, FeatureId) {
        let (found, feature) = self.mesh.project_local_point_and_get_feature(point / self.scale);
        (self.larger(found), feature)
    }
    fn contains_local_point(&self, point: Vector) -> bool {
        self.mesh.contains_local_point(point / self.scale)
    }
}

impl Shape for Scaled {
    fn compute_local_aabb(&self) -> Aabb {
        self.mesh.compute_local_aabb().scaled(Vector::splat(self.scale))
    }
    fn compute_local_bounding_sphere(&self) -> BoundingSphere {
        let around = self.mesh.compute_local_bounding_sphere();
        BoundingSphere::new(around.center * self.scale, around.radius * self.scale)
    }
    fn clone_dyn(&self) -> Box<dyn Shape> {
        Box::new(self.clone())
    }
    fn scale_dyn(&self, scale: Vector, sides: u32) -> Option<Box<dyn Shape>> {
        if scale == Vector::splat(scale.x)
            && let Some(shared) = Self::new(self.mesh.clone(), self.scale * scale.x)
        {
            return Some(Box::new(shared));
        }
        self.alone().scale_dyn(scale, sides)
    }
    fn mass_properties(&self, density: f32) -> MassProperties {
        let own = self.mesh.mass_properties(density);
        MassProperties {
            local_com: own.local_com * self.scale,
            inv_mass: own.inv_mass / self.scale.powi(3),
            inv_principal_inertia: own.inv_principal_inertia / self.scale.powi(5),
            ..own
        }
    }
    fn shape_type(&self) -> ShapeType {
        ShapeType::Custom
    }
    fn as_typed_shape(&self) -> TypedShape<'_> {
        TypedShape::Custom(self)
    }
    fn ccd_thickness(&self) -> f32 {
        self.mesh.ccd_thickness() * self.scale
    }
    fn ccd_angular_thickness(&self) -> f32 {
        self.mesh.ccd_angular_thickness()
    }
    fn feature_normal_at_point(&self, part: SubShapeId, feature: FeatureId, point: Vector) -> Option<Vector> {
        self.mesh.feature_normal_at_point(part, feature, point / self.scale)
    }
}

/// Answers every question between two shapes, those of parry and [`Scaled`].
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct Shapes;

/// Two shapes one of which was [`Scaled`], in the space of its mesh.
struct Pair<'a> {
    a: Side<'a>,
    b: Side<'a>,
    /// How many metres of the world one of that space is.
    scale: f32,
}

enum Side<'a> {
    Mesh(&'a TriMesh),
    Other(Box<dyn Shape>),
}

impl Side<'_> {
    fn shape(&self) -> &dyn Shape {
        match self {
            Self::Mesh(mesh) => *mesh,
            Self::Other(shape) => &**shape,
        }
    }
}

/// `None` if parry knows both shapes. Two meshes that share are refused: both stand still, and nothing asks about them.
fn pair<'a>(a: &'a dyn Shape, b: &'a dyn Shape) -> Option<Result<Pair<'a>, Unsupported>> {
    let smaller = |shape: &dyn Shape, scale: f32| shape.scale_dyn(Vector::splat(1.0 / scale), SIDES).map(Side::Other).ok_or(Unsupported);
    Some(match (a.as_shape::<Scaled>(), b.as_shape::<Scaled>()) {
        (None, None) => return None,
        (Some(_), Some(_)) => Err(Unsupported),
        (Some(Scaled { mesh, scale }), None) => smaller(b, *scale).map(|b| Pair { a: Side::Mesh(mesh), b, scale: *scale }),
        (None, Some(Scaled { mesh, scale })) => smaller(a, *scale).map(|a| Pair { a, b: Side::Mesh(mesh), scale: *scale }),
    })
}

fn moved(at: &Pose, by: f32) -> Pose {
    Pose::from_parts(at.translation * by, at.rotation)
}

impl QueryDispatcher for Shapes {
    fn intersection_test(&self, between: &Pose, a: &dyn Shape, b: &dyn Shape) -> Result<ShapeIntersection, Unsupported> {
        let Some(pair) = pair(a, b).transpose()? else {
            return DefaultQueryDispatcher.intersection_test(between, a, b);
        };
        DefaultQueryDispatcher.intersection_test(&moved(between, 1.0 / pair.scale), pair.a.shape(), pair.b.shape())
    }

    fn distance(&self, between: &Pose, a: &dyn Shape, b: &dyn Shape) -> Result<ShapeDistance, Unsupported> {
        let Some(pair) = pair(a, b).transpose()? else {
            return DefaultQueryDispatcher.distance(between, a, b);
        };
        let found = DefaultQueryDispatcher.distance(&moved(between, 1.0 / pair.scale), pair.a.shape(), pair.b.shape())?;
        Ok(ShapeDistance { distance: found.distance * pair.scale, ..found })
    }

    fn contact(&self, between: &Pose, a: &dyn Shape, b: &dyn Shape, reach: f32) -> Result<Option<Contact>, Unsupported> {
        let Some(pair) = pair(a, b).transpose()? else {
            return DefaultQueryDispatcher.contact(between, a, b, reach);
        };
        let scale = pair.scale;
        let found = DefaultQueryDispatcher.contact(&moved(between, 1.0 / scale), pair.a.shape(), pair.b.shape(), reach / scale)?;
        Ok(found.map(|found| Contact {
            point1: found.point1 * scale,
            point2: found.point2 * scale,
            dist: found.dist * scale,
            ..found
        }))
    }

    fn closest_points(&self, between: &Pose, a: &dyn Shape, b: &dyn Shape, reach: f32) -> Result<ClosestPoints, Unsupported> {
        let Some(pair) = pair(a, b).transpose()? else {
            return DefaultQueryDispatcher.closest_points(between, a, b, reach);
        };
        let scale = pair.scale;
        let found = DefaultQueryDispatcher.closest_points(&moved(between, 1.0 / scale), pair.a.shape(), pair.b.shape(), reach / scale)?;
        Ok(match found {
            ClosestPoints::WithinMargin(a, b) => ClosestPoints::WithinMargin(a * scale, b * scale),
            other => other,
        })
    }

    fn cast_shapes(
        &self,
        between: &Pose,
        way: Vector,
        a: &dyn Shape,
        b: &dyn Shape,
        options: ShapeCastOptions,
    ) -> Result<Option<ShapeCastHit>, Unsupported> {
        let Some(pair) = pair(a, b).transpose()? else {
            return DefaultQueryDispatcher.cast_shapes(between, way, a, b, options);
        };
        let scale = pair.scale;
        let options = ShapeCastOptions { target_distance: options.target_distance / scale, ..options };
        let between = moved(between, 1.0 / scale);
        let found = DefaultQueryDispatcher.cast_shapes(&between, way / scale, pair.a.shape(), pair.b.shape(), options)?;
        Ok(found.map(|hit| larger(hit, scale)))
    }

    fn cast_shapes_nonlinear(
        &self,
        motion_a: &NonlinearRigidMotion,
        a: &dyn Shape,
        motion_b: &NonlinearRigidMotion,
        b: &dyn Shape,
        from: f32,
        until: f32,
        stops: bool,
    ) -> Result<Option<ShapeCastHit>, Unsupported> {
        let Some(pair) = pair(a, b).transpose()? else {
            return DefaultQueryDispatcher.cast_shapes_nonlinear(motion_a, a, motion_b, b, from, until, stops);
        };
        let scale = pair.scale;
        let smaller = |motion: &NonlinearRigidMotion| NonlinearRigidMotion {
            start: moved(&motion.start, 1.0 / scale),
            local_center: motion.local_center / scale,
            linvel: motion.linvel / scale,
            angvel: motion.angvel,
        };
        let (motion_a, motion_b) = (smaller(motion_a), smaller(motion_b));
        let (a, b) = (pair.a.shape(), pair.b.shape());
        let found = DefaultQueryDispatcher.cast_shapes_nonlinear(&motion_a, a, &motion_b, b, from, until, stops)?;
        Ok(found.map(|hit| larger(hit, scale)))
    }
}

fn larger(hit: ShapeCastHit, scale: f32) -> ShapeCastHit {
    ShapeCastHit { witness1: hit.witness1 * scale, witness2: hit.witness2 * scale, ..hit }
}

/// Every length in a manifold times `by`.
fn resize<M, C>(manifold: &mut ContactManifold<M, C>, by: f32) {
    for point in &mut manifold.points {
        point.local_p1 *= by;
        point.local_p2 *= by;
        point.dist *= by;
    }
    if let Some(parts) = &mut manifold.subshape_poses {
        for at in [&mut parts.pos1, &mut parts.pos2].into_iter().flatten() {
            at.translation *= by;
        }
    }
}

impl<M, C> PersistentQueryDispatcher<M, C> for Shapes
where
    M: Default + Clone + Send + Sync,
    C: Default + Copy + Send + Sync,
{
    fn contact_manifolds(
        &self,
        between: &Pose,
        a: &dyn Shape,
        b: &dyn Shape,
        reach: f32,
        manifolds: &mut Vec<ContactManifold<M, C>>,
        workspace: &mut Option<ContactManifoldsWorkspace>,
    ) -> Result<(), Unsupported> {
        let Some(pair) = pair(a, b).transpose()? else {
            return DefaultQueryDispatcher.contact_manifolds(between, a, b, reach, manifolds, workspace);
        };
        let scale = pair.scale;
        // Those of the last step are looked at again.
        manifolds.iter_mut().for_each(|manifold| resize(manifold, 1.0 / scale));
        let (between, a, b) = (moved(between, 1.0 / scale), pair.a.shape(), pair.b.shape());
        let result = DefaultQueryDispatcher.contact_manifolds(&between, a, b, reach / scale, manifolds, workspace);
        manifolds.iter_mut().for_each(|manifold| resize(manifold, scale));
        result
    }

    fn contact_manifold_convex_convex(
        &self,
        between: &Pose,
        a: &dyn Shape,
        b: &dyn Shape,
        limits_a: Option<&dyn NormalConstraints>,
        limits_b: Option<&dyn NormalConstraints>,
        reach: f32,
        manifold: &mut ContactManifold<M, C>,
    ) -> Result<(), Unsupported> {
        DefaultQueryDispatcher.contact_manifold_convex_convex(between, a, b, limits_a, limits_b, reach, manifold)
    }
}

/// [`cast_shapes`](rapier3d::parry::query::cast_shapes) for all shapes.
pub(crate) fn cast_shapes(
    (at_a, way_a, a): (&Pose, Vector, &dyn Shape),
    (at_b, way_b, b): (&Pose, Vector, &dyn Shape),
    options: ShapeCastOptions,
) -> Result<Option<ShapeCastHit>, Unsupported> {
    Shapes.cast_shapes(&at_a.inv_mul(at_b), at_a.rotation.inverse() * (way_b - way_a), a, b, options)
}

/// [`distance`](rapier3d::parry::query::distance) for all shapes, without the parts it was measured to.
pub(crate) fn distance((at_a, a): (&Pose, &dyn Shape), (at_b, b): (&Pose, &dyn Shape)) -> Result<f32, Unsupported> {
    Shapes.distance(&at_a.inv_mul(at_b), a, b).map(|found| found.distance)
}

#[cfg(test)]
mod tests {
    use rapier3d::parry::shape::{SharedShape, TriMeshFlags};

    use super::*;
    use crate::convert::vector;
    use glam::{Quat, Vec3};

    const SCALES: [f32; 3] = [0.31, 1.7, 3.9];

    /// Four metres of hills.
    fn hills() -> Arc<TriMesh> {
        const N: u32 = 21;
        let corner = |i: u32| {
            let (x, z) = ((i % N) as f32 * 0.2 - 2.0, (i / N) as f32 * 0.2 - 2.0);
            vector(Vec3::new(x, 0.3 * (x * 2.1).sin() * (z * 1.7).cos(), z))
        };
        let quads = (0..N - 1).flat_map(|z| (0..N - 1).map(move |x| z * N + x));
        let triangles = quads.flat_map(|i| [[i, i + N, i + 1], [i + 1, i + N, i + N + 1]]).collect();
        Arc::new(TriMesh::with_flags((0..N * N).map(corner).collect(), triangles, TriMeshFlags::FIX_INTERNAL_EDGES).unwrap())
    }

    fn others() -> Vec<(&'static str, SharedShape)> {
        let corners: Vec<_> = (0..14).map(|i| i as f32).map(|i| vector(Vec3::new(i.sin(), (i * 2.3).cos(), (i * 1.3).sin()) * 0.4)).collect();
        let two = vec![
            (Pose::translation(-0.4, 0.0, 0.0), SharedShape::cuboid(0.2, 0.3, 0.2)),
            (Pose::translation(0.4, 0.1, 0.0), SharedShape::ball(0.25)),
        ];
        vec![
            ("ball", SharedShape::ball(0.35)),
            ("box", SharedShape::cuboid(0.3, 0.2, 0.4)),
            ("capsule", SharedShape::capsule_y(0.4, 0.3)),
            ("cylinder", SharedShape::cylinder(0.3, 0.3)),
            ("hull", SharedShape::convex_hull(&corners).unwrap()),
            ("compound", SharedShape::compound(two)),
        ]
    }

    /// Places all over the hills, from below the ground to a metre above it.
    fn places(scale: f32) -> impl Iterator<Item = Pose> {
        (0..120).map(move |i| {
            let i = i as f32;
            let at = Vec3::new((i * 0.77).sin() * 1.6 * scale, (i * 0.37).sin() * 0.6 + 0.4, (i * 1.13).cos() * 1.6 * scale);
            let turn = Quat::from_euler(glam::EulerRot::XYZ, i * 0.9, i * 0.4, i * 1.7);
            crate::convert::pose(at, turn)
        })
    }

    /// Asks both the shared mesh and one that is made at this scale, with the mesh as the first shape and as the second.
    fn both<T>(ask: impl Fn(&Pose, &dyn Shape, &dyn Shape, bool) -> T, mut same: impl FnMut(T, T, f32, String)) {
        let hills = hills();
        for scale in SCALES {
            let shared = Scaled::new(hills.clone(), scale).unwrap();
            let alone = shared.alone();
            for (name, other) in others() {
                for (number, at) in places(scale).enumerate() {
                    let back = at.inverse();
                    let what = format!("{name} {number} at scale {scale}");
                    same(ask(&at, &shared, &*other.0, true), ask(&at, &alone, &*other.0, true), scale, format!("mesh and {what}"));
                    same(ask(&back, &*other.0, &shared, false), ask(&back, &*other.0, &alone, false), scale, format!("{what} and mesh"));
                }
            }
        }
    }

    #[test]
    fn a_shared_mesh_touches_like_one_of_its_own() {
        let mut touched = 0;
        let ask = |at: &Pose, a: &dyn Shape, b: &dyn Shape, _: bool| {
            let mut manifolds: Vec<ContactManifold<(), ()>> = vec![];
            let mut workspace = None;
            // Three steps, so that those which are looked at again are there too.
            let mut found = vec![];
            for step in 0..3 {
                let at = Pose::translation(0.004 * step as f32, -0.003 * step as f32, 0.0) * *at;
                Shapes.contact_manifolds(&at, a, b, 0.05, &mut manifolds, &mut workspace).unwrap();
                let points = manifolds.iter().flat_map(|m| m.points.iter().map(move |p| (p.dist, m.local_n1)));
                found.push(points.fold((f32::MAX, Vector::ZERO), |best, next| if next.0 < best.0 { next } else { best }));
            }
            found
        };
        let (mut asked, mut apart) = (0, vec![]);
        both(ask, |a, b, _, what| {
            for ((a, normal_a), (b, normal_b)) in a.into_iter().zip(b) {
                asked += 1;
                touched += (a < 0.0) as u32;
                // Two triangles may be as deep as each other, then either may be named.
                if (a.min(1.0) - b.min(1.0)).abs() > 0.004 || (a < -0.01 && normal_a.dot(normal_b) < 0.9) {
                    apart.push(format!("{what}: {a} {normal_a:?} and {b} {normal_b:?}"));
                }
            }
        });
        println!("{asked} asked, {touched} touch, {} apart", apart.len());
        assert!(touched > asked / 5, "{touched} of {asked} touch");
        assert!(apart.len() * 200 < asked as usize, "{} of {asked}: {:#?}", apart.len(), &apart[..apart.len().min(12)]);
    }

    #[test]
    fn a_shared_mesh_is_as_far_away_as_one_of_its_own() {
        // Parry takes a new corner that is within a millimetre of the last for the same one and stops there. In the space of the
        // mesh that is a millimetre times the scale.
        let limit = |scale: f32| 0.002 * scale.max(1.0);
        both(
            |at, a, b, _| (Shapes.distance(at, a, b).unwrap().distance, Shapes.intersection_test(at, a, b).unwrap().intersecting),
            |a, b, scale, what| {
                assert!((a.0 - b.0).abs() < limit(scale) && (a.1 == b.1 || a.0 < limit(scale)), "{what}: {a:?} and {b:?}");
            },
        );
        both(
            |at, a, b, _| match Shapes.closest_points(at, a, b, 0.3).unwrap() {
                ClosestPoints::WithinMargin(a, b) => Some(a.distance(at.transform_point(b))),
                ClosestPoints::Intersecting => Some(0.0),
                ClosestPoints::Disjoint => None,
            },
            |a, b, scale, what| assert!((a.unwrap_or(0.3) - b.unwrap_or(0.3)).abs() < limit(scale), "{what}: {a:?} and {b:?}"),
        );
    }

    #[test]
    fn a_shared_mesh_stops_a_sweep_where_one_of_its_own_does() {
        let (mut hits, mut either) = (0, 0);
        both(
            |at, a, b, first| {
                // Down from two metres higher up. The way counts in the space of the first shape.
                let up = Pose::translation(0.0, 2.0, 0.0);
                let at = if first { up * *at } else { *at * up.inverse() };
                let way = if first { Vector::new(0.0, -4.0, 0.0) } else { at.rotation * Vector::new(0.0, 4.0, 0.0) };
                let options = ShapeCastOptions { max_time_of_impact: 1.0, target_distance: 0.02, ..Default::default() };
                Shapes.cast_shapes(&at, way, a, b, options).unwrap()
            },
            |a, b, _, what| {
                assert_eq!(a.is_some(), b.is_some(), "{what}: {a:?} and {b:?}");
                if let (Some(a), Some(b)) = (a, b) {
                    hits += 1;
                    assert!((a.time_of_impact - b.time_of_impact).abs() < 0.001, "{what}: {a:?} and {b:?}");
                    // Something that comes down on two triangles at once may name either of them.
                    either += u32::from(a.witness1.distance(b.witness1) > 0.05 && a.normal1.dot(b.normal1) < 0.99);
                }
            },
        );
        assert!(hits > 2000 && either * 100 < hits, "{hits} hit, {either} of them another triangle");
    }

    #[test]
    fn rays_and_points_find_the_same() {
        let hills = hills();
        for scale in SCALES {
            let shared = Scaled::new(hills.clone(), scale).unwrap();
            let alone = shared.alone();
            let (a, b) = (shared.compute_local_aabb(), alone.compute_local_aabb());
            assert!(a.mins.distance(b.mins) + a.maxs.distance(b.maxs) < 1e-4);
            for at in places(scale) {
                let ray = Ray::new(at.translation + Vector::new(0.0, 3.0, 0.0), Vector::new(0.1, -1.0, 0.05));
                let hit = |shape: &dyn Shape| shape.cast_local_ray_and_get_normal(&ray, 20.0, true).map(|hit| (hit.time_of_impact, hit.normal));
                match (hit(&shared), hit(&alone)) {
                    (Some(a), Some(b)) => assert!((a.0 - b.0).abs() < 1e-3 && a.1.dot(b.1) > 0.99, "{a:?} and {b:?}"),
                    (a, b) => assert_eq!(a.is_some(), b.is_some()),
                }
                let near = |shape: &dyn Shape| shape.project_local_point(at.translation, true).point.distance(at.translation);
                assert!((near(&shared) - near(&alone)).abs() < 1e-3);
                let within = |shape: &dyn Shape| shape.project_local_point_with_max_dist(at.translation, true, 0.2).is_some();
                assert!(within(&shared) == within(&alone) || (near(&alone) - 0.2).abs() < 1e-3);
            }
        }
    }

    #[test]
    fn scales_far_from_one_get_a_mesh_of_their_own() {
        let hills = hills();
        for (scale, shares) in [(0.1, false), (0.25, true), (4.0, true), (4.1, false), (-1.0, false), (f32::NAN, false)] {
            assert_eq!(Scaled::new(hills.clone(), scale).is_some(), shares, "{scale}");
        }
        let twice = Scaled::new(hills.clone(), 2.0).unwrap();
        let again = twice.scale_dyn(Vector::splat(1.5), SIDES).unwrap();
        let again = again.as_shape::<Scaled>().expect("three times is still shared");
        assert!(Arc::ptr_eq(again.parts().0, &hills) && again.parts().1 == 3.0);
        assert!(twice.scale_dyn(Vector::new(1.0, 2.0, 1.0), SIDES).unwrap().as_trimesh().is_some());
    }
}
