//! What the shaders say about a frame, on its way back: counters, page requests and stamps. It arrives two
//! or three frames later, and nobody waits for it.

use std::sync::Arc;
use std::sync::atomic::{AtomicU8, Ordering};

use horizon_nanite::gpu::{COUNTER_WORDS, REQUEST_CAP};

use crate::frame::FrameContext;
use crate::resources::Gpu;

const COUNTER_BYTES: u64 = COUNTER_WORDS as u64 * 4;
const REQUEST_BYTES: u64 = REQUEST_CAP as u64 * 8;
/// Copies of one view that may be under way.
const DEPTH: usize = 4;

const FREE: u8 = 0;
const RECORDED: u8 = 1;
const MAPPING: u8 = 2;
const READY: u8 = 3;
const FAILED: u8 = 4;

struct Copy {
    buffer: horizon_gpu::Buffer,
    state: Arc<AtomicU8>,
    view: usize,
    /// How many stamps it holds.
    pages: u32,
    /// Pages there was room for when it was made.
    page_capacity: u32,
}

/// One finished copy.
pub struct Report<'a> {
    pub view: usize,
    pub counters: &'a [u32],
    /// The page and the bits of its error.
    pub requests: &'a [[u32; 2]],
    /// The last frame each page was drawn or asked for.
    pub stamps: &'a [u32],
}

#[derive(Default)]
pub struct ReadBack {
    copies: Vec<Copy>,
}

impl ReadBack {
    /// Copies this view's counters and requests, and after the last view the stamps of all.
    pub fn record(&mut self, ctx: &mut FrameContext<'_>, pages: u32) {
        let page_capacity = ctx.scene.capacity.virtual_pages;
        let free = |copy: &Copy| copy.state.load(Ordering::Acquire) == FREE && copy.page_capacity == page_capacity;
        let at = self.copies.iter().position(free).or_else(|| {
            // With every copy under way this frame has none. The next one asks for the same pages again.
            (self.copies.len() < DEPTH * ctx.world.views.len()).then(|| {
                self.copies.push(Copy {
                    buffer: ctx.gpu.device.create_buffer(&horizon_gpu::BufferDescriptor {
                        label: Some("stream read-back"),
                        size: COUNTER_BYTES + REQUEST_BYTES + u64::from(page_capacity) * 4,
                        usage: horizon_gpu::BufferUsages::MAP_READ | horizon_gpu::BufferUsages::COPY_DST,
                        mapped_at_creation: false,
                    }),
                    state: Arc::new(AtomicU8::new(FREE)),
                    view: 0,
                    pages: 0,
                    page_capacity,
                });
                self.copies.len() - 1
            })
        });
        let Some(copy) = at.map(|at| &mut self.copies[at]) else { return };
        copy.view = ctx.view_index;
        copy.pages = if ctx.view_index + 1 == ctx.world.views.len() { pages } else { 0 };
        let scene = &*ctx.scene;
        ctx.encoder.copy_buffer_to_buffer(&scene.counters, 0, &copy.buffer, 0, COUNTER_BYTES);
        ctx.encoder.copy_buffer_to_buffer(&scene.requests, 0, &copy.buffer, COUNTER_BYTES, REQUEST_BYTES);
        if copy.pages > 0 {
            let (from, to) = (u64::from(page_capacity) * 4, COUNTER_BYTES + REQUEST_BYTES);
            ctx.encoder.copy_buffer_to_buffer(&scene.page_table, from, &copy.buffer, to, u64::from(copy.pages) * 4);
        }
        copy.state.store(RECORDED, Ordering::Release);
    }

    /// Hands over every copy that is there. Copies of the frame before are submitted by now, so this is
    /// also when they are mapped: a buffer that is being mapped can't be part of a submission.
    pub fn take(&mut self, gpu: &Gpu, mut each: impl FnMut(Report<'_>)) {
        for copy in &self.copies {
            if copy.state.load(Ordering::Acquire) == RECORDED {
                copy.state.store(MAPPING, Ordering::Release);
                let state = copy.state.clone();
                copy.buffer.map_async(horizon_gpu::MapMode::Read, .., move |result| {
                    state.store(if result.is_ok() { READY } else { FAILED }, Ordering::Release);
                });
            }
        }
        // Lets the callbacks run. An error is a lost device, which the owner of the device sees as well.
        let _ = horizon_graphics::poll(&gpu.device, horizon_gpu::PollType::Poll);
        for copy in &self.copies {
            match copy.state.load(Ordering::Acquire) {
                READY => {
                    if let Ok(bytes) = copy.buffer.get_mapped_range(..) {
                        let words: &[u32] = bytemuck::cast_slice(&bytes);
                        let (counters, rest) = words.split_at(COUNTER_WORDS as usize);
                        let (requests, stamps) = rest.split_at(REQUEST_CAP as usize * 2);
                        each(Report {
                            view: copy.view,
                            counters,
                            requests: bytemuck::cast_slice(requests),
                            stamps: &stamps[..copy.pages as usize],
                        });
                    }
                    copy.buffer.unmap();
                }
                FAILED => {}
                _ => continue,
            }
            copy.state.store(FREE, Ordering::Release);
        }
    }
}
