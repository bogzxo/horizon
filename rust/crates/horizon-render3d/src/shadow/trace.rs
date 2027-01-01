//! Native diagnostics for comparing the actual sun cuts between launches.
//! Set HORIZON_SUN_TRACE to an existing empty directory and HORIZON_SUN_TICKS
//! to comma-separated scene ticks. A leading + asks for a fresh draw. Use one
//! view with a fixed step, no local lights and a settled instance list.
use super::{FrameContext, Pool, Scratch};
use horizon_core::log_warning;
use std::path::PathBuf;

pub(super) struct Trace {
    folder: PathBuf,
    ticks: Vec<(u32, bool)>,
    requested: Option<u32>,
    copies: Vec<(PathBuf, horizon_gpu::Buffer)>,
    first: bool,
}

impl Trace {
    pub(super) fn from_env() -> Option<Self> {
        let folder = PathBuf::from(std::env::var_os("HORIZON_SUN_TRACE")?);
        let ticks = std::env::var("HORIZON_SUN_TICKS").ok()?;
        let ticks = ticks.split(',').map(|s| Some((s.trim().parse().ok()?, s.trim().starts_with('+')))).collect::<Option<Vec<_>>>()?;
        Some(Self { folder, ticks, requested: None, copies: Vec::new(), first: true })
    }

    pub(super) fn begin(&mut self, ctx: &FrameContext<'_>) -> bool {
        // The preceding frame has been submitted. Only now may we map its buffers.
        for (path, buffer) in self.copies.drain(..) {
            let read = buffer.clone();
            buffer.map_async(horizon_gpu::MapMode::Read, .., move |result| {
                use std::io::Write;
                if result.is_ok() && let Ok(bytes) = read.get_mapped_range(..)
                    && std::fs::File::create_new(&path).and_then(|mut f| f.write_all(&bytes)).is_ok()
                {
                    return;
                }
                log_warning!("Could not save sun trace {:?}", path);
            });
        }
        self.requested = None;
        let Some(step) = ctx.view.seconds.filter(|s| *s > 0.0) else { return false };
        let tick = (ctx.world.seconds / f64::from(step)).round() as u32;
        let Some(index) = self.ticks.iter().position(|&(at, _)| at == tick) else { return false };
        self.requested = Some(tick);
        self.ticks.swap_remove(index).1
    }

