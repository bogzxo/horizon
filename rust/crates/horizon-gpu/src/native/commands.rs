use super::*;
use smallvec::SmallVec;
use std::sync::atomic::Ordering;

mod initialize;
mod transfer;
pub(super) use transfer::*;
mod pass;
mod query;
mod render;
pub use pass::*;
pub use query::*;
pub use render::*;

/// Recordings are independent of the queue. A pass can temporarily take
/// ownership of the command list, even when the application erases its borrow.
#[derive(Debug)]
pub struct CommandEncoder {
    pub(super) stream: Stream,
}

#[derive(Clone)]
pub(super) struct Stream {
    pub ctx: Arc<Context>,
    pub list: Arc<Mutex<Vec<Command>>>,
}

impl fmt::Debug for Stream {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Horizon command list")
    }
}

pub struct CommandBuffer {
    pub(super) ctx: Arc<Context>,
    pub(super) commands: Vec<Command>,
}

pub(super) enum Command {
    Copy(Buffer, Buffer, driver::BufferCopy),
    Clear(Buffer, std::ops::Range<u64>),
    Upload(Buffer, Region, TexelCopyBufferLayout, Extent3d),
    Download(Region, Buffer, TexelCopyBufferLayout, Extent3d),
    Blit(Region, Region, Extent3d),
    Build(Box<RayBuild>),
    Reconstruct(Box<Reconstruction>),
    MetalFx(Box<MetalFxDispatch>),
    Interpolate(Box<Interpolate>),
    Enhance(Box<Enhancement>),
    Display(Box<DisplayInputs>),
    FrameWarp(Box<WarpDispatch>),
    Compute(Box<Compute>),
    Render(Box<Render>),
    Time(QuerySet, u32),
    Resolve(QuerySet, std::ops::Range<u32>, Buffer, u64),
    Label(String),
    EndLabel,
}

impl Device {
    pub fn create_command_encoder(&self, _: &CommandEncoderDescriptor<'_>) -> CommandEncoder {
        CommandEncoder { stream: Stream { ctx: self.0.ctx.clone(), list: Arc::default() } }
    }
}

impl CommandEncoder {
    pub(super) fn push(&mut self, command: Command) {
        Arc::get_mut(&mut self.stream.list).expect("finish the current pass").get_mut().push(command);
    }
    pub fn finish(self) -> CommandBuffer {
        let commands = Arc::try_unwrap(self.stream.list).ok().expect("finish the current pass").into_inner();
        CommandBuffer { ctx: self.stream.ctx, commands }
    }
    pub fn push_debug_group(&mut self, label: &str) {
        self.push(Command::Label(label.to_owned()));
    }
    pub fn pop_debug_group(&mut self) {
        self.push(Command::EndLabel);
    }
}

