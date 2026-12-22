//! GTAO, TAA, bloom, exposure and the tone map (plan section 7.6). Slot 3C fills it.

use crate::frame::FrameContext;
use crate::pass::{PassDesc, PassKind};
use crate::resources::Gpu;
use crate::shaders::{BLOOM, COMMON, EXPOSURE, GTAO, TAA, TONE_MAP, TYPES};

pub const PASSES: &[PassDesc] = &[
    PassDesc {
        entry: "cs_gtao",
        also: &[],
        kind: PassKind::Compute,
        max_storage: 6,
        shader: &[COMMON, GTAO],
        groups: &[],
    },
    PassDesc {
        entry: "cs_taa",
        also: &[],
        kind: PassKind::Compute,
        max_storage: 4,
        shader: &[COMMON, TAA],
        groups: &[],
    },
    PassDesc {
        entry: "cs_bloom_down",
        also: &[],
        kind: PassKind::Compute,
        max_storage: 4,
        shader: &[COMMON, BLOOM],
        groups: &[],
    },
    PassDesc {
        entry: "cs_bloom_up",
        also: &[],
        kind: PassKind::Compute,
        max_storage: 4,
        shader: &[COMMON, BLOOM],
        groups: &[],
    },
    PassDesc {
        entry: "cs_exposure",
        also: &[],
        kind: PassKind::Compute,
        max_storage: 4,
        shader: &[COMMON, EXPOSURE],
        groups: &[],
    },
    PassDesc {
        entry: "vs_tone_map",
        also: &["fs_tone_map"],
        kind: PassKind::Draw,
        max_storage: 1,
        shader: &[COMMON, TYPES, TONE_MAP],
        groups: &[],
    },
];

pub struct Post;

impl Post {
    pub fn new(_gpu: &Gpu) -> Self {
        Self
    }
    /// Leaves `ViewResources::occlusion`.
    pub fn gtao(&mut self, _ctx: &mut FrameContext<'_>) {}
    pub fn taa(&mut self, _ctx: &mut FrameContext<'_>) {}
    pub fn bloom(&mut self, _ctx: &mut FrameContext<'_>) {}
    pub fn exposure(&mut self, _ctx: &mut FrameContext<'_>) {}
    /// Draws `ViewResources::layer`.
    pub fn tone_map(&mut self, _ctx: &mut FrameContext<'_>) {}
}
