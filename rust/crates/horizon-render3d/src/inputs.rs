//! What the processor tells the shaders anew in every frame, a few hundred bytes for each step.
//!
//! `Queue::write_buffer` makes a buffer on the card for every call, and gives it back when the frame is done. That was more than
//! half of the time in which a frame is recorded. So the small uniforms of all steps are places in one buffer. They are written
//! into a copy of it in memory, and that goes to the card once for a view, before its commands.

use std::ops::Range;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use crate::resources::Gpu;

/// Of a buffer that many share. Whatever has more than a sixteenth of it gets one of its own, so that a few bytes that change
/// don't take many others along.
const SHARED: u64 = 64 << 10;
/// Where a uniform may begin, by the default limits of wgpu.
const STEP: u64 = 256;

struct Block {
    buffer: horizon_gpu::Buffer,
    bytes: Vec<u8>,
    /// What the card doesn't have yet.
    fresh: Range<usize>,
    places: Places,
}

/// Which places of a block are given out.
#[derive(Default)]
struct Places {
    /// In their order.
    taken: Vec<Range<u64>>,
    /// Those of them that nobody has any more. Commands that were recorded before may still read them, and they see what is there
    /// when they run. So nobody else gets them before those commands are submitted.
    left: Vec<Range<u64>>,
}

impl Places {
    fn take(&mut self, bytes: u64, room: u64) -> Option<Range<u64>> {
        let (place, at) = gap(&self.taken, bytes, room)?;
        self.taken.insert(place, at.clone());
        Some(at)
    }

    fn free(&mut self) {
        for one in self.left.drain(..) {
            self.taken.retain(|other| *other != one);
        }
    }
}

/// All blocks of a device. Clones are the same ones.
#[derive(Clone, Default)]
pub struct Inputs(Arc<Mutex<Vec<Block>>>);

/// A place for one uniform. When this is dropped the place is given back, by the next [`Inputs::free`].
pub struct Input {
    all: Inputs,
    block: usize,
    buffer: horizon_gpu::Buffer,
    at: Range<u64>,
}

impl Inputs {
    fn blocks(&self) -> MutexGuard<'_, Vec<Block>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Gives out again what was dropped. Has to be called while no commands wait to be submitted.
    pub fn free(&self) {
        self.blocks().iter_mut().for_each(|block| block.places.free());
    }

    /// Sends what was written since the last time. Has to come before the commands that read it are submitted.
    pub fn send(&self, queue: &horizon_gpu::Queue) {
        for block in self.blocks().iter_mut() {
            let fresh = std::mem::take(&mut block.fresh);
            if !fresh.is_empty() {
                queue.write_buffer(&block.buffer, fresh.start as u64, &block.bytes[fresh]);
            }
        }
    }
}

/// The first gap of so many bytes between places that are taken.
fn gap(taken: &[Range<u64>], bytes: u64, room: u64) -> Option<(usize, Range<u64>)> {
    let mut start = 0;
    for (number, one) in taken.iter().enumerate() {
        if start + bytes <= one.start {
            return Some((number, start..start + bytes));
        }
        start = one.end.next_multiple_of(STEP);
    }
    (start + bytes <= room).then(|| (taken.len(), start..start + bytes))
}

fn join(one: &Range<usize>, other: Range<usize>) -> Range<usize> {
    if one.is_empty() { other } else { one.start.min(other.start)..one.end.max(other.end) }
}

impl Input {
    /// Holds 0 until something is written.
    pub fn new(gpu: &Gpu, bytes: u64) -> Self {
        let all = gpu.inputs.clone();
        let mut blocks = all.blocks();
        let shares = bytes <= SHARED / 16;
        let found = blocks.iter_mut().enumerate().find_map(|(number, block)| {
            let room = block.bytes.len() as u64;
            // One that somebody had alone is good for the same size again.
            let fits = if room == SHARED { shares } else { room == bytes };
            fits.then(|| block.places.take(bytes, room)).flatten().map(|at| (number, at))
        });
        let (number, at) = found.unwrap_or_else(|| {
            use horizon_gpu::BufferUsages as U;
            let size = if shares { SHARED } else { bytes };
            let buffer = gpu.device.create_buffer(&horizon_gpu::BufferDescriptor {
                label: Some("inputs of the steps"),
                size,
                usage: U::UNIFORM | U::COPY_DST | U::COPY_SRC,
                mapped_at_creation: false,
            });
            let places = Places { taken: vec![0..bytes], left: vec![] };
            blocks.push(Block { buffer, bytes: vec![0; size as usize], fresh: 0..0, places });
            (blocks.len() - 1, 0..bytes)
        });
        let block = &mut blocks[number];
        let bytes = at.start as usize..at.end as usize;
        // What the last one left there.
        block.bytes[bytes.clone()].fill(0);
        block.fresh = join(&block.fresh, bytes);
        let buffer = block.buffer.clone();
        drop(blocks);
        Self { all, block: number, buffer, at }
    }

