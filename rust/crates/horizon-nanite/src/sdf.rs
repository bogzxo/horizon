//! Distance fields of cooked meshes. Slot 4A fills [`build`]; until then every mesh goes without one.

use horizon_mesh3d::TriMesh;

use crate::{Jobs, SdfVolume};

/// `resolution` is `CookOptions::sdf_resolution`. The cooker calls this and stores what it gets.
pub fn build(_mesh: &TriMesh, _resolution: u8, _jobs: &dyn Jobs) -> SdfVolume {
    SdfVolume::default()
}
