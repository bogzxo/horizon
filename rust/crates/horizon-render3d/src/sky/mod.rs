//! Sky and atmosphere (plan section 7.5). Slot 3A fills it.

use crate::frame::FrameContext;
use crate::pass::{PassDesc, PassKind};
use crate::resources::Gpu;
use crate::shaders::{COMMON, SKY, TYPES};

pub const PASSES: &[PassDesc] = &[
    PassDesc {
        entry: "cs_sky",
        also: &[],
        kind: PassKind::Compute,
        max_storage: 4,
        shader: &[COMMON, TYPES, SKY],
        groups: &[],
    },
];

pub struct Sky;

impl Sky {
    pub fn new(_gpu: &Gpu) -> Self {
        Self
    }
    pub fn record(&mut self, _ctx: &mut FrameContext<'_>) {}
}
