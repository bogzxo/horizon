//! Volumetric fog and aerial perspective (plan section 7.5). Slot 4C fills it.

use crate::frame::FrameContext;
use crate::pass::PassDesc;
use crate::resources::Gpu;

pub const PASSES: &[PassDesc] = &[];

pub struct Fog;

impl Fog {
    pub fn new(_gpu: &Gpu) -> Self {
        Self
    }
    /// Leaves `ViewResources::fog` and lays it over the HDR colour.
    pub fn record(&mut self, _ctx: &mut FrameContext<'_>) {}
}
