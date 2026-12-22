//! Simple closed shapes, centred on the origin. Slot 1A fills them; until then each is an empty mesh.

use glam::Vec3;

use crate::TriMesh;

/// A box with flat faces and one UV square a face.
pub fn cuboid(_size: Vec3) -> TriMesh {
    TriMesh::default()
}

/// A sphere of `sides` segments around and half as many from pole to pole.
pub fn sphere(_radius: f32, _sides: u16) -> TriMesh {
    TriMesh::default()
}

/// A cylinder along Y with flat caps.
pub fn cylinder(_radius: f32, _height: f32, _sides: u16) -> TriMesh {
    TriMesh::default()
}

/// A flat square grid facing up, `cells` quads a side.
pub fn plane(_size: f32, _cells: u16) -> TriMesh {
    TriMesh::default()
}