    pub(super) fn record(&mut self, ctx: &mut FrameContext<'_>, pool: &Pool, scratch: &Scratch) {
        let Some(tick) = self.requested.take() else { return };
        let mut copy = |name: &str, source: &horizon_gpu::Buffer| {
            let size = source.size();
            let buffer = ctx.gpu.device.create_buffer(&horizon_gpu::BufferDescriptor {
                label: Some("sun trace"),
                size,
                usage: horizon_gpu::BufferUsages::MAP_READ | horizon_gpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
            ctx.encoder.copy_buffer_to_buffer(source, 0, &buffer, 0, size);
            self.copies.push((self.folder.join(format!("{tick}_{name}.bin")), buffer));
        };
        copy("state", &pool.state);
        copy("slots", &pool.slots);
        copy("clusters", &pool.visible_clusters);
        copy("pairs", &pool.pairs);
        copy("counters", &pool.counters);
        copy("camera", &ctx.scene.counters);
        copy("requests", &ctx.scene.requests);
        copy("table", &ctx.scene.shadow_table);
        copy("residency", &ctx.scene.page_table);
        if self.first {
            copy("instances", &ctx.scene.instances);
            copy("meshes", &ctx.scene.meshes);
            copy("headers", &ctx.scene.headers);
            self.first = false;
        }
        if std::env::var_os("HORIZON_SUN_DEPTH").is_some() && self.ticks.is_empty() {
            let texture = pool.atlas.texture();
            let row = texture.width() * 4;
            let buffer = ctx.gpu.device.create_buffer(&horizon_gpu::BufferDescriptor {
                label: Some("sun depth"),
                size: u64::from(row) * u64::from(texture.height()),
                usage: horizon_gpu::BufferUsages::MAP_READ | horizon_gpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
            ctx.encoder.copy_texture_to_buffer(
                horizon_gpu::TexelCopyTextureInfo { aspect: horizon_gpu::TextureAspect::DepthOnly, ..texture.as_image_copy() },
                horizon_gpu::TexelCopyBufferInfo {
                    buffer: &buffer,
                    layout: horizon_gpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(row), rows_per_image: None },
                },
                texture.size(),
            );
            self.copies.push((self.folder.join(format!("{tick}_depth.bin")), buffer));
        }
        for (name, data) in [
            ("settings", bytemuck::bytes_of(&*scratch.shadows)),
            ("views", bytemuck::cast_slice(&scratch.page_views[..])),
        ] {
            use std::io::Write;
            let path = self.folder.join(format!("{tick}_{name}.bin"));
            if let Err(error) = std::fs::File::create_new(&path).and_then(|mut f| f.write_all(data)) {
                log_warning!("Could not save sun trace {:?}: {}", path, error);
            }
        }
    }
}

/// Records one main-camera sample on each of 300 consecutive frames after warm-up.
/// HORIZON_SHADOW_PAGE_TRACE must name an existing empty directory.
pub(super) struct PageTrace {
    folder: PathBuf,
    previous: Option<(PathBuf, horizon_gpu::Buffer)>,
    next: u32,
    active: bool,
}

impl PageTrace {
    const FRAMES: u32 = 300;
    const WORDS: u64 = super::MASK_WORDS as u64;
    const REASONS: u64 = 12;
    const SLOTS: u64 = super::MOST_SLOTS as u64;
    const STATE: u64 = 7;
    const ORDER_START: u64 = 2 * Self::SLOTS;

    pub(super) fn from_env() -> Option<Self> {
        let folder = PathBuf::from(std::env::var_os("HORIZON_SHADOW_PAGE_TRACE")?);
        Some(Self { folder, previous: None, next: 0, active: false })
    }

    pub(super) fn extra_mask_words() -> u64 {
        if std::env::var_os("HORIZON_SHADOW_PAGE_TRACE").is_some() { Self::REASONS * Self::WORDS } else { 0 }
    }

    pub(super) fn begin(&mut self, ctx: &FrameContext<'_>) {
        if let Some((path, buffer)) = self.previous.take() {
            let read = buffer.clone();
            buffer.map_async(horizon_gpu::MapMode::Read, .., move |result| {
                use std::io::Write;
                if result.is_ok()
                    && let Ok(bytes) = read.get_mapped_range(..)
                    && std::fs::File::create_new(&path).and_then(|mut file| file.write_all(&bytes)).is_ok()
                {
                    return;
                }
                log_warning!("Could not save shadow page trace {:?}", path);
            });
        }
        self.active = ctx.view_index == 0 && ctx.world.seconds >= 15.0 && self.next < Self::FRAMES;
    }

    pub(super) fn recording(&self) -> bool {
        self.active
    }

    pub(super) fn record(&mut self, ctx: &mut FrameContext<'_>, pool: Option<&Pool>) {
        if !std::mem::take(&mut self.active) {
            return;
        }
        let path = self.folder.join(format!("{:03}.pages", self.next));
        self.next += 1;
        let Some(pool) = pool else {
            // The renderer skipped the whole shadow atlas this frame.
            if let Err(error) = std::fs::File::create_new(&path) {
                log_warning!("Could not save resting shadow page trace {:?}: {}", path, error);
            }
            return;
        };
        let slots = u64::from(pool.slot_count());
        let masks_start = u64::from(super::MASK_WORDS * 9 + super::STRIP_WORDS);
        let buffer = ctx.gpu.device.create_buffer(&horizon_gpu::BufferDescriptor {
            label: Some("shadow page trace"),
            size: (Self::STATE + 5 * Self::SLOTS + Self::REASONS * Self::WORDS) * 4,
            usage: horizon_gpu::BufferUsages::MAP_READ | horizon_gpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        for (source, from, to, words) in [
            (&pool.state, 0, 0, Self::STATE),
            (&pool.orders, Self::ORDER_START, Self::STATE, slots),
            (&pool.slots, 0, Self::STATE + Self::SLOTS, 4 * slots),
            (&pool.masks, masks_start, Self::STATE + 5 * Self::SLOTS, Self::REASONS * Self::WORDS),
        ] {
            ctx.encoder.copy_buffer_to_buffer(source, from * 4, &buffer, to * 4, words * 4);
        }
        self.previous = Some((path, buffer));
    }
}
