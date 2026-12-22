//! Distance functions of the block shapes. Slot 1G fills it; until then every block is infinitely far away.

use glam::Vec3;

use crate::{BlockDistance, BlockSpec};

pub(crate) fn distance(_spec: &BlockSpec) -> BlockDistance {
    BlockDistance::default()
}

pub(crate) fn evaluate(_distance: &BlockDistance, _point: Vec3) -> f32 {
    f32::INFINITY
}
