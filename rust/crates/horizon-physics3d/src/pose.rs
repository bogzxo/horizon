//! The one place where this crate reads and writes the pose of an entity.
//!
//! Physics works in world space, and an entity keeps its pose relative to its parent. The way through the
//! parents' matrices rounds a little, so [`sync`](crate::sync) forgives small differences.

use horizon_scene::{Entity, EntityId, Spatial, World};

/// In world space here.
pub use horizon_scene::Transform3D as Pose3D;

/// `None` for an entity with no 3D pose of its own, and for one that a parent has made flat.
///
/// An unevenly scaled parent shears a child that is turned. No pose says that, and the nearest one stands in.
pub fn world_pose(world: &World, entity: EntityId) -> Option<Pose3D> {
    let own = world.entity(entity)?.transform3d()?;
    if world.parent_of(entity)?.is_none() {
        // To the last bit what was written.
        return Some(*own);
    }
    let matrix = world.world_matrix(entity)?;
    Pose3D::from_matrix(matrix).or_else(|| {
        let (scale, rotation, position) = matrix.to_scale_rotation_translation();
        let near = Pose3D { position, rotation: rotation.normalize(), scale };
        (matrix.matrix3.determinant().is_normal() && near.matrix().is_finite()).then_some(near)
    })
}

/// Gives an entity a 3D pose if it has none. Physics and the renderer leave out an entity without one.
pub fn ensure(world: &mut World, entity: EntityId) {
    if world.entity(entity).is_some_and(|e| e.transform3d().is_none()) {
        world.set_spatial(entity, Spatial::D3(Pose3D::default()));
    }
}

/// Moves an entity, and gives it a 3D pose if it has none at all. `false` when it is gone or in 2D, or when
/// no local pose puts it there, see [`World::set_world_matrix`].
pub fn set_world_pose(world: &mut World, entity: EntityId, pose: Pose3D) -> bool {
    let root = world.parent_of(entity) == Some(None);
    let Some(own) = world.entity_mut(entity).and_then(Entity::transform3d_mut) else { return false };
    if root {
        *own = pose;
        return true;
    }
    world.set_world_matrix(entity, pose.matrix())
}

#[cfg(test)]
mod tests {
    use super::*;
    use glam::{Quat, Vec3};

    /// A new entity is in 2D until it is told otherwise.
    fn in_3d(world: &mut World, entity: EntityId) {
        world.set_spatial(entity, Spatial::D3(Pose3D::default()));
    }

    fn close(a: Pose3D, b: Pose3D) -> bool {
        a.position.abs_diff_eq(b.position, 1e-5)
            && a.rotation.dot(b.rotation).abs() > 1.0 - 1e-6
            && a.scale.abs_diff_eq(b.scale, 1e-5)
    }

    #[test]
    fn a_pose_reads_back() {
        let mut world = World::new();
        let entity = world.spawn("crate");
        assert_eq!(world_pose(&world, entity), None);
        world.set_spatial(entity, Spatial::None);
        assert_eq!(world_pose(&world, entity), None);
        for x in [1.0, 2.0] {
            // Mirrored and turned, which a matrix would give back in another way.
            let scale = Vec3::new(1.0, -0.3, 0.7);
            let pose = Pose3D { position: Vec3::X * x, rotation: Quat::from_rotation_y(0.4), scale };
            assert!(set_world_pose(&mut world, entity, pose));
            assert_eq!(world_pose(&world, entity), Some(pose));
        }
    }

    #[test]
    fn a_child_is_placed_in_the_world_and_goes_along_with_its_parent() {
        let mut world = World::new();
        let parent = world.spawn("cart");
        let child = world.spawn_child(parent, "crate").unwrap();
        in_3d(&mut world, parent);
        in_3d(&mut world, child);
        let turn = Quat::from_rotation_y(90f32.to_radians());
        let cart = Pose3D { position: Vec3::new(3.0, 1.0, 0.0), rotation: turn, scale: Vec3::splat(2.0) };
        assert!(set_world_pose(&mut world, parent, cart));
        let pose = Pose3D { position: Vec3::new(3.0, 5.0, -2.0), rotation: Quat::from_rotation_x(0.3), scale: Vec3::ONE };
        assert!(set_world_pose(&mut world, child, pose));
        assert!(close(world_pose(&world, child).unwrap(), pose));
        let local = *world.entity(child).unwrap().transform3d().unwrap();
        assert!(local.position.abs_diff_eq(Vec3::new(1.0, 2.0, 0.0), 1e-5), "{local:?}");
        assert!(set_world_pose(&mut world, parent, Pose3D { position: Vec3::ZERO, ..cart }));
        let moved = Pose3D { position: Vec3::new(0.0, 4.0, -2.0), ..pose };
        assert!(close(world_pose(&world, child).unwrap(), moved));
    }

    #[test]
    fn sheared_flat_and_2d_entities() {
        let mut world = World::new();
        let parent = world.spawn("parent");
        let child = world.spawn_child(parent, "child").unwrap();
        in_3d(&mut world, parent);
        in_3d(&mut world, child);
        set_world_pose(&mut world, parent, Pose3D { scale: Vec3::new(1.0, 3.0, 1.0), ..Default::default() });
        let turned = Pose3D { position: Vec3::Y, rotation: Quat::from_rotation_z(0.5), scale: Vec3::ONE };
        *world.entity_mut(child).unwrap().transform3d_mut().unwrap() = turned;
        // Sheared: it stays in physics, about where it is.
        let near = world_pose(&world, child).expect("the nearest pose");
        assert!(near.position.abs_diff_eq(Vec3::Y * 3.0, 1e-5) && near.rotation.is_normalized(), "{near:?}");
        set_world_pose(&mut world, parent, Pose3D { scale: Vec3::new(1.0, 0.0, 1.0), ..Default::default() });
        assert_eq!(world_pose(&world, child), None);
        assert!(!set_world_pose(&mut world, child, turned));

        let flat = world.spawn("sprite");
        assert_eq!(world_pose(&world, flat), None);
        assert!(!set_world_pose(&mut world, flat, turned));
        assert!(matches!(world.spatial(flat), Some(Spatial::D2(_))));
        world.destroy(flat);
        assert!(!set_world_pose(&mut world, flat, turned));
    }
}
