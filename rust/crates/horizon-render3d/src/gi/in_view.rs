//! Which probes light what the views show. While a scene starts those get their light before all others.
//!
//! They aren't the nearest ones. The room behind the window of a house across the street is in full view, and a thousand probes stand in
//! the street before it. So a small pass goes through the depth of each view and marks the probes around its surfaces, and the processor
//! reads the marks a few frames later.

use std::sync::atomic::Ordering;

use glam::IVec3;

use super::{Field, Stage};
use crate::frame::FrameContext;
use crate::renderer::Late;
use crate::resources::{Gpu, storage_buffer};
use crate::sky::bind;

/// Frames for which the first group of probes waits for the marks at most. A view that nobody draws never makes any.
const PATIENCE: u32 = 8;
/// Frames after which the marks are made again, as the camera may be somewhere else.
const AGAIN: u32 = 30;
/// Pixels along each side of a group of the pass, `APART` in in_view.wgsl eight times.
const PIXELS: u32 = 48;

#[derive(Default)]
pub struct InView {
    /// A bit for each probe on the GPU, and their copy, for the field of this generation.
    bits: Option<(u64, horizon_gpu::Buffer, Late)>,
    /// The views of this frame make marks.
    asks: bool,
    /// Frames since they last did.
    old: u32,
    waited: u32,
    /// What came last, and the generation of the field it is about.
    marks: Option<(u64, Marks)>,
}

/// The marks of a field.
pub struct Marks(Vec<u32>);

impl Marks {
    pub fn has(&self, index: u32) -> bool {
        self.0.get(index as usize / 32).is_some_and(|word| word >> (index % 32) & 1 != 0)
    }
}

impl InView {
    /// Takes in what has come, and has the views make new marks from time to time. Comes ahead of the views in each frame of a start.
    pub fn follow(&mut self, gpu: &Gpu, field: &Field) {
        let count: u32 = field.grids.iter().map(super::Grid::len).sum();
        if self.bits.as_ref().is_none_or(|(generation, ..)| *generation != field.generation) {
            let bytes = u64::from(count.div_ceil(32).max(1)) * 4;
            let copy = Late::new(gpu, "probes in view read-back", bytes);
            self.bits = Some((field.generation, storage_buffer(gpu, "probes in view", bytes), copy));
            (self.asks, self.old, self.waited) = (false, AGAIN, 0);
        }
        let Some((generation, bits, copy)) = &self.bits else { return };
        if copy.state() == Late::RECORDED {
            self.asks = false;
            copy.map();
        }
        if let Some(Some(marks)) = copy.take(|bytes| Marks(bytemuck::pod_collect_to_vec(bytes))) {
            // A view that shows nothing but the sky says nothing.
            self.marks = marks.0.iter().any(|word| *word != 0).then_some((*generation, marks));
        }
        self.old = self.old.saturating_add(1);
        if self.old > AGAIN && !self.asks && copy.state() == Late::FREE {
            gpu.queue.write_buffer(bits, 0, &vec![0; bits.size() as usize]);
            (self.asks, self.old) = (true, 0);
        }
    }

    /// Whether the first group may be chosen: the marks are there, or nobody makes any.
    pub fn has_come(&mut self, field: &Field) -> bool {
        self.waited = self.waited.saturating_add(1);
        self.of(field).is_some() || self.waited > PATIENCE
    }

    pub fn of(&self, field: &Field) -> Option<&Marks> {
        self.marks.as_ref().filter(|(generation, _)| *generation == field.generation).map(|(_, marks)| marks)
    }

    /// Marks the probes of a view, on top of those of the other views of this frame.
    pub fn record(&mut self, ctx: &mut FrameContext<'_>, stage: &Stage, volumes: horizon_gpu::BindingResource<'_>) {
        let Some((_, bits, copy)) = self.bits.as_ref().filter(|_| self.asks) else { return };
        let entries = [
            (0, ctx.targets.uniform.as_entire_binding()),
            (1, horizon_gpu::BindingResource::TextureView(&ctx.targets.depth.view)),
            (2, volumes),
            (3, bits.as_entire_binding()),
        ];
        let group = bind(ctx.gpu, "probes in view", &stage.layouts[0], &entries);
        let [width, height] = ctx.targets.size;
        let pass = ctx.encoder.compute("probes in view");
        pass.set_pipeline(&stage.pipeline);
        pass.set_bind_group(0, &group, &[]);
        pass.dispatch_workgroups(width.div_ceil(PIXELS), height.div_ceil(PIXELS), 1);
        ctx.encoder.copy_buffer_to_buffer(bits, 0, &copy.buffer, 0, bits.size());
        copy.state.store(Late::RECORDED, Ordering::Release);
    }
}

/// A probe by its volume and its place in the grid of that.
pub type Cell = (usize, IVec3);

/// Some of `waiting` that stand as far as they can from all that have `begun` and from each other, so that as few as possible reach through
/// all of them. Those that come first are taken first. Gives their places in the list.
pub fn stand_apart(waiting: &[Cell], begun: &[Cell], count: usize) -> Vec<usize> {
    let mut taken: Vec<usize> = vec![];
    for apart in [8, 6, 4, 3, 2, 1] {
        let is_far = |a: &Cell, b: &Cell| a.0 != b.0 || (a.1 - b.1).abs().max_element() >= apart;
        for (at, cell) in waiting.iter().enumerate() {
            if taken.len() >= count {
                return taken;
            }
            if begun.iter().chain(taken.iter().map(|at| &waiting[*at])).all(|other| is_far(cell, other)) {
                taken.push(at);
            }
        }
    }
    taken
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn few_probes_reach_from_the_street_into_the_room_behind_a_window() {
        // A street of 16 by 8 cells and a small room at its far end, the nearest ones first.
        let street = (0..16).flat_map(|x| (0..8).map(move |z| (0, IVec3::new(x, 0, z))));
        let room = (18..21).flat_map(|x| (3..6).map(move |z| (0, IVec3::new(x, 0, z))));
        let all: Vec<Cell> = street.chain(room).collect();
        let taken = stand_apart(&all, &[], 12);
        assert_eq!(taken.len(), 12);
        assert!(taken.iter().any(|at| all[*at].1.x >= 18), "{taken:?}");
        // Nobody is far from one of them.
        let nearest = |cell: &Cell| taken.iter().map(|at| (all[*at].1 - cell.1).abs().max_element()).min().unwrap();
        assert!(all.iter().map(nearest).max().unwrap() <= 4, "{taken:?}");
        // The next ones go between them, and another volume is no neighbour.
        let begun: Vec<Cell> = taken.iter().map(|at| all[*at]).collect();
        let next = stand_apart(&all, &begun, 200);
        assert_eq!(next.len(), all.len() - 12);
        assert_eq!(stand_apart(&[(1, IVec3::ZERO)], &[(0, IVec3::ZERO)], 5), [0]);
    }
}
