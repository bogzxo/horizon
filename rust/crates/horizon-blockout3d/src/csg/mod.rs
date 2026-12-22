//! Boolean operations between closed meshes, exact on the 2⁻¹⁴ m grid. Slot 3F fills [`combine`].

use glam::Affine3A;
use horizon_mesh3d::TriMesh;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
pub enum CsgOperation {
    Subtract,
    Union,
}

/// One child block that acts on its parent. Operands apply in the order they are given.
#[derive(Clone, Debug)]
pub struct CsgOperand {
    /// For messages.
    pub name: String,
    pub operation: CsgOperation,
    pub mesh: TriMesh,
    /// From the operand's space to the parent's.
    pub transform: Affine3A,
}

#[derive(Clone, Debug, PartialEq, thiserror::Error)]
pub enum CsgError {
    /// The last good mesh stays in use.
    #[error("{operand}: the result is not a closed surface")]
    NotClosed { operand: String },
    #[error("CSG is not built yet")]
    NotBuilt,
}

/// Applies `operands` to `base` and returns one closed mesh.
pub fn combine(base: &TriMesh, operands: &[CsgOperand]) -> Result<TriMesh, CsgError> {
    if operands.is_empty() { Ok(base.clone()) } else { Err(CsgError::NotBuilt) }
}
