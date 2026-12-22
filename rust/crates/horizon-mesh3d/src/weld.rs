//! Joining vertices at the same place, and normals for meshes that come without. Slot 1A fills it.

use crate::TriMesh;

/// Which welded vertex each vertex of a mesh became.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Weld {
    /// One entry a vertex of the mesh, in `0..count`.
    pub welded: Vec<u32>,
    pub count: u32,
}

/// Welds by position alone, bit for bit, so a UV or normal seam is no border. For now nothing is joined.
pub fn weld_positions(mesh: &TriMesh) -> Weld {
    let count = mesh.positions.len() as u32;
    Weld { welded: (0..count).collect(), count }
}

/// Fills `normals` where a mesh has none. For now nothing changes.
pub fn fill_normals(_mesh: &mut TriMesh) {}
