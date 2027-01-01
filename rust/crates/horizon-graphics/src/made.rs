//! What a program has the driver make while it draws, for a log that says why a frame was slow. The counting itself is in
//! `vendor/horizon-drivers/src/made.rs`. In a browser and on a Mac everything stays 0.

/// What was made since the program watches.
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

impl Made {
    pub fn since(self, before: Self) -> Self {
        Self {
            buffers: self.buffers.saturating_sub(before.buffers),
            buffer_bytes: self.buffer_bytes.saturating_sub(before.buffer_bytes),
            textures: self.textures.saturating_sub(before.textures),
            heaps: self.heaps.saturating_sub(before.heaps),
            nanos: self.nanos.saturating_sub(before.nanos),
        }
    }
}

/// Counts from now on, or stops.
pub fn watch(on: bool) {
    #[cfg(any(windows, target_os = "linux", target_os = "android"))]
    horizon_gpu::made::watch(on);
    #[cfg(not(any(windows, target_os = "linux", target_os = "android")))]
    let _ = on;
}

pub fn so_far() -> Made {
    #[cfg(any(windows, target_os = "linux", target_os = "android"))]
    {
        let horizon_gpu::made::Made { buffers, buffer_bytes, textures, heaps, nanos } = horizon_gpu::made::so_far();
        Made { buffers, buffer_bytes, textures, heaps, nanos }
    }
    #[cfg(not(any(windows, target_os = "linux", target_os = "android")))]
    Made::default()
}

/// So many MiB of main memory stay allocated for uploads on DirectX 12, from the first upload on. 0 gives each piece back at
/// once, and makes the next one anew.
pub fn keep_uploads(mebibytes: u32) {
    #[cfg(any(windows, target_os = "linux", target_os = "android"))]
    horizon_gpu::made::KEEP_UPLOADS.store(mebibytes, std::sync::atomic::Ordering::Relaxed);
    #[cfg(not(any(windows, target_os = "linux", target_os = "android")))]
    let _ = mebibytes;
}
