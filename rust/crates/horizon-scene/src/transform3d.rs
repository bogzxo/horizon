//! Poses in a 3D world: right-handed, Y up, -Z forward, metres.
//!
//! A 3D pose lives behind a pointer, because most worlds are 2D and an entity of those should not
//! pay for a pose it doesn't have. An entity gets that memory once, when it becomes 3D.
use glam::{Affine3, EulerRot, Quat, Vec3};
use horizon_core::threading::Blendable;

use crate::{Entity, EntityId, IdStack, Spatial, Transform2D, World};

/// Local pose of an entity in a 3D world.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Transform3D {
    pub position: Vec3,
    /// Of unit length.
    pub rotation: Quat,
    pub scale: Vec3,
}

impl Default for Transform3D {
    fn default() -> Self {
        Self { position: Vec3::ZERO, rotation: Quat::IDENTITY, scale: Vec3::ONE }
    }
}

impl Transform3D {
    pub fn position(position: Vec3) -> Self {
        Self { position, ..Self::default() }
    }

    pub fn matrix(self) -> Affine3 {
        Affine3::from_scale_rotation_translation(self.scale, self.rotation, self.position)
    }

    /// The pose `matrix` stands for. `None` when there is none: it is flat, not finite, or sheared,
    /// as the matrix of a turned child under an unevenly scaled parent is.
    pub fn from_matrix(matrix: Affine3) -> Option<Self> {
        if !matrix.is_finite() || !matrix.matrix3.determinant().is_normal() {
            return None;
        }
        let (scale, rotation, position) = matrix.to_scale_rotation_translation();
        let pose = Self { position, rotation: rotation.normalize(), scale };
        let again = pose.matrix().matrix3;
        let close = |a: Vec3, b: Vec3| a.abs_diff_eq(b, 1e-4 * b.length());
        (close(again.x_axis, matrix.matrix3.x_axis)
            && close(again.y_axis, matrix.matrix3.y_axis)
            && close(again.z_axis, matrix.matrix3.z_axis))
        .then_some(pose)
    }

    /// The rotation as `(pitch, yaw, roll)` in degrees, see [`rotation_from_euler`](Self::rotation_from_euler).
    pub fn euler(self) -> Vec3 {
        let (yaw, pitch, roll) = self.rotation.to_euler(EulerRot::YXZ);
        Vec3::new(pitch, yaw, roll).map(f32::to_degrees)
    }

    /// The rotation for `(pitch, yaw, roll)` in degrees, about the entity's own Y, then X, then Z axis.
    pub fn rotation_from_euler(degrees: Vec3) -> Quat {
        let [pitch, yaw, roll] = degrees.map(f32::to_radians).to_array();
        Quat::from_euler(EulerRot::YXZ, yaw, pitch, roll).normalize()
    }
}

impl Blendable for Transform3D {
    /// Linear for position and scale. The rotation takes the shorter way round.
    fn blend(from: Self, to: Self, t: f32) -> Self {
        if t >= 1.0 || from == to {
            return to;
        }
        Self {
            position: from.position.lerp(to.position, t),
            rotation: from.rotation.lerp(to.rotation, t),
            scale: from.scale.lerp(to.scale, t),
        }
    }
}

/// Where an entity is in its world.
///
/// In 3D this is a matrix, because an unevenly scaled parent shears a turned child, and position,
/// rotation and scale can't say that.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Resolved {
    D2(Transform2D),
    D3(Affine3),
}

/// [`Spatial`] as an entity keeps it. It takes no more room than a [`Transform2D`].
pub(crate) enum Pose {
    None,
    D2(Transform2D),
    D3(Box<Pose3D>),
}

pub(crate) struct Pose3D {
    pub(crate) local: Transform3D,
    /// The local poses of the last two captures. Local, so that a turning parent carries its
    /// children along an arc.
    previous: Transform3D,
    current: Transform3D,
    /// How many of the two may be used, the current one first.
    captured: u8,
    /// What a caller that only knows 2D gets to write to.
    pub(crate) flat: Transform2D,
}

impl Pose3D {
    pub(crate) fn new(local: Transform3D) -> Self {
        Self { local, previous: local, current: local, captured: 0, flat: Transform2D::default() }
    }

    /// Returns whether [`at`](Self::at) may give something else than before.
    pub(crate) fn capture(&mut self) -> bool {
        let before = self.is_between();
        self.previous = if self.captured == 0 { self.local } else { self.current };
        self.current = self.local;
        self.captured = (self.captured + 1).min(2);
        before || self.is_between()
    }

    /// Whether [`at`](Self::at) depends on `alpha`.
    fn is_between(&self) -> bool {
        self.captured == 2 && self.previous != self.current
    }

    /// Whether another capture would leave it as it is.
    pub(crate) fn is_settled(&self) -> bool {
        let bits = |pose: &Transform3D| {
            let (position, rotation, scale) = (pose.position, pose.rotation, pose.scale);
            (position.to_array().map(f32::to_bits), rotation.to_array().map(f32::to_bits), scale.to_array().map(f32::to_bits))
        };
        self.captured == 2 && bits(&self.previous) == bits(&self.current)
    }

    /// The next capture starts afresh, with nothing to blend from.
    pub(crate) fn forget_captures(&mut self) {
        self.captured = 0;
    }

