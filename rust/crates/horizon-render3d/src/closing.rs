//! Closes the commands of a frame on several threads.
//!
//! wgpu only notes down what is recorded. It checks and translates all of it when the encoder is closed, and that takes the
//! processor longer than the recording. Encoders are closed independently of each other, so a frame that is cut into a few has some
//! of them closed while the rest is still being recorded.
//!
//! All parts go to the card together, at the end of [`Render3D::encode`](crate::Render3D::encode) and in the order in which they
//! were recorded. What the caller had recorded before is in the first of them, and what they record afterwards comes behind the last.
//!
//! With `hand_early` in [`trial`](crate::trial) they go one after the other, each as soon as it is closed. The card begins with the
//! first while the others are still being closed. None goes before the whole frame is recorded, because what
//! [`Queue::write_buffer`](horizon_gpu::Queue::write_buffer) writes has to be there before the first of them.

use std::any::Any;
use std::panic::{AssertUnwindSafe, catch_unwind, resume_unwind};
use std::sync::mpsc::Sender;
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};

use crate::resources::Gpu;

enum State {
    Open(horizon_gpu::CommandEncoder),
    /// Somebody is closing it, or has fetched it.
    Taken,
    Closed(horizon_gpu::CommandBuffer),
    Failed(Box<dyn Any + Send>),
}

struct Part {
    state: Mutex<State>,
    closed: Condvar,
}

impl Part {
    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Closes it on this thread, unless another one has begun to.
    fn close(&self) {
        let mut state = self.state();
        let encoder = match std::mem::replace(&mut *state, State::Taken) {
            State::Open(encoder) => encoder,
            other => return *state = other,
        };
        drop(state);
        // A program may panic on an error of horizon_gpu, and then nobody may wait for ever.
        let closed = catch_unwind(AssertUnwindSafe(|| encoder.finish()));
        *self.state() = closed.map_or_else(State::Failed, State::Closed);
        self.closed.notify_all();
    }

    fn is_open(&self) -> bool {
        matches!(*self.state(), State::Open(_))
    }

    fn is_closed(&self) -> bool {
        matches!(*self.state(), State::Closed(_))
    }

    /// The commands, once they are closed.
    fn fetch(&self) -> horizon_gpu::CommandBuffer {
        self.close();
        let mut state = self.state();
        loop {
            match std::mem::replace(&mut *state, State::Taken) {
                State::Closed(commands) => return commands,
                State::Failed(why) => {
                    drop(state);
                    resume_unwind(why)
                }
                _ => state = self.closed.wait(state).unwrap_or_else(PoisonError::into_inner),
            }
        }
    }
}

/// The parts of the frame that is being recorded, and the threads that close them.
#[derive(Default)]
pub struct Closing {
    parts: Vec<Arc<Part>>,
    /// One for each thread, which ends when this is dropped. Without a thread everything is closed by whoever submits.
    threads: Vec<Sender<Arc<Part>>>,
    /// How many parts the last frame had.
    pub parts_before: usize,
}

impl Closing {
    /// More of them would close less each and still have to be woken.
    #[cfg(not(target_arch = "wasm32"))]
    const THREADS: usize = 2;

    /// Ends a part here. The encoder goes on empty.
    pub fn cut(&mut self, gpu: &Gpu, encoder: &mut horizon_gpu::CommandEncoder) {
        #[cfg(not(target_arch = "wasm32"))]
        if self.threads.is_empty() {
            self.threads.extend((0..Self::THREADS).filter_map(|_| thread()));
        }
        let part = self.take(gpu, encoder);
        if !self.threads.is_empty() {
            let next = (self.parts.len() - 1) % self.threads.len();
            // If the thread is gone, the part is closed when it is fetched.
            _ = self.threads[next].send(part);
        }
    }

    fn take(&mut self, gpu: &Gpu, encoder: &mut horizon_gpu::CommandEncoder) -> Arc<Part> {
        let empty = gpu.device.create_command_encoder(&horizon_gpu::CommandEncoderDescriptor { label: Some("3D, another part") });
        let state = Mutex::new(State::Open(std::mem::replace(encoder, empty)));
        let part = Arc::new(Part { state, closed: Condvar::new() });
        self.parts.push(part.clone());
        part
    }

    /// Submits all parts and what was recorded since the last cut. Without a cut nothing happens, and the caller submits it all.
    pub fn submit(&mut self, gpu: &Gpu, encoder: &mut horizon_gpu::CommandEncoder) {
        self.parts_before = 0;
        if self.parts.is_empty() {
            return;
        }
        self.take(gpu, encoder);
        self.parts_before = self.parts.len();
        if crate::trial::HAND_EARLY.on() {
            return self.submit_early(gpu);
        }
        // From behind, where the threads haven't begun yet.
        self.parts.iter().rev().for_each(|part| part.close());
        gpu.queue.submit(self.parts.drain(..).map(|part| part.fetch()));
    }

    /// Submits the parts in their order, those that are closed by then together. While the next one isn't, this thread closes another.
    fn submit_early(&mut self, gpu: &Gpu) {
        // Whatever happens, no part of this frame may get into the next one.
        let parts = std::mem::take(&mut self.parts);
        let mut left = &parts[..];
        while !left.is_empty() {
            let ready = left.iter().take_while(|part| part.is_closed()).count();
            if ready == 0 && let Some(part) = left.iter().rev().find(|part| part.is_open()) {
                part.close();
                continue;
            }
            // If none is ready, another thread is at the first, and fetching it waits for that.
            let (now, later) = left.split_at(ready.max(1));
            gpu.queue.submit(now.iter().map(|part| part.fetch()));
            left = later;
        }
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn thread() -> Option<Sender<Arc<Part>>> {
    let (sender, parts) = std::sync::mpsc::channel::<Arc<Part>>();
    let work = move || parts.iter().for_each(|part| part.close());
    std::thread::Builder::new().name("3D commands".into()).spawn(work).ok()?;
    Some(sender)
}