/// One ordered batch of native work. The timeline mutex gives this encoder
/// exclusive access to the resource state of the queue until submission.
pub(super) struct Batch<'a> {
    pub ctx: &'a Context,
    pub raw: &'a mut dyn driver::DynCommandEncoder,
    pub serial: u64,
    pub until_present: &'a mut PresentationInputs,
    pub clears: Vec<Owned<dyn driver::DynTextureView>>,
    pub frames: SmallVec<[&'a Texture; 2]>,
    pub buffers: SmallVec<[driver::BufferBarrier<'a, dyn driver::DynBuffer>; 16]>,
    pub stats: &'a mut QueueStats,
    #[cfg(target_vendor = "apple")]
    pub ray_dependencies: Vec<RayScene>,
}

impl<'a> Batch<'a> {
    pub fn execute(&mut self, commands: &'a [Command]) -> Result<(), driver::DeviceError> {
        for command in commands {
            // SAFETY: only validated command lists enter this method. All
            // resources belong to this device and outlive its fence.
            unsafe {
                match command {
                    Command::Copy(src, dst, region) => {
                        self.buffer(src, Bu::COPY_SRC, false);
                        self.buffer(dst, Bu::COPY_DST, region.size.get() == dst.size());
                        self.flush();
                        self.raw.copy_buffer_to_buffer(&*src.0.raw, &*dst.0.raw, std::slice::from_ref(region));
                    }
                    Command::Clear(dst, range) => {
                        self.buffer(dst, Bu::COPY_DST, range.end - range.start == dst.size());
                        self.flush();
                        self.raw.clear_buffer(&*dst.0.raw, range.clone());
                    }
                    Command::Upload(src, dst, layout, size) => self.copy_image(src, dst, *layout, *size, true),
                    Command::Download(src, dst, layout, size) => self.copy_image(dst, src, *layout, *size, false),
                    Command::Blit(src, dst, size) => self.blit(src, dst, *size),
                    Command::Build(build) => self.build_rays(build),
                    Command::Reconstruct(frame) => self.reconstruct(frame)?,
                    Command::MetalFx(frame) => self.encode_metal_fx(frame)?,
                    Command::Interpolate(frame) => self.encode_interpolation(frame),
                    Command::Enhance(frame) => self.enhance(frame)?,
                    Command::Display(images) => self.display(images),
                    Command::FrameWarp(dispatch) => self.warp(dispatch),
                    Command::Compute(pass) => self.compute(pass),
                    Command::Render(pass) => self.render(pass)?,
                    Command::Time(set, index) => self.timestamp(set, *index),
                    Command::Resolve(set, range, dst, offset) => self.resolve(set, range.clone(), dst, *offset),
                    Command::Label(name) => self.raw.begin_debug_marker(name),
                    Command::EndLabel => self.raw.end_debug_marker(),
                }
            }
        }
        Ok(())
    }

    pub fn flush(&mut self) {
        if !self.buffers.is_empty() {
            self.stats.buffer_barriers += self.buffers.len() as u64;
            // SAFETY: these transitions use the previous states of this queue.
            unsafe {
                self.raw.transition_buffers(&self.buffers);
            }
            self.buffers.clear();
        }
    }
    pub fn buffer(&mut self, buf: &'a Buffer, to: Bu, overwrites: bool) {
        let a = &buf.0;
        self.ctx.check(&a.raw.ctx);
        if a.last_use.load(Ordering::Relaxed) != self.serial {
            assert!(a.available(), "cannot submit a mapped buffer");
            a.last_use.store(self.serial, Ordering::Relaxed);
        }
        let mut from = Bu::from_bits_retain(a.state.load(Ordering::Relaxed));
        if from == to && self.ctx.ordered_buffers.contains(to) {
            return;
        }
        if from.is_empty() && !overwrites {
            // Newly allocated GPU memory is unspecified. Skip the fill when
            // the first command supplies every byte, including full uploads.
            self.change(buf, from, Bu::COPY_DST);
            self.flush();
            // SAFETY: every device-local allocation has COPY_DST and is
            // rounded up to a whole number of 32-bit words.
            unsafe {
                self.raw.clear_buffer(&*a.raw, 0..a.capacity);
            }
            from = Bu::COPY_DST;
        }
        self.change(buf, from, to);
        a.state.store(to.bits(), Ordering::Relaxed);
    }
    fn change(&mut self, buf: &'a Buffer, from: Bu, to: Bu) {
        // D3D12 upload and readback heaps have immutable resource states.
        if self.ctx.adapter.0.raw.info.backend == Backend::Dx12
            && (buf.usage().intersects(BufferUsages::MAP_READ | BufferUsages::MAP_WRITE) || from == Bu::MAP_WRITE)
        {
            return;
        }
        self.buffers.push(driver::BufferBarrier { buffer: &*buf.0.raw, usage: driver::StateTransition { from, to } });
    }

    pub fn texture(&mut self, texture: &'a Texture, range: ImageSubresourceRange, to: Tu) {
        self.use_image(texture, range, to, false);
    }

    fn use_image(&mut self, texture: &'a Texture, range: ImageSubresourceRange, to: Tu, overwrites: bool) {
        let image = &texture.0;
        self.ctx.check(&image.ctx);
        if let Storage::Surface(lease) = &image.storage {
            assert!(lease.live(), "cannot submit a presented image");
            if !self.frames.contains(&texture) {
                self.frames.push(texture);
            }
        }
        let levels = range.mip_level_count.unwrap();
        let layers = range.array_layer_count.unwrap();
        let start = range.base_mip_level;
        let ordered = self.ctx.ordered_textures.contains(to);
        let mut barriers = SmallVec::<[(ImageSubresourceRange, Tu); 4]>::new();
        for layer in range.base_array_layer..range.base_array_layer + layers {
            let mut level = start;
            while level < start + levels {
                let from = Tu::from_bits_retain(image.state(level, layer).load(Ordering::Relaxed));
                let base = level;
                loop {
                    if from != to {
                        image.state(level, layer).store(to.bits(), Ordering::Relaxed);
                    }
                    level += 1;
                    if level == start + levels || image.state(level, layer).load(Ordering::Relaxed) != from.bits() {
                        break;
                    }
                }
                if ordered && from == to {
                    continue;
                }
                if let Some((last, old)) = barriers.last_mut()
                    && *old == from
                    && last.base_mip_level == base
                    && last.mip_level_count == Some(level - base)
                    && last.base_array_layer + last.array_layer_count.unwrap() == layer
                {
                    *last.array_layer_count.as_mut().unwrap() += 1;
                } else {
                    barriers.push((
                        ImageSubresourceRange {
                            base_mip_level: base,
                            mip_level_count: Some(level - base),
                            base_array_layer: layer,
                            array_layer_count: Some(1),
                            ..range
                        },
                        from,
                    ));
                }
            }
        }
        if barriers.is_empty() {
            return;
        }
        if !overwrites && matches!(image.storage, Storage::Device(_)) {
            for (range, from) in &mut barriers {
                if *from == Tu::UNINITIALIZED {
                    *from = self.initialize_image(image, *range);
                }
            }
        }
        self.stats.texture_barriers += barriers.len() as u64;
        image.with(|raw| {
            let native = barriers
                .iter()
                .map(|&(range, from)| driver::TextureBarrier {
                    texture: raw,
                    range,
                    usage: driver::StateTransition { from, to },
                    queue_family_ownership_transfer: None,
                })
                .collect::<SmallVec<[_; 4]>>();
            // SAFETY: range is derived from a checked view or copy. Each
            // barrier describes a contiguous run with the same previous state.
            unsafe {
                self.raw.transition_textures(&native);
            }
        });
    }

    pub fn present(&mut self) {
        let frames = std::mem::take(&mut self.frames);
        for frame in &frames {
            self.texture(frame, whole(), Tu::PRESENT);
        }
    }
}

pub(super) fn whole() -> ImageSubresourceRange {
    ImageSubresourceRange {
        aspect: TextureAspect::All,
        base_mip_level: 0,
        mip_level_count: Some(1),
        base_array_layer: 0,
        array_layer_count: Some(1),
    }
}
