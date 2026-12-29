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
    copies: Vec<(PathBuf, wgpu::Buffer)>,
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
            buffer.map_async(wgpu::MapMode::Read, .., move |result| {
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
        let mut copy = |name: &str, source: &wgpu::Buffer| {
            let size = source.size();
            let buffer = ctx.gpu.device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("sun trace"),
                size,
                usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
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
            let buffer = ctx.gpu.device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("sun depth"),
                size: u64::from(row) * u64::from(texture.height()),
                usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
            ctx.encoder.copy_texture_to_buffer(
                wgpu::TexelCopyTextureInfo { aspect: wgpu::TextureAspect::DepthOnly, ..texture.as_image_copy() },
                wgpu::TexelCopyBufferInfo {
                    buffer: &buffer,
                    layout: wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(row), rows_per_image: None },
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
