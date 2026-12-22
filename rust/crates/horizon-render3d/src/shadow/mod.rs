//! Virtual shadow pages (plan section 7.2). Slot 3B fills it: mark, allocate, cull and draw.

use crate::frame::FrameContext;
use crate::pass::PassDesc;
use crate::resources::Gpu;

pub const PASSES: &[PassDesc] = &[];

pub struct Shadow;

impl Shadow {
    pub fn new(_gpu: &Gpu) -> Self {
        Self
    }
    /// Leaves the atlas, the page table and the shadow views in `SceneResources`.
    pub fn record(&mut self, _ctx: &mut FrameContext<'_>) {}
}
