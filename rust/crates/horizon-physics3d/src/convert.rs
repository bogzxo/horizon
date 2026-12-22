//! The border between the workspace's `glam` and rapier's.

use glam::{Quat, Vec3};
use rapier3d::math::{Pose, Rotation, Vector};

pub fn vector(v: Vec3) -> Vector {
    Vector::from_array(v.to_array())
}

pub fn vec3(v: Vector) -> Vec3 {
    Vec3::from_array(v.to_array())
}

pub fn quat(q: Rotation) -> Quat {
    Quat::from_array(q.to_array())
}

pub fn pose(position: Vec3, rotation: Quat) -> Pose {
    Pose::from_parts(vector(position), Rotation::from_array(rotation.to_array()))
}
