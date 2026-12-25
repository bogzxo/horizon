//! The encoder of a view, with a pass that one step leaves open for the next.
//!
//! What a pass costs the processor is mostly its beginning and its end: wgpu makes a list of every buffer and texture there is,
//! and closes the command list of the card before it and behind it. Dispatches in one pass see what the ones before them wrote,
//! as wgpu puts the barriers between them, so most steps of a frame have no reason to begin one of their own. The same goes for
//! steps that draw over the whole picture one after the other.

use std::ops::{Deref, DerefMut};

use crate::closing::Closing;
use crate::resources::{Gpu, ViewResources};
use crate::sky::begin_over_hdr;
use crate::trial::{CLOSE_APART, FEW_PASSES};

enum Open {
    Compute(wgpu::ComputePass<'static>),
    OverHdr(wgpu::RenderPass<'static>),
}

/// Stands for the encoder everywhere. Whoever asks for the encoder itself, for a copy or another pass, closes the one that is open.
pub struct Commands<'a> {
    // Before the encoder, which is locked for as long as the pass is there.
    open: Option<Open>,
    encoder: &'a mut wgpu::CommandEncoder,
    gpu: &'a Gpu,
    /// Where parts of the frame go that others close, and how often a step has asked for a pass or the encoder since the last one.
    closing: Option<&'a mut Closing>,
    asked: u32,
}

impl<'a> Commands<'a> {
    pub fn new(gpu: &'a Gpu, encoder: &'a mut wgpu::CommandEncoder) -> Self {
        Self { open: None, encoder, gpu, closing: None, asked: 0 }
    }

    /// Lets [`cut`](Self::cut) end a part of the frame.
    pub(crate) fn in_parts(mut self, closing: &'a mut Closing) -> Self {
        self.closing = Some(closing);
        self
    }

    /// Between two steps: leaves what was recorded to another thread if it is enough, by `close_apart` in trial.rs.
    pub(crate) fn cut(&mut self) {
        let enough = CLOSE_APART.get() as u32;
        if let Some(closing) = &mut self.closing
            && enough > 0
            && self.asked >= enough
        {
            self.asked = 0;
            self.open = None;
            closing.cut(self.gpu, self.encoder);
        }
    }

    /// The pass that is open, or a new one with this label. Pipelines and bind groups of other steps may still be set in it, so
    /// a step sets all that its shaders want.
    pub fn compute(&mut self, label: &str) -> &mut wgpu::ComputePass<'static> {
        self.asked += 1;
        if !FEW_PASSES.on() || !matches!(self.open, Some(Open::Compute(_))) {
            self.open = None;
            let what = wgpu::ComputePassDescriptor { label: Some(label), timestamp_writes: None };
            self.open = Some(Open::Compute(self.encoder.begin_compute_pass(&what).forget_lifetime()));
        }
        match &mut self.open {
            Some(Open::Compute(pass)) => pass,
            _ => unreachable!("it was opened above"),
        }
    }

    /// The same for a pass that draws over the HDR image, see [`begin_over_hdr`]. `targets` are always those of the view.
    pub(crate) fn over_hdr(&mut self, targets: &ViewResources, label: &str) -> &mut wgpu::RenderPass<'static> {
        self.asked += 1;
        if !FEW_PASSES.on() || !matches!(self.open, Some(Open::OverHdr(_))) {
            self.open = None;
            self.open = Some(Open::OverHdr(begin_over_hdr(self.encoder, targets, label).forget_lifetime()));
        }
        match &mut self.open {
            Some(Open::OverHdr(pass)) => pass,
            _ => unreachable!("it was opened above"),
        }
    }
}

/// Whoever has the encoder back may submit it.
impl Drop for Commands<'_> {
    fn drop(&mut self) {
        self.gpu.inputs.send(&self.gpu.queue);
    }
}

impl Deref for Commands<'_> {
    type Target = wgpu::CommandEncoder;

    fn deref(&self) -> &wgpu::CommandEncoder {
        self.encoder
    }
}

impl DerefMut for Commands<'_> {
    fn deref_mut(&mut self) -> &mut wgpu::CommandEncoder {
        self.asked += 1;
        self.open = None;
        self.encoder
    }
}
