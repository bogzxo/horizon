//! Reflection probes and screen-space reflections (plan section 7.4). Slot 4B fills it.

use crate::frame::FrameContext;
use crate::pass::PassDesc;
use crate::resources::Gpu;

pub const PASSES: &[PassDesc] = &[];

pub struct Probe;

impl Probe {
    pub fn new(_gpu: &Gpu) -> Self {
        Self
    }
    /// Leaves `ViewResources::reflections`.
    pub fn record(&mut self, _ctx: &mut FrameContext<'_>) {}
}
