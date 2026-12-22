//! The meshes of the block shapes and their keys. Slot 1G fills it; until then blocks have no triangles.

use glam::Vec3;
use horizon_mesh3d::TriMesh;

use crate::{BlockKey, BlockSpec};

pub(crate) fn canonical(_spec: &BlockSpec) -> (BlockKey, Vec3) {
    (BlockKey::default(), Vec3::ONE)
}

pub(crate) fn mesh(_spec: &BlockSpec) -> TriMesh {
    TriMesh::default()
}
