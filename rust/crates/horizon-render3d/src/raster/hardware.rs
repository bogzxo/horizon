//! Draws the opaque and the masked bin, through [`mesh`](super::mesh) or [`vertex`](super::vertex)
//! as `FrameContext::hardware` says. Slot 1E fills it.

use crate::frame::{FrameContext, Occlusion};
use crate::pass::PassDesc;
use crate::resources::Gpu;

/// Those of the two paths are in their own files.
pub const PASSES: &[PassDesc] = &[];

pub struct Hardware;

impl Hardware {
    pub fn new(_gpu: &Gpu) -> Self {
        Self
    }
    /// The first pass clears the visibility buffer to 0 and the depth to 0.0.
    pub fn record(&mut self, _ctx: &mut FrameContext<'_>, _pass: Occlusion) {}
}
