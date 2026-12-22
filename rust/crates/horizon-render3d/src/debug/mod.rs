//! The visualisers (plan section 13.4). Slot 4D fills it.

use crate::frame::FrameContext;
use crate::pass::PassDesc;
use crate::resources::Gpu;

pub const PASSES: &[PassDesc] = &[];

pub struct Debug;

impl Debug {
    pub fn new(_gpu: &Gpu) -> Self {
        Self
    }
    /// Does nothing while `View3D::debug` is `Lit` and culling is not frozen.
    pub fn record(&mut self, _ctx: &mut FrameContext<'_>) {}
}
