//! The one place where this crate reads and writes the pose of an entity.
//!
//! `horizon-scene` gets its `Transform3D` from slot 0B, which runs at the same time as slot 1F. Until both
//! are merged the pose is a component of this crate. Then the integrator points [`world_pose`] and
//! [`set_world_pose`] at the scene's own transforms and deletes [`Pose3D`]'s `Component`.

use glam::{Quat, Vec3};
use horizon_scene::{Component, EntityId, World};

/// In world space.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Pose3D {
    pub position: Vec3,
    pub rotation: Quat,
    pub scale: Vec3,
}

impl Default for Pose3D {
    fn default() -> Self {
        Self { position: Vec3::ZERO, rotation: Quat::IDENTITY, scale: Vec3::ONE }
    }
}

impl Component for Pose3D {}

/// `None` for an entity with no place in 3D.
pub fn world_pose(world: &World, entity: EntityId) -> Option<Pose3D> {
    world.get::<Pose3D>(entity).copied()
}

/// Returns whether the entity is there.
pub fn set_world_pose(world: &mut World, entity: EntityId, pose: Pose3D) -> bool {
    if let Some(old) = world.get_mut::<Pose3D>(entity) {
        *old = pose;
        return true;
    }
    world.add(entity, pose).is_some()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_pose_reads_back() {
        let mut world = World::new();
        let entity = world.spawn("crate");
        assert_eq!(world_pose(&world, entity), None);
        for x in [1.0, 2.0] {
            let pose = Pose3D { position: Vec3::X * x, ..Default::default() };
            assert!(set_world_pose(&mut world, entity, pose));
            assert_eq!(world_pose(&world, entity), Some(pose));
        }
    }
}
