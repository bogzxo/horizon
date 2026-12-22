//! Which meshes and pages are in GPU memory (plan section 4.7). Slot 1C fills it.

use std::sync::Arc;

use crate::frame::FrameContext;
use crate::pass::PassDesc;
use crate::resources::{Gpu, SceneResources};
use crate::{PageJobs, RenderWorld3D};

/// Streaming records copies only.
pub const PASSES: &[PassDesc] = &[];

pub struct Stream;

impl Stream {
    pub fn new(_gpu: &Gpu) -> Self {
        Self
    }

    /// Registers the meshes that are new in `world`, answers the page requests of an earlier frame and
    /// starts reads through `jobs`. Never waits.
    pub fn prepare(
        &mut self,
        _gpu: &Gpu,
        _scene: &mut SceneResources,
        _world: &RenderWorld3D,
        _jobs: &Arc<dyn PageJobs>,
    ) {
    }

    /// Pages that arrived go into the heap, and after them their entries in the page table.
    pub fn upload(&mut self, _ctx: &mut FrameContext<'_>) {}

    /// Copies the requests, stamps and counters to buffers that are mapped later.
    pub fn read_back(&mut self, _ctx: &mut FrameContext<'_>) {}

    /// Levels of the deepest hierarchy that is registered.
    pub fn bvh_levels(&self) -> u32 {
        0
    }
}
