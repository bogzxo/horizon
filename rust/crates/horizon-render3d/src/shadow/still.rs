//! Whether shadows can stay as they are. When nothing they depend on has changed, on the CPU and on the GPU, none of
//! the passes runs. The camera's jitter wants other pages in each of its eight frames, so the GPU has to be at rest for
//! that long first.

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use horizon_nanite::gpu::{GpuLight, SUN_SHADOWS};
use wgpu::util::DownloadBuffer;

use crate::resources::Gpu;
use crate::{Camera, RenderWorld3D};

/// Frames without a change before the passes stop.
const CALM: u32 = 8;
/// They run once after this many frames all the same, because finer geometry that arrives changes what pixels want.
const LOOK_AGAIN: u32 = 32;

#[derive(Default)]
pub struct Still {
    views: Vec<(Camera, [u32; 2])>,
    lights: Vec<GpuLight>,
    /// Its direction, and whether it throws shadows.
    sun: ([f32; 3], bool),
    /// The recorded frame that last had something new in it.
    since: u32,
    /// Frames in a row without the passes.
    skipped: u32,
    /// The recorded frame the GPU was last asked about.
    asked: u32,
    /// The recorded frame in the upper half, and how many times in a row a camera had nothing to do by then.
    answer: Arc<AtomicU64>,
}

impl Still {
    /// Takes in what a frame looks at, and says whether it is the same as before.
    pub fn same(&mut self, world: &RenderWorld3D) -> bool {
        let views = world.views.iter().map(|view| (view.camera, crate::view::render_size(view)));
        let sun = (world.environment.sun_direction, world.environment.flags & SUN_SHADOWS != 0);
        let same = !self.views.is_empty() && self.views.iter().copied().eq(views.clone()) && self.lights == world.lights && self.sun == sun;
        if !same {
            self.views.clear();
            self.views.extend(views);
            self.lights.clone_from(&world.lights);
            self.sun = sun;
        }
        same
    }

    /// Something is new in the recorded frame `clock`.
    pub fn stir(&mut self, clock: u32) {
        (self.since, self.skipped) = (clock, 0);
    }

    /// Nothing has been new for a while, and the GPU had nothing left to draw in any of the frames since then.
    pub fn is_calm(&self) -> bool {
        let answer = self.answer.load(Ordering::Acquire);
        let (at, count) = ((answer >> 32) as u32, answer as u32);
        at >= self.since.saturating_add(CALM) && count >= CALM * self.views.len() as u32
    }

    /// Whether this frame needs no passes. `clock` is the last recorded frame, and `calm` the word of `state` that counts.
    pub fn rests(&mut self, gpu: &Gpu, calm: wgpu::BufferSlice<'_>, clock: u32) -> bool {
        if self.asked != clock {
            self.asked = clock;
            let answer = self.answer.clone();
            DownloadBuffer::read_buffer(&gpu.device, &gpu.queue, &calm, move |bytes| {
                // Without an answer the passes go on. The next one comes a frame later.
                if let Ok(bytes) = bytes {
                    let count: u32 = bytemuck::pod_read_unaligned(&bytes[..4]);
                    answer.store(u64::from(clock) << 32 | u64::from(count), Ordering::Release);
                }
            });
        }
        let rests = self.is_calm() && self.skipped < LOOK_AGAIN;
        self.skipped = if rests { self.skipped + 1 } else { 0 };
        rests
    }
}
