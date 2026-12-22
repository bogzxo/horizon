//! Colliders of the block shapes. Slot 1G fills it; until then blocks have no collider.

use crate::{BlockCollider, BlockSpec};

pub(crate) fn collider(_spec: &BlockSpec) -> BlockCollider {
    BlockCollider::default()
}
