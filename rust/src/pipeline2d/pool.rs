use horizon_graphics::{GraphicsDevice, GraphicsError, RenderTarget};

/// Bounds for offscreen render target reuse across window resizes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TargetPoolConfig {
    /// Maximum number of idle cached targets retained for reuse.
    pub max_targets: usize,
    /// Maximum total texture byte budget of idle cached targets.
    pub max_bytes: u64,
    /// Number of frames an unused target survives before eviction.
    pub max_idle_frames: u64,
}

impl Default for TargetPoolConfig {
    fn default() -> Self {
        Self {
            max_targets: 8,
            max_bytes: 128 * 1024 * 1024,
            max_idle_frames: 120,
        }
    }
}

/// Runtime statistics for [`TargetPool`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct TargetPoolStats {
    pub cached_targets: usize,
    pub cached_bytes: u64,
    pub hits: u64,
    pub misses: u64,
    pub evictions: u64,
}

/// An owned offscreen [`RenderTarget`] checked out from [`TargetPool`].
pub(crate) struct PooledTarget {
    id: u64,
    target: RenderTarget,
    last_used_frame: u64,
    size: [u32; 2],
}

impl PooledTarget {
    pub(crate) fn id(&self) -> u64 {
        self.id
    }

    pub(crate) fn target(&self) -> &RenderTarget {
        &self.target
    }

    pub(crate) fn size(&self) -> [u32; 2] {
        self.size
    }

    fn byte_size(&self) -> u64 {
        u64::from(self.size[0])
            * u64::from(self.size[1])
            * u64::from(self.target.target_format().bytes_per_pixel())
    }
}

/// Bounded pool of offscreen [`RenderTarget`]s to avoid GPU allocation churn during resize.
pub(crate) struct TargetPool {
    pub(super) format: horizon_graphics::TargetFormat,
    config: TargetPoolConfig,
    free: Vec<PooledTarget>,
    next_id: u64,
    frame: u64,
    hits: u64,
    misses: u64,
    evictions: u64,
}

impl TargetPool {
    pub(crate) fn new(config: TargetPoolConfig) -> Self {
        Self::with_format(config, horizon_graphics::TargetFormat::Rgba8)
    }

    pub(super) fn with_format(
        config: TargetPoolConfig,
        format: horizon_graphics::TargetFormat,
    ) -> Self {
        Self {
            format,
            config,
            free: Vec::new(),
            next_id: 1,
            frame: 0,
            hits: 0,
            misses: 0,
            evictions: 0,
        }
    }

    pub(crate) fn set_config(&mut self, config: TargetPoolConfig, retired: &mut Vec<u64>) {
        self.config = config;
        self.enforce_bounds(retired);
    }

    pub(crate) fn acquire(
        &mut self,
        gpu: &GraphicsDevice,
        extent: [u32; 2],
    ) -> Result<PooledTarget, GraphicsError> {
        let extent = [extent[0].max(1), extent[1].max(1)];
        if let Some(pos) = self
            .free
            .iter()
            .rposition(|entry| entry.size == extent && entry.target.target_format() == self.format)
        {
            let mut entry = self.free.swap_remove(pos);
            entry.last_used_frame = self.frame;
            self.hits += 1;
            return Ok(entry);
        }

        let target = gpu.target_with_format(extent[0], extent[1], self.format)?;
        let id = self.next_id;
        self.next_id = self.next_id.wrapping_add(1).max(1);
        self.misses += 1;
        Ok(PooledTarget {
            id,
            target,
            last_used_frame: self.frame,
            size: extent,
        })
    }

    pub(crate) fn recycle(&mut self, mut entry: PooledTarget, retired: &mut Vec<u64>) {
        entry.last_used_frame = self.frame;
        if self.config.max_targets == 0 || entry.byte_size() > self.config.max_bytes {
            retired.push(entry.id);
            self.evictions += 1;
            return;
        }
        self.free.push(entry);
        self.enforce_bounds(retired);
    }

    pub(crate) fn end_frame(&mut self, retired: &mut Vec<u64>) {
        self.frame = self.frame.wrapping_add(1);
        let max_idle = self.config.max_idle_frames;
        let frame = self.frame;
        let mut idx = 0;
        while idx < self.free.len() {
            if frame.saturating_sub(self.free[idx].last_used_frame) > max_idle {
                let evicted = self.free.swap_remove(idx);
                retired.push(evicted.id);
                self.evictions += 1;
            } else {
                idx += 1;
            }
        }
        self.enforce_bounds(retired);
    }

    pub(crate) fn trim_to_extent(&mut self, keep_extent: [u32; 2], retired: &mut Vec<u64>) {
        let mut idx = 0;
        while idx < self.free.len() {
            if self.free[idx].size != keep_extent {
                let evicted = self.free.swap_remove(idx);
                retired.push(evicted.id);
                self.evictions += 1;
            } else {
                idx += 1;
            }
        }
    }

    pub(crate) fn clear(&mut self, retired: &mut Vec<u64>) {
        for entry in self.free.drain(..) {
            retired.push(entry.id);
            self.evictions += 1;
        }
    }

    pub(crate) fn stats(&self) -> TargetPoolStats {
        let cached_bytes = self.free.iter().map(PooledTarget::byte_size).sum();
        TargetPoolStats {
            cached_targets: self.free.len(),
            cached_bytes,
            hits: self.hits,
            misses: self.misses,
            evictions: self.evictions,
        }
    }

    fn enforce_bounds(&mut self, retired: &mut Vec<u64>) {
        let mut total_bytes: u64 = self.free.iter().map(PooledTarget::byte_size).sum();
        while self.free.len() > self.config.max_targets || total_bytes > self.config.max_bytes {
            let Some((oldest_idx, _)) = self
                .free
                .iter()
                .enumerate()
                .min_by_key(|(_, entry)| entry.last_used_frame)
            else {
                break;
            };
            let evicted = self.free.swap_remove(oldest_idx);
            total_bytes = total_bytes.saturating_sub(evicted.byte_size());
            retired.push(evicted.id);
            self.evictions += 1;
        }
    }
}