    pub fn of<T>(gpu: &Gpu) -> Self {
        Self::new(gpu, size_of::<T>() as u64)
    }

    pub fn binding(&self) -> horizon_gpu::BindingResource<'_> {
        let size = horizon_gpu::BufferSize::new(self.size());
        horizon_gpu::BindingResource::Buffer(horizon_gpu::BufferBinding { buffer: &self.buffer, offset: self.at.start, size })
    }

    pub fn size(&self) -> u64 {
        self.at.end - self.at.start
    }

    /// Puts something into it from this byte on, for [`Inputs::send`]. What is there already isn't sent again.
    pub fn write(&self, from: u64, new: &[u8]) {
        let start = (self.at.start + from) as usize;
        let place = start..start + new.len();
        assert!(place.end as u64 <= self.at.end, "{} bytes from {from} on in {}", new.len(), self.size());
        let mut blocks = self.all.blocks();
        let block = &mut blocks[self.block];
        if block.bytes[place.clone()] != *new {
            block.bytes[place.clone()].copy_from_slice(new);
            block.fresh = join(&block.fresh, place);
        }
    }

    /// Writes all of it at this place of the commands, for views that share a submission.
    pub fn write_now(&self, belt: &mut horizon_gpu::util::StagingBelt, encoder: &mut horizon_gpu::CommandEncoder, new: &[u8]) {
        assert!(new.len() as u64 <= self.size());
        put(belt, encoder, &self.buffer, self.at.start, new);
        // The next one may be the same as the last that was sent, and still has to be sent.
        let start = self.at.start as usize;
        let mut blocks = self.all.blocks();
        let block = &mut blocks[self.block];
        block.bytes[start..start + new.len()].copy_from_slice(new);
    }

    /// Records a copy of all of it to the beginning of another buffer.
    pub fn copy_to(&self, encoder: &mut horizon_gpu::CommandEncoder, other: &horizon_gpu::Buffer) {
        encoder.copy_buffer_to_buffer(&self.buffer, self.at.start, other, 0, self.size());
    }
}

/// Writes at this place of the commands. `StagingBelt::write_buffer` does the same, but it panics when the card was lost since the
/// last frame. Then nothing of this is drawn, and the next card makes everything anew.
pub(crate) fn put(
    belt: &mut horizon_gpu::util::StagingBelt,
    encoder: &mut horizon_gpu::CommandEncoder,
    buffer: &horizon_gpu::Buffer,
    at: u64,
    new: &[u8],
) {
    let Some(size) = horizon_gpu::BufferSize::new(new.len() as u64) else { return };
    let from = belt.allocate(size, horizon_gpu::BufferSize::MIN);
    if let Ok(mut bytes) = from.get_mapped_range_mut() {
        bytes.copy_from_slice(new);
        encoder.copy_buffer_to_buffer(from.buffer(), from.offset(), buffer, at, size.get());
    }
}

impl Drop for Input {
    fn drop(&mut self) {
        let mut blocks = self.all.blocks();
        blocks[self.block].places.left.push(self.at.clone());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn places_are_found_between_others() {
        let taken = [0..100, 512..700];
        assert_eq!(gap(&[], 100, SHARED), Some((0, 0..100)));
        assert_eq!(gap(&taken, 200, SHARED), Some((1, 256..456)));
        assert_eq!(gap(&taken, 300, SHARED), Some((2, 768..1068)));
        assert_eq!(gap(&taken, 300, 1024), None);
        assert_eq!(gap(&taken[1..], 512, SHARED), Some((0, 0..512)));
    }

    /// A step may drop its input behind the commands that read it, and the step after it asks for one of the same size.
    #[test]
    fn a_place_that_was_left_waits_for_the_commands() {
        let mut places = Places::default();
        let one = places.take(100, SHARED).unwrap();
        places.left.push(one.clone());
        let two = places.take(100, SHARED).unwrap();
        assert_ne!(one, two);
        places.free();
        assert_eq!(places.take(100, SHARED), Some(one));
        assert_eq!(places.taken.len(), 2);
    }

    #[test]
    fn all_that_is_new_is_sent_and_nothing_twice() {
        assert_eq!(join(&(0..0), 512..600), 512..600);
        assert_eq!(join(&(512..600), 0..4), 0..600);
        assert_eq!(join(&(0..600), 100..200), 0..600);
    }
}