    pub(crate) fn position(&self, alpha: f32) -> Transform3D {
        match self.captured {
            0 => self.local,
            1 => self.current,
            _ => Blendable::blend(self.previous, self.current, alpha.clamp(0.0, 1.0)),
        }
    }
}

impl Pose {
    pub(crate) fn get(&self) -> Spatial {
        match self {
            Self::None => Spatial::None,
            Self::D2(pose) => Spatial::D2(*pose),
            Self::D3(pose) => Spatial::D3(pose.local),
        }
    }

    pub(crate) fn is_between(&self) -> bool {
        matches!(self, Self::D3(pose) if pose.is_between())
    }

    /// An entity that is 3D already keeps its memory.
    pub(crate) fn set(&mut self, spatial: Spatial) {
        match (self, spatial) {
            (Self::D3(pose), Spatial::D3(local)) => pose.local = local,
            (pose, Spatial::None) => *pose = Self::None,
            (pose, Spatial::D2(local)) => *pose = Self::D2(local),
            (pose, Spatial::D3(local)) => *pose = Self::D3(Box::new(Pose3D::new(local))),
        }
    }
}

impl Entity {
    /// The local 3D pose, `None` for an entity that is not in 3D.
    pub fn transform3d(&self) -> Option<&Transform3D> {
        match &self.spatial {
            Pose::D3(pose) => Some(&pose.local),
            _ => None,
        }
    }

    /// The local 3D pose to change. Frames blend towards the new one. After a jump, call
    /// [`World::snap`]. An entity with no pose gets one, and a 2D entity stays as it is and gives `None`.
    pub fn transform3d_mut(&mut self) -> Option<&mut Transform3D> {
        if matches!(self.spatial, Pose::None) {
            self.spatial.set(Spatial::D3(Transform3D::default()));
        }
        match &mut self.spatial {
            Pose::D3(pose) => Some(&mut pose.local),
            _ => None,
        }
    }
}

impl World {
    /// Where the entity is in the 3D world. One without a 3D pose is where its parent is.
    pub fn world_matrix(&self, id: EntityId) -> Option<Affine3> {
        self.compose(id, |pose| pose.local)
    }

    /// The matrix to draw with, `alpha` of the way between the last two calls of
    /// [`capture_transforms`](Self::capture_transforms).
    pub fn interpolated_matrix(&self, id: EntityId, alpha: f32) -> Option<Affine3> {
        self.compose(id, |pose| pose.position(alpha))
    }

    /// Where the entity is, in the kind of world it is in.
    pub fn resolved(&self, id: EntityId) -> Option<Resolved> {
        match self.entity(id)?.spatial {
            Pose::D3(_) => self.world_matrix(id).map(Resolved::D3),
            _ => self.transform(id).map(Resolved::D2),
        }
    }

    /// Moves a 3D entity to `matrix` in the world by changing its local pose. `false`, with nothing
    /// changed, when it is not in 3D or when no local pose puts it there: its parent is flat, or the
    /// result would be sheared.
    pub fn set_world_matrix(&mut self, id: EntityId, matrix: Affine3) -> bool {
        let Some(entity) = self.entity(id).filter(|entity| entity.transform3d().is_some()) else {
            return false;
        };
        let Some(local) = self.local_pose_under(entity.parent, matrix) else {
            return false;
        };
        *self.entity_mut(id).and_then(Entity::transform3d_mut).expect("checked above") = local;
        true
    }

    /// The local pose that puts a child of `parent` at `matrix` in the world, `None` when there is none.
    pub fn local_pose_under(&self, parent: Option<EntityId>, matrix: Affine3) -> Option<Transform3D> {
        let Some(parent) = parent else {
            return Transform3D::from_matrix(matrix);
        };
        let parent = self.world_matrix(parent)?;
        if !parent.matrix3.determinant().is_normal() {
            return None;
        }
        Transform3D::from_matrix(parent.inverse() * matrix)
    }

    /// Frames show the entity and everything under it where it is from now on, and don't blend from
    /// where it was. For a jump.
    pub fn snap(&mut self, id: EntityId) -> bool {
        let known = self.contains(id);
        if known {
            self.invalidate_transform_samples(id);
        }
        known
    }

    fn compose(&self, id: EntityId, pose: impl Fn(&Pose3D) -> Transform3D) -> Option<Affine3> {
        let matrix = |entity: &Entity| match &entity.spatial {
            Pose::D3(p) => Some(pose(p).matrix()),
            _ => None,
        };
        let entity = self.entity(id)?;
        let Some(parent) = entity.parent else {
            return Some(matrix(entity).unwrap_or(Affine3::IDENTITY));
        };
        // From the root down, so a child gets bit for bit what its parent's matrix gives.
        let mut path = IdStack::default();
        path.push(id);
        let mut next = Some(parent);
        while let Some(id) = next {
            path.push(id);
            next = self.entity(id)?.parent;
        }
        let mut world: Option<Affine3> = None;
        while let Some(id) = path.pop() {
            if let Some(local) = matrix(self.entity(id)?) {
                world = Some(world.map_or(local, |world| world * local));
            }
        }
        Some(world.unwrap_or(Affine3::IDENTITY))
    }
}
