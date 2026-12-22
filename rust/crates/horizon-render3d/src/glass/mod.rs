//! Glass layers (plan section 7.8). Slot 4B fills it.

use crate::frame::FrameContext;
use crate::pass::PassDesc;
use crate::resources::Gpu;

pub const PASSES: &[PassDesc] = &[];

pub struct Glass;

impl Glass {
    pub fn new(_gpu: &Gpu) -> Self {
        Self
    }
    pub fn record(&mut self, _ctx: &mut FrameContext<'_>) {}
}
