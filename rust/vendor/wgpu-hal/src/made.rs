//! Horizon: what a program has the driver make while it draws, for a log that says why a frame was slow, and how much memory
//! for uploads DirectX 12 keeps.

use core::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering::Relaxed};
use std::time::Instant;

/// So many MiB for uploads stay allocated on DirectX 12, in one heap in main memory. 0 gives each heap back as soon as it is
/// empty, as wgpu does. The size counts from the first upload on, and later only whether it is 0.
pub static KEEP_UPLOADS: AtomicU32 = AtomicU32::new(0);

/// With more encoders than this that hold memory on DirectX 12, one whose commands are through gives its own back to the driver.
/// 0 keeps it for good, as wgpu does. An `ID3D12CommandAllocator` never gets smaller when it is reset, and wgpu-core keeps every
/// encoder that there ever was, so a program that once had many on their way held the memory of all of them until its end.
pub static KEEP_COMMANDS: AtomicU32 = AtomicU32::new(0);
/// The encoders of all devices that hold memory for commands, whether these are recorded, on their way or through.
pub(crate) static HOLDING: AtomicU32 = AtomicU32::new(0);

/// How many encoders hold memory for commands on DirectX 12.
pub fn holding() -> u32 {
    HOLDING.load(Relaxed)
}

static WATCHED: AtomicBool = AtomicBool::new(false);
static BUFFERS: AtomicU64 = AtomicU64::new(0);
static BUFFER_BYTES: AtomicU64 = AtomicU64::new(0);
static TEXTURES: AtomicU64 = AtomicU64::new(0);
static HEAPS: AtomicU64 = AtomicU64::new(0);
static NANOS: AtomicU64 = AtomicU64::new(0);

/// What was made since the program watches, of all devices.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Made {
    pub buffers: u64,
    pub buffer_bytes: u64,
    pub textures: u64,
    /// Blocks of memory that buffers lie in. Only DirectX 12 counts them.
    pub heaps: u64,
    /// Time to make and to destroy buffers and textures.
    pub nanos: u64,
}

/// Counts from now on, or stops. While it doesn't count, a buffer costs one read of a flag more.
pub fn watch(on: bool) {
    WATCHED.store(on, Relaxed);
}

pub fn so_far() -> Made {
    Made {
        buffers: BUFFERS.load(Relaxed),
        buffer_bytes: BUFFER_BYTES.load(Relaxed),
        textures: TEXTURES.load(Relaxed),
        heaps: HEAPS.load(Relaxed),
        nanos: NANOS.load(Relaxed),
    }
}

/// Adds the time until it is dropped.
pub(crate) struct Timed(Option<Instant>);

impl Drop for Timed {
    fn drop(&mut self) {
        if let Some(started) = self.0 {
            NANOS.fetch_add(started.elapsed().as_nanos() as u64, Relaxed);
        }
    }
}

pub(crate) fn time() -> Timed {
    Timed(WATCHED.load(Relaxed).then(Instant::now))
}

pub(crate) fn buffer(bytes: u64) -> Timed {
    let timed = time();
    if timed.0.is_some() {
        BUFFERS.fetch_add(1, Relaxed);
        BUFFER_BYTES.fetch_add(bytes, Relaxed);
    }
    timed
}

pub(crate) fn texture() -> Timed {
    let timed = time();
    if timed.0.is_some() {
        TEXTURES.fetch_add(1, Relaxed);
    }
    timed
}

#[cfg_attr(not(dx12), allow(dead_code))]
pub(crate) fn heaps(more: u64) {
    if more > 0 {
        HEAPS.fetch_add(more, Relaxed);
    }
}

#[cfg_attr(not(dx12), allow(dead_code))]
pub(crate) fn is_watched() -> bool {
    WATCHED.load(Relaxed)
}
