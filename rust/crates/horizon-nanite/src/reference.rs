//! The cut on the CPU, for tests. Slot 1B fills it; until then nothing is drawn.

use glam::Vec3;

use crate::NaniteMesh;

pub(crate) fn cut(
    _mesh: &NaniteMesh,
    _camera: Vec3,
    _near: f32,
    _lod_scale: f32,
    _resident: &dyn Fn(u32) -> bool,
) -> Vec<u32> {
    vec![]
}
