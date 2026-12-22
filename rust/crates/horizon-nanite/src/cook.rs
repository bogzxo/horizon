//! From a triangle mesh to a [`NaniteMesh`]: the steps of plan section 4.1 in order. Slot 1B fills it.
//! The distance field comes from [`sdf::build`](crate::sdf::build), which slot 4A fills later.

use horizon_mesh3d::TriMesh;

use crate::{CookError, CookOptions, Jobs, NaniteMesh};

pub(crate) fn cook(mesh: &TriMesh, _options: &CookOptions, _jobs: &dyn Jobs) -> Result<NaniteMesh, CookError> {
    mesh.validate()?;
    Err(CookError::NotBuilt)
}
