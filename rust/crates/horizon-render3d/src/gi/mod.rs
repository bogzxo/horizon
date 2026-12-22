//! Global illumination (plan section 7.3). Slot 4A fills it, and 5B adds the screen gather.

use crate::frame::FrameContext;
use crate::pass::PassDesc;
use crate::resources::Gpu;

pub const PASSES: &[PassDesc] = &[];

pub struct Gi;

impl Gi {
    pub fn new(_gpu: &Gpu) -> Self {
        Self
    }
    /// Leaves `ViewResources::indirect`.
    pub fn record(&mut self, _ctx: &mut FrameContext<'_>) {}
}
